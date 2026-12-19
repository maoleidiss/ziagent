use crate::chat::{ContentPart, ToolCall};
use crate::{Error, Result};
use serde_json::Value;
use value_ext::JsonValueExt;

impl ContentPart {
    pub fn from_resp_output_item(mut item_value: Value) -> Result<Vec<Self>> {
        let mut parts = Vec::new();
        let Some(item_type) = ItemType::from_item_value(&item_value) else {
            return Ok(parts);
        };

        match item_type {
            ItemType::Message => {
                if let Ok(content) = item_value.x_remove::<Vec<Value>>("content") {
                    for mut content_item in content {
                        if let Ok("output_text") = content_item.x_get_str("type")
                            && let Ok(text) = content_item.x_remove::<String>("text")
                        {
                            parts.push(text.into())
                        }
                    }
                }
            }
            ItemType::FunctionCall => {
                let fn_name = item_value.x_remove::<String>("name")?;
                let call_id = item_value.x_remove::<String>("call_id")?;
                let arguments = item_value.x_remove::<String>("arguments")?;
                let fn_arguments: Value = serde_json::from_str(&arguments).map_err(|_| {
                    Error::InvalidJsonResponseElement {
                        info: "tool call arguments is not an object.\nCause",
                    }
                })?;

                let tool_call = ToolCall {
                    call_id,
                    fn_name,
                    fn_arguments,
                    thought_signatures: None,
                };

                parts.push(tool_call.into());
            }
            ItemType::CustomToolCall => {
                let fn_name = item_value.x_remove::<String>("name")?;
                let call_id = item_value.x_remove::<String>("call_id")?;
                let input = item_value.x_remove::<String>("input")?;
                parts.push(
                    ToolCall {
                        call_id,
                        fn_name,
                        fn_arguments: Value::String(input),
                        thought_signatures: None,
                    }
                    .into(),
                );
            }
            ItemType::Reasoning => {
                if let Ok(encrypted) = item_value.x_remove::<String>("encrypted_content")
                    && !encrypted.is_empty()
                {
                    parts.push(ContentPart::ThoughtSignature(encrypted));
                }
            }
        }

        Ok(parts)
    }
}

pub fn extract_resp_reasoning_texts(item_value: &Value) -> Vec<String> {
    let mut texts = Vec::new();
    if item_value.x_get_str("type").ok() != Some("reasoning") {
        return texts;
    }
    if let Some(summary) = item_value.get("summary").and_then(Value::as_array) {
        for entry in summary {
            if entry.x_get_str("type").ok() == Some("summary_text")
                && let Ok(text) = entry.x_get_str("text")
                && !text.is_empty()
            {
                texts.push(text.to_string());
            }
        }
    }
    if let Some(content) = item_value.get("content").and_then(Value::as_array) {
        for entry in content {
            if entry.x_get_str("type").ok() == Some("reasoning_text")
                && let Ok(text) = entry.x_get_str("text")
                && !text.is_empty()
            {
                texts.push(text.to_string());
            }
        }
    }
    texts
}

enum ItemType {
    Message,
    FunctionCall,
    CustomToolCall,
    Reasoning,
}

impl ItemType {
    fn from_item_value(item_value: &Value) -> Option<Self> {
        let typ = item_value.x_get_str("type").ok()?;
        match typ {
            "message" => Some(ItemType::Message),
            "function_call" => Some(ItemType::FunctionCall),
            "custom_tool_call" => Some(ItemType::CustomToolCall),
            "reasoning" => Some(ItemType::Reasoning),
            _ => None,
        }
    }
}
