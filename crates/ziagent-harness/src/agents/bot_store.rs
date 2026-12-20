//! 持久 Bot 磁盘存储（profile.json / stats.json / memory.json / deleted 墓碑与旧快照兼容）。
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ziagent_runtime::prelude::Runtime;

use super::{AgentEnvironment, now};

fn bot_schema_version() -> u32 {
    3
}

pub const AVATAR_SHAPES: [&str; 10] = [
    "blob", "pill", "drop", "pebble", "flower", "cloud", "cat", "hex", "bean", "tri",
];
pub const AVATAR_COLORS: [&str; 8] = [
    "orange", "amber", "coral", "sky", "mint", "indigo", "rose", "slate",
];
pub const AVATAR_EYES: [&str; 5] = ["marks", "dot", "oval", "pixel", "sleepy"];

fn default_avatar_shape() -> String {
    "blob".to_owned()
}
fn default_avatar_color() -> String {
    "orange".to_owned()
}
fn default_avatar_eyes() -> String {
    "marks".to_owned()
}
fn default_group_round_limit() -> u32 {
    999
}
fn default_registered() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAvatar {
    #[serde(default = "default_avatar_shape")]
    pub shape: String,
    #[serde(default = "default_avatar_color")]
    pub color: String,
    #[serde(default = "default_avatar_eyes")]
    pub eyes: String,
}

impl Default for BotAvatar {
    fn default() -> Self {
        Self {
            shape: default_avatar_shape(),
            color: default_avatar_color(),
            eyes: default_avatar_eyes(),
        }
    }
}

pub fn default_avatar_for(name: &str) -> BotAvatar {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in name.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let s_idx = (hash as usize) % AVATAR_SHAPES.len();
    let c_idx = ((hash >> 8) as usize) % AVATAR_COLORS.len();
    let e_idx = ((hash >> 16) as usize) % AVATAR_EYES.len();
    BotAvatar {
        shape: AVATAR_SHAPES[s_idx].to_owned(),
        color: AVATAR_COLORS[c_idx].to_owned(),
        eyes: AVATAR_EYES[e_idx].to_owned(),
    }
}

fn normalize_avatar(raw: BotAvatar, fallback_name: &str) -> Result<BotAvatar, String> {
    let fallback = default_avatar_for(fallback_name);
    let shape = if raw.shape.trim().is_empty() {
        fallback.shape
    } else {
        let s = raw.shape.trim().to_ascii_lowercase();
        if !AVATAR_SHAPES.contains(&s.as_str()) {
            return Err(format!("不支持的 Bot 头像形状：{s}"));
        }
        s
    };
    let color = if raw.color.trim().is_empty() {
        fallback.color
    } else {
        let c = raw.color.trim().to_ascii_lowercase();
        if !AVATAR_COLORS.contains(&c.as_str()) {
            return Err(format!("不支持的 Bot 头像颜色：{c}"));
        }
        c
    };
    let eyes = if raw.eyes.trim().is_empty() {
        fallback.eyes
    } else {
        let e = raw.eyes.trim().to_ascii_lowercase();
        if !AVATAR_EYES.contains(&e.as_str()) {
            return Err(format!("不支持的 Bot 眼神样式：{e}"));
        }
        e
    };
    Ok(BotAvatar { shape, color, eyes })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotGlobalSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace: Option<String>,
    #[serde(default = "default_group_round_limit")]
    pub default_group_round_limit: u32,
    #[serde(default)]
    pub isolate_group_worktrees: bool,
    #[serde(default)]
    pub effective_default_workspace: String,
}

impl Default for BotGlobalSettings {
    fn default() -> Self {
        Self {
            default_workspace: None,
            default_group_round_limit: default_group_round_limit(),
            isolate_group_worktrees: false,
            effective_default_workspace: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BotSettingsUpdate {
    #[serde(default)]
    pub default_workspace: Option<String>,
    #[serde(default)]
    pub default_group_round_limit: Option<u32>,
    #[serde(default)]
    pub isolate_group_worktrees: Option<bool>,
}

pub(super) fn valid_bot_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub(crate) struct BotStats {
    #[serde(default)]
    pub total_runs: u64,
    #[serde(default)]
    pub total_model_calls: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub last_active_at: u64,
    #[serde(default)]
    pub session_refs: Vec<String>,
}

fn default_bot_mem_version() -> u64 {
    1
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct BotMemoryEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default = "default_bot_mem_version")]
    pub version: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub revoked: bool,
    pub updated_at: u64,
    #[serde(default)]
    pub session_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct BotProfile {
    #[serde(default = "bot_schema_version")]
    pub schema_version: u32,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<BotAvatar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_prompt: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_delegate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starter_prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_style: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_gate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_summary_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_keep_percent: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSummary {
    pub name: String,
    pub scope: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    #[serde(default)]
    pub avatar: BotAvatar,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_delegate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace: Option<String>,
    #[serde(default)]
    pub effective_workspace: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starter_prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_style: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_gate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_summary_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_keep_percent: Option<u8>,
    #[serde(default = "default_registered")]
    pub registered: bool,
    pub memory_count: usize,
    pub total_runs: u64,
    pub total_tokens: u64,
    pub last_active_at: u64,
    #[serde(default)]
    pub session_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default)]
    pub has_error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSessionRecord {
    pub topic: String,
    pub title: String,
    pub session_id: String,
    pub updated_ms: u64,
    #[serde(default)]
    pub turn_count: usize,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BotUpsertRequest {
    pub name: String,
    #[serde(default = "default_bot_scope_name")]
    pub scope: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub tagline: Option<String>,
    #[serde(default)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub role_prompt: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub context_limit: Option<u32>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub can_delegate: Option<bool>,
    #[serde(default)]
    pub default_workspace: Option<String>,
    #[serde(default)]
    pub starter_prompts: Option<Vec<String>>,
    #[serde(default)]
    pub memory_note: Option<String>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub pinned_constraints: Option<Vec<String>>,
    #[serde(default)]
    pub verify_gate: Option<bool>,
    #[serde(default)]
    pub compaction_summary_percent: Option<u8>,
    #[serde(default)]
    pub compaction_keep_percent: Option<u8>,
    #[serde(default)]
    pub replace_overrides: bool,
}

pub const DEFAULT_BOT_SCOPE: &str = "global";
pub const DEFAULT_BOT_NAME: &str = "default";

fn default_bot_scope_name() -> String {
    "global".to_owned()
}

fn user_ziagent_home() -> Result<PathBuf, String> {
    if let Some(custom) = std::env::var_os("ZIAGENT_BOTS_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(custom));
    }
    ziagent_core::paths::ziagent_home_dir().ok_or_else(|| "找不到用户 .ziagent 目录".into())
}

pub fn default_bot_workspace_dir() -> Result<PathBuf, String> {
    Ok(user_ziagent_home()?.join("bot-workspace"))
}

fn bot_settings_path() -> Result<PathBuf, String> {
    Ok(user_ziagent_home()?.join("bots").join("settings.json"))
}

fn clean_workspace_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if trimmed.len() > 3 {
        trimmed.trim_end_matches(['/', '\\'])
    } else {
        trimmed
    };
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

pub fn get_bot_settings() -> Result<BotGlobalSettings, String> {
    let path = bot_settings_path()?;
    let mut cfg: BotGlobalSettings = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("读取 Bot 全局设置失败：{e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BotGlobalSettings::default(),
        Err(e) => return Err(format!("读取 Bot 全局设置失败：{e}")),
    };
    cfg.default_workspace = cfg.default_workspace.as_deref().and_then(clean_workspace_str);
    cfg.default_group_round_limit = cfg.default_group_round_limit.clamp(2, 999);
    cfg.effective_default_workspace = cfg
        .default_workspace
        .clone()
        .unwrap_or_else(|| {
            default_bot_workspace_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        });
    Ok(cfg)
}

pub fn update_bot_settings(req: BotSettingsUpdate) -> Result<BotGlobalSettings, String> {
    let mut cur = get_bot_settings().unwrap_or_default();
    if let Some(ws_raw) = req.default_workspace {
        if let Some(clean) = clean_workspace_str(&ws_raw) {
            let p = PathBuf::from(&clean);
            if !p.is_absolute() {
                return Err("Bot 默认工作路径必须是绝对路径".into());
            }
            std::fs::create_dir_all(&p)
                .map_err(|e| format!("无法创建 Bot 默认工作路径 {}：{e}", p.display()))?;
            cur.default_workspace = Some(clean);
        } else {
            cur.default_workspace = None;
        }
    }
    if let Some(limit) = req.default_group_round_limit {
        cur.default_group_round_limit = limit.clamp(2, 999);
    }
    if let Some(isolate) = req.isolate_group_worktrees {
        cur.isolate_group_worktrees = isolate;
    }
    let fallback_ws = default_bot_workspace_dir()?;
    cur.effective_default_workspace = cur
        .default_workspace
        .clone()
        .unwrap_or_else(|| fallback_ws.display().to_string());
    let path = bot_settings_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&cur).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&path, &bytes)
        .map_err(|e| format!("保存 Bot 全局设置失败：{e}"))?;
    Ok(cur)
}

pub fn resolve_bot_workspace(bot_default_workspace: Option<&str>) -> Result<PathBuf, String> {
    let path = if let Some(custom) = bot_default_workspace.and_then(clean_workspace_str) {
        PathBuf::from(custom)
    } else {
        let settings = get_bot_settings()?;
        if let Some(global_ws) = settings.default_workspace {
            PathBuf::from(global_ws)
        } else {
            default_bot_workspace_dir()?
        }
    };
    if !path.is_dir() {
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("无法准备 Bot 工作目录 {}：{e}", path.display()))?;
    }
    Ok(path)
}

pub(super) fn bot_root_for_workspace(workspace: &Path, scope: &str) -> Result<PathBuf, String> {
    match scope {
        "project" => Ok(workspace.join(".ziagent/bots")),
        "global" => Ok(user_ziagent_home()?.join("bots")),
        _ => Err("bot_scope 需要 project/global".into()),
    }
}

pub fn bot_folder_for_workspace(workspace: &Path, scope: &str, name: &str) -> Result<PathBuf, String> {
    if !valid_bot_name(name) {
        return Err("bot_name 无效".into());
    }
    Ok(bot_root_for_workspace(workspace, scope)?.join(name))
}

pub(super) fn bot_root(rt: &Runtime, scope: &str) -> Result<PathBuf, String> {
    match scope {
        "project" => Ok(rt.store.resource::<AgentEnvironment>().bot_dir.clone()),
        other => bot_root_for_workspace(&rt.store.resource::<AgentEnvironment>().workspace, other),
    }
}

pub(crate) fn bot_folder_in_rt(rt: &Runtime, scope: &str, name: &str) -> Result<PathBuf, String> {
    if !valid_bot_name(name) {
        return Err("bot_name 无效".into());
    }
    Ok(bot_root(rt, scope)?.join(name))
}

pub(crate) fn read_bot_profile(folder: &Path) -> Result<Option<BotProfile>, String> {
    fn read_opt(path: &Path) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("无法读取 Bot 配置 {}：{e}", path.display())),
        }
    }
    if folder.join("deleted").exists() {
        return Ok(None);
    }
    if let Some(bytes) = read_opt(&folder.join("profile.json"))? {
        return serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("Bot 配置无效：{e}"));
    }
    #[derive(Deserialize)]
    struct Legacy {
        task: LegacyTask,
        model: Option<String>,
        effort: Option<String>,
    }
    #[derive(Deserialize)]
    struct LegacyTask {
        profile: String,
    }
    let bytes = match read_opt(&folder.join("snapshot.json"))? {
        Some(b) => Some(b),
        None => read_opt(&folder.with_extension("json"))?,
    };
    bytes
        .map(|bytes| {
            let saved: Legacy =
                serde_json::from_slice(&bytes).map_err(|e| format!("Bot 快照无效：{e}"))?;
            Ok(BotProfile {
                schema_version: 2,
                profile: saved.task.profile,
                model: saved.model,
                effort: saved.effort,
                ..Default::default()
            })
        })
        .transpose()
}

pub(crate) fn publish_bot_profile(
    folder: &Path,
    profile: &BotProfile,
    overwrite: bool,
) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let tombstone = folder.join("deleted");
    let was_deleted = tombstone.exists();
    if was_deleted
        && let Err(e) = std::fs::remove_file(&tombstone)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("无法清理已删除 Bot 标记：{e}"));
    }
    let bytes = serde_json::to_vec(profile).map_err(|e| e.to_string())?;
    let path = folder.join("profile.json");
    if overwrite || was_deleted {
        ziagent_tools::fs::write_atomic(&path, &bytes).map_err(|e| format!("无法保存 Bot 配置：{e}"))
    } else {
        match ziagent_tools::fs::write_new(&path, &bytes) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(format!("无法保存 Bot 配置：{e}")),
        }
    }
}

pub(crate) fn read_bot_memory(folder: &Path) -> Vec<BotMemoryEntry> {
    std::fs::read(folder.join("memory.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn append_bot_memory(folder: &Path, entry: BotMemoryEntry) -> Result<(), String> {
    upsert_bot_memory(folder, entry).map(|_| ())
}

pub(crate) fn upsert_bot_memory(
    folder: &Path,
    mut entry: BotMemoryEntry,
) -> Result<BotMemoryEntry, String> {
    let mut entries = read_bot_memory(folder);
    if let Some(ref k) = entry.key
        && !k.trim().is_empty()
    {
        if let Some(pos) = entries.iter().position(|e| e.key.as_deref() == Some(k.as_str())) {
            let prev = entries.remove(pos);
            entry.version = prev.version.saturating_add(1).max(1);
            entry.revoked = false;
        } else {
            entry.version = entry.version.max(1);
        }
    } else if entries
        .last()
        .is_some_and(|last| !last.revoked && last.summary == entry.summary && last.session_id == entry.session_id)
    {
        return Ok(entries.last().cloned().unwrap_or(entry));
    } else {
        entry.version = entry.version.max(1);
    }
    entries.push(entry.clone());
    if entries.len() > 64 {
        entries.drain(..entries.len() - 64);
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&entries).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&folder.join("memory.json"), &bytes)
        .map_err(|e| e.to_string())?;
    Ok(entry)
}

pub(crate) fn revoke_bot_memory(
    folder: &Path,
    key_or_summary: &str,
    now_secs: u64,
) -> Result<Option<BotMemoryEntry>, String> {
    let target = key_or_summary.trim();
    if target.is_empty() {
        return Ok(None);
    }
    let mut entries = read_bot_memory(folder);
    let idx = entries
        .iter()
        .rposition(|e| !e.revoked && e.key.as_deref() == Some(target))
        .or_else(|| {
            entries
                .iter()
                .rposition(|e| !e.revoked && e.summary == target)
        });
    let Some(i) = idx else {
        return Ok(None);
    };
    entries[i].revoked = true;
    entries[i].version = entries[i].version.saturating_add(1);
    entries[i].updated_at = now_secs;
    let updated = entries[i].clone();
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&entries).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&folder.join("memory.json"), &bytes)
        .map_err(|e| e.to_string())?;
    Ok(Some(updated))
}

pub(crate) fn read_bot_stats(folder: &Path) -> BotStats {
    std::fs::read(folder.join("stats.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn update_bot_stats(
    folder: &Path,
    model_calls: u64,
    tokens: u64,
    session_ref: &str,
) -> Result<BotStats, String> {
    let mut stats = read_bot_stats(folder);
    stats.total_runs = stats.total_runs.saturating_add(1);
    stats.total_model_calls = stats.total_model_calls.saturating_add(model_calls);
    stats.total_tokens = stats.total_tokens.saturating_add(tokens);
    stats.last_active_at = now();
    if !session_ref.is_empty() && !stats.session_refs.iter().any(|r| r == session_ref) {
        stats.session_refs.push(session_ref.to_owned());
        if stats.session_refs.len() > 32 {
            stats.session_refs.drain(..stats.session_refs.len() - 32);
        }
    }
    let bytes = serde_json::to_vec(&stats).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&folder.join("stats.json"), &bytes).map_err(|e| e.to_string())?;
    Ok(stats)
}

fn latest_bot_session_id_in_folder(folder: &std::path::Path) -> String {
    let root = folder.join("sessions");
    let mut best: (Option<std::time::SystemTime>, String) = (None, String::new());
    if let Ok(rd) = std::fs::read_dir(&root) {
        for entry in rd.filter_map(|e| e.ok()) {
            let logs = entry.path().join("logs");
            if let Ok(lrd) = std::fs::read_dir(&logs) {
                for f in lrd.filter_map(|e| e.ok()) {
                    let p = f.path();
                    if p.extension().is_some_and(|x| x == "jsonl")
                        && p.file_stem().is_some_and(|s| s != "session")
                    {
                        let m = std::fs::metadata(&p)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        if best.0.is_none_or(|b| m > b) {
                            best = (
                                Some(m),
                                p.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                            );
                        }
                    }
                }
            }
        }
    }
    best.1
}

/// 按 Bot 身份更新统计账本（仅当该 Bot 已持久化在磁盘时写入，覆盖普通默认 Bot、1v1 单聊、群聊与定时 Bot）。
pub(crate) fn update_bot_stats_for_identity_in_rt(
    rt: &Runtime,
    scope: &str,
    name: &str,
    model_calls: u64,
    tokens: u64,
    session_ref: &str,
) -> Result<Option<BotStats>, String> {
    if !valid_bot_name(name) {
        return Ok(None);
    }
    let folder = bot_folder_in_rt(rt, scope, name)?;
    if folder.join("deleted").exists() {
        return Ok(None);
    }
    if !folder.join("profile.json").is_file() {
        if scope == DEFAULT_BOT_SCOPE && name == DEFAULT_BOT_NAME {
            let _ = ensure_default_bot_at_folder(folder.clone())?;
        } else {
            return Ok(None);
        }
    }
    let derived_ref = if session_ref.is_empty() {
        latest_bot_session_id_in_folder(&folder)
    } else {
        String::new()
    };
    let session_ref = if session_ref.is_empty() {
        derived_ref.as_str()
    } else {
        session_ref
    };
    update_bot_stats(&folder, model_calls, tokens, session_ref).map(Some)
}

pub(crate) fn summarize_bot_at_folder(
    scope: &str,
    name: &str,
    folder: &Path,
) -> Result<Option<BotSummary>, String> {
    let Some(prof) = read_bot_profile(folder)? else {
        return Ok(None);
    };
    let global_ws = get_bot_settings()
        .map(|s| s.effective_default_workspace)
        .unwrap_or_default();
    Ok(Some(summarize_bot(scope, name, folder, &prof, &global_ws)))
}

fn ensure_default_bot_at_folder(folder: PathBuf) -> Result<(BotSummary, PathBuf), String> {
    if let Some(summary) = summarize_bot_at_folder(DEFAULT_BOT_SCOPE, DEFAULT_BOT_NAME, &folder)? {
        return Ok((summary, folder));
    }
    let prof = BotProfile {
        schema_version: bot_schema_version(),
        profile: "general".into(),
        display_name: Some("ZiAgent 通用助手".into()),
        tagline: Some("可自主沉淀技能、记忆与方法论的通用 AI 伙伴".into()),
        avatar: Some(default_avatar_for(DEFAULT_BOT_NAME)),
        ..Default::default()
    };
    publish_bot_profile(&folder, &prof, true)?;
    let global_ws = get_bot_settings()
        .map(|s| s.effective_default_workspace)
        .unwrap_or_default();
    Ok((
        summarize_bot(DEFAULT_BOT_SCOPE, DEFAULT_BOT_NAME, &folder, &prof, &global_ws),
        folder,
    ))
}

pub(crate) fn ensure_default_bot_in_rt(rt: &Runtime) -> Result<(BotSummary, PathBuf), String> {
    ensure_default_bot_at_folder(bot_folder_in_rt(rt, DEFAULT_BOT_SCOPE, DEFAULT_BOT_NAME)?)
}

/// 零副作用尝试加载指定持久 Bot（`scope:name`）；仅当其已存在磁盘时返回。
pub fn try_load_bot(workspace: &Path, scope: &str, name: &str) -> Option<(BotSummary, PathBuf)> {
    let folder = bot_folder_for_workspace(workspace, scope, name).ok()?;
    summarize_bot_at_folder(scope, name, &folder)
        .ok()
        .flatten()
        .map(|summary| (summary, folder))
}

/// 零副作用尝试加载全局默认通用 Bot（`global:default`）；仅当其已存在磁盘时返回。
pub fn try_load_default_bot(workspace: &Path) -> Option<(BotSummary, PathBuf)> {
    try_load_bot(workspace, DEFAULT_BOT_SCOPE, DEFAULT_BOT_NAME)
}

/// 确保全局默认通用 Bot（`global:default`）存在磁盘并返回其摘要与目录（供普通对话首次自进化或显式配置时物化）。
pub fn ensure_default_bot(workspace: &Path) -> Result<(BotSummary, PathBuf), String> {
    ensure_default_bot_at_folder(bot_folder_for_workspace(
        workspace,
        DEFAULT_BOT_SCOPE,
        DEFAULT_BOT_NAME,
    )?)
}

fn scan_bot_names(dir: &Path) -> Result<BTreeSet<String>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut names = BTreeSet::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_some_and(|s| s == "json") && path.is_file() {
            if let Some(name) = path
                .file_stem()
                .and_then(|n| n.to_str())
                .filter(|n| valid_bot_name(n))
                && !path.with_extension("").join("deleted").exists()
            {
                names.insert(name.to_owned());
            }
        } else if (path.join("profile.json").is_file() || path.join("snapshot.json").is_file())
            && !path.join("deleted").exists()
            && let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| valid_bot_name(n))
        {
            names.insert(name.to_owned());
        }
        if names.len() >= 1000 {
            break;
        }
    }
    Ok(names)
}

fn summarize_bot(
    scope: &str,
    name: &str,
    folder: &Path,
    prof: &BotProfile,
    global_default_ws: &str,
) -> BotSummary {
    let stats = read_bot_stats(folder);
    let memories = read_bot_memory(folder);
    let (session_count, last_topic) = scan_bot_topic_summary(folder);
    let avatar = prof
        .avatar
        .clone()
        .unwrap_or_else(|| default_avatar_for(name));
    let effective_workspace = prof
        .default_workspace
        .as_deref()
        .and_then(clean_workspace_str)
        .unwrap_or_else(|| global_default_ws.to_owned());
    BotSummary {
        name: name.to_owned(),
        scope: scope.to_owned(),
        profile: prof.profile.clone(),
        display_name: prof.display_name.clone(),
        tagline: prof.tagline.clone(),
        avatar,
        role_prompt: prof.role_prompt.clone(),
        model: prof.model.clone(),
        effort: prof.effort.clone(),
        context_limit: prof.context_limit,
        max_output_tokens: prof.max_output_tokens,
        skills: prof.skills.clone(),
        can_delegate: prof.can_delegate,
        default_workspace: prof.default_workspace.clone(),
        effective_workspace,
        starter_prompts: prof.starter_prompts.clone(),
        output_style: prof.output_style.clone(),
        pinned_constraints: prof.pinned_constraints.clone(),
        verify_gate: prof.verify_gate,
        compaction_summary_percent: prof.compaction_summary_percent,
        compaction_keep_percent: prof.compaction_keep_percent,
        registered: true,
        memory_count: memories.iter().filter(|m| !m.revoked).count(),
        total_runs: stats.total_runs,
        total_tokens: stats.total_tokens,
        last_active_at: stats.last_active_at,
        session_count,
        last_topic,
        active_session_id: None,
        busy: false,
        activity: None,
        has_error: false,
    }
}

pub fn valid_topic_name(topic: &str) -> bool {
    !topic.is_empty()
        && !matches!(topic, "." | "..")
        && topic.len() <= 128
        && topic
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

pub fn bot_sessions_dir(workspace: &Path, scope: &str, name: &str) -> Result<PathBuf, String> {
    Ok(bot_folder_for_workspace(workspace, scope, name)?.join("sessions"))
}

pub fn bot_session_dir_for_topic(
    workspace: &Path,
    scope: &str,
    name: &str,
    topic: &str,
) -> Result<PathBuf, String> {
    if !valid_topic_name(topic) {
        return Err("topic 名称无效".into());
    }
    Ok(bot_sessions_dir(workspace, scope, name)?.join(topic))
}

pub fn read_archived_bot_topics(folder: &Path) -> BTreeSet<String> {
    std::fs::read(folder.join("archived_topics.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .map(|list| list.into_iter().filter(|t| valid_topic_name(t)).collect())
        .unwrap_or_default()
}

pub fn write_archived_bot_topics(folder: &Path, topics: &BTreeSet<String>) -> Result<(), String> {
    let list: Vec<&String> = topics.iter().collect();
    let bytes = serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&folder.join("archived_topics.json"), &bytes)
        .map_err(|e| format!("保存 Bot 归档话题失败：{e}"))
}

pub fn set_bot_topic_archived(
    workspace: &Path,
    scope: &str,
    name: &str,
    topic: &str,
    archived: bool,
) -> Result<bool, String> {
    if !valid_topic_name(topic) {
        return Err("topic 名称无效".into());
    }
    let folder = bot_folder_for_workspace(workspace, scope, name)?;
    let topic_dir = folder.join("sessions").join(topic);
    if archived && !topic_dir.is_dir() {
        return Err("未找到指定 Bot 话题目录".into());
    }
    let mut set = read_archived_bot_topics(&folder);
    let changed = if archived {
        set.insert(topic.to_owned())
    } else {
        set.remove(topic)
    };
    if changed {
        write_archived_bot_topics(&folder, &set)?;
    }
    Ok(changed)
}

pub fn delete_bot_topic_on_disk(
    workspace: &Path,
    scope: &str,
    name: &str,
    topic: &str,
) -> Result<bool, String> {
    if !valid_topic_name(topic) {
        return Err("topic 名称无效".into());
    }
    let folder = bot_folder_for_workspace(workspace, scope, name)?;
    let topic_dir = folder.join("sessions").join(topic);
    let existed = topic_dir.exists();
    if existed {
        std::fs::remove_dir_all(&topic_dir)
            .map_err(|e| format!("删除 Bot 会话目录失败：{e}"))?;
    }
    let mut archived = read_archived_bot_topics(&folder);
    if archived.remove(topic) {
        let _ = write_archived_bot_topics(&folder, &archived);
    }
    Ok(existed)
}

pub fn rename_bot_topic_on_disk(
    workspace: &Path,
    scope: &str,
    name: &str,
    topic: &str,
    title: &str,
) -> Result<String, String> {
    if !valid_topic_name(topic) {
        return Err("topic 名称无效".into());
    }
    let clean_title: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect();
    let clean_title = clean_title.trim().to_owned();
    if clean_title.is_empty() {
        return Err("话题标题不能为空".into());
    }
    let topic_dir = bot_session_dir_for_topic(workspace, scope, name, topic)?;
    if !topic_dir.is_dir() {
        return Err("未找到指定 Bot 话题目录".into());
    }
    crate::live::save_cold_title(&topic_dir, &clean_title, &format!("bot:{scope}:{name}:{topic}"))?;
    Ok(clean_title)
}

fn dir_modified_ms(path: &Path) -> u64 {
    if let Ok(Some(t)) = crate::saved_session_modified(path)
        && let Ok(dur) = t.duration_since(std::time::UNIX_EPOCH)
    {
        return dur.as_millis() as u64;
    }
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_valid_bot_topic_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    if crate::saved_session_modified(path).ok().flatten().is_some() {
        return true;
    }
    path.join("logs").join("session.jsonl").is_file()
}

fn scan_bot_topic_summary(folder: &Path) -> (usize, Option<String>) {
    let sessions_dir = folder.join("sessions");
    let Ok(entries) = std::fs::read_dir(&sessions_dir) else {
        return (0, None);
    };
    let archived = read_archived_bot_topics(folder);
    let mut count = 0usize;
    let mut latest: Option<(u64, String)> = None;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(topic) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !valid_topic_name(topic) || !is_valid_bot_topic_dir(&dir) || archived.contains(topic) {
            continue;
        }
        count += 1;
        let ts = dir_modified_ms(&dir);
        if latest.as_ref().is_none_or(|(best, _)| ts > *best) {
            latest = Some((ts, topic.to_owned()));
        }
    }
    (count, latest.map(|(_, t)| t))
}

fn count_bot_topic_turns(session_dir: &Path) -> usize {
    use std::io::{BufRead, BufReader};
    let Ok(entries) = std::fs::read_dir(session_dir.join("logs")) else {
        return 0;
    };
    let mut turns = 0usize;
    let mut buf = Vec::with_capacity(4096);
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl")
            || path.file_name().and_then(|n| n.to_str()) == Some("session.jsonl")
        {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let mut reader = BufReader::with_capacity(32 * 1024, file);
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
            continue;
        }
        let Ok(header) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        if header.get("parent").is_some_and(|v| !v.is_null()) {
            continue;
        }
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
                break;
            }
            let Ok(line) = std::str::from_utf8(&buf) else {
                continue;
            };
            if !line.contains("\"push\"") || !line.contains("\"user\"") {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(entries) = val["entries"].as_array() {
                for item in entries {
                    let author_kind = item["author"]["kind"].as_str();
                    if matches!(author_kind, None | Some("user"))
                        && item["message"]["role"].as_str() == Some("user")
                    {
                        let has_user_text = item["message"]["content"]
                            .as_array()
                            .is_some_and(|parts| {
                                parts.iter().any(|p| {
                                    p["type"].as_str() == Some("text")
                                        && p["text"].as_str().is_some_and(|t| {
                                            let tr = t.trim_start();
                                            !tr.is_empty()
                                                && t.trim() != ziagent_core::conversation::STOPPED
                                                && !tr.starts_with("<agent_msg ")
                                                && !tr.starts_with("<peer_msg ")
                                                && !tr.starts_with("子任务 Handoff：")
                                        })
                                })
                            });
                        if has_user_text {
                            turns += 1;
                        }
                    }
                }
            }
        }
    }
    turns
}

pub fn list_bot_sessions_on_disk(
    workspace: &Path,
    scope: &str,
    name: &str,
    include_archived: bool,
) -> Result<Vec<BotSessionRecord>, String> {
    let folder = bot_folder_for_workspace(workspace, scope, name)?;
    let sessions_dir = folder.join("sessions");
    let entries = match std::fs::read_dir(&sessions_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("读取 Bot 历史会话失败：{e}")),
    };
    let archived_set = read_archived_bot_topics(&folder);
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(topic) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !valid_topic_name(topic) || !is_valid_bot_topic_dir(&dir) {
            continue;
        }
        let is_archived = archived_set.contains(topic);
        if is_archived && !include_archived {
            continue;
        }
        let meta = crate::saved_session_meta(&dir);
        let title = meta
            .as_ref()
            .map(|m| m.title.trim().to_owned())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                if topic == "default" {
                    "默认对话".to_owned()
                } else {
                    "新话题".to_owned()
                }
            });
        let updated_ms = meta
            .as_ref()
            .map(|m| m.updated_ms)
            .filter(|&ts| ts > 0)
            .unwrap_or_else(|| dir_modified_ms(&dir));
        let session_id = meta
            .and_then(|m| m.session_id)
            .unwrap_or_else(|| format!("bot:{scope}:{name}:{topic}"));
        let turn_count = count_bot_topic_turns(&dir);
        records.push(BotSessionRecord {
            topic: topic.to_owned(),
            title,
            session_id,
            updated_ms,
            turn_count,
            busy: false,
            archived: is_archived,
        });
    }
    records.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then_with(|| b.topic.cmp(&a.topic)));
    Ok(records)
}

pub(crate) fn list_bots(rt: &Runtime, scope: &str) -> Result<Vec<String>, String> {
    let dir = bot_root(rt, scope)?;
    Ok(scan_bot_names(&dir)?.into_iter().collect())
}

fn canonical_dir_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.display().to_string();
    let trimmed = ziagent_core::paths::clean_path_str(&s);
    #[cfg(windows)]
    {
        trimmed.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_owned()
    }
}

pub fn list_bots_on_disk(
    workspace: &Path,
    scope_filter: Option<&str>,
) -> Result<Vec<BotSummary>, String> {
    let scopes: &[&str] = match scope_filter {
        Some("project") => &["project"],
        Some("global") => &["global"],
        None | Some("all") => &["global", "project"],
        Some(_) => return Err("bot_scope 需要 project/global/all".into()),
    };
    let global_ws = get_bot_settings()
        .map(|s| s.effective_default_workspace)
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen_dirs = BTreeSet::new();
    for &scope in scopes {
        let dir = bot_root_for_workspace(workspace, scope)?;
        if !seen_dirs.insert(canonical_dir_key(&dir)) {
            continue;
        }
        for name in scan_bot_names(&dir)? {
            let folder = dir.join(&name);
            if let Ok(Some(prof)) = read_bot_profile(&folder) {
                out.push(summarize_bot(scope, &name, &folder, &prof, &global_ws));
            }
        }
    }
    Ok(out)
}

pub fn get_bot_on_disk(
    workspace: &Path,
    scope: &str,
    name: &str,
) -> Result<Option<(BotSummary, Vec<Value>)>, String> {
    if !valid_bot_name(name) {
        return Err("bot_name 无效".into());
    }
    let folder = bot_root_for_workspace(workspace, scope)?.join(name);
    let Some(prof) = read_bot_profile(&folder)? else {
        return Ok(None);
    };
    let global_ws = get_bot_settings()
        .map(|s| s.effective_default_workspace)
        .unwrap_or_default();
    let summary = summarize_bot(scope, name, &folder, &prof, &global_ws);
    let memories = read_bot_memory(&folder)
        .into_iter()
        .map(|m| json!({"summary": m.summary, "updated_at": m.updated_at, "session_id": m.session_id}))
        .collect();
    Ok(Some((summary, memories)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_bot_fields(
    prof: &mut BotProfile,
    profile_name: Option<String>,
    role_prompt: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    context_limit: Option<u32>,
    max_output_tokens: Option<u32>,
    skills: Option<Vec<String>>,
    can_delegate: Option<bool>,
) -> Result<(), String> {
    let opt_str = |s: String| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    if let Some(p) = profile_name.and_then(opt_str) {
        prof.profile = p;
    }
    if let Some(r) = role_prompt {
        prof.role_prompt = opt_str(r);
    }
    if let Some(m) = model {
        prof.model = opt_str(m);
    }
    if let Some(e) = effort {
        prof.effort = opt_str(e);
    }
    if let Some(limit) = context_limit {
        if limit == 0 {
            return Err("context_limit 必须为正整数".into());
        }
        prof.context_limit = Some(limit);
    }
    if let Some(max_out) = max_output_tokens {
        if max_out == 0 {
            return Err("max_output_tokens 必须为正整数".into());
        }
        prof.max_output_tokens = Some(max_out);
    }
    if let Some(list) = skills {
        prof.skills = list.into_iter().filter_map(opt_str).collect();
    }
    if let Some(cd) = can_delegate {
        prof.can_delegate = Some(cd);
    }
    prof.schema_version = bot_schema_version();
    Ok(())
}

pub fn upsert_bot_on_disk(workspace: &Path, req: BotUpsertRequest) -> Result<BotSummary, String> {
    if !valid_bot_name(&req.name) {
        return Err("bot_name 仅允许字母数字与 -/_".into());
    }
    let folder = bot_root_for_workspace(workspace, &req.scope)?.join(&req.name);
    let mut prof = read_bot_profile(&folder)?.unwrap_or_else(|| BotProfile {
        schema_version: bot_schema_version(),
        profile: "general".into(),
        ..Default::default()
    });
    let opt_str = |s: String| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    if let Some(dn) = req.display_name {
        prof.display_name = opt_str(dn);
    }
    if let Some(tl) = req.tagline {
        prof.tagline = opt_str(tl);
    }
    if let Some(av) = req.avatar {
        prof.avatar = Some(normalize_avatar(av, &req.name)?);
    } else if prof.avatar.is_none() {
        prof.avatar = Some(default_avatar_for(&req.name));
    }
    if let Some(ws_raw) = req.default_workspace {
        if let Some(clean) = clean_workspace_str(&ws_raw) {
            let p = PathBuf::from(&clean);
            if !p.is_absolute() {
                return Err("Bot 工作路径必须是绝对路径".into());
            }
            std::fs::create_dir_all(&p)
                .map_err(|e| format!("无法创建 Bot 工作路径 {}：{e}", p.display()))?;
            prof.default_workspace = Some(clean);
        } else {
            prof.default_workspace = None;
        }
    }
    if let Some(prompts) = req.starter_prompts {
        prof.starter_prompts = prompts
            .into_iter()
            .filter_map(opt_str)
            .take(6)
            .collect();
    }
    apply_bot_fields(
        &mut prof,
        req.profile,
        req.role_prompt,
        req.model,
        req.effort,
        req.context_limit,
        req.max_output_tokens,
        req.skills,
        req.can_delegate,
    )?;
    if let Some(style_raw) = req.output_style {
        if style_raw.trim().is_empty() {
            prof.output_style = None;
        } else {
            let parsed = crate::quality::OutputStyle::parse(&style_raw)
                .ok_or_else(|| format!("不支持的输出风格：{style_raw}"))?;
            prof.output_style = Some(parsed.as_str().to_owned());
        }
    }
    if let Some(constraints) = req.pinned_constraints {
        let mut ledger = crate::quality::PinnedConstraints::default();
        for c in constraints {
            ledger.add(&c);
        }
        prof.pinned_constraints = ledger.items;
    }
    if let Some(vg) = req.verify_gate {
        prof.verify_gate = Some(vg);
    }
    let defaults = crate::compaction::CompactionOptions::default();
    crate::compaction::validate_thresholds(
        req.compaction_summary_percent.unwrap_or(defaults.summary_percent),
        req.compaction_keep_percent.unwrap_or(defaults.keep_percent),
    )?;
    if let Some(sp) = req.compaction_summary_percent {
        prof.compaction_summary_percent = Some(sp);
    }
    if let Some(kp) = req.compaction_keep_percent {
        prof.compaction_keep_percent = Some(kp);
    }
    if req.replace_overrides {
        if req.context_limit.is_none() {
            prof.context_limit = None;
        }
        if req.max_output_tokens.is_none() {
            prof.max_output_tokens = None;
        }
        if req.verify_gate.is_none() {
            prof.verify_gate = None;
        }
        if req.compaction_summary_percent.is_none() {
            prof.compaction_summary_percent = None;
        }
        if req.compaction_keep_percent.is_none() {
            prof.compaction_keep_percent = None;
        }
    }
    publish_bot_profile(&folder, &prof, true)?;
    if let Some(note) = req.memory_note.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
        append_bot_memory(
            &folder,
            BotMemoryEntry {
                summary: note,
                updated_at: now(),
                session_id: String::new(),
                ..Default::default()
            },
        )?;
    }
    let global_ws = get_bot_settings()
        .map(|s| s.effective_default_workspace)
        .unwrap_or_default();
    Ok(summarize_bot(&req.scope, &req.name, &folder, &prof, &global_ws))
}

pub(crate) fn compose_bot_persona_prompt_at_folder(folder: Option<&Path>, bot: &BotSummary) -> String {
    let display = bot
        .display_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&bot.name);
    let mut parts = vec![format!(
        "Your persistent Bot persona is \"{display}\" (id: {}, profile: {}).",
        bot.name, bot.profile
    )];
    if let Some(tag) = bot.tagline.as_deref().filter(|s| !s.trim().is_empty()) {
        parts.push(format!("Tagline: {tag}"));
    }
    if let Some((_, desc)) = super::PROFILES.iter().find(|(k, _)| *k == bot.profile) {
        parts.push(format!("Baseline role: {desc}"));
    }
    if let Some(role) = bot.role_prompt.as_deref().filter(|s| !s.trim().is_empty()) {
        parts.push(format!("Persona & instructions:\n{}", role.trim()));
    }
    if let Some(dir) = folder
        && let Ok(soul) = std::fs::read_to_string(dir.join("SOUL.md"))
        && !soul.trim().is_empty()
    {
        parts.push(format!("Persistent persona notes (SOUL.md):\n{}", soul.trim()));
    }
    if !bot.skills.is_empty() {
        parts.push(format!(
            "Preferred skills: {}",
            bot.skills.join(", ")
        ));
    }
    parts.join("\n\n")
}

pub fn compose_bot_persona_prompt(workspace: &Path, bot: &BotSummary) -> String {
    let folder = bot_root_for_workspace(workspace, &bot.scope)
        .ok()
        .map(|root| root.join(&bot.name));
    compose_bot_persona_prompt_at_folder(folder.as_deref(), bot)
}

/// 生成易变的 Bot 近期记忆动态尾注（置于 dynamic overlay，更新记忆时绝不击穿静态 KV Cache 前缀）。
pub fn compose_bot_dynamic_memories(folder: &Path) -> Option<String> {
    let memories: Vec<BotMemoryEntry> = read_bot_memory(folder)
        .into_iter()
        .filter(|m| !m.revoked)
        .collect();
    if memories.is_empty() {
        return None;
    }
    let recent: Vec<String> = memories
        .iter()
        .rev()
        .take(8)
        .map(|m| match m.key.as_deref().filter(|k| !k.is_empty()) {
            Some(k) => format!("- [{k}] {}", m.summary),
            None => format!("- {}", m.summary),
        })
        .collect();
    Some(format!("Recent Bot memories:\n{}", recent.join("\n")))
}

/// v16: Bot 的历史单聊 session_refs（按产生顺序，旧→新），供 read_bot_session/list_bot_sessions 从父侧读取。
pub fn bot_session_refs_on_disk(workspace: &Path, scope: &str, name: &str) -> Result<Vec<String>, String> {
    let folder = bot_root_for_workspace(workspace, scope)?.join(name);
    Ok(read_bot_stats(&folder).session_refs)
}

/// v16: Bot 文件夹下自建技能目录名（剥一层 evolved- 前缀），供 list_bots 把 Bot 私有技能回流到父侧可见。
pub fn bot_skills_on_disk(workspace: &Path, scope: &str, name: &str) -> Vec<String> {
    let Ok(folder) = bot_root_for_workspace(workspace, scope) else {
        return Vec::new();
    };
    let dir = folder.join(name).join("skills");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .map(|n| n.strip_prefix("evolved-").unwrap_or(&n).to_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn delete_bot_on_disk(workspace: &Path, scope: &str, name: &str) -> Result<bool, String> {
    if !valid_bot_name(name) {
        return Err("bot_name 无效".into());
    }
    let folder = bot_root_for_workspace(workspace, scope)?.join(name);
    if folder.join("deleted").exists()
        || (!folder.join("profile.json").is_file()
            && !folder.join("snapshot.json").is_file()
            && !folder.with_extension("json").is_file())
    {
        return Ok(false);
    }
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&folder.join("deleted"), b"1\n").map_err(|e| e.to_string())?;
    Ok(true)
}
