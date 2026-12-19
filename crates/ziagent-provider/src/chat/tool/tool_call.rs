use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub call_id: String,

    pub fn_name: String,

    pub fn_arguments: Value,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signatures: Option<Vec<String>>,
}

/// 结构估算 JSON 值大小，避免每次大小统计都整串序列化参数（热路径零分配近似值）。
fn value_size_estimate(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(_) => 20,
        Value::String(s) => s.len() + 2,
        Value::Array(a) => 2 + a.len() + a.iter().map(value_size_estimate).sum::<usize>(),
        Value::Object(m) => {
            2 + m.len()
                + m.iter()
                    .map(|(k, val)| k.len() + 3 + value_size_estimate(val))
                    .sum::<usize>()
        }
    }
}

impl ToolCall {
    pub fn size(&self) -> usize {
        let mut size = self.call_id.len();
        size += self.fn_name.len();
        size += value_size_estimate(&self.fn_arguments);
        size += self
            .thought_signatures
            .as_ref()
            .map(|sigs| sigs.iter().map(|s| s.len()).sum::<usize>())
            .unwrap_or_default();
        size
    }
}
