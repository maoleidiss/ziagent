use std::path::PathBuf;

/// 剥离 Windows 扩展长度路径前缀 `\\?\`（含 `\\?\C:\...` 与 `\\?\UNC\...`），跨端统一单真源。
pub fn clean_path_str(path: &str) -> &str {
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix("\\\\?\\")
        && (rest.as_bytes().get(1) == Some(&b':') || rest.starts_with("UNC\\"))
    {
        return rest;
    }
    path
}

/// 若 Windows `\\?\X:\...` 路径短于 MAX_PATH 安全阈值，剥离 verbatim 前缀返回常规 `PathBuf`。
pub fn strip_win_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix("\\\\?\\")
            && rest.len() < 248
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return PathBuf::from(rest);
        }
    }
    path
}

pub fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

pub fn ziagent_home_dir() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("ZIAGENT_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    user_home_dir().map(|h| h.join(".ziagent"))
}

pub fn sanitize_instance_name(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if clean.is_empty() || matches!(clean.as_str(), "prod" | "default") {
        None
    } else {
        Some(clean)
    }
}

pub fn resolve_local_dir(instance: Option<&str>) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("ZIAGENT_LOCAL_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    let home = ziagent_home_dir()?;
    let inst = instance
        .and_then(sanitize_instance_name)
        .or_else(|| {
            std::env::var("ZIAGENT_INSTANCE")
                .ok()
                .as_deref()
                .and_then(sanitize_instance_name)
        });
    Some(match inst {
        Some(name) => home.join("instances").join(name).join("local"),
        None => home.join("local"),
    })
}

pub fn resolve_logs_dir(instance: Option<&str>) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("ZIAGENT_LOGS_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    let home = ziagent_home_dir()?;
    let inst = instance
        .and_then(sanitize_instance_name)
        .or_else(|| {
            std::env::var("ZIAGENT_INSTANCE")
                .ok()
                .as_deref()
                .and_then(sanitize_instance_name)
        });
    Some(match inst {
        Some(name) => home.join("instances").join(name).join("logs"),
        None => home.join("logs"),
    })
}
