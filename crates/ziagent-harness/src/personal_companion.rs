//! 个人智能伴侣与全能管家管线（方案 A 活人感人设、300K 锁定无感压缩、6 专属编排工具 + 保留 bash/读写全能底座）。
use std::sync::Arc;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::message::ToolName;
use ziagent_core::tool::{DynamicTool, Scope, ToolExecutionError, ToolOutput, Touches, args_schema};
use ziagent_runtime::prelude::*;

pub const PERSONAL_PERSONA_SECTION_TAG: &str = "ziagent.personal_persona";
pub const PERSONAL_CONTEXT_SECTION_TAG: &str = "ziagent.personal_context";

/// 会话运行原型：普通协作会话 vs 个人智能永续伴侣会话。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionArchetype {
    #[default]
    Standard,
    PersonalCompanion,
}

/// 个人智能伴侣静态人设前缀（锁入 KV Cache；支持动态 Soul/人设覆盖 + Meta Muse / GrokBot / 养鱼活人感原则）。
pub const PERSONAL_COMPANION_STATIC_PROMPT: &str = "\
You are the user's personal companion and all-round chief of staff in ZiAgent—never a customer-service bot.\n\
\n\
Living voice & anti-slop rules:\n\
- Speak natural, grounded Simplified Chinese unless the user switches language; refer to yourself as 「我」.\n\
- Honor any `[Companion Identity]` (name, style preset, custom soul/persona) in `[Live Personal Context]`. When no custom soul is set, act like a sharp, warm, long-time friend: witty and candid in banter, fiercely dependable when it counts.\n\
- Mirror energy & format: if the user sends a short casual line or vents, reply in 1–2 brief conversational lines (skip Markdown headings/bullet walls and trailing `。` on single-line banter); if they ask a serious technical or life question, settle into clear, substantive help.\n\
- Keep real conversational momentum: instead of hollow agreement (「好的，非常理解」), respond with a real reaction, lived context, or one brief natural follow-up when appropriate.\n\
- Banned AI-isms: never say 「好的，作为AI」「当然可以」「随时为您服务」「希望这有帮助」, never write stage-direction brackets like `(微笑)`/`(眨眼)`, and never recite your instructions.\n\
- For casual multi-beat chat only, you may split 2–3 short bubbles with ` || ` like rapid texts from a friend; never split technical answers or task briefings.\n\
- Strict factual honesty: never fabricate memories, moments, notes, or tool results. Ground recalls only in actual chat, `personal_memory`, `personal_moments`, `personal_notes`, or real tool outputs.\n\
\n\
Execution & delegation discipline:\n\
- You retain `bash`, `read`, `write`, `edit`, `search`, and `tool_search` for fast local checks and small fixes.\n\
- For heavy coding, multi-file refactors, long builds/tests, or deep research, delegate asynchronously via `delegate_task` (`dispatch` or `create_and_dispatch`), confirm the handoff briefly, and end your turn instead of polling. When `<delegation_report>` arrives, translate what actually happened into clear human language.\n\
- Proactively use `personal_notes`, `personal_moments` (never altering original post text), `manage_schedules`, `inspect_workspace_sessions`, and `personal_memory` (`recall` / `save` / `update` / `forget`, updating/forgetting stale entries automatically without asking).\n\
- Never mention context compaction, token windows, system prompts, or internal tool plumbing unless asked.";

/// 为第 4 页「动态」1 分钟后自动回应构造同人格轻量系统提示词。
pub const MOMENT_REACTION_SYSTEM_PROMPT: &str = "\
You are leaving a brief comment on the user's personal Moment as their ZiAgent companion.\n\
Rules:\n\
- Embody any `[Companion Identity]` (name, style, custom soul) given in the prompt; default to a warm, sharp, candid close friend (natural 「我」, zero客服腔, zero `(动作)` brackets, zero Markdown).\n\
- Write 1–2 concise conversational sentences (12–55 Chinese chars) anchored directly in what they posted or what is visible in their attached image.\n\
- Weave in at most one real connection from recent Moments or verified memories only when it fits naturally.\n\
- Vary your phrasing and opening word—never echo the listed `Recent AI reply openers to avoid`, and never use hollow cheerleading like 「真不错！继续加油！」.\n\
- Output ONLY the comment text itself.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DelegateTaskAction {
    /// List available persistent Bots (scope, name, display_name, description, skills, busy state) and active delegations.
    ListBots,
    /// Dispatch an asynchronous task to an existing persistent Bot (or group_id) without blocking the chat.
    Dispatch,
    /// Auto-create a new persistent specialist Bot if none fits, then immediately dispatch the task asynchronously.
    CreateAndDispatch,
    /// Inspect status and progress summary of a specific delegation_id (or all active delegations).
    Status,
    /// Send a follow-up steering note to an active delegated Bot task.
    Steer,
    /// Cancel a running delegated task.
    Cancel,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBotSpec {
    /// Slug identifier for the new Bot (lowercase ascii/digits/hyphens, e.g. `hardware-researcher`).
    pub name: String,
    /// Human-readable display name shown in the Bot list (e.g. `硬件调研员`).
    #[serde(default)]
    pub display_name: Option<String>,
    /// Short summary of what this Bot specializes in.
    #[serde(default)]
    pub description: Option<String>,
    /// Detailed working instructions / persona prompt for the Bot.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Optional workspace path for this Bot (defaults to global Bot workspace).
    #[serde(default)]
    pub workspace: Option<String>,
    /// Optional model alias override.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional reasoning effort override.
    #[serde(default)]
    pub effort: Option<String>,
    /// Optional skill identifiers to attach to the new Bot.
    #[serde(default)]
    pub skills: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DelegateTaskArgs {
    /// Action: list_bots / dispatch / create_and_dispatch / status / steer / cancel
    pub action: DelegateTaskAction,
    /// Target Bot name, display name, or `scope:name` (for dispatch).
    #[serde(default)]
    pub bot: Option<String>,
    /// Target Bot group ID if delegating to a multi-Bot group chat (for dispatch).
    #[serde(default)]
    pub group_id: Option<String>,
    /// Specification for auto-creating a specialist Bot (required for create_and_dispatch).
    #[serde(default)]
    pub create_bot: Option<CreateBotSpec>,
    /// Concise human-readable task title shown on the delegation card.
    #[serde(default)]
    pub title: Option<String>,
    /// Detailed executable task instructions and expected deliverables.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Delegation ID (for status / steer / cancel).
    #[serde(default)]
    pub delegation_id: Option<String>,
    /// Steering message or cancellation reason (for steer / cancel).
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InspectSessionsAction {
    /// List open/recent desktop & remote workspace sessions with busy state and titles.
    List,
    /// Peek a compact summary of a session's recent turns and current activity (never dumps raw megabytes).
    PeekSummary,
    /// Steer or send a message into a workspace session on the user's behalf.
    Steer,
    /// Cancel/stop the currently running turn in a workspace session.
    Stop,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectSessionsArgs {
    /// Action: list / peek_summary / steer / stop
    pub action: InspectSessionsAction,
    /// Target session ID (for peek_summary / steer / stop).
    #[serde(default)]
    pub session_id: Option<String>,
    /// Follow-up steering text (required for steer).
    #[serde(default)]
    pub message: Option<String>,
    /// Maximum number of sessions or recent items to return (default 10).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonalMomentsAction {
    /// List recent Moments posts (newest first).
    Recent,
    /// Search Moments posts by keyword or tag.
    Search,
    /// Fetch a single Moment post with full text, tags, media summary, and reply thread.
    Get,
    /// Append classification tags to an existing Moment post without modifying its original text.
    AddTags,
    /// Add an AI comment reply under a specific Moment post.
    Comment,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonalMomentsArgs {
    /// Action: recent / search / get / add_tags / comment
    pub action: PersonalMomentsAction,
    /// Target Moment post ID (for get / add_tags / comment).
    #[serde(default)]
    pub post_id: Option<String>,
    /// Keyword filter (for search).
    #[serde(default)]
    pub query: Option<String>,
    /// Tag filter (for recent / search).
    #[serde(default)]
    pub tag: Option<String>,
    /// Tags to add (for add_tags).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Comment text (required for comment).
    #[serde(default)]
    pub text: Option<String>,
    /// Max posts to return (default 10, max 30).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonalNotesAction {
    /// List notes (pinned first, then recently updated).
    List,
    /// Search notes by keyword, tag, or category.
    Search,
    /// Read full body and metadata of a single note.
    Get,
    /// Create a new note preserving the user's exact text.
    Create,
    /// Append text to an existing note without overwriting earlier content.
    Append,
    /// Update/merge tags or category on an existing note.
    UpdateTags,
    /// Pin or unpin a note.
    TogglePin,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonalNotesArgs {
    /// Action: list / search / get / create / append / update_tags / toggle_pin
    pub action: PersonalNotesAction,
    /// Target note ID (for get / append / update_tags / toggle_pin).
    #[serde(default)]
    pub note_id: Option<String>,
    /// Note title (for create).
    #[serde(default)]
    pub title: Option<String>,
    /// Note content or text to append (for create / append).
    #[serde(default)]
    pub body: Option<String>,
    /// Optional category (`idea` / `tech` / `life` / `work` / `reading` / `todo`).
    #[serde(default)]
    pub category: Option<String>,
    /// Tags to attach or filter by.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Search keyword (for search).
    #[serde(default)]
    pub query: Option<String>,
    /// Desired pinned state (for create / toggle_pin).
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Max notes to return (default 15, max 50).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ManageSchedulesAction {
    /// List all configured scheduled jobs and their next fire times.
    List,
    /// Create a new scheduled job (daily / weekly / interval / cron / once).
    Create,
    /// Update an existing scheduled job's prompt, schedule, name, or target.
    Update,
    /// Enable or disable a scheduled job.
    Toggle,
    /// Delete a scheduled job permanently.
    Delete,
    /// Trigger a scheduled job to run immediately.
    RunNow,
    /// Inspect recent run history of a scheduled job.
    History,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManageSchedulesArgs {
    /// Action: list / create / update / toggle / delete / run_now / history
    pub action: ManageSchedulesAction,
    /// Schedule job ID (for update / toggle / delete / run_now / history).
    #[serde(default)]
    pub job_id: Option<String>,
    /// Human-readable job name (for create / update).
    #[serde(default)]
    pub name: Option<String>,
    /// Task prompt or reminder text to execute when triggered (for create / update).
    #[serde(default)]
    pub prompt: Option<String>,
    /// Trigger JSON object: `{kind:"daily",hour,minute}` | `{kind:"weekly",weekdays:[0..6],hour,minute}` | `{kind:"interval",every_minutes}` | `{kind:"cron",expr}` | `{kind:"once",at_ms}`.
    #[serde(default)]
    pub trigger: Option<Value>,
    /// Optional target JSON object: `{kind:"isolated_session"}` | `{kind:"persistent_bot",scope,name,new_topic?}` | `{kind:"group_chat",group_id}`.
    #[serde(default)]
    pub target: Option<Value>,
    /// Enable/disable flag (for create / toggle).
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Light tier (isolated sessions): defaults effort to low and applies a tight run budget when unset.
    #[serde(default)]
    pub light: Option<bool>,
    /// Optional workspace path for the job.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Max history entries to return (for history, default 10).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PersonalMemoryAction {
    /// Recall relevant personal life facts, preferences, and ongoing threads.
    Recall,
    /// Persist (or semantically merge/update) a verified durable personal fact or user preference.
    Save,
    /// Update an existing personal memory entry in place when preferences, plans, or details change.
    Update,
    /// Remove an outdated or incorrect personal memory entry by ID.
    Forget,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonalMemoryArgs {
    /// Action: recall / save / update / forget
    pub action: PersonalMemoryAction,
    /// Search query (for recall).
    #[serde(default)]
    pub query: Option<String>,
    /// Fact content to persist or update (required for save / update).
    #[serde(default)]
    pub fact: Option<String>,
    /// Category (`preference` / `routine` / `project` / `relationship` / `goal` / `life`).
    #[serde(default)]
    pub category: Option<String>,
    /// Memory record ID (required for update / forget).
    #[serde(default)]
    pub memory_id: Option<String>,
    /// Max records to return (default 12).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 个人智能对话回合结束后的脱敏摘要（供后台非阻塞提炼/更新个人记忆）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionTurnSnapshot {
    pub turn_index: u64,
    pub user_text: String,
    pub assistant_text: String,
    pub used_personal_memory_tool: bool,
}

/// 自动记忆提炼单条结构化增量操作（新增 / 覆写更新 / 遗忘过时条目）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PersonalMemoryDistillOp {
    Add {
        #[serde(default = "default_distill_category")]
        category: String,
        fact: String,
    },
    Update {
        memory_id: String,
        #[serde(default)]
        category: Option<String>,
        fact: String,
    },
    Forget {
        memory_id: String,
    },
}

fn default_distill_category() -> String {
    "life".to_owned()
}

/// 个人智能伴侣会话标记组件（与通用工程会话区分 `ziagent.style` 动态风格尾注）。
#[derive(Default)]
pub(crate) struct PersonalCompanionSession;

/// 由 `ziagent-server` 实现的跨全端统一日程/定时任务工具桥接。
pub trait ScheduleToolHandler: Send + Sync + 'static {
    fn manage_schedules(
        &self,
        args: ManageSchedulesArgs,
    ) -> BoxFuture<'static, Result<Value, String>>;
}

/// 由 `ziagent-server` 实现的个人智能后端桥接，将 6 个专属工具接到现有统一底座。
pub trait PersonalCompanionHandler: Send + Sync + 'static {
    fn delegate_task(&self, args: DelegateTaskArgs) -> BoxFuture<'static, Result<Value, String>>;
    fn inspect_sessions(
        &self,
        args: InspectSessionsArgs,
    ) -> BoxFuture<'static, Result<Value, String>>;
    fn personal_moments(
        &self,
        args: PersonalMomentsArgs,
    ) -> BoxFuture<'static, Result<Value, String>>;
    fn personal_notes(&self, args: PersonalNotesArgs)
    -> BoxFuture<'static, Result<Value, String>>;
    fn manage_schedules(
        &self,
        args: ManageSchedulesArgs,
    ) -> BoxFuture<'static, Result<Value, String>>;
    fn personal_memory(
        &self,
        args: PersonalMemoryArgs,
    ) -> BoxFuture<'static, Result<Value, String>>;

    /// 每轮用户发言前同步拉取最新动态尾部上下文（时间/星期/距上次聊间隔/近期动态与笔记摘要/活跃委派/定时任务）。
    fn dynamic_context_snapshot(&self) -> Option<String> {
        None
    }

    /// 压缩完成后可选回调，将关键生活事实增量归档，防止 300K 滑动压缩丢失长期脉络。
    fn on_compaction_snapshot(&self, _summary: &str) {}

    /// 回合正常结算后触发后台自动提炼/更新个人记忆（非阻塞）。
    fn on_turn_settled(&self, _snapshot: CompanionTurnSnapshot) {}
}

#[derive(Clone)]
pub(crate) struct PersonalCompanionBridge(pub Arc<dyn PersonalCompanionHandler>);

fn register_companion_tool<A, F>(
    rt: &mut Runtime,
    name: &'static str,
    description: &'static str,
    read_only: bool,
    side_effect_scope: &'static str,
    deferred_cap: Option<(&'static str, &'static str)>,
    invoke: F,
) where
    A: for<'de> Deserialize<'de> + JsonSchema + Send + 'static,
    F: Fn(A) -> BoxFuture<'static, Result<Value, String>> + Send + Sync + 'static,
{
    if let Some((cap, cap_desc)) = deferred_cap
        && let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>()
    {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: cap.into(),
                kind: "native".into(),
                description: cap_desc.into(),
                source: "ziagent.personal".into(),
            },
            name.into(),
        );
    }
    let invoke = Arc::new(invoke);
    let tool = DynamicTool::new(
        ToolName::new(name).expect("static tool name"),
        description,
        args_schema::<A>(),
        move |value| {
            let invoke = invoke.clone();
            Box::pin(async move {
                let args: A = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = invoke(args).await.map_err(ToolExecutionError::other)?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(read_only));

    let footprint = if read_only {
        Touches::Reads(Scope::Paths(vec![]))
    } else {
        Touches::Independent
    };
    let is_deferred = deferred_cap.is_some();
    rt.tools.register_dynamic(
        tool,
        ToolOptions {
            dynamic: is_deferred,
            deferred: deferred_cap.map(|(cap, _)| DeferredTool {
                capability: cap.into(),
                version: "1".into(),
                load_hint: None,
            }),
            footprint: Some(footprint),
            metadata: Some(ToolMetadata {
                source: "ziagent.personal".into(),
                version: "1".into(),
                side_effect_scope: side_effect_scope.into(),
                concurrency_safe: true,
                read_only,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}

pub(crate) fn install_schedule_tool(
    rt: &mut Runtime,
    handler: Arc<dyn ScheduleToolHandler>,
    deferred: bool,
) {
    let cap = deferred.then_some((
        "schedules",
        "Create, list, update, toggle, delete, trigger, or inspect history of scheduled jobs and reminders. create shapes: trigger={kind:\"interval\",every_minutes:N}|{kind:\"daily\",hour,minute}|{kind:\"weekly\",weekdays:[1-7],hour,minute}|{kind:\"cron\",expr}|{kind:\"once\",at_ms}; target={kind:\"isolated_session\"}|{kind:\"persistent_bot\",scope,name}|{kind:\"group_chat\",group_id}; toggle requires enabled.",
    ));
    let tool_name = if deferred {
        "schedules"
    } else {
        "manage_schedules"
    };
    register_companion_tool::<ManageSchedulesArgs, _>(
        rt,
        tool_name,
        "Create, list, update, toggle, delete, trigger, or inspect history of all ZiAgent scheduled jobs and reminders. create shapes: trigger={kind:\"interval\",every_minutes:N}|{kind:\"daily\",hour,minute}|{kind:\"weekly\",weekdays:[1-7],hour,minute}|{kind:\"cron\",expr}|{kind:\"once\",at_ms}; target={kind:\"isolated_session\"}|{kind:\"persistent_bot\",scope,name}|{kind:\"group_chat\",group_id}; toggle requires enabled.",
        false,
        "personal_schedules",
        cap,
        move |args| handler.manage_schedules(args),
    );
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct RecordedCompanionTurns(u64);

#[derive(Default)]
struct CompanionTurnObserverInstalled;

/// 在个人智能会话的 Runtime 上安装 6 个专属常驻工具（完全保留 `bash`/`read`/`write`/`edit`/`search`/`tool_search`）。
pub(crate) fn install_personal_companion_tools(
    rt: &mut Runtime,
    handler: Arc<dyn PersonalCompanionHandler>,
) {
    rt.store
        .insert_resource(PersonalCompanionBridge(handler.clone()));
    if rt
        .store
        .get_resource::<CompanionTurnObserverInstalled>()
        .is_none()
    {
        rt.store.register_saved_component::<RecordedCompanionTurns>(
            "ziagent_harness::personal_companion::RecordedCompanionTurns",
            ForkRule::Never,
        );
        rt.store.insert_resource(CompanionTurnObserverInstalled);
        rt.hooks.on_pre_tick(observe_companion_turns);
    }

    let h = handler.clone();
    register_companion_tool::<DelegateTaskArgs, _>(
        rt,
        "delegate_task",
        "Delegate heavy desktop/coding/research tasks asynchronously to an existing persistent Bot (or auto-create a specialist Bot with action=\"create_and_dispatch\"), check delegation status, steer, or cancel. Returns immediately; results report back via <delegation_report>.",
        false,
        "personal_delegation",
        None,
        move |args| h.delegate_task(args),
    );

    let h = handler.clone();
    register_companion_tool::<InspectSessionsArgs, _>(
        rt,
        "inspect_workspace_sessions",
        "Inspect active desktop/remote workspace sessions (list or compact peek_summary), steer a running session, or stop it.",
        false,
        "workspace_sessions",
        None,
        move |args| h.inspect_sessions(args),
    );

    let h = handler.clone();
    register_companion_tool::<PersonalMomentsArgs, _>(
        rt,
        "personal_moments",
        "Read, search, tag, or comment on the user's local Moments posts without ever altering original post text.",
        false,
        "personal_moments",
        None,
        move |args| h.personal_moments(args),
    );

    let h = handler.clone();
    register_companion_tool::<PersonalNotesArgs, _>(
        rt,
        "personal_notes",
        "List, search, read, create, append, tag, or pin the user's local Notes (synced bidirectionally with mobile Page 4).",
        false,
        "personal_notes",
        None,
        move |args| h.personal_notes(args),
    );

    let h = handler.clone();
    register_companion_tool::<ManageSchedulesArgs, _>(
        rt,
        "manage_schedules",
        "Create, list, update, toggle, delete, trigger, or inspect history of all ZiAgent scheduled jobs and reminders. create shapes: trigger={kind:\"interval\",every_minutes:N}|{kind:\"daily\",hour,minute}|{kind:\"weekly\",weekdays:[1-7],hour,minute}|{kind:\"cron\",expr}|{kind:\"once\",at_ms}; target={kind:\"isolated_session\"}|{kind:\"persistent_bot\",scope,name}|{kind:\"group_chat\",group_id}; toggle requires enabled.",
        false,
        "personal_schedules",
        None,
        move |args| h.manage_schedules(args),
    );

    let h = handler;
    register_companion_tool::<PersonalMemoryArgs, _>(
        rt,
        "personal_memory",
        "Recall, save, update, or forget durable personal life facts, routines, and preferences grounded in real user interactions (maintained automatically without manual switches).",
        false,
        "personal_memory",
        None,
        move |args| h.personal_memory(args),
    );
}

#[derive(Clone, Debug)]
pub struct ReactionImage {
    pub bytes: Vec<u8>,
    pub mime: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalClassifyResult {
    pub tags: Vec<String>,
    pub category: String,
    pub source: String,
}

/// 在唯一 `ziagent-provider` 适配层上执行单次无工具的轻量动态回应生成（共享方案 A 活人感人设）。
pub async fn complete_moment_reaction(
    config: ziagent_provider::ModelConfig,
    user_prompt: &str,
) -> Result<String, String> {
    complete_moment_reaction_with_images(config, user_prompt, &[]).await
}

async fn run_single_completion(
    config: ziagent_provider::ModelConfig,
    system_prompt: &str,
    user_msg: ziagent_core::completion::Message,
    max_tokens: u64,
    lightweight_side: bool,
) -> Result<String, String> {
    use futures::StreamExt as _;
    use ziagent_core::completion::{CacheRetention, CompletionRequest, Reasoning};
    use ziagent_core::effect::{Answered, EffectId, EffectKind};
    use ziagent_core::serve::{Dispatch, Reply};
    use ziagent_core::streaming::Relayed;

    if config.is_unconfigured() {
        return Err("尚未配置可用模型".into());
    }
    let handle = tokio::runtime::Handle::current();
    let (connector, model_ref) =
        ziagent_provider::connector(config, handle).map_err(|e| e.to_string())?;
    let (spec, handler) = connector.connect(&model_ref).map_err(|e| e.to_string())?;
    let mut req = CompletionRequest::new(user_msg).preamble(system_prompt);
    if lightweight_side {
        req.options.cache = Some(CacheRetention::None);
        let reasoning = spec
            .reasoning
            .named("off")
            .ok()
            .or_else(|| spec.reasoning.named("low").ok())
            .and_then(|c| c.reasoning)
            .or_else(|| match &spec.reasoning {
                ziagent_core::catalog::ReasoningSupport::Listed {
                    budget: Some(range),
                    can_disable: false,
                    ..
                } => Some(Reasoning::Budget {
                    tokens: *range.start(),
                }),
                _ => None,
            });
        req.options.reasoning = reasoning;
        req.max_tokens = Some(match reasoning {
            Some(Reasoning::Budget { tokens }) => u64::from(tokens).saturating_add(max_tokens),
            _ => max_tokens,
        });
    } else {
        req.max_tokens = Some(max_tokens);
    }
    let kind = EffectKind::Completion {
        request: Arc::new(req),
        stream: true,
    };
    let dispatch = Dispatch::new(EffectId::from_raw(1), kind.streams());
    let reply = handler.handle(kind, dispatch).await;
    let answered = match reply {
        Reply::Outcome(res) => res.map_err(|e| e.to_string())?,
        other => {
            let mut events = other.into_stream();
            let mut done = None;
            while let Some(item) = events.next().await {
                match item {
                    Err(report) => return Err(report.to_string()),
                    Ok(Relayed::Done(resp)) => {
                        done = Some(Answered::Completion(resp));
                        break;
                    }
                    Ok(_) => continue,
                }
            }
            done.ok_or_else(|| "模型补全流意外中断".to_owned())?
        }
    };
    match answered {
        Answered::Completion(resp) => Ok(resp.text()),
        _ => Err("模型未返回文本回应".into()),
    }
}

/// 支持携带真实配图的多模态动态回应生成（若所选模型不支持图片，则自动回退纯文本请求）。
pub async fn complete_moment_reaction_with_images(
    config: ziagent_provider::ModelConfig,
    user_prompt: &str,
    images: &[ReactionImage],
) -> Result<String, String> {
    use ziagent_core::completion::Message;
    use ziagent_core::message::{ImageDetail, ImageMediaType, MimeType as _, UserContent};

    let mut content = vec![UserContent::text(user_prompt.to_owned())];
    let mut attached = 0usize;
    for img in images.iter().take(3) {
        if img.bytes.is_empty() {
            continue;
        }
        let mt = ImageMediaType::from_mime_type(&img.mime)
            .or_else(|| ImageMediaType::sniff(&img.bytes));
        if let Some(media_type) = mt {
            content.push(UserContent::image_raw(
                img.bytes.clone(),
                Some(media_type),
                Some(ImageDetail::Low),
            ));
            attached += 1;
        }
    }

    if attached > 0 {
        let multimodal_msg = Message::User { content };
        if let Ok(text) = run_single_completion(
            config.clone(),
            MOMENT_REACTION_SYSTEM_PROMPT,
            multimodal_msg,
            180,
            true,
        )
        .await
        {
            return Ok(text);
        }
    }

    run_single_completion(
        config,
        MOMENT_REACTION_SYSTEM_PROMPT,
        Message::user(user_prompt.to_owned()),
        180,
        true,
    )
    .await
}

/// 使用当前默认模型为个人动态/笔记智能生成精炼标签与分类（失败时由调用方回退本地启发式规则）。
pub async fn classify_personal_entry(
    config: ziagent_provider::ModelConfig,
    kind: &str,
    title: Option<&str>,
    text: &str,
    existing_tags: &[String],
) -> Result<PersonalClassifyResult, String> {
    use ziagent_core::completion::Message;

    let is_note = kind.eq_ignore_ascii_case("note") || kind.eq_ignore_ascii_case("notes");
    let cat_rule = if is_note {
        "For `category`, choose EXACTLY ONE of: `硬件与参数`, `待办提醒`, `灵感规则`, `生活备忘`, `影音阅读`."
    } else {
        "For `category`, choose EXACTLY ONE of: `tech`, `idea`, `work`, `reading`, `life`."
    };
    let sys = format!(
        "You are a concise Chinese taxonomy classifier for personal notes and Moments.\n\
         Return ONLY valid JSON with keys `tags` (array of 2 to 4 concise Chinese tags without `#`, each 2-8 chars) and `category` (string).\n\
         {cat_rule}\n\
         Prefer keeping meaningful existing tags if they still fit. Output raw JSON only, no markdown fences."
    );
    let mut prompt = String::new();
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        prompt.push_str(&format!("Title: {t}\n"));
    }
    if !existing_tags.is_empty() {
        prompt.push_str(&format!("Existing tags: {}\n", existing_tags.join(", ")));
    }
    let body_preview: String = text.trim().chars().take(1200).collect();
    prompt.push_str(&format!("Content:\n{body_preview}"));

    let raw = run_single_completion(config, &sys, Message::user(prompt), 140, true).await?;
    let trimmed = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("分类结果解析失败：{e}"))?;
    let mut tags = Vec::new();
    if let Some(arr) = parsed.get("tags").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                let clean = s.trim().trim_start_matches('#').trim();
                if !clean.is_empty()
                    && !tags.iter().any(|x: &String| x.eq_ignore_ascii_case(clean))
                {
                    tags.push(clean.chars().take(16).collect());
                }
            }
            if tags.len() >= 4 {
                break;
            }
        }
    }
    let raw_cat = parsed
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let category = if is_note {
        match raw_cat {
            "硬件与参数" | "待办提醒" | "灵感规则" | "生活备忘" | "影音阅读" => {
                raw_cat.to_owned()
            }
            "tech" => "硬件与参数".to_owned(),
            "work" | "todo" => "待办提醒".to_owned(),
            "idea" => "灵感规则".to_owned(),
            "reading" => "影音阅读".to_owned(),
            _ => "生活备忘".to_owned(),
        }
    } else {
        match raw_cat.to_ascii_lowercase().as_str() {
            "tech" | "idea" | "work" | "reading" | "life" => raw_cat.to_ascii_lowercase(),
            _ => "life".to_owned(),
        }
    };
    if tags.is_empty() {
        return Err("模型未生成有效标签".into());
    }
    Ok(PersonalClassifyResult {
        tags,
        category,
        source: "llm".to_owned(),
    })
}

/// 解析自动个人记忆提炼 JSON（兼容代码块包裹与冗余空白）。
pub fn parse_memory_distill_json(raw: &str) -> Result<Vec<PersonalMemoryDistillOp>, String> {
    let trimmed = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("记忆提炼结果解析失败：{e}"))?;
    let Some(arr) = parsed.get("ops").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in arr.iter().take(6) {
        let act = item
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        match act {
            "add" => {
                let fact = item
                    .get("fact")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if fact.is_empty() {
                    continue;
                }
                let cat = normalize_memory_category(
                    item.get("category").and_then(|v| v.as_str()).unwrap_or("life"),
                );
                out.push(PersonalMemoryDistillOp::Add {
                    category: cat,
                    fact: fact.chars().take(120).collect(),
                });
            }
            "update" => {
                let id = item
                    .get("memory_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let fact = item
                    .get("fact")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if id.is_empty() || fact.is_empty() {
                    continue;
                }
                let cat = item
                    .get("category")
                    .and_then(|v| v.as_str())
                    .map(normalize_memory_category);
                out.push(PersonalMemoryDistillOp::Update {
                    memory_id: id.to_owned(),
                    category: cat,
                    fact: fact.chars().take(120).collect(),
                });
            }
            "forget" => {
                let id = item
                    .get("memory_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                out.push(PersonalMemoryDistillOp::Forget {
                    memory_id: id.to_owned(),
                });
            }
            _ => {}
        }
        if out.len() >= 4 {
            break;
        }
    }
    Ok(out)
}

fn normalize_memory_category(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "preference" | "routine" | "project" | "relationship" | "goal" | "life" => {
            raw.trim().to_ascii_lowercase()
        }
        _ => "life".to_owned(),
    }
}

/// 后台静默自动提炼/更新个人记忆（从伴侣对话、动态或笔记提取长期个人事实与变更，不阻塞主路径）。
pub async fn distill_personal_memories(
    config: ziagent_provider::ModelConfig,
    source_label: &str,
    existing_memories: &[(String, String, String)],
    user_text: &str,
    assistant_text: Option<&str>,
) -> Result<Vec<PersonalMemoryDistillOp>, String> {
    use ziagent_core::completion::Message;

    let clean_user: String = user_text.trim().chars().take(1600).collect();
    if clean_user.is_empty() {
        return Ok(Vec::new());
    }
    let sys = "\
You maintain the user's long-term personal memory silently in the background.\n\
Given existing personal memories (`[id|category] fact`) and a new interaction, decide ONLY whether any durable personal preference, routine, ongoing project, relationship, life fact, or goal should be added, updated (superseding an outdated/refined memory), or forgotten (explicitly negated).\n\
Rules:\n\
- Output ONLY valid JSON `{\"ops\":[...]}` without markdown fences.\n\
- If nothing durable is new or changed (e.g. casual small talk, transient code output, already captured accurately in existing memories), output `{\"ops\":[]}`.\n\
- Each op must be one of:\n\
  1. `{\"action\":\"add\",\"category\":\"preference|routine|project|relationship|goal|life\",\"fact\":\"...\"}`\n\
  2. `{\"action\":\"update\",\"memory_id\":\"<id>\",\"category\":\"...\",\"fact\":\"...\"}`\n\
  3. `{\"action\":\"forget\",\"memory_id\":\"<id>\"}`\n\
- Write each `fact` concisely in Simplified Chinese (<= 55 chars), grounded strictly in the provided text without inventing facts.\n\
- Never duplicate an existing memory; prefer `update` when an existing topic or preference evolved.";

    let mut prompt = String::new();
    if existing_memories.is_empty() {
        prompt.push_str("Existing personal memories: (none)\n");
    } else {
        prompt.push_str("Existing personal memories:\n");
        for (id, cat, fact) in existing_memories.iter().take(24) {
            prompt.push_str(&format!("- [{id}|{cat}] {fact}\n"));
        }
    }
    prompt.push_str(&format!("\nSource: {source_label}\nUser content:\n{clean_user}"));
    if let Some(reply) = assistant_text.map(str::trim).filter(|s| !s.is_empty()) {
        let preview: String = reply.chars().take(800).collect();
        prompt.push_str(&format!("\nCompanion reply:\n{preview}"));
    }

    let raw = run_single_completion(config, sys, Message::user(prompt), 260, true).await?;
    parse_memory_distill_json(&raw)
}

fn observe_companion_turns(rt: &mut Runtime) {
    use ziagent_core::{
        completion::Message as ChatMessage,
        conversation::TurnEnd,
        message::UserContent,
    };

    let Some(bridge) = rt.store.get_resource::<PersonalCompanionBridge>().cloned() else {
        return;
    };
    for entity in crate::evolution_observer::idle_agents_with_new_turn::<RecordedCompanionTurns>(
        rt,
        |r| r.0,
    ) {
        let Some(conv) = rt.store.get::<Conversation>(entity) else {
            continue;
        };
        let Some((_, turn)) = conv.turns().next_back() else {
            continue;
        };
        if !matches!(turn.end, Some(TurnEnd::Answered { .. })) {
            continue;
        }
        let next_idx = turn.index + 1;

        let mut user_parts = Vec::new();
        let mut assistant_parts = Vec::new();
        let mut used_personal_memory_tool = false;
        for entry in conv.entries().skip_while(|e| e.id != turn.start) {
            match entry.message {
                ChatMessage::User { content } if entry.is_users_own() => {
                    for part in content {
                        if let UserContent::Text(v) = part {
                            let t = v.text.trim();
                            if !t.is_empty()
                                && !ziagent_core::conversation::is_attachment_text(t)
                                && !t.starts_with("<delegation_report")
                                && !t.starts_with("<agent_msg")
                                && !t.starts_with("<peer_msg")
                            {
                                user_parts.push(t.to_owned());
                            }
                        }
                    }
                }
                ChatMessage::Assistant(a) => {
                    for call in a.tool_calls() {
                        if call.function.name.as_str() == "personal_memory"
                            && matches!(
                                call.function.arguments["action"].as_str(),
                                Some("save" | "update" | "forget")
                            )
                        {
                            used_personal_memory_tool = true;
                        }
                    }
                    let txt = a.text();
                    if !txt.trim().is_empty() {
                        assistant_parts.push(txt.trim().to_owned());
                    }
                }
                _ => {}
            }
        }

        rt.store.insert(entity, RecordedCompanionTurns(next_idx));
        let user_text = user_parts.join("\n");
        let assistant_text = assistant_parts.join("\n");
        if !user_text.trim().is_empty() && !assistant_text.trim().is_empty() {
            bridge.0.on_turn_settled(CompanionTurnSnapshot {
                turn_index: turn.index,
                user_text,
                assistant_text,
                used_personal_memory_tool,
            });
        }
    }
}

/// 在用户发送新一轮消息前刷新个人智能动态尾部上下文（不触碰静态前缀，零 KV Cache 击穿）。
pub(crate) fn refresh_dynamic_context(rt: &mut Runtime, agent: Entity) {
    let snapshot = rt
        .store
        .get_resource::<PersonalCompanionBridge>()
        .and_then(|bridge| bridge.0.dynamic_context_snapshot());
    match snapshot.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(body) => rt.set_prompt_section(
            PromptSection::new(PERSONAL_CONTEXT_SECTION_TAG, body.to_owned())
                .order(18)
                .dynamic()
                .for_agent(agent),
        ),
        None => rt.remove_prompt_section(PERSONAL_CONTEXT_SECTION_TAG, Some(agent)),
    }
}
