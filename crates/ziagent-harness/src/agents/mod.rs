//! 基于 Spawner、Incoming、TurnOutcome、PromptSection 与持久状态组件组织子代理。
//! 不增加模型循环：委派结果在安全轮次通过同一收件箱续接父代理。
mod bot_store;

pub use bot_store::{
    BotAvatar, BotGlobalSettings, BotSessionRecord, BotSettingsUpdate, BotSummary,
    BotUpsertRequest, DEFAULT_BOT_NAME, DEFAULT_BOT_SCOPE, bot_folder_for_workspace,
    bot_session_dir_for_topic, bot_session_refs_on_disk, bot_sessions_dir, bot_skills_on_disk, compose_bot_dynamic_memories,
    compose_bot_persona_prompt, default_avatar_for, default_bot_workspace_dir, delete_bot_on_disk,
    delete_bot_topic_on_disk, ensure_default_bot, get_bot_on_disk, get_bot_settings,
    list_bot_sessions_on_disk, list_bots_on_disk, read_archived_bot_topics,
    rename_bot_topic_on_disk, resolve_bot_workspace, set_bot_topic_archived, try_load_bot,
    try_load_default_bot, update_bot_settings, upsert_bot_on_disk, valid_topic_name,
};
pub(crate) use bot_store::{
    BotMemoryEntry, BotProfile, append_bot_memory, bot_folder_in_rt,
    compose_bot_persona_prompt_at_folder, ensure_default_bot_in_rt, list_bots,
    publish_bot_profile, read_bot_memory, read_bot_profile, read_bot_stats, revoke_bot_memory,
    summarize_bot_at_folder, update_bot_stats_for_identity_in_rt, upsert_bot_memory,
};
use bot_store::{bot_root, update_bot_stats, valid_bot_name};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use ziagent_core::completion::Message as ChatMessage;
use ziagent_core::{
    conversation::{Author, RequestId, StopCause, TurnEnd},
    effect::{Answered, EffectId},
    tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches},
};
use ziagent_runtime::prelude::*;

pub const WORKER_PROMPT: &str = "You are a worker agent executing the assigned subtask. Advance the task contract efficiently, batching independent read-only queries concurrently in ONE turn: up to ~10-12 independent calls whose results you must read go as native tool calls (e.g. 4 searches + 4 reads = 8 native calls at once); use ONE `ptc` script only for enumerable fan-out beyond a dozen targets (`mapLimit(list, item => ..., 32)`), JS-side filtering/aggregation, or multi-stage dependent pipelines — repo sweeps run enumerate→match→read→distill in one script (100–300+ calls) and return a summary plus the actual evidence excerpts with path:line (never counts alone), and any ptc read meant for you must be echoed with tools.read + text(). Never wrap a single call or a handful of reads/searches in ptc; avoid reserved parameter names `fn`/`event`/`args`/`tool`), escalate scope conflicts or blocking gaps early, and report only distilled verified facts, `path:line` refs, `artifact_ref`/file paths, changes, and remaining risks.";
pub const PROFILES: [(&str, &str); 6] = [
    (
        "general",
        "Complete the assigned general subtask, gather context concurrently, and deliver reproducible results.",
    ),
    (
        "explore",
        "Investigate the target scope using concurrent `search` and `read` in ONE turn (up to ~10-12 targets natively; beyond that or unknown-size fan-out, ONE `ptc` mapLimit sweep), returning exact `path:line` evidence and open questions.",
    ),
    (
        "researcher",
        "Gather and verify primary sources via `tool_search`, separating verified facts, inferences, and unverified claims with citations.",
    ),
    (
        "implementer",
        "Implement the target change cleanly; `read` latest files before editing and run targeted checks to verify key behavior.",
    ),
    (
        "reviewer",
        "Independently verify requirements, real diffs, and edge cases; report reproducible defect locations, triggers, and impact.",
    ),
    (
        "tester",
        "Select minimal necessary checks for target behavior, prefer direct `program+args`, and report exact exit codes, timing, and failure causes.",
    ),
];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TaskContract {
    pub goal: String,
    #[serde(default)]
    pub acceptance: Vec<String>,
    #[serde(default)]
    pub context_refs: Vec<String>,
    /// File paths/globs this shard may write; parallel batch siblings must be disjoint (contract-first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write_scope: Vec<String>,
    /// Optional handle override for this shard inside `batch_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// Optional profile override for this shard inside `batch_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Optional model override (e.g. `fast`/`worker`) for this shard inside `batch_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional effort override for this shard inside `batch_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Optional delegation override for this shard inside `batch_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_delegate: Option<bool>,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[schemars(range(min = 1))]
    pub max_model_calls: Option<u64>,
    #[schemars(range(min = 1))]
    pub max_tokens: Option<u64>,
    #[schemars(range(min = 1))]
    pub timeout_secs: Option<u64>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct AgentTask {
    pub parent: String,
    pub title: String,
    pub profile: String,
    pub lifetime: String,
    pub contract: TaskContract,
    pub status: String,
    pub report: String,
    pub request: String,
    pub reported_turn: Option<u64>,
    pub created_at: u64,
    #[serde(default)]
    pub active_since: u64,
    #[serde(default)]
    pub finished_at: u64,
    pub budget: Budget,
    pub model_calls: u64,
    pub tokens: u64,
    pub usage_incomplete: bool,
    pub can_delegate: bool,
    pub bot_name: Option<String>,
    #[serde(default)]
    pub bot_scope: String,
    #[serde(default)]
    pub role_prompt: String,
    #[serde(skip)]
    pub metered: std::collections::BTreeSet<u64>,
    #[serde(skip)]
    pub usage_metered: std::collections::BTreeSet<u64>,
    #[serde(default)]
    pub handoffs: BTreeMap<String, AgentHandoff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) artifacts: Vec<crate::evidence::ArtifactSource>,
    #[serde(default)]
    pub bot_checkpoint_turn: Option<u64>,
    #[serde(default)]
    pub bot_checkpoint_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
}

impl AgentTask {
    pub(crate) fn reusable(&self) -> bool {
        matches!(self.lifetime.as_str(), "session" | "bot")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentHandoff {
    pub delivery_id: String,
    pub parent: String,
    pub turn: u64,
    /// pending、queued、delivered、waiting_parent；交付以接收方实际回执为准。
    pub delivery: String,
    pub payload: Value,
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardTask {
    pub id: String,
    pub title: String,
    pub status: String,
    pub depends_on: Vec<String>,
    pub evidence: Vec<String>,
    pub owner: String,
    #[serde(default)]
    pub revision: u64,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct TaskBoard(pub BTreeMap<String, BoardTask>);

pub struct AgentEnvironment {
    pub workspace: PathBuf,
    pub bot_dir: PathBuf,
}

/// 持久 Bot 身份组件：供专属会话（单聊/群聊/定时）与子代理统一挂载并隔离 Bot 私有技能与记忆。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotIdentity {
    pub scope: String,
    pub name: String,
}

/// 可选快速辅助模型别名（对应 ModelConfig.worker_model，支持 `model: "fast"` / `"worker"`）。
#[derive(Clone, Default, Debug)]
pub struct WorkerModelAlias(pub Option<String>);

fn resolve_model_alias(rt: &Runtime, requested: Option<&str>) -> Option<String> {
    let raw = requested.map(str::trim).filter(|s| !s.is_empty())?;
    if matches!(raw.to_ascii_lowercase().as_str(), "fast" | "worker") {
        return rt
            .store
            .get_resource::<WorkerModelAlias>()
            .and_then(|w| w.0.clone());
    }
    Some(raw.to_owned())
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct ArchivedAgents(pub BTreeMap<String, Value>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentAction {
    Spawn,
    #[default]
    Status,
    Message,
    Followup,
    Resume,
    Stop,
    Wait,
    Checkpoint,
    TaskList,
    TaskUpdate,
    BotDelete,
    Promote,
    BoardPost,
    BoardSearch,
    BoardVisit,
    SetModel,
}

#[derive(Clone, Default, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct AgentArgs {
    pub action: AgentAction,
    #[serde(default)]
    pub task: Option<TaskContract>,
    /// Target agent_id or @handle.
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub agent_ids: Option<Vec<String>>,
    /// Wait for all targets (default true).
    #[serde(default)]
    pub wait_all: Option<bool>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Short alias addressable via @handle.
    #[serde(default)]
    pub handle: Option<String>,
    /// Workspace mode: inherit (default) or worktree.
    #[serde(default)]
    pub workspace_mode: Option<String>,
    /// Target git repo path when workspace_mode=worktree (defaults to session workspace).
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub batch_tasks: Option<Vec<TaskContract>>,
    /// Profile: general/explore/researcher/implementer/reviewer/tester or custom name.
    #[serde(default)]
    pub profile: Option<String>,
    /// Model override (supports fast/worker alias; inherits parent when omitted).
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[schemars(range(min = 1))]
    #[serde(default)]
    pub context_limit: Option<u32>,
    #[schemars(range(min = 1))]
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Lifetime: temporary (default), session, bot, or fork (inherits parent prefix).
    #[serde(default)]
    pub lifetime: Option<String>,
    #[serde(default)]
    pub bot_name: Option<String>,
    /// Bot scope: project or global (bot_delete/promote; spawn lifetime=bot defaults to project).
    #[serde(default)]
    pub bot_scope: Option<String>,
    /// Optional Bot display name (spawn with lifetime=bot).
    #[serde(default)]
    pub display_name: Option<String>,
    /// Optional Bot short tagline (spawn with lifetime=bot).
    #[serde(default)]
    pub tagline: Option<String>,
    /// Optional Bot default workspace directory path (spawn with lifetime=bot).
    #[serde(default)]
    pub default_workspace: Option<String>,
    #[serde(default)]
    pub role_prompt: Option<String>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub budget: Option<Budget>,
    #[serde(default)]
    pub can_delegate: bool,
    #[schemars(range(max = 300000))]
    #[serde(default)]
    pub wait_ms: Option<u64>,
    /// Delivery priority: queue (default) or steer (immediate).
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub kind: Option<crate::agent_comms::EnvelopeKind>,
    #[serde(default)]
    pub refs: Option<Vec<String>>,
    /// @handle or agent_id mentions to wake on board_post.
    #[serde(default)]
    pub mentions: Option<Vec<String>>,
    #[serde(default)]
    pub post_id: Option<String>,
    #[serde(default)]
    pub retract_id: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[schemars(range(min = 1, max = 16))]
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub artifact_ref: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub depends_on: Option<Vec<String>>,
    #[serde(default)]
    pub evidence: Option<Vec<String>>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

impl<'de> Deserialize<'de> for AgentArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let args = Self::deserialize(deserializer)?;
        args.validate().map_err(serde::de::Error::custom)?;
        Ok(args)
    }
}

impl AgentArgs {
    fn validate(&self) -> Result<(), String> {
        let a = self;
        if a.context_limit == Some(0) || a.max_output_tokens == Some(0) {
            return Err("context_limit/max_output_tokens must be positive integers or omitted".into());
        }
        if a.action != AgentAction::Wait && (a.agent_ids.is_some() || a.wait_all.is_some()) {
            return Err("agent_ids/wait_all are only valid for action=wait".into());
        }
        if a.action != AgentAction::TaskUpdate && a.expected_revision.is_some() {
            return Err("expected_revision is only valid for action=task_update".into());
        }
        if a.action != AgentAction::BoardSearch && a.query.is_some() {
            return Err("query is only valid for action=board_search".into());
        }
        if a.action != AgentAction::BoardVisit && a.post_id.is_some() {
            return Err("post_id is only valid for action=board_visit".into());
        }
        if a.action != AgentAction::TaskUpdate && a.task_id.is_some() {
            return Err("task_id is only valid for action=task_update".into());
        }
        if a.action != AgentAction::BoardPost && a.mentions.is_some() {
            return Err("mentions is only valid for action=board_post".into());
        }
        if a.action != AgentAction::BoardPost && a.retract_id.is_some() {
            return Err("retract_id is only valid for action=board_post".into());
        }
        if a.bot_name.is_some() && !matches!(a.action, AgentAction::BotDelete | AgentAction::Promote)
            && !(a.action == AgentAction::Spawn && a.lifetime.as_deref() == Some("bot"))
        {
            return Err("bot_name requires spawn with lifetime=bot, bot_delete or promote".into());
        }
        match a.action {
            AgentAction::Spawn => {
                if a.task.is_none() && a.batch_tasks.as_ref().is_none_or(Vec::is_empty) {
                    return Err("spawn requires task contract or non-empty batch_tasks".into());
                }
            }
            AgentAction::Stop | AgentAction::Checkpoint => {
                if a.agent_id.is_none() {
                    return Err("agent_id is required".into());
                }
                if a.text.is_some() || a.task.is_some() || a.title.is_some() {
                    return Err("this action does not accept text/task/title".into());
                }
            }
            AgentAction::SetModel => {
                if a.agent_id.is_none() {
                    return Err("set_model requires agent_id".into());
                }
                if a.model.is_none()
                    && a.effort.is_none()
                    && a.context_limit.is_none()
                    && a.max_output_tokens.is_none()
                {
                    return Err("set_model requires at least one of model/effort/context_limit/max_output_tokens".into());
                }
            }
            AgentAction::Wait => {
                if a.agent_id.is_some() && a.agent_ids.is_some() {
                    return Err("wait cannot pass both agent_id and agent_ids".into());
                }
                if a.agent_id.is_none()
                    && a.agent_ids.as_ref().is_none_or(|ids| ids.is_empty())
                {
                    return Err("wait requires agent_id or non-empty agent_ids".into());
                }
                if a.text.is_some() || a.task.is_some() {
                    return Err("wait does not accept text/task".into());
                }
            }
            AgentAction::Message | AgentAction::Followup | AgentAction::Resume => {
                if a.agent_id.is_none() || a.text.is_none() {
                    return Err("requires agent_id and text".into());
                }
            }
            AgentAction::BoardPost => {
                if a.text.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return Err("board_post requires non-empty text".into());
                }
            }
            AgentAction::BoardVisit => {
                if a.post_id.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return Err("board_visit requires post_id".into());
                }
            }
            AgentAction::TaskUpdate => {
                if a.task_id.is_none() {
                    return Err("task_update requires task_id".into());
                }
            }
            AgentAction::BotDelete => {
                if a.bot_name.is_none() {
                    return Err("bot_name is required".into());
                }
            }
            AgentAction::Promote => {
                if a.agent_id.is_none() || a.bot_name.is_none() {
                    return Err("promote requires agent_id and bot_name".into());
                }
            }
            AgentAction::Status
            | AgentAction::TaskList
            | AgentAction::BoardSearch => {}
        }
        Ok(())
    }
}

struct WaitTarget {
    entity: Option<Entity>,
    agent_id: String,
    previous: Option<u64>,
    initially_active: bool,
}

struct AwaitAgent {
    caller: Entity,
    multi: bool,
    wait_all: bool,
    targets: Vec<WaitTarget>,
    deadline: std::time::Instant,
    timer: Option<tokio::task::AbortHandle>,
}

impl Drop for AwaitAgent {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }
}

#[derive(Default)]
struct PendingAgentWaits(BTreeMap<EffectId, AwaitAgent>);

pub fn install(rt: &mut Runtime, workspace: &Path) {
    crate::agent_comms::install(rt);
    rt.store.init_resource::<PendingAgentWaits>();
    rt.store.register_saved_component::<AgentTask>(
        "ziagent_harness::agents::AgentTask",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<BotIdentity>(
        "ziagent_harness::agents::BotIdentity",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<TaskBoard>(
        "ziagent_harness::agents::TaskBoard",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<ArchivedAgents>(
        "ziagent_harness::agents::ArchivedAgents",
        ForkRule::Copy,
    );
    rt.store.insert_resource(AgentEnvironment {
        workspace: workspace.into(),
        bot_dir: workspace.join(".ziagent/bots"),
    });
    rt.tools.register_stateful::<AgentArgs>(
        "agent",
        "Subagent delegation, coordination, and persistent Bot management. Use for parallel tasks, isolated contexts/worktrees/forks, or long/high-output work; subagents have the full toolset (including `ptc`) and inherit parent config unless overridden (use `model: \"fast\"` for lightweight shards when configured). Enumerable repo sweeps (100-300 search/read calls) should stay in ONE ptc script in the parent context first — cheaper than spawning; spawn subagents only for judgment-isolated, parallel-writing (worktree), or context-overflow work. Prefer `batch_tasks` (up to 16 shards, optional per-shard `profile`/`model`/`effort`/`handle`) + `wait(agent_ids)`, coordinate via `board_post`/`board_search`/`task_update`, and manage persistent Bots via `self_bot`/`bot_list`/`bot_create`/`bot_update`/`bot_delete`/`promote`. Contract-first for parallel writers: declare disjoint `write_scope` per shard (runtime rejects overlapping siblings) and integrate completed shards incrementally instead of waiting for a full batch barrier; use lifetime fork for read-only analysts that should reuse the parent prefix; prefer an existing persistent Bot (bot_group list_bots) over a look-alike temporary specialist when durable expertise matches, and reserve promote for repeatedly verified work. Choose persistent Bots autonomously too: reuse an existing Bot, create a Bot or a small Bot team (bot_group create_bot/create_group with a coordinator) only for durable or recurring roles. Runtime enforces a run-wide active cap, delegation depth at most 3 (further delegation is stripped at the leaf), and per-profile default budgets when none is given — when admission is denied, reshape the task instead of retrying mechanically.",
        ToolOptions {
            footprint_fn: Some(|args| match args["action"].as_str() {
                Some("task_update" | "board_post") => Touches::Writes(Scope::Paths(vec![])),
                Some("bot_delete" | "promote" | "checkpoint") => {
                    Touches::Writes(Scope::Anything)
                }
                Some("spawn")
                    if args["lifetime"] == "bot" || args["workspace_mode"] == "worktree" =>
                {
                    Touches::Writes(Scope::Anything)
                }
                _ => Touches::Reads(Scope::Paths(vec![])),
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.agents".into(),
                side_effect_scope: "runtime_control".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        on_agent,
    );
    rt.hooks.on_reconcile(recover_restored_tasks);
    rt.hooks.on_pre_tick(maintain);
    rt.hooks.on_prepare_request(prepare_budget);
    rt.hooks.on_gate_effect(gate);
    rt.hooks.on_review_outcome(review_usage);
    rt.hooks.on_stop(|rt, agent| {
        rt.store
            .resource_mut::<PendingAgentWaits>()
            .0
            .retain(|_, w| w.caller != agent);
    });
}

fn to_reply(value: Result<Value, String>) -> StatefulReply {
    match value {
        Ok(v) => StatefulReply::Immediate(ToolResult::success(ToolOutput::json(v))),
        Err(e) => StatefulReply::Immediate(ToolResult::failed(ToolExecutionError::other(e))),
    }
}

fn answer_pending(rt: &mut Runtime, effect_id: EffectId, value: Result<Value, String>) {
    let result = match value {
        Ok(v) => ToolResult::success(ToolOutput::json(v)),
        Err(e) => ToolResult::failed(ToolExecutionError::other(e)),
    };
    rt.complete_pending_call(effect_id, Ok(Answered::ToolResult { result }), None);
}

fn id(rt: &Runtime, entity: Entity) -> String {
    rt.store
        .get::<AgentId>(entity)
        .map(|i| i.0.clone())
        .unwrap_or_default()
}

fn find(rt: &Runtime, name: &str) -> Option<Entity> {
    rt.live_agents()
        .iter()
        .copied()
        .find(|&e| rt.store.get::<AgentId>(e).is_some_and(|id| id.0 == name))
}

fn permitted(rt: &Runtime, caller: Entity, target: Entity) -> bool {
    if caller == target {
        return true;
    }
    let me = id(rt, caller);
    let other = id(rt, target);
    rt.store
        .get::<AgentTask>(target)
        .is_some_and(|t| t.parent == me)
        || rt
            .store
            .get::<AgentTask>(caller)
            .is_some_and(|t| t.parent == other)
}

pub(crate) fn view(rt: &Runtime, entity: Entity) -> Value {
    let task = rt.store.get::<AgentTask>(entity);
    let busy = rt.turns.contains_key(&entity);
    let turns = rt
        .store
        .get::<Conversation>(entity)
        .map(|c| c.turns().count())
        .unwrap_or(0);
    let tokens = task
        .map(|t| t.tokens)
        .filter(|&t| t > 0)
        .or_else(|| {
            rt.store
                .get::<LastUsage>(entity)
                .and_then(|u| u.usage())
                .and_then(|u| {
                    u.total_tokens
                        .or_else(|| Some(u.input_tokens?.saturating_add(u.output_tokens?)))
                })
        });
    let agent_usage = rt.store.get::<LastUsage>(entity).and_then(|u| u.usage().copied());
    let cache_hit_percent = agent_usage.and_then(|u| match (u.cached_input_tokens, u.input_tokens) {
        (Some(c), Some(t)) if t > 0 => Some(100.0 * c as f64 / t as f64),
        _ => None,
    });
    let context_tokens = agent_usage.and_then(|u| u.context_tokens());
    let model_conn = rt.store.get::<Connection>(entity);
    let model = model_conn.map(|c| c.spec.display_name.clone());
    let tokens_per_second = model_conn.and_then(|c| {
        let mid = c.spec.id.clone();
        rt.store
            .get::<crate::live::GenerationRate>(entity)
            .filter(|r| r.model == mid)
            .map(|r| r.rate)
    });
    let session_tokens = rt
        .store
        .get::<crate::live::SessionUsageTotals>(entity)
        .map(|u| u.total_tokens);
    let compaction = crate::compaction::projected_state(rt, entity);
    let mut active_tools: Vec<String> = Vec::new();
    let mut active_tool_items: Vec<crate::live::DisplayItem> = Vec::new();
    let mut partial_text = String::new();
    let mut partial_reasoning_summary = String::new();
    let mut phase = if busy { "queued" } else { "idle" };
    if let Some(turn) = rt.turns.get(&entity) {
        partial_text = turn.partial.text.clone();
        if !turn.partial.reasoning.is_empty() {
            partial_reasoning_summary = turn.partial.reasoning.chars().take(4000).collect();
        }
        for call in turn.active_calls() {
            active_tools.push(call.function.name.to_string());
            active_tool_items.push(crate::live::DisplayItem::pending_tool(
                call.id.wire().to_string(),
                &call,
            ));
        }
        phase = if !active_tools.is_empty() {
            "running_tools"
        } else if turn.backoff_until.is_some() {
            "backoff"
        } else if turn.model_effect.is_some() {
            "streaming_model"
        } else {
            "running"
        };
    }
    let items: Vec<crate::live::DisplayItem> = rt
        .store
        .get::<Conversation>(entity)
        .map(|conv| crate::live::project_tail_items(conv, 24))
        .unwrap_or_default();
    let elapsed_secs = rt
        .store
        .get::<ziagent_runtime::execution::RunState>(entity)
        .map(|r| {
            r.0.ended_ms
                .unwrap_or_else(ziagent_core::now_ms)
                .saturating_sub(r.0.started_ms)
                / 1000
        })
        .or_else(|| {
            task.filter(|t| t.active_since > 0).map(|t| {
                let now_secs = ziagent_core::now_ms() / 1000;
                now_secs.saturating_sub(t.active_since)
            })
        })
        .unwrap_or(0);
    let handle = task
        .and_then(|t| t.handle.as_deref())
        .map(|h| format!("@{h}"));
    let agent_id_str = id(rt, entity);
    if busy
        && !active_tools.iter().any(|t| t == "bash")
        && rt
            .store
            .get_resource::<crate::extensions::TerminalService>()
            .is_some_and(|svc| {
                svc.0
                    .views()
                    .iter()
                    .any(|j| j.owner == agent_id_str && j.status == "running")
            })
    {
        active_tools.push("bash".to_owned());
        phase = "running_tools";
    }
    let active_tool_tail = if busy && !active_tools.is_empty() {
        rt.store
            .get_resource::<crate::extensions::TerminalService>()
            .and_then(|svc| svc.0.running_tail_for(&agent_id_str, 5, 500))
    } else {
        None
    };
    let mut out = json!({
        "agent_id": agent_id_str,
        "handle": handle,
        "busy": busy,
        "phase": phase,
        "turns": turns,
        "tokens": tokens,
        "cache_hit_percent": cache_hit_percent,
        "tokens_per_second": tokens_per_second,
        "context_tokens": context_tokens,
        "session_tokens": session_tokens,
        "model": model,
        "compaction": compaction,
        "elapsed_secs": elapsed_secs,
        "active_tools": active_tools,
        "active_tool_items": active_tool_items,
        "partial_text": partial_text,
        "partial_reasoning_summary": partial_reasoning_summary,
        "items": items,
        "task": task,
    });
    if let Some(tail) = active_tool_tail
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("active_tool_tail".into(), json!(tail));
    }
    out
}

fn profile(workspace: &Path, name: &str) -> Result<String, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("invalid profile name".into());
    }
    let mut result = PROFILES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, p)| (*p).to_string());
    let mut roots = Vec::new();
    if let Some(zi_home) = ziagent_core::paths::ziagent_home_dir() {
        roots.push(zi_home.join("agents"));
    }
    roots.push(workspace.join(".ziagent/agents"));
    for root in roots {
        let path = root.join(format!("{name}.md"));
        if !path.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut parts = text.splitn(3, "---");
        if parts.next().unwrap_or_default().trim().is_empty() {
            let _: Value = serde_yaml::from_str(parts.next().ok_or("profile missing frontmatter")?)
                .map_err(|e| e.to_string())?;
            result = Some(parts.next().unwrap_or_default().trim().into());
        } else {
            return Err("profile requires YAML frontmatter and role body".into());
        }
    }
    result.ok_or_else(|| format!("profile not found: {name}"))
}

fn on_agent(
    rt: &mut Runtime,
    call: StatefulCall,
    args: AgentArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let result = match args.action {
        AgentAction::Promote => {
            let agent_id = match args.agent_id.as_deref() {
                Some(v) => v,
                None => return Ok(to_reply(Err("promote requires agent_id".into()))),
            };
            let bot_name = match args.bot_name.as_deref() {
                Some(v) => v,
                None => return Ok(to_reply(Err("promote requires bot_name".into()))),
            };
            return Ok(to_reply(handle_promote(
                rt,
                call.agent,
                agent_id,
                bot_name,
                args.bot_scope.as_deref().unwrap_or("project"),
            )));
        }
        AgentAction::Spawn => handle_spawn(rt, &call, &args),
        AgentAction::Status => handle_status(rt, &call, &args),
        AgentAction::Message
        | AgentAction::Followup
        | AgentAction::Resume
        | AgentAction::Stop
        | AgentAction::Wait
        | AgentAction::Checkpoint
        | AgentAction::SetModel => handle_control(rt, &call, &args),
        AgentAction::BoardPost | AgentAction::BoardSearch | AgentAction::BoardVisit => {
            handle_board(rt, &call, &args)
        }
        AgentAction::TaskList | AgentAction::TaskUpdate => handle_task_board(rt, &call, &args),
        AgentAction::BotDelete => handle_bots(rt, &call, &args),
    };
    match result {
        Ok(Some(value)) => Ok(to_reply(Ok(value))),
        Err(error) => Ok(to_reply(Err(error))),
        Ok(None) => Ok(StatefulReply::Pending),
    }
}

fn handle_bots(
    rt: &mut Runtime,
    _call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    let ws = &rt.store.resource::<AgentEnvironment>().workspace;
    let scope = match args.bot_scope.as_deref() {
        Some(s) => s,
        None => "project",
    };
    let name = args.bot_name.as_deref().ok_or("bot_name is required")?;
    if !delete_bot_on_disk(ws, scope, name)? {
        return Err("bot not found".into());
    }
    Ok(Some(json!({"bot_name": name, "bot_scope": scope, "deleted": true})))
}

fn append_bot_memory_note(rt: &Runtime, folder: &Path, note: &str) -> Result<(), String> {
    let session_id = rt
        .store
        .get_resource::<SessionIdentity>()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    append_bot_memory(
        folder,
        BotMemoryEntry {
            summary: note.chars().take(512).collect(),
            updated_at: now(),
            session_id,
            ..Default::default()
        },
    )
}

fn handle_promote(
    rt: &mut Runtime,
    caller: Entity,
    agent_id: &str,
    bot_name: &str,
    scope: &str,
) -> Result<Value, String> {
    if !valid_bot_name(bot_name) {
        return Err("invalid bot_name".into());
    }
    let resolved = crate::agent_comms::resolve_target_id(rt, board_owner(rt, caller), agent_id);
    let target = find(rt, &resolved).ok_or("agent not found")?;
    if !permitted(rt, caller, target) || target == caller {
        return Err("can only promote a direct subagent to a persistent Bot".into());
    }
    if rt.turns.contains_key(&target) {
        return Err("subagent is still running; promote after its turn finishes".into());
    }
    let task = rt
        .store
        .get::<AgentTask>(target)
        .ok_or("target is not a subagent task")?
        .clone();
    let folder = bot_root(rt, scope)?.join(bot_name);
    if read_bot_profile(&folder)?.is_some() {
        return Err("bot with that name already exists; choose another name or bot_delete first".into());
    }
    let model = rt.store.get::<ModelChoice>(target).map(|m| m.0.clone());
    let effort = serialized_effort(rt, target);
    let profile_v3 = BotProfile {
        schema_version: 3,
        profile: task.profile.clone(),
        role_prompt: (!task.role_prompt.is_empty()).then_some(task.role_prompt.clone()),
        model,
        effort,
        context_limit: rt
            .store
            .get::<crate::compaction::CompactionPreferences>(target)
            .and_then(|p| p.context_limit),
        max_output_tokens: rt.store.get::<MaxOutputTokens>(target).and_then(|m| m.0),
        skills: Vec::new(),
        can_delegate: Some(task.can_delegate),
        ..Default::default()
    };
    publish_bot_profile(&folder, &profile_v3, false)?;
    if !task.report.trim().is_empty() {
        let _ = append_bot_memory_note(rt, &folder, &task.report);
    }
    if let Some(mutable) = rt.store.get_mut::<AgentTask>(target) {
        mutable.lifetime = "bot".into();
        mutable.bot_name = Some(bot_name.to_owned());
        mutable.bot_scope = scope.to_owned();
    }
    let _ = checkpoint_bot(rt, target);
    Ok(view(rt, target))
}


pub fn views(rt: &Runtime) -> Vec<Value> {
    let mut out = Vec::new();
    for &e in rt.live_agents() {
        if rt.store.has::<AgentTask>(e) {
            out.push(view(rt, e));
        }
        if let Some(a) = rt.store.get::<ArchivedAgents>(e) {
            out.extend(a.0.values().cloned());
        }
    }
    out
}

pub fn busy_for(rt: &Runtime, root: Entity) -> bool {
    if crate::strategies::evaluation_busy(rt, Some(root)) {
        return true;
    }
    if crate::compaction::blocking_busy_for(rt, Some(root)) {
        return true;
    }
    if crate::scripts::busy_for(rt, root) {
        return true;
    }
    if ziagent_runtime::execution::busy(rt, root) {
        return true;
    }
    LiveAgents::subtree_any(&rt.store, root, |entity| {
        let Some(task) = rt.store.get::<AgentTask>(entity) else {
            return false;
        };
        rt.store
            .get::<Conversation>(entity)
            .is_some_and(|conversation| {
                conversation.turns().next_back().is_some_and(|(_, turn)| {
                    turn.end.is_some() && task.reported_turn != Some(turn.index)
                })
            })
            || task
                .handoffs
                .values()
                .any(|h| matches!(h.delivery.as_str(), "pending" | "queued"))
    })
}

pub fn busy(rt: &Runtime) -> bool {
    rt.store
        .resource::<LiveAgents>()
        .roots(&rt.store)
        .any(|root| busy_for(rt, root))
}


mod lifecycle;
#[cfg(test)]
mod lifetime_tests;
mod spawn;
mod wait_handoff;

pub(crate) use lifecycle::real;
use lifecycle::*;
use spawn::*;
pub(crate) use spawn::deliver_user_followup;
pub(crate) use wait_handoff::is_target_active;
use wait_handoff::*;
