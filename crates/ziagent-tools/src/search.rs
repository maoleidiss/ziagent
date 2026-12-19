#[path = "search/index.rs"]
mod index;
#[path = "search/parallel.rs"]
mod parallel;
#[path = "search/rank.rs"]
mod rank;
#[path = "search/structure.rs"]
mod structure;

use std::fmt;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::tool::{
    ContextValue, FileRead, Scope, Tool, ToolContext, ToolExecutionError, Touches, args_schema,
};

pub use index::SearchIndex;

use crate::documents::{doc_kind, extract_search_text};
use crate::fs::{listed, shown, unread};
use crate::workspace::{Listing, Observation, Root, Workspace};
use crate::blocking;

use parallel::{finalize_mode_output, find_local_parallel, scan_text_file};

pub const MAX_MATCHES: usize = 400;

pub const MAX_FILES: usize = 2000;
const MAX_LINE: usize = 600;
const SEARCH_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONTEXT_LINES: usize = 5;
const MAX_COLLECT_GREP: usize = 6000;
const MAX_HITS_PER_FILE: usize = 64;
const MAX_RANKED_CANDIDATES: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Grep,
    Ranked,
    Symbol,
    Outline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExpandMode {
    #[default]
    Line,
    Function,
}

#[derive(Clone, Debug, Default)]
pub struct Search {
    pub root: Root,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    #[serde(default)]
    pub pattern: String,
    /// Multi-query terms; enables BM25+RRF ranked fusion.
    #[serde(default)]
    pub queries: Option<Vec<String>>,
    #[serde(default)]
    pub mode: Option<SearchMode>,
    /// Set to "function" to return deduplicated enclosing functions/sections.
    #[serde(default)]
    pub expand: Option<ExpandMode>,
    pub path: Option<String>,
    pub glob: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub files: bool,
    /// Match relative file paths/names only without reading contents.
    #[serde(default)]
    pub filenames: bool,
    #[serde(default)]
    pub case_insensitive: bool,
    #[schemars(range(max = 5))]
    pub context_lines: Option<usize>,
    #[schemars(range(min = 1, max = 200))]
    #[serde(default)]
    pub max_results: Option<usize>,
    /// Also extract and search .pdf/.docx/.pptx/.xlsx files.
    #[serde(default)]
    pub include_docs: bool,
}

impl SearchArgs {
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            queries: None,
            mode: None,
            expand: None,
            path: None,
            glob: None,
            hidden: false,
            files: false,
            filenames: false,
            case_insensitive: false,
            context_lines: None,
            max_results: None,
            include_docs: false,
        }
    }

    pub fn queries<I, S>(mut self, queries: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.queries = Some(queries.into_iter().map(Into::into).collect());
        self
    }

    pub fn mode(mut self, mode: SearchMode) -> Self {
        self.mode = Some(mode);
        self
    }

    pub fn expand(mut self, expand: ExpandMode) -> Self {
        self.expand = Some(expand);
        self
    }

    pub fn max_results(mut self, max_results: usize) -> Self {
        self.max_results = Some(max_results);
        self
    }

    pub fn include_docs(mut self) -> Self {
        self.include_docs = true;
        self
    }

    pub fn files(mut self) -> Self {
        self.files = true;
        self
    }

    pub fn filenames(mut self) -> Self {
        self.filenames = true;
        self
    }

    pub fn in_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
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

    pub fn case_insensitive(mut self) -> Self {
        self.case_insensitive = true;
        self
    }

    pub fn context_lines(mut self, lines: usize) -> Self {
        self.context_lines = Some(lines);
        self
    }

    pub fn listing(&self) -> Listing {
        let path_hidden = self.path.as_deref().is_some_and(|p| {
            p.split(['/', '\\'])
                .any(|part| part.starts_with('.') && part != "." && part != "..")
        });
        Listing::from_options(self.hidden || path_hidden, self.glob.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    #[serde(serialize_with = "lossy")]
    pub path: PathBuf,

    pub line: usize,

    pub text: String,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<(usize, String)>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<(usize, String)>,
}

impl fmt::Display for Hit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = self.path.to_string_lossy();
        let p = crate::clean_path_str(&p);
        for (line, text) in &self.before {
            writeln!(f, "{p}-{line}- {text}")?;
        }
        write!(f, "{p}:{}: {}", self.line, self.text)?;
        for (line, text) in &self.after {
            write!(f, "\n{p}-{line}- {text}")?;
        }
        Ok(())
    }
}

fn lossy<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    let raw = path.to_string_lossy();
    serializer.serialize_str(crate::clean_path_str(&raw))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub hits: Vec<Hit>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<PathBuf>,

    pub stopped: bool,

    #[serde(default)]
    pub files: Vec<FileRead>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Unread>,

    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped: usize,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatted: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_limit: Option<usize>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    #[serde(serialize_with = "lossy")]
    pub path: PathBuf,

    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SearchHits(pub Found);

impl ContextValue for SearchHits {
    const KEY: &'static str = "search_hits";
}

impl Tool for Search {
    const NAME: &'static str = "search";
    type Args = SearchArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Search local code and docs: default regex grep; queries for BM25+RRF ranking; expand=\"function\" for full enclosing blocks; mode=\"symbol\" or \"outline\"; files/filenames for paths; include_docs for PDF/Office. Examples: {pattern:'fn main', glob:'*.rs'} regex grep; {queries:['stream','provider']} ranked; {mode:'outline', path:'src/lib.rs'} structure. Returns 'path:line:text' lines (or a filename list / symbol outline). For literal text containing brackets, escape them or use queries ranked mode. Safe for concurrent multi-query calls in one turn.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<SearchArgs>()
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default()
            .with_read_only(true)
            .with_open_world(false)
    }

    fn footprint(&self, args: &SearchArgs) -> Touches {
        if args.path.is_none() {
            return Touches::Reads(Scope::Anything);
        }
        let resolved = self.root.resolve(args.path.as_deref().unwrap_or("."));
        if resolved == self.root.resolve(".")
            || std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir())
        {
            return Touches::Reads(Scope::Anything);
        }
        Touches::Reads(Scope::Paths(vec![resolved]))
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        mut args: SearchArgs,
    ) -> Result<String, ToolExecutionError> {
        let has_queries = args
            .queries
            .as_ref()
            .is_some_and(|q| q.iter().any(|s| !s.trim().is_empty()));
        let effective = effective_mode(&args);
        if args.pattern.is_empty() && !has_queries && !args.files && !args.filenames {
            match effective {
                SearchMode::Outline | SearchMode::Symbol => {}
                SearchMode::Ranked => {
                    return Err(ToolExecutionError::invalid_args(
                        "ranked mode requires pattern or queries",
                    ));
                }
                SearchMode::Grep => {
                    if args.glob.is_none() {
                        return Err(ToolExecutionError::invalid_args(
                            "provide pattern, queries, mode=\"outline\"/\"symbol\", glob, files=true, or filenames=true",
                        ));
                    }
                    args.files = true;
                }
            }
        }
        if args.context_lines.is_some_and(|n| n > MAX_CONTEXT_LINES) {
            return Err(ToolExecutionError::invalid_args(
                "context_lines cannot exceed 5",
            ));
        }
        let path = args.path.as_deref().unwrap_or(".");
        self.root.place(path)?;
        let joined = self.root.workspace.join(
            self.root.base.as_deref().unwrap_or(Path::new("")),
            Path::new(path),
        );
        let given = Path::new(path);
        let base = (given.is_relative() && !given.starts_with("~"))
            .then(|| self.root.base.clone())
            .flatten();
        args.path = Some(joined.to_string_lossy().into_owned());
        let workspace = self.root.workspace.clone();
        let display_base = base.clone();
        let mut found = blocking(move || {
            find_inner(
                &*workspace,
                &args,
                SearchIndex::shared(),
                display_base.as_deref(),
            )
        })
        .await?;
        if let Some(base) = &base {
            let paths = found.hits.iter_mut().map(|hit| &mut hit.path);
            let unread = found.unread.iter_mut().map(|unread| &mut unread.path);
            for path in paths.chain(&mut found.names).chain(unread) {
                if let Ok(below) = path.strip_prefix(base)
                    && !below.as_os_str().is_empty()
                {
                    *path = shown(below);
                }
            }
        }
        Ok(render(&found))
    }
}

fn effective_mode(args: &SearchArgs) -> SearchMode {
    if args.files || args.filenames {
        return SearchMode::Grep;
    }
    if let Some(mode) = args.mode {
        return mode;
    }
    if args
        .queries
        .as_ref()
        .is_some_and(|q| q.iter().any(|s| !s.trim().is_empty()))
    {
        return SearchMode::Ranked;
    }
    SearchMode::Grep
}

fn docs_enabled(args: &SearchArgs) -> bool {
    if args.include_docs {
        return true;
    }
    args.glob.as_deref().is_some_and(|g| {
        let lower = g.to_ascii_lowercase();
        lower.contains(".pdf")
            || lower.contains(".docx")
            || lower.contains(".pptx")
            || lower.contains(".xlsx")
    })
}

pub fn render(found: &Found) -> String {
    if let Some(formatted) = &found.formatted {
        return append_footer(formatted.clone(), found);
    }
    let (mut lines, stop): (Vec<String>, _) = match found.names.is_empty() {
        true => (
            found.hits.iter().map(Hit::to_string).collect(),
            match found.user_limit {
                Some(limit) if found.hits.len() <= limit => {
                    format!("[stopped at max_results={limit} matches]")
                }
                _ => format!("[stopped at internal cap {MAX_MATCHES} matches]"),
            },
        ),
        false => (
            found
                .names
                .iter()
                .map(|name| crate::clean_path_str(&name.to_string_lossy()).to_owned())
                .collect(),
            format!("[stopped at {MAX_FILES} files; narrow the search with path or glob]"),
        ),
    };
    if lines.is_empty() && found.unread.is_empty() && found.skipped == 0 {
        return "No matches. Try a shorter pattern, a wider path/glob, or ranked mode.".to_owned();
    }
    if lines.is_empty() {
        lines.push("No matches in the files read.".to_owned());
    }
    if found.stopped {
        lines.push(stop);
    }
    append_footer(lines.join("\n"), found)
}

fn append_footer(mut body: String, found: &Found) -> String {
    let mut extras = Vec::new();
    if found.skipped > 0 {
        let (files, mb) = (found.skipped, SEARCH_MAX_FILE_BYTES / 1024 / 1024);
        let files = if files == 1 {
            "1 file".to_owned()
        } else {
            format!("{files} files")
        };
        #[cfg(windows)]
        let binary_hint = "`bash` with `rg -a` or `Select-String` searches them";
        #[cfg(not(windows))]
        let binary_hint = "`bash` with `grep -a` searches them";
        extras.push(format!(
            "[skipped {files}: larger than {mb} MB, not a regular file, or not text; {binary_hint}]"
        ));
    }
    if !found.unread.is_empty() {
        let unread_paths = found.unread.iter().map(|unread| {
            (
                crate::clean_path_str(&unread.path.to_string_lossy()).to_owned(),
                unread.error.clone(),
            )
        });
        extras.push(unread(
            unread_paths,
            ["it was not searched", "they were not searched"],
        ));
    }
    if !extras.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&extras.join("\n"));
    }
    body
}

pub fn find(workspace: &dyn Workspace, args: &SearchArgs) -> Result<Found, ToolExecutionError> {
    find_inner(workspace, args, SearchIndex::shared(), None)
}

fn display_rel(path: &Path, display_base: Option<&Path>) -> PathBuf {
    let w = walked(path);
    if let Some(base) = display_base
        && let Ok(below) = w.strip_prefix(base)
        && !below.as_os_str().is_empty()
    {
        return shown(below);
    }
    w.to_path_buf()
}

fn find_inner(
    workspace: &dyn Workspace,
    args: &SearchArgs,
    index: &SearchIndex,
    display_base: Option<&Path>,
) -> Result<Found, ToolExecutionError> {
    if args.context_lines.is_some_and(|n| n > MAX_CONTEXT_LINES) {
        return Err(ToolExecutionError::invalid_args(
            "context_lines cannot exceed 5",
        ));
    }
    let mode = effective_mode(args);
    let query_specs = rank::build_query_specs(args).map_err(ToolExecutionError::invalid_args)?;
    let pattern = RegexBuilder::new(&args.pattern)
        .case_insensitive(args.case_insensitive)
        .build()
        .map_err(|error| ToolExecutionError::invalid_args(format!("bad pattern: {error}; pattern is a regex — escape literal brackets/parens (e.g. \\[), or switch to queries=[...] ranked mode for literal terms")))?;
    let literal = literal_needle(&args.pattern, args.case_insensitive);
    let whole = if literal.is_some() {
        None
    } else {
        whole_text(&args.pattern, args.case_insensitive)
    };
    let root = args.path.as_deref().unwrap_or(".");
    if workspace.is_local() {
        return find_local_parallel(
            workspace,
            Path::new(root),
            args,
            mode,
            &query_specs,
            &pattern,
            literal.as_deref(),
            whole.as_ref(),
            index,
            display_base,
        );
    }

    // Non-local (virtual) workspace fallback
    let listed = listed(
        workspace,
        Path::new(root),
        args.glob.as_deref(),
        args.listing(),
    )?;
    let mut found = Found::default();
    found.unread = listed
        .failed
        .into_iter()
        .map(|(path, error)| Unread::of(&path, &error))
        .collect();
    let files = listed.files;
    if args.filenames || (args.files && args.pattern.is_empty()) {
        for file in files {
            let walked_path = walked(&file);
            if args.filenames && !args.pattern.is_empty() {
                let text = walked_path.to_string_lossy().replace('\\', "/");
                if !pattern.is_match(&text) {
                    continue;
                }
            }
            found.names.push(walked_path.to_path_buf());
            if found.names.len() == MAX_FILES {
                found.stopped = true;
                break;
            }
        }
        sort_found(&mut found);
        return Ok(found);
    }

    let allow_docs = docs_enabled(args);
    let context_lines = args.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES);
    let mut candidates = Vec::new();
    let mut symbol_files = Vec::new();
    let mut outlines = Vec::new();
    let finder = literal.as_deref().map(memchr::memmem::Finder::new);

    for file in &files {
        let fast_finder = if mode == SearchMode::Grep && args.expand != Some(ExpandMode::Function) {
            finder.as_ref()
        } else {
            None
        };
        let Some(text) = read_searchable_text(
            workspace,
            file,
            allow_docs,
            fast_finder,
            &mut found,
        ) else {
            continue;
        };
        if mode == SearchMode::Grep && args.expand != Some(ExpandMode::Function) {
            if let Some(whole) = &whole
                && !lone_cr(&text)
                && !whole.is_match(&text)
            {
                continue;
            }
            scan_text_file(
                workspace,
                file,
                &text,
                &pattern,
                args.files,
                context_lines,
                &mut found,
            );
            if found.stopped {
                break;
            }
        } else {
            let rel = display_rel(file, display_base);
            push_mode_entry(mode, rel, text, false, &mut candidates, &mut symbol_files, &mut outlines);
        }
    }

    if mode == SearchMode::Grep && args.expand != Some(ExpandMode::Function) {
        sort_found(&mut found);
        return Ok(found);
    }

    let total_matched = candidates.len();
    finalize_mode_output(
        mode,
        args,
        &query_specs,
        &pattern,
        candidates,
        total_matched,
        symbol_files,
        outlines,
        &mut found,
    );
    Ok(found)
}

fn push_mode_entry(
    mode: SearchMode,
    rel: PathBuf,
    text: String,
    keep_empty_outline: bool,
    candidates: &mut Vec<rank::FileCandidate>,
    symbol_files: &mut Vec<(PathBuf, bool, Vec<structure::SymbolSpan>)>,
    outlines: &mut Vec<rank::FileOutline>,
) {
    let syms = structure::extract_symbols(&rel, &text);
    match mode {
        SearchMode::Outline => {
            if keep_empty_outline || !syms.is_empty() {
                outlines.push(rank::FileOutline {
                    path: rel,
                    line_count: text.lines().count(),
                    symbols: syms,
                });
            }
        }
        SearchMode::Symbol => {
            symbol_files.push((rel.clone(), index::is_test_like_path(&rel), syms));
        }
        SearchMode::Ranked | SearchMode::Grep => {
            candidates.push(rank::FileCandidate {
                is_test_like: index::is_test_like_path(&rel),
                shown_path: rel,
                text,
                symbols: syms,
            });
        }
    }
}

fn read_observation_bytes(
    workspace: &dyn Workspace,
    file: &Path,
    max_bytes: u64,
    found: &mut Found,
) -> Option<Vec<u8>> {
    match crate::workspace::read_file(workspace, file, max_bytes) {
        Observation::Found(bytes) => Some(bytes),
        Observation::Failed(err) => {
            found.unread.push(Unread::of(file, &err));
            None
        }
        Observation::Missing => None,
        Observation::Excluded => {
            found.skipped += 1;
            None
        }
    }
}

fn read_searchable_text(
    workspace: &dyn Workspace,
    file: &Path,
    allow_docs: bool,
    literal_finder: Option<&memchr::memmem::Finder<'_>>,
    found: &mut Found,
) -> Option<String> {
    if allow_docs && let Some(kind) = doc_kind(file) {
        let bytes = read_observation_bytes(workspace, file, 32 * 1024 * 1024, found)?;
        return match extract_search_text(kind, &bytes) {
            Some(text) => Some(text),
            None => {
                found.skipped += 1;
                None
            }
        };
    }
    let bytes = read_observation_bytes(workspace, file, SEARCH_MAX_FILE_BYTES, found)?;
    if let Some(f) = literal_finder
        && f.find(&bytes).is_none()
    {
        if std::str::from_utf8(&bytes).is_err() {
            found.skipped += 1;
        }
        return None;
    }
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(_) => {
            found.skipped += 1;
            None
        }
    }
}

fn sort_found(found: &mut Found) {
    found
        .hits
        .sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
    found.names.sort();
    found.unread.sort_by(|a, b| a.path.cmp(&b.path));
}

fn literal_needle(pattern: &str, case_insensitive: bool) -> Option<Vec<u8>> {
    if case_insensitive || pattern.is_empty() {
        return None;
    }
    let has_meta = pattern.bytes().any(|b| {
        matches!(
            b,
            b'\\'
                | b'.'
                | b'+'
                | b'*'
                | b'?'
                | b'('
                | b')'
                | b'|'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'^'
                | b'$'
        )
    });
    (!has_meta).then(|| pattern.as_bytes().to_vec())
}

fn whole_text(pattern: &str, case_insensitive: bool) -> Option<Regex> {
    let groups = pattern.split("(?").skip(1);
    let mut flags = groups.filter_map(|group| group.split([')', ':']).next());
    if pattern.contains("\\A") || pattern.contains("\\z") || flags.any(|it| it.contains('-')) {
        return None;
    }
    RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .multi_line(true)
        .crlf(true)
        .build()
        .ok()
}

fn lone_cr(text: &str) -> bool {
    text.contains('\r') && text.matches('\r').count() != text.matches("\r\n").count()
}

impl Unread {
    fn of(path: &Path, error: &std::io::Error) -> Self {
        Self {
            path: walked(path).to_path_buf(),
            error: error.to_string(),
        }
    }
}

fn walked(path: &Path) -> &Path {
    match path.strip_prefix("./") {
        Ok(rest) if !rest.starts_with("~") => rest,
        _ => path,
    }
}
