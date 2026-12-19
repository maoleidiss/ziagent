use serde::{Deserialize, Serialize};

use crate::chat::ChatStream;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StopReason {
    Completed(String),
    MaxTokens(String),
    ToolCall(String),
    ContentFilter(String),
    StopSequence(String),
    Other(String),
}

impl From<String> for StopReason {
    fn from(reason: String) -> Self {
        match reason.as_str() {
            "stop" | "end_turn" | "STOP" | "COMPLETE" | "completed" => Self::Completed(reason),

            "length"
            | "max_tokens"
            | "MAX_TOKENS"
            | "incomplete"
            | "max_output_tokens"
            | "model_context_window_exceeded"
            | "model_length" => Self::MaxTokens(reason),

            "tool_calls" | "tool_use" | "function_call" => Self::ToolCall(reason),

            "content_filter"
            | "refusal"
            | "SAFETY"
            | "RECITATION"
            | "BLOCKLIST"
            | "PROHIBITED_CONTENT"
            | "SPII"
            | "IMAGE_SAFETY"
            | "IMAGE_PROHIBITED_CONTENT"
            | "IMAGE_RECITATION"
            | "LANGUAGE"
            | "ERROR_TOXIC" => Self::ContentFilter(reason),

            "stop_sequence" | "STOP_SEQUENCE" => Self::StopSequence(reason),

            _ => Self::Other(reason),
        }
    }
}

impl StopReason {
    pub fn raw(&self) -> &str {
        match self {
            Self::Completed(s)
            | Self::MaxTokens(s)
            | Self::ToolCall(s)
            | Self::ContentFilter(s)
            | Self::StopSequence(s)
            | Self::Other(s) => s,
        }
    }
}

impl PartialEq for StopReason {
    fn eq(&self, other: &Self) -> bool {
        core::mem::discriminant(self) == core::mem::discriminant(other)
    }
}

impl Eq for StopReason {}

impl std::fmt::Display for StopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.raw())
    }
}

pub struct ChatStreamResponse {
    pub stream: ChatStream,
}
