use crate::completion::Usage;
use crate::operation::Finish;

use super::completion::MockError;

pub const MOCK_PROVIDER: &str = "mock";

pub fn mock_final(usage: Usage) -> Finish {
    Finish {
        usage,
        ..Finish::default()
    }
}

pub fn mock_final_with_total_tokens(total_tokens: u64) -> Finish {
    mock_final(Usage {
        total_tokens: Some(total_tokens),
        ..Default::default()
    })
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MockStreamEvent {
    Text(String),
    TextStart {
        id: String,
        additional_params: Option<serde_json::Value>,
    },
    TextAdditionalParams(serde_json::Value),
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
        call_id: Option<String>,
    },
    ToolCallNameDelta {
        id: String,
        name: String,
    },
    ToolCallArgumentsDelta {
        id: String,
        arguments: String,
    },
    ToolCallEnd {
        id: String,
    },
    Reasoning {
        id: String,
        text: String,
    },
    ReasoningDelta {
        id: String,
        reasoning: String,
    },
    Unknown(serde_json::Value),
    RequestId(String),
    FinalResponse(Finish),
    Error(MockError),
}

impl MockStreamEvent {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub fn text_start(id: impl Into<String>, additional_params: Option<serde_json::Value>) -> Self {
        Self::TextStart {
            id: id.into(),
            additional_params,
        }
    }

    pub fn tool_call(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: serde_json::Value,
    ) -> Self {
        // 测试夹具自动补默认说明，避免通用必填校验让存量用例批量失败；
        // 需要验证"缺说明被拒"的用例应绕过本夹具直构造 ToolCall。
        let mut arguments = arguments;
        if let Some(obj) = arguments.as_object_mut() {
            obj.entry("intent_summary".to_owned())
                .or_insert_with(|| serde_json::json!("\u{6d4b}\u{8bd5}\u{8c03}\u{7528}\u{8bf4}\u{660e}"));
        }
        Self::ToolCall {
            id: id.into(),
            name: name.into(),
            arguments,
            call_id: None,
        }
    }

    pub fn with_call_id(mut self, call_id: impl Into<String>) -> Self {
        if let Self::ToolCall { call_id: id, .. } = &mut self {
            *id = Some(call_id.into());
        }
        self
    }

    pub fn tool_call_name_delta(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::ToolCallNameDelta {
            id: id.into(),
            name: name.into(),
        }
    }

    pub fn tool_call_arguments_delta(id: impl Into<String>, arguments: impl Into<String>) -> Self {
        Self::ToolCallArgumentsDelta {
            id: id.into(),
            arguments: arguments.into(),
        }
    }

    pub fn tool_call_end(id: impl Into<String>) -> Self {
        Self::ToolCallEnd { id: id.into() }
    }

    pub fn reasoning(reasoning: impl Into<String>) -> Self {
        Self::Reasoning {
            id: "reasoning-0".to_string(),
            text: reasoning.into(),
        }
    }

    pub fn with_reasoning_id(mut self, reasoning_id: impl Into<String>) -> Self {
        if let Self::Reasoning { id, .. } = &mut self {
            *id = reasoning_id.into();
        }
        self
    }

    pub fn reasoning_delta(reasoning: impl Into<String>) -> Self {
        Self::reasoning_delta_with_id("reasoning-0", reasoning)
    }

    pub fn reasoning_delta_with_id(id: impl Into<String>, reasoning: impl Into<String>) -> Self {
        Self::ReasoningDelta {
            id: id.into(),
            reasoning: reasoning.into(),
        }
    }

    pub fn unknown(value: serde_json::Value) -> Self {
        Self::Unknown(value)
    }

    pub fn final_response(usage: Usage) -> Self {
        Self::FinalResponse(mock_final(usage))
    }

    pub fn final_response_with_default_usage() -> Self {
        Self::FinalResponse(mock_final(Usage::default()))
    }

    pub fn final_response_with_total_tokens(total_tokens: u64) -> Self {
        Self::FinalResponse(mock_final_with_total_tokens(total_tokens))
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::Error(MockError::provider(message))
    }
}
