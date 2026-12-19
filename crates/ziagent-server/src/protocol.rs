//! 前后端共享协议与只读 DTO 契约。
//! 前端（Desktop / Mobile / Web）只依赖本模块，不直接触碰后端 Runtime/Harness 内部。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use ziagent_harness::{
    activity::{RunActivity, ToolPresentation},
    agents::{
        BoardTask, BotAvatar, BotGlobalSettings, BotSessionRecord, BotSettingsUpdate, BotSummary,
        BotUpsertRequest, bot_session_dir_for_topic, compose_bot_persona_prompt,
        default_avatar_for, default_bot_workspace_dir, delete_bot_topic_on_disk, get_bot_settings,
        list_bot_sessions_on_disk, read_archived_bot_topics, rename_bot_topic_on_disk,
        resolve_bot_workspace, set_bot_topic_archived, update_bot_settings, valid_topic_name,
    },
    capabilities::CapabilityView,
    command_service::{
        Command, CommandRequest, EvolveCommand, ImageInput, InputMode, MemoryCommand, Reply,
        StrategyMode, TodoCommand,
    },
    entrypoint::{
        ClientPlatform, EntrypointCapabilities, EntrypointKind, EntrypointProfile, FormFactor,
    },
    execution::{ArtifactRef, EventPage, Failure, FailureCode, RunBudget, RunSnapshot, RunStatus},
    group_collab::{
        BotGroupAction, BotGroupArgs, BotGroupHandler, GroupCollabAction, GroupCollabArgs,
        GroupCollabHandler,
    },
    live::{
        CompactionState, ContextBreakdown, DisplayItem, GoalView, PendingInputView, SessionView,
    },
    im_tool::ImSendHandler,
    peer_mesh_tool::PeerNodeHandler,
    personal_companion::{PersonalCompanionHandler, ScheduleToolHandler, SessionArchetype},
    quality::{ContentStyle, OutputStyle, PtcStepStatus, SessionQualityView},
    questions::{Question, QuestionOption, QuestionView},
    rich_results::DisplayAttachment,
    scripts::ScriptProgressView,
    strategies::GoalCriterion,
    todo::{TodoList, TodoPhase, TodoStatus, TodoStep},
    JobView, PreviewDirective, ShellEnvironment, ShellKind, ShellSpec,
};
pub use ziagent_provider::ModelConfig;

/// 连接端形态标识；由后端映射为 `EntrypointKind` 并在服务端统一合并入口提示词。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    #[default]
    Desktop,
    Mobile,
    MobileChat,
    MobileMuse,
    MobileBotAdmin,
    Web,
    GatewayQq,
    GatewayWechat,
    GatewayWecom,
    GatewayFeishu,
    GatewayTelegram,
    GatewayDiscord,
    Schedule,
    Rpc,
    Ssh,
}

impl ClientKind {
    pub fn entrypoint_kind(self) -> EntrypointKind {
        match self {
            Self::Desktop => EntrypointKind::Desktop,
            Self::Mobile | Self::MobileChat => EntrypointKind::MobileChat,
            Self::MobileMuse => EntrypointKind::MobileMuse,
            Self::MobileBotAdmin => EntrypointKind::MobileBotAdmin,
            Self::Web => EntrypointKind::Web,
            Self::GatewayQq => EntrypointKind::GatewayQq,
            Self::GatewayWechat => EntrypointKind::GatewayWechat,
            Self::GatewayWecom => EntrypointKind::GatewayWecom,
            Self::GatewayFeishu => EntrypointKind::GatewayFeishu,
            Self::GatewayTelegram => EntrypointKind::GatewayTelegram,
            Self::GatewayDiscord => EntrypointKind::GatewayDiscord,
            Self::Schedule => EntrypointKind::Schedule,
            Self::Rpc => EntrypointKind::Rpc,
            Self::Ssh => EntrypointKind::Ssh,
        }
    }
}

/// 前端接入能力画像。所有前端共享同一核心引擎，只声明结构化呈现能力与开关。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientProfile {
    pub kind: ClientKind,
    pub interactive: bool,
    pub supports_images: bool,
    #[serde(default)]
    pub sidebar_preview: bool,
    #[serde(default)]
    pub visual_components: bool,
    /// 兼容保留字段；正式入口提示词统一由 Rust 后端 `ziagent_harness::entrypoint` 生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_hint: Option<String>,
    #[serde(default)]
    pub platform: ClientPlatform,
    #[serde(default)]
    pub form_factor: FormFactor,
}

impl ClientProfile {
    pub fn to_entrypoint_profile(&self) -> EntrypointProfile {
        let form_factor = if self.form_factor == FormFactor::Unknown && self.kind == ClientKind::Desktop {
            FormFactor::Desktop
        } else {
            self.form_factor
        };
        EntrypointProfile {
            kind: self.kind.entrypoint_kind(),
            capabilities: EntrypointCapabilities {
                sidebar_preview: self.sidebar_preview || self.kind == ClientKind::Desktop,
                visual_components: self.visual_components && self.kind == ClientKind::Desktop,
                supports_images: self.supports_images,
            },
            platform: self.platform,
            form_factor,
        }
    }

    pub fn from_entrypoint(ep: &EntrypointProfile) -> Self {
        let kind = match ep.kind {
            EntrypointKind::Desktop => ClientKind::Desktop,
            EntrypointKind::MobileChat => ClientKind::MobileChat,
            EntrypointKind::MobileMuse => ClientKind::MobileMuse,
            EntrypointKind::MobileBotAdmin => ClientKind::MobileBotAdmin,
            EntrypointKind::Web => ClientKind::Web,
            EntrypointKind::GatewayQq => ClientKind::GatewayQq,
            EntrypointKind::GatewayWechat => ClientKind::GatewayWechat,
            EntrypointKind::GatewayWecom => ClientKind::GatewayWecom,
            EntrypointKind::GatewayFeishu => ClientKind::GatewayFeishu,
            EntrypointKind::GatewayTelegram => ClientKind::GatewayTelegram,
            EntrypointKind::GatewayDiscord => ClientKind::GatewayDiscord,
            EntrypointKind::Schedule => ClientKind::Schedule,
            EntrypointKind::Rpc => ClientKind::Rpc,
            EntrypointKind::Ssh => ClientKind::Ssh,
        };
        Self {
            kind,
            interactive: matches!(
                ep.kind,
                EntrypointKind::Desktop
                    | EntrypointKind::MobileChat
                    | EntrypointKind::MobileMuse
                    | EntrypointKind::MobileBotAdmin
                    | EntrypointKind::Web
            ),
            supports_images: ep.capabilities.supports_images,
            sidebar_preview: ep.capabilities.sidebar_preview,
            visual_components: ep.capabilities.visual_components,
            prompt_hint: None,
            platform: ep.platform,
            form_factor: ep.form_factor,
        }
    }
}

impl Default for ClientProfile {
    fn default() -> Self {
        Self {
            kind: ClientKind::Desktop,
            interactive: true,
            supports_images: true,
            sidebar_preview: false,
            visual_components: false,
            prompt_hint: None,
            platform: ClientPlatform::Unknown,
            form_factor: FormFactor::Unknown,
        }
    }
}

/// 启动一个本地或受管会话后端的统一参数。
#[derive(Clone)]
pub struct SessionLaunch {
    pub config: ModelConfig,
    pub catalog_views: Option<(
        std::sync::Arc<Vec<serde_json::Value>>,
        std::sync::Arc<Vec<serde_json::Value>>,
    )>,
    pub workspace: PathBuf,
    pub session_dir: PathBuf,
    pub run_budget: Option<RunBudget>,
    pub client: ClientProfile,
    pub persona_prompt: Option<String>,
    pub model_override: Option<String>,
    pub effort_override: Option<String>,
    pub session_title: Option<String>,
    pub group_collab: Option<std::sync::Arc<dyn GroupCollabHandler>>,
    pub bot_group: Option<(std::sync::Arc<dyn BotGroupHandler>, bool)>,
    pub bot_profile: Option<(BotSummary, PathBuf)>,
    pub personal_companion: Option<std::sync::Arc<dyn PersonalCompanionHandler>>,
    pub schedule_tool: Option<std::sync::Arc<dyn ScheduleToolHandler>>,
    pub peer_node: Option<std::sync::Arc<dyn PeerNodeHandler>>,
    pub im_send: Option<std::sync::Arc<dyn ImSendHandler>>,
}
