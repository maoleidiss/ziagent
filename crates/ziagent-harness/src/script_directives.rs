//! PTC 脚本头指令解析、图像提取、溢写预览压缩与结构化 `bash` 返回归一化辅助。
use std::collections::BTreeMap;

use serde_json::{Value, json};
use ziagent_core::message::{ImageMediaType, MimeType, ToolResultContent};

pub(crate) const PTC_SPILL_ITEM_MAX_CHARS: usize = 1200;

fn parse_image_media_type(mime: &str) -> Option<ImageMediaType> {
    ImageMediaType::from_mime_type(mime).or_else(|| match mime.to_ascii_lowercase().as_str() {
        "png" => Some(ImageMediaType::PNG),
        "jpeg" | "jpg" => Some(ImageMediaType::JPEG),
        "gif" => Some(ImageMediaType::GIF),
        "webp" => Some(ImageMediaType::WEBP),
        "heic" => Some(ImageMediaType::HEIC),
        "heif" => Some(ImageMediaType::HEIF),
        "svg" => Some(ImageMediaType::SVG),
        _ => None,
    })
}

pub(crate) fn extract_image(value: &Value) -> Result<(ToolResultContent, usize), String> {
    let item = match value {
        Value::Array(items) => items
            .iter()
            .find(|v| v["type"].as_str() == Some("image"))
            .ok_or("image() array has no block with type=\"image\"")?,
        Value::Object(_)
            if value["type"].as_str() != Some("image") && value["content"].is_array() =>
        {
            value["content"]
                .as_array()
                .and_then(|items| items.iter().find(|v| v["type"].as_str() == Some("image")))
                .ok_or("image() object has no block with type=\"image\"")?
        }
        Value::Object(_) => value,
        _ => return Err("image() expects an image object or an array containing an image".into()),
    };
    let mime = item["media_type"]
        .as_str()
        .or_else(|| item["mimeType"].as_str())
        .or_else(|| item["mime_type"].as_str())
        .ok_or("image() missing media_type or mimeType")?;
    let media_type = parse_image_media_type(mime)
        .ok_or_else(|| format!("unsupported image media_type: {mime}"))?;
    let data = item["data"]
        .as_str()
        .or_else(|| {
            (item["data"]["type"].as_str() == Some("base64"))
                .then(|| item["data"]["value"].as_str())
                .flatten()
        })
        .filter(|s| !s.trim().is_empty())
        .ok_or("image() missing base64 data")?;
    let bytes = data.len();
    Ok((
        ToolResultContent::image_base64(data, Some(media_type), None),
        bytes,
    ))
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn parse_input_opener(trimmed: &str) -> Option<(&str, &str)> {
    let rest = trimmed.strip_prefix("// @input:")?.trim();
    let (name, tag_part) = rest.split_once("<<")?;
    let name = name.trim();
    let tag_part = tag_part.trim();
    let tag = tag_part
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(tag_part);
    (is_ident(name) && is_ident(tag)).then_some((name, tag))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_ptc_directives(
    raw_code: &str,
    inputs: &mut Value,
    background: &mut bool,
    timeout_ms: &mut u64,
    max_inflight: &mut usize,
    memory_limit_bytes: &mut usize,
    output_limit_bytes: &mut usize,
) -> Result<String, String> {
    let mut lines: Vec<String> = raw_code.split('\n').map(str::to_owned).collect();
    let mut heredoc_inputs: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_control = false;
    let mut i = 0usize;
    // 仅扫描脚本顶部前导指令块，遇到首行可执行 JS 即停止，防止模板字符串内的 `// @script:` 被误解析。
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if let Some(directive_raw) = trimmed
            .strip_prefix("// @script:")
            .or_else(|| trimmed.strip_prefix("// @options:"))
        {
            if seen_control {
                return Err(format!(
                    "line {}: only one @script/@options directive is allowed",
                    i + 1
                ));
            }
            seen_control = true;
            let raw_body = directive_raw.trim();
            if raw_body.starts_with('{') {
                let obj: Value = serde_json::from_str(raw_body).map_err(|e| {
                    format!(
                        "line {}: @script/@options must be a valid JSON object: {e}",
                        i + 1
                    )
                })?;
                let Some(map) = obj.as_object() else {
                    return Err(format!(
                        "line {}: @script/@options must be a JSON object",
                        i + 1
                    ));
                };
                for (k, v) in map {
                    match k.as_str() {
                        "name" | "description" => {}
                        "startInBackground" | "background" => {
                            *background = v.as_bool().ok_or_else(|| {
                                format!("line {}: {k} must be a boolean", i + 1)
                            })?;
                        }
                        "timeout_ms" => {
                            *timeout_ms = v.as_u64().ok_or_else(|| {
                                format!("line {}: timeout_ms must be a positive integer", i + 1)
                            })?;
                        }
                        "max_inflight" => {
                            *max_inflight = v.as_u64().map(|n| n as usize).ok_or_else(|| {
                                format!("line {}: max_inflight must be a positive integer", i + 1)
                            })?;
                        }
                        "memory_limit_bytes" => {
                            *memory_limit_bytes =
                                v.as_u64().map(|n| n as usize).ok_or_else(|| {
                                    format!(
                                        "line {}: memory_limit_bytes must be a positive integer",
                                        i + 1
                                    )
                                })?;
                        }
                        "output_limit_bytes" => {
                            *output_limit_bytes =
                                v.as_u64().map(|n| n as usize).ok_or_else(|| {
                                    format!(
                                        "line {}: output_limit_bytes must be a positive integer",
                                        i + 1
                                    )
                                })?;
                        }
                        "max_output_tokens" => {
                            let tok = v.as_u64().ok_or_else(|| {
                                format!(
                                    "line {}: max_output_tokens must be a positive integer",
                                    i + 1
                                )
                            })?;
                            *output_limit_bytes =
                                (tok as usize).saturating_mul(4).clamp(1024, 262_144);
                        }
                        unknown => {
                            return Err(format!("line {}: unknown directive field {unknown}", i + 1));
                        }
                    }
                }
            }
            lines[i].clear();
            i += 1;
            continue;
        }
        if let Some((name, tag)) = parse_input_opener(trimmed) {
            let opener = i + 1;
            if heredoc_inputs.contains_key(name) {
                return Err(format!("line {opener}: duplicate @input name {name}"));
            }
            let mut end = i + 1;
            while end < lines.len() && lines[end].trim_end_matches('\r') != tag {
                end += 1;
            }
            if end == lines.len() {
                return Err(format!("line {opener}: @input {name} missing closing tag {tag}"));
            }
            let body = lines[i + 1..end].join("\n");
            heredoc_inputs.insert(name.to_owned(), body);
            for line in &mut lines[i..=end] {
                line.clear();
            }
            i = end + 1;
            continue;
        }
        if trimmed.starts_with("// @input:") {
            return Err(format!(
                "line {}: @input syntax must be // @input: <name> <<'TAG'",
                i + 1
            ));
        }
        if trimmed.starts_with("//") {
            i += 1;
            continue;
        }
        break;
    }
    if !heredoc_inputs.is_empty() {
        if inputs.is_null() {
            *inputs = Value::Object(serde_json::Map::new());
        }
        let Some(map) = inputs.as_object_mut() else {
            return Err("inputs must be a JSON object or omitted when using // @input".into());
        };
        for (k, v) in heredoc_inputs {
            if map.contains_key(&k) {
                return Err(format!("@input {k} conflicts with inputs.{k}"));
            }
            map.insert(k, Value::String(v));
        }
    }
    Ok(lines.join("\n"))
}

pub(crate) fn compact_spill_item(item: &Value) -> Value {
    fn trunc_str(s: &str) -> String {
        let count = s.chars().count();
        if count <= PTC_SPILL_ITEM_MAX_CHARS {
            s.to_owned()
        } else {
            let prefix: String = s.chars().take(PTC_SPILL_ITEM_MAX_CHARS).collect();
            format!(
                "{prefix}...[truncated {} chars]",
                count - PTC_SPILL_ITEM_MAX_CHARS
            )
        }
    }
    fn compact_val(v: &Value) -> Value {
        if let Some(s) = v.as_str() {
            return Value::String(trunc_str(s));
        }
        let serialized = v.to_string();
        if serialized.chars().count() <= PTC_SPILL_ITEM_MAX_CHARS {
            v.clone()
        } else {
            Value::String(trunc_str(&serialized))
        }
    }
    if let Value::Object(map) = item
        && let Some(kind) = map.get("kind").and_then(Value::as_str)
        && let Some(val) = map.get("value")
    {
        return json!({"kind": kind, "value": compact_val(val)});
    }
    compact_val(item)
}

/// 统一 `ptc` 内 `tools.bash` / `tools.bashSafe` 的返回值结构：
/// 将成功时的 JSON 字符串与失败时的对象一律归一化为带顶层 `ok`/`exit_code`/`status`/`output`/`job` 字段的 JS 对象，
/// 消除 `res.output`/`res.exit_code` 为 `undefined` 以及成功/失败形态分裂导致的脚本崩溃。
pub(crate) fn normalize_bash_ptc_value(raw: Value, failed: bool) -> Value {
    let parsed = match raw {
        Value::String(ref s) => serde_json::from_str::<Value>(s).unwrap_or(raw),
        other => other,
    };
    let Value::Object(mut map) = parsed else {
        return json!({
            "ok": !failed,
            "exit_code": if failed { Value::Null } else { json!(0) },
            "status": if failed { "failed" } else { "completed" },
            "output": parsed,
        });
    };
    let job_exit = map
        .get("job")
        .and_then(|j| j.get("exit_code"))
        .cloned();
    let job_status = map
        .get("job")
        .and_then(|j| j.get("status"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if !map.contains_key("exit_code") {
        if let Some(code) = job_exit {
            map.insert("exit_code".into(), code);
        } else if !failed {
            map.insert("exit_code".into(), json!(0));
        }
    }
    if !map.contains_key("status") {
        map.insert(
            "status".into(),
            json!(job_status.unwrap_or_else(|| {
                if failed { "failed" } else { "completed" }.to_owned()
            })),
        );
    }
    if !map.contains_key("ok") {
        let ok = !failed
            && map
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_none_or(|c| c == 0);
        map.insert("ok".into(), json!(ok));
    }
    if !map.contains_key("output") {
        map.insert("output".into(), json!(""));
    }
    if let Some(out) = map.get("output").and_then(Value::as_str).map(str::to_owned)
        && let Some(stripped) = strip_clixml_prefix(&out)
    {
        map.insert("output".into(), json!(stripped));
        map.insert("stream_trusted".into(), json!(false));
    }
    Value::Object(map)
}

fn strip_clixml_prefix(text: &str) -> Option<String> {
    if !text.starts_with("#< CLIXML") {
        return None;
    }
    if let Some(end) = text.find("</Objs>") {
        let rest = &text[end + "</Objs>".len()..];
        return Some(rest.strip_prefix('\n').unwrap_or(rest).to_owned());
    }
    let (_, rest) = text.split_once('\n')?;
    Some(rest.to_owned())
}
