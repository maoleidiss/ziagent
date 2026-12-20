//! 本地会话服务：装配和读取现有 Runtime，不在这里规划或执行工具。
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::catalog::Connector;
use ziagent_core::completion::{Message, Usage};
use ziagent_core::conversation::{MessageId, TurnEnd};
use ziagent_core::message::UserContent;
use ziagent_runtime::prelude::*;

use crate::command_service::InputMode;
use crate::{Harness, HarnessConfig, HarnessError};

pub use crate::activity::ToolPresentation;
pub use crate::compaction::CompactionState;
pub use crate::prompts::system_prompt;

/// 由 Harness 探测上游地址与 API Key 实际支持的模型协议（多协议均支持时优先推荐 `OpenaiChat`）。
pub async fn detect_provider_protocols(
    base_url: &str,
    api_key: Option<&str>,
    hint_models: &[String],
    timeout_secs: u64,
) -> ziagent_provider::DetectProtocolsOutcome {
    ziagent_provider::catalog::detect_protocols(base_url, api_key, hint_models, timeout_secs).await
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdown {
    pub system: u64,
    pub memory: u64,
    pub tools: u64,
    pub skills: u64,
    pub conversation: u64,
    pub total: u64,
    #[serde(default)]
    pub measured: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DisplayItem {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_artifact: Option<ziagent_core::execution::ArtifactRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<crate::rich_results::DisplayAttachment>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        modes: Vec<String>,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_artifact: Option<ziagent_core::execution::ArtifactRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<ziagent_core::completion::MessagePhase>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_milestone: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<crate::rich_results::DisplayAttachment>,
    },
    ReasoningSummary {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_artifact: Option<ziagent_core::execution::ArtifactRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed_ms: Option<u64>,
    },
    Tool {
        call_id: String,
        name: String,
        arguments: Value,
        result: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_artifact: Option<ziagent_core::execution::ArtifactRef>,
        is_error: bool,
        #[serde(default)]
        changes: Vec<ziagent_core::tool::FileChange>,
        #[serde(default)]
        attachments: Vec<crate::rich_results::DisplayAttachment>,
        #[serde(default)]
        artifact: Option<ziagent_core::execution::ArtifactRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presentation: Option<crate::activity::ToolPresentation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        batch_id: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        self_healed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        live_tail: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ptc_steps: Vec<crate::quality::PtcStepStatus>,
    },
}

const MAX_DISPLAY_ARG_STRING_BYTES: usize = 2 * 1024;
const MAX_DISPLAY_DIFF_ARG_STRING_BYTES: usize = 8 * 1024;
const MAX_DISPLAY_ARG_ARRAY_LEN: usize = 24;

fn clip_display_arg_string(s: String, limit: usize) -> String {
    if s.len() <= limit {
        return s;
    }
    let head = s.floor_char_boundary((limit * 2 / 3).min(s.len()));
    let tail = s.ceil_char_boundary(s.len().saturating_sub(limit / 3));
    if tail <= head {
        return s;
    }
    let omitted = tail.saturating_sub(head);
    let mut out = String::with_capacity(head + (s.len() - tail) + 64);
    out.push_str(&s[..head]);
    out.push_str(&format!("\n… [参数展示层已省略 {omitted} B] …\n"));
    out.push_str(&s[tail..]);
    out
}

fn compact_arg_node(value: Value, str_limit: usize, depth: usize) -> Value {
    match value {
        Value::String(s) => Value::String(clip_display_arg_string(s, str_limit)),
        Value::Array(arr) => {
            if depth >= 4 {
                return Value::String(format!("[数组 {} 项，展示层已折叠]", arr.len()));
            }
            let total = arr.len();
            let mut out: Vec<Value> = arr
                .into_iter()
                .take(MAX_DISPLAY_ARG_ARRAY_LEN)
                .map(|v| compact_arg_node(v, str_limit, depth + 1))
                .collect();
            if total > MAX_DISPLAY_ARG_ARRAY_LEN {
                out.push(Value::String(format!(
                    "… 其余 {} 项已省略 …",
                    total - MAX_DISPLAY_ARG_ARRAY_LEN
                )));
            }
            Value::Array(out)
        }
        Value::Object(map) => {
            if depth >= 4 {
                return Value::String(format!("{{对象 {} 键，展示层已折叠}}", map.len()));
            }
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k, compact_arg_node(v, str_limit, depth + 1));
            }
            Value::Object(out)
        }
        other => other,
    }
}

/// 裁剪 `DisplayItem::Tool.arguments` 中的大体积正文，避免千条工具历史与 IPC 快照膨胀至数 MB。
pub(crate) fn compact_display_arguments(name: &str, value: Value, settled_with_hunks: bool) -> Value {
    let is_diff_tool = matches!(name, "write" | "edit");
    if settled_with_hunks && is_diff_tool {
        if let Value::Object(mut map) = value {
            for heavy_key in ["content", "old_text", "new_text", "old_string", "new_string", "patch", "edits"] {
                map.remove(heavy_key);
            }
            return compact_arg_node(Value::Object(map), MAX_DISPLAY_ARG_STRING_BYTES, 0);
        }
    }
    let limit = if is_diff_tool && !settled_with_hunks {
        MAX_DISPLAY_DIFF_ARG_STRING_BYTES
    } else {
        MAX_DISPLAY_ARG_STRING_BYTES
    };
    compact_arg_node(value, limit, 0)
}

impl DisplayItem {
    pub(crate) fn pending_tool(call_id: String, call: &ziagent_core::message::ToolCall) -> Self {
        Self::pending_tool_in_batch(call_id, call, None)
    }

    pub(crate) fn pending_tool_in_batch(
        call_id: String,
        call: &ziagent_core::message::ToolCall,
        batch_id: Option<u32>,
    ) -> Self {
        let name = call.function.name.to_string();
        let raw_arguments = call.function.arguments_value();
        let presentation = Some(crate::activity::describe_tool(
            &name,
            &raw_arguments,
            None,
            false,
            &[],
        ));
        let ptc_steps = if name == "ptc" {
            crate::quality::extract_ptc_steps(&raw_arguments, None, false)
        } else {
            Vec::new()
        };
        let arguments = compact_display_arguments(&name, raw_arguments, false);
        Self::Tool {
            call_id,
            name,
            arguments,
            result: None,
            text_artifact: None,
            is_error: false,
            changes: Vec::new(),
            attachments: Vec::new(),
            artifact: None,
            presentation,
            batch_id,
            self_healed: false,
            live_tail: None,
            ptc_steps,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingInputView {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub mode: InputMode,
    pub text: String,
    #[serde(default)]
    pub image_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::rich_results::DisplayAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<String>,
    #[serde(default)]
    pub created_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionView {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub model_reference: Option<String>,
    #[serde(default)]
    pub context_limit: Option<u64>,
    #[serde(default)]
    pub context_limit_override: Option<u64>,
    #[serde(default = "default_auto_compact")]
    pub auto_compact: bool,
    #[serde(default = "default_compaction_summary_percent")]
    pub compaction_summary_percent: u8,
    #[serde(default = "default_compaction_keep_percent")]
    pub compaction_keep_percent: u8,
    #[serde(default)]
    pub model_catalog: Arc<Vec<Value>>,
    #[serde(default)]
    pub configured_providers: Arc<Vec<Value>>,
    #[serde(default)]
    pub effort_source: Option<String>,
    #[serde(default)]
    pub tokens_per_second: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(default)]
    pub modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explore_phase: Option<crate::strategies::ExplorePhase>,
    #[serde(default)]
    pub todo: Option<crate::todo::TodoList>,
    #[serde(default)]
    pub goal: Option<GoalView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanView>,
    #[serde(default)]
    pub shell_env: Option<ziagent_tools::shell::ShellEnvironment>,
    #[serde(default)]
    pub run: Option<ziagent_core::execution::RunSnapshot>,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub session_title: String,
    #[serde(default)]
    pub last_request_ms: u64,
    #[serde(default)]
    pub activity: Option<crate::activity::RunActivity>,
    #[serde(default)]
    pub partial_reasoning_summary: String,
    #[serde(default)]
    pub base_prompt_version: String,
    pub agent_id: String,
    pub items: Arc<Vec<DisplayItem>>,
    #[serde(skip)]
    pub item_revs: Option<Arc<Vec<u64>>>,
    #[serde(default)]
    pub items_offset: usize,
    #[serde(default)]
    pub total_items: usize,
    #[serde(default)]
    pub run_item_start: usize,
    pub partial_text: String,
    pub active_tools: Vec<DisplayItem>,
    pub planning_tools: Vec<DisplayItem>,
    pub busy: bool,
    pub outcome: Option<String>,
    /// 最近一次模型响应完整性（`interrupted_partial`/`interrupted_with_calls`）：中断抢救时非空，
    /// 正常完成为空；界面结果文案已同步区分「已中断（部分回复已保留）」与「已完成」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
    pub model_responses: usize,
    pub usage: Option<Usage>,
    pub effort: Option<String>,
    pub context_files: Vec<String>,
    pub turn_index: Option<u64>,
    pub task_title: String,
    pub task_elapsed_secs: u64,
    pub task_tokens: Option<u64>,
    pub task_tokens_incomplete: bool,
    #[serde(default)]
    pub session_tokens: u64,
    pub context_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_breakdown: Option<ContextBreakdown>,
    pub compaction: Option<crate::compaction::CompactionState>,
    pub cached_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_hit_percent: Option<f64>,
    pub jobs: Vec<ziagent_tools::JobView>,
    pub agents: Vec<Value>,
    pub tasks: Vec<crate::agents::BoardTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub board: Vec<crate::agent_comms::BoardPost>,
    pub capabilities: Vec<crate::capabilities::CapabilityView>,
    #[serde(default)]
    pub scripts: Vec<crate::scripts::ScriptProgressView>,
    #[serde(default)]
    pub pending_question: Option<crate::questions::QuestionView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_inputs: Vec<PendingInputView>,
    pub background_work: bool,
    #[serde(default)]
    pub entrypoint: crate::entrypoint::EntrypointProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_directive: Option<crate::desktop_preview::PreviewDirective>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview_directives: Vec<crate::desktop_preview::PreviewDirective>,
    #[serde(default)]
    pub registry_revision: u64,
    #[serde(default)]
    pub output_style: crate::quality::OutputStyle,
    #[serde(default)]
    pub content_style: crate::quality::ContentStyle,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_constraints: Vec<String>,
    #[serde(default)]
    pub quality: crate::quality::SessionQualityView,
}

fn default_auto_compact() -> bool { true }
fn default_compaction_summary_percent() -> u8 { ziagent_provider::DEFAULT_COMPACTION_SUMMARY_PERCENT }
fn default_compaction_keep_percent() -> u8 { ziagent_provider::DEFAULT_COMPACTION_KEEP_PERCENT }

impl Default for SessionView {
    fn default() -> Self {
        Self {
            model: String::new(), model_reference: None, context_limit: None, context_limit_override: None,
            auto_compact: default_auto_compact(), compaction_summary_percent: default_compaction_summary_percent(),
            compaction_keep_percent: default_compaction_keep_percent(), model_catalog: Arc::new(Vec::new()),
            configured_providers: Arc::new(Vec::new()), effort_source: None, tokens_per_second: None, ttft_ms: None,
            modes: Vec::new(), explore_phase: None, todo: None, goal: None, plan: None, shell_env: None, run: None,
            session_id: String::new(), session_title: String::new(), last_request_ms: 0, activity: None,
            partial_reasoning_summary: String::new(), base_prompt_version: String::new(), agent_id: String::new(),
            items: Arc::new(Vec::new()), item_revs: None, items_offset: 0, total_items: 0, run_item_start: 0, partial_text: String::new(),
            active_tools: Vec::new(), planning_tools: Vec::new(), busy: false, outcome: None, integrity: None,
            model_responses: 0, usage: None, effort: None, context_files: Vec::new(), turn_index: None,
            task_title: String::new(), task_elapsed_secs: 0, task_tokens: None, task_tokens_incomplete: false,
            session_tokens: 0, context_tokens: None, context_breakdown: None, compaction: None,
            cached_input_tokens: None, cache_creation_input_tokens: None, cache_hit_percent: None,
            jobs: Vec::new(), agents: Vec::new(), tasks: Vec::new(), board: Vec::new(), capabilities: Vec::new(),
            scripts: Vec::new(), pending_question: None, pending_inputs: Vec::new(), background_work: false,
            entrypoint: crate::entrypoint::EntrypointProfile::default(), preview_directive: None,
            preview_directives: Vec::new(),
            registry_revision: 0, output_style: crate::quality::OutputStyle::default(),
            content_style: crate::quality::ContentStyle::default(),
            pinned_constraints: Vec::new(), quality: crate::quality::SessionQualityView::default(),
        }
    }
}

impl PartialEq for SessionView {
    fn eq(&self, other: &Self) -> bool {
        macro_rules! eq_fields {
            ($($f:ident),+ $(,)?) => { $(self.$f == other.$f)&&+ };
        }
        eq_fields!(
            busy, partial_text, partial_reasoning_summary, task_elapsed_secs,
            activity, active_tools, planning_tools, context_tokens, items_offset, total_items, run_item_start,
            model_responses, turn_index, task_title, task_tokens, task_tokens_incomplete,
            session_tokens, outcome, integrity, compaction, todo, goal, plan, pending_question,
            explore_phase, jobs, agents, tasks, board, scripts, pending_inputs,
            background_work, usage, cached_input_tokens, cache_creation_input_tokens,
            cache_hit_percent, tokens_per_second, ttft_ms, context_breakdown, run,
            session_id, session_title, last_request_ms, agent_id, model, model_reference,
            context_limit, context_limit_override, auto_compact,
            compaction_summary_percent, compaction_keep_percent,
            effort, effort_source, modes, capabilities, entrypoint, preview_directive, preview_directives,
            registry_revision, output_style, content_style, pinned_constraints, quality,
            base_prompt_version, shell_env, context_files,
        ) && (Arc::ptr_eq(&self.model_catalog, &other.model_catalog)
            || self.model_catalog == other.model_catalog)
            && (Arc::ptr_eq(&self.configured_providers, &other.configured_providers)
                || self.configured_providers == other.configured_providers)
            && items_eq(&self.items, &self.item_revs, &other.items, &other.item_revs)
    }
}

fn items_eq(
    a: &Arc<Vec<DisplayItem>>,
    ar: &Option<Arc<Vec<u64>>>,
    b: &Arc<Vec<DisplayItem>>,
    br: &Option<Arc<Vec<u64>>>,
) -> bool {
    if Arc::ptr_eq(a, b) {
        return true;
    }
    if a.len() != b.len() {
        return false;
    }
    if let (Some(ar), Some(br)) = (ar, br) {
        if Arc::ptr_eq(ar, br) || ar == br {
            return true;
        }
        return ar
            .iter()
            .zip(br.iter())
            .zip(a.iter().zip(b.iter()))
            .all(|((ra, rb), (ia, ib))| ra == rb || ia == ib);
    }
    a == b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoalView {
    pub id: String,
    pub condition: String,
    pub status: crate::strategies::GoalStatus,
    pub criteria: Vec<crate::strategies::GoalCriterion>,
    pub reason: Option<String>,
    pub continuations: u32,
    pub max_continuations: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanView {
    pub active: bool,
    pub sticky: bool,
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    pub steps: usize,
    pub candidates: usize,
    pub open_assumptions: usize,
}

pub(crate) struct GenerationRate {
    pub(crate) model: String,
    pub(crate) rate: f64,
}

pub(crate) fn track_generation_rate(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    if !settled.is_turn_call {
        return;
    }
    let Ok(ziagent_core::effect::Answered::Completion(reply)) = settled.outcome else {
        return;
    };
    let Some(tokens) = reply.usage.output_tokens.filter(|n| *n > 0) else {
        return;
    };
    let Some(conn) = settled.connection else {
        return;
    };
    let timing = settled.stream_timing;
    let stream_elapsed = timing.and_then(|t| t.last.duration_since(t.first).ok());
    let request_elapsed = settled.execution_duration;
    let duration = match (stream_elapsed, request_elapsed, timing) {
        (Some(stream), req, Some(t))
            if t.items >= 6
                && stream.as_millis() >= 400
                && req.is_none_or(|r| stream.as_secs_f64() >= r.as_secs_f64() * 0.35) =>
        {
            stream
        }
        (_, Some(req), _) if req.as_millis() >= 200 => req,
        (Some(stream), None, Some(t)) if t.items > 1 && stream.as_millis() >= 200 => stream,
        _ => return,
    };
    let sample = tokens as f64 / duration.as_secs_f64();
    let model = conn.spec.id.clone();
    let rate = match rt.store.get::<GenerationRate>(settled.agent) {
        Some(prev) if prev.model == model => prev.rate * 0.4 + sample * 0.6,
        _ => sample,
    };
    rt.store
        .insert(settled.agent, GenerationRate { model, rate });
}

/// 模型探测快照：慢探测在会话外执行，回写时以此核对选择与配置模板未变（迟到结果不覆盖切换后的模型）。
#[derive(Clone)]
pub struct ProbeSnapshot {
    pub choice: String,
    pub config: ziagent_provider::ModelConfig,
    pub models: ziagent_provider::ModelConfig,
}

pub struct LiveSession {
    pub(crate) harness: Harness,
    pub(crate) agent: Entity,
    context_files: Vec<String>,
    context: Vec<Attachment>,
    models: Option<ziagent_provider::ModelConfig>,
    catalog_view: Arc<Vec<Value>>,
    providers_view: Arc<Vec<Value>>,
    history: Option<HistoryProjection>,
    run_frontier: Option<(String, Option<MessageId>)>,
    auto_session_title: bool,
    context_cache: crate::compaction::ContextViewCache,
    user_image_meta: HashMap<String, (String, Option<String>)>,
    pending_attachment_cache: HashMap<String, (u64, String, Vec<crate::rich_results::DisplayAttachment>, usize)>,
    auto_retry_count: u8,
}

static NEXT_ITEM_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_item_rev() -> u64 {
    NEXT_ITEM_REV.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct HistoryProjection {
    archive: bool,
    revision: u64,
    entry_count: usize,
    aside_count: usize,
    first_key: Option<ziagent_core::conversation::MessageKey>,
    last_key: Option<ziagent_core::conversation::MessageKey>,
    prev_made: Option<u64>,
    items: Arc<Vec<DisplayItem>>,
    item_revs: Arc<Vec<u64>>,
    entries: Vec<(usize, u64)>,
    calls: HashMap<String, usize>,
    call_refs: HashMap<String, ziagent_core::conversation::CallRef>,
    model_responses: usize,
    title: String,
    last_user_request_ms: u64,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct ModelPreferences {
    pub effort: Option<String>,
    #[serde(default)]
    pub effective_source: Option<String>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUsageTotals {
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub backfilled: bool,
}

pub(crate) fn track_session_usage(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    if !settled.is_model_call { return; }
    let Ok(ziagent_core::effect::Answered::Completion(reply)) = settled.outcome else { return; };
    let u = reply.usage;
    let tok = u.total_tokens.or_else(|| Some(u.input_tokens?.saturating_add(u.output_tokens?))).unwrap_or(0);
    if tok == 0 { return; }
    let mut root = settled.agent;
    while let Some(parent) = rt.store.get::<SpawnedBy>(root) { root = parent.0; }
    if !rt.store.has::<Agent>(root) { return; }
    let mut next = rt.store.get::<SessionUsageTotals>(root).cloned().unwrap_or(SessionUsageTotals { total_tokens: 0, backfilled: true });
    next.total_tokens = next.total_tokens.saturating_add(tok);
    next.backfilled = true;
    rt.store.insert(root, next);
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct SessionTitle(pub String);

struct PendingTitleJob {
    effect_id: ziagent_core::effect::EffectId,
    prompt: String,
    existing_titles: Vec<String>,
    attempt: u8,
}

#[derive(Default)]
struct PendingSessionTitles(std::collections::BTreeMap<Entity, PendingTitleJob>);

struct DeferredTitleSeed {
    prompt: String,
    submitted_at: std::time::Instant,
    workspace: std::path::PathBuf,
    session_dir: std::path::PathBuf,
}

#[derive(Default)]
struct DeferredSessionTitles(std::collections::BTreeMap<Entity, DeferredTitleSeed>);

pub(crate) fn install_session_title(rt: &mut Runtime) {
    rt.store.init_resource::<PendingSessionTitles>();
    rt.store.init_resource::<DeferredSessionTitles>();
    rt.hooks.on_pre_tick(finish_session_titles);
}

/// Persist a cold title through the normal journal writer without creating a live worker.
pub fn save_cold_title(dir: &Path, title: &str, fallback: &str) -> Result<(), String> {
    let store = ziagent_memory::DirStore::open(dir).map_err(|e| e.to_string())?;
    let (writer, session) = ziagent_memory::Writer::open(Arc::new(store)).map_err(|e| e.to_string())?;
    let root = session.agents.iter().find(|a| a.parent.is_none()).map(|a| a.id.as_str()).unwrap_or(fallback);
    if root.is_empty() { return Err("找不到会话主记录".into()); }
    writer.start();
    writer.save_value(root, std::any::type_name::<SessionTitle>(), Some(Value::String(title.to_owned())), true);
    writer.flush().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join("meta.json"));
    Ok(())
}

pub fn deduplicate_session_title(raw: &str, existing: &[String]) -> String {
    let base: String = raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect();
    let base = base.trim();
    if base.is_empty() { return String::new(); }
    let used: std::collections::HashSet<String> = existing.iter().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()).filter(|s| !s.is_empty()).collect();
    if !used.contains(&base.to_lowercase()) { return base.to_owned(); }
    for n in 2..=999 {
        let suffix = format!(" ({n})");
        let stem: String = base.chars().take(48usize.saturating_sub(suffix.chars().count())).collect();
        let candidate = format!("{}{}", stem.trim_end(), suffix);
        if !used.contains(&candidate.to_lowercase()) { return candidate; }
    }
    base.to_owned()
}

fn fallback_title_from_prompt(prompt: &str) -> String {
    let cleaned = prompt.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('<') && !l.starts_with("```")).unwrap_or("对话任务");
    let stripped = cleaned.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '#' | '*' | '-') || c.is_whitespace());
    let mut clipped: String = stripped.chars().take(24).collect();
    if stripped.chars().count() > 24 { clipped.push('…'); }
    if clipped.trim().is_empty() { "对话任务".into() } else { clipped }
}

fn sanitize_session_title(raw: &str) -> Option<String> {
    let first_line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let trimmed = first_line
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’' | '「' | '」' | '《' | '》' | '*' | '#') || c.is_whitespace())
        .trim_end_matches(['.', '。', '!', '！', '?', '？', ':', '：', ';', '；']);
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() { return None; }
    let clipped = collapsed.chars().take(48).collect::<String>().trim().to_owned();
    (!clipped.is_empty()).then_some(clipped)
}

fn build_title_request(prompt: &str, connection: Connection, strip_reasoning: bool) -> ziagent_runtime::hooks::ModelRequest {
    let excerpt: String = prompt.chars().take(800).collect();
    let sys = "Generate a short, descriptive session title (3-10 words in the user's language, no quotes, no trailing punctuation, no markdown). Output only the title.";
    let mut req = ziagent_core::completion::CompletionRequest::from(vec![Message::system(sys), Message::user(excerpt)]);
    if strip_reasoning {
        req.options.reasoning = None;
        req.max_tokens = Some(512);
    } else {
        let reasoning = connection.spec.reasoning.named("off").ok().or_else(|| connection.spec.reasoning.named("low").ok()).and_then(|c| c.reasoning).or_else(|| match &connection.spec.reasoning {
            ziagent_core::catalog::ReasoningSupport::Listed { budget: Some(range), can_disable: false, .. } => Some(ziagent_core::completion::Reasoning::Budget { tokens: *range.start() }),
            _ => None,
        });
        req.options.reasoning = reasoning;
        req.max_tokens = Some(match reasoning {
            Some(ziagent_core::completion::Reasoning::Budget { tokens }) => u64::from(tokens).saturating_add(160),
            Some(ziagent_core::completion::Reasoning::Off) => 160,
            _ => 512,
        });
    }
    ziagent_runtime::hooks::ModelRequest::new(req).on(connection)
}

fn finish_session_titles(rt: &mut Runtime) {
    let due_seeds: Vec<Entity> = rt
        .store
        .get_resource::<DeferredSessionTitles>()
        .map(|deferred| {
            deferred
                .0
                .iter()
                .filter(|&(&agent, ref seed)| {
                    rt.turns
                        .get(&agent)
                        .is_none_or(|t| t.first_item_ms.is_some())
                        || seed.submitted_at.elapsed() >= std::time::Duration::from_millis(1800)
                })
                .map(|(&agent, _)| agent)
                .collect()
        })
        .unwrap_or_default();
    for agent in due_seeds {
        let Some(seed) = rt
            .store
            .get_resource_mut::<DeferredSessionTitles>()
            .and_then(|d| d.0.remove(&agent))
        else {
            continue;
        };
        if !rt.store.has::<Agent>(agent)
            || rt
                .store
                .get::<SessionTitle>(agent)
                .is_some_and(|t| !t.0.trim().is_empty())
            || rt
                .store
                .get_resource::<PendingSessionTitles>()
                .is_some_and(|p| p.0.contains_key(&agent))
        {
            continue;
        }
        let worker_alias = rt
            .store
            .get_resource::<crate::agents::WorkerModelAlias>()
            .and_then(|w| w.0.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let Some(connection) = worker_alias
            .and_then(|alias| rt.store.resource::<Models>().connect(&alias).ok())
            .or_else(|| rt.store.get::<Connection>(agent).cloned())
        else {
            continue;
        };
        let existing_titles = ziagent_harness_ext::session_meta::workspace_session_titles(
            &seed.workspace,
            Some(&seed.session_dir),
        );
        let model_req = build_title_request(&seed.prompt, connection, false);
        if let Ok(effect_id) =
            rt.start_background_side_call(agent, "ziagent.session_title", model_req)
        {
            rt.store.init_resource::<PendingSessionTitles>();
            rt.store.resource_mut::<PendingSessionTitles>().0.insert(
                agent,
                PendingTitleJob {
                    effect_id,
                    prompt: seed.prompt,
                    existing_titles,
                    attempt: 0,
                },
            );
        }
    }

    let Some(pending) = rt.store.get_resource::<PendingSessionTitles>() else { return; };
    let ready: Vec<(Entity, ziagent_core::effect::EffectId)> = pending.0.iter().filter(|(_, job)| rt.side_calls.get(&job.effect_id).is_none_or(|s| s.settled)).map(|(&agent, job)| (agent, job.effect_id)).collect();
    for (agent, eid) in ready {
        let Some(job) = rt.store.resource_mut::<PendingSessionTitles>().0.remove(&agent) else { continue; };
        let outcome = rt.take_side_call_outcome(eid);
        if !rt.store.has::<Agent>(agent) || rt.store.get::<SessionTitle>(agent).is_some_and(|t| !t.0.trim().is_empty()) { continue; }
        let parsed = match outcome {
            Some(Ok(ziagent_core::effect::Answered::Completion(ref resp))) => sanitize_session_title(&resp.text()),
            _ => None,
        };
        if let Some(title) = parsed {
            let unique = deduplicate_session_title(&title, &job.existing_titles);
            rt.store.insert(agent, SessionTitle(unique));
            ziagent_runtime::session_log::save_component::<SessionTitle>(&rt.store, agent);
            continue;
        }
        if job.attempt == 0 && let Some(main_conn) = rt.store.get::<Connection>(agent).cloned() {
            let retry_req = build_title_request(&job.prompt, main_conn, true);
            if let Ok(new_eid) = rt.start_background_side_call(agent, "ziagent.session_title", retry_req) {
                rt.store.resource_mut::<PendingSessionTitles>().0.insert(agent, PendingTitleJob { effect_id: new_eid, prompt: job.prompt, existing_titles: job.existing_titles, attempt: 1 });
                continue;
            }
        }
        let fb = fallback_title_from_prompt(&job.prompt);
        let unique = deduplicate_session_title(&fb, &job.existing_titles);
        if !unique.is_empty() {
            rt.store.insert(agent, SessionTitle(unique));
            ziagent_runtime::session_log::save_component::<SessionTitle>(&rt.store, agent);
        }
    }
}

fn cancel_pending_session_title(rt: &mut Runtime, agent: Entity) {
    if let Some(deferred) = rt.store.get_resource_mut::<DeferredSessionTitles>() {
        deferred.0.remove(&agent);
    }
    if rt.store.get_resource::<PendingSessionTitles>().is_some()
        && let Some(job) = rt.store.resource_mut::<PendingSessionTitles>().0.remove(&agent)
    {
        rt.abort_side_call(job.effect_id);
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct ProjectContextSnapshot {
    pub files: Vec<String>,
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub sent_hashes: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub last_git_head: Option<String>,
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.display().to_string();
    ziagent_core::paths::clean_path_str(&raw).to_owned()
}

fn decode_utf8_prefix(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(err) => {
            // 若在最大字节截断点切开了多字节 UTF-8 字符末尾，回退到最后一个完整字符边界，避免 U+FFFD 乱码。
            if err.error_len().is_none() {
                String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned()
            } else {
                String::from_utf8_lossy(bytes).into_owned()
            }
        }
    }
}

fn read_git_head(workspace: &Path) -> Option<String> {
    let root = workspace.ancestors().find(|p| p.join(".git").exists())?;
    let head = root.join(".git").join("HEAD");
    let raw = std::fs::read_to_string(head).ok()?;
    let trimmed = raw.trim();
    Some(
        trimmed
            .strip_prefix("ref: refs/heads/")
            .unwrap_or(trimmed)
            .chars()
            .take(64)
            .collect(),
    )
}

fn attachment_hash(attachment: &Attachment) -> String {
    let bytes = serde_json::to_vec(&attachment.content).unwrap_or_default();
    ziagent_core::tool::content_hash(&bytes).0
}

impl ProjectContextSnapshot {
    fn collect(workspace: &Path) -> Result<Self, std::io::Error> {
        use std::io::Read as _;
        let root = workspace
            .ancestors()
            .find(|p| p.join(".git").exists())
            .unwrap_or(workspace);
        let mut dirs = workspace
            .ancestors()
            .take_while(|p| p.starts_with(root))
            .collect::<Vec<_>>();
        dirs.reverse();
        let mut result = Self {
            last_git_head: read_git_head(workspace),
            ..Self::default()
        };
        let mut remaining = 48 * 1024usize;
        let mut loaded = std::collections::HashSet::new();
        for dir in dirs {
            for filename in [
                "AGENTS.md",
                "AGENT.md",
                "CLAUDE.md",
                "GEMINI.md",
                "README.md",
            ] {
                let path = dir.join(filename);
                if !path.is_file() {
                    continue;
                }
                let display_path = clean_display_path(&path);
                result.files.push(display_path.clone());
                if remaining < 512 {
                    continue;
                }
                let limit = 12_000.min(remaining.saturating_sub(512));
                let mut bytes = Vec::new();
                let file = std::fs::File::open(&path)?;
                let total = file.metadata()?.len();
                file.take(limit as u64).read_to_end(&mut bytes)?;
                let text = decode_utf8_prefix(&bytes);
                if text.trim() == "@AGENTS.md" && dir.join("AGENTS.md").is_file() {
                    continue;
                }
                if !loaded.insert(text.clone()) {
                    continue;
                }
                let note = if total > bytes.len() as u64 {
                    "\n[entry excerpt only; read full file on demand]"
                } else {
                    ""
                };
                let body = format!("<file path=\"{display_path}\">\n{text}{note}\n</file>");
                if body.len() > remaining {
                    continue;
                }
                remaining -= body.len();
                result.attachments.push(Attachment {
                    label: display_path,
                    content: UserContent::text(body),
                });
            }
        }
        // 首轮轻量工作区脉搏（纯文件系统 O(1) 读取，零子进程，严控 <= 1.2 KB）
        if remaining > 512
            && let Some(pulse) = build_workspace_pulse(workspace, result.last_git_head.as_deref())
            && pulse.len() <= remaining.min(1400)
        {
            result.attachments.push(Attachment {
                label: "ziagent.workspace_pulse".into(),
                content: UserContent::text(pulse),
            });
        }
        // 首轮跨会话记忆与活跃技能锚点：独立保底预算（不被大型 AGENTS.md 挤压），涵盖用户 HardRule、项目活跃记忆与可执行进化技能索引。
        if let Some(anchor) = build_memory_anchor(workspace)
            && anchor.len() <= 1800
        {
            result.attachments.push(Attachment {
                label: "ziagent.memory_anchor".into(),
                content: UserContent::text(anchor),
            });
        }
        Ok(result)
    }
}

pub(crate) fn build_workspace_pulse(workspace: &Path, git_branch: Option<&str>) -> Option<String> {
    let entries = std::fs::read_dir(workspace).ok()?;
    let mut visible = Vec::new();
    let mut stacks: Vec<&'static str> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(
            name.as_str(),
            ".git" | "target" | "node_modules" | "build" | ".dart_tool" | ".idea" | ".vscode"
        ) {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        match name.as_str() {
            "Cargo.toml" => stacks.push("Rust/Cargo"),
            "pubspec.yaml" => stacks.push("Flutter/Dart"),
            "package.json" => stacks.push("Node/JS"),
            "pyproject.toml" | "requirements.txt" => stacks.push("Python"),
            "go.mod" => stacks.push("Go"),
            "CMakeLists.txt" => stacks.push("C/C++"),
            _ => {}
        }
        visible.push(if is_dir { format!("{name}/") } else { name });
    }
    if visible.is_empty() && git_branch.is_none() {
        return None;
    }
    visible.sort();
    let total = visible.len();
    visible.truncate(24);
    if total > 24 {
        visible.push(format!("...(+{})", total - 24));
    }
    let mut lines = Vec::new();
    let now_ms = ziagent_core::now_ms();
    let local = crate::usage::local_parts_from_ms(now_ms);
    let utc_secs = (now_ms / 1000) as i64;
    let local_secs = crate::usage::days_from_civil(local.year, local.month, local.day)
        * 86_400
        + i64::from(local.hour) * 3600
        + i64::from(local.minute) * 60
        + i64::from(local.second);
    let off_mins = (local_secs - utc_secs + 30) / 60;
    let sign = if off_mins >= 0 { '+' } else { '-' };
    let abs_m = off_mins.unsigned_abs();
    lines.push(format!(
        "local_date: {} (UTC{sign}{:02}:{:02})",
        local.ymd(),
        abs_m / 60,
        abs_m % 60
    ));
    if let Some(branch) = git_branch {
        lines.push(format!("git_branch: {branch}"));
    }
    if !stacks.is_empty() {
        lines.push(format!("detected_stacks: {}", stacks.join(", ")));
    }
    if !visible.is_empty() {
        lines.push(format!("top_entries: {}", visible.join(", ")));
    }
    Some(format!(
        "<file path=\"ziagent://workspace-pulse\">\n{}\n</file>",
        lines.join("\n")
    ))
}

fn build_memory_anchor(workspace: &Path) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let now_secs = ziagent_core::now_ms() / 1000;
    let user_mem = if let Some(dir) = std::env::var_os("ZIAGENT_USER_MEMORY_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
    {
        Some(ziagent_memory::UserMemory::at(dir))
    } else {
        #[cfg(test)]
        {
            None
        }
        #[cfg(not(test))]
        {
            ziagent_memory::UserMemory::default_store().ok()
        }
    };
    if let Some(um) = user_mem
        && let Ok(list) = um.list()
    {
        for rec in list
            .into_iter()
            .filter(|r| !r.revoked && r.bucket == ziagent_memory::MemoryBucket::HardRule)
            .take(5)
        {
            let v: String = rec.value.chars().take(160).collect();
            lines.push(format!("- [user.hard_rule:{}] {}", rec.key, v));
        }
    }
    if let Ok(pm) = ziagent_memory::ProjectMemory::new(workspace)
        && let Ok(list) = pm.list()
    {
        let mut active: Vec<_> = list
            .into_iter()
            .filter(|r| r.status(now_secs) == "active")
            .collect();
        active.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        for rec in active.into_iter().take(4) {
            let v: String = rec.value.chars().take(160).collect();
            lines.push(format!("- [project:{}] {}", rec.key, v));
        }
    }
    let active_skills = crate::evolution::active_skills_index(workspace, None, 6);
    for (name, kind, desc) in active_skills {
        let short = name.strip_prefix("evolved-").unwrap_or(&name);
        if kind == "compiled_ptc_skill" {
            let ident: String = short
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            lines.push(format!("- [skill:{name}] (ptc: skills.{ident}) {desc}"));
        } else {
            lines.push(format!("- [skill:{name}] ({kind}) {desc}"));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "<file path=\"ziagent://memory-anchor\">\n{}\n</file>",
        lines.join("\n")
    ))
}

pub fn build_catalog_views(
    config: &ziagent_provider::ModelConfig,
) -> Result<(Vec<Value>, Vec<Value>), HarnessError> {
    let providers_view = if config.providers.is_empty() {
        if config.model.trim().is_empty() {
            Vec::new()
        } else {
            let (has_key, key_source, _) = config.provider_key_status("default");
            vec![serde_json::json!({
                "id": "default",
                "name": "default",
                "protocol": config.protocol,
                "base_url": config.base_url,
                "has_api_key": has_key,
                "api_key_source": key_source,
                "enabled": true,
            })]
        }
    } else {
        config
            .providers
            .iter()
            .map(|(pid, prov)| {
                let (has_key, key_source, _) = config.provider_key_status(pid);
                let name = prov
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(pid);
                serde_json::json!({
                    "id": pid,
                    "name": name,
                    "protocol": prov.protocol,
                    "base_url": prov.base_url,
                    "has_api_key": has_key,
                    "api_key_source": key_source,
                    "enabled": prov.enabled,
                })
            })
            .collect()
    };
    let catalog_view = config
        .resolved_models()
        .map_err(|e| HarnessError::Model(e.to_string()))?
        .iter()
        .map(|(id, c)| {
            let provider = config
                .models
                .get(id)
                .map(|e| e.provider.as_str())
                .unwrap_or("default");
            let display_name = c
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let shown_name = display_name.unwrap_or(&c.model);
            serde_json::json!({
                "id": id,
                "reference": format!("configured/{id}"),
                "name": shown_name,
                "display_name": display_name,
                "request_id": c.model,
                "provider": provider,
                "base_url": c.base_url,
                "context_window": c.context_window,
                "max_output_tokens": c.max_output_tokens,
                "image_input": c.image_input,
                "audio_input": c.audio_input,
                "video_input": c.video_input,
                "pdf_input": c.pdf_input,
                "reasoning": c.reasoning,
                "cache": c.cache,
                "protocol": c.protocol,
                "pricing": c.pricing,
            })
        })
        .collect();
    Ok((providers_view, catalog_view))
}

pub fn expand_config_with_probed_ids(expanded: &mut ziagent_provider::ModelConfig, anchor: Option<&str>, ids: &[String]) -> Result<(String, String), HarnessError> {
    let anchor_key = anchor.unwrap_or(&expanded.model).trim();
    let anchor_short = anchor_key.strip_prefix("configured/").unwrap_or(anchor_key);
    let (provider, base_url) = if expanded.models.is_empty() {
        let provider_id = expanded.providers.keys().next().cloned().unwrap_or_else(|| "default".to_owned());
        let base_url = expanded.providers.get(&provider_id).map(|p| p.base_url.clone()).unwrap_or_else(|| expanded.base_url.clone());
        expanded.providers.entry(provider_id.clone()).or_insert_with(|| {
            let mut prov = ziagent_provider::ProviderConfig::default();
            prov.base_url = base_url.clone();
            prov.protocol = expanded.protocol;
            prov
        });
        expanded.models.insert(expanded.model.clone(), ziagent_provider::ModelEntry {
            provider: provider_id.clone(), model: Some(expanded.model.clone()), display_name: None,
            context_window: expanded.context_window, max_output_tokens: expanded.max_output_tokens,
            image_input: expanded.image_input, audio_input: expanded.audio_input, video_input: expanded.video_input,
            pdf_input: expanded.pdf_input, reasoning: Some(expanded.reasoning.clone()),
            effort: expanded.effort.clone(), cache: expanded.cache.clone(), pricing: expanded.pricing.clone(),
        });
        (provider_id, base_url)
    } else {
        let provider = expanded.models.get(anchor_short).map(|e| e.provider.clone()).or_else(|| expanded.providers.keys().next().cloned())
            .ok_or_else(|| HarnessError::Model(format!("模型目录中找不到 {anchor_short}")))?;
        let base_url = expanded.providers.get(&provider).map(|p| p.base_url.clone()).unwrap_or_else(|| expanded.base_url.clone());
        (provider, base_url)
    };
    for id in ids {
        let trimmed = id.trim();
        if trimmed.is_empty() { continue; }
        expanded.models.entry(trimmed.to_owned()).or_insert_with(|| ziagent_provider::ModelEntry {
            provider: provider.clone(), model: Some(trimmed.to_owned()), reasoning: Some(Default::default()), ..Default::default()
        });
    }
    Ok((provider, base_url))
}


mod actions;
mod attachments;
mod config;
#[cfg(test)]
mod policy_tests;
mod projection;

pub(crate) use projection::project_tail_items;
pub use projection::{history_log, history_items};
