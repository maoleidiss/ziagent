//! 多入口身份、能力画像与分层系统提示词合并（静态主入口前缀 + 动态切换/开关尾注）。
use serde::{Deserialize, Serialize};
use ziagent_runtime::prelude::*;

pub const ENTRYPOINT_SECTION_TAG: &str = "ziagent.entrypoint";
pub const ORIGIN_DELTA_SECTION_TAG: &str = "ziagent.origin_delta";

/// 消息/会话真实接入入口，由服务端传输边界判定。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntrypointKind {
    Desktop,
    #[default]
    Web,
    MobileChat,
    MobileMuse,
    MobileBotAdmin,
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

impl EntrypointKind {
    pub fn is_remote(self) -> bool {
        matches!(
            self,
            Self::MobileChat
                | Self::MobileBotAdmin
                | Self::GatewayQq
                | Self::GatewayWechat
                | Self::GatewayWecom
                | Self::GatewayFeishu
                | Self::GatewayTelegram
                | Self::GatewayDiscord
        )
    }

    pub fn remote_label(self) -> Option<&'static str> {
        match self {
            Self::GatewayQq => Some("QQ"),
            Self::GatewayWechat => Some("WeChat"),
            Self::GatewayWecom => Some("WeCom"),
            Self::GatewayFeishu => Some("Feishu"),
            Self::GatewayTelegram => Some("Telegram"),
            Self::GatewayDiscord => Some("Discord"),
            Self::MobileChat | Self::MobileBotAdmin => Some("Mobile"),
            _ => None,
        }
    }
}

/// 接入设备操作系统平台（与入口类型正交，不破坏静态 KV 前缀）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientPlatform {
    #[default]
    Unknown,
    Windows,
    Macos,
    Linux,
    Android,
    Ios,
}

impl ClientPlatform {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Unknown => None,
            Self::Windows => Some("Windows"),
            Self::Macos => Some("macOS"),
            Self::Linux => Some("Linux"),
            Self::Android => Some("Android"),
            Self::Ios => Some("iOS"),
        }
    }
}

/// 接入设备屏幕形态（手机 / 平板 / 桌面，用于正交适配回复节奏与排版）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFactor {
    #[default]
    Unknown,
    Desktop,
    Phone,
    Tablet,
}

impl FormFactor {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Unknown => None,
            Self::Desktop => Some("desktop"),
            Self::Phone => Some("phone"),
            Self::Tablet => Some("tablet"),
        }
    }
}

/// 入口声明的结构化呈现与开关能力（仅传递布尔能力，不允许客户端传入原始系统提示词）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntrypointCapabilities {
    #[serde(default)]
    pub sidebar_preview: bool,
    #[serde(default)]
    pub visual_components: bool,
    #[serde(default)]
    pub supports_images: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntrypointProfile {
    #[serde(default)]
    pub kind: EntrypointKind,
    #[serde(default)]
    pub capabilities: EntrypointCapabilities,
    #[serde(default)]
    pub platform: ClientPlatform,
    #[serde(default)]
    pub form_factor: FormFactor,
}

impl EntrypointProfile {
    pub fn desktop(visual_components: bool) -> Self {
        Self {
            kind: EntrypointKind::Desktop,
            capabilities: EntrypointCapabilities {
                sidebar_preview: true,
                visual_components,
                supports_images: true,
            },
            platform: ClientPlatform::Unknown,
            form_factor: FormFactor::Desktop,
        }
    }

    pub fn remote(kind: EntrypointKind) -> Self {
        Self {
            kind,
            capabilities: EntrypointCapabilities {
                sidebar_preview: false,
                visual_components: false,
                supports_images: true,
            },
            platform: ClientPlatform::Unknown,
            form_factor: FormFactor::Unknown,
        }
    }

    pub fn mobile(
        kind: EntrypointKind,
        platform: ClientPlatform,
        form_factor: FormFactor,
    ) -> Self {
        Self {
            kind,
            capabilities: EntrypointCapabilities {
                sidebar_preview: false,
                visual_components: false,
                supports_images: true,
            },
            platform,
            form_factor,
        }
    }

    pub fn with_device(mut self, platform: ClientPlatform, form_factor: FormFactor) -> Self {
        self.platform = platform;
        self.form_factor = form_factor;
        self
    }

    pub fn device_suffix(&self) -> Option<String> {
        match (self.platform.label(), self.form_factor.label()) {
            (Some(p), Some(f)) => Some(format!("{p} {f}")),
            (Some(p), None) => Some(p.to_owned()),
            (None, Some(f)) => Some(f.to_owned()),
            (None, None) => None,
        }
    }
}

/// Runtime 持有的入口状态：锁定初始静态入口以保护 KV Cache，同时追踪当前活跃入口与开关。
#[derive(Clone, Debug, Default)]
pub struct EntrypointHost {
    pub initial: Option<EntrypointProfile>,
    pub active: EntrypointProfile,
}

const DESKTOP_SIDEBAR_NOTICE: &str = "Running in ZiAgent Desktop workbench with an interactive right preview pane (`desktop_preview` is already available directly): supports `code`, `document` (PDF/DOCX/XLSX/CSV/EPUB/MD), `image`, `html`/`game`, `browser`, `terminal`, and `window` across `target` (`preview` | `preview_tab` | `split` | `window`). `open` queues asynchronously (`ack_status=\"queued\"`); use `desktop_preview(action=\"state\")` when you need to confirm open tabs or render acks (render failures and user file-saves also arrive via `ziagent.preview_delta`). Proactively preview generated HTML/images/reports or key code files when helpful.";

const DESKTOP_VISUAL_HARD_RULE: &str = "Desktop rich visual components are enabled. Hard rule: never load `skill:desktop_ui` until all substantive work, investigation, and tool calls are finished; only load `skill:desktop_ui` via `tool_search` right before composing the final reply.";

/// Generate concise static entrypoint section for SystemPrompt (zero scenario bloat).
pub fn entrypoint_system_prompt(profile: &EntrypointProfile) -> Option<String> {
    match profile.kind {
        EntrypointKind::Desktop => {
            let mut lines = Vec::new();
            if profile.capabilities.sidebar_preview {
                lines.push(DESKTOP_SIDEBAR_NOTICE);
            }
            if profile.capabilities.visual_components {
                lines.push(DESKTOP_VISUAL_HARD_RULE);
            }
            if lines.is_empty() {
                Some("Running in ZiAgent Desktop workbench.".to_owned())
            } else {
                Some(lines.join("\n"))
            }
        }
        EntrypointKind::MobileMuse => Some(match profile.device_suffix() {
            Some(dev) => format!(
                "Running via ZiAgent Personal Companion entrypoint ({dev}) for continuous personal assistance."
            ),
            None => "Running via ZiAgent Personal Companion entrypoint for continuous personal assistance.".to_owned(),
        }),
        EntrypointKind::GatewayQq
        | EntrypointKind::GatewayWechat
        | EntrypointKind::GatewayWecom
        | EntrypointKind::GatewayFeishu
        | EntrypointKind::GatewayTelegram
        | EntrypointKind::GatewayDiscord => {
            let label = profile.kind.remote_label().unwrap_or("remote gateway");
            Some(format!(
                "Currently conversing remotely via {label}. Attachments produced by tools (images, generated files, audio, video) in this turn are forwarded to this chat automatically when the channel supports them; if delivery fails the chat receives an explicit failure note. To send one specific local file (e.g. an HTML report you wrote) to this chat, put a line of its own in your final reply exactly like: [附加 file: C:\\absolute\\path\\report.html] using kind image/audio/video/document/text/file as appropriate — the gateway turns that line into an attachment and removes it from the visible text. Paths merely mentioned in prose are not sent. Inbound attachments from the remote user arrive as [附件: name（类型，N 字节）] notes with the file content attached to the message. Remote users may also send standalone slash commands (e.g. /status, /model, /new, /compact, /stop; /help lists them) — the gateway handles those directly, so they normally will not reach you; if one does arrive as plain text, point the user to /help."
            ))
        }
        EntrypointKind::MobileChat | EntrypointKind::MobileBotAdmin => {
            let role = if profile.kind == EntrypointKind::MobileBotAdmin {
                "Bot workspace"
            } else {
                "remote session"
            };
            Some(match profile.device_suffix() {
                Some(dev) => format!(
                    "Currently conversing remotely via ZiAgent Mobile {role} ({dev}); keep responses readable on mobile screens without relying on a desktop side pane."
                ),
                None => "Currently conversing remotely.".to_owned(),
            })
        }
        EntrypointKind::Schedule => {
            Some("Running as an automated scheduled task; execute concisely and report verifiable results.".to_owned())
        }
        EntrypointKind::Web | EntrypointKind::Rpc | EntrypointKind::Ssh => None,
    }
}

/// Dynamic tail overlay when switching entrypoints/toggles mid-session without breaking KV Cache.
pub fn entrypoint_delta_overlay(
    initial: &EntrypointProfile,
    active: &EntrypointProfile,
) -> Option<String> {
    if initial == active {
        return None;
    }
    let delta = if active.kind != initial.kind
        || active.platform != initial.platform
        || active.form_factor != initial.form_factor
    {
        match active.kind {
            EntrypointKind::Desktop => entrypoint_system_prompt(active),
            EntrypointKind::MobileMuse => Some(match active.device_suffix() {
                Some(dev) => format!(
                    "Switched to ZiAgent Personal Companion entrypoint ({dev}) for this turn."
                ),
                None => "Switched to ZiAgent Personal Companion entrypoint for this turn.".to_owned(),
            }),
            other if other.is_remote() => Some(match other.remote_label() {
                Some(label)
                    if other != EntrypointKind::MobileChat
                        && other != EntrypointKind::MobileBotAdmin =>
                {
                    format!("Currently conversing remotely via {label} on this turn.")
                }
                _ => match active.device_suffix() {
                    Some(dev) => format!(
                        "Currently conversing remotely via ZiAgent Mobile ({dev}) on this turn."
                    ),
                    None => "Currently conversing remotely on this turn.".to_owned(),
                },
            }),
            _ => Some("Switched to local session entrypoint for this turn.".to_owned()),
        }
    } else if active.kind == EntrypointKind::Desktop {
        let mut notes = Vec::new();
        if active.capabilities.sidebar_preview != initial.capabilities.sidebar_preview {
            if active.capabilities.sidebar_preview {
                notes.push(DESKTOP_SIDEBAR_NOTICE);
            } else {
                notes.push("Desktop preview pane is disabled for this turn.");
            }
        }
        if active.capabilities.visual_components != initial.capabilities.visual_components {
            if active.capabilities.visual_components {
                notes.push(DESKTOP_VISUAL_HARD_RULE);
            } else {
                notes.push("Desktop visual components disabled by user; reply with standard Markdown/LaTeX.");
            }
        }
        (!notes.is_empty()).then(|| notes.join("\n"))
    } else {
        None
    };
    if delta.is_some() && delta == entrypoint_system_prompt(initial) {
        return None;
    }
    delta
}

/// 锁定会话初始入口（写入静态 SystemPrompt.sections，进入系统级 KV Cache）。
pub fn install_initial_entrypoint(rt: &mut Runtime, agent: Entity, profile: EntrypointProfile) {
    let host = rt.store.resource_mut::<EntrypointHost>();
    host.initial = Some(profile.clone());
    host.active = profile.clone();
    rt.remove_prompt_section(ORIGIN_DELTA_SECTION_TAG, Some(agent));
    if let Some(text) = entrypoint_system_prompt(&profile) {
        rt.set_prompt_section(
            PromptSection::new(ENTRYPOINT_SECTION_TAG, text)
                .order(10)
                .for_agent(agent),
        );
    } else {
        rt.remove_prompt_section(ENTRYPOINT_SECTION_TAG, Some(agent));
    }
}

/// 会话中更新当前活跃入口或能力开关：绝不改动静态前缀，仅按需写入动态尾部 overlay。
pub fn update_active_entrypoint(rt: &mut Runtime, agent: Entity, profile: EntrypointProfile) {
    let initial = {
        let host = rt.store.resource_mut::<EntrypointHost>();
        if host.initial.is_none() {
            install_initial_entrypoint(rt, agent, profile);
            return;
        }
        host.active = profile.clone();
        host.initial.clone().unwrap()
    };
    if let Some(delta) = entrypoint_delta_overlay(&initial, &profile) {
        rt.set_prompt_section(
            PromptSection::new(ORIGIN_DELTA_SECTION_TAG, delta)
                .order(15)
                .dynamic()
                .for_agent(agent),
        );
    } else {
        rt.remove_prompt_section(ORIGIN_DELTA_SECTION_TAG, Some(agent));
    }
}

pub fn active_profile(rt: &Runtime) -> EntrypointProfile {
    rt.store
        .get_resource::<EntrypointHost>()
        .map(|h| h.active.clone())
        .unwrap_or_default()
}
