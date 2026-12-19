//! 客户端只读投影；模型仍接收原始内容块，不在显示层执行或伪造媒体。
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ziagent_core::message::{MimeType, ToolResultContent};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayAttachment {
    pub kind: String,
    pub media_type: Option<String>,
    pub uri: Option<String>,
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ziagent_core::execution::ArtifactRef>,
}

fn project_json(value: &Value, attachments: &mut Vec<DisplayAttachment>) -> Value {
    match value {
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| project_json(v, attachments)).collect())
        }
        Value::Object(fields) => {
            let kind = value["type"].as_str().unwrap_or("");
            let binary = matches!(kind, "image" | "audio");
            let resource = matches!(kind, "resource_link" | "resource");
            if binary || resource {
                let body = if kind == "resource" {
                    value.get("resource").unwrap_or(value)
                } else {
                    value
                };
                attachments.push(DisplayAttachment {
                    kind: kind.into(),
                    media_type: body["mimeType"].as_str().map(Into::into),
                    uri: body["uri"].as_str().map(Into::into),
                    title: body["name"].as_str().map(Into::into),
                    size_bytes: None,
                    artifact: None,
                });
            }
            let mut shown = fields.clone();
            for (key, item) in &mut shown {
                if (binary && key == "data") || (resource && key == "blob") {
                    *item = Value::String("[二进制内容保留于原始调用结果]".into());
                } else if kind == "resource" && key == "resource" {
                    if let Some(body) = item.as_object_mut() {
                        if body.contains_key("blob") {
                            body.insert(
                                "blob".into(),
                                Value::String("[二进制内容保留于原始调用结果]".into()),
                            );
                        }
                    }
                } else {
                    *item = project_json(item, attachments);
                }
            }
            Value::Object(shown)
        }
        _ => value.clone(),
    }
}

const MAX_DISPLAY_TOOL_TEXT_BYTES: usize = 16 * 1024;
const DISPLAY_TOOL_HEAD_BYTES: usize = 10 * 1024;
const DISPLAY_TOOL_TAIL_BYTES: usize = 5 * 1024;

fn truncate_display_text(text: String) -> String {
    if text.len() <= MAX_DISPLAY_TOOL_TEXT_BYTES {
        return text;
    }
    let total = text.len();
    let head_end = text.floor_char_boundary(DISPLAY_TOOL_HEAD_BYTES.min(total));
    let tail_start = text.ceil_char_boundary(total.saturating_sub(DISPLAY_TOOL_TAIL_BYTES));
    if tail_start <= head_end {
        return text;
    }
    let omitted = tail_start.saturating_sub(head_end);
    let mut out = String::with_capacity(head_end + (total - tail_start) + 96);
    out.push_str(&text[..head_end]);
    out.push_str(&format!(
        "\n… [展示层已省略 {omitted} B，完整原文保留于模型上下文与磁盘产物] …\n"
    ));
    out.push_str(&text[tail_start..]);
    out
}

pub fn project(content: &[ToolResultContent]) -> (String, Vec<DisplayAttachment>) {
    let mut attachments = vec![];
    let text = content
        .iter()
        .map(|block| match block {
            ToolResultContent::Text(text) => text.text.clone(),
            ToolResultContent::Image(image) => {
                attachments.push(DisplayAttachment {
                    kind: "image".into(),
                    media_type: image.media_type.as_ref().map(|t| t.to_mime_type().into()),
                    uri: None,
                    title: None,
                    size_bytes: None,
                    artifact: None,
                });
                String::new()
            }
            ToolResultContent::Json { value } => {
                serde_json::to_string_pretty(&project_json(value, &mut attachments))
                    .unwrap_or_default()
            }
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (truncate_display_text(text), attachments)
}
