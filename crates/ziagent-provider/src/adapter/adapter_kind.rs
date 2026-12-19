use crate::adapter::Adapter as _;
use crate::adapter::adapters::{AnthropicAdapter, GeminiAdapter, OpenAIAdapter, OpenAIRespAdapter};
use crate::{ModelName, Result};
use derive_more::Display;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, Display, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum AdapterKind {
    OpenAI,
    OpenAIResp,
    Gemini,
    Anthropic,
}
impl AdapterKind {
    pub fn all() -> &'static [Self] {
        &[
            Self::OpenAI,
            Self::OpenAIResp,
            Self::Gemini,
            Self::Anthropic,
        ]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAI => "OpenAI",
            Self::OpenAIResp => "OpenAIResp",
            Self::Gemini => "Gemini",
            Self::Anthropic => "Anthropic",
        }
    }
    pub fn as_lower_str(&self) -> &'static str {
        match self {
            Self::OpenAI => "openai",
            Self::OpenAIResp => "openai_resp",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
        }
    }
    pub fn from_lower_str(s: &str) -> Option<Self> {
        Self::all().iter().copied().find(|k| k.as_lower_str() == s)
    }
    pub fn default_key_env_name(&self) -> Option<&'static str> {
        match self {
            Self::OpenAI => OpenAIAdapter::DEFAULT_API_KEY_ENV_NAME,
            Self::OpenAIResp => OpenAIRespAdapter::DEFAULT_API_KEY_ENV_NAME,
            Self::Gemini => GeminiAdapter::DEFAULT_API_KEY_ENV_NAME,
            Self::Anthropic => AnthropicAdapter::DEFAULT_API_KEY_ENV_NAME,
        }
    }
    pub(crate) fn from_model_namespace(model: &str) -> Option<Self> {
        ModelName::split_as_namespace_and_name(model)
            .0
            .and_then(Self::from_lower_str)
    }
    pub fn from_model(model: &str) -> Result<Self> {
        Ok(Self::from_model_namespace(model).unwrap_or_else(|| {
            if model.starts_with("gemini") {
                Self::Gemini
            } else if model.starts_with("claude") {
                Self::Anthropic
            } else {
                Self::OpenAI
            }
        }))
    }
}
