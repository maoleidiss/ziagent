use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr as _;

mod blocking;
mod documents;
mod epub;
mod images;
mod tables;
mod term_screen;

pub mod edit;
mod edit_syntax;
pub mod fs;
mod list;
pub mod process;
mod read;

mod search;
pub mod shell;
mod spill;
mod terminal;
mod terminal_output;
pub mod workspace;
mod write;

pub use blocking::blocking;
pub use documents::{
    PdfOutlineItem, extract_document_preview, extract_pdf_outline, extract_pdf_text_bytes,
    read_file_chunk_b64,
};
pub use epub::extract_epub_markdown;
pub use tables::{TableMerge, TablePreviewData, extract_table_preview};
pub use term_screen::{InteractiveTerminal, TermLineSnapshot, TermRunSnapshot, TermScreenSnapshot};
pub use images::{bmp_to_png, crop_png_rect, decode_png_rgba, ico_to_png, normalize_image_bytes, parse_image_media_type, png_dimensions};
pub use workspace::decode_text_bytes;

pub use edit::{Edit, EditArgs, Replacement};
pub use list::FilesListed;
pub use read::{Read, ReadArgs, ReadViewDelivered, Seen, SeenSnapshot, show_lines};
pub use search::{
    ExpandMode, Found, Hit, MAX_FILES, MAX_MATCHES, Search, SearchArgs, SearchHits, SearchIndex,
    SearchMode, Unread, find, render,
};
pub use spill::Spill;
pub use terminal::{Bash, BashArgs, JobView, Terminal, TerminalArgs, TerminalHub};
pub use terminal_output::split_status;
pub use write::{Write, WriteArgs};

pub const MIN_READ_LINES: usize = 120;

pub const DEFAULT_LINES: usize = 200;

pub const MAX_LINES: usize = 800;

pub const MAX_BYTES: usize = 48 * 1024;

pub const PTC_RAW_MAX_BYTES: usize = 256 * 1024;

pub const PTC_RAW_MAX_LINES: usize = 16_384;

pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

const MAX_LINE_CHARS: usize = 2000;

const CUT_MARK: &str = " […]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputLimit {
    pub lines: usize,

    pub bytes: usize,
}

impl Default for OutputLimit {
    fn default() -> Self {
        Self {
            lines: MAX_LINES,
            bytes: MAX_BYTES,
        }
    }
}

impl OutputLimit {
    pub fn tail<'t>(&self, text: &'t str) -> (&'t str, usize) {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .filter(|start| *start < text.len())
            .collect();
        let first = starts.len().saturating_sub(self.lines);
        let kept = starts
            .iter()
            .enumerate()
            .skip(first)
            .find(|(_, start)| text.len() - **start <= self.bytes);
        match kept {
            Some((dropped, start)) => (text.get(*start..).unwrap_or_default(), dropped),
            None => ("", starts.len()),
        }
    }
}

const CHUNK_BYTES: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt<'l> {
    kept: &'l str,
    bytes: usize,
    span: Option<Range<usize>>,

    before: usize,
}

pub fn excerpt(line: &str, span: Option<Range<usize>>, limit: usize) -> Excerpt<'_> {
    Excerpt::within(line, line.len(), span, limit)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source<'a> {
    pub path: &'a str,

    pub line: usize,
}

impl<'l> Excerpt<'l> {
    pub(crate) fn within(
        start: &'l str,
        bytes: usize,
        span: Option<Range<usize>>,
        limit: usize,
    ) -> Self {
        let kept = match start.char_indices().nth(limit) {
            Some((end, _)) => start.get(..end).unwrap_or(start),
            None => start,
        };
        Self {
            kept,
            bytes,
            span,
            before: 0,
        }
    }

    pub fn after(self, before: usize) -> Self {
        Self { before, ..self }
    }

    pub fn kept(&self) -> &'l str {
        self.kept
    }

    pub fn is_cut(&self) -> bool {
        self.kept.len() < self.bytes
    }

    pub(crate) fn hidden(&self) -> Option<&Range<usize>> {
        let kept = self.kept.len();
        self.span.as_ref().filter(|span| {
            self.is_cut() && (span.end > kept || (span.is_empty() && span.start >= kept))
        })
    }

    pub fn mark(&self, what: &str, source: Option<Source<'_>>) -> String {
        let kept = self.kept.len();
        let span = match self.hidden() {
            _ if !self.is_cut() => return String::new(),
            Some(span) => span,
            None => return CUT_MARK.to_owned(),
        };
        let shift = self.before;
        let at = match span.is_empty() {
            true => format!("after byte {}", span.start + shift),
            false => format!("at bytes {}-{}", span.start + shift + 1, span.end + shift),
        };
        let mut mark = format!(
            " [… cut at byte {} of {}; {what} is {at}",
            kept + shift,
            self.bytes + shift
        );
        if let Some(source) = source {
            let from = (kept + 1).max((span.start + 1).saturating_sub(CHUNK_BYTES / 2)) + shift;
            let to = (from + CHUNK_BYTES - 1).min(self.bytes + shift);
            mark.push_str(&format!(
                ": in `bash`, {} shows bytes {from}-{to}",
                line_bytes(source.path, source.line, from, to)
            ));
        }
        mark.push(']');
        mark
    }
}

pub(crate) fn line_bytes(path: &str, line: usize, from: usize, to: usize) -> String {
    #[cfg(windows)]
    return format!(
        "`$zline = Get-Content -LiteralPath {path} -Encoding UTF8 | Select-Object -Skip {} -First 1; $zbytes = [Text.Encoding]::UTF8.GetBytes([string]$zline); [Text.Encoding]::UTF8.GetString([byte[]]$zbytes[{}..{}])`",
        line.saturating_sub(1),
        from.saturating_sub(1),
        to.saturating_sub(1)
    );
    #[cfg(not(windows))]
    format!(
        "`sed -n '{line}p;{line}q' {path} | cut -b {from}-{to} | LC_ALL=C fold -b -w \
         {MAX_LINE_CHARS}`"
    )
}

pub(crate) fn quote(text: &str) -> String {
    #[cfg(windows)]
    return format!("'{}'", text.replace('\'', "''"));
    #[cfg(not(windows))]
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub use ziagent_core::paths::clean_path_str;

pub(crate) fn shell_path(path: &str) -> Option<String> {
    let clean = clean_path_str(path);
    #[cfg(windows)]
    return std::path::Path::new(clean)
        .is_absolute()
        .then(|| quote(clean));
    #[cfg(not(windows))]
    clean.starts_with('/').then(|| quote(clean))
}

pub fn shorten(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let room = width.saturating_sub(1);
    let mut used = 0;
    let end = text
        .grapheme_indices(true)
        .find(|(_, grapheme)| {
            used += grapheme.width();
            used > room
        })
        .map_or(text.len(), |(at, _)| at);
    match width {
        0 => String::new(),
        _ => format!("{}…", text.get(..end).unwrap_or_default()),
    }
}

pub fn ago(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86_400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

pub(crate) fn dispatch_scope(context: &ziagent_core::tool::ToolContext) -> String {
    context
        .scope::<ziagent_core::serve::DispatchContext>()
        .and_then(|c| c.scope.clone())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "direct".into())
}

#[cfg(test)]
mod fs_edit_tests;
