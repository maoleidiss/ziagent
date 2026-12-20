//! 守护进程默认工作区解析、探测模型本地缓存与跨工作区会话目录汇总。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast, watch};

pub(crate) fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

use crate::daemon::{SavedSessionEntry, SessionCatalog, SessionSummary};
use crate::protocol::{ModelConfig, SessionView, TodoList};
use crate::session;
use crate::worker::View;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchivedSessionRecord {
    pub unique_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub name: String,
    pub title: String,
    pub workspace: String,
    pub session_dir: String,
    pub model: String,
    pub archived_at_ms: u64,
}

pub(crate) fn norm_archive_key(raw: &str) -> String {
    let clean = ziagent_core::paths::clean_path_str(raw.trim());
    #[cfg(windows)]
    {
        clean.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        clean.to_owned()
    }
}

pub(crate) fn load_archived_records(local_root: &Path) -> Vec<ArchivedSessionRecord> {
    std::fs::read(local_root.join("archived_sessions.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub(crate) fn archived_keys_set(local_root: &Path) -> HashSet<String> {
    let mut keys = HashSet::new();
    for rec in load_archived_records(local_root) {
        if !rec.session_dir.trim().is_empty() {
            keys.insert(norm_archive_key(&rec.session_dir));
        }
        if !rec.unique_key.trim().is_empty() {
            keys.insert(norm_archive_key(&rec.unique_key));
        }
        if !rec.workspace.trim().is_empty() && !rec.name.trim().is_empty() {
            keys.insert(norm_archive_key(&format!("{}::{}", rec.workspace, rec.name)));
        }
    }
    keys
}

pub(crate) fn add_archived_record(
    local_root: &Path,
    rec: ArchivedSessionRecord,
) -> Result<(), String> {
    let mut list = load_archived_records(local_root);
    let rec_dir_key = norm_archive_key(&rec.session_dir);
    let rec_ukey = norm_archive_key(&rec.unique_key);
    list.retain(|item| {
        (!rec_dir_key.is_empty() && norm_archive_key(&item.session_dir) != rec_dir_key)
            && (!rec_ukey.is_empty() && norm_archive_key(&item.unique_key) != rec_ukey)
            || (rec_dir_key.is_empty() && rec_ukey.is_empty())
    });
    list.insert(0, rec);
    let path = local_root.join("archived_sessions.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| format!("写入归档索引失败：{e}"))
}

pub(crate) fn remove_archived_record(local_root: &Path, dir_or_key: &str) {
    let target = norm_archive_key(dir_or_key);
    if target.is_empty() {
        return;
    }
    let path = local_root.join("archived_sessions.json");
    if !path.is_file() {
        return;
    }
    let mut list = load_archived_records(local_root);
    let before = list.len();
    list.retain(|item| {
        norm_archive_key(&item.session_dir) != target
            && norm_archive_key(&item.unique_key) != target
            && item
                .session_id
                .as_deref()
                .is_none_or(|sid| norm_archive_key(sid) != target)
    });
    if list.len() != before
        && let Ok(bytes) = serde_json::to_vec_pretty(&list)
    {
        let _ = std::fs::write(&path, bytes);
    }
}

pub(crate) fn validate_and_resolve_session_dir(
    workspace: Option<&Path>,
    default_ws: &Path,
    name: Option<&str>,
    session_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let resolved = if let Some(raw_dir) = session_dir {
        let s = raw_dir.to_string_lossy();
        if s.trim().is_empty() {
            return Err("session_dir 不能为空".into());
        }
        raw_dir.to_path_buf()
    } else {
        let clean = name.unwrap_or("").trim();
        if clean.is_empty()
            || clean == "."
            || clean == ".."
            || clean.contains('/')
            || clean.contains('\\')
        {
            return Err("无效的会话目录名".into());
        }
        let ws = workspace.unwrap_or(default_ws);
        ws.join(".ziagent/sessions").join(clean)
    };
    let parent_is_sessions = resolved
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        == Some("sessions");
    if !parent_is_sessions || resolved.file_name().is_none() {
        return Err("只允许操作 .ziagent/sessions 下的会话目录".into());
    }
    Ok(resolved)
}

pub(crate) fn format_session_view_markdown(
    view: &SessionView,
    fallback_title: Option<&str>,
) -> String {
    let title = if !view.session_title.trim().is_empty() {
        view.session_title.trim()
    } else if !view.task_title.trim().is_empty() {
        view.task_title.trim()
    } else if let Some(fb) = fallback_title.map(str::trim).filter(|s| !s.is_empty()) {
        fb
    } else if !view.session_id.trim().is_empty() {
        view.session_id.trim()
    } else {
        "ZiAgent 会话"
    };
    let mut out = format!("# {title}\n\n");
    for item in view.items.iter() {
        match item {
            crate::protocol::DisplayItem::User { text, attachments, .. }
                if !text.trim().is_empty() || !attachments.is_empty() =>
            {
                out.push_str("## User\n\n");
                if !attachments.is_empty() {
                    let labels: Vec<String> = attachments
                        .iter()
                        .map(|a| format!("[附件: {}]", a.title.as_deref().or(a.uri.as_deref()).unwrap_or(&a.kind)))
                        .collect();
                    out.push_str(&labels.join(" "));
                    if !text.trim().is_empty() {
                        out.push_str("\n\n");
                    }
                }
                if !text.trim().is_empty() {
                    out.push_str(text.trim());
                }
                out.push_str("\n\n");
            }
            crate::protocol::DisplayItem::Assistant { text, .. } if !text.trim().is_empty() => {
                out.push_str("## ZiAgent\n\n");
                out.push_str(text.trim());
                out.push_str("\n\n");
            }
            crate::protocol::DisplayItem::Tool { name, is_error, .. } => {
                if *is_error {
                    out.push_str(&format!("> Tool `{name}` (error)\n\n"));
                } else {
                    out.push_str(&format!("> Tool `{name}`\n\n"));
                }
            }
            _ => {}
        }
    }
    out.trim_end().to_owned()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ProbedProviderCache {
    pub base_url: String,
    pub ids: Vec<String>,
    pub status: String,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    #[serde(default = "default_true")]
    pub auto_enable: bool,
}

pub fn user_home_dir() -> Result<PathBuf, String> {
    ziagent_core::paths::user_home_dir().ok_or_else(|| "找不到当前用户目录".into())
}

pub fn ziagent_home_dir() -> Result<PathBuf, String> {
    ziagent_core::paths::ziagent_home_dir().ok_or_else(|| "找不到 ZiAgent 主目录".into())
}

pub(crate) fn write_local_pref_at(
    local_root: &Path,
    file: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let path = local_root.join(file);
    match value {
        Some(v) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            #[cfg(feature = "serve")]
            let saved = ziagent_tools::fs::write_atomic(&path, v.as_bytes());
            #[cfg(not(feature = "serve"))]
            let saved = std::fs::write(&path, v);
            saved.map_err(|e| format!("保存 {file} 失败：{e}"))
        }
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("重置 {file} 失败：{e}")),
            _ => Ok(()),
        },
    }
}

pub fn resolve_local_dir_with_instance(instance: Option<&str>) -> Result<PathBuf, String> {
    ziagent_core::paths::resolve_local_dir(instance).ok_or_else(|| "找不到当前用户目录".into())
}

pub fn resolve_logs_dir_with_instance(instance: Option<&str>) -> Result<PathBuf, String> {
    ziagent_core::paths::resolve_logs_dir(instance).ok_or_else(|| "找不到当前用户目录".into())
}

pub(crate) fn write_local_pref(file: &str, value: Option<&str>) -> Result<(), String> {
    let local_root = resolve_local_dir_with_instance(None)?;
    write_local_pref_at(&local_root, file, value)
}

pub fn local_date_ymd() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct SystemTime {
            wYear: u16,
            wMonth: u16,
            wDayOfWeek: u16,
            wDay: u16,
            wHour: u16,
            wMinute: u16,
            wSecond: u16,
            wMilliseconds: u16,
        }
        unsafe extern "system" {
            fn GetLocalTime(lpSystemTime: *mut SystemTime);
        }
        let mut st = std::mem::MaybeUninit::<SystemTime>::uninit();
        // SAFETY: Kernel32 GetLocalTime initializes all fields of SystemTime.
        unsafe {
            GetLocalTime(st.as_mut_ptr());
            let st = st.assume_init();
            format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
        }
    }
    #[cfg(not(windows))]
    {
        let z = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
            / 86_400
            + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        format!(
            "{:04}-{m:02}-{:02}",
            (yoe as i64) + era * 400 + i64::from(m <= 2),
            doy - (153 * mp + 2) / 5 + 1
        )
    }
}

pub fn resolve_default_desktop_workspace() -> Result<(PathBuf, bool), String> {
    let local_root = resolve_local_dir_with_instance(None)?;
    resolve_default_desktop_workspace_in(&local_root)
}

// Keep in sync with WorkbenchNotifier._dailyWorkspaceRoot. The dev installer swaps
// desktop/current[-instance] as a unit; neither it nor a build/temp tree owns user data.
#[cfg(windows)]
fn windows_workspace_root(dir: &Path, temp: &Path, zi_home: &Path) -> PathBuf {
    let name = dir.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let parent = dir.parent().unwrap_or(dir);
    let path = strip_win_unc(dir).replace('/', "\\").to_ascii_lowercase();
    let tmp = strip_win_unc(temp).replace('/', "\\").to_ascii_lowercase();
    let root = if dir.join(".ziagent-setup.json").is_file() {
        dir.to_path_buf()
    } else if (name == "current" || name.starts_with("current-") || name == "pending")
        && parent.ends_with("desktop")
    {
        parent.to_path_buf()
    } else if path == tmp || path.starts_with(&format!("{tmp}\\"))
        || path.contains("\\target\\") || path.contains("\\build\\windows\\")
    {
        zi_home.join("desktop")
    } else {
        dir.to_path_buf()
    };
    root.join("Workspaces")
}

pub(crate) fn daily_desktop_workspace() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let root = {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位安装目录：{e}"))?;
        let dir = exe.parent().ok_or("无法定位安装目录")?;
        windows_workspace_root(dir, &std::env::temp_dir(), &ziagent_home_dir()?)
    };
    #[cfg(not(windows))]
    let root = user_home_dir()?.join("ziagent");
    let daily = root.join(local_date_ymd());
    std::fs::create_dir_all(&daily)
        .map_err(|e| format!("无法创建默认工作区 {}：{e}", daily.display()))?;
    Ok(std::fs::canonicalize(&daily).unwrap_or(daily))
}

pub fn resolve_default_desktop_workspace_in(local_root: &Path) -> Result<(PathBuf, bool), String> {
    if let Ok(raw) = std::fs::read_to_string(local_root.join("default_workspace")) {
        let p = PathBuf::from(raw.trim());
        if p.is_absolute() {
            // An offline custom drive must not stop IPC startup or silently retarget new chats.
            // open_or_attach creates the directory (or reports its error) when actually needed.
            return Ok((std::fs::canonicalize(&p).unwrap_or(p), true));
        }
    }
    Ok((daily_desktop_workspace()?, false))
}

pub(crate) fn load_probed_cache(home: &Path) -> BTreeMap<String, ProbedProviderCache> {
    std::fs::read(home.join("local/probed_models.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub(crate) fn save_probed_cache(home: &Path, cache: &BTreeMap<String, ProbedProviderCache>) {
    if let Ok(bytes) = serde_json::to_vec_pretty(cache) {
        let path = home.join("local/probed_models.json");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, bytes);
    }
}

pub(crate) fn merge_probed_cache_into_config(home: &Path, config: &mut ModelConfig) {
    let cache = load_probed_cache(home);
    let orig_single = config.providers.is_empty();
    let orig_base = config.base_url.trim().trim_end_matches('/').to_owned();
    let orig_model = config.model.clone();
    for (pid, entry) in cache {
        if !entry.auto_enable {
            continue;
        }
        let base_norm = entry.base_url.trim().trim_end_matches('/');
        if base_norm.is_empty() || entry.ids.is_empty() {
            continue;
        }
        let matches = if orig_single {
            matches!(pid.as_str(), "default" | "configured") && orig_base == base_norm
        } else {
            config
                .providers
                .get(&pid)
                .is_some_and(|p| p.base_url.trim().trim_end_matches('/') == base_norm)
        };
        if !matches {
            continue;
        }
        let anchor = if orig_single {
            Some(orig_model.clone())
        } else {
            config
                .models
                .iter()
                .find(|(_, m)| m.provider == pid)
                .map(|(k, _)| k.clone())
        };
        if anchor.is_some() || config.models.is_empty() {
            let _ = ziagent_harness::live::expand_config_with_probed_ids(
                config,
                anchor.as_deref(),
                &entry.ids,
            );
        } else {
            for id in &entry.ids {
                let t = id.trim();
                if !t.is_empty() {
                    config
                        .models
                        .entry(t.to_owned())
                        .or_insert_with(|| ziagent_provider::ModelEntry {
                            provider: pid.clone(),
                            model: Some(t.to_owned()),
                            reasoning: Some(Default::default()),
                            ..Default::default()
                        });
                }
            }
        }
    }
}

pub(crate) fn persist_probed_models(provider: String, base_url: String, ids: &[String]) {
    let Ok(home) = ziagent_home_dir() else {
        return;
    };
    let mut cache = load_probed_cache(&home);
    let mut merged = cache
        .get(&provider)
        .filter(|c| c.base_url.trim_end_matches('/') == base_url.trim_end_matches('/'))
        .map(|c| c.ids.clone())
        .unwrap_or_default();
    for id in ids {
        let t = id.trim();
        if !t.is_empty() && !merged.iter().any(|x| x == t) {
            merged.push(t.to_owned());
        }
    }
    cache.insert(
        provider,
        ProbedProviderCache {
            base_url,
            ids: merged,
            status: "ok".into(),
            latency_ms: None,
            error: None,
            auto_enable: true,
        },
    );
    save_probed_cache(&home, &cache);
}

pub(crate) fn persist_provider_probe_result(
    provider: String,
    base_url: String,
    status: String,
    latency_ms: Option<u64>,
    error: Option<String>,
    ids: Option<&[String]>,
) {
    let Ok(home) = ziagent_home_dir() else {
        return;
    };
    let mut cache = load_probed_cache(&home);
    let prev = cache.get(&provider);
    let kept_ids = match ids {
        Some(next) => next
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        None => prev
            .filter(|c| c.base_url.trim_end_matches('/') == base_url.trim_end_matches('/'))
            .map(|c| c.ids.clone())
            .unwrap_or_default(),
    };
    cache.insert(
        provider,
        ProbedProviderCache {
            base_url,
            ids: kept_ids,
            status,
            latency_ms,
            error,
            auto_enable: false,
        },
    );
    save_probed_cache(&home, &cache);
}

pub(crate) fn remove_probed_provider(provider: &str) {
    let Ok(home) = ziagent_home_dir() else {
        return;
    };
    let mut cache = load_probed_cache(&home);
    if cache.remove(provider).is_some() {
        save_probed_cache(&home, &cache);
    }
}

pub(crate) fn strip_win_unc(path: &Path) -> String {
    let s = path.display().to_string();
    ziagent_core::paths::clean_path_str(&s).to_owned()
}

pub(crate) fn same_workspace(a: &Path, b: &Path) -> bool {
    let sa = strip_win_unc(&std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf()));
    let sb = strip_win_unc(&std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf()));
    #[cfg(windows)]
    {
        sa.eq_ignore_ascii_case(&sb)
    }
    #[cfg(not(windows))]
    {
        sa == sb
    }
}

/// 远程渠道会话来源识别：网关会话名形如 `im-<渠道>-<聊天键>[-gN]`。
/// 仅当渠道在已配置列表内才返回其标识，避免未配置渠道的残留空目录被误收纳。
fn gateway_source_of<'a>(name: &str, configured: &[&'a str]) -> Option<&'a str> {
    configured
        .iter()
        .copied()
        .find(|id| name.starts_with(&format!("im-{id}-")))
}

/// 会话目录是否已有实际消息：两层内任一非空 .jsonl 日志即视为有消息
/// （仅打开未发言的会话目录可能只剩空日志或元数据，不应触发渠道目录展示）。
fn session_dir_has_messages(dir: &Path) -> bool {
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    while let Some((path, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&path) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if depth < 2 {
                    stack.push((p, depth + 1));
                }
            } else if p.extension().is_some_and(|e| e == "jsonl")
                && entry.metadata().is_ok_and(|m| m.len() > 0)
            {
                return true;
            }
        }
    }
    false
}

/// `saved_meta_cache` 硬上限：超出时按会话最近更新时间（`req_ms`，次之 `mod_ms`）淘汰最旧条目。
/// 该缓存类型为 `HashMap`（无插入序），故以更新时间而非插入顺序界定「最近/最旧」，结果确定性不依赖哈希序。
const SAVED_META_CACHE_MAX_ENTRIES: usize = 2048;

pub(crate) async fn build_session_catalog(
    scoped_ws: Option<PathBuf>,
    canon_default: PathBuf,
    local_root: PathBuf,
    open: Vec<SessionSummary>,
    open_workspaces: Vec<PathBuf>,
    open_by_dir: HashMap<PathBuf, (String, String, u64)>,
    saved_meta_cache: &RwLock<HashMap<PathBuf, (u64, u64, String, Option<String>)>>,
) -> Result<SessionCatalog, String> {
    let cache_read = saved_meta_cache.read().await.clone();
    let scoped_clone = scoped_ws.clone();
    let canon_default_clone = canon_default.clone();
    let (mut saved, cache_updates, scanned_dirs, catalog_ws) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let archived_keys = archived_keys_set(&local_root);
        let configured_channels = crate::gateway::configured_platform_ids();
        let mut scan_workspaces = Vec::new();
        let mut seen_ws = HashSet::new();
        let mut push_ws = |p: PathBuf| {
            let canon = std::fs::canonicalize(&p).unwrap_or(p);
            let key = strip_win_unc(&canon);
            #[cfg(windows)]
            let key = key.to_ascii_lowercase();
            if !key.is_empty() && seen_ws.insert(key) {
                scan_workspaces.push(canon);
            }
        };
        if let Some(ref filter_ws) = scoped_clone {
            push_ws(filter_ws.clone());
        } else {
            push_ws(canon_default_clone.clone());
        }
        for ows in open_workspaces {
            push_ws(ows);
        }
        for kws in ziagent_harness::usage::known_chat_workspaces(&[]) {
            push_ws(kws);
        }

        let mut open_by_key: HashMap<String, (String, String, u64)> =
            HashMap::with_capacity(open_by_dir.len());
        for (p, v) in open_by_dir {
            let k = strip_win_unc(&p);
            #[cfg(windows)]
            let k = k.to_ascii_lowercase();
            open_by_key.insert(k, v);
        }

        let mut seen_dirs = HashSet::new();
        let mut saved = Vec::new();
        let mut cache_updates: Vec<(PathBuf, u64, u64, String, Option<String>)> = Vec::new();
        let mut scanned_dirs: Vec<PathBuf> = Vec::new();
        for ws_canon in scan_workspaces {
            let ws_display = strip_win_unc(&ws_canon);
            let sessions_dir = ws_canon.join(".ziagent/sessions");
            if !sessions_dir.is_dir() {
                continue;
            }
            let sessions_dir_canon = std::fs::canonicalize(&sessions_dir).unwrap_or(sessions_dir);
            for name in session::list(&sessions_dir_canon)? {
                let entry_dir = sessions_dir_canon.join(&name);
                let dir_display = strip_win_unc(&entry_dir);
                #[cfg(windows)]
                let dir_key = dir_display.to_ascii_lowercase();
                #[cfg(not(windows))]
                let dir_key = dir_display.clone();
                if !seen_dirs.insert(dir_key.clone()) {
                    continue;
                }
                let open_entry = open_by_key.get(&dir_key);
                let open_sid = open_entry.map(|(id, _, _)| id.clone());
                if open_sid.is_none()
                    && (archived_keys.contains(&dir_key)
                        || archived_keys.contains(&norm_archive_key(&format!("{ws_display}::{name}"))))
                {
                    continue;
                }
                let mod_ms = ziagent_harness::saved_session_modified(&entry_dir)
                    .ok()
                    .flatten()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let mut is_ghost = false;
                let (title, meta_sid, effective_ms) = if let Some((_, open_title, live_ms)) = open_entry {
                    let resolved_ms = if *live_ms > 0 { *live_ms } else { mod_ms };
                    (
                        if open_title != &name { open_title.clone() } else { String::new() },
                        None,
                        resolved_ms,
                    )
                } else if let Some((cached_mod_ms, cached_req_ms, cached_title, cached_sid)) = cache_read.get(&entry_dir)
                    && *cached_mod_ms == mod_ms && !cached_title.is_empty()
                {
                    (cached_title.clone(), cached_sid.clone(), *cached_req_ms)
                } else if let Some(meta) = ziagent_harness::saved_session_meta(&entry_dir) {
                    let resolved_sid = meta.session_id.clone().or_else(|| {
                        uuid::Uuid::parse_str(&name).ok().map(|_| name.clone())
                    });
                    cache_updates.push((entry_dir.clone(), mod_ms, meta.updated_ms, meta.title.clone(), resolved_sid.clone()));
                    if !meta.has_user { is_ghost = true; }
                    (meta.title, resolved_sid, meta.updated_ms)
                } else {
                    (String::new(), None, mod_ms)
                };
                if is_ghost { continue; }
                let sid = open_sid.or(meta_sid);
                // 远程渠道收纳：渠道已配置且会话有实际消息时才标注来源（桌面/手机端据此单独成组）。
                let source = match gateway_source_of(&name, &configured_channels) {
                    Some(id) if session_dir_has_messages(&entry_dir) => id.to_owned(),
                    _ => String::new(),
                };
                scanned_dirs.push(entry_dir.clone());
                saved.push(SavedSessionEntry {
                    is_open: open_entry.is_some(),
                    session_id: sid,
                    title,
                    updated_ms: effective_ms,
                    name,
                    workspace: ws_display.clone(),
                    session_dir: dir_display,
                    source,
                    summary: String::new(),
                });
            }
        }
        let cat_ws = scoped_clone
            .as_deref()
            .map(strip_win_unc)
            .unwrap_or_else(|| strip_win_unc(&canon_default_clone));
        Ok((saved, cache_updates, scanned_dirs, cat_ws))
    })
    .await
    .map_err(|e| e.to_string())??;
    {
        let scanned: HashSet<PathBuf> = scanned_dirs.into_iter().collect();
        let mut cache_write = saved_meta_cache.write().await;
        for (dir, mod_ms, req_ms, title, sid) in cache_updates {
            cache_write.insert(dir, (mod_ms, req_ms, title, sid));
        }
        // 瘦身：只保留本次扫描集合内的条目（已删/已归档/不在本次工作区集合内的会话不再常驻）。
        cache_write.retain(|dir, _| scanned.contains(dir));
        // 硬上限：超出 2048 条时淘汰更新时间最旧者（HashMap 无插入序，用 req_ms/mod_ms 界定新旧）。
        if cache_write.len() > SAVED_META_CACHE_MAX_ENTRIES {
            let mut by_age: Vec<(u64, u64, PathBuf)> = cache_write
                .iter()
                .map(|(dir, (mod_ms, req_ms, _, _))| (*req_ms, *mod_ms, dir.clone()))
                .collect();
            by_age.sort();
            let excess = by_age.len() - SAVED_META_CACHE_MAX_ENTRIES;
            for (_, _, dir) in by_age.into_iter().take(excess) {
                cache_write.remove(&dir);
            }
        }
        // 元数据缓存不再单独落盘 JSON：目录构建结果由 daemon.rs 同步进 SQLite
        // 会话目录库（跨重启真源），内存缓存仅本进程加速。
    }
    saved.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then_with(|| a.name.cmp(&b.name)));
    Ok(SessionCatalog {
        workspace: catalog_ws,
        open,
        saved,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActiveSessionRecord {
    pub name: String,
    pub workspace: String,
    pub session_dir: String,
    #[serde(default)]
    pub was_busy: bool,
    #[serde(default)]
    pub updated_ms: u64,
}

static ACTIVE_SESSIONS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn active_dir_key(path: &Path) -> String {
    let s = strip_win_unc(path);
    #[cfg(windows)]
    { s.to_ascii_lowercase() }
    #[cfg(not(windows))]
    { s }
}

fn read_active_list(path: &Path) -> Vec<ActiveSessionRecord> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<ActiveSessionRecord>>(&b).ok())
        .unwrap_or_default()
}

pub(crate) fn record_busy_session_state(
    local_root: &Path,
    session_dir: &Path,
    workspace: &Path,
    name: &str,
    busy: bool,
) {
    let _guard = ACTIVE_SESSIONS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = local_root.join("active_sessions.json");
    let key = active_dir_key(session_dir);
    let mut list = read_active_list(&path);
    list.retain(|r| active_dir_key(Path::new(&r.session_dir)) != key);
    if busy {
        list.push(ActiveSessionRecord {
            name: name.to_owned(),
            workspace: strip_win_unc(workspace),
            session_dir: strip_win_unc(session_dir),
            was_busy: true,
            updated_ms: now_epoch_ms(),
        });
    }
    if list.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
        let _ = crate::http::write_private_file_atomic(&path, &bytes);
    }
}

pub(crate) fn write_restart_recovery_records(local_root: &Path, records: &[ActiveSessionRecord]) {
    let _guard = ACTIVE_SESSIONS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let rec_path = local_root.join("recovery_sessions.json");
    let act_path = local_root.join("active_sessions.json");
    let _ = std::fs::remove_file(&act_path);
    if records.is_empty() {
        let _ = std::fs::remove_file(&rec_path);
    } else if let Ok(bytes) = serde_json::to_vec_pretty(records) {
        let _ = crate::http::write_private_file_atomic(&rec_path, &bytes);
    }
}

pub(crate) fn take_recovery_records(local_root: &Path) -> Vec<ActiveSessionRecord> {
    let _guard = ACTIVE_SESSIONS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let rec_path = local_root.join("recovery_sessions.json");
    let act_path = local_root.join("active_sessions.json");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for path in [&rec_path, &act_path] {
        for r in read_active_list(path) {
            if !r.was_busy {
                continue;
            }
            let sdir = PathBuf::from(&r.session_dir);
            if !sdir.join("logs/session.jsonl").is_file() {
                continue;
            }
            let key = active_dir_key(&sdir);
            if seen.insert(key) {
                out.push(r);
            }
        }
        let _ = std::fs::remove_file(path);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_catalog_watcher(
    session_id: String,
    name: String,
    workspace: PathBuf,
    session_dir: PathBuf,
    local_root: PathBuf,
    mut views: watch::Receiver<Arc<View>>,
    events_tx: broadcast::Sender<String>,
    catalog_epoch: Arc<AtomicU64>,
    last_active_ms: Arc<AtomicU64>,
    saved_meta_cache: Arc<RwLock<HashMap<PathBuf, (u64, u64, String, Option<String>)>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut prev = {
            let v = views.borrow().clone();
            (
                v.session.session_title.clone(),
                v.session.task_title.clone(),
                v.session.busy,
                v.session.model.clone(),
                v.session.last_request_ms,
            )
        };
        if prev.2 {
            record_busy_session_state(&local_root, &session_dir, &workspace, &name, true);
        }
        if prev.4 > 0 {
            let _ = last_active_ms.fetch_max(prev.4, Ordering::Relaxed);
        }
        while views.changed().await.is_ok() {
            let cur = {
                let v = views.borrow_and_update().clone();
                if v.closed {
                    break;
                }
                (
                    v.session.session_title.clone(),
                    v.session.task_title.clone(),
                    v.session.busy,
                    v.session.model.clone(),
                    v.session.last_request_ms,
                )
            };
            if cur.2 != prev.2 {
                record_busy_session_state(&local_root, &session_dir, &workspace, &name, cur.2);
            }
            if cur.4 > prev.4 && cur.4 > 0 {
                let _ = last_active_ms.fetch_max(cur.4, Ordering::Relaxed);
            }
            if (cur.0 != prev.0) || (cur.1 != prev.1) || (cur.2 != prev.2) || (cur.3 != prev.3) || (cur.4 != prev.4) {
                if cur.0 != prev.0 || cur.1 != prev.1 {
                    saved_meta_cache.write().await.remove(&session_dir);
                }
                prev = cur;
                catalog_epoch.fetch_add(1, Ordering::Release);
                let _ = events_tx.send(session_id.clone());
            } else {
                prev.4 = cur.4;
            }
        }
    })
}

pub(crate) fn summary_from_view(
    name: &str,
    workspace: &Path,
    view: &View,
    fallback_id: Option<&str>,
) -> SessionSummary {
    let s: &SessionView = &view.session;
    let todo_stats = s.todo.as_ref().map(TodoList::stats).unwrap_or_default();
    let title = if !s.session_title.trim().is_empty() {
        s.session_title.clone()
    } else if !s.task_title.trim().is_empty() {
        s.task_title.clone()
    } else {
        String::new()
    };
    let ws = strip_win_unc(workspace);
    SessionSummary {
        session_id: if s.session_id.is_empty() {
            fallback_id.unwrap_or(name).to_owned()
        } else {
            s.session_id.clone()
        },
        name: name.to_owned(),
        title,
        workspace: ws,
        model: s.model.clone(),
        effort: s.effort.clone(),
        busy: s.busy,
        todo_done: todo_stats.done,
        todo_total: todo_stats.total,
        active_agents: s
            .agents
            .iter()
            .filter(|a| {
                a["busy"].as_bool() == Some(true)
                    || a["task"]["status"].as_str() == Some("running")
                    || a["status"].as_str() == Some("running")
            })
            .count(),
        error: view.error.clone(),
    }
}

#[cfg(test)]
mod gateway_source_tests {
    use super::*;

    #[test]
    fn identifies_only_configured_gateway_channels() {
        let configured = ["qq", "wechat"];
        assert_eq!(gateway_source_of("im-qq-users_ABC123", &configured), Some("qq"));
        assert_eq!(gateway_source_of("im-qq-users_ABC123-g3", &configured), Some("qq"));
        assert_eq!(gateway_source_of("im-wechat-o9cq80z", &configured), Some("wechat"));
        assert_eq!(gateway_source_of("im-telegram-12345", &configured), None);
        assert_eq!(gateway_source_of("3ff147fe-90a2-4601-a8b9-be957323c352", &configured), None);
        assert_eq!(gateway_source_of("im-qq-users_ABC", &[]), None);
    }

    #[test]
    fn has_messages_requires_nonempty_jsonl() {
        let dir = std::env::temp_dir().join(format!(
            "ziagent-catalog-src-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create temp session dir");
        assert!(!session_dir_has_messages(&dir));
        std::fs::write(dir.join("session.jsonl"), b"").expect("write empty log");
        assert!(!session_dir_has_messages(&dir));
        std::fs::write(dir.join("session.jsonl"), b"{\"role\":\"user\"}\n").expect("write log");
        assert!(session_dir_has_messages(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
