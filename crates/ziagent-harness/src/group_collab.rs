//! 群聊多 Bot 实时协作与跨群通信原生工具桥接。
//! 仅在受管群聊成员会话中按需安装；实际路由、配额、防环与持久化由上层 `GroupOrchestrator` 在同一异步运行时调度。
use std::sync::Arc;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::message::ToolName;
use ziagent_core::tool::{DynamicTool, Scope, ToolExecutionError, ToolOutput, Touches, args_schema};
use ziagent_runtime::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupCollabAction {
    /// Coordinator only: create a task for a member Bot and wake it asynchronously (returns queued immediately).
    AssignTask,
    /// Ask another member Bot in the same group and trigger an async reply wakeup (returns queued immediately).
    AskBot,
    /// Mark a group task done / failed / cancelled with a summary and wake the coordinator.
    FinishTask,
    /// Post a progress update to the group timeline without waking members.
    PostUpdate,
    /// Cross-group relay: send a coordination request or handoff to another group and wake its coordinator.
    RelayGroup,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupCollabArgs {
    /// Action: assign_task / ask_bot / finish_task / post_update / relay_group
    pub action: GroupCollabAction,
    /// Target member handle or display name (assign_task / ask_bot).
    #[serde(default)]
    pub bot: Option<String>,
    /// Short task title (required for assign_task).
    #[serde(default)]
    pub title: Option<String>,
    /// Clear task instructions and deliverables (required for assign_task).
    #[serde(default)]
    pub instructions: Option<String>,
    /// Question for target member (required for ask_bot).
    #[serde(default)]
    pub question: Option<String>,
    /// Related task ID (optional for ask_bot, recommended for finish_task).
    #[serde(default)]
    pub task_id: Option<String>,
    /// Task final status: done (default) / failed / cancelled (finish_task).
    #[serde(default)]
    pub status: Option<String>,
    /// Task summary / update text / cross-group relay body (finish_task / post_update / relay_group).
    #[serde(default)]
    pub summary: Option<String>,
    /// Target group ID or name (required for relay_group).
    #[serde(default)]
    pub group: Option<String>,
}

pub trait GroupCollabHandler: Send + Sync + 'static {
    fn invoke(&self, args: GroupCollabArgs) -> BoxFuture<'static, Result<Value, String>>;
}

pub(crate) fn install_group_collab_tool(rt: &mut Runtime, handler: Arc<dyn GroupCollabHandler>) {
    let tool = DynamicTool::new(
        ToolName::new("group_collab").expect("static tool name"),
        "Multi-Bot group collaboration tool: assign_task, ask_bot, finish_task, post_update, and relay_group. assign_task and ask_bot enqueue asynchronously and wake automatically on reply—finish your turn instead of polling.",
        args_schema::<GroupCollabArgs>(),
        move |value| {
            let handler = handler.clone();
            Box::pin(async move {
                let args: GroupCollabArgs = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = handler
                    .invoke(args)
                    .await
                    .map_err(ToolExecutionError::other)?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(false));

    rt.tools.register_dynamic(
        tool,
        ToolOptions {
            dynamic: false,
            deferred: None,
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.group".into(),
                version: "1".into(),
                side_effect_scope: "group_collab".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotGroupAction {
    /// 列出所有已注册 Bot（含标识、显示名称、简介、执行角色与技能），用于协作选人、单聊或建群。
    ListBots,
    /// 创建或更新一个持久 Bot（支持设置唯一标识、显示名称、一句话简介、角色设定、默认工作文件夹、模型/思考深度等）。
    CreateBot,
    /// 直接向单个已注册持久 Bot 发送单聊消息或任务指令（支持指定新话题或延续最近话题）。
    MessageBot,
    /// 列出当前已有的群聊及其成员、统筹与活跃状态。
    ListGroups,
    /// 自主协调多位已注册 Bot 建立新群聊；只需群聊名称与至少 2 位成员，可选指定统筹与开场指令立即开启协作。
    CreateGroup,
    /// 向指定已有群聊发送消息或任务指令，唤醒群内统筹或被 @ 成员开始处理。
    SendMessage,
    /// 修改已有群聊的名称、成员列表、统筹 Bot 或自动来回上限。
    UpdateGroup,
    /// 读取持久 Bot 单聊会话的最近回合（补「发得出去读不回来」）。
    ReadBotSession,
    /// 读取群时间线与任务板（增量游标）。
    GetGroup,
    /// 删除持久 Bot（需 confirm=true）。
    DeleteBot,
    /// 解散群聊（需 confirm=true）。
    DeleteGroup,
    /// 列出 Bot 的单聊会话（含标题与更新时间）。
    ListBotSessions,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotGroupArgs {
    /// 动作：list_bots / create_bot / message_bot / list_groups / create_group / send_message / update_group / read_bot_session / get_group / delete_bot / delete_group / list_bot_sessions
    pub action: BotGroupAction,
    /// 群聊名称或 Bot 标识 name（create_group 必填；update_group 可选修改；create_bot 可用作 Bot 唯一标识）
    #[serde(default)]
    pub name: Option<String>,
    /// 目标持久 Bot（支持 scope:name、标识 name 或显示名称；message_bot 必填）
    #[serde(default)]
    pub bot: Option<String>,
    /// Bot 作用域：global（默认）或 project（create_bot 可选）
    #[serde(default)]
    pub scope: Option<String>,
    /// Bot 显示名称（create_bot 可选）
    #[serde(default)]
    pub display_name: Option<String>,
    /// Bot 一句话简介（create_bot 可选）
    #[serde(default)]
    pub tagline: Option<String>,
    /// Bot 角色设定与工作规范（create_bot 可选）
    #[serde(default)]
    pub role_prompt: Option<String>,
    /// Bot 默认工作目录绝对路径（create_bot 可选）
    #[serde(default)]
    pub default_workspace: Option<String>,
    /// Bot 基础角色模板：general/explore/researcher/implementer/reviewer/tester（create_bot 可选）
    #[serde(default)]
    pub profile: Option<String>,
    /// Bot 关联技能列表（create_bot 可选）
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    /// Bot 专属模型（create_bot 可选）
    #[serde(default)]
    pub model: Option<String>,
    /// Bot 专属思考深度（create_bot 可选）
    #[serde(default)]
    pub effort: Option<String>,
    /// 是否允许 Bot 在任务内委派子代理（create_bot 可选）
    #[serde(default)]
    pub can_delegate: Option<bool>,
    /// Bot 专属上下文上限（create_bot 可选）
    #[serde(default)]
    pub context_limit: Option<u32>,
    /// Bot 专属单次输出 token 上限（create_bot 可选）
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// 创建时写入的第一条 Bot 记忆（create_bot 可选）
    #[serde(default)]
    pub memory_note: Option<String>,
    /// message_bot 时是否新建独立话题（默认 false，延续该 Bot 最近会话）
    #[serde(default)]
    pub new_topic: Option<bool>,
    /// message_bot 时是否使用紧急插队（steer，默认 false）
    #[serde(default)]
    pub urgent: Option<bool>,
    /// list_bots 简版：true 时每项只回 key/name/profile（v16）
    #[serde(default)]
    pub brief: Option<bool>,
    /// read_bot_session/list_bot_sessions: 目标会话 id（缺省取最近会话）
    #[serde(default)]
    pub session_id: Option<String>,
    /// read_bot_session/get_group: 增量游标（会话条目序号/群消息 seq）
    #[serde(default)]
    pub cursor: Option<u64>,
    /// read_bot_session/get_group: 返回条数上限
    #[serde(default)]
    pub limit: Option<usize>,
    /// delete_bot/delete_group: 必须为 true 才执行删除
    #[serde(default)]
    pub confirm: Option<bool>,
    /// 群成员列表（支持 scope:name、Bot 标识 name 或显示名称；create_group 至少 2 位，若当前 Bot 只指定了另一位协作伙伴会自动将自身加入）
    #[serde(default)]
    pub members: Option<Vec<String>>,
    /// 统筹 Bot（支持 scope:name、name 或显示名称；默认取当前 Bot（若在成员中）或首位成员）
    #[serde(default)]
    pub coordinator: Option<String>,
    /// 自动来回上限（代码 clamp 2..999 为真源，默认继承全局 Bot 设置）
    #[serde(default)]
    pub auto_round_limit: Option<u32>,
    /// 建群后立即发到群里的开场协作指令（create_group 可选；填写后立即唤醒群内成员开始工作）
    #[serde(default)]
    pub initial_message: Option<String>,
    /// 目标群聊 ID 或群聊名称（send_message / update_group 必填）
    #[serde(default)]
    pub group: Option<String>,
    /// 发送给目标群或目标 Bot 的消息正文（send_message / message_bot 必填）
    #[serde(default)]
    pub message: Option<String>,
    /// 可选显式 @ 提及的成员列表（send_message 使用）
    #[serde(default)]
    pub mentions: Option<Vec<String>>,
}

pub trait BotGroupHandler: Send + Sync + 'static {
    fn invoke(&self, args: BotGroupArgs) -> BoxFuture<'static, Result<Value, String>>;
}

pub(crate) fn install_bot_group_tool(
    rt: &mut Runtime,
    handler: Arc<dyn BotGroupHandler>,
    deferred: bool,
) {
    if deferred
        && let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>()
    {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "bot_group".into(),
                kind: "native".into(),
                description: "查看、创建或直接联系单个持久 Bot，以及创建并协同多 Bot 群聊。".into(),
                source: "ziagent.group".into(),
            },
            "bot_group".into(),
        );
    }

    let tool = DynamicTool::new(
        ToolName::new("bot_group").expect("static tool name"),
        "内置持久 Bot 管理与群聊协作工具。支持查询 Bot(list_bots)、创建或更新持久 Bot(create_bot)、直接联系单个 Bot 发消息(message_bot)、查询群聊(list_groups)、创建多 Bot 群聊(create_group)、群聊发消息(send_message)及更新群配置(update_group)、读 Bot 单聊(read_bot_session)、读群时间线与任务板(get_group)、删除 Bot/群(delete_bot/delete_group，需 confirm=true)、列 Bot 会话(list_bot_sessions)。",
        args_schema::<BotGroupArgs>(),
        move |value| {
            let handler = handler.clone();
            Box::pin(async move {
                let args: BotGroupArgs = serde_json::from_value(value)
                    .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                let out = handler
                    .invoke(args)
                    .await
                    .map_err(ToolExecutionError::other)?;
                Ok(ToolOutput::json(out))
            })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(false));

    rt.tools.register_dynamic(
        tool,
        ToolOptions {
            dynamic: deferred,
            deferred: deferred.then(|| DeferredTool {
                capability: "bot_group".into(),
                version: "1".into(),
                load_hint: None,
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.group".into(),
                version: "1".into(),
                side_effect_scope: "bot_group".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}
