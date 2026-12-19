//! ZiAgent 纯异步 Agent 执行内核。

pub mod agent;
pub mod cold_offload;
pub mod concurrency;
pub mod effects;
pub mod engine;
pub mod execution;
pub mod hooks;
mod network_wait;
pub mod retry;
pub mod session_log;
mod steer;
pub mod store;
pub mod tool_events;
pub mod tools;

pub mod prelude {
    pub use crate::agent::{
        Agent, AgentId, AgentInbox, AgentSpec, Ancestor, Attachment, CacheKey, ChoiceKind,
        Connection, ContextEstimate, ContextStale, Conversation, DeliveryMode, DeliveryState,
        EffectParent, EmittedOverlays, ForkError, ForkedFrom, Incoming, LastCompletionIntegrity,
        LastUsage, LiveAgents,
        MaxOutputTokens, MessagePart, ModelChoice, ModelRefused, Models, Notice, NoticeLevel,
        Origin, ParentCacheKey, Partial, PartialCall, PendingInboxItem, PromptSection,
        ReasoningSetting, RestartCount, RuntimeTelemetry, SpawnRefused, Spawned, SpawnedBy, Stop,
        SystemPrompt, TurnOutcome, delivery_state,
    };
    pub use crate::concurrency::{
        BatchItem, DepWait, EffectAssessment, EffectRisk, SignalOnDrop, ToolEffect,
        assess_tool_effects, is_readonly_shell_call, plan_batch_deps,
    };
    pub use crate::effects::{Effects, Handler, RuntimeInstance};
    pub use crate::engine::{ActiveToolSlot, ActiveTurnState, Runtime, Wake};
    pub use crate::execution::{
        DefaultRunPolicy, OperationContext, ResultStorage, RunBudget, RunPolicy, RunSnapshot,
        RunState, RunStatus, RunWorkProbe,
    };
    pub use crate::hooks::{
        GateContext, GateTarget, GateVerdict, HookRegistry, ModelRequest, PostToolBatchContext,
        PostToolTransformContext, PreToolTransformContext, PrepareAction, SettledEffect,
        StreamTiming, TurnStopContext, TurnStopVerdict,
    };
    pub use crate::retry::{RetryPolicy, Verdict};
    pub use crate::session_log::{
        ConversationChanged, Interrupted, SessionIdentity, SessionLog, SessionRestored,
        SessionStore, open_session, open_session_with_id, retire_agent,
    };
    pub use crate::store::{Entity, EntityStore, ForkRule, SavedKeys};
    pub use crate::tool_events::ToolEventBus;
    pub use crate::tools::{
        DeferredTool, FrozenOfferedTools, IdempotencyClass, LoadedTools, RegisteredTool,
        ResultFilter, StatefulCall, StatefulReply, ToolHandler, ToolMetadata, ToolOptions,
        ToolRegistry,
    };
}

pub use engine::{Runtime, Wake};

#[cfg(test)]
mod tests;
