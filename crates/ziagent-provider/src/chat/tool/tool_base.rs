use super::{ToolConfig, ToolName};
use crate::chat::CacheControl;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    pub name: ToolName,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_format: Option<Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ToolConfig>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eager_input_streaming: Option<bool>,
}

impl Tool {
    pub fn new(name: impl Into<ToolName>) -> Self {
        Self {
            name: name.into(),
            description: None,
            schema: None,
            custom_format: None,
            strict: None,
            config: None,
            cache_control: None,
            eager_input_streaming: None,
        }
    }
}

impl Tool {
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_schema(mut self, parameters: Value) -> Self {
        self.schema = Some(parameters);
        self
    }
}
