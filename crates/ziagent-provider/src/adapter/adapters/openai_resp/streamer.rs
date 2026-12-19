use super::{RespResponse, extract_resp_reasoning_texts};
use crate::adapter::adapters::support::{
    SseHandler, StreamerCapturedData, StreamerOptions, parse_tool_args_json,
};
use crate::adapter::inter_stream::{InterStreamEnd, InterStreamEvent};
use crate::chat::ToolCall;
use crate::webc::Message;
use crate::Result;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use value_ext::JsonValueExt;

#[derive(Default)]
pub struct OpenAIRespStreamHandler {
    in_progress_tool_calls: BTreeMap<usize, ToolCall>,
    custom_tool_call_indexes: BTreeSet<usize>,
    streamed_reasoning_indexes: BTreeSet<usize>,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type")]
pub(in crate::adapter::adapters) enum RespStreamEvent {
    #[serde(rename = "response.created")]
    ResponseCreated { #[serde(default)] _response: Value },
    #[serde(rename = "response.output_item.added")]
    OutputItemAdded { output_index: usize, item: Value },
    #[serde(rename = "response.output_item.done")]
    OutputItemDone { #[serde(default)] output_index: usize, item: Value },
    #[serde(rename = "response.content_part.added")]
    ContentPartAdded {
        #[serde(default)] _output_index: usize,
        #[serde(default)] _content_index: usize,
        #[serde(default)] _part: Value,
    },
    #[serde(rename = "response.output_text.delta")]
    OutputTextDelta {
        #[serde(default)] _output_index: usize,
        #[serde(default)] _content_index: usize,
        delta: String,
    },
    #[serde(rename = "response.reasoning_text.delta")]
    ReasoningTextDelta {
        #[serde(default)] output_index: usize,
        #[serde(default)] _content_index: usize,
        delta: String,
    },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    ReasoningSummaryTextDelta {
        #[serde(default)] output_index: usize,
        #[serde(default)] _summary_index: usize,
        delta: String,
    },
    #[serde(rename = "response.function_call_arguments.delta")]
    FunctionCallArgumentsDelta { #[serde(default)] output_index: usize, delta: String },
    #[serde(rename = "response.custom_tool_call_input.delta")]
    CustomToolCallInputDelta { #[serde(default)] output_index: usize, delta: String },
    #[serde(rename = "response.completed")]
    ResponseCompleted { response: RespResponse },
    #[serde(rename = "response.failed")]
    ResponseFailed { response: RespResponse },
    #[serde(rename = "response.incomplete")]
    ResponseIncomplete { response: RespResponse },
    #[serde(rename = "error")]
    Error,
    #[serde(other)]
    Unknown,
}

impl OpenAIRespStreamHandler {
    fn capture_tool_calls(
        &mut self,
        output: &[Value],
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
    ) {
        let mut tool_calls = Vec::new();
        for (index, mut tc) in std::mem::take(&mut self.in_progress_tool_calls) {
            if !self.custom_tool_call_indexes.contains(&index)
                && let Some(args_str) = tc.fn_arguments.as_str()
                && let Ok(args_val) = serde_json::from_str(args_str)
            {
                tc.fn_arguments = args_val;
            }
            tool_calls.push(tc);
        }
        if tool_calls.is_empty() {
            for item in output {
                let item_type = item.x_get_str("type").ok();
                if matches!(item_type, Some("function_call" | "custom_tool_call")) {
                    let is_custom = item_type == Some("custom_tool_call");
                    let args_str = item
                        .x_get_str(if is_custom { "input" } else { "arguments" })
                        .unwrap_or_default();
                    let fn_arguments = if is_custom {
                        Value::String(args_str.to_string())
                    } else {
                        serde_json::from_str(args_str)
                            .unwrap_or_else(|_| Value::String(args_str.to_string()))
                    };
                    tool_calls.push(ToolCall {
                        call_id: item.x_get_str("call_id").unwrap_or_default().to_string(),
                        fn_name: item.x_get_str("name").unwrap_or_default().to_string(),
                        fn_arguments,
                        thought_signatures: None,
                    });
                }
            }
        }
        if options.capture_tool_calls && !tool_calls.is_empty() {
            captured.tool_calls = Some(tool_calls);
        }
    }

    fn capture_reasoning_output(
        output: &[Value],
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
    ) {
        if !options.capture_reasoning_content {
            return;
        }
        if captured.thought_signatures.is_none() {
            let sigs: Vec<String> = output
                .iter()
                .filter(|it| it.x_get_str("type").ok() == Some("reasoning"))
                .filter_map(|it| it.x_get_str("encrypted_content").ok().filter(|s| !s.is_empty()))
                .map(str::to_owned)
                .collect();
            if !sigs.is_empty() {
                captured.thought_signatures = Some(sigs);
            }
        }
        if captured.reasoning_content.is_none() {
            let parts: Vec<String> = output
                .iter()
                .flat_map(extract_resp_reasoning_texts)
                .collect();
            if !parts.is_empty() {
                captured.reasoning_content = Some(parts.join("\n"));
            }
        }
    }

    fn finish_response(
        &mut self,
        response: RespResponse,
        force_usage: bool,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
    ) -> InterStreamEnd {
        captured.stop_reason = Some(response.stop_reason_raw());
        let usage = response.usage.map(Into::into);
        if !force_usage && options.capture_usage {
            captured.usage = usage.clone();
        }
        self.capture_tool_calls(&response.output, options, captured);
        Self::capture_reasoning_output(&response.output, options, captured);
        for item in &response.output {
            capture_message_phase(item, captured);
        }
        take_stream_end(captured, force_usage.then_some(usage), Some(response.id))
    }
}

impl SseHandler for OpenAIRespStreamHandler {
    fn on_message(
        &mut self,
        message: Message,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) -> Result<()> {
        let stream_event: RespStreamEvent = match serde_json::from_str(&message.data) {
            Ok(ev) => ev,
            Err(err) => {
                tracing::warn!(
                    "OpenAIRespStreamer - fail to parse event (skipping). Cause: {err}. Data: {}",
                    message.data
                );
                return Ok(());
            }
        };
        match stream_event {
            RespStreamEvent::ResponseCreated { .. }
            | RespStreamEvent::ContentPartAdded { .. }
            | RespStreamEvent::Unknown => {}
            RespStreamEvent::OutputItemAdded { output_index, item } => {
                capture_message_phase(&item, captured);
                let item_type = item.x_get_str("type").ok();
                if item_type == Some("reasoning") && options.capture_reasoning_content {
                    // 加密推理模型只在开始时推 output_item.added、思考期间完全静默（无 delta）：
                    // 发空 ReasoningChunk 点亮 bridge 的思考分区，让界面能显示“思考中”，不产生文本回放。
                    out.push_back(InterStreamEvent::ReasoningChunk(String::new()));
                }
                if matches!(item_type, Some("function_call" | "custom_tool_call")) {
                    if item_type == Some("custom_tool_call") {
                        self.custom_tool_call_indexes.insert(output_index);
                    }
                    self.in_progress_tool_calls
                        .insert(output_index, tool_call_from_item(&item, String::new()));
                }
            }
            RespStreamEvent::OutputItemDone { output_index, item } => {
                capture_message_phase(&item, captured);
                let item_type = item.x_get_str("type").ok();
                if options.capture_reasoning_content && item_type == Some("reasoning") {
                    if let Ok(encrypted) = item.x_get_str("encrypted_content")
                        && !encrypted.is_empty()
                    {
                        captured
                            .thought_signatures
                            .get_or_insert_with(Vec::new)
                            .push(encrypted.to_string());
                    }
                    if !self.streamed_reasoning_indexes.contains(&output_index) {
                        let texts = extract_resp_reasoning_texts(&item);
                        if !texts.is_empty() {
                            self.streamed_reasoning_indexes.insert(output_index);
                            let joined = texts.join("\n");
                            match captured.reasoning_content {
                                Some(ref mut existing) if !existing.is_empty() => {
                                    existing.push('\n');
                                    existing.push_str(&joined);
                                }
                                _ => captured.reasoning_content = Some(joined),
                            }
                        }
                    }
                }
                if item_type == Some("function_call") {
                    if let Ok(arguments) = item.x_get_str("arguments")
                        && !arguments.is_empty()
                    {
                        if let Some(tc) = self.in_progress_tool_calls.get_mut(&output_index) {
                            tc.fn_arguments = Value::String(arguments.to_string());
                        } else {
                            self.in_progress_tool_calls
                                .insert(output_index, tool_call_from_item(&item, arguments.to_string()));
                        }
                    }
                    if let Some(tc) = self.in_progress_tool_calls.get(&output_index) {
                        out.push_back(InterStreamEvent::ToolCallComplete(ToolCall {
                            call_id: tc.call_id.clone(),
                            fn_name: tc.fn_name.clone(),
                            fn_arguments: parse_tool_args_json(&tc.fn_arguments),
                            thought_signatures: tc.thought_signatures.clone(),
                        }));
                    }
                } else if item_type == Some("custom_tool_call") {
                    let input = item.x_get_str("input").unwrap_or_default().to_string();
                    self.custom_tool_call_indexes.insert(output_index);
                    let tc = tool_call_from_item(&item, input);
                    self.in_progress_tool_calls.insert(output_index, tc.clone());
                    out.push_back(InterStreamEvent::ToolCallComplete(tc));
                }
            }
            RespStreamEvent::OutputTextDelta { delta, .. } => {
                captured.push_content(options.capture_content, &delta);
                out.push_back(InterStreamEvent::Chunk(delta));
            }
            RespStreamEvent::ReasoningTextDelta { output_index, delta, .. }
            | RespStreamEvent::ReasoningSummaryTextDelta { output_index, delta, .. } => {
                self.streamed_reasoning_indexes.insert(output_index);
                captured.push_reasoning(options.capture_reasoning_content, &delta);
                out.push_back(InterStreamEvent::ReasoningChunk(delta));
            }
            RespStreamEvent::FunctionCallArgumentsDelta { output_index, delta }
            | RespStreamEvent::CustomToolCallInputDelta { output_index, delta } => {
                if let Some(tc) = self.in_progress_tool_calls.get_mut(&output_index) {
                    if let Value::String(ref mut args) = tc.fn_arguments {
                        args.push_str(&delta);
                    }
                    out.push_back(InterStreamEvent::ToolCallChunk(ToolCall {
                        call_id: tc.call_id.clone(),
                        fn_name: tc.fn_name.clone(),
                        fn_arguments: Value::String(delta),
                        thought_signatures: None,
                    }));
                }
            }
            RespStreamEvent::ResponseCompleted { response } => {
                let end = self.finish_response(response, false, options, captured);
                out.push_back(InterStreamEvent::End(end));
            }
            RespStreamEvent::ResponseIncomplete { response } => {
                let end = self.finish_response(response, true, options, captured);
                out.push_back(InterStreamEvent::End(end));
            }
            RespStreamEvent::ResponseFailed { response } => {
                let body = response
                    .error
                    .unwrap_or_else(|| serde_json::json!({ "message": "OpenAI Response Failed" }));
                return Err(options.chat_response_err(body));
            }
            RespStreamEvent::Error => {
                let body = options.parse_json(&message.data)?;
                return Err(options.chat_response_err(body));
            }
        }
        Ok(())
    }

    fn on_eof(
        &mut self,
        _options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) {
        if captured.stop_reason.is_some() && self.in_progress_tool_calls.is_empty() {
            out.push_back(InterStreamEvent::End(take_stream_end(captured, None, None)));
        }
    }
}

fn capture_message_phase(item: &Value, captured: &mut StreamerCapturedData) {
    if item.x_get_str("type").ok() == Some("message")
        && let Ok(p) = item.x_get_str("phase")
        && !p.is_empty()
    {
        captured.phase = Some(p.to_string());
    }
}

fn take_stream_end(
    captured: &mut StreamerCapturedData,
    override_usage: Option<Option<crate::chat::Usage>>,
    captured_response_id: Option<String>,
) -> InterStreamEnd {
    let usage = override_usage.unwrap_or_else(|| captured.usage.take());
    let tools = captured.tool_calls.take();
    captured.into_stream_end(usage, tools, None, captured_response_id)
}

fn tool_call_from_item(item: &Value, arguments: String) -> ToolCall {
    ToolCall {
        call_id: item.x_get_str("call_id").unwrap_or_default().to_string(),
        fn_name: item.x_get_str("name").unwrap_or_default().to_string(),
        fn_arguments: Value::String(arguments),
        thought_signatures: None,
    }
}
