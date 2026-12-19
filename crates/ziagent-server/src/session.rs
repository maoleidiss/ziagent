use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub enum Selection {
    Fresh,
    Named(String),
    Resume(String),
}

impl Selection {
    pub fn open(&self, root: &Path) -> Result<(String, PathBuf), String> {
        match self {
            Self::Fresh => fresh(root),
            Self::Named(name) | Self::Resume(name) => {
                if !valid_name(name) {
                    return Err("会话名只接受英文字母、数字、- 和 _".into());
                }
                let path = root.join(name);
                if matches!(self, Self::Resume(_))
                    && ziagent_harness::saved_session_modified(&path)
                        .map_err(|error| format!("无法检查会话 {name}：{error}"))?
                        .is_none()
                {
                    return Err(format!("未找到已保存的会话 {name}"));
                }
                Ok((name.clone(), path))
            }
        }
    }
}

fn fresh(root: &Path) -> Result<(String, PathBuf), String> {
    let failure = |error| format!("无法创建会话目录 {}：{error}", root.display());
    fs::create_dir_all(root).map_err(failure)?;
    loop {
        let name = uuid::Uuid::new_v4().to_string();
        let path = root.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok((name, path)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(failure(error)),
        }
    }
}

pub fn list(root: &Path) -> Result<Vec<String>, String> {
    let failure = |error| format!("无法读取会话目录 {}：{error}", root.display());
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failure(error)),
    };
    let mut sessions = Vec::new();
    for entry in entries {
        let entry = entry.map_err(failure)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if valid_name(&name)
            && entry.file_type().map_err(failure)?.is_dir()
            && let Some(modified) =
                ziagent_harness::saved_session_modified(&entry.path()).map_err(failure)?
        {
            sessions.push((modified, name));
        }
    }
    sessions.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Ok(sessions.into_iter().map(|(_, name)| name).collect())
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
