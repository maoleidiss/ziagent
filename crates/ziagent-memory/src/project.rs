//! 项目共享知识使用已有文件 Store 的原子发布；跨会话写入按版本串行。
use crate::DirFiles;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read as _},
    path::{Path, PathBuf},
};

const DOCUMENT: &str = "records.json";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECORDS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryDraft {
    pub key: String,
    pub value: String,
    pub source: String,
    pub expires_at: Option<u64>,
    pub expected_version: Option<u64>,
}

impl MemoryDraft {
    pub fn validate(&self, now: u64) -> io::Result<()> {
        validate_key(&self.key)?;
        if self.value.trim().is_empty()
            || self.value.len() > 2048
            || self.source.trim().is_empty()
            || self.source.len() > 512
        {
            return Err(invalid("知识正文须为 1–2048 字节，来源须为 1–512 字节"));
        }
        if self.expires_at.is_some_and(|at| at <= now) {
            return Err(invalid("expires_at 必须是未来的 Unix 秒数"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub key: String,
    pub value: String,
    pub source: String,
    pub version: u64,
    pub updated_at: u64,
    pub expires_at: Option<u64>,
    pub revoked: bool,
    pub approval_id: Option<String>,
}

impl MemoryRecord {
    pub fn status(&self, now: u64) -> &'static str {
        if self.revoked {
            "revoked"
        } else if self.expires_at.is_some_and(|at| at <= now) {
            "expired"
        } else {
            "active"
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    schema_version: u32,
    records: BTreeMap<String, MemoryRecord>,
}

pub struct ProjectMemory {
    workspace: PathBuf,
}

impl ProjectMemory {
    pub fn new(workspace: &Path) -> io::Result<Self> {
        Ok(Self {
            workspace: workspace.canonicalize()?,
        })
    }

    pub fn list(&self) -> io::Result<Vec<MemoryRecord>> {
        Ok(self
            .read(&self.directory()?)?
            .records
            .into_values()
            .collect())
    }

    pub fn save(
        &self,
        draft: MemoryDraft,
        approval_id: &str,
        now: u64,
    ) -> io::Result<MemoryRecord> {
        self.change(|document| {
            let current = document.records.get(&draft.key);
            if let Some(old) = current.filter(|r| r.approval_id.as_deref() == Some(approval_id)) {
                return Ok((old.clone(), false));
            }
            draft.validate(now)?;
            let version = next_version(current, draft.expected_version)?;
            if current.is_none() && document.records.len() >= MAX_RECORDS {
                return Err(invalid("项目知识容量已满"));
            }
            let record = MemoryRecord {
                key: draft.key,
                value: draft.value,
                source: draft.source,
                version,
                updated_at: now,
                expires_at: draft.expires_at,
                revoked: false,
                approval_id: Some(approval_id.to_owned()),
            };
            document.records.insert(record.key.clone(), record.clone());
            Ok((record, true))
        })
    }

    pub fn revoke(&self, key: &str, expected_version: u64, now: u64) -> io::Result<MemoryRecord> {
        validate_key(key)?;
        self.change(|document| {
            let record = document
                .records
                .get_mut(key)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "项目知识不存在"))?;
            if record.revoked && expected_version.checked_add(1) == Some(record.version) {
                return Ok((record.clone(), false));
            }
            record.version = next_version(Some(record), Some(expected_version))?;
            record.updated_at = now;
            record.revoked = true;
            record.value.clear();
            record.source.clear();
            record.expires_at = None;
            record.approval_id = None;
            Ok((record.clone(), true))
        })
    }

    fn directory(&self) -> io::Result<PathBuf> {
        let mut path = self.workspace.clone();
        for part in [".ziagent", "project-memory"] {
            path.push(part);
            match path.canonicalize() {
                Ok(resolved) if resolved.starts_with(&self.workspace) => path = resolved,
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "项目知识目录位于工作区外",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(path)
    }

    fn read(&self, path: &Path) -> io::Result<Document> {
        let path = path.join(DOCUMENT);
        refuse_redirect(&path)?;
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Document {
                    schema_version: 1,
                    records: BTreeMap::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid("项目知识文件超出大小上限"));
        }
        let document: Document = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if document.schema_version != 1
            || document.records.len() > MAX_RECORDS
            || document.records.iter().any(|(key, record)| {
                key != &record.key || record.version == 0 || validate_key(key).is_err()
            })
        {
            return Err(invalid("项目知识文件格式或版本无效"));
        }
        Ok(document)
    }

    fn change(
        &self,
        apply: impl FnOnce(&mut Document) -> io::Result<(MemoryRecord, bool)>,
    ) -> io::Result<MemoryRecord> {
        let directory = self.directory()?;
        fs::create_dir_all(&directory)?;
        let directory = self.directory()?;
        let lock_path = directory.join("write.lock");
        refuse_redirect(&lock_path)?;
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock()
            .map_err(|error| io::Error::new(io::ErrorKind::WouldBlock, error))?;
        let mut document = self.read(&directory)?;
        let (record, changed) = apply(&mut document)?;
        if changed {
            let bytes = serde_json::to_vec(&document).map_err(io::Error::other)?;
            if bytes.len() > MAX_BYTES {
                return Err(invalid("项目知识容量已满"));
            }
            DirFiles::new(directory).write_durable_file(DOCUMENT, &bytes)?;
        }
        Ok(record)
    }
}

fn next_version(record: Option<&MemoryRecord>, expected: Option<u64>) -> io::Result<u64> {
    let actual = record.map(|r| r.version);
    if actual != expected {
        return Err(io::Error::other(format!(
            "项目知识版本冲突：预期 {expected:?}，当前 {actual:?}"
        )));
    }
    actual
        .unwrap_or_default()
        .checked_add(1)
        .ok_or_else(|| invalid("项目知识版本到达上限"))
}

fn validate_key(key: &str) -> io::Result<()> {
    if key.is_empty()
        || key.len() > 96
        || key.trim() != key
        || key.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid("知识 key 须为 1–96 字节且不含空白或控制字符"));
    }
    Ok(())
}

fn refuse_redirect(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(invalid("项目知识文件须为普通文件")),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
