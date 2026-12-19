use crate::chat::{CompletionTokensDetails, PromptTokensDetails, Usage};
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct RespUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens_details: Option<InputTokensDetails>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens_details: Option<OutputTokensDetails>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i32>,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct InputTokensDetails {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub cache_write_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub cached_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub audio_tokens: Option<i32>,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct OutputTokensDetails {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub accepted_prediction_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub rejected_prediction_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub reasoning_tokens: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::support::zero_as_none")]
    pub audio_tokens: Option<i32>,
}

impl From<InputTokensDetails> for PromptTokensDetails {
    fn from(value: InputTokensDetails) -> Self {
        PromptTokensDetails {
            cache_creation_tokens: value.cache_write_tokens,
            cache_creation_details: None,
            cached_tokens: value.cached_tokens,
            audio_tokens: value.audio_tokens,
        }
    }
}

impl From<OutputTokensDetails> for CompletionTokensDetails {
    fn from(value: OutputTokensDetails) -> Self {
        CompletionTokensDetails {
            accepted_prediction_tokens: value.accepted_prediction_tokens,
            rejected_prediction_tokens: value.rejected_prediction_tokens,
            reasoning_tokens: value.reasoning_tokens,
            audio_tokens: value.audio_tokens,
        }
    }
}

impl From<RespUsage> for Usage {
    fn from(value: RespUsage) -> Self {
        Usage {
            prompt_tokens: value.input_tokens,
            prompt_tokens_details: value.input_tokens_details.map(Into::into),
            completion_tokens: value.output_tokens,
            completion_tokens_details: value.output_tokens_details.map(Into::into),
            total_tokens: value.total_tokens,
        }
    }
}
