//! 产品执行的公共数据合同；具体准入、执行与恢复仍属于同一 Runtime。
use serde::{Deserialize, Serialize};

use crate::effect::ExecutionRef;
use crate::error::{ErrorKind, ErrorReport};
use crate::tool::{ContentHash, ContextValue, ToolErrorKind};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBudget {
    pub max_model_calls: Option<u64>,
    pub max_tool_calls: Option<u64>,
    pub max_tokens: Option<u64>,
    pub timeout_secs: Option<u64>,
}

impl RunBudget {
    pub fn validate(&self) -> Result<(), ErrorReport> {
        if [
            self.max_model_calls,
            self.max_tool_calls,
            self.max_tokens,
            self.timeout_secs,
        ]
        .contains(&Some(0))
        {
            return Err(
                ErrorReport::new(
                    ErrorKind::Request,
                    "run budget values must be positive (omit for unlimited)",
                )
                .with_code("invalid_budget"),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    BudgetExhausted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub schema_version: u32,
    pub id: String,
    pub runtime_id: String,
    pub owner_agent_id: String,
    pub title: String,
    pub status: RunStatus,
    pub budget: RunBudget,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub tokens: Option<u64>,
    pub usage_incomplete: bool,
    pub failure: Option<Failure>,
}

/// 与 Provider 原生 code 分开；客户端不根据自由文本推断失败类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    InvalidRequest,
    InvalidArguments,
    PermissionDenied,
    NotFound,
    Conflict,
    Cancelled,
    Timeout,
    BudgetExhausted,
    UsageUnknown,
    PersistenceFailed,
    HandlerUnavailable,
    RateLimited,
    NetworkFailed,
    ProviderFailed,
    ToolFailed,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub schema_version: u32,
    pub code: FailureCode,
    pub message: String,
    pub retryable: bool,
    pub native_code: Option<String>,
    pub http_status: Option<u16>,
    pub execution: Option<ExecutionRef>,
}

impl ContextValue for Failure {
    const KEY: &'static str = "ziagent.failure";
}

impl Failure {
    pub fn from_report(report: &ErrorReport, execution: Option<ExecutionRef>) -> Self {
        let code = match report.code.as_deref() {
            _ if report.http_status == Some(429) => FailureCode::RateLimited,
            Some("budget_exhausted" | "run_timeout") => FailureCode::BudgetExhausted,
            Some("usage_unknown") => FailureCode::UsageUnknown,
            Some("persistence_failed") => FailureCode::PersistenceFailed,
            _ => match report.kind {
                ErrorKind::Tool(kind) => match kind {
                    ToolErrorKind::InvalidArgs => FailureCode::InvalidArguments,
                    ToolErrorKind::Timeout => FailureCode::Timeout,
                    ToolErrorKind::Cancelled => FailureCode::Cancelled,
                    ToolErrorKind::NotFound => FailureCode::NotFound,
                    ToolErrorKind::PermissionDenied => FailureCode::PermissionDenied,
                    ToolErrorKind::RateLimited => FailureCode::RateLimited,
                    ToolErrorKind::Provider => FailureCode::ProviderFailed,
                    ToolErrorKind::Network => FailureCode::NetworkFailed,
                    ToolErrorKind::Other => FailureCode::ToolFailed,
                },
                ErrorKind::Json | ErrorKind::Url | ErrorKind::Request => {
                    FailureCode::InvalidRequest
                }
                ErrorKind::Denied => FailureCode::PermissionDenied,
                ErrorKind::Cancelled => FailureCode::Cancelled,
                ErrorKind::Timeout => FailureCode::Timeout,
                ErrorKind::Divergence => FailureCode::Conflict,
                ErrorKind::HandlerUnavailable => FailureCode::HandlerUnavailable,
                ErrorKind::Http => FailureCode::NetworkFailed,
                ErrorKind::Response | ErrorKind::Provider | ErrorKind::ProviderResponse => {
                    FailureCode::ProviderFailed
                }
                ErrorKind::Internal | ErrorKind::Other => FailureCode::Internal,
            },
        };
        Self {
            schema_version: 1,
            code,
            message: report.message.clone(),
            retryable: report.retryable,
            native_code: report.code.clone(),
            http_status: report.http_status,
            execution,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub schema_version: u32,
    pub uri: String,
    pub hash: ContentHash,
    pub bytes: u64,
    pub media_type: String,
}

impl ContextValue for ArtifactRef {
    const KEY: &'static str = "ziagent.artifact";
}

/// 事件是原 SessionLog 中的追加记录，不是另一份执行状态库。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub schema_version: u32,
    pub event_id: String,
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub session_id: String,
    pub correlation_id: String,
    pub kind: String,
    pub execution: Option<ExecutionRef>,
    pub run_id: Option<String>,
    pub agent_id: Option<String>,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventPage {
    pub events: Vec<EventEnvelope>,
    pub next_sequence: Option<u64>,
    pub has_more: bool,
}
