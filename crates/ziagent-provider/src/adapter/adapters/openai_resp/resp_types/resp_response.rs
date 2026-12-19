use super::RespUsage;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct RespResponse {
    pub id: String,

    pub status: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_details: Option<Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<i64>,

    pub model: String,

    #[serde(default)]
    pub output: Vec<Value>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RespUsage>,
}

impl RespResponse {
    pub fn stop_reason_raw(&self) -> String {
        if self.status == "incomplete"
            && let Some(reason) = self
                .incomplete_details
                .as_ref()
                .and_then(|details| details.get("reason"))
                .and_then(Value::as_str)
        {
            return reason.to_string();
        }
        self.status.clone()
    }
}
