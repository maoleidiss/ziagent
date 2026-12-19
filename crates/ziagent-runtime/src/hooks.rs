//! 极简显式钩子注册表（覆盖全生命周期显式回调）。

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ziagent_core::completion::{self, CompletionRequest, Section};
use ziagent_core::effect::{Answered, EffectId, EffectKind, ToolTiming};
use ziagent_core::error::ErrorReport;
use ziagent_core::message::ToolCall;
use ziagent_core::tool::{ToolResultContext, Touches};

use crate::agent::Connection;
use crate::engine::Runtime;
use crate::retry::Verdict;
use crate::store::Entity;

/// 模型请求待发载体（允许 `PrepareRequest` 钩子修改历史、overlay、模型连接或暂挂请求）。
#[derive(Clone)]
pub struct ModelRequest {
    pub request: Arc<CompletionRequest>,
    pub connection: Option<Connection>,
    pub prompt: Option<completion::SystemPrompt>,
    pub overlay: Vec<Section>,
    pub history: Option<ziagent_core::conversation::Conversation>,
}

impl ModelRequest {
    pub fn new(request: impl Into<Arc<CompletionRequest>>) -> Self {
        Self {
            request: request.into(),
            connection: None,
            prompt: None,
            overlay: Vec::new(),
            history: None,
        }
    }

    pub fn request_mut(&mut self) -> &mut CompletionRequest {
        Arc::make_mut(&mut self.request)
    }

    #[must_use]
    pub fn on(mut self, connection: Connection) -> Self {
        self.connection = Some(connection);
        self
    }

    /// 将 prompt + history + overlay 装配为最终发送的 `CompletionRequest` 并对齐缓存断点。
    pub fn finalize(&mut self, connection: &Connection) -> Vec<completion::UnsupportedOption> {
        let request = Arc::make_mut(&mut self.request);
        let spec = &connection.spec;
        if !spec.tools {
            request.tools.clear();
        }
        if request.options.cache.is_none() {
            request.options.cache = spec.default_options(request.options.reasoning).cache;
        }
        let dropped = spec.fit(request);
        let history = match self.history.take() {
            Some(history) => history.into_messages(),
            None => std::mem::take(&mut request.chat_history),
        };
        let prompt = self
            .prompt
            .take()
            .map(|p| Arc::new(completion::Message::system(p.text())));
        request.chat_history = prompt.into_iter().chain(history).collect();
        // 双滚动历史缓存断点（统一按非 System 消息计数，与 `history::remap_cache_points` / `bridge.rs` 对齐）：
        // 1) 上一稳定请求尾（prev_anchor）确保 Turn T 直接命中 Turn T-1 写入的前缀缓存（即使尾部被 steer/重试/overlay 变动亦维持 99%+ 命中）；
        // 2) 当前稳定历史尾（tail_anchor，位于动态 overlay 之前）为 Turn T+1 增量写入缓存。
        if !request.chat_history.is_empty()
            && request
                .cache_points
                .iter()
                .any(|p| matches!(p, completion::CachePoint::System))
        {
            request
                .cache_points
                .retain(|p| !matches!(p, completion::CachePoint::Messages(_)));
            let non_sys: Vec<&completion::Message> = request
                .chat_history
                .iter()
                .map(Arc::as_ref)
                .filter(|m| !matches!(m, completion::Message::System { .. }))
                .collect();
            let count = non_sys.len();
            if count >= 3 {
                let prev = if matches!(non_sys[count - 1], completion::Message::User { .. })
                    && matches!(non_sys[count - 2], completion::Message::Assistant(_))
                {
                    count - 2
                } else {
                    count - 1
                };
                if prev > 0 && prev < count {
                    request.cache_points.push(completion::CachePoint::Messages(prev));
                }
            }
            if count > 0 {
                request
                    .cache_points
                    .push(completion::CachePoint::Messages(count));
            }
        }
        if !self.overlay.is_empty() {
            let overlay = completion::SystemPrompt {
                role: String::new(),
                sections: std::mem::take(&mut self.overlay),
            };
            request
                .chat_history
                .push(Arc::new(completion::Message::user(overlay.text())));
        }
        dropped
    }
}

/// `PrepareRequest` 钩子动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareAction {
    Continue,
    /// 挂起当前模型请求（例如等待异步上下文压缩 SideCall 完成后再重试发射）。
    Hold(String),
    /// 直接拒绝发射。
    Refuse(String),
}

/// `GateEffect` 钩子上下文。
#[derive(Clone, Debug)]
pub enum GateTarget<'a> {
    ModelCall {
        is_side_call: bool,
    },
    ToolCall {
        call: &'a ToolCall,
        footprint: &'a Touches,
        is_programmatic: bool,
    },
}

pub struct GateContext<'a> {
    pub agent: Entity,
    pub effect_id: EffectId,
    pub target: GateTarget<'a>,
}

/// `GateEffect` 钩子判决。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateVerdict {
    Allow,
    Refuse(String),
    Hold(String),
}

/// `PreToolTransform` 钩子上下文：工具执行前允许规范化参数或追加只读上下文说明（绝不触发交互审批）。
pub struct PreToolTransformContext<'a> {
    pub agent: Entity,
    pub turn_id: u64,
    pub effect_id: EffectId,
    pub is_programmatic: bool,
    pub call: &'a mut ToolCall,
    pub additional_context: &'a mut Vec<String>,
}

/// `PostToolTransform` 钩子上下文：工具结果落盘并交给模型前允许脱敏、裁剪、替换或追加说明。
pub struct PostToolTransformContext<'a> {
    pub agent: Entity,
    pub turn_id: u64,
    pub effect_id: EffectId,
    pub is_programmatic: bool,
    pub call: &'a ToolCall,
    pub outcome: &'a mut Result<Answered, ErrorReport>,
    pub additional_context: &'a mut Vec<String>,
}

/// `PostToolBatch` 钩子上下文：整批并行工具结果提交后、下一轮模型请求前触发。
pub struct PostToolBatchContext<'a> {
    pub agent: Entity,
    pub turn_id: u64,
    pub tool_count: usize,
    pub failed_count: usize,
    pub tool_names: &'a [String],
}

/// `TurnStop` 钩子上下文：模型正常给出无工具调用答复、即将结束回合时触发（用户手动中断绝不触发）。
pub struct TurnStopContext<'a> {
    pub agent: Entity,
    pub turn_id: u64,
    pub turn_index: u64,
    pub final_text: &'a str,
    pub stop_hook_active: bool,
    pub consecutive_continuations: u32,
    pub tools_called_in_turn: u32,
}

/// `TurnStop` 钩子判决。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnStopVerdict {
    Allow,
    Continue {
        message: String,
        source: String,
        delivery_id: Option<String>,
    },
}

/// 流式传输计时信息（供 `tokens_per_second` 计算与观测）。
#[derive(Clone, Copy, Debug)]
pub struct StreamTiming {
    pub first: SystemTime,
    pub last: SystemTime,
    pub items: u64,
}

/// 已结算效果快照（传递给 `ReviewOutcome` 钩子）。
pub struct SettledEffect<'a> {
    pub agent: Entity,
    pub effect_id: EffectId,
    pub is_model_call: bool,
    pub is_turn_call: bool,
    pub is_side_call: bool,
    pub is_programmatic: bool,
    pub tool_call: Option<&'a ToolCall>,
    pub connection: Option<&'a Connection>,
    pub kind: Option<&'a EffectKind>,
    pub outcome: &'a Result<Answered, ErrorReport>,
    pub facts: Option<&'a ToolResultContext>,
    pub retry_verdict: Option<&'a Verdict>,
    pub stream_timing: Option<StreamTiming>,
    pub execution_duration: Option<Duration>,
    pub timing: Option<ToolTiming>,
    pub created_at: Instant,
}

pub type RuntimeHook = Box<dyn Fn(&mut Runtime) + Send + Sync>;
pub type PrepareHook =
    Box<dyn Fn(&mut Runtime, Entity, &mut ModelRequest) -> PrepareAction + Send + Sync>;
pub type PreToolTransformHook =
    Box<dyn Fn(&mut Runtime, &mut PreToolTransformContext<'_>) + Send + Sync>;
pub type GateHook = Box<dyn Fn(&mut Runtime, &GateContext<'_>) -> GateVerdict + Send + Sync>;
pub type PostToolTransformHook =
    Box<dyn Fn(&mut Runtime, &mut PostToolTransformContext<'_>) + Send + Sync>;
pub type PostToolBatchHook = Box<dyn Fn(&mut Runtime, &PostToolBatchContext<'_>) + Send + Sync>;
pub type ReviewHook = Box<dyn Fn(&mut Runtime, &SettledEffect<'_>) + Send + Sync>;
pub type TurnStopHook =
    Box<dyn Fn(&mut Runtime, &TurnStopContext<'_>) -> TurnStopVerdict + Send + Sync>;
pub type StopHook = Box<dyn Fn(&mut Runtime, Entity) + Send + Sync>;

/// 扩展钩子注册表（生命周期显式回调调度）。
#[derive(Default)]
pub struct HookRegistry {
    pub(crate) on_reconcile: Vec<RuntimeHook>,
    pub(crate) pre_tick: Vec<RuntimeHook>,
    pub(crate) prepare_request: Vec<PrepareHook>,
    pub(crate) pre_tool_transform: Vec<PreToolTransformHook>,
    pub(crate) gate_effect: Vec<GateHook>,
    pub(crate) post_tool_transform: Vec<PostToolTransformHook>,
    pub(crate) post_tool_batch: Vec<PostToolBatchHook>,
    pub(crate) review_outcome: Vec<ReviewHook>,
    pub(crate) turn_stop: Vec<TurnStopHook>,
    pub(crate) on_stop: Vec<StopHook>,
    pub(crate) on_shutdown: Vec<RuntimeHook>,
}

impl HookRegistry {
    pub fn on_reconcile(&mut self, hook: impl Fn(&mut Runtime) + Send + Sync + 'static) {
        self.on_reconcile.push(Box::new(hook));
    }

    pub fn on_pre_tick(&mut self, hook: impl Fn(&mut Runtime) + Send + Sync + 'static) {
        self.pre_tick.push(Box::new(hook));
    }

    pub fn on_prepare_request(
        &mut self,
        hook: impl Fn(&mut Runtime, Entity, &mut ModelRequest) -> PrepareAction
        + Send
        + Sync
        + 'static,
    ) {
        self.prepare_request.push(Box::new(hook));
    }

    pub fn on_pre_tool_transform(
        &mut self,
        hook: impl Fn(&mut Runtime, &mut PreToolTransformContext<'_>) + Send + Sync + 'static,
    ) {
        self.pre_tool_transform.push(Box::new(hook));
    }

    pub fn on_gate_effect(
        &mut self,
        hook: impl Fn(&mut Runtime, &GateContext<'_>) -> GateVerdict + Send + Sync + 'static,
    ) {
        self.gate_effect.push(Box::new(hook));
    }

    pub fn on_post_tool_transform(
        &mut self,
        hook: impl Fn(&mut Runtime, &mut PostToolTransformContext<'_>) + Send + Sync + 'static,
    ) {
        self.post_tool_transform.push(Box::new(hook));
    }

    pub fn on_post_tool_batch(
        &mut self,
        hook: impl Fn(&mut Runtime, &PostToolBatchContext<'_>) + Send + Sync + 'static,
    ) {
        self.post_tool_batch.push(Box::new(hook));
    }

    pub fn on_review_outcome(
        &mut self,
        hook: impl Fn(&mut Runtime, &SettledEffect<'_>) + Send + Sync + 'static,
    ) {
        self.review_outcome.push(Box::new(hook));
    }

    pub fn on_turn_stop(
        &mut self,
        hook: impl Fn(&mut Runtime, &TurnStopContext<'_>) -> TurnStopVerdict + Send + Sync + 'static,
    ) {
        self.turn_stop.push(Box::new(hook));
    }

    pub fn on_stop(&mut self, hook: impl Fn(&mut Runtime, Entity) + Send + Sync + 'static) {
        self.on_stop.push(Box::new(hook));
    }

    pub fn on_shutdown(&mut self, hook: impl Fn(&mut Runtime) + Send + Sync + 'static) {
        self.on_shutdown.push(Box::new(hook));
    }
}
