use crate::chat::{MessageContent, ToolCall, ToolResponse};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,

    pub content: MessageContent,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<MessageOptions>,
}

impl ChatMessage {
    pub fn system(content: impl Into<MessageContent>) -> Self {
        Self {
            role: ChatRole::System,
            content: content.into(),
            options: None,
        }
    }

    pub fn assistant(content: impl Into<MessageContent>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            options: None,
        }
    }

    pub fn user(content: impl Into<MessageContent>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            options: None,
        }
    }

    pub fn tool(content: impl Into<MessageContent>) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            options: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum CacheControl {
    Ephemeral,
    Memory,
    Ephemeral5m,
    Ephemeral1h,
    Ephemeral24h,
}

impl From<CacheControl> for MessageOptions {
    fn from(cache_control: CacheControl) -> Self {
        Self {
            cache_control: Some(cache_control),
            phase: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, derive_more::Display)]
#[allow(missing_docs)]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

impl From<Vec<ToolCall>> for ChatMessage {
    fn from(tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: MessageContent::from(tool_calls),
            options: None,
        }
    }
}

impl From<ToolResponse> for ChatMessage {
    fn from(value: ToolResponse) -> Self {
        ChatMessage::tool(value)
    }
}

impl From<Vec<ToolResponse>> for ChatMessage {
    fn from(responses: Vec<ToolResponse>) -> Self {
        ChatMessage::tool(MessageContent::from(responses))
    }
}
