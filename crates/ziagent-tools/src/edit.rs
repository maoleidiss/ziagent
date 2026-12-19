use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Deserialize;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::tool::{
    FileChange, FileState, FilesChanged, HunkLine, Scope, Tool, ToolContext, ToolExecutionError,
    Touches, args_schema, content_hash,
};

use crate::edit_syntax::{fast_syntax_warning, normalize_v4a_patch};
use crate::fs::{diff, io_error};
use crate::workspace::{Endings, Root, Workspace};
use crate::{CUT_MARK, Seen, Source, blocking, dispatch_scope, excerpt, shell_path};

const MAX_LISTED: usize = 8;

const MAX_CLOSEST: usize = 20;
const MAX_CLOSEST_CHARS: usize = 300;

#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub root: Root,

    pub seen: Seen,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditArgs {
    pub path: String,

    /// Ordered replacements (include 2-3 unique surrounding lines in `old_text`). Mutually exclusive with `patch`.
    #[serde(default)]
    pub edits: Vec<Replacement>,
    /// Single-file unified diff; mutually exclusive with `edits`.
    pub patch: Option<String>,
}

impl EditArgs {
    pub fn new(path: impl Into<String>, edits: impl IntoIterator<Item = Replacement>) -> Self {
        Self {
            path: path.into(),
            edits: edits.into_iter().collect(),
            patch: None,
        }
    }
}

#[allow(missing_docs)]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
    pub old_text: String,

    pub new_text: String,

    #[serde(default)]
    pub replace_all: bool,
}

impl Replacement {
    pub fn new(old_text: impl Into<String>, new_text: impl Into<String>) -> Self {
        Self {
            old_text: old_text.into(),
            new_text: new_text.into(),
            replace_all: false,
        }
    }

    pub fn all(mut self) -> Self {
        self.replace_all = true;
        self
    }
}

impl Tool for Edit {
    const NAME: &'static str = "edit";
    type Args = EditArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Edit a single file. Preferred: exact `edits` replacements — each {old_text, new_text} must match exactly once; include 2-3 surrounding lines for uniqueness; multiple edits apply atomically. Example: {path:'src/lib.rs', edits:[{old_text:'...', new_text:'...'}]}. Alternative: unified `patch` (mutually exclusive with edits; prefer edits). You must `read` the file first or the edit is rejected. Preserves CRLF/LF and BOM; safe to batch edits across different files in the same turn. Returns 'Edited <path>: line N (sha256:8hex)' plus changed context; mismatch errors list the closest matching lines so one retry usually fixes it.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<EditArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default()
            .with_destructive(true)
            .with_idempotent(false)
            .with_open_world(false)
    }

    fn footprint(&self, args: &EditArgs) -> Touches {
        Touches::Writes(Scope::Paths(vec![self.root.resolve(&args.path)]))
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: EditArgs,
    ) -> Result<String, ToolExecutionError> {
        if args.patch.is_some() == !args.edits.is_empty() {
            return Err(ToolExecutionError::invalid_args(
                "provide either non-empty `edits` or `patch`, not both",
            ));
        }
        let path = self.root.place(&args.path)?;
        let workspace = self.root.workspace.clone();
        let seen = self.seen.clone();
        let scope = dispatch_scope(context);
        let (output, change) = blocking(move || edit(&*workspace, &seen, &scope, path, args)).await?;
        let _ = context.insert_result(ziagent_core::tool::UiMetadata(serde_json::json!({
            "path": change.path,
            "added": change.added,
            "removed": change.removed,
        })));
        context.insert_result(FilesChanged(vec![change]))?;
        Ok(output)
    }
}

fn edit(
    workspace: &dyn Workspace,
    seen: &Seen,
    scope: &str,
    resolved: PathBuf,
    args: EditArgs,
) -> Result<(String, FileChange), ToolExecutionError> {
    if let Some(patch) = &args.patch {
        let raw = workspace.read_text(&resolved)?;
        let hash = seen
            .hash_scoped(scope, &resolved)
            .ok_or_else(|| ToolExecutionError::invalid_args("read the file before applying a patch"))?;
        if hash != content_hash(raw.as_bytes()) {
            return Err(ToolExecutionError::other(
                "file changed since last read; read again and regenerate the patch",
            ));
        }
        let file = Decoded::new(&raw);
        let raw_patch = lf(patch.strip_prefix('\u{feff}').unwrap_or(patch));
        let norm_patch = normalize_v4a_patch(&raw_patch, &file.text, loose_key);
        let parsed = diffy::Patch::from_str(&norm_patch)
            .map_err(|e| ToolExecutionError::invalid_args(format!("invalid patch format: {e}; verify each @@ hunk header's line counts equal the context/+/- lines below it, then re-read the file and regenerate the patch (or switch to exact `edits`)")))?;
        let (patched_lf, loose_note) = match diffy::apply(&file.text, &parsed) {
            Ok(out) => (out, false),
            Err(e) => match apply_patch_loose(&file.text, &parsed) {
                Some(out) => (out, true),
                None => {
                    return Err(ToolExecutionError::invalid_args(format!(
                        "patch failed to apply: {e}"
                    )));
                }
            },
        };
        let text = file.encode(patched_lf);
        if workspace
            .write_if(&resolved, text.as_bytes(), Some(&hash))
            .map_err(|e| io_error(&args.path, e))?
            .is_some()
        {
            return Err(ToolExecutionError::other("file changed before patch write; nothing written"));
        }
        let new_hash = content_hash(text.as_bytes());
        let short_hash = new_hash.0.get(..8).unwrap_or(&new_hash.0).to_owned();
        let change = crate::fs::file_change(&resolved.to_string_lossy(), Some(&raw), Some(&text));
        seen.saw_whole_scoped(scope, &resolved, &text);
        crate::fs::record_peer_write_hash(&resolved, new_hash);
        crate::SearchIndex::shared().invalidate(&resolved);
        let mut msg = if loose_note {
            format!(
                "Patched {} (matched after normalizing trailing whitespace, sha256:{short_hash}).",
                args.path
            )
        } else {
            format!("Patched {} (sha256:{short_hash}).", args.path)
        };
        if let Some(warn) = fast_syntax_warning(&resolved, &text) {
            let _ = write!(msg, "\nWarning: {warn}");
        }
        return Ok((msg, change));
    }
    let path = resolved.to_string_lossy();

    let seen_hash = seen
        .hash_scoped(scope, &resolved)
        .ok_or_else(|| ToolExecutionError::invalid_args("read the file before editing"))?;
    let mut rebased = false;
    for attempt in 0..2 {
        let raw = workspace.read_text(&resolved)?;
        let disk_hash = content_hash(raw.as_bytes());
        let peer_updated = disk_hash != seen_hash;
        if peer_updated {
            if !crate::fs::is_peer_write_hash(&resolved, &disk_hash) {
                return Err(ToolExecutionError::other(
                    "file changed since last read; read it again, nothing written",
                ));
            }
            rebased = true;
        }
        let mut applied = match apply_to(&path, &raw, &args.edits, false) {
            Ok(a) => a,
            Err(err) if peer_updated => {
                let preview = latest_conflict_preview(&raw, &args.edits);
                return Err(ToolExecutionError::other(format!(
                    "concurrent peer edit conflict on `{}` (overlapping region modified after your read): {err}\nLatest file excerpt:\n{preview}\nRe-read and merge intentionally; nothing written.",
                    args.path
                )));
            }
            Err(err) => return Err(err),
        };
        if rebased {
            applied.notes.push(
                "Auto-rebased cleanly onto concurrent peer edit (non-overlapping region); latest file hash synced."
                    .into(),
            );
        }
        if workspace
            .write_if(&resolved, applied.text.as_bytes(), Some(&disk_hash))
            .map_err(|e| io_error(&path, e))?
            .is_none()
        {
            crate::fs::record_peer_write_hash(&resolved, content_hash(applied.text.as_bytes()));
            return Ok(reply(seen, scope, &resolved, &args, applied));
        }
        if attempt == 1 {
            return Err(ToolExecutionError::other(
                "file changed before write; read it again, nothing written",
            ));
        }
        rebased = true;
    }
    Err(ToolExecutionError::other(
        "file changed before write; read it again, nothing written",
    ))
}

fn latest_conflict_preview(raw: &str, edits: &[Replacement]) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    if lines.is_empty() {
        return "<empty file>".into();
    }
    let anchor = edits
        .first()
        .and_then(|e| e.old_text.lines().find(|l| !l.trim().is_empty()))
        .map(str::trim)
        .unwrap_or("");
    let center = if anchor.is_empty() {
        0
    } else {
        lines
            .iter()
            .position(|l| l.contains(anchor))
            .unwrap_or(0)
    };
    let start = center.saturating_sub(4);
    let end = (start + 16).min(lines.len());
    let mut out = String::new();
    for (idx, line) in lines[start..end].iter().enumerate() {
        let _ = writeln!(out, "{}│ {}", start + idx + 1, line.chars().take(180).collect::<String>());
    }
    out
}

fn reply(
    seen: &Seen,
    scope: &str,
    resolved: &Path,
    args: &EditArgs,
    applied: Applied,
) -> (String, FileChange) {
    let new_hash = content_hash(applied.text.as_bytes());
    let short_hash = new_hash.0.get(..8).unwrap_or(&new_hash.0);
    seen.saw_whole_scoped(scope, resolved, &applied.text);
    crate::SearchIndex::shared().invalidate(resolved);
    let places = places(&applied.change);
    let at = changed_at(&places, &applied.change, applied.replaced, args.edits.len());
    let mut out = format!("Edited {}: {at} (sha256:{short_hash}).", args.path);
    for note in applied.notes {
        let _ = write!(out, "\nNote: {note}");
    }
    let path = shell_path(&resolved.to_string_lossy());
    let changed = changed_spans(&applied.change);
    out.push_str(&around(&applied.text, &places, &changed, path.as_deref()));
    if let Some(warn) = fast_syntax_warning(resolved, &applied.text) {
        let _ = write!(out, "\nWarning: {warn}");
    }
    (out, applied.change)
}

const CONTEXT: usize = 3;

const MAX_AROUND: usize = 60;
const MAX_PLACE: usize = 30;

fn around(
    text: &str,
    places: &[Place],
    changed: &BTreeMap<usize, Range<usize>>,
    path: Option<&str>,
) -> String {
    let bom = text.strip_prefix('\u{feff}');
    let text = bom.unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for place in places {
        let (first, last) = match *place {
            Place::Lines(first, last) => (first, last),
            Place::Removed(at) => (at, at.saturating_sub(1)),
        };
        let first = first.saturating_sub(CONTEXT).max(1);
        let last = (last + CONTEXT).min(lines.len());
        match runs.last_mut() {
            Some((_, end)) if first <= *end + 1 => *end = (*end).max(last),
            _ if first <= last => runs.push((first, last)),
            _ => {}
        }
    }
    let mut out = String::new();
    let mut shown = 0;
    for (index, &(first, last)) in runs.iter().enumerate() {
        if shown >= MAX_AROUND {
            let _ = write!(
                out,
                "\n[{} more changed places not shown; read them to see them]",
                runs.len() - index
            );
            break;
        }
        let _ = write!(out, "\n[lines {first}-{last}]");
        let count = last - first + 1;
        let half = MAX_PLACE / 2;
        for (number, line) in (first..=last).zip(lines.iter().skip(first - 1)) {
            if count > MAX_PLACE && number == first + half {
                let _ = write!(out, "\n[… {} lines]", count - 2 * half);
            }
            if count > MAX_PLACE && number >= first + half && number <= last - half {
                continue;
            }
            let before = match number == 1 && bom.is_some() {
                true => '\u{feff}'.len_utf8(),
                false => 0,
            };
            let cut = excerpt(line, changed.get(&number).cloned(), MAX_CLOSEST_CHARS).after(before);
            let source = path.map(|path| Source { path, line: number });
            out.push('\n');
            out.push_str(cut.kept());
            out.push_str(&cut.mark("the change", source));
            shown += 1;
        }
    }
    out
}

fn changed_at(places: &[Place], change: &FileChange, replaced: usize, edits: usize) -> String {
    let mut out = String::new();
    if replaced != edits {
        let _ = write!(out, "{replaced} replacements, ");
    }
    out.push_str(match places {
        [Place::Removed(_)] => "line ",
        [Place::Lines(first, last)] if first == last => "line ",

        [Place::Removed(_), ..] => "",
        _ => "lines ",
    });
    let listed: Vec<String> = places
        .iter()
        .take(MAX_LISTED)
        .map(|place| match *place {
            Place::Lines(first, last) if first == last => first.to_string(),
            Place::Lines(first, last) => format!("{first}-{last}"),
            Place::Removed(at) if places.len() == 1 => at.to_string(),
            Place::Removed(at) => format!("line {at}"),
        })
        .collect();
    out.push_str(&listed.join(", "));
    let more = places.len().saturating_sub(MAX_LISTED);
    if more > 0 {
        let _ = write!(out, ", and {more} more");
    }
    let shift = change.added as i64 - change.removed as i64;
    if shift != 0 {
        let noun = if shift.abs() == 1 { "line" } else { "lines" };
        let _ = write!(out, " ({shift:+} {noun})");
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Lines(usize, usize),

    Removed(usize),
}

fn changed_spans(change: &FileChange) -> BTreeMap<usize, Range<usize>> {
    let mut spans = BTreeMap::new();
    for hunk in &change.hunks {
        let kept = |line: &HunkLine| matches!(line, HunkLine::Same(_));
        let mut at = hunk.new.start;
        for run in hunk.lines.chunk_by(|a, b| kept(a) == kept(b)) {
            let removed: Vec<&str> = run
                .iter()
                .filter(|line| matches!(line, HunkLine::Removed(_)))
                .map(text)
                .collect();
            let added = run
                .iter()
                .filter(|line| !matches!(line, HunkLine::Removed(_)));
            for (index, line) in added.enumerate() {
                if !kept(line) {
                    let new = text(line);
                    let span = match removed.get(index) {
                        Some(old) => differs(old, new),
                        None => 0..new.len(),
                    };
                    spans.insert(at, span);
                }
                at += 1;
            }
        }
    }
    spans
}

fn text(line: &HunkLine) -> &str {
    line.text().trim_end_matches(['\n', '\r'])
}

fn differs(old: &str, new: &str) -> Range<usize> {
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let (old, rest) = (old.get(start..), new.get(start..));
    let end: usize = old
        .unwrap_or_default()
        .chars()
        .rev()
        .zip(rest.unwrap_or_default().chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    start..new.len() - end
}

fn places(change: &FileChange) -> Vec<Place> {
    let mut places = Vec::new();
    for hunk in &change.hunks {
        let kept = |line: &HunkLine| matches!(line, HunkLine::Same(_));
        let mut runs = hunk.lines.chunk_by(|a, b| kept(a) == kept(b)).peekable();

        let mut at = hunk.new.start;
        while let Some(run) = runs.next() {
            if run.first().is_some_and(kept) {
                at += run.len();
                continue;
            }
            let added = run.iter().filter(|line| line.sign() == '+').count();
            places.push(match added {
                0 if runs.peek().is_none() => Place::Removed(at.saturating_sub(1).max(1)),
                0 => Place::Removed(at),
                added => Place::Lines(at, at + added - 1),
            });
            at += added;
        }
    }
    places
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub text: String,

    pub change: FileChange,

    pub replaced: usize,

    pub notes: Vec<String>,
}

pub fn apply(path: &str, text: &str, edits: &[Replacement]) -> Result<Applied, ToolExecutionError> {
    apply_to(path, text, edits, false)
}

fn apply_to(
    path: &str,
    text: &str,
    edits: &[Replacement],
    changed: bool,
) -> Result<Applied, ToolExecutionError> {
    if edits.is_empty() {
        return Err(ToolExecutionError::invalid_args(format!(
            "`edits` is empty, so `{path}` was not changed; give at least one \
             {{\"old_text\", \"new_text\"}}"
        )));
    }
    let whole = text;
    let file = Decoded::new(text);
    let text: &str = &file.text;
    let count = edits.len();
    let many = count > 1;

    let mut edited = text.to_owned();
    let mut applied: Vec<usize> = Vec::new();
    let mut replaced = 0;
    let mut notes = Vec::new();

    let mut failed: Vec<String> = Vec::new();

    let mut closest: Vec<String> = Vec::new();
    for (index, replacement) in edits.iter().enumerate() {
        let label = if many {
            format!("edits[{index}]: ")
        } else {
            String::new()
        };
        let old = clean_edit_side(&replacement.old_text, true);
        let new = clean_edit_side(&replacement.new_text, file.bom);
        if old.is_empty() {
            failed.push(format!(
                "{label}`old_text` is empty; to add text, replace a nearby line with itself plus the new text"
            ));
            continue;
        }
        if old == new {
            failed.push(format!(
                "{label}`old_text` and `new_text` are the same, so it changes nothing; drop it or fix `new_text`"
            ));
            continue;
        }
        match locate(&edited, &old, replacement.replace_all) {
            Err(Miss::NotFound) => {
                if let Some(earlier) = changed_by(text, edits, &applied, &old, replacement) {
                    failed.push(format!(
                        "{label}`old_text` was in the file, but edits[{earlier}], applied before \
                         it, changed that text; match the text as edits[{earlier}] leaves it, or \
                         make this change in edits[{earlier}]"
                    ));
                    continue;
                }
                let near = (!changed).then(|| nearest(&edited, &old)).flatten();
                failed.push(format!(
                    "{label}{}",
                    not_found(path, changed, near.is_some())
                ));
                if let Some(near) = near {
                    let whose = if many {
                        format!("of edits[{index}] ")
                    } else {
                        String::new()
                    };
                    closest.push(format!(
                        "The closest text to the `old_text` {whose}is {}:\n{}",
                        near.lines, near.text
                    ));
                }
            }
            Err(miss) => failed.push(format!("{label}{}", miss.explain())),
            Ok(found) => {
                if let Some(note) = found.note {
                    notes.push(format!("{label}{note}"));
                }
                replaced += found.spans.len();
                let replacement_text = match &found.reindent {
                    Some((old_indent, target_indent)) => {
                        reindent_text(&new, old_indent, target_indent)
                    }
                    None => new.clone(),
                };
                edited = splice(&edited, &found.spans, &replacement_text);
                applied.push(index);
            }
        }
    }
    if !failed.is_empty() {
        let mut why = batch_failure(path, count, &failed);
        for near in closest {
            let _ = write!(why, "\n{near}");
        }
        return Err(ToolExecutionError::invalid_args(why));
    }
    if edited == text {
        return Err(refused(
            path,
            "the edits leave the file as it was; check `new_text`".to_owned(),
        ));
    }
    let change = diff(path, Some(text), Some(&edited))
        .with_before_text(text)
        .with_before(FileState::of(whole.as_bytes()));
    let encoded = file.encode(edited);
    Ok(Applied {
        change: change.with_after(FileState::of(encoded.as_bytes())),
        text: encoded,
        replaced,
        notes,
    })
}

fn splice(text: &str, spans: &[Range<usize>], new: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for span in spans {
        out.push_str(text.get(at..span.start).unwrap_or_default());
        out.push_str(new);
        at = span.end;
    }
    out.push_str(text.get(at..).unwrap_or_default());
    out
}

fn changed_by(
    text: &str,
    edits: &[Replacement],
    applied: &[usize],
    old: &str,
    replacement: &Replacement,
) -> Option<usize> {
    let mut before = text.to_owned();
    for &index in applied {
        if locate(&before, old, replacement.replace_all).is_err() {
            return None;
        }
        let earlier = edits.get(index)?;
        let found = locate(&before, &clean_edit_side(&earlier.old_text, true), earlier.replace_all).ok()?;
        before = splice(&before, &found.spans, &clean_edit_side(&earlier.new_text, false));
        if locate(&before, old, replacement.replace_all).is_err() {
            return Some(index);
        }
    }
    None
}

struct Decoded<'a> {
    text: Cow<'a, str>,
    bom: bool,
    crlf: bool,
}

impl<'a> Decoded<'a> {
    fn new(raw: &'a str) -> Self {
        let (bom, body) = match raw.strip_prefix('\u{feff}') {
            Some(body) => (true, body),
            None => (false, raw),
        };

        let crlf = Endings::of(body) == Endings::Crlf;
        let text = if crlf {
            Cow::Owned(body.replace("\r\n", "\n"))
        } else {
            Cow::Borrowed(body)
        };
        Self { text, bom, crlf }
    }

    fn encode(&self, text: String) -> String {
        let body = if self.crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        if self.bom {
            format!("\u{feff}{body}")
        } else {
            body
        }
    }
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn clean_edit_side(text: &str, strip_bom: bool) -> String {
    let trimmed = if strip_bom {
        text.strip_prefix('\u{feff}').unwrap_or(text)
    } else {
        text
    };
    lf(trimmed)
}

fn apply_patch_loose(base: &str, patch: &diffy::Patch<'_, str>) -> Option<String> {
    let mut lines: Vec<String> = base.split_inclusive('\n').map(str::to_owned).collect();
    let mut offset: isize = 0;
    for hunk in patch.hunks() {
        let before: Vec<&str> = hunk
            .lines()
            .iter()
            .filter_map(|l| match l {
                diffy::Line::Context(s) | diffy::Line::Delete(s) => Some(*s),
                diffy::Line::Insert(_) => None,
            })
            .collect();
        let hint = (hunk.old_range().start().saturating_sub(1) as isize + offset)
            .clamp(0, lines.len() as isize) as usize;
        let pos = if before.is_empty() {
            hint
        } else {
            if before.len() > lines.len() {
                return None;
            }
            let matches: Vec<usize> = (0..=lines.len() - before.len())
                .filter(|&i| {
                    (0..before.len()).all(|j| loose_key(&lines[i + j]) == loose_key(before[j]))
                })
                .collect();
            match matches.as_slice() {
                [only] => *only,
                many if many.contains(&hint) => hint,
                _ => return None,
            }
        };
        let mut replacement = Vec::with_capacity(hunk.lines().len());
        let mut b_idx = 0usize;
        for line in hunk.lines() {
            match line {
                diffy::Line::Context(_) => {
                    replacement.push(lines.get(pos + b_idx)?.clone());
                    b_idx += 1;
                }
                diffy::Line::Delete(_) => b_idx += 1,
                diffy::Line::Insert(s) => replacement.push((*s).to_owned()),
            }
        }
        let trailing_after = pos + before.len() < lines.len();
        if trailing_after && let Some(last) = replacement.last_mut() && !last.ends_with('\n') {
            last.push('\n');
        }
        let rep_len = replacement.len() as isize;
        let bef_len = before.len() as isize;
        lines.splice(pos..pos + before.len(), replacement);
        offset += rep_len - bef_len;
    }
    Some(lines.concat())
}

fn refused(path: &str, why: String) -> ToolExecutionError {
    ToolExecutionError::invalid_args(format!(
        "{why}. `{path}` was not changed; fix the call and send all of its edits again."
    ))
}

fn batch_failure(path: &str, count: usize, failed: &[String]) -> String {
    let [why] = failed else {
        return format!(
            "{} of the {count} edits failed:\n{}.\nNo edit was applied, so `{path}` was not \
             changed. Send all {count} edits again, with these fixed.",
            failed.len(),
            failed.join(".\n"),
        );
    };
    if count == 1 {
        return format!("{why}. `{path}` was not changed; fix the edit and send it again.");
    }
    format!(
        "{why}. No edit was applied, so `{path}` was not changed. Send all {count} edits again, \
         with this one fixed."
    )
}

fn line_of(text: &str, at: usize) -> usize {
    text.get(..at)
        .map_or(0, |before| before.matches('\n').count())
        + 1
}

struct Found {
    spans: Vec<Range<usize>>,

    note: Option<String>,

    /// `(old_common_indent, file_common_indent)`，仅在缩进归一化回退匹配时设置。
    reindent: Option<(String, String)>,
}

enum Miss {
    NotFound,

    Ambiguous { lines: Vec<usize>, loose: bool },
}

impl Miss {
    fn explain(&self) -> String {
        match self {
            Miss::Ambiguous { lines, loose } => {
                let listed: Vec<String> = lines
                    .iter()
                    .take(MAX_LISTED)
                    .map(ToString::to_string)
                    .collect();
                let more = lines.len().saturating_sub(MAX_LISTED);
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };

                let all = match loose {
                    true => "",
                    false => ", or set `replace_all` to change every one",
                };
                format!(
                    "`old_text` {}matches {} places, starting at lines {}{more}; add the lines \
                     around the one to change so it matches once{all}",
                    if *loose {
                        "does not match exactly, and loosely "
                    } else {
                        ""
                    },
                    lines.len(),
                    listed.join(", ")
                )
            }
            Miss::NotFound => not_found("the file", false, false),
        }
    }
}

fn not_found(path: &str, changed: bool, near: bool) -> String {
    let what = "`old_text` was not found, not even ignoring trailing whitespace";
    if changed {
        format!(
            "{what}: `{path}` changed since it was last read, so read it again and copy \
             `old_text` from what it holds now"
        )
    } else if near {
        format!("{what}; copy it from the closest text in the file, shown below")
    } else {
        format!("{what}, and nothing in the file is close to it; check the path and the text")
    }
}

struct Near {
    lines: String,

    text: String,
}

fn nearest(text: &str, old: &str) -> Option<Near> {
    let file = Lines::new(text);
    let count = file.spans.len();
    let wanted: Vec<String> = old
        .strip_suffix('\n')
        .unwrap_or(old)
        .split('\n')
        .map(loose_key)
        .collect();
    let size = wanted.len().min(count).max(1);
    let keys: Vec<String> = (0..count)
        .map(|index| loose_key(file.line(index)))
        .collect();

    let compared = size.min(MAX_CLOSEST);
    let mut best: Option<(f64, usize)> = None;
    for start in 0..=count.saturating_sub(size) {
        let score: f64 = wanted
            .iter()
            .zip(keys.iter().skip(start))
            .take(compared)
            .map(|(want, have)| alike(want, have))
            .sum::<f64>()
            / compared as f64;
        if best.is_none_or(|(most, _)| score > most) {
            best = Some((score, start));
        }
    }
    let (score, start) = best?;
    if score < 0.25 {
        return None;
    }
    let shown: Vec<String> = (start..start + size)
        .take(MAX_CLOSEST)
        .map(|index| {
            let cut = excerpt(file.line(index), None, MAX_CLOSEST_CHARS);
            match cut.is_cut() {
                true => format!("{}{CUT_MARK}", cut.kept()),
                false => cut.kept().to_owned(),
            }
        })
        .collect();
    let mut text = shown.join("\n");
    if size > MAX_CLOSEST {
        let _ = write!(text, "\n[… {} more lines]", size - MAX_CLOSEST);
    }
    let lines = match size {
        1 => format!("line {}", start + 1),
        _ => format!("lines {}-{}", start + 1, start + size),
    };
    Some(Near { lines, text })
}

fn alike(one: &str, other: &str) -> f64 {
    let (one, other): (Vec<char>, Vec<char>) = (one.chars().collect(), other.chars().collect());
    let longest = one.len().max(other.len());
    if longest == 0 {
        return 1.0;
    }
    let start = one.iter().zip(&other).take_while(|(a, b)| a == b).count();
    let end = one
        .iter()
        .rev()
        .zip(other.iter().rev())
        .take(one.len().min(other.len()) - start)
        .take_while(|(a, b)| a == b)
        .count();
    (start + end) as f64 / longest as f64
}

fn locate(text: &str, old: &str, replace_all: bool) -> Result<Found, Miss> {
    let exact: Vec<Range<usize>> = text
        .match_indices(old)
        .map(|(start, matched)| start..start + matched.len())
        .collect();
    match exact.len() {
        0 => {}
        count if count == 1 || replace_all => {
            return Ok(Found {
                spans: exact,
                note: None,
                reindent: None,
            });
        }
        _ => {
            return Err(Miss::Ambiguous {
                lines: exact.iter().map(|span| line_of(text, span.start)).collect(),
                loose: false,
            });
        }
    }
    if replace_all {
        return Err(Miss::NotFound);
    }
    let lines = Lines::new(text);
    let wanted: Vec<&str> = old.strip_suffix('\n').unwrap_or(old).split('\n').collect();
    match lines.windows(&wanted).as_slice() {
        [start] => {
            return Ok(Found {
                spans: vec![lines.span(*start, wanted.len(), old.ends_with('\n'))],
                note: Some(
                    "`old_text` matched only after evening out trailing whitespace and quote, dash or \
                     space characters; copy text exactly next time"
                        .to_owned(),
                ),
                reindent: None,
            });
        }
        starts if starts.len() > 1 => {
            return Err(Miss::Ambiguous {
                lines: starts.iter().map(|start| start + 1).collect(),
                loose: true,
            });
        }
        _ => {}
    }
    // 缩进归一化兜底：剥离公共前导空白后唯一匹配，自动将 new_text 重缩进至文件真实层级。
    match lines.windows_dedented(&wanted).as_slice() {
        [] => {}
        [start] => {
            let old_indent = common_indent(&wanted);
            let file_slice: Vec<&str> = (*start..*start + wanted.len())
                .map(|i| lines.line(i))
                .collect();
            let file_indent = common_indent(&file_slice);
            return Ok(Found {
                spans: vec![lines.span(*start, wanted.len(), old.ends_with('\n'))],
                note: Some(
                    "`old_text` matched after normalizing leading indentation; `new_text` was re-indented to match the file"
                        .to_owned(),
                ),
                reindent: Some((old_indent, file_indent)),
            });
        }
        starts => {
            return Err(Miss::Ambiguous {
                lines: starts.iter().map(|start| start + 1).collect(),
                loose: true,
            });
        }
    }
    // Layer 4: EscapeNormalized（纠正模型过度转义的 \n / \t / \" / \' 序列）
    if let Some(unescaped) = unescape_overescaped(old) {
        let hits: Vec<Range<usize>> = text
            .match_indices(&unescaped)
            .map(|(start, matched)| start..start + matched.len())
            .collect();
        match hits.len() {
            1 => {
                return Ok(Found {
                    spans: hits,
                    note: Some(
                        "`old_text` matched after normalizing over-escaped \\n/\\t/\\\" sequences; pass literal characters next time"
                            .to_owned(),
                    ),
                    reindent: None,
                });
            }
            n if n > 1 => {
                return Err(Miss::Ambiguous {
                    lines: hits.iter().map(|span| line_of(text, span.start)).collect(),
                    loose: true,
                });
            }
            _ => {}
        }
    }
    // Layer 5: BlockAnchor（≥3 行时锚定首尾行 + 中间行相似度，单候选 ≥0.55，多候选须 ≥0.70 且领先次优 ≥0.30 防误改）
    if wanted.len() >= 3 {
        let first_anchor = wanted[0].trim();
        let last_anchor = wanted[wanted.len() - 1].trim();
        if first_anchor.len() >= 4 && !last_anchor.is_empty() && lines.spans.len() >= wanted.len() {
            let mut scored: Vec<(f64, usize)> = Vec::new();
            for start in 0..=lines.spans.len() - wanted.len() {
                if lines.line(start).trim() != first_anchor
                    || lines.line(start + wanted.len() - 1).trim() != last_anchor
                {
                    continue;
                }
                let mid_len = wanted.len() - 2;
                let mid_score: f64 = (1..wanted.len() - 1)
                    .map(|off| alike(wanted[off].trim(), lines.line(start + off).trim()))
                    .sum::<f64>()
                    / mid_len as f64;
                scored.push((mid_score, start));
            }
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            match scored.as_slice() {
                [(best, start)] if *best >= 0.55 => {
                    return Ok(Found {
                        spans: vec![lines.span(*start, wanted.len(), old.ends_with('\n'))],
                        note: Some(
                            "`old_text` matched via first/last line anchors with minor middle-line drift; verify resulting diff"
                                .to_owned(),
                        ),
                        reindent: None,
                    });
                }
                [(best, start), (second, _), ..] if *best >= 0.70 && (*best - *second) >= 0.30 => {
                    return Ok(Found {
                        spans: vec![lines.span(*start, wanted.len(), old.ends_with('\n'))],
                        note: Some(
                            "`old_text` matched via first/last line anchors with minor middle-line drift; verify resulting diff"
                                .to_owned(),
                        ),
                        reindent: None,
                    });
                }
                many if many.len() > 1 => {
                    return Err(Miss::Ambiguous {
                        lines: many.iter().map(|(_, start)| start + 1).collect(),
                        loose: true,
                    });
                }
                _ => {}
            }
        }
    }
    Err(Miss::NotFound)
}

fn unescape_overescaped(raw: &str) -> Option<String> {
    if !raw.contains("\\n")
        && !raw.contains("\\t")
        && !raw.contains("\\\"")
        && !raw.contains("\\'")
    {
        return None;
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    let mut changed = false;
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => {
                    out.push('\n');
                    changed = true;
                }
                Some('t') => {
                    out.push('\t');
                    changed = true;
                }
                Some('"') => {
                    out.push('"');
                    changed = true;
                }
                Some('\'') => {
                    out.push('\'');
                    changed = true;
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    changed.then_some(out)
}

fn common_indent(lines: &[&str]) -> String {
    let mut best: Option<&str> = None;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let ws = &line[..ws_len];
        best = Some(match best {
            None => ws,
            Some(prev) => {
                let common: usize = prev
                    .bytes()
                    .zip(ws.bytes())
                    .take_while(|(a, b)| a == b)
                    .count();
                &prev[..common]
            }
        });
    }
    best.unwrap_or_default().to_owned()
}

fn dedent_key(line: &str, indent_len: usize) -> String {
    let stripped = if line.len() >= indent_len && line.is_char_boundary(indent_len) {
        &line[indent_len..]
    } else {
        line.trim_start_matches([' ', '\t'])
    };
    loose_key(stripped)
}

fn reindent_text(new_text: &str, old_indent: &str, target_indent: &str) -> String {
    if old_indent == target_indent {
        return new_text.to_owned();
    }
    let mut out = String::with_capacity(new_text.len() + 32);
    for seg in new_text.split_inclusive('\n') {
        let (body, nl) = match seg.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (seg, ""),
        };
        if body.trim().is_empty() {
            out.push_str(body);
        } else if let Some(rest) = body.strip_prefix(old_indent) {
            out.push_str(target_indent);
            out.push_str(rest);
        } else {
            out.push_str(body);
        }
        out.push_str(nl);
    }
    out
}

/// 将 V4A `apply_patch` 语法（`*** Begin Patch` / `*** Update File:` / 无行号 `@@`）
/// 自动转换为标准 unified diff，兼容两种主流补丁协议。
fn loose_key(line: &str) -> String {
    line.trim_end().chars().map(plain).collect()
}

fn plain(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        c => c,
    }
}

struct Lines<'a> {
    text: &'a str,

    spans: Vec<(Range<usize>, usize)>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let mut spans = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let end = start + line.len();
            let content = end - usize::from(line.ends_with('\n'));
            spans.push((start..content, end));
            start = end;
        }
        Self { text, spans }
    }

    fn line(&self, index: usize) -> &'a str {
        self.spans
            .get(index)
            .and_then(|(content, _)| self.text.get(content.clone()))
            .unwrap_or_default()
    }

    fn windows(&self, wanted: &[&str]) -> Vec<usize> {
        let keys: Vec<String> = (0..self.spans.len())
            .map(|index| loose_key(self.line(index)))
            .collect();
        let wanted: Vec<String> = wanted.iter().map(|line| loose_key(line)).collect();
        if wanted.iter().all(String::is_empty) {
            return Vec::new();
        }
        keys.windows(wanted.len().max(1))
            .enumerate()
            .filter(|(_, window)| *window == wanted.as_slice())
            .map(|(start, _)| start)
            .collect()
    }

    fn windows_dedented(&self, wanted: &[&str]) -> Vec<usize> {
        let w_len = wanted.len();
        if w_len == 0 || w_len > self.spans.len() {
            return Vec::new();
        }
        let wanted_indent = common_indent(wanted).len();
        let wanted_keys: Vec<String> = wanted
            .iter()
            .map(|line| dedent_key(line, wanted_indent))
            .collect();
        if wanted_keys.iter().all(String::is_empty) {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for start in 0..=self.spans.len() - w_len {
            let slice: Vec<&str> = (start..start + w_len).map(|i| self.line(i)).collect();
            let base_indent = common_indent(&slice).len();
            if slice
                .iter()
                .zip(&wanted_keys)
                .all(|(line, want)| dedent_key(line, base_indent) == *want)
            {
                hits.push(start);
            }
        }
        hits
    }

    fn span(&self, start: usize, count: usize, whole_lines: bool) -> Range<usize> {
        let first = self
            .spans
            .get(start)
            .map_or(self.text.len(), |(content, _)| content.start);
        let last = self.spans.get(start + count - 1);
        let end = match last {
            Some((_, with_newline)) if whole_lines => *with_newline,
            Some((content, _)) => content.end,
            None => self.text.len(),
        };
        first..end
    }
}
