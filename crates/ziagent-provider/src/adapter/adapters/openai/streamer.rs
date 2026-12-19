use super::OpenAIAdapter;
use crate::adapter::AdapterKind;
use crate::adapter::adapters::support::{
    SseHandler, StreamerCapturedData, StreamerOptions, parse_tool_args_json, take_stream_error,
    usage_has_token_counts,
};
use crate::adapter::inter_stream::{InterStreamEvent, InterStreamThoughtBlock};
use crate::chat::{CustomPart, ToolCall, Usage};
use crate::webc::Message;
use crate::Result;
use serde_json::Value;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use value_ext::JsonValueExt;

pub(super) fn take_finish_reason_usage(
    message_data: &mut Value,
    adapter_kind: AdapterKind,
    capture_usage: bool,
) -> Option<Usage> {
    capture_usage
        .then(|| take_usage(message_data, "usage", adapter_kind))
        .flatten()
}

fn take_usage(message_data: &mut Value, path: &str, adapter_kind: AdapterKind) -> Option<Usage> {
    message_data.x_take::<Value>(path).ok().and_then(|value| {
        let usage = OpenAIAdapter::into_usage(adapter_kind, value);
        usage_has_token_counts(&usage).then_some(usage)
    })
}

pub(super) const MAX_TOOL_CALL_SLOT: usize = u32::MAX as usize;

#[derive(Debug, Default)]
pub(super) struct ToolCallSlots {
    next: usize,
    last_slot: Option<usize>,
    slot_by_id: HashMap<String, usize>,
}

impl ToolCallSlots {
    pub(super) fn slot(&mut self, index: Option<usize>, id: Option<&str>, has_name: bool) -> Option<usize> {
        let id = id.filter(|id| !id.is_empty());
        let slot = match (index, id) {
            (Some(index), _) => index,
            (None, Some(id)) => self.slot_by_id.get(id).copied().unwrap_or(self.next),
            (None, None) => match self.last_slot {
                Some(last_slot) if !has_name => last_slot,
                _ => self.next,
            },
        };
        if slot > MAX_TOOL_CALL_SLOT {
            return None;
        }
        if let Some(id) = id {
            self.slot_by_id.entry(id.to_string()).or_insert(slot);
        }
        self.next = self.next.max(slot.saturating_add(1));
        self.last_slot = Some(slot);
        Some(slot)
    }
}

#[derive(Default)]
pub struct OpenAIStreamHandler {
    tool_call_slots: ToolCallSlots,
    reasoning_details: Vec<Value>,
    tool_calls: BTreeMap<u32, ToolCall>,
    emitted_complete: HashSet<u32>,
}

impl OpenAIStreamHandler {
    fn emit_completed_before(&mut self, up_to_exclusive: Option<u32>, out: &mut VecDeque<InterStreamEvent>) {
        let ready: Vec<u32> = self
            .tool_calls
            .keys()
            .copied()
            .filter(|&k| up_to_exclusive.is_none_or(|lim| k < lim) && !self.emitted_complete.contains(&k))
            .collect();
        for idx in ready {
            if let Some(tc) = self.tool_calls.get(&idx) {
                self.emitted_complete.insert(idx);
                out.push_back(InterStreamEvent::ToolCallComplete(ToolCall {
                    call_id: tc.call_id.clone(),
                    fn_name: tc.fn_name.clone(),
                    fn_arguments: parse_tool_args_json(&tc.fn_arguments),
                    thought_signatures: tc.thought_signatures.clone(),
                }));
            }
        }
    }

    fn capture_tool_call(
        &mut self,
        capture: bool,
        index: u32,
        call_id: String,
        fn_name: String,
        arguments: String,
    ) -> ToolCall {
        if !capture {
            return ToolCall {
                call_id,
                fn_name,
                fn_arguments: Value::String(arguments),
                thought_signatures: None,
            };
        }
        match self.tool_calls.entry(index) {
            Entry::Occupied(mut existing) => {
                let ec = existing.get_mut();
                if let Value::String(ref mut existing_args) = ec.fn_arguments {
                    existing_args.push_str(&arguments);
                }
                if !fn_name.is_empty() {
                    ec.call_id = call_id;
                    ec.fn_name = fn_name;
                }
                ToolCall {
                    call_id: ec.call_id.clone(),
                    fn_name: ec.fn_name.clone(),
                    fn_arguments: Value::String(arguments),
                    thought_signatures: None,
                }
            }
            Entry::Vacant(slot) => {
                let tc = ToolCall {
                    call_id,
                    fn_name,
                    fn_arguments: Value::String(arguments),
                    thought_signatures: None,
                };
                slot.insert(tc.clone());
                tc
            }
        }
    }

    fn queue_delta_text(
        choice: &mut Value,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        let (content, chunk_reasoning) = take_delta_content(choice);
        let reasoning = chunk_reasoning
            .or_else(|| choice.x_take::<Option<String>>("/delta/reasoning_content").ok().flatten())
            .or_else(|| choice.x_take::<Option<String>>("/delta/reasoning").ok().flatten())
            .or_else(|| choice.x_take::<Option<String>>("/delta/thinking").ok().flatten());
        if let Some(r) = reasoning
            && !r.is_empty()
        {
            captured.push_reasoning(options.capture_reasoning_content, &r);
            out.push_back(InterStreamEvent::ReasoningChunk(r));
        }
        if let Some(c) = content
            && !c.is_empty()
        {
            captured.push_content(options.capture_content, &c);
            out.push_back(InterStreamEvent::Chunk(c));
        }
    }

    fn queue_delta_tool_calls(
        &mut self,
        delta_tool_calls: Value,
        capture: bool,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        let Value::Array(items) = delta_tool_calls else {
            return;
        };
        for mut obj in items {
            let id = obj.x_take::<String>("id").ok();
            let index = obj.x_take::<u32>("index").ok().map(|i| i as usize);
            if let Ok(mut function) = obj.x_take::<Value>("function") {
                let has_name = function.get("name").and_then(Value::as_str).is_some_and(|n| !n.is_empty());
                let Some(slot) = self.tool_call_slots.slot(index, id.as_deref(), has_name) else {
                    tracing::warn!("Dropping a streamed tool call delta whose slot does not fit a u32");
                    continue;
                };
                let call_id = id.unwrap_or_else(|| format!("call_{slot}"));
                let fn_name = function.x_take::<String>("name").unwrap_or_default();
                let arguments = function.x_take::<String>("arguments").unwrap_or_default();
                self.emit_completed_before(Some(slot as u32), out);
                let tc = self.capture_tool_call(capture, slot as u32, call_id, fn_name, arguments);
                out.push_back(InterStreamEvent::ToolCallChunk(tc));
            }
        }
    }
}

impl SseHandler for OpenAIStreamHandler {
    fn on_message(
        &mut self,
        message: Message,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) -> Result<()> {
        if message.data == "[DONE]" {
            let captured_usage = options.capture_usage.then(|| captured.usage.take()).flatten();
            let tool_calls = std::mem::take(&mut self.tool_calls);
            let captured_tool_calls = (!tool_calls.is_empty()).then(|| {
                tool_calls
                    .into_values()
                    .map(|tc| ToolCall {
                        call_id: tc.call_id,
                        fn_name: tc.fn_name,
                        fn_arguments: match tc.fn_arguments {
                            Value::String(s) => serde_json::from_str::<Value>(&s).unwrap_or(Value::String(s)),
                            other => other,
                        },
                        thought_signatures: None,
                    })
                    .collect()
            });
            let reasoning_details = std::mem::take(&mut self.reasoning_details);
            let thoughts = (!reasoning_details.is_empty()).then(|| {
                reasoning_details
                    .into_iter()
                    .map(|data| {
                        InterStreamThoughtBlock::Custom(CustomPart {
                            model_iden: Some(options.model_iden.clone()),
                            data,
                        })
                    })
                    .collect()
            });
            out.push_back(InterStreamEvent::End(
                captured.into_stream_end(captured_usage, captured_tool_calls, thoughts, None),
            ));
            return Ok(());
        }

        let mut data: Value = options.parse_json(&message.data)?;
        if let Some(error) = take_stream_error(&mut data, &options.model_iden) {
            return Err(error);
        }
        let adapter_kind = options.model_iden.adapter_kind;
        if let Ok(mut first_choice) = data.x_take::<Value>("/choices/0") {
            let before_len = out.len();
            Self::queue_delta_text(&mut first_choice, options, captured, out);
            if options.capture_reasoning_content
                && let Ok(details) = first_choice.x_take::<Value>("/delta/reasoning_details")
            {
                merge_reasoning_details(&mut self.reasoning_details, details);
            }
            if let Ok(delta_tools) = first_choice.x_take::<Value>("/delta/tool_calls") {
                self.queue_delta_tool_calls(delta_tools, options.capture_tool_calls, out);
            }
            if let Ok(Some(finish_reason)) = first_choice.x_take::<Option<String>>("finish_reason") {
                if finish_reason == "tool_calls" {
                    self.emit_completed_before(None, out);
                }
                captured.stop_reason = Some(finish_reason);
                if let Some(usage) = take_finish_reason_usage(&mut data, adapter_kind, options.capture_usage) {
                    captured.usage = Some(usage);
                }
            } else if out.len() == before_len {
                tracing::warn!("EMPTY CHOICE CONTENT");
            }
        } else if options.capture_usage
            && !captured.usage.as_ref().is_some_and(usage_has_token_counts)
            && let Some(usage) = take_usage(&mut data, "usage", adapter_kind)
        {
            captured.usage = Some(usage);
        }
        Ok(())
    }
}

pub(super) fn take_delta_content(choice: &mut Value) -> (Option<String>, Option<String>) {
    match choice.x_take::<Value>("/delta/content") {
        Ok(Value::String(text)) => (Some(text), None),
        Ok(Value::Array(chunks)) => super::adapter_shared::split_content_chunks(&chunks),
        _ => (None, None),
    }
}

pub(super) fn merge_reasoning_details(blocks: &mut Vec<Value>, delta: Value) {
    let Value::Array(pieces) = delta else {
        return;
    };
    for piece in pieces {
        let Value::Object(piece) = piece else {
            continue;
        };
        let appended_key = match piece.get("type").and_then(Value::as_str) {
            Some("reasoning.text") => "text",
            Some("reasoning.summary") => "summary",
            _ => {
                blocks.push(Value::Object(piece));
                continue;
            }
        };
        let new_index = |block: &Value| {
            is_set(piece.get(appended_key))
                && is_set(block.get("index"))
                && is_set(piece.get("index"))
                && block.get("index") != piece.get("index")
        };
        let Some(Value::Object(block)) = blocks.last_mut().filter(|block| {
            block.get("type") == piece.get("type")
                && !is_set(block.get("signature"))
                && !new_index(block)
        }) else {
            blocks.push(Value::Object(piece));
            continue;
        };
        for (key, value) in piece {
            if key == appended_key
                && let (Some(Value::String(gathered)), Value::String(more)) =
                    (block.get_mut(&key), &value)
            {
                gathered.push_str(more);
            } else if !is_set(block.get(&key)) {
                block.insert(key, value);
            }
        }
    }
}

fn is_set(value: Option<&Value>) -> bool {
    value.is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
}
