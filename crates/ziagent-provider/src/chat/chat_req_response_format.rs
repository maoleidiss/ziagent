use derive_more::From;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, From, Serialize, Deserialize)]
pub enum ChatResponseFormat {
    JsonMode,

    #[from]
    JsonSpec(JsonSpec),
}

#[derive(Debug, Clone, From, Serialize, Deserialize)]
pub struct JsonSpec {
    pub name: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    pub schema: Value,
}
