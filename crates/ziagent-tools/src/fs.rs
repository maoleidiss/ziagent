use std::collections::HashMap;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use ziagent_core::tool::{ContentHash, FileChange, FileState, Hunk, HunkLine, Lines, ToolExecutionError};

use crate::workspace::{Contents, Listed, Listing, Local, Stat, Workspace, not_a_file, read_only};

pub struct Prefix {
    pub text: String,

    pub size: u64,
}

impl Prefix {
    pub fn cut(&self) -> bool {
        self.size > self.text.len() as u64
    }

    pub fn of(contents: Contents, cap: usize) -> Self {
        let Contents { bytes, size } = contents;
        let mut text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => {
                let valid = error.utf8_error().valid_up_to();
                let mut bytes = error.into_bytes();
                if size > cap as u64 && bytes.len().saturating_sub(valid) < 4 {
                    bytes.truncate(valid);
                }
                String::from_utf8_lossy(&bytes).into_owned()
            }
        };
        if let Some(rest) = text.strip_prefix('\u{feff}') {
            text = rest.to_owned();
        }
        Self { text, size }
    }
}

pub fn read_prefix(path: &Path, cap: usize) -> io::Result<Prefix> {
    Ok(Prefix::of(Local.read(path, cap as u64)?, cap))
}

pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    publish_inner(path, contents, true, |temporary, target| {
        rename_with_retry(temporary, target).map(|()| true)
    })
    .map(drop)
}

/// 原子写（同卷临时文件 + rename），跳过 `sync_all()` 以避免高频热路径元数据触发 Windows NTFS `FlushFileBuffers` 卡顿。
pub fn write_atomic_fast(path: &Path, contents: &[u8]) -> io::Result<()> {
    publish_inner(path, contents, false, |temporary, target| {
        rename_with_retry(temporary, target).map(|()| true)
    })
    .map(drop)
}

const PATH_LOCK_SHARDS: usize = 64;
const MAX_PEER_HASH_ENTRIES: usize = 2048;

fn normalized_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let clean = ziagent_core::paths::clean_path_str(&raw);
    #[cfg(windows)]
    {
        clean.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        clean.to_owned()
    }
}

fn path_shard_lock(path: &Path) -> &'static Mutex<()> {
    static SHARDS: OnceLock<Vec<Mutex<()>>> = OnceLock::new();
    let shards = SHARDS.get_or_init(|| (0..PATH_LOCK_SHARDS).map(|_| Mutex::new(())).collect());
    let key = normalized_path_key(path);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    &shards[(h as usize) % PATH_LOCK_SHARDS]
}

fn peer_write_hashes() -> &'static Mutex<HashMap<String, ContentHash>> {
    static MAP: OnceLock<Mutex<HashMap<String, ContentHash>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 记录本进程内任意 Agent/Bot 刚刚成功写入的文件哈希，用于区分「同工作区并行同伴改动（可自动无重叠 rebase）」与「外部用户手工改动（严格拒写保护）」。
pub fn record_peer_write_hash(path: &Path, hash: ContentHash) {
    let key = normalized_path_key(path);
    let mut guard = peer_write_hashes()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_PEER_HASH_ENTRIES && !guard.contains_key(&key) {
        guard.clear();
    }
    guard.insert(key, hash);
}

pub fn is_peer_write_hash(path: &Path, hash: &ContentHash) -> bool {
    let key = normalized_path_key(path);
    let guard = peer_write_hashes()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.get(&key).is_some_and(|known| known == hash)
}

pub fn write_atomic_if(
    path: &Path,
    contents: &[u8],
    still: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    publish(path, contents, |temporary, target| {
        // 仅在 <0.1ms 的条件检查 + 原子 rename 临界区持有进程内分片互斥，根除并发 TOCTOU 且不引入任何工具锁。
        let _guard = path_shard_lock(target)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !still()? {
            return Ok(false);
        }
        rename_with_retry(temporary, target).map(|()| true)
    })
}

/// Windows 抗 Defender / 索引器瞬时共享锁（ERROR_SHARING_VIOLATION=32 / ERROR_ACCESS_DENIED=5）短退避重试。
fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        const DELAYS_MS: [u64; 5] = [5, 10, 20, 40, 80];
        let mut last_err = None;
        for (attempt, delay) in std::iter::once(0u64).chain(DELAYS_MS).enumerate() {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err)
                    if matches!(err.raw_os_error(), Some(32 | 33 | 5))
                        || err.kind() == ErrorKind::PermissionDenied =>
                {
                    last_err = Some(err);
                }
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

pub fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    publish(path, contents, link_new).map(drop)
}

pub(crate) fn link_new(temporary: &Path, target: &Path) -> io::Result<bool> {
    place_new(temporary, target, |from, to| fs::hard_link(from, to))
}

pub(crate) fn place_new(
    temporary: &Path,
    target: &Path,
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<bool> {
    match link(temporary, target) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {
            let mut created = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)?;
            let copied = fs::File::open(temporary)
                .and_then(|mut from| io::copy(&mut from, &mut created))
                .and_then(|_| created.sync_all());

            copied.inspect_err(|_| {
                fs::remove_file(target).ok();
            })?;
        }
        Ok(()) => {}
    }

    fs::remove_file(temporary).ok();
    Ok(true)
}

pub(crate) fn publish(
    path: &Path,
    contents: &[u8],
    place: impl FnOnce(&Path, &Path) -> io::Result<bool>,
) -> io::Result<bool> {
    publish_inner(path, contents, true, place)
}

fn publish_inner(
    path: &Path,
    contents: &[u8],
    fsync: bool,
    place: impl FnOnce(&Path, &Path) -> io::Result<bool>,
) -> io::Result<bool> {
    let target = real_path(path);
    let permissions = match fs::symlink_metadata(&target) {
        Ok(meta) if !meta.is_file() => {
            return Err(not_a_file());
        }
        Ok(meta) if meta.permissions().readonly() => {
            return Err(read_only());
        }
        Ok(meta) => Some(meta.permissions()),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(parent) = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "names no file"))?;
    let temporary = temporary_beside(&target, name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);

    #[cfg(unix)]
    if permissions.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    let written = options.open(&temporary).and_then(|mut file| {
        file.write_all(contents)?;
        if fsync {
            file.sync_all()?;
        }
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        place(&temporary, &target)
    });
    if !matches!(written, Ok(true)) {
        fs::remove_file(&temporary).ok();
    }
    written
}

fn temporary_beside(target: &Path, name: &std::ffi::OsStr) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    target.with_file_name(format!(
        ".{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

pub fn real_path(path: &Path) -> PathBuf {
    const MAX_HOPS: usize = 40;
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut next = path.clone();
    for _ in 0..=MAX_HOPS {
        match follow(&next) {
            Ok(real) => return ziagent_core::paths::strip_win_verbatim_path(real),
            Err(link) => next = link,
        }
    }
    ziagent_core::paths::strip_win_verbatim_path(path)
}

fn follow(path: &Path) -> Result<PathBuf, PathBuf> {
    let start = path.ancestors().find_map(|ancestor| {
        Some((
            fs::canonicalize(ancestor).ok()?,
            path.strip_prefix(ancestor).ok()?,
        ))
    });
    let (mut out, rest) = start.unwrap_or((PathBuf::new(), path));
    let mut rest = rest.components();
    while let Some(component) = rest.next() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => {
                out.push(other);
                if let Ok(link) = fs::read_link(&out) {
                    out.pop();
                    return Err(out.join(link).join(rest.as_path()));
                }
            }
        }
    }
    Ok(out)
}

pub fn io_error(path: &str, error: io::Error) -> ToolExecutionError {
    let message = format!("{path}: {error}");
    match error.kind() {
        ErrorKind::NotFound => ToolExecutionError::not_found(message),
        ErrorKind::PermissionDenied => ToolExecutionError::permission_denied(message),
        _ => ToolExecutionError::other(message),
    }
}

pub(crate) fn listed(
    workspace: &dyn Workspace,
    root: &Path,
    glob: Option<&str>,
    listing: Listing,
) -> Result<Listed, ToolExecutionError> {
    let shown = root.to_string_lossy();
    let missing = || {
        let missing = io::Error::new(ErrorKind::NotFound, "no such file or directory");
        io_error(&shown, missing)
    };
    let files = workspace
        .files(root, glob, listing)
        .map_err(|error| match error.kind() {
            ErrorKind::InvalidInput => ToolExecutionError::invalid_args(error.to_string()),
            ErrorKind::NotFound => missing(),
            _ => io_error(&shown, error),
        })?;

    if files.files.is_empty()
        && files.failed.is_empty()
        && workspace
            .stat(root)
            .map_err(|error| io_error(&shown, error))?
            == Stat::Missing
    {
        return Err(missing());
    }
    Ok(files)
}

const MAX_UNREAD: usize = 20;
const MAX_UNREAD_BYTES: usize = 4 * 1024;
const MAX_WHY_CHARS: usize = 200;
const MAX_PATH_CHARS: usize = 500;

pub(crate) fn unread(
    paths: impl ExactSizeIterator<Item = (String, String)>,
    [of_one, of_many]: [&str; 2],
) -> String {
    let count = paths.len();
    let (noun, what) = if count == 1 {
        ("path", of_one)
    } else {
        ("paths", of_many)
    };
    let mut named: Vec<String> = Vec::new();
    let mut bytes = 0;
    for (path, why) in paths.take(MAX_UNREAD) {
        let cut = |text: &str, chars| {
            let cut = crate::excerpt(text, None, chars);
            let mark = if cut.is_cut() { crate::CUT_MARK } else { "" };
            format!("{}{mark}", cut.kept())
        };
        let one = format!(
            "{} ({})",
            cut(&path, MAX_PATH_CHARS),
            cut(&why, MAX_WHY_CHARS)
        );

        if !named.is_empty() && bytes + one.len() > MAX_UNREAD_BYTES {
            break;
        }
        bytes += one.len();
        named.push(one);
    }
    if count > named.len() {
        named.push(format!("and {} more", count - named.len()));
    }
    format!(
        "[could not read {count} {noun}, so {what}: {}]",
        named.join(", ")
    )
}

pub(crate) fn shown(path: &Path) -> PathBuf {
    #[cfg(windows)]
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    let path = Path::new(&text);
    match path.starts_with("~") {
        true => Path::new(".").join(path),
        false => path.to_path_buf(),
    }
}

pub fn file_change(path: &str, before: Option<&str>, after: Option<&str>) -> FileChange {
    let mut change = diff(path, before, after);
    change.before_text = before.map(str::to_owned);
    change.before = before.map(|text| FileState::of(text.as_bytes()));
    change.after = after.map(|text| FileState::of(text.as_bytes()));
    change
}

pub(crate) fn diff(path: &str, before: Option<&str>, after: Option<&str>) -> FileChange {
    let diff = similar::TextDiff::configure()
        .timeout(Duration::from_millis(100))
        .diff_lines(before.unwrap_or_default(), after.unwrap_or_default());
    let hunks: Vec<Hunk> = diff
        .grouped_ops(3)
        .iter()
        .filter_map(|ops| hunk(&diff, ops))
        .collect();
    let lines = hunks.iter().flat_map(|hunk| &hunk.lines);
    let counted = |sign| lines.clone().filter(|line| line.sign() == sign).count();
    let (added, removed) = (counted('+'), counted('-'));
    let mut change = match (before, after) {
        (_, None) => FileChange::deleted(path, removed),
        (None, Some(_)) => FileChange::created(path, added),
        (Some(_), Some(_)) => FileChange::modified(path, added, removed),
    };
    change.hunks = hunks;
    change
}

fn hunk(diff: &similar::TextDiff<'_, '_, str>, ops: &[similar::DiffOp]) -> Option<Hunk> {
    let (first, last) = (ops.first()?, ops.last()?);
    let span = |start: usize, end: usize| Lines {
        start: start + 1,
        count: end.saturating_sub(start),
    };
    let lines = ops
        .iter()
        .flat_map(|op| diff.iter_changes(op))
        .map(|change| {
            let text = change.value().to_owned();
            match change.tag() {
                similar::ChangeTag::Equal => HunkLine::Same(text),
                similar::ChangeTag::Delete => HunkLine::Removed(text),
                similar::ChangeTag::Insert => HunkLine::Added(text),
            }
        });
    Some(Hunk {
        old: span(first.old_range().start, last.old_range().end),
        new: span(first.new_range().start, last.new_range().end),
        lines: lines.collect(),
    })
}

#[derive(Default)]
pub(crate) struct Previous {
    pub(crate) text: String,

    pub(crate) exact: bool,

    pub(crate) state: Option<FileState>,
}

impl Previous {
    pub(crate) fn of(bytes: Vec<u8>) -> Self {
        let state = Some(FileState::of(&bytes));
        let (text, exact) = match String::from_utf8(bytes) {
            Ok(text) => (text, true),
            Err(error) => (String::from_utf8_lossy(error.as_bytes()).into(), false),
        };
        Self { text, exact, state }
    }

    pub(crate) fn read(read: io::Result<Contents>) -> Option<Self> {
        match read {
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Ok(contents) if contents.size > crate::MAX_FILE_BYTES => {
                Some(Self::unread(contents.size))
            }
            Ok(contents) => Some(Self::of(contents.bytes)),
            Err(_) => Some(Self::default()),
        }
    }

    pub(crate) fn unread(size: u64) -> Self {
        Self {
            text: String::new(),
            exact: false,
            state: Some(FileState::unread(size)),
        }
    }

    pub(crate) fn change(this: Option<Self>, path: &str, after: Option<&[u8]>) -> FileChange {
        let text = after.map(String::from_utf8_lossy);
        let before = this.as_ref().map(|it| it.text.as_str());
        let mut change = diff(path, before, text.as_deref());
        change.after = after.map(FileState::of);
        if let Some(this) = this {
            change.before = this.state;
            change.before_text = this.exact.then_some(this.text);
        }
        change
    }
}
