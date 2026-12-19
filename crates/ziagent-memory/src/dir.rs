use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Files, LogWriteError, SessionError, Store, check_log_name, check_name};

const LOGS: &str = "logs";
const FILES: &str = "files";

const LOG: &str = ".jsonl";

const PART: &str = ".ziagent-part";

const TRASH: &str = ".ziagent-trash";

const LOCK: &str = ".ziagent-memory.lock";
const LEGACY_LOCK: &str = ".zagent-memory.lock";
const LEGACY_PART: &str = ".zagent-part";

fn log_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(LOGS).join(format!("{name}{LOG}"))
}

struct DirLock {
    _current: File,
    _previous: Option<File>,
}

#[derive(Clone)]
pub struct DirStore {
    dir: PathBuf,
    files: DirFiles,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirFiles(PathBuf);

impl DirFiles {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self(dir.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write_durable_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        write_durable(&self.file_to_write(name)?, bytes)
    }

    fn file(&self, name: &str) -> io::Result<PathBuf> {
        check_name(name)?;
        refuse_part(name)?;
        Ok(self.0.join(name))
    }

    fn file_to_write(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.file(name)?;
        let last = name.rsplit('/').next().unwrap_or(name);
        let digits = last.bytes().take_while(u8::is_ascii_digit).count();
        let tail = last.as_bytes().get(digits..).unwrap_or_default();
        if digits > 0
            && [PART, LEGACY_PART]
                .iter()
                .any(|part| tail.eq_ignore_ascii_case(part.as_bytes()))
        {
            let kept = path.parent().map_or(Ok(Vec::new()), names)?;
            if !kept.iter().any(|kept| kept == last) {
                let why = format!("{name:?} can name a file being written");
                return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
            }
        }
        Ok(path)
    }
}

impl DirStore {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, SessionError> {
        let dir = dir.into();
        let old = names(&dir)?
            .into_iter()
            .any(|name| name.ends_with(LOG) && dir.join(&name).is_file());
        if old {
            return Err(SessionError::OldLayout);
        }
        Ok(Self {
            files: DirFiles::new(dir.join(FILES)),
            dir,
        })
    }

    fn lock(&self) -> io::Result<DirLock> {
        fs::create_dir_all(&self.dir)?;
        let previous = match OpenOptions::new()
            .write(true)
            .open(self.dir.join(LEGACY_LOCK))
        {
            Ok(file) => {
                file.lock()?;
                Some(file)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.dir.join(LOCK))?;
        lock.lock()?;
        Ok(DirLock {
            _current: lock,
            _previous: previous,
        })
    }

    fn log(&self, name: &str) -> io::Result<PathBuf> {
        check_log_name(name)?;
        Ok(log_path(&self.dir, name))
    }

    /// 只读取已有会话的主日志元数据，供宿主列出和选择会话。
    pub fn session_modified(dir: &Path) -> io::Result<Option<std::time::SystemTime>> {
        match fs::metadata(log_path(dir, crate::SESSION)) {
            Ok(meta) if meta.is_file() => meta.modified().map(Some),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn refuse_part(name: &str) -> io::Result<()> {
    if name.ends_with(PART) || name.ends_with(LEGACY_PART) {
        let why = format!("{name:?} ends as a file being written does");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    Ok(())
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    Ok(names.collect())
}

fn absent_is_fine(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Part::write(path, bytes, false)?.rename(path)
}

fn write_durable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Part::write(path, bytes, true)?.rename(path)?;
    if let Some(parent) = path.parent() {
        let _ = File::open(parent).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

struct Part(Option<PathBuf>);

impl Part {
    fn write(path: &Path, bytes: &[u8], sync: bool) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (part, mut file) = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let part = path.with_file_name(format!("{n}{PART}"));

            match File::create_new(&part) {
                Ok(file) => break (Self(Some(part)), file),
                Err(failure) if failure.kind() == io::ErrorKind::AlreadyExists => {}
                Err(failure) => return Err(failure),
            }
        };
        file.write_all(bytes)?;
        if sync {
            file.sync_all()?;
        }
        Ok(part)
    }

    fn rename(mut self, path: &Path) -> io::Result<()> {
        if let Some(part) = &self.0 {
            let mut last_err = None;
            for attempt in 0..4 {
                match fs::rename(part, path) {
                    Ok(()) => {
                        self.0 = None;
                        return Ok(());
                    }
                    Err(e)
                        if cfg!(windows)
                            && matches!(
                                e.kind(),
                                io::ErrorKind::PermissionDenied | io::ErrorKind::AlreadyExists
                            )
                            && attempt < 3 =>
                    {
                        last_err = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(2 * (attempt + 1)));
                    }
                    Err(e) => {
                        if path.is_file()
                            && path.extension().and_then(|s| s.to_str()) == Some("artifact")
                            && fs::read(part).ok() == fs::read(path).ok()
                        {
                            let _ = fs::remove_file(part);
                            self.0 = None;
                            return Ok(());
                        }
                        return Err(e);
                    }
                }
            }
            if let Some(err) = last_err {
                return Err(err);
            }
        }
        self.0 = None;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if let Some(part) = &self.0 {
            let _ = fs::remove_file(part);
        }
    }
}

impl Files for DirFiles {
    fn local_path(&self, name: &str) -> Option<PathBuf> {
        self.file(name).ok()
    }
    fn write_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        write_atomic(&self.file_to_write(name)?, bytes)
    }

    fn append_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let path = self.file_to_write(name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(bytes)
    }

    fn read_file(&self, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.file(name)?)
    }

    fn remove_file(&self, name: &str) -> io::Result<()> {
        absent_is_fine(fs::remove_file(self.file(name)?))
    }

    fn files(&self) -> io::Result<Vec<String>> {
        let mut files = Vec::new();
        let mut dirs = vec![(self.0.clone(), String::new())];
        while let Some((dir, prefix)) = dirs.pop() {
            for name in names(&dir)? {
                let path = dir.join(&name);
                if path.is_dir() {
                    dirs.push((path, format!("{prefix}{name}/")));
                } else if !name.ends_with(PART) {
                    files.push(format!("{prefix}{name}"));
                }
            }
        }
        Ok(files)
    }
}

fn check_len(path: &Path, len: u64) -> Result<(), LogWriteError> {
    let held = match fs::metadata(path) {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => 0,
        metadata => metadata?.len(),
    };
    if held != len {
        return Err(LogWriteError::Changed);
    }
    Ok(())
}

/// 追加写专用校验：同一会话允许跨进程/多窗口同时打开，日志为追加式——文件比本进程已见尾巴更长
/// （其他写者追加了完整记录）时采纳增长后的尾巴继续追加；仅变短（被截断/重写）才拒绝。
fn check_grew(path: &Path, len: u64) -> Result<(), LogWriteError> {
    let held = match fs::metadata(path) {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => 0,
        metadata => metadata?.len(),
    };
    if held < len {
        return Err(LogWriteError::Changed);
    }
    Ok(())
}

fn relink_to(first: &Path, other: &Path) {
    let tmp = other.with_extension("ziagent-dedupe-tmp");
    let _ = fs::remove_file(&tmp);
    if fs::hard_link(first, &tmp).is_ok() {
        let _ = fs::rename(&tmp, other);
    }
    let _ = fs::remove_file(&tmp);
}

/// 启动期维护：打开会话目录并回收无引用的 blob（扫描全部日志的引用集后差集删除）。
pub fn gc_session_dir(session_dir: &Path) -> usize {
    match DirStore::open(session_dir) {
        Ok(store) => crate::rewrite::collect_garbage(&store).unwrap_or(0),
        Err(_) => 0,
    }
}

/// 把 blobs 目录内同哈希多扩展名的重复实体改链为同一 inode（内容由 SHA-256 命名保证一致，大小再核对一遍）。
pub fn dedupe_blob_dir(files_root: &Path) -> usize {
    let blobs = files_root.join("blobs");
    let Ok(entries) = fs::read_dir(&blobs) else {
        return 0;
    };
    let mut by_hash: std::collections::HashMap<String, Vec<PathBuf>> = std::collections::HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() >= 64 && name.as_bytes()[..64].iter().all(|b| b.is_ascii_hexdigit()) {
            by_hash.entry(name[..64].to_ascii_lowercase()).or_default().push(entry.path());
        }
    }
    let mut relinked = 0;
    for paths in by_hash.into_values() {
        if paths.len() < 2 {
            continue;
        }
        let first = &paths[0];
        let Ok(size) = fs::metadata(first).map(|m| m.len()) else {
            continue;
        };
        for other in &paths[1..] {
            if matches!(fs::metadata(other), Ok(m) if m.len() == size) {
                relink_to(first, other);
                relinked += 1;
            }
        }
    }
    relinked
}

impl Files for DirStore {
    fn local_path(&self, name: &str) -> Option<PathBuf> {
        self.files.local_path(name)
    }
    fn write_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        // 内容寻址 blob（64 位十六进制 SHA-256 前缀 + 可选扩展名）：同内容只占一份盘空间，
        // 异扩展名同哈希时硬链接复用并顺带回收既存双写副本；普通文件名保持覆盖合同。
        if let Some(rest) = name.strip_prefix("blobs/")
            && let Some(hash) = rest.get(..64).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            let dest = self.files.file(name)?;
            if dest.is_file() {
                return Ok(());
            }
            if let Some(parent) = dest.parent()
                && let Ok(entries) = fs::read_dir(parent)
            {
                let mut siblings: Vec<PathBuf> = Vec::new();
                for entry in entries.flatten() {
                    let ename = entry.file_name();
                    let ename = ename.to_string_lossy();
                    if ename.len() >= 64 && ename.as_bytes()[..64].eq_ignore_ascii_case(hash.as_bytes()) && entry.path().is_file() {
                        siblings.push(entry.path());
                    }
                }
                if let Some(first) = siblings.first() {
                    let _ = fs::create_dir_all(parent);
                    if fs::hard_link(first, &dest).is_ok() {
                        for sib in siblings.iter().skip(1) {
                            relink_to(first, sib);
                        }
                        return Ok(());
                    }
                }
            }
            return self.files.write_file(name, bytes);
        }
        let _lock = self.lock()?;
        self.files.write_file(name, bytes)
    }

    fn append_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let _lock = self.lock()?;
        self.files.append_file(name, bytes)
    }

    fn read_file(&self, name: &str) -> io::Result<Vec<u8>> {
        self.files.read_file(name)
    }

    fn remove_file(&self, name: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        self.files.remove_file(name)
    }

    fn files(&self) -> io::Result<Vec<String>> {
        self.files.files()
    }
}

impl Store for DirStore {
    fn logs(&self) -> io::Result<Vec<String>> {
        let names = names(&self.dir.join(LOGS))?.into_iter();
        let logs = names.filter_map(|name| Some(name.strip_suffix(LOG)?.to_owned()));
        Ok(logs.filter(|name| !name.is_empty()).collect())
    }

    fn read_log(&self, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.log(name)?)
    }

    fn open_log(&self, name: &str) -> io::Result<Box<dyn io::BufRead + '_>> {
        self.open_log_at(name, 0)
    }

    fn open_log_at(&self, name: &str, offset: u64) -> io::Result<Box<dyn io::BufRead + '_>> {
        use io::{Read as _, Seek as _};
        let mut file = File::open(self.log(name)?)?;
        let size = file.metadata()?.len();
        let start = offset.min(size);
        if start > 0 {
            file.seek(io::SeekFrom::Start(start))?;
        }
        Ok(Box::new(io::BufReader::new(file.take(size - start))))
    }

    fn sync_log(&self, name: &str) -> io::Result<()> {
        OpenOptions::new()
            .write(true)
            .open(self.log(name)?)?
            .sync_all()
    }

    fn append_log(&self, name: &str, len: u64, bytes: &[u8]) -> Result<(), LogWriteError> {
        let path = self.log(name)?;
        let _lock = self.lock()?;
        check_grew(&path, len)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut log = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(log.write_all(bytes)?)
    }

    fn replace_log(&self, name: &str, len: u64, bytes: &[u8]) -> Result<(), LogWriteError> {
        let path = self.log(name)?;
        let _lock = self.lock()?;
        check_len(&path, len)?;
        Ok(write_durable(&path, bytes)?)
    }

    fn destroy(&self) -> io::Result<()> {
        let _lock = self.lock()?;
        for folder in [LOGS, FILES] {
            let (path, trash) = (
                self.dir.join(folder),
                self.dir.join(format!("{folder}{TRASH}")),
            );
            if path.exists() {
                absent_is_fine(fs::remove_dir_all(&trash))?;
                fs::rename(&path, &trash)?;
            }
            absent_is_fine(fs::remove_dir_all(&trash))?;
        }
        Ok(())
    }
}
