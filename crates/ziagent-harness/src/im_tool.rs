//! 普通/本地会话向远程渠道（QQ/Telegram/Discord/飞书/个人微信）主动发送文本与文件的延迟工具。
//! 与入站网关回路互补：入站消息在本渠道会话内回复自动回到原聊天；本工具让桌面普通页面
//! 也能明确选择一个已存在的远程聊天作为收件人发送。按需经 `tool_search` 加载。
use std::sync::Arc;

use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::message::ToolName;
use ziagent_core::tool::{
    DynamicTool, Scope, ToolExecutionError, ToolOutput, Touches, args_schema,
};
use ziagent_runtime::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImSendAction {
    /// List existing remote chats (one per gateway session chat) that can receive proactive sends.
    ListTargets,
    /// Send text and/or local files to one existing remote chat.
    Send,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImSendArgs {
    /// Action: list_targets / send
    pub action: ImSendAction,
    /// Remote platform: qq / wechat / feishu / telegram / discord (send; optional filter for list_targets).
    #[serde(default)]
    pub platform: Option<String>,
    /// Target remote chat (send): gateway session name (`im-qq-…`), chat key from list_targets, or a direct address without any session (qq `users:<openid>`/`groups:<id>`, telegram numeric chat id, discord numeric id, feishu `ou_…`/`oc_…` id). Omit only when the platform has exactly one existing chat or a defaultTarget is configured.
    #[serde(default)]
    pub target: Option<String>,
    /// Message text to send (send; optional when files are sent alone).
    #[serde(default)]
    pub message: Option<String>,
    /// Absolute local file paths to send as attachments (send; optional).
    #[serde(default)]
    pub files: Option<Vec<String>>,
}

pub trait ImSendHandler: Send + Sync + 'static {
    fn invoke(&self, args: ImSendArgs) -> BoxFuture<'static, Result<Value, String>>;
}

pub(crate) fn install_im_send_tool(rt: &mut Runtime, handler: Arc<dyn ImSendHandler>) {
    if let Some(caps) = rt
        .store
        .get_resource_mut::<crate::capabilities::Capabilities>()
    {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "im_send".into(),
                kind: "native".into(),
                description: "Send messages/files from a local session to a QQ/Telegram/Discord/Feishu/WeChat chat (by session name, chat key, or direct address).".into(),
                source: "ziagent.im_send".into(),
            },
            "im_send".into(),
        );
    }

    let tool = DynamicTool::new(
        ToolName::new("im_send").expect("static tool name"),
        "Proactively send a message and/or local files to an existing remote chat (QQ / Telegram / Discord / Feishu / personal WeChat text). Pick the exact chat via list_targets (session name) or address it directly (qq users:<openid>, groups:<id>; telegram/discord numeric ids; feishu ou_/oc_ ids) — no prior session needed for direct addresses. Files are sent as real attachments; per-file failures are reported back, never silently dropped.",
        args_schema::<ImSendArgs>(),
        move |value| {
            let handler = handler.clone();
            Box::pin(async move {
                let args: ImSendArgs = serde_json::from_value(value)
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
            dynamic: true,
            deferred: Some(DeferredTool {
                capability: "im_send".into(),
                version: "1".into(),
                load_hint: None,
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.im_send".into(),
                version: "1".into(),
                side_effect_scope: "im_send".into(),
                concurrency_safe: false,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}
