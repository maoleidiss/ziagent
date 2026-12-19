use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use ziagent_core::tool::{ContentHash, ToolExecutionError, content_hash};

use crate::fs::{io_error, real_path, write_atomic, write_atomic_if, write_new};
use crate::process::{Launcher, Process, Spawn};
use crate::{MAX_BYTES, MAX_FILE_BYTES, shell_path};

pub trait Workspace: Send + Sync + fmt::Debug + 'static {
    fn host(&self) -> Option<&str> {
        None
    }

    fn host_for(&self, _: &Path) -> Option<&str> {
        self.host()
    }

    fn stat(&self, path: &Path) -> io::Result<Stat>;

    fn read(&self, path: &Path, limit: u64) -> io::Result<Contents>;

    fn read_files(&self, paths: &[PathBuf], limit: u64) -> Vec<Observation<Vec<u8>>> {
        paths
            .iter()
            .map(|path| read_file(self, path, limit))
            .collect()
    }

    fn excerpt(&self, path: &Path, first: usize, count: usize) -> io::Result<Excerpt> {
        excerpt_of(self, path, first, count)
    }

    fn is_local(&self) -> bool {
        false
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;

    fn write_if(
        &self,
        path: &Path,
        bytes: &[u8],
        held: Option<&ContentHash>,
    ) -> io::Result<Option<Contents>> {
        let now = match self.read(path, MAX_FILE_BYTES) {
            Err(error) if held.is_none() && error.kind() == ErrorKind::NotFound => {
                self.write(path, bytes)?;
                return Ok(None);
            }
            now => now?,
        };
        let holds =
            |held: &ContentHash| now.size <= MAX_FILE_BYTES && content_hash(&now.bytes) == *held;
        if !held.is_some_and(holds) {
            return Ok(Some(now));
        }
        self.write(path, bytes)?;
        Ok(None)
    }

    fn remove(&self, path: &Path) -> io::Result<()>;

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;

    fn canonical(&self, path: &Path) -> PathBuf;

    fn join(&self, base: &Path, path: &Path) -> PathBuf {
        base.join(path)
    }

    fn files(&self, root: &Path, glob: Option<&str>, listing: Listing) -> io::Result<Listed>;

    fn entries(
        &self,
        root: &Path,
        _depth: usize,
        glob: Option<&str>,
        listing: Listing,
    ) -> io::Result<Listed> {
        self.files(root, glob, listing)
    }

    fn spawn(
        &self,
        launcher: &Launcher,
        dir: Option<&Path>,
        program: &OsStr,
        args: &[OsString],
        how: Spawn,
    ) -> io::Result<Process>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Listing {
    #[default]
    Visible,

    Hidden,

    All,
}

impl Listing {
    pub(crate) fn from_options(hidden: bool, glob: Option<&str>) -> Self {
        let names_hidden = glob.is_some_and(|glob| {
            glob.split(['/', '\\'])
                .any(|part| part.starts_with('.') && part != "." && part != "..")
        });
        match hidden || names_hidden {
            true => Self::Hidden,
            false => Self::Visible,
        }
    }

    pub fn keeps(self, below: &Path) -> bool {
        let mut parts = below.iter();
        match self {
            Self::Visible => !parts.any(|part| {
                matches!(
                    part.to_str(),
                    Some(
                        "target"
                            | "node_modules"
                            | "__pycache__"
                            | "dist"
                            | "venv"
                            | ".venv"
                            | "AppData"
                    )
                ) || is_hidden(Path::new(part))
            }),
            Self::Hidden => !parts.any(|part| part == ".git"),
            Self::All => true,
        }
    }
}

#[derive(Debug)]
pub enum Observation<T> {
    Found(T),

    Missing,

    Excluded,

    Failed(io::Error),
}

#[derive(Debug, Default)]
pub struct Listed {
    pub limited: bool,
    pub files: Vec<PathBuf>,

    pub failed: Vec<(PathBuf, io::Error)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub bytes: Vec<u8>,

    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,

    pub total: usize,

    pub hash: ContentHash,

    pub whole: Option<String>,

    pub endings: Option<Endings>,

    pub bom: bool,

    pub encoding: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endings {
    Lf,

    Crlf,

    Mixed,
}

impl Endings {
    pub fn of(text: &str) -> Self {
        match text.matches("\r\n").count() {
            0 => Self::Lf,
            crlf if crlf == text.matches('\n').count() => Self::Crlf,
            _ => Self::Mixed,
        }
    }
}

impl Excerpt {
    pub fn of(text: &str, first: usize, count: usize) -> Self {
        let bom = text.starts_with('\u{feff}');
        let start = text
            .split_inclusive('\n')
            .take(first.saturating_sub(1))
            .map(str::len)
            .sum();
        let rest = text.get(start..).unwrap_or_default();
        let len = rest.split_inclusive('\n').take(count).map(str::len).sum();
        let mut shown_slice = rest.get(..len).unwrap_or_default();
        if first <= 1 {
            shown_slice = shown_slice.strip_prefix('\u{feff}').unwrap_or(shown_slice);
        }
        Self {
            text: shown_slice.to_owned(),
            total: text.lines().count(),
            hash: content_hash(text.as_bytes()),
            whole: (text.len() <= MAX_BYTES).then(|| text.to_owned()),
            endings: Some(Endings::of(text)),
            bom,
            encoding: None,
        }
    }
}

fn has_bad_c0(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\x00'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f'
        )
    })
}

pub fn decode_text_bytes(bytes: &[u8]) -> Option<(&'static str, String)> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(("UTF-8", s.to_owned()));
    }
    if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        let enc = if bytes[0] == 0xff {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        let enc_name = if bytes[0] == 0xff { "UTF-16LE" } else { "UTF-16BE" };
        let body = &bytes[2..];
        if !body.is_empty() && body.len().is_multiple_of(2) {
            let (decoded, _) = enc.decode_without_bom_handling(body);
            if !has_bad_c0(&decoded)
                && (bytes.len() >= 6
                    || decoded.chars().all(|c| {
                        c.is_ascii_graphic()
                            || matches!(c, ' ' | '\r' | '\n' | '\t')
                            || ('\u{4E00}'..='\u{9FFF}').contains(&c)
                    }))
            {
                return Some((enc_name, decoded.into_owned()));
            }
        }
        return None;
    }
    if !bytes.contains(&0)
        && let Some(decoded) = encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)
        && !has_bad_c0(&decoded)
    {
        return Some(("GB18030", decoded.into_owned()));
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stat {
    File {
        size: u64,

        read_only: bool,

        modified: Option<SystemTime>,
    },

    Dir,

    Other,

    Missing,
}

impl dyn Workspace {
    pub fn resolve(&self, base: Option<&Path>, path: &str) -> PathBuf {
        self.canonical(&self.join(base.unwrap_or(Path::new("")), path.as_ref()))
    }

    pub fn place(
        &self,
        base: Option<&Path>,
        confine: bool,
        path: &str,
    ) -> Result<PathBuf, ToolExecutionError> {
        let resolved = self.resolve(base, path);
        if confine {
            let root = self.resolve(base, ".");
            if !resolved.starts_with(&root) {
                return Err(ToolExecutionError::permission_denied(format!(
                    "{path} is outside {}, the only directory this tool works in",
                    root.display()
                )));
            }
        }
        Ok(resolved)
    }

    pub fn read_text(&self, path: &Path) -> Result<String, ToolExecutionError> {
        let shown = path.to_string_lossy();
        self.read(path, MAX_FILE_BYTES)
            .and_then(text_of)
            .map_err(|error| text_error(&shown, error))
    }
}

pub(crate) fn text_of(contents: Contents) -> io::Result<String> {
    if contents.size > MAX_FILE_BYTES {
        return Err(too_large(contents.size));
    }
    String::from_utf8(contents.bytes).map_err(|_| not_text())
}

pub(crate) fn too_large(size: u64) -> io::Error {
    io::Error::new(
        ErrorKind::FileTooLarge,
        format!(
            "{} MB; the tools open files up to {} MB",
            size / (1024 * 1024),
            MAX_FILE_BYTES / (1024 * 1024)
        ),
    )
}

pub(crate) fn not_text() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")
}

pub(crate) fn not_a_file() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "not a regular file")
}

pub(crate) fn read_only() -> io::Error {
    io::Error::new(
        ErrorKind::PermissionDenied,
        "the file is read-only; leave it unchanged or ask the user",
    )
}

pub(crate) fn globbed(root: &Path, glob: &str) -> io::Result<Override> {
    OverrideBuilder::new(root)
        .add(glob)
        .and_then(|builder| builder.build())
        .map_err(|error| io::Error::new(ErrorKind::InvalidInput, format!("bad glob: {error}")))
}

fn suggest_nearby_files(shown: &str) -> Vec<String> {
    let p = Path::new(shown);
    let Some(target_name) = p.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let needle = target_name.to_ascii_lowercase();
    let needle_stem = Path::new(&needle)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&needle);
    let mut scored: Vec<(usize, String)> = Vec::new();
    let mut fallback: Vec<String> = Vec::new();
    for entry in rd.take(256).flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let display = if is_dir { format!("{name}/") } else { name.clone() };
        fallback.push(display.clone());
        let dist = levenshtein_small(&needle, &lower);
        let bonus = if lower.starts_with(needle_stem) || lower.contains(needle_stem) || needle.contains(lower.as_str()) {
            0usize
        } else {
            2usize
        };
        let threshold = (needle.len() / 2).clamp(2, 6) + bonus;
        if dist <= threshold || bonus == 0 {
            scored.push((dist.saturating_add(bonus), display));
        }
    }
    if !scored.is_empty() {
        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        return scored.into_iter().take(5).map(|(_, n)| n).collect();
    }
    fallback.sort();
    fallback.into_iter().take(5).collect()
}

fn levenshtein_small(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().take(64).collect();
    let bv: Vec<char> = b.chars().take(64).collect();
    if av.is_empty() {
        return bv.len();
    }
    if bv.is_empty() {
        return av.len();
    }
    let mut prev: Vec<usize> = (0..=bv.len()).collect();
    let mut curr = vec![0usize; bv.len() + 1];
    for (i, &ca) in av.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bv.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bv.len()]
}

pub(crate) fn text_error(shown: &str, error: io::Error) -> ToolExecutionError {
    match error.kind() {
        ErrorKind::NotFound => {
            let suggestions = suggest_nearby_files(shown);
            if suggestions.is_empty() {
                ToolExecutionError::not_found(format!("{shown}: no such file"))
            } else {
                ToolExecutionError::not_found(format!(
                    "{shown}: no such file (nearby in parent dir: {})",
                    suggestions.join(", ")
                ))
            }
        }
        ErrorKind::InvalidInput | ErrorKind::IsADirectory => {
            ToolExecutionError::invalid_args(format!("{shown} is not a regular file"))
        }
        ErrorKind::FileTooLarge => ToolExecutionError::invalid_args(format!("{shown} is {error}")),
        ErrorKind::InvalidData => ToolExecutionError::invalid_args(match shell_path(shown) {
            Some(path) => format!(
                "{shown} is not a text file (not UTF-8); inspect it in `bash` (e.g. `file {path}`)"
            ),
            None => format!("{shown} is not a text file (not UTF-8)"),
        }),
        _ => io_error(shown, error),
    }
}

pub(crate) fn excerpt_of<W: Workspace + ?Sized>(
    workspace: &W,
    path: &Path,
    first: usize,
    count: usize,
) -> io::Result<Excerpt> {
    let text = text_of(workspace.read(path, MAX_FILE_BYTES)?)?;
    Ok(Excerpt::of(&text, first, count))
}

pub(crate) fn read_file<W: Workspace + ?Sized>(
    workspace: &W,
    path: &Path,
    limit: u64,
) -> Observation<Vec<u8>> {
    match workspace.stat(path) {
        Ok(Stat::File { size, .. }) if size <= limit => match workspace.read(path, limit) {
            Ok(contents) if contents.size <= limit => Observation::Found(contents.bytes),
            Ok(_) => Observation::Excluded,
            Err(error) if error.kind() == ErrorKind::NotFound => Observation::Missing,
            Err(error) => Observation::Failed(error),
        },
        Ok(Stat::Missing) => Observation::Missing,
        Ok(Stat::File { .. } | Stat::Dir | Stat::Other) => Observation::Excluded,
        Err(error) => Observation::Failed(error),
    }
}

pub(crate) fn home_path(path: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix("~").ok()?;
    let home = ziagent_core::paths::user_home_dir()?;
    Some(match rest.as_os_str().is_empty() {
        true => home,
        false => home.join(rest),
    })
}

#[derive(Clone, Debug)]
pub struct Root {
    pub workspace: Arc<dyn Workspace>,

    pub base: Option<PathBuf>,

    pub confine: bool,
}

impl Default for Root {
    fn default() -> Self {
        Self {
            workspace: Arc::new(Local),
            base: None,
            confine: false,
        }
    }
}

impl From<Arc<dyn Workspace>> for Root {
    fn from(workspace: Arc<dyn Workspace>) -> Self {
        Self {
            workspace,
            base: None,
            confine: false,
        }
    }
}

impl Root {
    pub fn resolve(&self, path: &str) -> PathBuf {
        self.workspace.resolve(self.base.as_deref(), path)
    }

    pub fn place(&self, path: &str) -> Result<PathBuf, ToolExecutionError> {
        self.workspace
            .place(self.base.as_deref(), self.confine, path)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Local;

#[cfg(unix)]
fn left_behind(from: &Path, to: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let same = match (fs::symlink_metadata(from), fs::symlink_metadata(to)) {
        (Ok(from), Ok(to)) => from.dev() == to.dev() && from.ino() == to.ino(),
        _ => false,
    };
    let (true, Some(dir), Some(name)) = (same, from.parent(), from.file_name()) else {
        return Ok(false);
    };
    for entry in fs::read_dir(dir)? {
        if entry?.file_name() == name {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(unix))]
fn left_behind(_from: &Path, _to: &Path) -> io::Result<bool> {
    Ok(false)
}

impl Workspace for Local {
    fn stat(&self, path: &Path) -> io::Result<Stat> {
        match fs::metadata(path) {
            Ok(meta) if meta.is_file() => Ok(Stat::File {
                size: meta.len(),
                read_only: meta.permissions().readonly(),
                modified: meta.modified().ok(),
            }),
            Ok(meta) if meta.is_dir() => Ok(Stat::Dir),
            Ok(_) => Ok(Stat::Other),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Stat::Missing),
            Err(error) => Err(error),
        }
    }

    fn is_local(&self) -> bool {
        true
    }

    fn excerpt(&self, path: &Path, first: usize, count: usize) -> io::Result<Excerpt> {
        stream_local_excerpt(path, first, count)
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<Contents> {
        if !fs::metadata(path)?.is_file() {
            return Err(not_a_file());
        }
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes)?;
        Ok(Contents { bytes, size })
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        write_atomic(path, bytes)
    }

    fn write_if(
        &self,
        path: &Path,
        bytes: &[u8],
        held: Option<&ContentHash>,
    ) -> io::Result<Option<Contents>> {
        let wrote = match held {
            None => match write_new(path, bytes) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                created => created.map(|()| true)?,
            },
            Some(held) => write_atomic_if(path, bytes, || {
                let now = self.read(path, MAX_FILE_BYTES)?;
                Ok(now.size <= MAX_FILE_BYTES && content_hash(&now.bytes) == *held)
            })?,
        };
        if wrote {
            return Ok(None);
        }
        self.read(path, MAX_FILE_BYTES).map(Some)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(parent) = to.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        match fs::rename(from, to) {
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                fs::copy(from, to)?;
                fs::remove_file(from)
            }

            Ok(()) if from != to && left_behind(from, to)? => Err(io::Error::new(
                ErrorKind::InvalidInput,
                "both names are links to one file; nothing was moved",
            )),
            moved => moved,
        }
    }

    fn join(&self, base: &Path, path: &Path) -> PathBuf {
        home_path(path).unwrap_or_else(|| base.join(path))
    }

    fn canonical(&self, path: &Path) -> PathBuf {
        real_path(path)
    }

    fn files(&self, root: &Path, glob: Option<&str>, listing: Listing) -> io::Result<Listed> {
        let mut walk = walk(root, listing, |_| true);
        if let Some(glob) = glob {
            walk.overrides(globbed(root, glob)?);
        }
        Ok(listed(&walk))
    }

    fn entries(
        &self,
        root: &Path,
        depth: usize,
        glob: Option<&str>,
        listing: Listing,
    ) -> io::Result<Listed> {
        let mut walker = walk(root, listing, |_| true);
        walker.max_depth(Some(depth));
        if let Some(glob) = glob {
            walker.overrides(globbed(root, glob)?);
        }
        let matcher = glob.map(|g|globbed(root,g)).transpose()?;
        Ok(collect_entries(&walker, true, matcher.as_ref().map(|m|(m,glob.is_some_and(|g|g.starts_with('!'))))))
    }

    fn spawn(
        &self,
        launcher: &Launcher,
        dir: Option<&Path>,
        program: &OsStr,
        args: &[OsString],
        how: Spawn,
    ) -> io::Result<Process> {
        match dir {
            Some(dir) => launcher.clone().in_dir(dir).spawn(program, args, how),
            None => launcher.spawn(program, args, how),
        }
    }
}

pub(crate) fn walk(
    root: &Path,
    listing: Listing,
    within: impl Fn(&Path) -> bool + Send + Sync + 'static,
) -> WalkBuilder {
    let mut walk = WalkBuilder::new(root);
    walk.standard_filters(listing != Listing::All)
        .hidden(false)
        .filter_entry(move |entry| {
            entry.depth() == 0
                || (listing.keeps(Path::new(entry.file_name())) && within(entry.path()))
        });
    walk
}

pub(crate) fn listed(walk: &WalkBuilder) -> Listed {
    collect_entries(walk, false, None)
}

fn collect_entries(walk: &WalkBuilder, directories: bool, filter:Option<(&Override,bool)>) -> Listed {
    let mut listed = Listed::default();
    for entry in walk.build() {
        match entry {
            Ok(entry)
                if (!directories || entry.depth() > 0)
                    && entry
                        .file_type()
                        .is_some_and(|kind| kind.is_file() || directories && kind.is_dir()) =>
            {
                if let Some((matcher,negative))=filter {
                    let matched=matcher.matched(entry.path(),false);
                    let keep=if negative {!matched.is_ignore()} else {matched.is_whitelist() || (entry.file_type().is_some_and(|k|k.is_dir()) && matcher.matched(entry.path().join("__ziagent_entry__"),false).is_whitelist())};
                    if !keep {continue;}
                }
                if directories && listed.files.len() >= crate::MAX_LINES + 1 {
                    listed.limited = true;
                    break;
                }
                if !directories && listed.files.len() >= 50_000 {
                    listed.limited = true;
                    break;
                }
                listed.files.push(entry.into_path());
            }
            Ok(_) => {}

            Err(error) => {
                let path = walk_path(&error).map(Path::to_path_buf);
                let error = error.into_io_error();
                if let (Some(path), Some(error)) = (path, error)
                    && error.kind() != ErrorKind::NotFound
                {
                    listed.failed.push((path, unwrapped(error)));
                }
            }
        }
    }
    listed
}

pub(crate) fn unwrapped(error: io::Error) -> io::Error {
    let code = (error.get_ref())
        .and_then(|inner| inner.source())
        .and_then(|source| source.downcast_ref::<io::Error>())
        .and_then(io::Error::raw_os_error);
    code.map_or(error, io::Error::from_raw_os_error)
}

pub(crate) fn walk_path(error: &ignore::Error) -> Option<&Path> {
    match error {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            walk_path(err)
        }
        _ => None,
    }
}

pub(crate) fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

const MAX_STREAM_FILE_BYTES: u64 = 256 * 1024 * 1024;
const EXCERPT_MEM_CAP: usize = 4 * 1024 * 1024;

fn fallback_non_utf8_excerpt(path: &Path, first: usize, count: usize) -> io::Result<Excerpt> {
    let raw = fs::read(path)?;
    let (enc, decoded) = decode_text_bytes(&raw).ok_or_else(not_text)?;
    let mut ex = Excerpt::of(&decoded, first, count);
    ex.hash = content_hash(&raw);
    ex.whole = None;
    ex.encoding = (enc != "UTF-8").then_some(enc);
    Ok(ex)
}

fn stream_local_excerpt(path: &Path, first: usize, count: usize) -> io::Result<Excerpt> {
    use sha2::Digest as _;
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(not_a_file());
    }
    let size = meta.len();
    if size > MAX_STREAM_FILE_BYTES {
        return Err(too_large(size));
    }
    let mut file = File::open(path)?;
    let first = first.max(1);
    let end_line = first.saturating_add(count);
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut pending: Vec<u8> = Vec::with_capacity(4);
    let mut work: Vec<u8> = Vec::new();
    let mut text = String::new();
    let mut whole = (size <= MAX_BYTES as u64).then(|| String::with_capacity(size as usize));
    let mut total = 0usize;
    let mut at_line_start = true;
    let mut lf_count = 0usize;
    let mut crlf_count = 0usize;
    let mut prev_was_cr = false;
    let mut checked_bom = false;
    let mut bom = false;

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        let slice: &[u8] = if pending.is_empty() {
            &buf[..n]
        } else {
            work.clear();
            work.extend_from_slice(&pending);
            work.extend_from_slice(&buf[..n]);
            pending.clear();
            &work
        };
        let valid_str = match std::str::from_utf8(slice) {
            Ok(s) => s,
            Err(err) => {
                if err.error_len().is_some() {
                    if size <= MAX_FILE_BYTES {
                        return fallback_non_utf8_excerpt(path, first, count);
                    }
                    return Err(not_text());
                }
                let valid = err.valid_up_to();
                pending.extend_from_slice(&slice[valid..]);
                std::str::from_utf8(&slice[..valid]).map_err(|_| not_text())?
            }
        };
        if let Some(w) = whole.as_mut() {
            w.push_str(valid_str);
        }
        let display_str = if !checked_bom && !valid_str.is_empty() {
            checked_bom = true;
            if let Some(stripped) = valid_str.strip_prefix('\u{feff}') {
                bom = true;
                stripped
            } else {
                valid_str
            }
        } else {
            valid_str
        };
        for seg in display_str.split_inclusive('\n') {
            if at_line_start {
                total += 1;
                at_line_start = false;
            }
            if total >= first && total < end_line && text.len() < EXCERPT_MEM_CAP {
                let remaining = EXCERPT_MEM_CAP - text.len();
                if seg.len() <= remaining {
                    text.push_str(seg);
                } else {
                    let mut cut = remaining;
                    while cut > 0 && !seg.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.push_str(&seg[..cut]);
                    if seg.ends_with('\n') && !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
            }
            if seg.ends_with('\n') {
                lf_count += 1;
                if (seg.len() >= 2 && seg.as_bytes()[seg.len() - 2] == b'\r')
                    || (seg.len() == 1 && prev_was_cr)
                {
                    crlf_count += 1;
                }
                at_line_start = true;
            }
            prev_was_cr = seg.ends_with('\r');
        }
    }
    if !pending.is_empty() {
        if size <= MAX_FILE_BYTES {
            return fallback_non_utf8_excerpt(path, first, count);
        }
        return Err(not_text());
    }
    let endings = match crlf_count {
        0 => Endings::Lf,
        c if c == lf_count => Endings::Crlf,
        _ => Endings::Mixed,
    };
    let digest = hasher.finalize();
    let hash = ContentHash(digest.iter().map(|b| format!("{b:02x}")).collect());
    Ok(Excerpt {
        text,
        total,
        hash,
        whole,
        endings: Some(endings),
        bom,
        encoding: None,
    })
}

pub(crate) fn parallel_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4)
}
