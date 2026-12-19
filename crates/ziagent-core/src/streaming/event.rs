use serde::{Deserialize, Serialize};

use crate::message::{AssistantContent, ToolName};

use super::UnknownPayload;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Part(u32);

impl Part {
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    Text,
    Reasoning,
    ToolCall,
    Image,
    Opaque,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum StreamEvent {
    Start {
        part: Part,
        kind: PartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<ToolName>,
    },
    Text {
        part: Part,
        text: String,
    },
    Reasoning {
        part: Part,
        text: String,
    },
    Arguments {
        part: Part,
        json: String,
    },
    End {
        part: Part,
        content: AssistantContent,
    },
}

impl StreamEvent {
    pub const fn part(&self) -> Part {
        match self {
            Self::Start { part, .. }
            | Self::Text { part, .. }
            | Self::Reasoning { part, .. }
            | Self::Arguments { part, .. }
            | Self::End { part, .. } => *part,
        }
    }

    pub fn whole(part: Part, content: &AssistantContent) -> Vec<Self> {
        let name = content
            .as_tool_call()
            .map(|call| call.function.name.clone());
        let start = Self::Start {
            part,
            kind: PartKind::of(content),
            name,
        };
        let end = Self::End {
            part,
            content: content.clone(),
        };
        [start]
            .into_iter()
            .chain(Self::fragment(part, content))
            .chain([end])
            .collect()
    }

    pub(crate) fn fragment(part: Part, content: &AssistantContent) -> Option<Self> {
        match content {
            AssistantContent::Text(text) if !text.text.is_empty() => Some(Self::Text {
                part,
                text: text.text.clone(),
            }),
            AssistantContent::Reasoning(reasoning) if !reasoning.text.is_empty() => {
                Some(Self::Reasoning {
                    part,
                    text: reasoning.text.clone(),
                })
            }
            AssistantContent::ToolCall(call) => {
                let json = call.function.raw_arguments();
                (!json.is_empty()).then_some(Self::Arguments { part, json })
            }
            _ => None,
        }
    }
}

impl PartKind {
    pub(crate) const fn of(content: &AssistantContent) -> Self {
        match content {
            AssistantContent::Text(_) => Self::Text,
            AssistantContent::Reasoning(_) => Self::Reasoning,
            AssistantContent::ToolCall(_) => Self::ToolCall,
            AssistantContent::Image(_) => Self::Image,
            AssistantContent::Opaque(_) => Self::Opaque,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "item", content = "value", rename_all = "snake_case")]
pub enum Item<E> {
    Event(E),
    Unknown(UnknownPayload),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStreamKind {
    Stdout,
    Stderr,
}

/// 统一工具执行生命周期事件信封（与模型内容流 `StreamEvent` 正交分离）。
/// 每个 `call_id` 严格满足：恰好 1 次 `Started` → 0..N 次中间事件 → 恰好 1 次终态（`Settled` / `Error` / `Cancelled`），且 `seq` 单调递增。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolEventEnvelope {
    pub version: u16,
    pub session_id: String,
    pub turn_id: u64,
    pub call_id: String,
    pub execution_id: String,
    pub attempt: u32,
    pub seq: u64,
    pub timestamp_ms: u64,
    pub tool: String,
    pub event: ToolEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ToolEvent {
    Started {
        args_hash: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        effects: Vec<String>,
    },
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completed: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u64>,
    },
    OutputChunk {
        stream: OutputStreamKind,
        text: String,
        offset: u64,
    },
    Artifact {
        id: String,
        media_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    Settled {
        status: String,
        elapsed_ms: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    Error {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        message: String,
        retryable: bool,
        model_can_repair: bool,
    },
    Cancelled {
        reason: String,
    },
}

impl ToolEvent {
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Settled { .. } | Self::Error { .. } | Self::Cancelled { .. }
        )
    }
}

const _: fn() = || {
    fn assert_wire<T: Clone + Send + Sync + 'static + Serialize + serde::de::DeserializeOwned>() {}
    assert_wire::<StreamEvent>();
    assert_wire::<Item<StreamEvent>>();
    assert_wire::<OutputStreamKind>();
    assert_wire::<ToolEvent>();
    assert_wire::<ToolEventEnvelope>();
};
