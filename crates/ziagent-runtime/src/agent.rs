//! Agent 核心领域模型、模型连接、收件箱、派生与分叉。

use std::collections::{HashSet, VecDeque};
use std::ops::{Deref, DerefMut};
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ziagent_core::catalog::{Connector, ModelSpec};
use ziagent_core::completion::{AssistantContent, Reasoning, Usage};
use ziagent_core::conversation::{
    self, Author, AuthorKind, MessageId, StopCause, short_id,
};
use ziagent_core::effect::EffectId;
use ziagent_core::message::{CallId, LocalCallId, ToolCall, ToolFunction, ToolName, UserContent};
use ziagent_core::streaming::{Part, PartKind, StreamEvent, parse_partial_arguments};
use ziagent_memory::{Anchor, SessionError, check_new_log_name, same_log_name};

use crate::effects::Handler;
use crate::store::{Entity, EntityStore};

/// 存活 Agent 标记组件。
#[derive(Clone, Copy, Debug, Default)]
pub struct Agent;

/// Agent 稳定唯一标识（与 JSONL 日志文件名对应）。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentId(pub String);

impl Default for AgentId {
    fn default() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }
}

impl From<AgentId> for String {
    fn from(id: AgentId) -> Self {
        id.0
    }
}

impl AgentId {
    pub fn short(&self) -> &str {
        short_id(&self.0)
    }

    pub fn find_in<'a>(
        &self,
        agents: impl IntoIterator<Item = (Entity, &'a Self)>,
    ) -> Option<Entity> {
        agents
            .into_iter()
            .find_map(|(agent, id)| (id == self).then_some(agent))
    }
}

/// 缓存分组键（父子 Agent 默认共享同一缓存前缀键）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CacheKey(pub String);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ParentCacheKey(pub String);

impl CacheKey {
    pub fn of<'a>(key: Option<&'a Self>, id: &'a AgentId) -> &'a str {
        match key {
            Some(Self(key)) if !key.is_empty() => key,
            _ => &id.0,
        }
    }
}

/// 父子关系组件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpawnedBy(pub Entity);

impl SpawnedBy {
    pub fn new(parent: Entity) -> Self {
        Self(parent)
    }

    pub fn parent(&self) -> Entity {
        self.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Spawned(pub Vec<Entity>);

impl Spawned {
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.0.iter().copied()
    }
}

/// 辅助遍历存活 Agent 集合与子树。
#[derive(Default, Debug)]
pub struct LiveAgents(pub Vec<Entity>);

impl LiveAgents {
    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.0.iter().copied()
    }

    pub fn roots<'w>(&'w self, store: &'w EntityStore) -> impl Iterator<Item = Entity> + 'w {
        self.0
            .iter()
            .copied()
            .filter(|&agent| store.get::<SpawnedBy>(agent).is_none())
    }

    pub fn subtree_any(store: &EntityStore, root: Entity, mut f: impl FnMut(Entity) -> bool) -> bool {
        let mut stack = Vec::with_capacity(8);
        stack.push(root);
        while let Some(agent) = stack.pop() {
            if f(agent) {
                return true;
            }
            if let Some(children) = store.get::<Spawned>(agent) {
                stack.extend(children.iter());
            }
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EffectParent(pub EffectId);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Conversation(pub conversation::Conversation);

impl Deref for Conversation {
    type Target = conversation::Conversation;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Conversation {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<conversation::Conversation> for Conversation {
    fn from(conversation: conversation::Conversation) -> Self {
        Self(conversation)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LastUsage(pub Option<Anchor>);

impl LastUsage {
    pub fn usage(&self) -> Option<&Usage> {
        self.0.as_ref().map(|anchor| &anchor.usage)
    }

    pub fn context(&self) -> Option<u64> {
        self.usage()?.context_tokens()
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct ContextStale {
    #[serde(default)]
    pub estimate: Option<ContextEstimate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextEstimate {
    pub tokens: u64,
    pub through: MessageId,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(from = "Option<String>", into = "Option<String>")]
pub struct SystemPrompt(pub String);

impl From<SystemPrompt> for Option<String> {
    fn from(prompt: SystemPrompt) -> Self {
        (!prompt.0.is_empty()).then_some(prompt.0)
    }
}

impl From<Option<String>> for SystemPrompt {
    fn from(prompt: Option<String>) -> Self {
        Self(prompt.unwrap_or_default())
    }
}

/// 已向模型发出过的动态 `<system-reminder>` 状态快照（仅在状态变化时追加增量提醒，零重复尾部 overlay 消耗）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmittedOverlays(pub BTreeMap<String, String>);

/// 进程异常中断恢复计数（防止无限崩溃重入循环，上限 `RESTART_LIMIT = 5`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartCount(pub u8);

/// 最近一次模型响应的中断完整性标记（`interrupted_partial`/`interrupted_with_calls`）：
/// 正常完成时清除，供 Harness 投影把「已中断保留的部分回复」与「已完成」区分展示。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCompletionIntegrity(pub String);

/// 运行期前缀缓存稳定性与质量遥测（供 Harness 投影质量指标与低并发提醒）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeTelemetry {
    pub last_static_hash: Option<u64>,
    pub last_history_hashes: Vec<u64>,
    /// 进程内 `Arc<Message>` 指针快照（跳过持久化），O(1) 跳过未变更历史消息的重复序列化。
    #[serde(skip)]
    pub last_history_ptrs: Vec<usize>,
    pub cache_break_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_cache_break_reason: Option<String>,
    pub consecutive_single_tool_steps: u32,
    /// 最近 6 轮非编排工具批次的调用数滑窗（用于识别 `1, 2, 1, 1` 低并发模式）。
    #[serde(default)]
    pub recent_batch_sizes: Vec<u8>,
    /// 最近 6 个 `ptc` 脚本内部真实子调用数滑窗（1–10 视为把 ptc 当普通工具用的小批量包装）。
    #[serde(default)]
    pub recent_ptc_subcalls: Vec<u8>,
    /// 累计经 `ptc` 编排执行的子调用总数（真实工作量，含循环/mapLimit 内的每一次）。
    #[serde(default)]
    pub ptc_subcall_total: u64,
    /// 最近一次 `ptc` 结算时所处的 `tool_batches` 序号（质量层据此只对该批次提醒一次）。
    #[serde(default)]
    pub last_ptc_subcalls_batch: u64,
    /// 最近一次 `ptc` 脚本内部真实子调用数。
    #[serde(default)]
    pub last_ptc_subcalls: u32,
    pub tool_batches: u64,
    pub total_tool_calls: u64,
    pub premature_stop_catches: u64,
}

/// 提示词分段（`dynamic = false` 写入稳定静态前缀，`dynamic = true` 写入尾部 overlay）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptSection {
    pub tag: String,
    pub text: String,
    pub order: i32,
    pub dynamic: bool,
    pub agent: Option<Entity>,
}

impl PromptSection {
    pub const ORDER_ROLE: i32 = -100;

    pub fn new(tag: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            text: text.into(),
            order: 0,
            dynamic: false,
            agent: None,
        }
    }

    #[must_use]
    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    #[must_use]
    pub fn dynamic(mut self) -> Self {
        self.dynamic = true;
        self
    }

    #[must_use]
    pub fn for_agent(mut self, agent: Entity) -> Self {
        self.agent = Some(agent);
        self
    }
}

/// 当前正在流式传输的增量内容。
#[derive(Clone, Debug, Default)]
pub struct Partial {
    pub text: String,
    pub reasoning: String,
    pub calls: Vec<PartialCall>,
}

impl Partial {
    pub fn follow(&mut self, event: &StreamEvent) {
        match event {
            StreamEvent::Text { text, .. } => self.text.push_str(text),
            StreamEvent::Reasoning { text, .. } => self.reasoning.push_str(text),
            StreamEvent::Start {
                part,
                kind: PartKind::ToolCall,
                name: Some(name),
            } => self.calls.push(PartialCall::new(*part, name.clone())),
            StreamEvent::Arguments { part, json } => {
                if let Some(call) = self.calls.iter_mut().find(|c| c.streams_in(*part))
                    && let Some((_, arguments)) = call.streaming.as_mut()
                {
                    arguments.push_str(json);
                }
            }
            StreamEvent::End {
                part,
                content: AssistantContent::ToolCall(done),
            } => {
                if let Some(call) = self.calls.iter_mut().find(|c| c.streams_in(*part)) {
                    call.call = done.clone();
                    call.streaming = None;
                }
            }
            _ => {}
        }
    }

    pub fn stopped(&self) -> Vec<AssistantContent> {
        let reasoning = (!self.reasoning.trim().is_empty())
            .then(|| AssistantContent::reasoning(self.reasoning.clone()));
        let text =
            (!self.text.trim().is_empty()).then(|| AssistantContent::text(self.text.clone()));
        let calls = self.calls.iter().map(PartialCall::stopped);
        reasoning
            .into_iter()
            .chain(text)
            .chain(calls.map(AssistantContent::ToolCall))
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct PartialCall {
    pub call: ToolCall,
    pub streaming: Option<(Part, String)>,
}

impl PartialCall {
    pub fn new(part: Part, name: ToolName) -> Self {
        let id = CallId::Local(LocalCallId::new());
        let function = ToolFunction::new(name, serde_json::Value::Null);
        Self {
            call: ToolCall::new(id, function),
            streaming: Some((part, String::new())),
        }
    }

    fn streams_in(&self, part: Part) -> bool {
        self.streaming.as_ref().is_some_and(|(at, _)| *at == part)
    }

    pub fn shown(&self) -> ToolCall {
        let mut call = self.call.clone();
        if let Some((_, arguments)) = &self.streaming {
            call.function.arguments = parse_partial_arguments(arguments);
        }
        call
    }

    pub fn stopped(&self) -> ToolCall {
        let mut call = self.call.clone();
        if let Some((_, arguments)) = &self.streaming {
            call.function = ToolFunction::parse(call.function.name.clone(), arguments);
            if arguments.trim().is_empty() {
                call.function.invalid_arguments = Some(arguments.clone());
            }
        }
        call
    }
}

impl From<ToolCall> for PartialCall {
    fn from(call: ToolCall) -> Self {
        Self {
            call,
            streaming: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub cause: StopCause,
    pub alone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    Done,
    Failed(String),
    Stopped(Stop),
}

impl TurnOutcome {
    pub fn stops(&self) -> Option<&Stop> {
        match self {
            Self::Stopped(stop) => Some(stop),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLevel {
    Warn,
    Error,
    #[default]
    #[serde(other)]
    Info,
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub agent: Option<Entity>,
    pub text: String,
    pub level: NoticeLevel,
}

impl Notice {
    pub fn info(agent: impl Into<Option<Entity>>, text: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            text: text.into(),
            level: NoticeLevel::Info,
        }
    }

    pub fn warn(agent: impl Into<Option<Entity>>, text: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            text: text.into(),
            level: NoticeLevel::Warn,
        }
    }

    pub fn error(agent: impl Into<Option<Entity>>, text: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            text: text.into(),
            level: NoticeLevel::Error,
        }
    }

    pub fn turn_running(agent: impl Into<Option<Entity>>) -> Self {
        Self::info(agent, "A turn is running; stop it first.")
    }
}

// ---------- Model & Connection ----------

#[derive(Clone, Default)]
pub struct Models(pub Connector);

impl Models {
    pub fn connect(&self, reference: &str) -> Result<Connection, String> {
        match self.0.connect(reference) {
            Ok((spec, handler)) => Ok(Connection {
                spec,
                handler: Handler(handler),
            }),
            Err(why) => Err(format!("Cannot use {reference}: {why}.")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelChoice(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRefused(pub String);

impl ModelChoice {
    pub fn inherit(
        models: &Connector,
        parent: (Option<&ModelChoice>, ReasoningSetting),
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(Option<ModelChoice>, ReasoningSetting), String> {
        fn asked(text: Option<&str>) -> Option<&str> {
            text.map(str::trim).filter(|text| !text.is_empty())
        }
        let resolve = |text: &str| models.catalog().resolve(text).map(|found| found.spec);
        let (model, overridden) = match asked(model) {
            Some(asked) => {
                let spec = resolve(asked).map_err(|why| format!("{why}; use vendor/model"))?;
                if !spec.tools {
                    return Err(format!("{asked} cannot call tools"));
                }
                let next = ModelChoice(spec.reference());
                let changed = parent.0.is_some_and(|p| p != &next);
                (Some(next), changed)
            }
            None => (parent.0.cloned(), false),
        };
        let effort = match (asked(effort), &model) {
            (Some(text), Some(model)) => {
                let spec = resolve(&model.0).map_err(|why| why.to_string())?;
                let parsed = spec.reasoning.parse(text);
                ReasoningSetting(parsed.map_err(|why| format!("{}: {why}", spec.display_name))?)
            }
            (Some(_), None) => return Err("设置 effort 前需要选择模型".into()),
            (None, Some(next)) if overridden => {
                if let (Some(old_ref), Ok(new_spec)) = (parent.0, resolve(&next.0))
                    && let Ok(old_spec) = resolve(&old_ref.0)
                {
                    carried_reasoning(&old_spec, parent.1, &new_spec)
                } else {
                    parent.1
                }
            }
            _ => parent.1,
        };
        Ok((model, effort))
    }
}

#[derive(Clone)]
pub struct Connection {
    pub spec: Arc<ModelSpec>,
    pub handler: Handler,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasoningSetting(pub Option<Reasoning>);

/// 逐 Agent 可选单次输出 Token 上限覆盖；`None` 表示完全沿用当前模型与 Provider 默认配置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaxOutputTokens(pub Option<u32>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceKind {
    ByUser,
    ForThisRun,
}

pub fn carried_reasoning(
    _old: &ModelSpec,
    effort: ReasoningSetting,
    _new: &ModelSpec,
) -> ReasoningSetting {
    effort
}

// ---------- Inbox & Delivery ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    #[default]
    Steer,
    Queue,
    #[serde(rename = "note")]
    Inform,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub label: String,
    pub content: UserContent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagePart {
    Text(String),
    Attachment(Attachment),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Incoming {
    pub parts: Vec<MessagePart>,
    #[serde(skip)]
    pub author: Author,
    pub mode: DeliveryMode,
    pub literal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivery_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_id: Option<String>,
    #[serde(default)]
    pub created_ms: u64,
}

impl Incoming {
    pub fn new(text: impl Into<String>, mode: DeliveryMode) -> Self {
        Self {
            parts: vec![MessagePart::Text(text.into())],
            author: Author::user(),
            mode,
            literal: false,
            delivery_id: None,
            delivery_ids: Vec::new(),
            pending_id: None,
            created_ms: 0,
        }
    }

    pub fn pending_id(&self) -> Option<&str> {
        self.pending_id.as_deref().or(self.delivery_id.as_deref())
    }

    pub fn text(&self) -> &str {
        self.parts
            .iter()
            .find_map(|p| match p {
                MessagePart::Text(t) => Some(t.as_str()),
                MessagePart::Attachment(_) => None,
            })
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.iter().all(|part| match part {
            MessagePart::Text(text) => text.trim().is_empty(),
            MessagePart::Attachment(_) => false,
        })
    }

    #[must_use]
    pub fn with_author(self, author: Author) -> Self {
        Self { author, ..self }
    }

    #[must_use]
    pub fn with_delivery_id(self, delivery_id: impl Into<String>) -> Self {
        Self {
            delivery_id: Some(delivery_id.into()),
            ..self
        }
    }

    #[must_use]
    pub fn with_delivery_ids(mut self, ids: impl IntoIterator<Item = String>) -> Self {
        for id in ids {
            if !self.delivery_ids.iter().any(|existing| existing == &id) {
                self.delivery_ids.push(id);
            }
        }
        self
    }

    pub fn has_delivery_id(&self, target: &str) -> bool {
        self.delivery_id.as_deref() == Some(target)
            || self.delivery_ids.iter().any(|id| id == target)
    }

    #[must_use]
    pub fn literal(self) -> Self {
        Self {
            literal: true,
            ..self
        }
    }

    pub fn command(&self) -> Option<&str> {
        let user = self.author.kind == AuthorKind::User && !self.literal;
        let line = user
            .then(|| self.text().trim_start().strip_prefix('/'))
            .flatten()?;
        let name = line.split(char::is_whitespace).next().unwrap_or_default();
        let spaced = line.starts_with(char::is_whitespace);
        (!spaced && !name.contains('/')).then_some(line)
    }

    pub fn to_user_contents(&self) -> Vec<UserContent> {
        let mut out = Vec::new();
        for part in &self.parts {
            match part {
                MessagePart::Text(t) if !t.is_empty() => out.push(UserContent::text(t.clone())),
                MessagePart::Text(_) => {}
                MessagePart::Attachment(a) => out.push(a.content.clone()),
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryState {
    Pending,
    Delivered,
}

/// 查询指定 `delivery_id` 的幂等投递状态（先查已提交历史，再查内存收件箱）。
pub fn delivery_state(
    conv: &Conversation,
    inbox: Option<&AgentInbox>,
    delivery_id: &str,
) -> Option<DeliveryState> {
    if conv.0.asides().any(|(_, aside)| {
        matches!(aside.kind.as_str(), "delivery" | "ziagent.delivery_receipt")
            && (aside.value.get("id").and_then(|v| v.as_str()) == Some(delivery_id)
                || aside
                    .value
                    .get("ids")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(delivery_id))))
    }) || conv.0.entries().any(|entry| {
        entry
            .author
            .and_then(|a| a.request.as_ref())
            .is_some_and(|req| req.0 == delivery_id)
    }) {
        return Some(DeliveryState::Delivered);
    }
    if let Some(inbox) = inbox
        && inbox
            .steer
            .iter()
            .chain(&inbox.follow_up)
            .chain(&inbox.inform)
            .any(|msg| msg.has_delivery_id(delivery_id))
    {
        return Some(DeliveryState::Pending);
    }
    None
}

const MAX_SEEN_DELIVERIES: usize = 4096;

#[derive(Clone, Debug, Default)]
pub struct AgentInbox {
    pub steer: VecDeque<Incoming>,
    pub follow_up: VecDeque<Incoming>,
    pub inform: VecDeque<Incoming>,
    pub seen_deliveries: HashSet<String>,
    seen_order: VecDeque<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInboxItem {
    pub id: String,
    pub mode: DeliveryMode,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default)]
    pub image_count: usize,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub is_human: bool,
}

fn summarize_pending_item(msg: &Incoming) -> PendingInboxItem {
    let mut text_parts: Vec<&str> = Vec::new();
    let mut image_count = 0usize;
    for part in &msg.parts {
        match part {
            MessagePart::Text(t) if !conversation::is_attachment_text(t) && !t.is_empty() => {
                text_parts.push(t.as_str());
            }
            MessagePart::Attachment(a) if matches!(a.content, UserContent::Image(_)) => {
                image_count += 1;
            }
            _ => {}
        }
    }
    let text = text_parts.join("\n");
    let trimmed = text.trim_start();
    let is_human = msg.author.kind == AuthorKind::User
        && msg.author.title.is_none()
        && !trimmed.starts_with("<agent_msg ")
        && !trimmed.starts_with("<peer_msg ")
        && !trimmed.starts_with("<bash_job_done>")
        && !trimmed.starts_with("子任务 Handoff：");
    PendingInboxItem {
        id: msg.pending_id().unwrap_or_default().to_owned(),
        mode: msg.mode,
        text,
        delivery_id: msg.delivery_id.clone(),
        image_count,
        created_ms: msg.created_ms,
        is_human,
    }
}

fn matches_pending_target(msg: &Incoming, target: &str) -> bool {
    msg.pending_id.as_deref() == Some(target)
        || msg.has_delivery_id(target)
        || msg
            .delivery_id
            .as_deref()
            .and_then(|d| d.strip_prefix("command:"))
            == Some(target)
}

impl AgentInbox {
    pub fn push(&mut self, mut msg: Incoming) -> bool {
        let mut ids: Vec<String> = Vec::new();
        if let Some(id) = &msg.delivery_id {
            ids.push(id.clone());
        }
        for id in &msg.delivery_ids {
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.clone());
            }
        }
        if !ids.is_empty() && ids.iter().all(|id| self.seen_deliveries.contains(id)) {
            return false;
        }
        for id in ids {
            if self.seen_deliveries.insert(id.clone()) {
                self.seen_order.push_back(id);
                while self.seen_order.len() > MAX_SEEN_DELIVERIES {
                    if let Some(oldest) = self.seen_order.pop_front() {
                        self.seen_deliveries.remove(&oldest);
                    }
                }
            }
        }
        if msg.created_ms == 0 {
            msg.created_ms = ziagent_core::now_ms();
        }
        if msg.pending_id.is_none() {
            msg.pending_id = Some(
                msg.delivery_id
                    .clone()
                    .unwrap_or_else(|| format!("in-{}", uuid::Uuid::new_v4().simple())),
            );
        }
        match msg.mode {
            DeliveryMode::Steer => self.steer.push_back(msg),
            DeliveryMode::Queue => self.follow_up.push_back(msg),
            DeliveryMode::Inform => self.inform.push_back(msg),
        }
        true
    }

    pub fn has_pending(&self) -> bool {
        !self.steer.is_empty() || !self.follow_up.is_empty() || !self.inform.is_empty()
    }

    pub fn has_steer_or_inform(&self) -> bool {
        !self.steer.is_empty() || !self.inform.is_empty()
    }

    pub fn pending_snapshot(&self) -> Vec<PendingInboxItem> {
        self.inform
            .iter()
            .chain(&self.steer)
            .chain(&self.follow_up)
            .map(summarize_pending_item)
            .collect()
    }

    pub fn pending_incoming(&self) -> impl Iterator<Item = &Incoming> {
        self.inform
            .iter()
            .chain(&self.steer)
            .chain(&self.follow_up)
    }

    pub fn recall_by_id(&mut self, target: &str) -> Option<Incoming> {
        for q in [&mut self.steer, &mut self.follow_up, &mut self.inform] {
            if let Some(pos) = q.iter().position(|msg| matches_pending_target(msg, target)) {
                return q.remove(pos);
            }
        }
        None
    }

    pub fn promote_to_steer(&mut self, target: &str) -> bool {
        if let Some(pos) = self
            .follow_up
            .iter()
            .position(|msg| matches_pending_target(msg, target))
            && let Some(mut msg) = self.follow_up.remove(pos)
        {
            msg.mode = DeliveryMode::Steer;
            self.steer.push_back(msg);
            return true;
        }
        self.steer
            .iter()
            .any(|msg| matches_pending_target(msg, target))
    }

    pub fn drain_steer_and_inform(&mut self) -> Vec<Incoming> {
        let mut out = Vec::with_capacity(self.steer.len() + self.inform.len());
        out.extend(self.inform.drain(..));
        out.extend(self.steer.drain(..));
        out
    }

    pub fn pop_follow_up(&mut self) -> Option<Incoming> {
        self.follow_up.pop_front()
    }

    pub fn recall_queued(&mut self) -> Vec<Incoming> {
        self.follow_up.drain(..).collect()
    }
}

// ---------- Spawn & Fork ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Root,
    ChildOf(Entity),
    Like(Entity),
}

#[derive(Clone, Debug, Default)]
pub struct AgentSpec {
    pub name: String,
    pub id: Option<AgentId>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub max_output_tokens: Option<u32>,
    pub system_prompt: Option<String>,
    pub under: Option<EffectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpawnRefused {
    #[error("the agent to spawn from is gone")]
    NotAnAgent,
    #[error("an agent with the id `{}` exists", .0.0)]
    IdTaken(AgentId),
    #[error("`{}` cannot name an agent's log", .0.0)]
    NotALogName(AgentId),
    #[error("{0}")]
    Model(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkedFrom(pub Vec<Ancestor>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ancestor {
    pub agent: String,
    pub since: MessageId,
}

impl ForkedFrom {
    pub fn made_by(&self, id: MessageId) -> Option<&str> {
        let older = self.0.iter().take_while(|ancestor| id < ancestor.since);
        older.last().map(|ancestor| ancestor.agent.as_str())
    }

    pub fn agents(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|ancestor| ancestor.agent.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ForkError {
    #[error("it is no agent")]
    NoAgent,
    #[error("the session is not logged")]
    NoLog,
    #[error("{0}")]
    Session(#[source] SessionError),
}

pub fn validate_new_agent_id(store: &EntityStore, id: &AgentId) -> Result<(), SpawnRefused> {
    if check_new_log_name(&id.0).is_err() {
        return Err(SpawnRefused::NotALogName(id.clone()));
    }
    let taken = store
        .entities_with::<AgentId>()
        .into_iter()
        .filter_map(|e| store.get::<AgentId>(e))
        .any(|other| same_log_name(&other.0, &id.0));
    if taken {
        return Err(SpawnRefused::IdTaken(id.clone()));
    }
    Ok(())
}
