//! PC ↔ PC 跨机协同延迟工具（按需经 `tool_search` 加载，不污染常驻工具 KV 前缀）。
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
pub enum PeerNodeAction {
    /// List trusted peer computers (Windows / macOS / Linux) paired with this workstation.
    ListPeers,
    /// List open/saved sessions on a target peer computer.
    ListSessions,
    /// Inspect compact status and recent messages of a session on a peer computer.
    InspectSession,
    /// Send a prompt/message to an existing (or newly opened) session on a peer computer.
    SendMessage,
    /// Delegate a task asynchronously to a peer computer; returns immediately and reports back via <peer_report> upon completion.
    DelegateTask,
    /// Trigger bidirectional PersonalSpace (Moments / Notes / Profile) vector sync with a peer computer.
    SyncPersonal,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeerNodeArgs {
    /// Action: list_peers / list_sessions / inspect_session / send_message / delegate_task / sync_personal
    pub action: PeerNodeAction,
    /// Target peer workstation name, peer_id, or endpoint_id (required except for list_peers).
    #[serde(default)]
    pub peer: Option<String>,
    /// Optional target session ID on the peer computer (for inspect_session / send_message).
    #[serde(default)]
    pub session_id: Option<String>,
    /// Optional remote workspace directory when opening a new remote session/delegation.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Short task title (recommended for delegate_task).
    #[serde(default)]
    pub title: Option<String>,
    /// Task instructions or prompt body (required for delegate_task; optional if message is set).
    #[serde(default)]
    pub instructions: Option<String>,
    /// Message text to deliver to the remote peer session (for send_message).
    #[serde(default)]
    pub message: Option<String>,
    /// Input mode: "steer" or "queue" (optional, defaults to "steer").
    #[serde(default)]
    pub mode: Option<String>,
}

pub trait PeerNodeHandler: Send + Sync + 'static {
    fn invoke(&self, args: PeerNodeArgs) -> BoxFuture<'static, Result<Value, String>>;
}

pub(crate) fn install_peer_node_tool(rt: &mut Runtime, handler: Arc<dyn PeerNodeHandler>) {
    if let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>() {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "peer_node".into(),
                kind: "native".into(),
                description: "Collaborate across paired Windows/macOS/Linux ZiAgent workstations over E2EE iroh QUIC: list peers, inspect remote sessions, send messages, delegate async cross-machine tasks, and sync Personal Space.".into(),
                source: "ziagent.peer_mesh".into(),
            },
            "peer_node".into(),
        );
    }

    let tool = DynamicTool::new(
        ToolName::new("peer_node").expect("static tool name"),
        "Cross-computer ZiAgent mesh collaboration tool (Win/Mac/Linux over E2EE QUIC). Supports list_peers, list_sessions, inspect_session, send_message, delegate_task (async with <peer_report> wakeup), and sync_personal.",
        args_schema::<PeerNodeArgs>(),
        move |value| {
            let handler = handler.clone();
            Box::pin(async move {
                let args: PeerNodeArgs = serde_json::from_value(value)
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
                capability: "peer_node".into(),
                version: "1".into(),
                load_hint: None,
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.peer_mesh".into(),
                version: "1".into(),
                side_effect_scope: "peer_mesh".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
}
