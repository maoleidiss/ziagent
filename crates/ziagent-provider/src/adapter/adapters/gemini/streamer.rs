use super::{GeminiAdapter, GeminiChatResponse, GeminiPart, GeminiPartData, GeminiPartialToolCall};
use crate::adapter::adapters::support::{
    SseHandler, StreamerCapturedData, StreamerOptions, usage_has_token_counts,
};
use crate::adapter::inter_stream::InterStreamEvent;
use crate::chat::{ToolCall, Usage};
use crate::webc::Message;
use crate::Result;
use serde_json::Value;
use std::collections::VecDeque;

fn merge_gemini_usage(slot: &mut Option<Usage>, next: Usage) {
    if !usage_has_token_counts(&next) {
        return;
    }
    match slot {
        Some(existing) => {
            if next.prompt_tokens.is_some() {
                existing.prompt_tokens = next.prompt_tokens;
            }
            if next.prompt_tokens_details.is_some() {
                existing.prompt_tokens_details = next.prompt_tokens_details;
            }
            if next.completion_tokens.is_some() {
                existing.completion_tokens = next.completion_tokens;
            }
            if next.completion_tokens_details.is_some() {
                existing.completion_tokens_details = next.completion_tokens_details;
            }
            if next.total_tokens.is_some() {
                existing.total_tokens = next.total_tokens;
            }
        }
        None => *slot = Some(next),
    }
}

pub(super) struct PartialCallAccumulator {
    pub(super) call_id: String,
    pub(super) fn_name: String,
    pub(super) args: serde_json::Map<String, Value>,
    pub(super) thought_signature: Option<String>,
}

impl PartialCallAccumulator {
    pub(super) fn apply_partial_arg(&mut self, entry: &Value) {
        let Some(raw_path) = entry.get("jsonPath").and_then(Value::as_str) else {
            return;
        };
        let path = raw_path.strip_prefix("$.").or_else(|| raw_path.strip_prefix('$')).unwrap_or(raw_path);
        if path.is_empty() {
            return;
        }
        let val = if let Some(s) = entry.get("stringValue").and_then(Value::as_str) {
            Some(PartialVal::Str(s.to_owned()))
        } else if let Some(n) = entry.get("numberValue") {
            Some(PartialVal::Json(n.clone()))
        } else if let Some(b) = entry.get("boolValue").and_then(Value::as_bool) {
            Some(PartialVal::Json(Value::Bool(b)))
        } else if entry.get("nullValue").is_some() {
            Some(PartialVal::Json(Value::Null))
        } else {
            // Vertex 空容器占位符（如 $.tags[] 无值键）：必须显式保留 [] / {} 防止参数丢失。
            None
        };
        apply_json_path(&mut self.args, path, val);
    }

    pub(super) fn into_tool_call(self) -> ToolCall {
        ToolCall {
            call_id: self.call_id,
            fn_name: self.fn_name,
            fn_arguments: Value::Object(self.args),
            thought_signatures: self.thought_signature.map(|sig| vec![sig]),
        }
    }
}

enum PartialVal {
    Str(String),
    Json(Value),
}

fn apply_json_path(root: &mut serde_json::Map<String, Value>, path: &str, val: Option<PartialVal>) {
    let segs: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return;
    }
    let mut cur_obj = root;
    for (idx, seg) in segs.iter().enumerate() {
        let is_last = idx + 1 == segs.len();
        if let Some(arr_key) = seg.strip_suffix("[]") {
            let slot = cur_obj
                .entry(arr_key.to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !slot.is_array() {
                *slot = Value::Array(Vec::new());
            }
            if is_last && let Some(v) = val {
                if let Value::Array(arr) = slot {
                    match v {
                        PartialVal::Str(s) => arr.push(Value::String(s)),
                        PartialVal::Json(j) => arr.push(j),
                    }
                }
            }
            return;
        }
        if let Some((arr_key, rest)) = seg.split_once('[')
            && let Some(index_str) = rest.strip_suffix(']')
            && let Ok(arr_idx) = index_str.parse::<usize>()
        {
            let slot = cur_obj
                .entry(arr_key.to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !slot.is_array() {
                *slot = Value::Array(Vec::new());
            }
            let Some(arr) = slot.as_array_mut() else {
                return;
            };
            while arr.len() <= arr_idx {
                arr.push(if is_last { Value::Null } else { Value::Object(serde_json::Map::new()) });
            }
            if is_last {
                assign_slot(&mut arr[arr_idx], val);
                return;
            }
            if !arr[arr_idx].is_object() {
                arr[arr_idx] = Value::Object(serde_json::Map::new());
            }
            let Some(next_obj) = arr[arr_idx].as_object_mut() else {
                return;
            };
            cur_obj = next_obj;
            continue;
        }
        if is_last {
            let slot = cur_obj
                .entry((*seg).to_owned())
                .or_insert_with(|| match &val {
                    None => Value::Object(serde_json::Map::new()),
                    Some(_) => Value::Null,
                });
            assign_slot(slot, val);
            return;
        }
        let next = cur_obj
            .entry((*seg).to_owned())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !next.is_object() {
            *next = Value::Object(serde_json::Map::new());
        }
        let Some(next_obj) = next.as_object_mut() else {
            return;
        };
        cur_obj = next_obj;
    }
}

fn assign_slot(slot: &mut Value, val: Option<PartialVal>) {
    match val {
        Some(PartialVal::Str(s)) => match slot {
            Value::String(existing) => existing.push_str(&s),
            _ => *slot = Value::String(s),
        },
        Some(PartialVal::Json(j)) => *slot = j,
        None => {
            if slot.is_null() {
                *slot = Value::Object(serde_json::Map::new());
            }
        }
    }
}

#[derive(Default)]
pub struct GeminiStreamHandler {
    partial_call: Option<PartialCallAccumulator>,
    partial_counter: usize,
}

impl GeminiStreamHandler {
    fn flush_partial_call(
        &mut self,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        if let Some(acc) = self.partial_call.take() {
            let tool_call = acc.into_tool_call();
            captured.push_tool_call(options.capture_tool_calls, &tool_call);
            out.push_back(InterStreamEvent::ToolCallComplete(tool_call));
        }
    }

    fn ingest_partial_call(
        &mut self,
        mut partial: GeminiPartialToolCall,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        if let Some(ref name) = partial.fn_name {
            if self.partial_call.as_ref().is_none_or(|cur| cur.fn_name != *name) {
                self.flush_partial_call(options, captured, out);
                let id = partial.call_id.take().unwrap_or_else(|| {
                    let idx = self.partial_counter;
                    self.partial_counter += 1;
                    format!("call#{name}#{idx}")
                });
                self.partial_call = Some(PartialCallAccumulator {
                    call_id: id,
                    fn_name: name.clone(),
                    args: serde_json::Map::new(),
                    thought_signature: partial.thought_signature.take(),
                });
            }
        }
        if let Some(acc) = self.partial_call.as_mut() {
            for entry in &partial.partial_args {
                acc.apply_partial_arg(entry);
            }
            if acc.thought_signature.is_none() && partial.thought_signature.is_some() {
                acc.thought_signature = partial.thought_signature.take();
            }
        }
        if !partial.will_continue {
            self.flush_partial_call(options, captured, out);
        }
    }

    fn queue_end_event(
        &mut self,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        self.flush_partial_call(options, captured, out);
        let usage = captured.usage.take();
        let tools = captured.tool_calls.take();
        let end = captured.into_stream_end(usage, tools, None, None);
        out.push_back(InterStreamEvent::End(end));
    }
}

impl SseHandler for GeminiStreamHandler {
    fn on_message(
        &mut self,
        message: Message,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) -> Result<()> {
        if message.data.trim() == "[DONE]" {
            if captured.stop_reason.is_some() && self.partial_call.is_none() {
                self.queue_end_event(options, captured, out);
            }
            return Ok(());
        }
        let json_block: Value = options.parse_json(&message.data)?;
        let GeminiChatResponse {
            content,
            usage,
            stop_reason,
        } = GeminiAdapter::body_to_gemini_chat_response(&options.model_iden, json_block)?;

        let is_final_chunk = stop_reason.is_some();
        if stop_reason.is_some() {
            captured.stop_reason = stop_reason;
        }
        let mut text = String::new();
        let mut reasoning: Option<String> = None;
        let mut tool_calls = Vec::new();
        let mut partial_calls = Vec::new();
        let mut thoughts = Vec::new();

        for GeminiPart { data, thought_signature } in content {
            thoughts.extend(thought_signature);
            match data {
                GeminiPartData::Reasoning(r) => reasoning.get_or_insert_default().push_str(&r),
                GeminiPartData::Text(t) => text.push_str(&t),
                GeminiPartData::Binary(bin) => captured.push_binary(bin),
                GeminiPartData::ToolCall(tc) => tool_calls.push(tc),
                GeminiPartData::PartialToolCall(p) => partial_calls.push(p),
            }
        }
        if options.capture_usage {
            merge_gemini_usage(&mut captured.usage, usage);
        }
        let before_len = out.len();
        for thought in thoughts {
            captured.thought_signatures.get_or_insert_with(Vec::new).push(thought.clone());
            out.push_back(InterStreamEvent::ThoughtSignatureChunk(thought));
        }
        if let Some(r) = reasoning {
            captured.push_reasoning(options.capture_reasoning_content, &r);
            out.push_back(InterStreamEvent::ReasoningChunk(r));
        }
        if !text.is_empty() {
            captured.push_content(options.capture_content, &text);
            out.push_back(InterStreamEvent::Chunk(text));
        }
        for tc in tool_calls {
            captured.push_tool_call(options.capture_tool_calls, &tc);
            out.push_back(InterStreamEvent::ToolCallComplete(tc));
        }
        for partial in partial_calls {
            self.ingest_partial_call(partial, options, captured, out);
        }
        if is_final_chunk {
            self.queue_end_event(options, captured, out);
        } else if out.len() == before_len {
            out.push_back(InterStreamEvent::Heartbeat);
        }
        Ok(())
    }

    fn on_eof(
        &mut self,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        // 仅当已收到明确的模型终态且不存在未结算的增量工具调用时才正常收尾；
        // 若流在收到 finishReason 前意外断开，留空交由上层判定为可重试截断。
        if captured.stop_reason.is_some() && self.partial_call.is_none() {
            self.queue_end_event(options, captured, out);
        }
    }
}
