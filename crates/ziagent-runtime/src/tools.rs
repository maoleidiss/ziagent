//! 统一工具注册表、按需加载与原生/状态工具分发。

use std::collections::BTreeSet;
use std::sync::Arc;

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::completion::ToolDefinition;
use ziagent_core::conversation::CallRef;
use ziagent_core::effect::{Answered, EffectId, EffectKind, ExecutionRef};
use ziagent_core::error::{ErrorKind, ErrorReport};
use ziagent_core::message::ToolCall;
use ziagent_core::serve::ErasedHandler;
use ziagent_core::serve::adapters::ToolAdapter;
use ziagent_core::tool::{
    DynamicTool, Tool, ToolErrorKind, ToolResult, Touches, args_schema, decode_args,
    tool_definition,
};

use crate::agent::AgentId;
use crate::engine::Runtime;
use crate::store::{Entity, EntityStore};

/// 按需加载状态：记录当前 Agent 已通过 `tool_search` 加载的延迟工具。
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedTools(pub BTreeSet<String>);

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenOfferedTools(pub BTreeSet<String>);

/// Hard tool-tier allowlist for a session (e.g. schedule light tier).
/// Distinct from `FrozenOfferedTools` (the frozen HTTP prefix snapshot):
/// tier checks gate `tool_search` activation and PTC dispatch.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTierLimit(pub BTreeSet<String>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeferredTool {
    pub capability: String,
    pub version: String,
    pub load_hint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolMetadata {
    pub source: String,
    pub version: String,
    pub platforms: Vec<String>,
    pub read_only: bool,
    pub side_effect_scope: String,
    pub resource_claims: String,
    pub concurrency_safe: bool,
    pub permission: String,
    pub idempotency: String,
    pub timeout: String,
    pub output_budget: usize,
    pub cancellation: bool,
    pub backgrounding: bool,
    /// 可选 TypeScript 返回值形状提示（供 PTC `ptc_signature` 与 `ALL_TOOLS` 消除 `Promise<unknown>` 盲猜）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_shape: Option<String>,
    /// 可选单行 PTC 调用示例。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptc_example: Option<String>,
}

impl Default for ToolMetadata {
    fn default() -> Self {
        Self {
            source: "native".into(),
            version: "1".into(),
            platforms: vec![std::env::consts::OS.into()],
            read_only: false,
            side_effect_scope: "unknown".into(),
            resource_claims: "per_call_footprint".into(),
            concurrency_safe: false,
            permission: String::new(),
            idempotency: "no_automatic_replay".into(),
            timeout: "tool_specific".into(),
            output_budget: 50 * 1024,
            cancellation: true,
            backgrounding: false,
            return_shape: None,
            ptc_example: None,
        }
    }
}

/// 幂等性执行级别：将 `ToolMetadata.idempotency` 文本升级为可执行分类规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdempotencyClass {
    SafeReplay,
    ConditionalReplay,
    NeverAutoReplay,
}

impl ToolMetadata {
    pub fn idempotency_class(&self) -> IdempotencyClass {
        if self.read_only {
            return IdempotencyClass::SafeReplay;
        }
        match self.idempotency.trim().to_ascii_lowercase().as_str() {
            "safe_replay" | "idempotent" | "read_only" => IdempotencyClass::SafeReplay,
            "conditional_replay" | "cas" | "expected_hash" => IdempotencyClass::ConditionalReplay,
            _ => IdempotencyClass::NeverAutoReplay,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ToolOptions {
    pub dynamic: bool,
    pub footprint_fn: Option<fn(&Value) -> Touches>,
    pub footprint: Option<Touches>,
    pub metadata: Option<ToolMetadata>,
    pub deferred: Option<DeferredTool>,
    pub is_orchestrator: bool,
    /// 可选单工具内联溢写阈值（字节）；覆盖全局默认 16 KiB，避免自管理溢写的编排工具被二次腰斩。
    pub inline_threshold: Option<usize>,
}

/// 外部状态工具调用上下文（用于 `agent`、`tool_search`、`ptc`、`ask_user_question`、`artifact`、`verify`、`memory`）。
#[derive(Clone, Debug)]
pub struct StatefulCall {
    pub agent: Entity,
    pub agent_id: AgentId,
    pub effect_id: EffectId,
    pub parent: Option<EffectId>,
    pub tool_call: ToolCall,
    pub in_reply: Option<CallRef>,
    pub execution_ref: Option<ExecutionRef>,
}

/// 状态工具响应：立即结算，或转入异步等待（后续调用 `Runtime::complete_pending_call` 完成）。
pub enum StatefulReply {
    Immediate(ToolResult),
    ImmediateWithFacts(ToolResult, ziagent_core::tool::ToolResultContext),
    Pending,
}

pub type StatefulToolFn =
    Arc<dyn Fn(&mut Runtime, StatefulCall) -> Result<StatefulReply, ErrorReport> + Send + Sync>;

#[derive(Clone)]
pub enum ToolHandler {
    Async(ErasedHandler),
    Stateful(StatefulToolFn),
}

#[derive(Clone)]
pub struct RegisteredTool {
    pub name: String,
    pub def: Arc<ToolDefinition>,
    pub metadata: ToolMetadata,
    pub deferred: Option<DeferredTool>,
    pub footprint: Touches,
    pub footprint_fn: Option<fn(&Value) -> Touches>,
    pub dynamic: bool,
    pub sequence: usize,
    pub enabled: bool,
    pub is_orchestrator: bool,
    pub inline_threshold: Option<usize>,
    pub handler: ToolHandler,
}

impl RegisteredTool {
    pub fn compute_footprint(&self, args: &Value) -> Touches {
        if let Some(f) = self.footprint_fn {
            f(args)
        } else if let ToolHandler::Async(handler) = &self.handler
            && let Some(fp) = handler.footprint(&EffectKind::ToolCall {
                name: self.name.clone(),
                args: args.to_string(),
            })
        {
            fp
        } else {
            self.footprint.clone()
        }
    }

    pub fn can_pre_dispatch(&self) -> bool {
        matches!(self.handler, ToolHandler::Async(_))
            && self.metadata.read_only
            && self.metadata.concurrency_safe
            && !self.is_orchestrator
    }
}

/// 全局输出过滤器（例如脱敏或体积拦截）。
#[derive(Clone)]
pub struct ResultFilter(pub Arc<dyn Fn(&Result<Answered, ErrorReport>) -> Option<Result<Answered, ErrorReport>> + Send + Sync>);

/// 统一工具注册表（稳定前缀顺序：常驻工具按注册顺序在前，动态工具在后）。
#[derive(Default)]
pub struct ToolRegistry {
    tools: IndexMap<String, RegisteredTool>,
    next_sequence: usize,
    pub revision: u64,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_tool<T: Tool + Send + Sync + 'static>(
        &mut self,
        tool: T,
        options: ToolOptions,
    ) {
        let name = T::NAME.to_owned();
        let def = Arc::new(tool_definition(&tool));
        let handler = ToolHandler::Async(ErasedHandler::new(ToolAdapter::new(tool)));
        self.insert_registered(
            name,
            def,
            None,
            Touches::Writes(ziagent_core::tool::Scope::Anything),
            options,
            handler,
        );
    }

    pub fn register_dynamic(&mut self, tool: DynamicTool, options: ToolOptions) {
        let name = tool.definition().name.as_str().to_owned();
        let def = Arc::new(tool.definition().clone());
        let read_only = def.annotations.read_only();
        let default_meta = ToolMetadata {
            read_only,
            concurrency_safe: read_only,
            ..Default::default()
        };
        let effective_read_only = options
            .metadata
            .as_ref()
            .map(|m| m.read_only)
            .unwrap_or(read_only);
        let default_footprint = if effective_read_only {
            Touches::Reads(ziagent_core::tool::Scope::Anything)
        } else {
            Touches::Writes(ziagent_core::tool::Scope::Anything)
        };
        let handler = ToolHandler::Async(ErasedHandler::new(tool));
        self.insert_registered(
            name,
            def,
            Some(default_meta),
            default_footprint,
            options,
            handler,
        );
    }

    pub fn register_stateful<A>(
        &mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        options: ToolOptions,
        handler: impl Fn(&mut Runtime, StatefulCall, A) -> Result<StatefulReply, ErrorReport>
        + Send
        + Sync
        + 'static,
    ) where
        A: DeserializeOwned + JsonSchema + Send + Sync + 'static,
    {
        let name = name.into();
        let tool_name = ziagent_core::message::ToolName::new(name.clone())
            .expect("registered tool name must not be empty");
        let def = Arc::new(ToolDefinition {
            name: tool_name,
            description: description.into(),
            parameters: args_schema::<A>(),
            annotations: Default::default(),
        });
        let wrapped: StatefulToolFn = Arc::new(move |rt, call| {
            let raw = Value::Object(call.tool_call.function.arguments.clone());
            let args = decode_args::<A>(&raw).map_err(|error| {
                let why = format!(
                    "The arguments do not fit: {error}. Nothing ran; fix the call and send it again."
                );
                ErrorReport::new(ErrorKind::Tool(ToolErrorKind::InvalidArgs), why)
            })?;
            handler(rt, call, args)
        });
        self.insert_registered(
            name,
            def,
            None,
            Touches::Writes(ziagent_core::tool::Scope::Anything),
            options,
            ToolHandler::Stateful(wrapped),
        );
    }

    fn insert_registered(
        &mut self,
        name: String,
        def: Arc<ToolDefinition>,
        default_metadata: Option<ToolMetadata>,
        default_footprint: Touches,
        options: ToolOptions,
        handler: ToolHandler,
    ) {
        // 统一收口：无论 register_tool / register_dynamic / register_stateful，
        // 下发给模型的 schema 都补上必填 intent_summary（唯一字段，不另起第二套）。
        let def = Arc::new({
            let mut injected = (*def).clone();
            ziagent_core::tool::inject_intent_summary_schema(&mut injected.parameters);
            injected
        });
        let mut metadata = options
            .metadata
            .or(default_metadata)
            .unwrap_or_default();
        if metadata.permission.is_empty() {
            metadata.permission = name.clone();
        }
        let footprint = options.footprint.unwrap_or(default_footprint);
        let sequence = self
            .tools
            .get(&name)
            .map(|existing| existing.sequence)
            .unwrap_or_else(|| {
                let seq = self.next_sequence;
                self.next_sequence += 1;
                seq
            });
        self.tools.insert(
            name.clone(),
            RegisteredTool {
                name,
                def,
                metadata,
                deferred: options.deferred,
                footprint,
                footprint_fn: options.footprint_fn,
                dynamic: options.dynamic,
                sequence,
                enabled: true,
                is_orchestrator: options.is_orchestrator,
                inline_threshold: options.inline_threshold,
                handler,
            },
        );
        self.revision += 1;
    }

    pub fn get(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools.get(name).filter(|t| t.enabled)
    }

    pub fn get_any(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools.get(name)
    }

    pub fn set_enabled(&mut self, name: &str, enabled: bool) -> bool {
        if let Some(tool) = self.tools.get_mut(name) {
            if tool.enabled != enabled {
                tool.enabled = enabled;
                self.revision += 1;
            }
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self, name: &str) -> bool {
        if self.tools.shift_remove(name).is_some() {
            self.revision += 1;
            true
        } else {
            false
        }
    }

    pub fn all_enabled(&self) -> impl Iterator<Item = &RegisteredTool> {
        self.tools.values().filter(|t| t.enabled)
    }

    pub fn names(&self) -> Vec<String> {
        self.all_enabled().map(|t| t.name.clone()).collect()
    }

    /// 返回针对特定 Agent 可见的 HTTP 工具定义列表：严格冻结为会话启动时的非动态常驻集合，
    /// 延迟/动态能力统一经 `tool_search(action="call")` 或 `ptc` 调用，永不中途改写 HTTP `tools` 前缀。
    pub fn offered(
        &self,
        store: &EntityStore,
        agent: Entity,
    ) -> (Vec<Arc<ToolDefinition>>, usize) {
        let mut list: Vec<&RegisteredTool> = if let Some(frozen) = store.get::<FrozenOfferedTools>(agent) {
            // Resolve only resident names against live definitions; never copy schemas or revive removed tools.
            frozen.0.iter().filter_map(|name| self.tools.get(name)).filter(|t| t.enabled)
                .collect()
        } else {
            let loaded = store.get::<LoadedTools>(agent);
            self.all_enabled()
                .filter(|t| {
                    t.deferred.is_none()
                        || (!t.dynamic && loaded.is_some_and(|l| l.0.contains(&t.name)))
                })
                .collect()
        };
        list.sort_by_key(|t| t.sequence);
        let resident = list.len();
        let defs = list.into_iter().map(|t| t.def.clone()).collect();
        (defs, resident)
    }

    /// 返回对当前 Agent 已解锁可用的全部工具定义（含 `LoadedTools` 中的延迟能力，供 `ptc` `ALL_TOOLS` 视图使用，不影响冻结的 HTTP `tools` 前缀）。
    pub fn available(
        &self,
        store: &EntityStore,
        agent: Entity,
    ) -> Vec<Arc<ToolDefinition>> {
        let loaded = store.get::<LoadedTools>(agent);
        let mut list: Vec<&RegisteredTool> = self
            .all_enabled()
            .filter(|t| t.deferred.is_none() || loaded.is_some_and(|l| l.0.contains(&t.name)))
            .collect();
        list.sort_by_key(|t| (t.dynamic, t.sequence));
        list.into_iter().map(|t| t.def.clone()).collect()
    }
}
