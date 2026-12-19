//! 纯异步 Agent 执行内核（单共享 Tokio 运行时）。
//!
//! 核心能力：
//! 1. **双循环调度**：内循环（模型流 + 工具批 + `steer`/`inform` 实时插入）+ 外循环（`follow_up`/`Queue` 自动接续）；
//! 2. **流式只读工具预派发**：SSE 收到完整 `Part::ToolCall` 且工具满足 `read_only && concurrency_safe` 时，
//!    无需等待整轮流结束，立即在 Tokio 并发执行；
//! 3. **`StopReason::Length` 截断守卫**：输出因长度截断时立即取消预派发任务并拒绝执行不完整工具调用；
//! 4. **无锁因果 DAG 并发调度**：读/不同文件写并发，同文件写串行，
//!    无界进程工具独占，编排工具（`ptc`）外层不持锁杜绝自死锁；
//! 5. **全事件驱动**：`wait_and_step().await` 直接等待 Tokio channel，彻底消除盲轮询与多余线程池。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::AbortHandle;
use ziagent_core::completion::message::turn_failure;
use ziagent_core::completion::{
    self, CompletionRequest, CompletionResponse, GenerationOptions, Message, Section, Usage,
};
use ziagent_core::conversation::{
    Aside, Author, CallRef, Entry, Halt, MessageId, ResultFacts, StopCause, TurnEnd,
};
use ziagent_core::effect::{
    Answered, Disposition, EffectId, EffectKind, ExecutionRef, ToolTiming,
};
use ziagent_core::error::{ErrorKind, ErrorReport};
use ziagent_core::message::{
    AssistantContent, AssistantMessage, CallId, Origin as MsgOrigin, StopReason, ToolCall,
    ToolResult as MessageToolResult,
};
use ziagent_core::now_ms;
use ziagent_core::serve::{DispatchContext, Reply, stream_truncated};
use ziagent_core::streaming::{Item, Relayed, StreamEvent};
use ziagent_core::tool::{
    ToolErrorKind, ToolExecutionError, ToolResult, ToolResultContext, Touches, YieldSignal,
    feedback,
};
use ziagent_memory::{Anchor, SessionError};

use crate::agent::{
    Agent, AgentId, AgentInbox, AgentSpec, Ancestor, CacheKey, ChoiceKind, Connection,
    ContextStale, Conversation, DeliveryMode, EffectParent, EmittedOverlays, ForkError, ForkedFrom,
    Incoming, LastCompletionIntegrity, LastUsage, LiveAgents, MaxOutputTokens, ModelChoice,
    ModelRefused, Models, Notice,
    Origin, ParentCacheKey, Partial, PromptSection, ReasoningSetting, RestartCount, SpawnRefused,
    Spawned, SpawnedBy, Stop, SystemPrompt, TurnOutcome, carried_reasoning, validate_new_agent_id,
};
use crate::concurrency::{
    BatchItem, DepWait, SignalOnDrop, is_readonly_shell_call, plan_batch_deps,
};
use crate::effects::{Effects, RuntimeInstance};
use crate::execution::{self, ResultStorage, RunPolicy, RunState, RunWorkProbe};
use crate::hooks::{
    GateContext, GateTarget, GateVerdict, HookRegistry, ModelRequest, PostToolBatchContext,
    PostToolTransformContext, PreToolTransformContext, PrepareAction, SettledEffect, StreamTiming,
    TurnStopContext, TurnStopVerdict,
};
use crate::retry::{RetryPolicy, Verdict};
use crate::session_log::{
    self, Interrupted, SessionIdentity, SessionLog, commit_results, flush_session,
    inspect_interrupted, mark_settled, mark_started, save_conversation,
};
use crate::store::{Entity, EntityStore, ForkRule};
use crate::tools::{
    FrozenOfferedTools, LoadedTools, ResultFilter, StatefulCall, StatefulReply, ToolHandler,
    ToolRegistry,
};

pub const PURPOSE: &str = "turn";
pub const NO_MODEL: &str = "No model is connected; pick one first.";

/// 宿主零延迟唤醒信号（任何流分片/工具完成/通知立即触发）。
#[derive(Clone, Default)]
pub struct Wake {
    cb: Option<Arc<dyn Fn() + Send + Sync>>,
    tx: Option<UnboundedSender<AsyncEvent>>,
}

impl Wake {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            cb: Some(Arc::new(f)),
            tx: None,
        }
    }

    pub(crate) fn with_channel(tx: UnboundedSender<AsyncEvent>) -> Self {
        Self {
            cb: None,
            tx: Some(tx),
        }
    }

    pub fn notify(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(AsyncEvent::TimerWake);
        }
        if let Some(f) = &self.cb {
            f();
        }
    }

    /// 仅唤醒宿主事件循环，不向 `async_tx` 额外注入结构性 `TimerWake`（用于已发送具体 `AsyncEvent` 的路径，避免击穿 80ms 纯流式快路径）。
    pub fn notify_host(&self) {
        if let Some(f) = &self.cb {
            f();
        }
    }
}

fn to_message_tool_result(call: &ToolCall, result: &ToolResult) -> MessageToolResult {
    MessageToolResult {
        call: call.id.clone(),
        name: call.function.name.clone(),
        content: result.output().as_content().to_vec(),
        is_error: result.is_error() || result.is_refused(),
    }
}

pub enum AsyncEvent {
    StreamOrigin {
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        origin: MsgOrigin,
    },
    StreamItem {
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        at: SystemTime,
        event: Option<StreamEvent>,
    },
    StreamUsage {
        effect_id: EffectId,
        usage: Usage,
    },
    ModelFinished {
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        answered_at: Instant,
    },
    ToolFinished {
        agent: Entity,
        turn_id: u64,
        call_id: CallId,
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        started_at: Instant,
        answered_at: Instant,
    },
    SideCallFinished {
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        answered_at: Instant,
    },
    ProgrammaticFinished {
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        started_at: Instant,
        answered_at: Instant,
    },
    BackoffElapsed {
        agent: Entity,
        turn_id: u64,
    },
    TimerWake,
}

struct PreDispatchedTool {
    effect_id: EffectId,
    created_at: Instant,
    started_at: Instant,
    abort: AbortHandle,
    settled: Option<(
        Result<Answered, ErrorReport>,
        Option<ToolResultContext>,
        Instant,
    )>,
}

pub struct ActiveToolSlot {
    pub call_ref: CallRef,
    pub call: ToolCall,
    pub effect_id: EffectId,
    pub footprint: Touches,
    pub created_at: Instant,
    pub started_at: Option<Instant>,
    pub started_ms: Option<u64>,
    pub abort: Option<AbortHandle>,
    pub execution: Option<ExecutionRef>,
    pub outcome: Option<Result<Answered, ErrorReport>>,
    pub facts: Option<ToolResultContext>,
    pub settled: bool,
    pub held_reason: Option<String>,
    pub(crate) done_signal: Option<SignalOnDrop>,
}

pub(crate) struct DeferredStatefulCall {
    pub call: ToolCall,
    pub effect_id: EffectId,
    pub model_effect_id: EffectId,
    pub call_ref: CallRef,
    pub created_at: Instant,
    pub execution: Option<ExecutionRef>,
    pub pending_deps: Vec<EffectId>,
    pub func: crate::tools::StatefulToolFn,
    pub done_signal: Option<SignalOnDrop>,
}

impl ActiveToolSlot {
    #[allow(clippy::too_many_arguments)]
    fn new(
        call_ref: CallRef,
        call: ToolCall,
        effect_id: EffectId,
        footprint: Touches,
        created_at: Instant,
        started_at: Instant,
        started_ms: u64,
        abort: Option<AbortHandle>,
        execution: Option<ExecutionRef>,
    ) -> Self {
        Self {
            call_ref,
            call,
            effect_id,
            footprint,
            created_at,
            started_at: Some(started_at),
            started_ms: Some(started_ms),
            abort,
            execution,
            outcome: None,
            facts: None,
            settled: false,
            held_reason: None,
            done_signal: None,
        }
    }
}

fn commit_tool_results_with_facts(
    conv: &mut ziagent_core::conversation::Conversation,
    msg_results: Vec<ziagent_core::message::ToolResult>,
    facts_pairs: Vec<(CallId, ToolResultContext)>,
) {
    let msg = Message::tool_results(msg_results);
    let facts_map = ResultFacts::from_iter(facts_pairs);
    let entry = if facts_map.is_empty() {
        Entry::from(msg)
    } else {
        Entry::from(msg).with_facts(facts_map)
    };
    commit_results(conv, entry);
}

pub struct ActiveTurnState {
    pub turn_id: u64,
    pub index: u64,
    pub start: MessageId,
    pub reply_effect: Option<EffectId>,
    pub partial: Partial,
    pub model_effect: Option<EffectId>,
    pub model_connection: Option<Connection>,
    pub(crate) model_origin: Option<MsgOrigin>,
    pub model_abort: Option<AbortHandle>,
    pub model_created_at: Option<Instant>,
    pub model_started_ms: Option<u64>,
    pub model_execution: Option<ExecutionRef>,
    pub stream_timing: Option<StreamTiming>,
    pub first_item_ms: Option<u64>,
    pub retries: u32,
    pub backoff_until: Option<Instant>,
    pub backoff_abort: Option<AbortHandle>,
    pub waiting_for_network: Option<String>,
    pub held_model_request: Option<ModelRequest>,
    pub held_reason: Option<String>,
    pub queued_slot_order: Option<u64>,
    pub reported_usage: Option<Usage>,
    pre_dispatched: HashMap<CallId, PreDispatchedTool>,
    pub tool_slots: Vec<ActiveToolSlot>,
    pub(crate) deferred_stateful: Vec<DeferredStatefulCall>,
    pub pre_dispatch_enabled: bool,
    pub(crate) dispatching_tool_batch: bool,
    pub(crate) yield_signal: YieldSignal,
    pub(crate) commentary_continues: u8,
    pub(crate) stop_continuation_count: u32,
    pub(crate) stop_no_tool_streak: u32,
    pub(crate) tools_called_in_turn: u32,
}

impl ActiveTurnState {
    fn new(turn_id: u64, index: u64, start: MessageId) -> Self {
        Self {
            turn_id,
            index,
            start,
            reply_effect: None,
            partial: Partial::default(),
            model_effect: None,
            model_connection: None,
            model_origin: None,
            model_abort: None,
            model_created_at: None,
            model_started_ms: None,
            model_execution: None,
            stream_timing: None,
            first_item_ms: None,
            retries: 0,
            backoff_until: None,
            backoff_abort: None,
            waiting_for_network: None,
            held_model_request: None,
            held_reason: None,
            queued_slot_order: None,
            reported_usage: None,
            pre_dispatched: HashMap::new(),
            tool_slots: Vec::new(),
            deferred_stateful: Vec::new(),
            pre_dispatch_enabled: true,
            dispatching_tool_batch: false,
            yield_signal: YieldSignal::new(),
            commentary_continues: 0,
            stop_continuation_count: 0,
            stop_no_tool_streak: 0,
            tools_called_in_turn: 0,
        }
    }

    pub fn abort_pre_dispatched(&mut self) {
        for (_, pre) in self.pre_dispatched.drain() {
            pre.abort.abort();
        }
    }

    pub fn cancel_tasks(&mut self) {
        if let Some(a) = self.model_abort.take() {
            a.abort();
        }
        if let Some(a) = self.backoff_abort.take() {
            a.abort();
        }
        self.abort_pre_dispatched();
        self.deferred_stateful.clear();
        for slot in &mut self.tool_slots {
            slot.done_signal = None;
            if let Some(a) = slot.abort.take() {
                a.abort();
            }
        }
    }

    pub fn is_pre_dispatched(&self, id: &CallId) -> bool {
        self.pre_dispatched.contains_key(id)
    }

    pub(crate) fn has_pre_dispatched(&self) -> bool {
        !self.pre_dispatched.is_empty()
    }

    /// 收集当前轮次所有正在执行或排队中的工具调用（含 `tool_slots`、预派发 `pre_dispatched`、`deferred_stateful` 及流式解析中调用）。
    pub fn active_calls(&self) -> Vec<ToolCall> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for slot in &self.tool_slots {
            if !slot.settled && seen.insert(slot.call.id.clone()) {
                out.push(slot.call.clone());
            }
        }
        for ds in &self.deferred_stateful {
            if seen.insert(ds.call.id.clone()) {
                out.push(ds.call.clone());
            }
        }
        for pc in &self.partial.calls {
            let call = pc.shown();
            let pre_settled = self
                .pre_dispatched
                .get(&call.id)
                .is_some_and(|p| p.settled.is_some());
            if !pre_settled && seen.insert(call.id.clone()) {
                out.push(call);
            }
        }
        out
    }
}

pub struct SideCallSlot {
    pub agent: Entity,
    pub effect_id: EffectId,
    pub purpose: String,
    pub non_blocking: bool,
    pub connection: Connection,
    pub execution: Option<ExecutionRef>,
    pub created_at: Instant,
    pub started_ms: u64,
    pub abort: Option<AbortHandle>,
    pub outcome: Option<Result<Answered, ErrorReport>>,
    pub settled: bool,
}

pub struct ProgrammaticSlot {
    pub agent: Entity,
    pub parent_effect: Option<EffectId>,
    pub effect_id: EffectId,
    pub call: ToolCall,
    pub footprint: Touches,
    pub execution: Option<ExecutionRef>,
    pub created_at: Instant,
    pub started_at: Instant,
    pub started_ms: u64,
    pub abort: Option<AbortHandle>,
    pub outcome: Option<Result<Answered, ErrorReport>>,
    pub facts: Option<ToolResultContext>,
    pub settled: bool,
}

/// ZiAgent 唯一纯异步运行时（完全 `Send`）。
pub struct Runtime {
    pub store: EntityStore,
    pub tools: ToolRegistry,
    pub hooks: HookRegistry,
    pub effects: Effects,
    pub retry_policy: RetryPolicy,
    pub work_probe: RunWorkProbe,
    pub prompt_sections: Vec<PromptSection>,
    pub turns: HashMap<Entity, ActiveTurnState>,
    pub side_calls: HashMap<EffectId, SideCallSlot>,
    pub programmatic: HashMap<EffectId, ProgrammaticSlot>,
    /// 按父 `ptc` 调用统计已结算子调用次数：前 16 次始终落盘 artifact，300+ 大批量跳过小结果磁盘风暴。
    pub(crate) programmatic_sub_counts: HashMap<EffectId, u32>,
    pub(crate) accounting: execution::Accounting,
    pub notices: Vec<Notice>,
    pub last_outcomes: HashMap<Entity, TurnOutcome>,
    pub tool_events: crate::tool_events::ToolEventBus,
    pub wake: Wake,
    /// `TurnStop` 钩子连续续推硬上限（默认 5，防死循环烧穿 Token）。
    pub max_stop_continuations: u32,
    pub(crate) pending_hook_overlays: HashMap<Entity, Vec<Section>>,
    next_turn_id: u64,
    next_slot_order: u64,
    max_inflight_models: usize,
    first_token_epoch: u64,
    visible_epoch: u64,
    pub(crate) needs_maintenance: bool,
    last_maintenance_at: Instant,
    async_tx: UnboundedSender<AsyncEvent>,
    async_rx: UnboundedReceiver<AsyncEvent>,
    tokio_handle: Option<tokio::runtime::Handle>,
    reconciled: bool,
    exiting: bool,
}

fn default_max_inflight_models() -> usize {
    std::env::var("ZIAGENT_MAX_INFLIGHT_MODELS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(16, |n| n.clamp(1, 64))
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    pub fn new() -> Self {
        let (async_tx, async_rx) = mpsc::unbounded_channel();
        let mut store = EntityStore::new();
        store.insert_resource(LiveAgents::default());
        store.insert_resource(RuntimeInstance::default());
        store.insert_resource(ResultStorage::default());
        store.insert_resource(Models::default());
        let mut saved_keys = crate::store::SavedKeys::default();
        let _ = saved_keys.add(
            "ziagent_runtime::session_log::SessionIdentity",
            session_log::IDENTITY_KEY,
        );
        let _ = saved_keys.add("ziagent_runtime::execution::RunState", "ziagent.run");
        let _ = saved_keys.add("ziagent_runtime::execution::RunPolicy", "ziagent.run_policy");
        let _ = saved_keys.add("ziagent_runtime::agent::ModelChoice", "ziagent::model");
        store.insert_resource(saved_keys);

        // 注册核心持久化组件（键名 100% 兼容 ziagent-session/4）
        store.register_saved_resource::<SessionIdentity>(session_log::IDENTITY_KEY);
        store.alias_saved_key(
            session_log::IDENTITY_KEY,
            "ziagent_runtime::session_log::SessionIdentity",
        );
        store.register_saved_component::<CacheKey>(
            "ziagent_runtime::agent::CacheKey",
            ForkRule::Copy,
        );
        store.register_saved_component::<ParentCacheKey>(
            "ziagent_runtime::agent::ParentCacheKey",
            ForkRule::Copy,
        );
        store.register_saved_component_reset::<LastUsage>("ziagent_runtime::agent::LastUsage");
        store.register_saved_component::<ContextStale>(
            "ziagent_runtime::agent::ContextStale",
            ForkRule::Copy,
        );
        store.register_saved_component::<SystemPrompt>(
            "ziagent_runtime::agent::SystemPrompt",
            ForkRule::Copy,
        );
        store.register_saved_component::<ModelChoice>("ziagent::model", ForkRule::Copy);
        store.register_saved_component::<ReasoningSetting>(
            "ziagent_runtime::model::ReasoningSetting",
            ForkRule::Copy,
        );
        store.register_saved_component::<MaxOutputTokens>(
            "ziagent_runtime::model::MaxOutputTokens",
            ForkRule::Copy,
        );
        store.register_saved_component::<ForkedFrom>(
            "ziagent_runtime::fork::ForkedFrom",
            ForkRule::Copy,
        );
        store.register_saved_component::<LoadedTools>(
            "ziagent_runtime::tools::LoadedTools",
            ForkRule::Copy,
        );
        store.register_saved_component::<FrozenOfferedTools>(
            "ziagent_runtime::tools::FrozenOfferedTools",
            ForkRule::Copy,
        );
        store.register_saved_component::<EmittedOverlays>(
            "ziagent_runtime::agent::EmittedOverlays",
            ForkRule::Copy,
        );
        store.register_saved_component::<RestartCount>(
            "ziagent_runtime::agent::RestartCount",
            ForkRule::Never,
        );
        store.register_saved_component::<LastCompletionIntegrity>(
            "ziagent_runtime::agent::LastCompletionIntegrity",
            ForkRule::Never,
        );
        store.register_saved_component::<RunState>("ziagent.run", ForkRule::Never);
        store.alias_saved_key("ziagent.run", "ziagent_runtime::execution::RunState");
        store.register_saved_component::<RunPolicy>("ziagent.run_policy", ForkRule::Copy);
        store.alias_saved_key("ziagent.run_policy", "ziagent_runtime::execution::RunPolicy");

        Self {
            store,
            tools: ToolRegistry::new(),
            hooks: HookRegistry::default(),
            effects: Effects::default(),
            retry_policy: RetryPolicy::default(),
            work_probe: RunWorkProbe::default(),
            prompt_sections: Vec::new(),
            turns: HashMap::new(),
            side_calls: HashMap::new(),
            programmatic: HashMap::new(),
            programmatic_sub_counts: HashMap::new(),
            accounting: execution::Accounting::default(),
            notices: Vec::new(),
            last_outcomes: HashMap::new(),
            tool_events: crate::tool_events::ToolEventBus::new(),
            wake: Wake::with_channel(async_tx.clone()),
            max_stop_continuations: 5,
            pending_hook_overlays: HashMap::new(),
            next_turn_id: 0,
            next_slot_order: 0,
            max_inflight_models: default_max_inflight_models(),
            first_token_epoch: 0,
            visible_epoch: 0,
            needs_maintenance: true,
            last_maintenance_at: Instant::now() - Duration::from_secs(1),
            async_tx,
            async_rx,
            tokio_handle: tokio::runtime::Handle::try_current().ok(),
            reconciled: false,
            exiting: false,
        }
    }

    pub fn set_tokio_handle(&mut self, handle: tokio::runtime::Handle) {
        self.tokio_handle = Some(handle);
    }

    pub fn first_token_epoch(&self) -> u64 {
        self.first_token_epoch
    }

    pub fn visible_epoch(&self) -> u64 {
        self.visible_epoch
    }

    pub fn offload_cold_payloads(&mut self, agent: Entity, keep_recent_turns: usize) -> usize {
        let freed =
            crate::cold_offload::offload_cold_conversation(&mut self.store, agent, keep_recent_turns);
        // 空闲收缩（harness shrink_idle_caches）经此终端调用点连带全量修剪：清掉已不
        // 在任何活会话历史中的索引条目（实体已销毁或消息已因压缩/回退离开历史），
        // 不只处理目标 agent。本函数亦在会话恢复时调用，同样受益于孤儿条目回收。
        crate::cold_offload::prune_stale_for_live_agents(&mut self.store);
        freed
    }

    fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.tokio_handle
            .clone()
            .unwrap_or_else(tokio::runtime::Handle::current)
    }

    pub fn set_max_inflight_models(&mut self, limit: usize) {
        self.max_inflight_models = limit.clamp(1, 64);
        self.needs_maintenance = true;
    }

    pub fn max_inflight_models(&self) -> usize {
        self.max_inflight_models
    }

    pub fn inflight_model_calls(&self) -> usize {
        let turn_models = self
            .turns
            .values()
            .filter(|t| t.model_abort.is_some())
            .count();
        let side_models = self.side_calls.values().filter(|s| !s.settled).count();
        turn_models + side_models
    }

    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake.cb = Some(Arc::new(wake));
    }

    /// 调度一次延迟 Tokio 唤醒，到期同时通知 `async_rx` 与宿主 `Wake`。
    pub fn schedule_wake(&self, delay: Duration) -> AbortHandle {
        let tx = self.async_tx.clone();
        let wake = self.wake.clone();
        self.tokio_handle()
            .spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = tx.send(AsyncEvent::TimerWake);
                wake.notify_host();
            })
            .abort_handle()
    }

    pub fn set_models(&mut self, connector: ziagent_core::catalog::Connector) {
        self.store.insert_resource(Models(connector));
    }

    pub fn set_work_probe(
        &mut self,
        probe: impl Fn(&Runtime, Entity) -> bool + Send + Sync + 'static,
    ) {
        self.work_probe = RunWorkProbe(Arc::new(probe));
    }

    pub fn add_prompt_section(&mut self, section: PromptSection) {
        self.prompt_sections.push(section);
    }

    /// 重置已发出的 `<system-reminder>` 状态记录（用于上下文压缩或回溯后，使仍然生效的动态策略重新提醒一次）。
    pub fn clear_emitted_overlays(&mut self, agent: Entity) {
        self.store.remove::<EmittedOverlays>(agent);
    }

    pub fn set_prompt_section(&mut self, section: PromptSection) {
        if let Some(existing) = self
            .prompt_sections
            .iter()
            .find(|s| s.tag == section.tag && s.agent == section.agent)
            && *existing == section
        {
            return;
        }
        self.prompt_sections
            .retain(|s| !(s.tag == section.tag && s.agent == section.agent));
        self.prompt_sections.push(section);
    }

    pub fn remove_prompt_section(&mut self, tag: &str, agent: Option<Entity>) {
        self.prompt_sections
            .retain(|s| !(s.tag == tag && s.agent == agent));
    }

    pub fn has_prompt_section(&self, tag: &str, agent: Option<Entity>) -> bool {
        self.prompt_sections
            .iter()
            .any(|s| s.tag == tag && s.agent == agent)
    }

    /// 追加一次性动态尾部 `<system-reminder>` 上下文（下一次模型请求发送前自动消费，绝不破坏静态前缀 KV Cache）。
    pub fn push_hook_overlay(
        &mut self,
        agent: Entity,
        tag: impl Into<String>,
        text: impl Into<String>,
    ) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        let list = self.pending_hook_overlays.entry(agent).or_default();
        if list.len() < 16 {
            list.push(Section::new(tag, text));
        }
    }

    /// 归档并销毁指定 Agent（同步清理提示词段、在途状态并写入 retired 标记）。
    pub fn retire_agent(&mut self, entity: Entity) {
        if let Some(mut turn) = self.turns.remove(&entity) {
            turn.cancel_tasks();
        }
        self.prompt_sections.retain(|s| s.agent != Some(entity));
        self.pending_hook_overlays.remove(&entity);
        self.last_outcomes.remove(&entity);
        session_log::retire_agent(&mut self.store, entity);
    }

    pub fn live_agents(&self) -> &[Entity] {
        &self.store.resource::<LiveAgents>().0
    }

    pub fn is_agent_busy(&self, agent: Entity) -> bool {
        if self.turns.contains_key(&agent) {
            return true;
        }
        if self
            .store
            .get::<AgentInbox>(agent)
            .is_some_and(AgentInbox::has_pending)
        {
            return true;
        }
        self.side_calls
            .values()
            .any(|s| s.agent == agent && !s.settled && !s.non_blocking)
            || self.programmatic.values().any(|p| p.agent == agent && !p.settled)
    }

    pub fn has_pending_async_work(&self) -> bool {
        !self.turns.is_empty()
            || self.side_calls.values().any(|s| !s.settled)
            || self.programmatic.values().any(|p| !p.settled)
    }

    pub fn partial_for(&self, agent: Entity) -> Option<&Partial> {
        self.turns.get(&agent).map(|t| &t.partial)
    }

    pub fn active_tools_for(&self, agent: Entity) -> Vec<&ActiveToolSlot> {
        self.turns
            .get(&agent)
            .map(|t| t.tool_slots.iter().collect())
            .unwrap_or_default()
    }

    pub fn current_turn_index(&self, agent: Entity) -> Option<u64> {
        self.turns.get(&agent).map(|t| t.index).or_else(|| {
            self.store
                .get::<Conversation>(agent)
                .and_then(|c| c.turns().next_back().map(|(_, rec)| rec.index))
        })
    }

    fn dispatch_context(
        &self,
        agent: Entity,
        purpose: &'static str,
        parent: Option<EffectId>,
        execution: Option<ExecutionRef>,
    ) -> DispatchContext {
        DispatchContext {
            scope: self
                .store
                .get::<AgentId>(agent)
                .map(|id| Arc::<str>::from(id.0.as_str())),
            purpose: Some(purpose.into()),
            parent,
            execution,
        }
    }

    /// 非阻塞推进一步：仅当本轮仅收到纯流式分片、无状态工具/程序化调用在途且距上次维护不足 80ms 时走快路径。
    pub fn step(&mut self) -> Result<(), SessionError> {
        self.step_with(0, false)
    }

    fn step_with(&mut self, extra_drained: usize, extra_structural: bool) -> Result<(), SessionError> {
        if !self.reconciled {
            self.finish_startup()?;
            self.needs_maintenance = true;
        }
        let (d, s) = self.drain_ready_events();
        let drained = d + extra_drained;
        let structural = s || extra_structural;
        let pure_stream_delta = drained > 0
            && !structural
            && self.programmatic.is_empty()
            && self.turns.values().all(|t| t.tool_slots.is_empty());
        let due = !pure_stream_delta
            || self.needs_maintenance
            || self.last_maintenance_at.elapsed() >= Duration::from_millis(80);
        if !due {
            return Ok(());
        }
        self.needs_maintenance = false;
        self.last_maintenance_at = Instant::now();
        if self.notices.len() > 256 {
            let excess = self.notices.len() - 256;
            self.notices.drain(..excess);
        }

        self.run_pre_tick_hooks();
        let timed_out = execution::check_timeouts(self);
        for root in timed_out {
            self.stop_agent(
                root,
                StopCause::Plugin {
                    by: "ziagent.run".into(),
                    why: "Run 时限已到".into(),
                },
                true,
            );
        }
        self.maybe_soft_yield_steered_turns();
        let idle_with_mail: Vec<Entity> = self
            .live_agents()
            .iter()
            .copied()
            .filter(|&a| !self.turns.contains_key(&a))
            .filter(|&a| {
                self.store
                    .get::<AgentInbox>(a)
                    .is_some_and(AgentInbox::has_pending)
            })
            .collect();
        for agent in idle_with_mail {
            self.try_start_turn_from_inbox(agent);
        }
        let held_agents: Vec<Entity> = self
            .turns
            .iter()
            .filter(|(_, t)| t.held_model_request.is_some())
            .map(|(&a, _)| a)
            .collect();
        for agent in held_agents {
            self.retry_held_model_request(agent);
        }

        let mut slot_queued: Vec<(u64, Entity, u64)> = self
            .turns
            .iter()
            .filter_map(|(&a, t)| t.queued_slot_order.map(|order| (order, a, t.turn_id)))
            .collect();
        if !slot_queued.is_empty() {
            slot_queued.sort_by_key(|(order, ..)| *order);
            for (_, agent, turn_id) in slot_queued {
                if self.inflight_model_calls() >= self.max_inflight_models {
                    break;
                }
                if let Some(turn) = self.turns.get_mut(&agent)
                    && turn.turn_id == turn_id
                {
                    turn.queued_slot_order = None;
                    turn.held_reason = None;
                    self.launch_model_step(agent, turn_id);
                }
            }
        }

        self.finish_idle_runs();

        // 成组按需落盘：仅当存在脏组件/脏资源/新实体/未保存对话变更时才触盘，零无谓 fsync 阻塞异步 tick。
        let has_dirty = !self.store.dirty_components.is_empty()
            || !self.store.removed_components.is_empty()
            || !self.store.dirty_resources.is_empty()
            || !self.store.newly_spawned.is_empty()
            || self.live_agents().iter().any(|&a| {
                self.store
                    .get::<Conversation>(a)
                    .is_some_and(|c| !c.unsaved().is_empty())
            });
        if has_dirty {
            flush_session(&mut self.store)?;
        }
        Ok(())
    }

    fn finish_idle_runs(&mut self) {
        let running_roots: Vec<Entity> = self
            .store
            .entities_with::<RunState>()
            .into_iter()
            .filter(|&e| {
                self.store
                    .get::<RunState>(e)
                    .is_some_and(|r| r.0.status == execution::RunStatus::Running)
            })
            .collect();
        for root in running_roots {
            let probe = self.work_probe.0.clone();
            if !probe(self, root) {
                execution::finish(self, root);
            }
        }
    }

    /// 纯事件驱动等待下一个异步事件并推进一次（供 `ziagent-server` `tokio::select!` 零轮询使用）。
    pub async fn wait_and_step(&mut self) -> Result<(), SessionError> {
        let has_ready_mail = self.live_agents().iter().any(|&a| {
            !self.turns.contains_key(&a)
                && self
                    .store
                    .get::<AgentInbox>(a)
                    .is_some_and(AgentInbox::has_pending)
        });
        if has_ready_mail || !self.reconciled || self.needs_maintenance {
            self.step()?;
            return Ok(());
        }
        let (extra_drained, extra_structural) = match self.async_rx.recv().await {
            Some(ev) => (1, self.handle_async_event(ev)),
            None => (0, false),
        };
        if extra_structural {
            self.needs_maintenance = true;
        }
        self.step_with(extra_drained, extra_structural)
    }

    /// 彻底关闭 Runtime：取消所有在途任务、触发 `on_shutdown` 钩子并刷盘 JSONL。
    pub fn shutdown(&mut self) -> Result<(), SessionError> {
        self.shutdown_with_cause(StopCause::Exit("shutdown".into()))
    }

    /// 进程更新/服务重启关闭：保留 `StopCause::Restarted` 标记以便重开后自动续接未完成回合。
    pub fn shutdown_for_restart(&mut self) -> Result<(), SessionError> {
        self.shutdown_with_cause(StopCause::Restarted)
    }

    fn shutdown_with_cause(&mut self, cause: StopCause) -> Result<(), SessionError> {
        self.exiting = true;
        let agents: Vec<Entity> = self.turns.keys().copied().collect();
        for agent in agents {
            self.stop_single_agent(agent, cause.clone(), true);
        }
        for (_, mut side) in self.side_calls.drain() {
            if let Some(a) = side.abort.take() {
                a.abort();
            }
        }
        for (_, mut prog) in self.programmatic.drain() {
            if let Some(a) = prog.abort.take() {
                a.abort();
            }
        }
        let hooks = std::mem::take(&mut self.hooks.on_shutdown);
        for hook in &hooks {
            hook(self);
        }
        self.hooks.on_shutdown = hooks;
        self.finish_idle_runs();
        flush_session(&mut self.store)?;
        Ok(())
    }

    fn drain_ready_events(&mut self) -> (usize, bool) {
        let mut structural = false;
        let mut drained = 0usize;
        while drained < 512 {
            let Ok(ev) = self.async_rx.try_recv() else {
                break;
            };
            drained += 1;
            if self.handle_async_event(ev) {
                structural = true;
            }
        }
        if drained == 512 {
            self.wake.notify();
        }
        (drained, structural)
    }

    fn run_pre_tick_hooks(&mut self) {
        let hooks = std::mem::take(&mut self.hooks.pre_tick);
        for hook in &hooks {
            hook(self);
        }
        self.hooks.pre_tick = hooks;
    }

    fn gate_tool_call(
        &mut self,
        agent: Entity,
        effect_id: EffectId,
        call: &ToolCall,
        footprint: &Touches,
        is_programmatic: bool,
    ) -> GateVerdict {
        self.run_gate_hooks(&GateContext {
            agent,
            effect_id,
            target: GateTarget::ToolCall {
                call,
                footprint,
                is_programmatic,
            },
        })
    }

    fn run_gate_hooks(&mut self, ctx: &GateContext<'_>) -> GateVerdict {
        let hooks = std::mem::take(&mut self.hooks.gate_effect);
        let mut verdict = GateVerdict::Allow;
        for hook in &hooks {
            match hook(self, ctx) {
                GateVerdict::Allow => {}
                other => {
                    verdict = other;
                    break;
                }
            }
        }
        self.hooks.gate_effect = hooks;
        verdict
    }

    pub(crate) fn drain_steer_and_reset_yield(&mut self, agent: Entity) {
        let steer_msgs = self
            .store
            .get_mut_untracked::<AgentInbox>(agent)
            .map(AgentInbox::drain_steer_and_inform)
            .unwrap_or_default();
        if !steer_msgs.is_empty() {
            self.commit_incoming_messages(agent, steer_msgs);
        }
        if let Some(turn) = self.turns.get_mut(&agent) {
            turn.yield_signal = YieldSignal::new();
        }
    }

    fn run_review_hooks(&mut self, settled: &SettledEffect<'_>) {
        let hooks = std::mem::take(&mut self.hooks.review_outcome);
        for hook in &hooks {
            hook(self, settled);
        }
        self.hooks.review_outcome = hooks;
    }

    pub(super) fn run_pre_tool_transform_hooks(
        &mut self,
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        is_programmatic: bool,
        call: &mut ToolCall,
    ) -> Vec<String> {
        if self.hooks.pre_tool_transform.is_empty() {
            return Vec::new();
        }
        let hooks = std::mem::take(&mut self.hooks.pre_tool_transform);
        let mut notes = Vec::new();
        for hook in &hooks {
            let mut ctx = PreToolTransformContext {
                agent,
                turn_id,
                effect_id,
                is_programmatic,
                call,
                additional_context: &mut notes,
            };
            hook(self, &mut ctx);
        }
        self.hooks.pre_tool_transform = hooks;
        notes
    }

    pub(super) fn run_post_tool_transform_hooks(
        &mut self,
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        is_programmatic: bool,
        call: &ToolCall,
        outcome: &mut Result<Answered, ErrorReport>,
    ) -> Vec<String> {
        if self.hooks.post_tool_transform.is_empty() {
            return Vec::new();
        }
        let hooks = std::mem::take(&mut self.hooks.post_tool_transform);
        let mut notes = Vec::new();
        for hook in &hooks {
            let mut ctx = PostToolTransformContext {
                agent,
                turn_id,
                effect_id,
                is_programmatic,
                call,
                outcome,
                additional_context: &mut notes,
            };
            hook(self, &mut ctx);
        }
        self.hooks.post_tool_transform = hooks;
        notes
    }

    pub(super) fn run_post_tool_batch_hooks(&mut self, ctx: &PostToolBatchContext<'_>) {
        if self.hooks.post_tool_batch.is_empty() {
            return;
        }
        let hooks = std::mem::take(&mut self.hooks.post_tool_batch);
        for hook in &hooks {
            hook(self, ctx);
        }
        self.hooks.post_tool_batch = hooks;
    }

    pub(super) fn run_turn_stop_hooks(&mut self, ctx: &TurnStopContext<'_>) -> TurnStopVerdict {
        if self.hooks.turn_stop.is_empty() {
            return TurnStopVerdict::Allow;
        }
        let hooks = std::mem::take(&mut self.hooks.turn_stop);
        let mut verdict = TurnStopVerdict::Allow;
        for hook in &hooks {
            match hook(self, ctx) {
                TurnStopVerdict::Allow => {}
                other => {
                    verdict = other;
                    break;
                }
            }
        }
        self.hooks.turn_stop = hooks;
        verdict
    }

}

mod lifecycle;
mod model_dispatch;
mod tools_settle;

use model_dispatch::collect_reply_simple;
