//! 能力目录与按需加载。来源适配器提供工具包与方法技能，Runtime 统一注册、校验和执行。
use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};
use ziagent_core::{
    effect::{Answered, EffectId},
    tool::{DynamicTool, Scope, ToolOutput, ToolResult, Touches},
};
use ziagent_runtime::prelude::*;

static SKILL_DESC_CACHE: OnceLock<Mutex<HashMap<PathBuf, (Option<SystemTime>, u64, String)>>> =
    OnceLock::new();

/// 内存修剪时清空技能描述缓存（下次按文件签名重新读取）。
pub fn clear_skill_desc_cache() {
    let Some(cache) = SKILL_DESC_CACHE.get() else {
        return;
    };
    if let Ok(mut guard) = cache.try_lock() {
        guard.clear();
        guard.shrink_to_fit();
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct LoadedCapabilities(pub BTreeSet<String>);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub source: String,
}
pub trait CapabilityProvider: Send + Sync + 'static {
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>>;
    fn unavailable_reason(&self) -> Option<String> {
        None
    }
}
pub trait CapabilitySession: Send + Sync + 'static {
    fn is_closed(&self) -> bool;
    fn changed(&self) -> bool {
        false
    }
    fn diagnostic_tail(&self) -> Option<String> {
        None
    }
    fn refresh(&self) -> Option<BoxFuture<'static, Result<CapabilityPackage, String>>> {
        None
    }
}
pub struct ProvidedTool {
    pub tool: DynamicTool,
    pub metadata: Option<ToolMetadata>,
}
impl From<DynamicTool> for ProvidedTool {
    fn from(tool: DynamicTool) -> Self {
        Self {
            tool,
            metadata: None,
        }
    }
}
pub struct CapabilityPackage {
    pub tools: Vec<ProvidedTool>,
    pub content: Option<Value>,
    pub session: Option<Arc<dyn CapabilitySession>>,
}
impl CapabilityPackage {
    pub fn tools(tools: Vec<DynamicTool>) -> Self {
        Self {
            tools: tools.into_iter().map(Into::into).collect(),
            content: None,
            session: None,
        }
    }
}
struct Entry {
    descriptor: CapabilityDescriptor,
    provider: Option<Arc<dyn CapabilityProvider>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapabilityView {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub loaded: bool,
    pub tools: Vec<String>,
    pub source: String,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}
struct Connected {
    native: bool,
    session: Option<Arc<dyn CapabilitySession>>,
    tools: Vec<String>,
    version: String,
    content: Option<Value>,
    last_used: Instant,
}
struct Pending {
    name: String,
    waiters: Vec<(EffectId, Entity)>,
    task: tokio::task::JoinHandle<Result<CapabilityPackage, String>>,
    automatic: bool,
}
pub struct Capabilities {
    entries: BTreeMap<String, Entry>,
    connected: BTreeMap<String, Connected>,
    pending: Vec<Pending>,
    pending_calls: Vec<(EffectId, EffectId)>,
    runtime: Option<tokio::runtime::Runtime>,
    executor: Option<tokio::runtime::Handle>,
    idle_timeout: Duration,
    errors: BTreeMap<String, String>,
}
impl Drop for Capabilities {
    fn drop(&mut self) {
        for p in &self.pending {
            p.task.abort();
        }
        self.connected.clear();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
impl Capabilities {
    pub(crate) fn remove_builtin(&mut self, name: &str) {
        self.entries.remove(name);
    }
    /// Every tool name discoverable through the capability catalog:
    /// descriptor names plus tools of connected capabilities. Used by the
    /// prefix contract test to fail when a built-in deferred tool is
    /// registered in the runtime without a catalog entry (the historical
    /// `research_update` drift).
    #[cfg(test)]
    pub(crate) fn catalog_tool_names(&self) -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        for (cap_name, entry) in &self.entries {
            out.insert(cap_name.clone());
            out.insert(entry.descriptor.name.clone());
        }
        for conn in self.connected.values() {
            out.extend(conn.tools.iter().cloned());
        }
        out
    }
    pub fn empty() -> Result<Self, String> {
        Ok(Self {
            entries: BTreeMap::new(),
            connected: BTreeMap::new(),
            pending: Vec::new(),
            pending_calls: Vec::new(),
            runtime: None,
            executor: tokio::runtime::Handle::try_current().ok(),
            idle_timeout: Duration::from_secs(120),
            errors: BTreeMap::new(),
        })
    }

    fn executor(&mut self) -> Result<tokio::runtime::Handle, String> {
        if let Some(handle) = &self.executor {
            return Ok(handle.clone());
        }
        // 正式 Worker 复用宿主执行器；同步宿主第一次加载能力时才建后备线程。
        let handle = if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle
        } else {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("ziagent-capability")
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let handle = runtime.handle().clone();
            self.runtime = Some(runtime);
            handle
        };
        self.executor = Some(handle.clone());
        Ok(handle)
    }
    pub fn register(
        &mut self,
        descriptor: CapabilityDescriptor,
        provider: Arc<dyn CapabilityProvider>,
    ) -> Result<(), String> {
        if descriptor.name.trim().is_empty() {
            return Err("capability name cannot be empty".into());
        }
        if self.entries.contains_key(&descriptor.name) {
            return Err(format!("duplicate capability registration: {}", descriptor.name));
        }
        self.entries.insert(
            descriptor.name.clone(),
            Entry {
                descriptor,
                provider: Some(provider),
            },
        );
        Ok(())
    }
    pub(crate) fn register_native(&mut self, descriptor: CapabilityDescriptor, tool_name: String) {
        let name = descriptor.name.clone();
        if self.entries.contains_key(&name) {
            return;
        }
        self.entries
            .insert(name.clone(), Entry { descriptor, provider: None });
        self.connected.insert(
            name,
            Connected {
                native: true,
                session: None,
                tools: vec![tool_name],
                version: "1".into(),
                content: None,
                last_used: Instant::now(),
            },
        );
    }
    pub fn set_idle_timeout(&mut self, timeout: Duration) {
        self.idle_timeout = timeout;
    }
    pub fn open(workspace: &Path) -> Result<Self, String> {
        let mut this = Self::empty()?;
        let mut roots = Vec::new();
        if let Some(zi_home) = ziagent_core::paths::ziagent_home_dir() {
            roots.push(zi_home);
        }
        roots.push(workspace.join(".ziagent"));
        let mut skills = BTreeMap::new();
        crate::builtin_capabilities::register(&mut this)?;
        for root in roots {
            let folder = root.join("skills");
            if folder.is_dir() {
                for dir in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
                    let path = dir.map_err(|e| e.to_string())?.path().join("SKILL.md");
                    if path.is_file() {
                        skills.insert(
                            format!(
                                "skill:{}",
                                path.parent()
                                    .and_then(Path::file_name)
                                    .unwrap()
                                    .to_string_lossy()
                            ),
                            path,
                        );
                    }
                }
            }
        }
        let retired = crate::evolution::retired_skill_ids(workspace);
        for (name, path) in skills {
            if retired.contains(&crate::evolution::normalize_skill_id(&name)) {
                continue;
            }
            // 用户/项目技能覆盖同名内置方法，安装器不写入或覆盖这些文件。
            this.register_skill_path(&name, &path, "On-demand task skill", false)?;
        }
        if !this.entries.contains_key("code_nav") {
            crate::code_nav::register(&mut this, workspace)?;
        }
        Ok(this)
    }

    fn register_skill_path(
        &mut self,
        name: &str,
        skill_md: &Path,
        fallback_desc: &str,
        clear_state: bool,
    ) -> Result<String, String> {
        let meta = std::fs::metadata(skill_md).map_err(|e| e.to_string())?;
        let sig = (meta.modified().ok(), meta.len());
        let cache = SKILL_DESC_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut text = String::new();
        let cached_desc = if !clear_state {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(skill_md)
                .filter(|(m, l, _)| (*m, *l) == sig)
                .map(|(_, _, d)| d.clone())
        } else {
            None
        };
        let description = if let Some(desc) = cached_desc {
            if desc.is_empty() {
                fallback_desc.to_owned()
            } else {
                desc
            }
        } else {
            text = std::fs::read_to_string(skill_md).map_err(|e| e.to_string())?;
            let extracted = text
                .lines()
                .find_map(|l| {
                    l.trim()
                        .strip_prefix("description:")
                        .map(|s| s.trim().trim_matches('"').to_string())
                })
                .unwrap_or_default();
            {
                let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                if g.len() >= 512 {
                    g.clear();
                }
                g.insert(skill_md.to_path_buf(), (sig.0, sig.1, extracted.clone()));
            }
            if extracted.is_empty() {
                fallback_desc.to_owned()
            } else {
                extracted
            }
        };
        self.entries.remove(name);
        if clear_state {
            self.connected.remove(name);
            self.errors.remove(name);
        }
        self.register(
            CapabilityDescriptor {
                name: name.to_owned(),
                kind: "skill".into(),
                description,
                source: ziagent_tools::clean_path_str(&skill_md.display().to_string()).to_owned(),
            },
            Arc::new(SkillProvider(skill_md.to_path_buf())),
        )?;
        Ok(text)
    }

    pub(crate) fn register_skill_dir(
        &mut self,
        name: &str,
        skill_md: &Path,
    ) -> Result<(), String> {
        self.register_skill_path(name, skill_md, "On-demand task skill", true)?;
        Ok(())
    }
    pub fn views(&self, loaded: Option<&LoadedCapabilities>) -> Vec<CapabilityView> {
        self.entries
            .values()
            .map(|entry| {
                let d = &entry.descriptor;
                let c = self.connected.get(&d.name);
                let is_loaded = c.is_some() && loaded.is_some_and(|l| l.0.contains(&d.name));
                let is_native_unloaded = c.is_some_and(|c| c.native) && !is_loaded;
                let unavailable = entry.provider.as_ref().and_then(|p| p.unavailable_reason());
                CapabilityView {
                    name: d.name.clone(),
                    kind: d.kind.clone(),
                    description: d.description.clone(),
                    source: d.source.clone(),
                    available: unavailable.is_none(),
                    status: if unavailable.is_some() {
                        "unavailable"
                    } else if self.pending.iter().any(|p| p.name == d.name) {
                        "loading"
                    } else if is_native_unloaded {
                        "not_loaded"
                    } else if c.is_some_and(|c| c.session.as_ref().is_some_and(|s| s.is_closed())) {
                        "disconnected"
                    } else if c.is_some_and(|c| c.session.as_ref().is_some_and(|s| s.changed())) {
                        "stale"
                    } else if c.is_some() {
                        "connected"
                    } else {
                        "not_loaded"
                    }
                    .into(),
                    version: c.map(|c| c.version.clone()),
                    error: self
                        .errors
                        .get(&d.name)
                        .cloned()
                        .or(unavailable),
                    loaded: is_loaded,
                    tools: c.map(|c| c.tools.clone()).unwrap_or_default(),
                }
            })
            .collect()
    }
    pub fn needs_poll(&self) -> bool {
        !self.pending.is_empty()
            || !self.pending_calls.is_empty()
            || self.connected.values().any(|c| c.session.is_some())
    }

    pub(crate) fn is_external_or_skill(&self, name: &str) -> bool {
        self.entries
            .get(name)
            .is_some_and(|e| matches!(e.descriptor.kind.as_str(), "skill" | "mcp"))
    }

    /// 扫描并注册 Bot 专属目录 `<bot_dir>/skills/*/SKILL.md`（命名空间 `bot:<bot_name>:*`）。
    /// 返回 `(已注册能力名列表, [(技能名, SKILL.md 截断正文)])`。
    pub(crate) fn register_bot_dir(
        &mut self,
        bot_name: &str,
        folder: &Path,
    ) -> Result<(Vec<String>, Vec<(String, String)>), String> {
        let mut registered = Vec::new();
        let mut skill_bodies = Vec::new();
        let prefix = format!("bot:{bot_name}:");
        let skills_dir = folder.join("skills");
        if skills_dir.is_dir() {
            for entry in std::fs::read_dir(&skills_dir).map_err(|e| e.to_string())? {
                let path = entry.map_err(|e| e.to_string())?.path().join("SKILL.md");
                if !path.is_file() {
                    continue;
                }
                let skill_short = path
                    .parent()
                    .and_then(Path::file_name)
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if skill_short.is_empty() {
                    continue;
                }
                let scoped = format!("{prefix}skill:{skill_short}");
                let fallback = format!("Bot {bot_name} skill {skill_short}");
                let text = self.register_skill_path(&scoped, &path, &fallback, false)?;
                registered.push(scoped);
                let excerpt: String = text.chars().take(3000).collect();
                skill_bodies.push((skill_short, excerpt));
            }
        }
        Ok((registered, skill_bodies))
    }

    /// 按名称读取已注册全局/项目技能的 SKILL.md 文本（供 Bot 启动时按需注入）。
    pub(crate) fn read_skill_excerpt(&self, name: &str) -> Option<(String, String)> {
        let key = if name.starts_with("skill:") {
            name.to_owned()
        } else {
            format!("skill:{name}")
        };
        let entry = self.entries.get(&key)?;
        if entry.descriptor.kind != "skill" {
            return None;
        }
        let text = std::fs::read_to_string(&entry.descriptor.source).ok()?;
        Some((key, text.chars().take(3000).collect()))
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Action: search (default), load, call, unload, refresh, or describe.
    #[serde(default = "search_action")]
    action: String,
    query: Option<String>,
    name: Option<String>,
    /// Tool arguments object when action="call".
    arguments: Option<Value>,
    #[serde(default = "search_limit")]
    #[schemars(range(min = 1, max = 100))]
    limit: usize,
    /// For `load` (v16): false (default) returns compact schemas (name/required/ptc_signature/return_shape, description truncated); true returns full JSON Schema parameters.
    #[serde(default)]
    verbose: bool,
    /// For `search`: optional per-capability field projection (e.g. ["name", "description"]); omit for full capability views.
    #[serde(default)]
    fields: Option<Vec<String>>,
}
fn search_action() -> String {
    "search".into()
}
fn search_limit() -> usize {
    32
}

/// 模型层查询归一化：用户语言原话里的常见意图词展开为目录里的英文规范关键词（目录本身保持英文单套，不另建中文命令）。
const ZH_QUERY_ALIASES: &[(&str, &[&str])] = &[
    ("发消息", &["send", "message", "im_send"]),
    ("微信", &["wechat", "im_send", "send"]),
    ("定时", &["schedule", "reminder", "timer"]),
    ("提醒", &["schedule", "reminder"]),
    ("模式", &["mode", "probe", "status"]),
    ("子代理", &["subagent", "probe", "agent"]),
    ("截图", &["screenshot", "capture", "screen"]),
    ("查历史", &["artifact", "recall", "history"]),
    ("日志", &["artifact", "recall", "log"]),
    ("生成图", &["generate", "image"]),
    ("图片", &["image", "generate"]),
    ("帮忙", &["bot", "bot_group"]),
    ("审", &["review", "bot_group"]),
    ("生成图片", &["generate", "image"]),
    ("引用", &["references", "code_nav", "definition"]),
    ("谁改", &["git", "history", "vcs"]),
    ("机器人", &["bot", "bot_group"]),
    ("自进化", &["evolve", "skill"]),
    ("记忆", &["memory", "recall"]),
    ("验证", &["verify", "hash"]),
];
pub fn install(rt: &mut Runtime) {
    rt.store.register_saved_component::<LoadedCapabilities>(
        "ziagent_harness::capabilities::LoadedCapabilities",
        ForkRule::Copy,
    );
    rt.tools.register_stateful(
        "tool_search",
        "Discovery only — this `search` does not search code or files (use the `search` tool for code). Discover, load, and invoke extended capabilities (skills/deferred tools) without mutating HTTP tool prefix: `search` catalog, `load`/`unload` capability (`load` returns compact schemas (name/required/`ptc_signature`/`return_shape`) by default, `verbose=true` for full JSON Schema, no need to follow with `describe`), `call` tool (`name` + `arguments`), `refresh`, `describe` schema. `search` accepts a `fields` projection to shrink results, and normalizes common Chinese intent words to canonical English keywords. Safe to batch multiple `search`/`load`/`call` invocations in the same turn.",
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            inline_threshold: Some(128 * 1024),
            metadata: Some(ToolMetadata {
                source: "ziagent.capabilities".into(),
                side_effect_scope: "runtime_control".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        on_search,
    );
    rt.hooks.on_pre_tick(poll);
}

pub(crate) fn answer(rt: &mut Runtime, call: EffectId, value: Result<Value, String>) {
    let result = match value {
        Ok(v) => ToolResult::success(ToolOutput::json(v)),
        Err(e) => ToolResult::failed(ziagent_core::tool::ToolExecutionError::other(e)),
    };
    rt.complete_pending_call(call, Ok(Answered::ToolResult { result }), None);
}

fn in_flight(rt: &Runtime, names: &[String]) -> bool {
    let in_turns = rt.turns.values().any(|t| {
        t.tool_slots
            .iter()
            .any(|s| !s.settled && names.iter().any(|n| n == s.call.function.name.as_str()))
    });
    let in_prog = rt.programmatic.values().any(|p| {
        !p.settled && names.iter().any(|n| n == p.call.function.name.as_str())
    });
    in_turns || in_prog
}

fn activate(rt: &mut Runtime, agent: Entity, name: &str, verbose: bool) -> Result<Value, String> {
    let (tools, version, content, warning) = {
        let caps = rt.store.resource::<Capabilities>();
        let c = caps.connected.get(name).ok_or("capability not connected")?;
        (
            c.tools.clone(),
            c.version.clone(),
            c.content.clone(),
            caps.errors.get(name).cloned(),
        )
    };
    for tool in &tools {
        if rt.tools.get_any(tool).is_none() {
            return Err("tool registration missing".into());
        }
    }
    rt.store
        .get_mut::<LoadedCapabilities>(agent)
        .ok_or("agent ended")?
        .0
        .insert(name.into());
    rt.store
        .get_mut::<LoadedTools>(agent)
        .ok_or("agent ended")?
        .0
        .extend(tools.clone());
    let tool_schemas: Vec<Value> = tools
        .iter()
        .filter_map(|t| rt.tools.get(t))
        .map(|reg| {
            let mut item = if verbose {
                json!({
                    "name": reg.def.name,
                    "description": reg.def.description,
                    "parameters": reg.def.parameters,
                    "ptc_signature": render_ts_signature(reg),
                    "return_shape": effective_return_shape(reg),
                })
            } else {
                json!({
                    "name": reg.def.name,
                    "description": load_desc(&reg),
                    "parameters": {"required": reg.def.parameters.get("required").cloned().unwrap_or_else(|| json!([]))},
                    "ptc_signature": render_ts_signature(reg),
                    "return_shape": effective_return_shape(reg),
                })
            };
            if let Some(ex) = effective_ptc_example(reg) {
                item["ptc_example"] = json!(ex);
            }
            item
        })
        .collect();
    Ok(json!({
        "name": name,
        "version": version,
        "registry_revision": rt.tools.revision,
        "loaded_tools": tools,
        "tools": tool_schemas,
        "invoke_via": "tool_search(action=\"call\", name=\"<tool>\", arguments={...}) or ptc",
        "content": content,
        "warning": warning
    }))
}

fn ensure_capability_stores(rt: &mut Runtime, agent: Entity) {
    if !rt.store.has::<LoadedTools>(agent) {
        rt.store.insert(agent, LoadedTools::default());
    }
    if !rt.store.has::<LoadedCapabilities>(agent) {
        rt.store.insert(agent, LoadedCapabilities::default());
    }
}

fn spawn_auto_capability_refresh(
    rt: &mut Runtime,
    name: String,
    names: &[String],
    record_error: bool,
) -> bool {
    if in_flight(rt, names) {
        return false;
    }
    let Some(future) = rt.store.resource::<Capabilities>().connected[&name]
        .session
        .as_ref()
        .and_then(|s| s.refresh())
    else {
        return false;
    };
    let wake = rt.wake.clone();
    let caps = rt.store.resource_mut::<Capabilities>();
    let executor = match caps.executor() {
        Ok(executor) => executor,
        Err(error) => {
            if record_error {
                caps.errors.insert(name, error);
            }
            return false;
        }
    };
    let task = executor.spawn(async move {
        let out = future.await;
        wake.notify();
        out
    });
    caps.pending.push(Pending {
        name,
        waiters: vec![],
        task,
        automatic: true,
    });
    true
}

pub(crate) fn auto_activate_native_tool(rt: &mut Runtime, agent: Entity, name: &str) -> bool {
    ensure_capability_stores(rt, agent);
    let Some(cap_name) = rt
        .store
        .get_resource::<Capabilities>()
        .and_then(|caps| {
            caps.connected.iter().find_map(|(cap, c)| {
                (c.native && c.tools.iter().any(|t| t == name)).then(|| cap.clone())
            })
        })
    else {
        return false;
    };
    activate(rt, agent, &cap_name, false).is_ok()
}

fn agent_bot_name(rt: &Runtime, agent: Entity) -> Option<&str> {
    rt.store
        .get::<crate::agents::AgentTask>(agent)
        .and_then(|t| t.bot_name.as_deref())
        .or_else(|| {
            rt.store
                .get::<crate::agents::BotIdentity>(agent)
                .map(|b| b.name.as_str())
        })
}

fn on_search(
    rt: &mut Runtime,
    event: StatefulCall,
    args: SearchArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let agent = event.agent;
    let call = event.effect_id;
    ensure_capability_stores(rt, agent);
    if args.action == "call" {
        let raw_name = match args.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => {
                return Ok(StatefulReply::Immediate(ToolResult::failed(
                    ziagent_core::tool::ToolExecutionError::other("call requires a tool name"),
                )));
            }
        };
        let name = if raw_name == "manage_schedules"
            && rt.tools.get("manage_schedules").is_none()
            && rt.tools.get("schedules").is_some()
        {
            "schedules"
        } else if raw_name == "schedules"
            && rt.tools.get("schedules").is_none()
            && rt.tools.get("manage_schedules").is_some()
        {
            "manage_schedules"
        } else {
            raw_name
        };
        if name == "tool_search" {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ziagent_core::tool::ToolExecutionError::other(
                    "cannot recursively invoke tool_search via call",
                ),
            )));
        }
        let mut args_map = match args.arguments.clone() {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(map)) => map,
            Some(Value::String(text)) => match serde_json::from_str::<Value>(&text) {
                // Some gateways serialize nested arguments as a JSON string;
                // accept that form instead of failing the call.
                Ok(Value::Object(map)) => map,
                _ => {
                    return Ok(StatefulReply::Immediate(ToolResult::failed(
                        ziagent_core::tool::ToolExecutionError::other(
                            "arguments string is not a JSON object; pass arguments as an object like {\"action\":\"recall\"}",
                        ),
                    )));
                }
            },
            Some(other) => {
                return Ok(StatefulReply::Immediate(ToolResult::failed(
                    ziagent_core::tool::ToolExecutionError::other(format!(
                        "arguments must be a JSON object, got {}; pass arguments as an object like {{\"action\":\"recall\"}}",
                        match other {
                            Value::Array(_) => "array",
                            Value::Bool(_) => "boolean",
                            Value::Number(_) => "number",
                            _ => "non-object",
                        }
                    )),
                )));
            }
        };
        if let Some(frozen) =
            rt.store.get::<ziagent_runtime::tools::ToolTierLimit>(agent)
            && !frozen.0.contains(name)
        {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ziagent_core::tool::ToolExecutionError::other(format!(
                    "tool `{name}` is not available in this session's tool tier"
                )),
            )));
        }
        let strategy_allowed = match name {
            "research_update" => rt
                .store
                .get::<crate::strategies::StrategyState>(agent)
                .is_some_and(|s| s.explore.is_some()),
            _ => false,
        };
        if strategy_allowed {
            rt.store
                .get_mut::<LoadedTools>(agent)
                .unwrap()
                .0
                .insert(name.to_owned());
        } else if let Some(cap_name) = rt
            .store
            .resource::<Capabilities>()
            .connected
            .iter()
            .find_map(|(cap, c)| {
                (c.native && c.tools.iter().any(|t| t == name)).then(|| cap.clone())
            })
        {
            let _ = activate(rt, agent, &cap_name, false);
        }
        let tool_name = match ziagent_core::message::ToolName::new(name.to_owned()) {
            Ok(n) => n,
            Err(e) => {
                return Ok(StatefulReply::Immediate(ToolResult::failed(
                    ziagent_core::tool::ToolExecutionError::other(format!(
                        "invalid tool name: {e}"
                    )),
                )));
            }
        };
        // \u5185\u5c42\u8c03\u7528\u7f3a\u8bf4\u660e\u65f6\u56de\u586b\u5916\u5c42 tool_search \u7684\u8bf4\u660e\uff1a\u5916\u5c42\u5df2\u6821\u9a8c\u5fc5\u586b\uff0c\n        // \u5185\u5c42\u6309\u76ee\u6807 schema \u6821\u9a8c\u65f6\u4e0d\u5e94\u56e0\u7f3a\u8be5\u5b57\u6bb5\u88ab\u62d2\uff08\u5448\u73b0\u884c\u662f\u5916\u5c42\u90a3\u884c\u3002
        if !args_map.contains_key(ziagent_core::tool::INTENT_SUMMARY_FIELD)
            && let Some(outer) = event
                .tool_call
                .function
                .arguments
                .get(ziagent_core::tool::INTENT_SUMMARY_FIELD)
                .cloned()
        {
            args_map.insert(ziagent_core::tool::INTENT_SUMMARY_FIELD.to_owned(), outer);
        }
        let sub_call = ziagent_core::message::ToolCall::from_wire(
            format!("ts-call-{}", event.effect_id.as_u64()),
            ziagent_core::message::ToolFunction::new(tool_name, Value::Object(args_map)),
        );
        if let Some(reg) = rt.tools.get(name)
            && let Some(bad_msg) =
                ziagent_core::tool::feedback::arguments_refusal(&reg.def.parameters, &sub_call)
        {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ziagent_core::tool::ToolExecutionError::other(bad_msg),
            )));
        }
        let sub_effect = match rt.submit_programmatic_call(
            agent,
            Some(event.effect_id),
            event.execution_ref.clone(),
            sub_call,
        ) {
            Ok(id) => id,
            Err(err) => {
                return Ok(StatefulReply::Immediate(ToolResult::failed(
                    ziagent_core::tool::ToolExecutionError::other(err.message),
                )));
            }
        };
        if let Some((outcome, facts)) = rt.take_programmatic_outcome(sub_effect) {
            return match outcome {
                Ok(Answered::ToolResult { result }) => {
                    if let Some(f) = facts {
                        Ok(StatefulReply::ImmediateWithFacts(result, f))
                    } else {
                        Ok(StatefulReply::Immediate(result))
                    }
                }
                Err(err) => Err(err),
                _ => Ok(StatefulReply::Immediate(ToolResult::failed(
                    ziagent_core::tool::ToolExecutionError::other(
                        "unexpected outcome from delegated tool call",
                    ),
                ))),
            };
        }
        rt.store
            .resource_mut::<Capabilities>()
            .pending_calls
            .push((call, sub_effect));
        return Ok(StatefulReply::Pending);
    }
    let result = (|| -> Result<Option<Value>, String> {
        match args.action.as_str() {
            "describe" => {
                let name = args.name.as_deref().ok_or("describe requires a tool name")?;
                let registered = rt.tools.get(name).ok_or("tool not found or unloaded")?;
                let loaded = registered.deferred.is_none()
                    || rt
                        .store
                        .get::<LoadedTools>(agent)
                        .is_some_and(|l| l.0.contains(&registered.name));
                let mut resp = json!({
                    "name": registered.name.as_str(),
                    "loaded": loaded,
                    "tools": [{
                        "name": registered.def.name.clone(),
                        "description": registered.def.description.clone(),
                        "parameters": registered.def.parameters.clone(),
                        "ptc_signature": render_ts_signature(&registered),
                        "return_shape": effective_return_shape(&registered),
                    }],
                    "capability": registered.deferred.as_ref().map(|d| &d.capability),
                    "definition": registered.def,
                    "metadata": registered.metadata,
                    "ptc_signature": render_ts_signature(&registered),
                    "return_shape": effective_return_shape(&registered),
                });
                if let Some(ex) = effective_ptc_example(&registered) {
                    resp["ptc_example"] = json!(ex);
                    if let Some(arr) = resp.get_mut("tools").and_then(Value::as_array_mut)
                        && let Some(first) = arr.first_mut()
                    {
                        first["ptc_example"] = json!(ex);
                    }
                }
                Ok(Some(resp))
            }
            "search" => {
                let query = args.query.as_deref().unwrap_or("").trim().to_lowercase();
                let mut tokens: Vec<String> = query
                    .split(|c: char| c.is_whitespace() || ",，;；".contains(c))
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                // v185: 中文长句常夹量词/语气词（生成一张图片、帮忙审一下），
                // 先归一化去掉这类填充再做子串别名匹配，否则整串落空返回空。
                let alias_query = ["一张图片", "一张", "一个", "一幅", "一下", "一次"]
                    .iter()
                    .fold(query.clone(), |q, f| q.replace(f, ""));
                for (zh, en_words) in ZH_QUERY_ALIASES {
                    if alias_query.contains(zh) {
                        for word in *en_words {
                            if !tokens.iter().any(|t| t == word) {
                                tokens.push((*word).to_owned());
                            }
                        }
                    }
                }
                let my_bot = agent_bot_name(rt, agent).map(str::to_owned);
                let workspace_opt = rt
                    .store
                    .get_resource::<crate::extensions::RuntimePaths>()
                    .map(|p| p.workspace.clone());
                let (retired_ids, utility_scores) = workspace_opt
                    .as_deref()
                    .map(|ws| {
                        (
                            crate::evolution::retired_skill_ids(ws),
                            crate::evolution::skill_utility_scores(ws),
                        )
                    })
                    .unwrap_or_default();
                let mut views = rt
                    .store
                    .resource::<Capabilities>()
                    .views(rt.store.get::<LoadedCapabilities>(agent));
                views.retain(|v| {
                    if v.kind == "skill"
                        && retired_ids.contains(&crate::evolution::normalize_skill_id(&v.name))
                    {
                        return false;
                    }
                    if v.name == "skill:desktop_ui"
                        && !crate::entrypoint::active_profile(rt).capabilities.visual_components
                    {
                        return false;
                    }
                    if let Some(rest) = v.name.strip_prefix("bot:") {
                        let Some(bot) = my_bot.as_deref() else {
                            return false;
                        };
                        if !rest.starts_with(&format!("{bot}:")) {
                            return false;
                        }
                    }
                    let hay = format!(
                        "{} {} {} {}",
                        v.name,
                        v.description,
                        v.kind,
                        v.tools.join(" ")
                    )
                    .to_lowercase();
                    tokens.is_empty() || tokens.iter().any(|q| hay.contains(q.as_str()))
                });
                if views.len() > 1 {
                    let docs: Vec<String> = views
                        .iter()
                        .map(|v| {
                            format!(
                                "{} {} {} {}",
                                v.name,
                                v.description,
                                v.kind,
                                v.tools.join(" ")
                            )
                        })
                        .collect();
                    let bm25 = if tokens.is_empty() {
                        vec![0.0; views.len()]
                    } else {
                        ziagent_memory::bm25_rank(&docs, &tokens)
                    };
                    let mut ranked: Vec<(f64, CapabilityView)> = views
                        .into_iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let exact_boost = if !query.is_empty()
                                && v.name.to_lowercase().contains(&query)
                            {
                                4.0
                            } else if !query.is_empty()
                                && v.tools.iter().any(|t| t.to_lowercase().contains(&query))
                            {
                                2.5
                            } else {
                                0.0
                            };
                            let util_boost = utility_scores
                                .get(&crate::evolution::normalize_skill_id(&v.name))
                                .copied()
                                .unwrap_or(0.0);
                            (bm25.get(i).copied().unwrap_or(0.0) + exact_boost + util_boost, v)
                        })
                        .collect();
                    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
                    views = ranked.into_iter().map(|(_, v)| v).collect();
                }
                let total_views = views.len();
                // v19.3: 检索没有真命中（仅靠降分保留）时不再把最近邻当结果返回——负向查询（如 "send email"）
                // 以前会返回 im_send/peer_node 两条，模型会误以为存在匹配。存在 name/tool 精确命中或 BM25>0 才算命中。
                let mut had_hit = tokens.is_empty() || query.is_empty();
                if !had_hit {
                    let q_low = query.to_lowercase();
                    for v in &views {
                        let name_hit = v.name.to_lowercase().contains(&q_low)
                            || v.tools.iter().any(|t| t.to_lowercase().contains(&q_low));
                        if name_hit {
                            had_hit = true;
                            break;
                        }
                    }
                    if !had_hit {
                        let docs: Vec<String> = views
                            .iter()
                            .map(|v| format!("{} {} {} {}", v.name, v.description, v.kind, v.tools.join(" ")))
                            .collect();
                        let bm25 = ziagent_memory::bm25_rank(&docs, &tokens);
                        had_hit = bm25.iter().any(|s| *s > 0.0);
                    }
                }
                if !had_hit {
                    return Ok(Some(json!({
                        "capabilities": [],
                        "total": 0,
                        "truncated": false,
                        "no_match": true,
                        "hint": "no capability matched; try a tool name (e.g. im_send, web_search, schedules) or call tool_search(action=\"list\") to see the catalog"
                    })));
                }
                views.truncate(args.limit.clamp(1, 100));
                let enriched: Vec<Value> = views
                    .into_iter()
                    .map(|v| {
                        let mut val = serde_json::to_value(&v).unwrap_or(Value::Null);
                        let tool_names: Vec<&str> = if v.tools.is_empty() && v.kind == "native" {
                            vec![v.name.as_str()]
                        } else {
                            v.tools.iter().map(String::as_str).collect()
                        };
                        let deferred_defs = crate::prompts::builtin_deferred_tools();
                        let (mut schema_bytes, mut effects): (usize, Vec<String>) = tool_names.iter().fold(
                            (0usize, Vec::new()),
                            |(mut bytes, mut effs), name| {
                                let mut add_eff = |e: &str| {
                                    if !effs.iter().any(|x| x == e) {
                                        effs.push(e.to_owned());
                                    }
                                };
                                if let Some(reg) = rt.tools.get(name) {
                                    bytes += reg.def.parameters.to_string().len()
                                        + reg.def.description.len();
                                    if reg.name.as_str() == "memory" {
                                        add_eff("read_only");
                                        add_eff("state_write");
                                    } else if reg.metadata.read_only {
                                        add_eff("read_only");
                                    } else {
                                        add_eff(&reg.metadata.side_effect_scope);
                                    }
                                } else if let Some(def) = deferred_defs
                                    .iter()
                                    .find(|d| d.name.as_str() == *name)
                                {
                                    bytes += def.parameters.to_string().len()
                                        + def.description.len();
                                    if def.annotations.read_only() {
                                        add_eff("read_only");
                                    }
                                }
                                (bytes, effs)
                            },
                        );
                        if v.kind == "native" && effects.is_empty() {
                            match v.name.as_str() {
                                "code_nav" => effects.push("read_only".into()),
                                "schedules" => {
                                    effects.push("read_only".into());
                                    effects.push("state_write".into());
                                }
                                _ => {}
                            }
                        }
                        if v.kind == "native" && schema_bytes == 0 && v.name == "schedules" {
                            schema_bytes = 1200;
                        }
                        // v16: skill 条目同样给 schema_tokens/effects 可判断该不该 load(原先恒空)。
                        if v.kind == "skill" && schema_bytes == 0 {
                            schema_bytes = val
                                .get("description")
                                .and_then(Value::as_str)
                                .map(|d| d.len())
                                .unwrap_or(0)
                                + v.name.len();
                            if effects.is_empty() {
                                effects.push("skill".into());
                            }
                        }
                        if let Some(obj) = val.as_object_mut() {
                            if schema_bytes > 0 {
                                obj.insert(
                                    "schema_tokens".into(),
                                    json!(schema_bytes.div_ceil(4)),
                                );
                            }
                            if !effects.is_empty() {
                                obj.insert("effects".into(), json!(effects));
                            }
                        }
                        if let Some(fields) = &args.fields
                            && let Some(obj) = val.as_object_mut()
                        {
                            let projected: serde_json::Map<String, Value> = fields
                                .iter()
                                .filter_map(|f| obj.get(f).map(|v| (f.clone(), v.clone())))
                                .collect();
                            *obj = projected;
                        }
                        val
                    })
                    .collect();
                let returned = enriched.len();
                Ok(Some(json!({"capabilities": enriched, "total": total_views, "truncated": total_views > returned})))
            }
            "refresh" if args.name.as_deref().is_none_or(|n| n.trim().is_empty()) => {
                let targets: Vec<(String, Vec<String>)> = {
                    let caps = rt.store.resource::<Capabilities>();
                    caps.connected
                        .iter()
                        .filter(|(name, c)| {
                            !c.native
                                && c.session.as_ref().is_some_and(|s| s.refresh().is_some())
                                && !caps.pending.iter().any(|p| &p.name == *name)
                        })
                        .map(|(name, c)| (name.clone(), c.tools.clone()))
                        .collect()
                };
                let mut refreshed = Vec::new();
                for (name, names) in targets {
                    if spawn_auto_capability_refresh(rt, name.clone(), &names, false) {
                        refreshed.push(name);
                    }
                }
                let views = rt
                    .store
                    .resource::<Capabilities>()
                    .views(rt.store.get::<LoadedCapabilities>(agent));
                Ok(Some(json!({
                    "refreshed": refreshed,
                    "capabilities": views,
                })))
            }
            "load" | "refresh" => {
                let name = args
                    .name
                    .as_deref()
                    .filter(|n| !n.trim().is_empty())
                    .ok_or("load requires name")?;
                if name == "skill:desktop_ui" {
                    if !crate::entrypoint::active_profile(rt).capabilities.visual_components {
                        return Err("desktop visual components (skill:desktop_ui) are not enabled on this entrypoint".into());
                    }
                    let has_sibling_tools = rt
                        .turns
                        .get(&agent)
                        .is_some_and(|t| t.tool_slots.len() > 1);
                    let has_running_children = rt.live_agents().iter().any(|&e| {
                        rt.store
                            .get::<SpawnedBy>(e)
                            .is_some_and(|s| s.0 == agent)
                            && rt.turns.contains_key(&e)
                    });
                    if has_sibling_tools || has_running_children {
                        return Err(
                            "Cannot load skill:desktop_ui before all sibling tools and running subagents finish; complete all substantive work first, then load it standalone before the final reply."
                                .into(),
                        );
                    }
                }
                if let Some(rest) = name.strip_prefix("bot:") {
                    let allowed_for_bot = agent_bot_name(rt, agent)
                        .is_some_and(|bot| rest.starts_with(&format!("{bot}:")));
                    if !allowed_for_bot {
                        return Err(format!("capability {name} belongs to a specific Bot and cannot be loaded here"));
                    }
                }
                let existing = rt.store.resource::<Capabilities>().connected.get(name);
                if existing.is_some_and(|c| {
                    c.native
                        || (args.action == "load"
                            && c.session.as_ref().is_none_or(|s| !s.is_closed()))
                }) {
                    return activate(rt, agent, name, args.verbose).map(Some);
                }
                let provider = rt
                    .store
                    .resource::<Capabilities>()
                    .entries
                    .get(name)
                    .ok_or_else(|| format!("capability {name} not found; search catalog first"))?
                    .provider
                    .clone()
                    .ok_or("builtin tool registration missing")?;
                let old_names = existing.map(|c| c.tools.clone()).unwrap_or_default();
                if in_flight(rt, &old_names) {
                    return Err("capability tools are currently in flight; retry after they finish".into());
                }
                if let Some(pending) = rt
                    .store
                    .resource_mut::<Capabilities>()
                    .pending
                    .iter_mut()
                    .find(|p| p.name == name)
                {
                    pending.waiters.push((call, agent));
                    return Ok(None);
                }
                let wake = rt.wake.clone();
                let executor = rt.store.resource_mut::<Capabilities>().executor()?;
                let task = executor.spawn(async move {
                    let out = provider.load().await;
                    wake.notify();
                    out
                });
                rt.store.resource_mut::<Capabilities>().pending.push(Pending {
                    name: name.into(),
                    waiters: vec![(call, agent)],
                    task,
                    automatic: false,
                });
                Ok(None)
            }
            "unload" => {
                let name = args.name.as_deref().ok_or("unload requires name")?;
                let names = rt
                    .store
                    .resource::<Capabilities>()
                    .connected
                    .get(name)
                    .map(|c| c.tools.clone())
                    .unwrap_or_default();
                rt.store
                    .get_mut::<LoadedCapabilities>(agent)
                    .unwrap()
                    .0
                    .remove(name);
                let loaded = rt.store.get_mut::<LoadedTools>(agent).unwrap();
                for n in &names {
                    loaded.0.remove(n);
                }
                Ok(Some(json!({"name": name, "unloaded_tools": names})))
            }
            _ => Err("action must be search, load, call, unload, refresh, or describe".into()),
        }
    })();
    match result {
        Ok(Some(v)) => Ok(StatefulReply::Immediate(ToolResult::success(
            ToolOutput::json(v),
        ))),
        Err(e) => Ok(StatefulReply::Immediate(ToolResult::failed(
            ziagent_core::tool::ToolExecutionError::other(e),
        ))),
        Ok(None) => Ok(StatefulReply::Pending),
    }
}

fn retire(rt: &mut Runtime, name: &str) {
    if let Some(old) = rt.store.resource_mut::<Capabilities>().connected.remove(name) {
        let agents: Vec<Entity> = rt.store.entities_with::<LoadedTools>();
        for tool in old.tools {
            rt.tools.remove(&tool);
            for agent in &agents {
                if let Some(loaded) = rt.store.get_mut::<LoadedTools>(*agent) {
                    loaded.0.remove(&tool);
                }
            }
        }
    }
}

fn publish(rt: &mut Runtime, name: &str, package: CapabilityPackage) -> Result<(), String> {
    let old_names = rt
        .store
        .resource::<Capabilities>()
        .connected
        .get(name)
        .map(|c| c.tools.clone())
        .unwrap_or_default();
    if in_flight(rt, &old_names) {
        return Err("new tool call started during refresh; keeping previous capability package, retry later".into());
    }
    let mut names = BTreeSet::new();
    for t in &package.tools {
        let n = t.tool.name().as_str();
        if !names.insert(n.to_string()) {
            return Err(format!("duplicate tool in capability package: {n}"));
        }
        if !old_names.iter().any(|old| old == n) && rt.tools.get(n).is_some() {
            return Err(format!("tool name conflict, keeping previous capability package: {n}"));
        }
    }
    let version = format!(
        "{:?}",
        ziagent_core::tool::content_hash(
            &serde_json::to_vec(&json!({
                "tools": package.tools.iter().map(|t| json!({"definition": t.tool.definition(), "metadata": t.metadata})).collect::<Vec<_>>(),
                "content": package.content,
            }))
            .map_err(|e| e.to_string())?
        )
    );
    let followers: Vec<Entity> = rt
        .store
        .entities_with::<LoadedCapabilities>()
        .into_iter()
        .filter(|&e| {
            rt.store
                .get::<LoadedCapabilities>(e)
                .is_some_and(|l| l.0.contains(name))
        })
        .collect();
    retire(rt, name);
    let mut registered = Vec::new();
    for t in package.tools {
        let n = t.tool.name().as_str().to_owned();
        let read_only = t.tool.definition().annotations.read_only_hint == Some(true);
        let mut metadata = t.metadata.unwrap_or_else(|| ToolMetadata {
            read_only,
            side_effect_scope: if read_only { "read" } else { "external" }.into(),
            concurrency_safe: read_only,
            ..Default::default()
        });
        metadata.source = format!("capability:{name}");
        metadata.version = version.clone();
        rt.tools.register_dynamic(
            t.tool,
            ToolOptions {
                dynamic: true,
                footprint: Some(if read_only {
                    Touches::Reads(Scope::Anything)
                } else {
                    Touches::Writes(Scope::Anything)
                }),
                metadata: Some(metadata),
                deferred: Some(DeferredTool {
                    capability: name.into(),
                    version: version.clone(),
                    load_hint: None,
                }),
                ..Default::default()
            },
        );
        registered.push(n);
    }
    rt.store.resource_mut::<Capabilities>().connected.insert(
        name.into(),
        Connected {
            native: false,
            session: package.session,
            tools: registered,
            version,
            content: package.content,
            last_used: Instant::now(),
        },
    );
    for agent in followers {
        if activate(rt, agent, name, false).is_err()
            && let Some(loaded) = rt.store.get_mut::<LoadedCapabilities>(agent)
        {
            loaded.0.remove(name);
        }
    }
    Ok(())
}

fn poll(rt: &mut Runtime) {
    if !rt.store.resource::<Capabilities>().needs_poll() {
        return;
    }
    let pending_calls = std::mem::take(&mut rt.store.resource_mut::<Capabilities>().pending_calls);
    let mut still_calls = Vec::new();
    for (parent_call, sub_effect) in pending_calls {
        if let Some((outcome, facts)) = rt.take_programmatic_outcome(sub_effect) {
            rt.complete_pending_call(parent_call, outcome, facts);
        } else {
            still_calls.push((parent_call, sub_effect));
        }
    }
    rt.store.resource_mut::<Capabilities>().pending_calls = still_calls;
    let active: BTreeSet<String> = rt
        .turns
        .keys()
        .filter_map(|&e| rt.store.get::<LoadedCapabilities>(e))
        .flat_map(|loaded| loaded.0.iter().cloned())
        .collect();
    let mut expired = Vec::new();
    {
        let caps = rt.store.resource_mut::<Capabilities>();
        let idle = caps.idle_timeout;
        for (name, c) in &mut caps.connected {
            if c.native {
                continue;
            }
            if active.contains(name) {
                c.last_used = Instant::now();
            }
            if c.session.as_ref().is_some_and(|s| s.is_closed()) || c.last_used.elapsed() >= idle {
                expired.push((
                    name.clone(),
                    c.tools.clone(),
                    c.session.as_ref().filter(|s| s.is_closed()).map(|s| {
                        format!(
                            "capability session closed; reload with `load`. {}",
                            s.diagnostic_tail()
                                .unwrap_or_default()
                                .chars()
                                .take(2000)
                                .collect::<String>()
                        )
                    }),
                ));
            }
        }
    }
    for (name, names, error) in expired {
        if !in_flight(rt, &names) {
            retire(rt, &name);
            if let Some(error) = error {
                rt.store
                    .resource_mut::<Capabilities>()
                    .errors
                    .insert(name, error);
            } else {
                rt.store.resource_mut::<Capabilities>().errors.remove(&name);
            }
        }
    }
    let changed: Vec<(String, Vec<String>)> = {
        let caps = rt.store.resource::<Capabilities>();
        caps.connected
            .iter()
            .filter(|(name, c)| {
                c.session.as_ref().is_some_and(|s| s.changed())
                    && !caps.pending.iter().any(|p| &p.name == *name)
                    && !caps.errors.contains_key(*name)
            })
            .map(|(name, c)| (name.clone(), c.tools.clone()))
            .collect()
    };
    for (name, names) in changed {
        let _ = spawn_auto_capability_refresh(rt, name, &names, true);
    }
    let pending = std::mem::take(&mut rt.store.resource_mut::<Capabilities>().pending);
    let mut keep = Vec::new();
    for mut load in pending {
        load.waiters.retain(|(call, agent)| {
            rt.store.contains(*agent)
                && (rt.turns.get(agent).is_some_and(|t| {
                    t.tool_slots
                        .iter()
                        .any(|s| s.effect_id == *call && !s.settled)
                }) || rt.programmatic.get(call).is_some_and(|p| !p.settled))
        });
        if load.waiters.is_empty() && !load.automatic {
            load.task.abort();
            continue;
        }
        if !load.task.is_finished() {
            keep.push(load);
            continue;
        }
        let result = futures::executor::block_on(&mut load.task)
            .map_err(|e| e.to_string())
            .and_then(|r| r)
            .and_then(|p| publish(rt, &load.name, p));
        match &result {
            Ok(_) => {
                rt.store
                    .resource_mut::<Capabilities>()
                    .errors
                    .remove(&load.name);
            }
            Err(error) => {
                rt.store
                    .resource_mut::<Capabilities>()
                    .errors
                    .insert(load.name.clone(), error.clone());
            }
        }
        for (call, agent) in load.waiters {
            let value = result
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|_| activate(rt, agent, &load.name, false));
            answer(rt, call, value);
        }
    }
    rt.store.resource_mut::<Capabilities>().pending = keep;
}

pub struct SkillProvider(pub PathBuf);
impl CapabilityProvider for SkillProvider {
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>> {
        let path = self.0.clone();
        Box::pin(async move {
            let text = tokio::fs::read_to_string(&path)
                .await
                .map_err(|e| e.to_string())?;
            Ok(CapabilityPackage {
                tools: vec![],
                content: Some(json!({"path":path,"content":text})),
                session: None,
            })
        })
    }
}

pub(crate) fn effective_return_shape(reg: &RegisteredTool) -> &str {
    reg.metadata
        .return_shape
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| builtin_return_shape(reg.name.as_str()))
        .unwrap_or("unknown")
}

pub(crate) fn builtin_return_shape(name: &str) -> Option<&'static str> {
    Some(match name {
        "read" => "string /* numbered file excerpt, dir listing, or [FILE_UNCHANGED_STUB] */",
        "search" => "string /* path:line:text matches, filenames list, or symbol outline */",
        "write" => "string /* Created/Replaced confirmation */",
        "edit" => "string /* unified summary + changed context lines + optional syntax warnings */",
        "bash" => "{ ok: boolean; exit_code: number | null; status: string; output: string; job?: { id: string; status: string; exit_code?: number; elapsed_ms?: number } } /* in ptc: tools.bash throws on non-zero exit (err.result has same shape); use tools.bashSafe to resolve instead */",
        "todo" => "{ todo: { title: string; goal: string; mode: string; revision: number; origin_plan_revision?: number; phases: Array<{ id: string; label: string; summary: string; steps: Array<{ id: string; title: string; detail: string; status: string; depends_on: string[]; parallel_group?: string; evidence: string[]; owner?: string; task_id?: string }> }> }; parallel_ready_ids: string[]; stats: { total: number; done: number; running: number; blocked: number; pending: number } } /* compact replies may be { revision, title, parallel_ready_ids, stats } */",
        "plan_commit" => "{ status: string; plan_id?: string; revision?: number; plan_hash?: string; phase?: string; steps?: string[]; todo_revision?: number; rendered?: string }",
        "tool_search" => "{ capabilities?: Array<{ name: string; kind: string; description: string; loaded: boolean; tools: string[]; schema_tokens?: number; effects?: string[] }>; loaded_tools?: string[]; tools?: Array<{ name: string; ptc_signature: string; return_shape: string }> }",
        "agent" => "{ action: string; agent_id?: string; status?: string; agents?: Array<Record<string, unknown>>; tasks?: Array<Record<string, unknown>>; messages?: Array<Record<string, unknown>> }",
        "web_search" => "{ query: string; provider: string; results: Array<{ title: string; url: string; snippet: string }> }",
        "web_fetch" => "{ url: string; status: number; content_type: string; format: string; total_chars: number; offset_chars: number; returned_chars: number; has_more: boolean; next_offset?: number; content: string; images?: Array<{ url: string; alt?: string }>; blocked_reason?: string; suggested_fallback?: string }",
        "arxiv_search" => "{ query: string; start: number; max_results: number; total_results: number; count: number; id_list?: string[]; papers: Array<{ id: string; title: string; authors: string[]; published: string; summary: string; abs_url: string; pdf_url: string }> }",
        "code_nav" => "{ path: string; source_hash: string; index_state: string; locations: Array<{ path: string; line: number; column: number; preview?: string }>; next_cursor?: string }",
        "artifact" => "{ artifacts?: Array<{ uri: string; hash: string; media_type: string; bytes: number; source: string }>; artifact?: { agent_id: string; source: string; reference: { uri: string; hash: string; bytes: number; media_type: string } }; preview?: string; next_cursor?: number | null; attachments?: unknown[]; query?: string; mode?: string; total_matches?: number; sessions_searched?: string[]; matches?: Array<{ id: string; role: string; session_id?: string; made?: number | null; score?: number; tool_summaries?: string[]; snippet?: string; artifacts: string[] }> }",
        "verify" => "{ evidence_ref: string; checks: Array<{ kind: string; status: 'pass' | 'fail' | 'stale' | 'observed' | 'invalid' | 'unavailable'; path?: string; expected_hash?: string; observed_hash?: string; job_id?: string; exit_code?: number; source?: string; reason?: string }> }",
        "memory" => "{ scope: string; records?: Array<{ key?: string; value?: string; summary?: string; source?: string; version?: number; utility_score?: number; updated_at?: number }>; status?: string; version?: number; revoked?: boolean; proposal?: Record<string, unknown> }",
        "evolve" => "{ bot?: Record<string, unknown>; runtime_context?: Record<string, unknown>; active_skills?: Array<{ name: string; kind: string; description: string }>; evolution?: Record<string, unknown>; updated?: boolean; promoted?: boolean; skill_id?: string; ptc_call?: string; snapshot_id?: string; rolled_back?: boolean; retired?: string[]; drafts?: Array<Record<string, unknown>>; draft?: Record<string, unknown>; bench?: Record<string, unknown> }",
        "bot_group" => "{ action: string; self_bot?: string | null; groups?: Array<Record<string, unknown>>; group?: Record<string, unknown>; messages?: Array<Record<string, unknown>>; bots?: Array<Record<string, unknown>>; sent?: boolean }",
        "desktop_preview" => "{ accepted?: boolean; opened?: boolean; seq?: number; kind?: string; title?: string; target?: string; content_bytes?: number; ack_status?: string; open_tabs?: Array<Record<string, unknown>>; recent_acks?: Array<Record<string, unknown>> }",
        "desktop_screenshot" => "{ ok: boolean; bytes: number; saved_path?: string | null; app?: string | null; window_id?: string | null; screen?: number | null } /* PNG embedded inline in chat */",
        "vcs" => "{ action: string; branch?: string; clean?: boolean; entries?: Array<{ xy: string; path: string }>; commits?: Array<{ hash: string; date: string; author: string; subject: string }>; output?: string; truncated: boolean }",
        "ask_user_question" => "{ status: string; answers: Array<{ id: string; selected: string[]; custom?: string }> }",
        _ => return None,
    })
}

fn truncate_desc(desc: &str) -> String {
    if desc.chars().count() <= 240 {
        return desc.to_owned();
    }
    let mut out: String = desc.chars().take(240).collect();
    out.push_str("\u{2026}[truncated; load with verbose=true for full description]");
    out
}

/// v185: load 紧凑视图的描述不再硬截到第 240 字符中间——取职责短句加动作名清单，
/// 让模型零 describe 也能选对 action（旧截断正好切在第一个动作的括号里）。
fn load_desc(reg: &RegisteredTool) -> String {
    let desc = &reg.def.description;
    let mut out = if desc.chars().count() <= 240 {
        truncate_desc(desc)
    } else {
        let mut s: String = desc.chars().take(160).collect();
        if let Some(pos) = s.rfind(|c: char| c == ' ' || c == ';' || c == ':') {
            s.truncate(pos);
        }
        s.push_str("\u{2026}[load verbose=true for full description]");
        s
    };
    if let Some(actions) = action_names(&reg.def.parameters) {
        out.push_str(&format!(" Actions: {}.", actions.join("/")));
    }
    out
}

fn action_names(parameters: &Value) -> Option<Vec<String>> {
    let action = parameters.get("properties")?.get("action")?;
    let mut names: Vec<String> = Vec::new();
    if let Some(arr) = action.get("oneOf").and_then(Value::as_array) {
        for branch in arr {
            if let Some(c) = branch.get("const").and_then(Value::as_str) {
                names.push(c.to_owned());
            }
        }
    }
    if names.is_empty() {
        if let Some(arr) = action.get("enum").and_then(Value::as_array) {
            for v in arr {
                if let Some(s) = v.as_str() {
                    names.push(s.to_owned());
                }
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names)
    }
}

fn effective_ptc_example(reg: &RegisteredTool) -> Option<&str> {
    if let Some(ex) = reg.metadata.ptc_example.as_deref().filter(|s| !s.is_empty()) {
        return Some(ex);
    }
    Some(match reg.name.as_str() {
        "read" => "// bulk only (>12 files): for 1-12 files call native read directly in ONE turn\nconst parts = await mapLimit(files, item => tools.read({ path: item, offset: 1, limit: 200 }), 8); for (let i = 0; i < files.length; i++) text('== ' + files[i] + ' ==\\n' + parts[i]);",
        "search" => "const [hits, files] = await Promise.all([tools.search({ pattern: 'fn main', glob: '*.rs' }), tools.search({ pattern: 'struct App', files: true })]);",
        "edit" => "await tools.edit({ path: 'src/lib.rs', edits: [{ old_text: 'a', new_text: 'b' }] });",
        "bash" => "const res = await tools.bashSafe({ command: 'cargo test --offline', wait_ms: 15000 }); // res.ok, res.exit_code, res.output (use bashSafe instead of bash when a non-zero exit is expected)",
        "artifact" => "const r = await tools.artifact({ action: 'recall', query: 'ERROR', regex: true });",
        "web_search" => "const res = await tools.web_search({ query: 'rust async', max_results: 5 });",
        "code_nav" => "const defs = await tools.code_nav({ action: 'definition', path: 'src/lib.rs', line: 10, column: 5 });",
        "evolve" => "await tools.evolve({ action: 'create_skill', id: 'fast-grep', kind: 'compiled_ptc_skill', description: 'Batch grep helper', body_markdown: '```js\\nconst qs = params.queries || [params.pattern]; const hits = await mapLimit(qs, item => tools.search({ pattern: item, path: params.path }), 8); return hits;\\n```' });",
        "desktop_screenshot" => "const shot = await tools.desktop_screenshot({ app: 'ziagent_desktop.exe' });",
        "vcs" => "const st = await tools.vcs({ action: 'status' });",
        "bot_group" => "const bots = await tools.bot_group({ action: 'list_bots' });",
        "im_send" => "const t = await tools.im_send({ action: 'list_targets' });",
        "schedules" => "const jobs = await tools.schedules({ action: 'list' });",
        "memory" => "const r = await tools.memory({ action: 'recall', query: 'auth', scope: 'project' });",
        _ => return None,
    })
}

fn render_ts_signature(reg: &RegisteredTool) -> String {
    let def = &reg.def;
    match def.name.as_str() {
        "schedules" => return "tools.schedules(args: { action: \"list\" | \"create\" | \"update\" | \"toggle\" | \"delete\" | \"run_now\" | \"history\"; job_id?: string; name?: string; prompt?: string; trigger?: { kind: \"daily\"; hour: number; minute: number } | { kind: \"weekly\"; weekdays: Array<number>; hour: number; minute: number } | { kind: \"interval\"; every_minutes: number } | { kind: \"cron\"; expr: string } | { kind: \"once\"; at_ms: number }; target?: { kind: \"isolated_session\" } | { kind: \"persistent_bot\"; scope: string; name: string; new_topic?: boolean } | { kind: \"group_chat\"; group_id: string }; enabled?: boolean; light?: boolean; workspace?: string; limit?: number }): Promise<unknown>;".to_owned(),
        "probe" => return "tools.probe(args: { section?: \"all\" | \"mode\" | \"agents\" | \"bots\" | \"events\"; after?: number; limit?: number }): Promise<unknown>;".to_owned(),
        "session_status" => return "tools.session_status(args: {}): Promise<unknown>;".to_owned(),
        _ => {}
    }
    fn ts_type(schema: &Value, depth: usize) -> String {
        if depth > 4 {
            return "unknown".into();
        }
        if let Some(c) = schema.get("const")
            && let Ok(lit) = serde_json::to_string(c)
        {
            return lit;
        }
        if let Some(variants) = schema.get("enum").and_then(Value::as_array) {
            let parts: Vec<String> = variants
                .iter()
                .filter_map(|v| serde_json::to_string(v).ok())
                .collect();
            if !parts.is_empty() {
                return parts.join(" | ");
            }
        }
        for union_key in ["oneOf", "anyOf"] {
            if let Some(branches) = schema.get(union_key).and_then(Value::as_array) {
                let mut seen = std::collections::BTreeSet::new();
                let mut parts = Vec::new();
                for branch in branches {
                    let rendered = ts_type(branch, depth + 1);
                    if seen.insert(rendered.clone()) {
                        parts.push(rendered);
                    }
                }
                if !parts.is_empty() {
                    return parts.join(" | ");
                }
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            let req: std::collections::BTreeSet<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut fields = Vec::new();
            for (k, v) in props {
                // ptc \u5b50\u8c03\u7528\u514d\u586b\u8bf4\u660e\uff08\u5916\u5c42 ptc \u5df2\u5e26\uff09\uff0c\u7b7e\u540d\u91cc\u4e0d\u5c55\u793a\u8be5\u5fc5\u586b\u5b57\u6bb5\u8bef\u5bfc\u811a\u672c\u5199\u6cd5\u3002
                if k == ziagent_core::tool::INTENT_SUMMARY_FIELD {
                    continue;
                }
                let opt = if req.contains(k.as_str()) { "" } else { "?" };
                fields.push(format!("{k}{opt}: {}", ts_type(v, depth + 1)));
            }
            return if fields.is_empty() {
                "Record<string, unknown>".into()
            } else {
                format!("{{ {} }}", fields.join("; "))
            };
        }
        match schema.get("type").and_then(Value::as_str) {
            Some("string") => "string".into(),
            Some("integer" | "number") => "number".into(),
            Some("boolean") => "boolean".into(),
            Some("array") => {
                let inner = schema
                    .get("items")
                    .map(|i| ts_type(i, depth + 1))
                    .unwrap_or_else(|| "unknown".into());
                format!("Array<{inner}>")
            }
            Some("object") => "Record<string, unknown>".into(),
            _ => "unknown".into(),
        }
    }
    let ident: String = def
        .name
        .as_str()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let args_ty = ts_type(&def.parameters, 0);
    let ret_ty = reg
        .metadata
        .return_shape
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| builtin_return_shape(def.name.as_str()))
        .unwrap_or("unknown");
    format!("tools.{ident}(args: {args_ty}): Promise<{ret_ty}>;")
}

#[cfg(test)]
mod truncate_desc_tests {
    use super::truncate_desc;

    #[test]
    fn short_and_exact_limit_descriptions_pass_through() {
        assert_eq!(truncate_desc("short"), "short");
        let exact = "a".repeat(240);
        assert_eq!(truncate_desc(&exact), exact);
    }

    #[test]
    fn long_description_is_marked_truncated() {
        let long = "b".repeat(300);
        let out = truncate_desc(&long);
        assert!(out.starts_with(&"b".repeat(240)));
        assert!(out.contains("[truncated; load with verbose=true"));
    }
}
