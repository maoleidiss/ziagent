use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ziagent_core::message::{ImageMediaType, ToolResultContent};
use ziagent_core::tool::{
    ContentHash, FileRead, FilesRead, KeptEnd, LinesShown, OutputCut, Scope, Tool, ToolContext,
    ToolExecutionError, ToolOutput, Touches, args_schema, content_hash,
};

use crate::documents::{self, doc_kind};
use crate::images::{self, NoImage, is_image_path};
use crate::workspace::{Endings, Root, Stat, Workspace, text_error};
use crate::{
    CHUNK_BYTES, CUT_MARK, DEFAULT_LINES, MAX_BYTES, MAX_LINE_CHARS, MAX_LINES, blocking,
    dispatch_scope, excerpt, line_bytes, shell_path,
};

#[derive(Clone, Debug, Default)]
pub struct Read {
    pub root: Root,

    pub seen: Seen,

    /// Optional session `blobs/` directory so `read(path="blob:<hash>[.artifact]")` works seamlessly.
    pub blobs_dir: Option<PathBuf>,
}

const SEEN_TEXT_BYTES: usize = 1024 * 1024;
const DEFAULT_SCOPE: &str = "direct";

#[derive(Clone, Debug, Default)]
pub struct Seen {
    inner: Arc<Mutex<BTreeMap<String, Files>>>,
    revision: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenSnapshot {
    #[serde(default)]
    pub scopes: BTreeMap<String, BTreeMap<PathBuf, ContentHash>>,
}

const MAX_SEEN_VIEWS_PER_SCOPE: usize = 256;
const MAX_SEEN_HASHES_PER_SCOPE: usize = 2048;
const UNCHANGED_STUB_MIN_BYTES: usize = 2048;

/// 标记一次完整 `read` 视图已被工具产出；仅当运行时把该工具结果真正提交进模型可见历史后，
/// 再由 Harness `on_review_outcome` 钩子写入 `Seen::views`，彻底杜绝 `pre_dispatch` 撤销或中断污染缓存。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadViewDelivered {
    pub scope: String,
    pub path: PathBuf,
    pub first: usize,
    pub limit: usize,
    pub hash: ContentHash,
}

impl ziagent_core::tool::ContextValue for ReadViewDelivered {
    const KEY: &'static str = "ziagent.read_view_delivered";
}

#[derive(Clone, Debug, Default)]
struct Files {
    hashes: HashMap<PathBuf, ContentHash>,

    hash_order: VecDeque<PathBuf>,

    texts: VecDeque<(PathBuf, ContentHash, Arc<str>)>,

    bytes: usize,

    /// 已交付模型的 `(path, first_line, limit) -> ContentHash` 视图缓存，用于未改动重读返回极短 `FILE_UNCHANGED_STUB`。
    views: HashMap<(PathBuf, usize, usize), ContentHash>,
}

impl Files {
    fn record_hash(&mut self, path: &Path, hash: ContentHash) -> bool {
        let changed = self.hashes.get(path) != Some(&hash);
        if !self.hashes.contains_key(path) {
            while self.hashes.len() >= MAX_SEEN_HASHES_PER_SCOPE {
                let Some(oldest) = self.hash_order.pop_front() else {
                    break;
                };
                self.hashes.remove(&oldest);
                self.drop_text(&oldest);
                self.drop_views(&oldest);
            }
            self.hash_order.push_back(path.to_path_buf());
        }
        self.hashes.insert(path.to_path_buf(), hash);
        changed
    }

    fn drop_text(&mut self, path: &Path) {
        let Self { texts, bytes, .. } = self;
        texts.retain(|(kept, _, text)| {
            let same = kept == path;
            if same {
                *bytes -= text.len();
            }
            !same
        });
    }

    fn drop_views(&mut self, path: &Path) {
        self.views.retain(|(kept, _, _), _| kept != path);
    }
}

impl Seen {
    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Acquire)
    }

    fn bump(&self) {
        self.revision.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    pub fn shrink_texts(&self) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for files in all.values_mut() {
            files.texts.clear();
            files.texts.shrink_to_fit();
            files.bytes = 0;
        }
    }

    /// 压缩或观测掩码清掉旧 `read` 输出后必须清空视图缓存，防止模型重读时误返回“已在上下文中”。
    pub fn invalidate_views_scoped(&self, scope: &str) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(files) = all.get_mut(scope) {
            files.views.clear();
        }
    }

    pub fn invalidate_all_views(&self) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for files in all.values_mut() {
            files.views.clear();
        }
    }

    pub fn is_view_unchanged_scoped(
        &self,
        scope: &str,
        path: &Path,
        first: usize,
        limit: usize,
        hash: &ContentHash,
    ) -> bool {
        let all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(scope)
            .and_then(|f| f.views.get(&(path.to_path_buf(), first, limit)))
            .is_some_and(|prev| prev == hash)
    }

    pub fn remember_view_scoped(
        &self,
        scope: &str,
        path: &Path,
        first: usize,
        limit: usize,
        hash: ContentHash,
    ) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let files = all.entry(scope.to_owned()).or_default();
        let key = (path.to_path_buf(), first, limit);
        if files.views.len() >= MAX_SEEN_VIEWS_PER_SCOPE && !files.views.contains_key(&key) {
            files.views.clear();
        }
        files.views.insert(key, hash);
    }

    pub fn fork(&self) -> Self {
        let seen = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self {
            inner: Arc::new(Mutex::new(seen.clone())),
            revision: Arc::new(std::sync::atomic::AtomicU64::new(self.revision())),
        }
    }

    pub fn fork_scope(&self, parent: &str, child: &str) {
        let mut seen = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let cloned = seen.get(parent).cloned().unwrap_or_default();
        seen.insert(child.to_owned(), cloned);
        self.bump();
    }

    pub fn drop_scope(&self, scope: &str) {
        let mut seen = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.remove(scope).is_some() {
            self.bump();
        }
    }

    pub fn saw(&self, path: &Path, hash: ContentHash) {
        self.saw_scoped(DEFAULT_SCOPE, path, hash);
    }

    pub fn saw_scoped(&self, scope: &str, path: &Path, hash: ContentHash) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = all.entry(scope.to_owned()).or_default();
        if seen.record_hash(path, hash) {
            self.bump();
        }
    }

    pub fn saw_whole(&self, path: &Path, text: &str) {
        self.saw_whole_scoped(DEFAULT_SCOPE, path, text);
    }

    pub fn saw_whole_scoped(&self, scope: &str, path: &Path, text: &str) {
        let hash = content_hash(text.as_bytes());
        self.saw_whole_with_hash_scoped(scope, path, text, hash);
    }

    pub fn saw_whole_with_hash_scoped(
        &self,
        scope: &str,
        path: &Path,
        text: &str,
        hash: ContentHash,
    ) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = all.entry(scope.to_owned()).or_default();
        let changed = seen.record_hash(path, hash.clone());
        if changed {
            seen.drop_views(path);
        } else if seen.texts.iter().any(|(p, h, _)| p == path && h == &hash) {
            return;
        }
        seen.drop_text(path);
        let Files { texts, bytes, .. } = seen;
        if text.len() <= SEEN_TEXT_BYTES {
            while *bytes + text.len() > SEEN_TEXT_BYTES
                && let Some((_, _, old)) = texts.pop_front()
            {
                *bytes -= old.len();
            }
            *bytes += text.len();
            texts.push_back((path.to_path_buf(), hash, Arc::from(text)));
        }
        if changed {
            self.bump();
        }
    }

    pub fn forget(&self, path: &Path) {
        self.forget_scoped(DEFAULT_SCOPE, path);
    }

    pub fn forget_scoped(&self, scope: &str, path: &Path) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = all.get_mut(scope) {
            let removed = seen.hashes.remove(path).is_some();
            if removed {
                seen.hash_order.retain(|p| p != path);
            }
            seen.drop_text(path);
            seen.drop_views(path);
            if removed {
                self.bump();
            }
        }
    }

    pub fn hash(&self, path: &Path) -> Option<ContentHash> {
        self.hash_scoped(DEFAULT_SCOPE, path)
    }

    pub fn hash_scoped(&self, scope: &str, path: &Path) -> Option<ContentHash> {
        let all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(scope)?.hashes.get(path).cloned()
    }

    pub fn text(&self, path: &Path) -> Option<(ContentHash, Arc<str>)> {
        self.text_scoped(DEFAULT_SCOPE, path)
    }

    pub fn text_scoped(&self, scope: &str, path: &Path) -> Option<(ContentHash, Arc<str>)> {
        let all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = all.get(scope)?;
        let last = seen.hashes.get(path)?;
        seen.texts
            .iter()
            .find(|(kept, hash, _)| kept == path && hash == last)
            .map(|(_, hash, text)| (hash.clone(), text.clone()))
    }

    pub fn export_snapshot(&self) -> SeenSnapshot {
        let all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let scopes = all
            .iter()
            .filter(|(_, files)| !files.hashes.is_empty())
            .map(|(scope, files)| {
                let hashes = files
                    .hashes
                    .iter()
                    .map(|(p, h)| (p.clone(), h.clone()))
                    .collect();
                (scope.clone(), hashes)
            })
            .collect();
        SeenSnapshot { scopes }
    }

    pub fn import_snapshot(&self, snapshot: SeenSnapshot) {
        let mut all = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut any = false;
        for (scope, hashes) in snapshot.scopes {
            let entry = all.entry(scope).or_default();
            for (path, hash) in hashes {
                if !entry.hashes.contains_key(&path) {
                    entry.record_hash(&path, hash);
                    any = true;
                }
            }
        }
        if any {
            self.bump();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadArgs {
    pub path: String,

    #[schemars(range(min = 1))]
    pub offset: Option<usize>,

    /// Lines to return (default 200, max 800; use targeted offset+limit after search/outline).
    #[schemars(range(min = 1, max = 800))]
    pub limit: Option<usize>,
    /// Directory depth (1–64, default 1).
    pub depth: Option<usize>,
    pub glob: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    /// Return plain text without line numbers or footers.
    #[serde(default)]
    pub raw: bool,
}

impl ReadArgs {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            offset: None,
            limit: None,
            depth: None,
            glob: None,
            hidden: false,
            raw: false,
        }
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = Some(depth);
        self
    }
    pub fn glob(mut self, glob: impl Into<String>) -> Self {
        self.glob = Some(glob.into());
        self
    }
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }

    pub fn lines(mut self, offset: usize, limit: usize) -> Self {
        self.offset = Some(offset);
        self.limit = Some(limit);
        self
    }

    pub fn show(&self, text: &str) -> String {
        let (first, limit) = self.span();
        lines_from(text, first, limit, MAX_BYTES).0
    }

    fn span(&self) -> (usize, usize) {
        let first = self.offset.unwrap_or(1).max(1);
        (first, self.limit.unwrap_or(DEFAULT_LINES).min(MAX_LINES))
    }
}

impl Tool for Read {
    const NAME: &'static str = "read";
    type Args = ReadArgs;
    type Output = ToolOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Read text (default 200 lines, max 800, 48 KB cap), images, PDF/Office documents, or directory listings (depth 1–64). Example: {path:'src/lib.rs', offset:1, limit:50} returns numbered lines; page with offset for large files. Up to ~10-12 files that must be read closely: issue them as native read calls in ONE turn. Inside a ptc script use tools.read (numbered lines, same as here) and echo excerpts with text(); tools.readRaw is the un-numbered raw variant meant for JS-side scanning, not for reading into context. Locate spans via search/outline first and read targeted offset+limit slices rather than whole large files. Also accepts `blob:` artifact refs directly (per-session; if not found, locate the ref via `artifact` recall/list). Updates write/edit baseline.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<ReadArgs>()
    }

    fn annotations(&self) -> ziagent_core::completion::ToolAnnotations {
        ziagent_core::completion::ToolAnnotations::default()
            .with_read_only(true)
            .with_open_world(false)
    }

    fn footprint(&self, args: &ReadArgs) -> Touches {
        Touches::Reads(Scope::Paths(vec![self.root.resolve(&args.path)]))
    }

    async fn call(
        &self,
        context: &mut ToolContext,
        args: ReadArgs,
    ) -> Result<ToolOutput, ToolExecutionError> {
        if args.path.trim().is_empty() {
            return Err(ToolExecutionError::invalid_args(
                "path must not be empty; provide a file path, a directory, or a blob: reference",
            ));
        }
        if args.offset == Some(0) {
            return Err(ToolExecutionError::invalid_args(
                "offset counts lines from 1; give 1 or more, or leave it out",
            ));
        }
        if let Some(blob_tail) = args.path.trim().strip_prefix("blob:") {
            let Some(blobs_dir) = &self.blobs_dir else {
                return Err(ToolExecutionError::not_found(
                    "blob artifact store is unavailable; use `artifact` tool instead",
                ));
            };
            let name = blob_tail.trim();
            if name.is_empty()
                || name.contains('/')
                || name.contains('\\')
                || name.contains("..")
            {
                return Err(ToolExecutionError::invalid_args(format!(
                    "invalid blob artifact ref: {}",
                    args.path
                )));
            }
            let file_name = if name.contains('.') {
                name.to_owned()
            } else {
                format!("{name}.artifact")
            };
            let blob_path = blobs_dir.join(&file_name);
            let bytes = tokio::fs::read(&blob_path).await.map_err(|_| {
                ToolExecutionError::not_found(format!(
                    "artifact not found: {} (blob refs are per-session and may have been pruned; use the `artifact` tool with action='list' or 'recall' to locate the owning session/ref, then read that ref)",
                    args.path
                ))
            })?;
            let raw_text = String::from_utf8_lossy(&bytes);
            // If blob is a wrapped ZiAgent tool-result JSON, unwrap inner text when readable.
            let decoded: std::borrow::Cow<'_, str> = serde_json::from_str::<serde_json::Value>(&raw_text)
                .ok()
                .and_then(|v| {
                    v.get("output")
                        .and_then(|o| o.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| item.get("text").and_then(|t| t.as_str()))
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .filter(|s| !s.is_empty())
                })
                .map(std::borrow::Cow::Owned)
                .unwrap_or(raw_text);
            let (first, limit) = args.span();
            let text = if args.raw {
                decoded
                    .lines()
                    .skip(first.saturating_sub(1))
                    .take(limit)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                lines_from(&decoded, first, limit, MAX_BYTES).0
            };
            return Ok(ToolOutput::text(text));
        }
        let path = self.root.place(&args.path)?;
        if matches!(self.root.workspace.stat(&path), Ok(Stat::Dir)) {
            let workspace = self.root.workspace.clone();
            let (text, listed, cut) =
                blocking(move || crate::list::list(&*workspace, &path, &args)).await?;
            context.insert_result(listed)?;
            if let Some(cut) = cut {
                context.insert_result(cut)?;
            }
            return Ok(ToolOutput::text(text));
        }

        let shown = crate::clean_path_str(&path.to_string_lossy()).to_owned();

        let image = is_image_path(&path) || is_image_path(Path::new(&args.path));
        let document = doc_kind(&path).or_else(|| doc_kind(Path::new(&args.path)));
        let workspace = self.root.workspace.clone();
        let seen = self.seen.clone();
        let scope = dispatch_scope(context);
        let is_ptc = context
            .scope::<ziagent_core::serve::DispatchContext>()
            .is_some_and(|c| c.purpose.as_deref() == Some("ptc_call"));
        let (output, read, delivered_view) = blocking(move || {
            if image {
                match images::image(workspace.as_ref(), &path) {
                    Ok(image) => {
                        let read = FileRead::new(&shown, content_hash(&image.bytes));
                        let output = ToolOutput::content(vec![
                            ToolResultContent::text(format!(
                                "{shown}: a {} image of {} KB",
                                name(&image.media_type),
                                image.bytes.len().div_ceil(1024)
                            )),
                            ToolResultContent::image_base64(
                                image.base64(),
                                Some(image.media_type),
                                None,
                            ),
                        ])?;
                        return Ok((output, read, None));
                    }
                    Err(large @ NoImage::TooLarge(_)) => {
                        return Err(ToolExecutionError::invalid_args(format!(
                            "{shown}: {large}"
                        )));
                    }
                    Err(NoImage::Read(error)) => return Err(text_error(&shown, error)),

                    Err(NoImage::Other) => {}
                }
            }
            if let Some(kind) = document {
                let (output, read) = documents::read_document(workspace.as_ref(), &path, &shown, kind, &args)?;
                return Ok((output, read, None));
            }
            if let Some((output, read)) = media_metadata_summary(workspace.as_ref(), &path, &shown)? {
                return Ok((output, read, None));
            }
            let (first, limit) = if is_ptc && args.raw {
                let first = args.offset.unwrap_or(1).max(1);
                let limit = args
                    .limit
                    .unwrap_or(crate::PTC_RAW_MAX_LINES)
                    .min(crate::PTC_RAW_MAX_LINES);
                (first, limit)
            } else {
                args.span()
            };
            let excerpt = workspace
                .excerpt(&path, first, limit)
                .map_err(|error| text_error(&shown, error))?;
            let asked = excerpt.text.lines().take(limit).collect();
            let endings = excerpt.endings;
            let bom = excerpt.bom;
            let byte_cap = if is_ptc && args.raw {
                crate::PTC_RAW_MAX_BYTES
            } else {
                MAX_BYTES
            };
            let (mut output, lines) = if args.raw {
                show_raw(asked, first, excerpt.total, byte_cap)
            } else {
                show(
                    asked,
                    first,
                    excerpt.total,
                    byte_cap,
                    Some(&shown),
                    endings,
                    bom,
                )
            };
            if let Some(enc) = excerpt.encoding {
                if !output.ends_with('\n') && !output.is_empty() {
                    output.push('\n');
                }
                output.push_str(&format!("[decoded from {enc}; read-only — write/edit require UTF-8]\n"));
            }
            let hash = excerpt.hash;
            let unchanged_stub = !args.raw
                && !is_ptc
                && output.len() >= UNCHANGED_STUB_MIN_BYTES
                && seen.is_view_unchanged_scoped(&scope, &path, first, limit, &hash);

            let whole = if let Some(whole) = excerpt.whole.as_deref() {
                (!bom || content_hash(whole.as_bytes()) == hash).then_some(whole)
            } else if first == 1 && excerpt.total <= limit && !bom {
                Some(excerpt.text.as_str())
            } else {
                None
            };
            match whole {
                Some(whole) => seen.saw_whole_with_hash_scoped(&scope, &path, whole, hash.clone()),
                None => seen.saw_scoped(&scope, &path, hash.clone()),
            }
            let delivered_view = (!args.raw
                && !is_ptc
                && !unchanged_stub
                && output.len() >= UNCHANGED_STUB_MIN_BYTES)
                .then(|| ReadViewDelivered {
                    scope: scope.clone(),
                    path: path.clone(),
                    first,
                    limit,
                    hash: hash.clone(),
                });
            let final_output = if unchanged_stub {
                let last_line = lines.first.saturating_add(lines.count.saturating_sub(1));
                let short_hash = hash.0.get(..8).unwrap_or(&hash.0);
                format!(
                    "[FILE_UNCHANGED_STUB: `{shown}` lines {}-{last_line} of {} (sha256:{short_hash}) unchanged since last read in this session; pass `raw: true` to force full re-read]",
                    lines.first, lines.total
                )
            } else {
                output
            };
            let read = FileRead::new(shown, hash).with_lines(lines);
            Ok::<_, ToolExecutionError>((ToolOutput::text(final_output), read, delivered_view))
        })
        .await?;
        let cut = read.lines.and_then(cut_of);
        let ui_meta = serde_json::json!({
            "path": read.path,
            "unchanged_stub": output.as_text().is_some_and(|t| t.starts_with("[FILE_UNCHANGED_STUB:")),
            "lines_first": read.lines.map(|l| l.first),
            "lines_count": read.lines.map(|l| l.count),
            "lines_total": read.lines.map(|l| l.total),
        });
        let _ = context.insert_result(ziagent_core::tool::UiMetadata(ui_meta));
        if let Some(view) = delivered_view {
            let _ = context.insert_result(view);
        }
        context.insert_result(FilesRead(vec![read]))?;
        if let Some(cut) = cut {
            context.insert_result(cut)?;
        }
        Ok(output)
    }
}

fn cut_of(lines: LinesShown) -> Option<OutputCut> {
    let from_first = lines.total.checked_sub(lines.first.saturating_sub(1))?;
    (lines.count < from_first).then_some(OutputCut {
        kept: KeptEnd::Start,
        kept_lines: lines.count,
        total_lines: from_first,
        spill: None,
    })
}

pub fn show_lines(text: &str, first: usize, limit: usize, max_bytes: usize) -> String {
    lines_from(text, first, limit, max_bytes).0
}

fn lines_from(text: &str, first: usize, limit: usize, max_bytes: usize) -> (String, LinesShown) {
    let first = first.max(1);
    let bom = text.starts_with('\u{feff}');
    let clean = if first <= 1 {
        text.strip_prefix('\u{feff}').unwrap_or(text)
    } else {
        text
    };
    let asked = clean.lines().skip(first - 1).take(limit).collect();
    let endings = Some(Endings::of(text));
    show(asked, first, text.lines().count(), max_bytes, None, endings, bom)
}

fn show_raw(asked: Vec<&str>, first: usize, total: usize, max_bytes: usize) -> (String, LinesShown) {
    let mut out = String::new();
    let mut shown = 0usize;
    for (idx, line) in asked.iter().enumerate() {
        let extra = usize::from(idx > 0);
        if shown > 0 && out.len() + extra + line.len() > max_bytes {
            break;
        }
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
        shown += 1;
    }
    (out, LinesShown { first, count: shown, total })
}

fn show(
    asked: Vec<&str>,
    first: usize,
    total: usize,
    max_bytes: usize,
    path: Option<&str>,
    endings: Option<Endings>,
    bom: bool,
) -> (String, LinesShown) {
    let max_line = first.saturating_add(asked.len().saturating_sub(1)).max(1);
    let num_width = max_line.to_string().len();
    let prefix_bytes = num_width + 4; // "{:>w$}│ " ('│' is 3 UTF-8 bytes)
    let width = width(&asked, max_bytes, prefix_bytes);
    let mut out = String::new();
    let mut shown = 0;
    let mut cut = 0;

    let mut first_cut = None;
    for (at, line) in asked.iter().enumerate() {
        let kept = excerpt(line, None, width).kept();
        let clipped = kept.len() < line.len();
        let mark = if clipped { CUT_MARK.len() } else { 0 };

        if shown > 0 && out.len() + prefix_bytes + kept.len() + mark + 1 > max_bytes {
            break;
        }
        let _ = write!(out, "{:>w$}│ ", first + at, w = num_width);
        out.push_str(kept);
        if clipped {
            out.push_str(CUT_MARK);
            cut += 1;
            first_cut = first_cut.or(Some((first + at, kept.len(), line.len())));
        }
        out.push('\n');
        shown += 1;
    }
    let last = first - 1 + shown;
    if cut > 0 {
        let _ = write!(
            out,
            "[{cut} {} cut at {width} characters{}",
            if cut == 1 { "line was" } else { "lines were" },
            if width < MAX_LINE_CHARS {
                format!(
                    " to fit {} KB; a smaller limit shows more of each",
                    max_bytes / 1024
                )
            } else {
                String::new()
            }
        );
        if let (Some(path), Some((number, kept, bytes))) = (path.and_then(shell_path), first_cut) {
            out.push_str(&read_on(&path, cut, number, kept, bytes));
        }
        out.push_str("]\n");
    }
    if last < total {
        let full = shown < asked.len();
        let _ = writeln!(
            out,
            "[{} more lines; read on with offset {}{}]",
            total - last,
            last + 1,
            if full {
                format!(", as this read reached its {} KB", max_bytes / 1024)
            } else {
                String::new()
            }
        );
    }
    match endings {
        Some(Endings::Crlf) => out.push_str("[CRLF line endings; edit keeps them]\n"),
        Some(Endings::Mixed) => {
            out.push_str("[mixed line endings: some lines end in CRLF, the others in LF]\n");
        }
        Some(Endings::Lf) | None => {}
    }
    if bom {
        out.push_str("[UTF-8 BOM; edit keeps it]\n");
    }
    if total == 0 {
        out.push_str("[empty file]\n");
    } else if first > total {
        out.push_str(&format!(
            "[offset {first} is past the end: the file has {total} lines]\n"
        ));
    }
    (
        out,
        LinesShown {
            first,
            count: shown,
            total,
        },
    )
}

fn name(media_type: &ImageMediaType) -> &'static str {
    match media_type {
        ImageMediaType::PNG => "PNG",
        ImageMediaType::JPEG => "JPEG",
        ImageMediaType::GIF => "GIF",
        ImageMediaType::WEBP => "WebP",
        ImageMediaType::HEIC => "HEIC",
        ImageMediaType::HEIF => "HEIF",
        ImageMediaType::SVG => "SVG",
    }
}

fn media_metadata_summary(
    workspace: &dyn Workspace,
    path: &Path,
    shown: &str,
) -> Result<Option<(ToolOutput, FileRead)>, ToolExecutionError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let category = match ext.as_str() {
        "heic" | "heif" | "avif" | "tif" | "tiff" => "image container",
        "mp4" | "mov" | "webm" | "mkv" | "avi" | "mpeg" | "mpg" | "m4v" | "3gp" => "video",
        "mp3" | "wav" | "m4a" | "ogg" | "flac" | "aac" | "aiff" => "audio",
        _ => return Ok(None),
    };
    let head = workspace
        .read(path, 64)
        .map_err(|error| text_error(shown, error))?;
    let sig = if head.bytes.starts_with(b"RIFF") && head.bytes.get(8..12) == Some(b"WAVE") {
        "RIFF/WAVE"
    } else if head.bytes.starts_with(b"RIFF") && head.bytes.get(8..12) == Some(b"AVI ") {
        "RIFF/AVI"
    } else if head.bytes.starts_with(b"ID3") || (head.bytes.len() >= 2 && head.bytes[0] == 0xFF && (head.bytes[1] & 0xE0) == 0xE0) {
        "MP3/MPEG audio"
    } else if head.bytes.starts_with(b"OggS") {
        "Ogg"
    } else if head.bytes.starts_with(b"fLaC") {
        "FLAC"
    } else if head.bytes.get(4..8) == Some(b"ftyp") {
        "ISO BMFF (MP4/MOV/HEIF/AVIF)"
    } else if head.bytes.starts_with(b"\x1A\x45\xDF\xA3") {
        "Matroska/WebM"
    } else if head.bytes.starts_with(b"II*\0") || head.bytes.starts_with(b"MM\0*") {
        "TIFF"
    } else {
        "binary media"
    };
    let hash = content_hash(&head.bytes);
    let size_kb = head.size.div_ceil(1024);
    let msg = format!(
        "{shown}: {category} (.{ext}, {size_kb} KB, detected {sig}). Use `bash` (e.g. `ffprobe`, `ffmpeg`, or Python) to inspect metadata, extract frames, or transcode."
    );
    Ok(Some((ToolOutput::text(msg), FileRead::new(shown, hash))))
}

fn read_on(path: &str, cut: usize, number: usize, kept: usize, bytes: usize) -> String {
    let which = match cut {
        1 => format!("line {number}"),
        _ => format!("the first, line {number},"),
    };
    let from = kept + 1;
    let to = bytes.min(kept + CHUNK_BYTES);
    let next = match to < bytes {
        true => format!(
            "the next {CHUNK_BYTES} bytes, and `cut -b {}-{}` the ones after",
            to + 1,
            bytes.min(to + CHUNK_BYTES)
        ),
        false => format!("the remaining {} bytes", to - kept),
    };
    format!(
        "; {which} shows {kept} of its {bytes} bytes: in `bash`, {} shows {next}",
        line_bytes(path, number, from, to)
    )
}

fn width(asked: &[&str], max_bytes: usize, prefix_bytes: usize) -> usize {
    let size = |width: usize| -> usize {
        asked
            .iter()
            .map(|line| {
                let kept = excerpt(line, None, width).kept();
                let mark = if kept.len() < line.len() {
                    CUT_MARK.len()
                } else {
                    0
                };
                prefix_bytes + kept.len() + mark + 1
            })
            .sum()
    };
    if size(MAX_LINE_CHARS) <= max_bytes {
        return MAX_LINE_CHARS;
    }
    // Readability floor: never shrink every line to a stub width just to
    // fit the line count. If even 240-char lines overflow the byte budget,
    // keep full lines and let show() stop early with an offset footer —
    // intact lines paged by offset beat 800 lines clipped mid-token.
    const READABLE_FLOOR: usize = 240;
    if size(READABLE_FLOOR) > max_bytes {
        return MAX_LINE_CHARS;
    }
    let (mut low, mut high) = (READABLE_FLOOR, MAX_LINE_CHARS);
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if size(middle) <= max_bytes {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}
