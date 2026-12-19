use std::sync::Arc;

use derive_more::From;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ModelIden;
use crate::chat::{Binary, CustomPart, ToolCall, ToolResponse};

#[derive(Debug, Clone, Serialize, Deserialize, From)]
pub enum ContentPart {
    #[from(String, &String, &str)]
    Text(String),
    #[from]
    Binary(Binary),
    #[from]
    ToolCall(ToolCall),
    #[from]
    ToolResponse(ToolResponse),
    #[from(ignore)]
    ThoughtSignature(String),
    #[from(ignore)]
    ReasoningContent(String),
    #[from]
    Custom(CustomPart),
}

impl ContentPart {
    pub fn from_text(text: impl Into<String>) -> Self { Self::Text(text.into()) }

    pub fn from_binary_base64(
        content_type: impl Into<String>,
        content: impl Into<Arc<str>>,
        name: Option<String>,
    ) -> Self {
        Self::Binary(Binary::from_base64(content_type, content, name))
    }

    pub fn from_binary_url(
        content_type: impl Into<String>,
        url: impl Into<String>,
        name: Option<String>,
    ) -> Self {
        Self::Binary(Binary::from_url(content_type, url, name))
    }

    pub fn from_custom(data: Value, model_iden: Option<ModelIden>) -> Self {
        Self::Custom(CustomPart { data, model_iden })
    }

    pub fn as_text(&self) -> Option<&str> {
        match self { Self::Text(s) => Some(s.as_str()), _ => None }
    }

    pub fn into_text(self) -> Option<String> {
        match self { Self::Text(s) => Some(s), _ => None }
    }

    pub fn as_tool_call(&self) -> Option<&ToolCall> {
        match self { Self::ToolCall(tc) => Some(tc), _ => None }
    }

    pub fn as_thought_signature(&self) -> Option<&str> {
        match self { Self::ThoughtSignature(s) => Some(s.as_str()), _ => None }
    }

    pub fn as_reasoning_content(&self) -> Option<&str> {
        match self { Self::ReasoningContent(s) => Some(s.as_str()), _ => None }
    }
}
