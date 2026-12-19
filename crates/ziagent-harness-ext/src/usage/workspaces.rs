//! 用量与会话目录共用的工作区发现与持久登记辅助。
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{atomic_write_json, strip_win_unc, ziagent_home};

const MAX_KNOWN_WORKSPACES: usize = 256;
const KNOWN_WS_CACHE_TTL: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct CachedWsIndex {
    #[serde(default)]
    sessions: HashMap<String, CachedWsItem>,
}

#[derive(Deserialize)]
struct CachedWsItem {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    workspace: String,
}

fn known_workspaces_cache() -> &'static Mutex<HashSet<String>> {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashSet::new()))
}

struct CachedHomeWorkspaces {
    home: PathBuf,
    built_at: Instant,
    paths: Vec<PathBuf>,
}

fn chat_workspaces_ttl_cache() -> &'static Mutex<Option<CachedHomeWorkspaces>> {
    static CACHE: OnceLock<Mutex<Option<CachedHomeWorkspaces>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub fn record_known_workspace(workspace: &Path) {
    let Some(home) = ziagent_home() else {
        return;
    };
    let canon = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let tmp = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
    if canon.starts_with(&tmp) {
        return;
    }
    let clean = strip_win_unc(&canon);
    if clean.trim().is_empty() {
        return;
    }
    {
        let guard = known_workspaces_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.contains(&clean) {
            return;
        }
    }
    let reg_path = home.join("local/known_workspaces.json");
    let mut list: Vec<String> = fs::read(&reg_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if !list.iter().any(|p| p.eq_ignore_ascii_case(&clean)) {
        list.insert(0, clean.clone());
        list.truncate(MAX_KNOWN_WORKSPACES);
        let _ = atomic_write_json(&reg_path, &list);
        *chat_workspaces_ttl_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    let mut guard = known_workspaces_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.extend(list);
    guard.insert(clean);
}

fn collect_registered_and_daily(home: &Path, push: &mut dyn FnMut(PathBuf)) {
    if let Ok(bytes) = fs::read(home.join("local/known_workspaces.json"))
        && let Ok(list) = serde_json::from_slice::<Vec<String>>(&bytes)
    {
        for item in list {
            push(PathBuf::from(item));
        }
    }
    if let Some(user_root) = home.parent() {
        for daily_name in ["ziagent"] {
            if let Ok(entries) = fs::read_dir(user_root.join(daily_name)) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        push(path);
                    }
                }
            }
        }
    }
}

pub(super) fn load_known_workspaces(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |p: PathBuf| {
        let key = strip_win_unc(&p).to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) && p.is_dir() {
            out.push(p);
        }
    };
    for p in extra {
        push(p.clone());
    }
    if let Some(home) = ziagent_home() {
        collect_registered_and_daily(&home, &mut push);
        let personal = home.join("personal");
        if personal.is_dir() {
            push(personal);
        }
    }
    out
}

/// 返回用户可见的所有已知普通聊天工作区（包含用户主目录 `~/.ziagent/sessions`、每日 `~/ziagent/*`、`known_workspaces.json` 与已缓存的聊天工作区，排除临时目录和内部 Bot/定时/Muse 目录）。
pub fn known_chat_workspaces(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let tmp = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
    let home = ziagent_home();
    let canon_of = |p: PathBuf| fs::canonicalize(&p).unwrap_or(p);
    let canon_home = home.as_ref().map(|h| canon_of(h.clone()));
    let home_in_tmp = canon_home.as_ref().is_some_and(|h| h.starts_with(&tmp));
    let excluded_roots: Vec<PathBuf> = home
        .as_ref()
        .map(|h| {
            [
                canon_of(h.clone()),
                canon_of(h.join("bot-workspace")),
                canon_of(h.join("personal")),
                canon_of(h.join("schedules")),
            ]
            .into_iter()
            .collect()
        })
        .unwrap_or_default();

    let mut push = |p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let canon = canon_of(p);
        if !home_in_tmp && canon.starts_with(&tmp) {
            return;
        }
        if excluded_roots
            .iter()
            .enumerate()
            .any(|(idx, ex)| if idx == 3 { canon.starts_with(ex) } else { &canon == ex })
        {
            return;
        }
        let key = strip_win_unc(&canon).to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            out.push(canon);
        }
    };

    for p in extra {
        push(p.clone());
    }
    if let Some(ref h) = home {
        let home_key = canon_home.as_ref().unwrap_or(h);
        let cached_home = {
            let guard = chat_workspaces_ttl_cache()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .as_ref()
                .filter(|c| c.home == *home_key && c.built_at.elapsed() < KNOWN_WS_CACHE_TTL)
                .map(|c| c.paths.clone())
        };
        if let Some(paths) = cached_home {
            for p in paths {
                let key = strip_win_unc(&p).to_ascii_lowercase();
                if !key.is_empty() && seen.insert(key) && p.is_dir() {
                    out.push(p);
                }
            }
            return out;
        }

        let mut home_paths = Vec::new();
        let mut home_seen = HashSet::new();
        let mut push_home = |p: PathBuf| {
            if !p.is_dir() {
                return;
            }
            let canon = canon_of(p);
            if !home_in_tmp && canon.starts_with(&tmp) {
                return;
            }
            if excluded_roots
                .iter()
                .enumerate()
                .any(|(idx, ex)| if idx == 3 { canon.starts_with(ex) } else { &canon == ex })
            {
                return;
            }
            let key = strip_win_unc(&canon).to_ascii_lowercase();
            if !key.is_empty() && home_seen.insert(key) {
                home_paths.push(canon);
            }
        };

        if let Some(user_root) = h.parent()
            && h.join("sessions").is_dir()
        {
            push_home(user_root.to_path_buf());
        }
        collect_registered_and_daily(h, &mut push_home);
        if let Ok(bytes) = fs::read(h.join("local/usage_cache_v1.json"))
            && let Ok(idx) = serde_json::from_slice::<CachedWsIndex>(&bytes)
        {
            for item in idx.sessions.values() {
                if item.kind == "chat" && !item.workspace.is_empty() {
                    push_home(PathBuf::from(&item.workspace));
                }
            }
        }
        *chat_workspaces_ttl_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(CachedHomeWorkspaces {
            home: home_key.clone(),
            built_at: Instant::now(),
            paths: home_paths.clone(),
        });
        for p in home_paths {
            let key = strip_win_unc(&p).to_ascii_lowercase();
            if !key.is_empty() && seen.insert(key) {
                out.push(p);
            }
        }
    }
    out
}
