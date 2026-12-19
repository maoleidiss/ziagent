use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens_details: Option<PromptTokensDetails>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens_details: Option<CompletionTokensDetails>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i32>,
}

impl Usage {
    pub fn compact_details(&mut self) {
        if self
            .prompt_tokens_details
            .as_ref()
            .is_some_and(|d| d.is_empty())
        {
            self.prompt_tokens_details = None;
        }

        if self
            .completion_tokens_details
            .as_ref()
            .is_some_and(|d| d.is_empty())
        {
            self.completion_tokens_details = None;
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheCreationDetails {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub ephemeral_5m_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub ephemeral_1h_tokens: Option<i32>,
}

impl CacheCreationDetails {
    pub fn is_empty(&self) -> bool {
        self.ephemeral_5m_tokens.is_none() && self.ephemeral_1h_tokens.is_none()
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptTokensDetails {
    #[serde(
        alias = "cache_write_tokens",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::support::zero_as_none"
    )]
    pub cache_creation_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_details: Option<CacheCreationDetails>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub cached_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub audio_tokens: Option<i32>,
}

impl PromptTokensDetails {
    pub fn is_empty(&self) -> bool {
        self.cache_creation_tokens.is_none()
            && self
                .cache_creation_details
                .as_ref()
                .map(|d| d.is_empty())
                .unwrap_or(true)
            && self.cached_tokens.is_none()
            && self.audio_tokens.is_none()
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionTokensDetails {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub accepted_prediction_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub rejected_prediction_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub reasoning_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub audio_tokens: Option<i32>,
}

impl CompletionTokensDetails {
    pub fn is_empty(&self) -> bool {
        self.accepted_prediction_tokens.is_none()
            && self.rejected_prediction_tokens.is_none()
            && self.reasoning_tokens.is_none()
            && self.audio_tokens.is_none()
    }
}
