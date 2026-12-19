//! 声明式 Hook 多层配置加载、合并与 Codex 风格定义哈希信任账本。
//! 严格遵循 ZiAgent 红线：禁止交互式权限审批/弹窗（拒绝任何 `ask` 决策配置）。
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use super::redact::CustomSecretRule;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HookEventKind {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PostToolUseFailure,
    PostToolBatch,
    #[serde(alias = "Stop")]
    TurnStop,
    SubagentStop,
    PreCompact,
    PostCompact,
    SessionEnd,
    #[serde(alias = "JobRunUpdated")]
    DaemonJobCompleted,
    AgentBusReceived,
    AutoDreamConsolidated,
}

impl HookEventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::PostToolUseFailure => "PostToolUseFailure",
            Self::PostToolBatch => "PostToolBatch",
            Self::TurnStop => "TurnStop",
            Self::SubagentStop => "SubagentStop",
            Self::PreCompact => "PreCompact",
            Self::PostCompact => "PostCompact",
            Self::SessionEnd => "SessionEnd",
            Self::DaemonJobCompleted => "DaemonJobCompleted",
            Self::AgentBusReceived => "AgentBusReceived",
            Self::AutoDreamConsolidated => "AutoDreamConsolidated",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretGuardMode {
    /// 方案 A 默认：先观察并记录脱敏命中与回放证据，不破坏工具原始输出。
    #[default]
    ObserveOnly,
    /// 对高置信凭据自动替换为 `[SECRET_MASKED:<kind>:<hash8>]`。
    Redact,
    Off,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretGuardConfig {
    #[serde(default)]
    pub mode: SecretGuardMode,
    #[serde(default)]
    pub custom_rules: Vec<CustomSecretRule>,
    /// 豁免不扫描的工具名列表（默认全部扫描）。
    #[serde(default)]
    pub exempt_tools: Vec<String>,
    /// 豁免不脱敏的工作区路径 glob（如测试夹具目录）。
    #[serde(default)]
    pub exempt_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookHandlerKind {
    /// 进程内 `rquickjs` 毫秒级 JS 脚本执行器（首选高频变换/过滤/脱敏）。
    Script {
        script: String,
    },
    /// 外部进程执行器（经 `ziagent-tools::process::Launcher` + Windows `ProcessJob`）。
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Webhook HTTP POST 执行器（SSRF 保护 + `allowed_env_vars` 白名单插值）。
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        allowed_env_vars: Vec<String>,
        #[serde(default)]
        allow_private: bool,
    },
    /// 轻量单轮 LLM 语义裁判（复用 Runtime SideCall，仅限 TurnStop/审计场景）。
    Prompt {
        prompt: String,
        #[serde(default)]
        model: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookHandlerSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(flatten)]
    pub kind: HookHandlerKind,
    /// 工具参数二次过滤表达式（如 `bash(git *)`、`edit(*.g.dart)`）。
    #[serde(rename = "if", default, skip_serializing_if = "Option::is_none")]
    pub if_expr: Option<String>,
    /// 仅观察并写入审计日志，不改写参数/输出或续推。
    #[serde(default)]
    pub observe_only: bool,
    /// 后台异步执行（不阻塞主循环，适合格式化/通知/外部日志）。
    #[serde(rename = "async", default)]
    pub async_exec: bool,
    /// 单次执行超时毫秒（script 默认 500ms，command/http 默认 10000ms）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// 方案 A：仅显式开启确定性工程护栏拒绝（返回可读纠偏反馈给模型，永不弹窗审批）。
    #[serde(default)]
    pub guardrail_reject: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookMatcherGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(default)]
    pub hooks: Vec<HookHandlerSpec>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksFileConfig {
    #[serde(default)]
    pub disable_all_hooks: bool,
    #[serde(default)]
    pub max_stop_continuations: Option<u32>,
    #[serde(default)]
    pub secret_guard: Option<SecretGuardConfig>,
    #[serde(default)]
    pub hooks: BTreeMap<HookEventKind, Vec<HookMatcherGroup>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookScope {
    User,
    Project,
    Local,
    Bot,
}

impl HookScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
            Self::Local => "local",
            Self::Bot => "bot",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedHook {
    pub event: HookEventKind,
    pub scope: HookScope,
    pub matcher: Option<String>,
    pub spec: HookHandlerSpec,
    pub definition_hash: String,
    pub trusted: bool,
    pub source_path: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub struct MergedHooks {
    pub disabled: bool,
    pub max_stop_continuations: Option<u32>,
    pub secret_guard: SecretGuardConfig,
    pub entries: BTreeMap<HookEventKind, Vec<ResolvedHook>>,
    pub load_warnings: Vec<String>,
}

impl MergedHooks {
    pub fn for_event(&self, event: HookEventKind) -> &[ResolvedHook] {
        self.entries.get(&event).map_or(&[], Vec::as_slice)
    }

    pub fn total_count(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    pub fn untrusted_project_hooks(&self) -> Vec<&ResolvedHook> {
        self.entries
            .values()
            .flatten()
            .filter(|h| !h.trusted && h.spec.enabled)
            .collect()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TrustedHooksLedger {
    #[serde(default = "ledger_v1")]
    schema_version: u32,
    /// workspace canonical key -> set of trusted hook SHA-256 hashes
    #[serde(default)]
    trusted_by_workspace: BTreeMap<String, BTreeSet<String>>,
}

fn ledger_v1() -> u32 {
    1
}

pub fn user_home_ziagent_dir() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("ZIAGENT_HOOKS_HOME")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        ziagent_core::paths::ziagent_home_dir()
    }
}

pub fn trusted_hooks_ledger_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("ZIAGENT_TRUSTED_HOOKS_PATH")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    user_home_ziagent_dir().map(|d| d.join("local").join("trusted_hooks.json"))
}

fn workspace_trust_key(workspace: &Path) -> String {
    let canon = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let s = canon.to_string_lossy();
    let stripped = ziagent_core::paths::clean_path_str(&s);
    #[cfg(windows)]
    {
        stripped.replace('\\', "/").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped.to_owned()
    }
}

pub fn canonical_hook_hash(
    event: HookEventKind,
    matcher: Option<&str>,
    spec: &HookHandlerSpec,
) -> String {
    let canonical = serde_json::json!({
        "event": event.as_str(),
        "matcher": matcher.unwrap_or(""),
        "if": spec.if_expr.as_deref().unwrap_or(""),
        "kind": &spec.kind,
        "guardrail_reject": spec.guardrail_reject,
        "async": spec.async_exec,
    });
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn requires_project_trust(kind: &HookHandlerKind) -> bool {
    matches!(
        kind,
        HookHandlerKind::Command { .. } | HookHandlerKind::Http { .. }
    )
}

fn read_trust_ledger(path: &Path) -> TrustedHooksLedger {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn trust_project_hooks(
    workspace: &Path,
    hashes: &[String],
) -> Result<usize, String> {
    let Some(path) = trusted_hooks_ledger_path() else {
        return Err("无法定位受信任 Hook 账本路径（请设置 HOME/USERPROFILE 或 ZIAGENT_TRUSTED_HOOKS_PATH）".into());
    };
    let mut ledger = read_trust_ledger(&path);
    let key = workspace_trust_key(workspace);
    let set = ledger.trusted_by_workspace.entry(key).or_default();
    let mut added = 0usize;
    for h in hashes {
        let trimmed = h.trim();
        if !trimmed.is_empty() && set.insert(trimmed.to_owned()) {
            added += 1;
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&ledger).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(added)
}

pub fn load_merged_hooks(workspace: &Path) -> MergedHooks {
    let mut out = MergedHooks::default();
    let trust_set: BTreeSet<String> = trusted_hooks_ledger_path()
        .map(|p| {
            read_trust_ledger(&p)
                .trusted_by_workspace
                .remove(&workspace_trust_key(workspace))
                .unwrap_or_default()
        })
        .unwrap_or_default();

    let mut layers: Vec<(HookScope, PathBuf)> = Vec::new();
    if let Some(home_dir) = user_home_ziagent_dir() {
        layers.push((HookScope::User, home_dir.join("hooks.json")));
    }
    layers.push((HookScope::Project, workspace.join(".ziagent/hooks.json")));
    layers.push((HookScope::Local, workspace.join(".ziagent/hooks.local.json")));

    for (scope, path) in layers {
        if !path.is_file() {
            continue;
        }
        let raw = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                out.load_warnings
                    .push(format!("读取 {} 失败：{e}", path.display()));
                continue;
            }
        };
        let cfg: HooksFileConfig = match serde_json::from_str(&raw) {
            Ok(c) => c,
            Err(e) => {
                out.load_warnings
                    .push(format!("解析 {} 失败：{e}", path.display()));
                continue;
            }
        };
        if cfg.disable_all_hooks {
            out.disabled = true;
        }
        if let Some(cap) = cfg.max_stop_continuations {
            out.max_stop_continuations = Some(cap.clamp(1, 20));
        }
        if let Some(sg) = cfg.secret_guard {
            out.secret_guard.mode = sg.mode;
            out.secret_guard.custom_rules.extend(sg.custom_rules);
            out.secret_guard.exempt_tools.extend(sg.exempt_tools);
            out.secret_guard.exempt_paths.extend(sg.exempt_paths);
        }
        for (event, groups) in cfg.hooks {
            for group in groups {
                for spec in group.hooks {
                    let hash = canonical_hook_hash(event, group.matcher.as_deref(), &spec);
                    let trusted = match scope {
                        HookScope::User | HookScope::Local | HookScope::Bot => true,
                        HookScope::Project => {
                            !requires_project_trust(&spec.kind) || trust_set.contains(&hash)
                        }
                    };
                    out.entries.entry(event).or_default().push(ResolvedHook {
                        event,
                        scope,
                        matcher: group.matcher.clone(),
                        spec,
                        definition_hash: hash,
                        trusted,
                        source_path: path.clone(),
                    });
                }
            }
        }
    }
    out
}

pub fn hooks_config_fingerprint(workspace: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut paths = vec![
        workspace.join(".ziagent/hooks.json"),
        workspace.join(".ziagent/hooks.local.json"),
    ];
    if let Some(h) = user_home_ziagent_dir() {
        paths.push(h.join("hooks.json"));
    }
    if let Some(t) = trusted_hooks_ledger_path() {
        paths.push(t);
    }
    for p in paths {
        if let Ok(meta) = std::fs::metadata(&p) {
            p.hash(&mut hasher);
            meta.len().hash(&mut hasher);
            if let Ok(mod_time) = meta.modified()
                && let Ok(dur) = mod_time.duration_since(std::time::UNIX_EPOCH)
            {
                dur.as_nanos().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}
