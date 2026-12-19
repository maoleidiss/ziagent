use super::AnthropicAdapter;
use crate::adapter::adapters::support::{
    SseHandler, StreamerCapturedData, StreamerOptions,
};
use crate::adapter::inter_stream::{InterStreamEvent, InterStreamThoughtBlock};
use crate::chat::{CustomPart, ToolCall};
use crate::webc::Message;
use crate::Result;
use serde_json::{Map, Value};
use std::collections::VecDeque;
use value_ext::JsonValueExt;

#[derive(Default)]
pub struct AnthropicStreamHandler {
    captured_thought_blocks: Vec<InterStreamThoughtBlock>,
    in_progress_block: InProgressBlock,
    warned_unreplayable_thinking: bool,
}

#[derive(Default)]
enum InProgressBlock {
    #[default]
    Text,
    ToolUse {
        id: String,
        name: String,
        input: String,
    },
    Thinking(ThinkingBlock),
}

#[derive(Default)]
pub(super) struct ThinkingBlock {
    reasoning: Option<String>,
    signature: Option<String>,
}

impl ThinkingBlock {
    pub(super) fn new(reasoning: Option<String>, signature: Option<String>) -> Self {
        Self { reasoning, signature }
    }

    fn append_reasoning(&mut self, reasoning: &str) {
        if let Some(captured) = &mut self.reasoning {
            captured.push_str(reasoning);
        }
    }

    pub(super) fn append_signature_delta(&mut self, delta: &str) {
        if let Some(signature) = &mut self.signature {
            signature.push_str(delta);
        }
    }

    pub(super) fn into_thought_block(self) -> Option<InterStreamThoughtBlock> {
        let signature = self.signature.filter(|s| !s.is_empty())?;
        Some(InterStreamThoughtBlock::Signed {
            reasoning_content: self.reasoning,
            signature,
        })
    }
}

impl SseHandler for AnthropicStreamHandler {
    fn on_message(
        &mut self,
        message: Message,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) -> Result<()> {
        match message.event.as_str() {
            "message_start" => {
                capture_usage(options, captured, "/message/usage", &message.data)?;
            }
            "message_delta" => {
                capture_usage(options, captured, "/usage", &message.data)?;
                if let Ok(data) = options.parse_json::<Value>(&message.data)
                    && let Ok(reason) = data.x_get::<String>("/delta/stop_reason")
                {
                    captured.stop_reason = Some(reason);
                }
            }
            "content_block_start" => {
                let mut data: Value = options.parse_json(&message.data)?;
                match data.x_get_str("/content_block/type") {
                    Ok("text") => self.in_progress_block = InProgressBlock::Text,
                    Ok("thinking") => {
                        let thinking = data.x_take::<String>("/content_block/thinking").unwrap_or_default();
                        let signature = data.x_take::<String>("/content_block/signature").unwrap_or_default();
                        if !thinking.is_empty() {
                            captured.push_reasoning(options.capture_reasoning_content, &thinking);
                        }
                        self.warn_if_thinking_not_captured(options);
                        let cap = options.capture_reasoning_content;
                        self.in_progress_block = InProgressBlock::Thinking(ThinkingBlock::new(
                            cap.then_some(thinking.clone()),
                            cap.then(|| signature.clone()),
                        ));
                        if !signature.is_empty() {
                            out.push_back(InterStreamEvent::ThoughtSignatureChunk(signature));
                        }
                        if !thinking.is_empty() {
                            out.push_back(InterStreamEvent::ReasoningChunk(thinking));
                        }
                    }
                    Ok("redacted_thinking") => {
                        self.warn_if_thinking_not_captured(options);
                        if options.capture_reasoning_content
                            && let Ok(block) = data.x_take::<Value>("/content_block")
                        {
                            self.captured_thought_blocks.push(InterStreamThoughtBlock::Custom(CustomPart {
                                model_iden: Some(options.model_iden.clone()),
                                data: block,
                            }));
                        }
                    }
                    Ok("tool_use") => {
                        let id: String = data.x_take("/content_block/id")?;
                        let name: String = data.x_take("/content_block/name")?;
                        out.push_back(InterStreamEvent::ToolCallChunk(ToolCall {
                            call_id: id.clone(),
                            fn_name: name.clone(),
                            fn_arguments: Value::String(String::new()),
                            thought_signatures: None,
                        }));
                        self.in_progress_block = InProgressBlock::ToolUse {
                            id,
                            name,
                            input: String::new(),
                        };
                    }
                    Ok(txt) => tracing::warn!("unhandled content type: {txt}"),
                    Err(e) => tracing::error!("{e:?}"),
                }
            }
            "content_block_delta" => {
                let mut data: Value = options.parse_json(&message.data)?;
                match &mut self.in_progress_block {
                    InProgressBlock::Text => {
                        if let Ok(content) = data.x_take::<String>("/delta/text") {
                            captured.push_content(options.capture_content, &content);
                            out.push_back(InterStreamEvent::Chunk(content));
                        }
                    }
                    InProgressBlock::ToolUse { id, name, input } => {
                        let partial = data.x_get_str("/delta/partial_json")?;
                        input.push_str(partial);
                        out.push_back(InterStreamEvent::ToolCallChunk(ToolCall {
                            call_id: id.clone(),
                            fn_name: name.clone(),
                            fn_arguments: Value::String(partial.to_owned()),
                            thought_signatures: None,
                        }));
                    }
                    InProgressBlock::Thinking(tb) => {
                        if let Ok(thinking) = data.x_take::<String>("/delta/thinking") {
                            tb.append_reasoning(&thinking);
                            captured.push_reasoning(options.capture_reasoning_content, &thinking);
                            out.push_back(InterStreamEvent::ReasoningChunk(thinking));
                        } else if let Ok(signature) = data.x_take::<String>("/delta/signature") {
                            tb.append_signature_delta(&signature);
                            out.push_back(InterStreamEvent::ThoughtSignatureChunk(signature));
                        } else {
                            tracing::warn!(
                                "content_block_delta for thinking block but no thinking or signature found: {data:?}"
                            );
                        }
                    }
                }
            }
            "content_block_stop" => {
                match std::mem::replace(&mut self.in_progress_block, InProgressBlock::Text) {
                    InProgressBlock::ToolUse { id, name, input } => {
                        if let Some(tc) = capture_tool_call(options, captured, id, name, input, false) {
                            out.push_back(InterStreamEvent::ToolCallComplete(tc));
                        }
                    }
                    InProgressBlock::Thinking(tb) => {
                        if let Some(block) = tb.into_thought_block() {
                            self.captured_thought_blocks.push(block);
                        }
                    }
                    InProgressBlock::Text => {}
                }
            }
            "message_stop" => {
                if let InProgressBlock::ToolUse { id, name, input } =
                    std::mem::replace(&mut self.in_progress_block, InProgressBlock::Text)
                {
                    capture_tool_call(options, captured, id, name, input, true);
                }
                let captured_usage = options.capture_usage.then(|| {
                    captured.usage.take().map(|mut usage| {
                        if usage.prompt_tokens.is_some() || usage.completion_tokens.is_some() {
                            usage.total_tokens = Some(
                                usage.prompt_tokens.unwrap_or(0) + usage.completion_tokens.unwrap_or(0),
                            );
                        }
                        usage
                    })
                }).flatten();
                let tools = captured.tool_calls.take();
                let thoughts = (!self.captured_thought_blocks.is_empty())
                    .then(|| std::mem::take(&mut self.captured_thought_blocks));
                let end = captured.into_stream_end(captured_usage, tools, thoughts, None);
                out.push_back(InterStreamEvent::End(end));
            }
            "ping" => out.push_back(InterStreamEvent::Heartbeat),
            "error" => {
                tracing::warn!("Anthropic stream error event, data: {}", message.data);
                let body: Value = serde_json::from_str(&message.data)
                    .unwrap_or_else(|_| Value::String(message.data));
                return Err(options.chat_response_err(body));
            }
            other => tracing::warn!("UNKNOWN MESSAGE TYPE: {other}, data: {}", message.data),
        }
        Ok(())
    }
}

impl AnthropicStreamHandler {
    fn warn_if_thinking_not_captured(&mut self, options: &StreamerOptions) {
        if options.capture_tool_calls
            && !options.capture_reasoning_content
            && !self.warned_unreplayable_thinking
        {
            self.warned_unreplayable_thinking = true;
            tracing::warn!(
                "anthropic - thinking block received with capture_tool_calls but not \
                 capture_reasoning_content; thought signatures will not be captured and \
                 the tool continuation will be missing its thinking blocks"
            );
        }
    }
}

fn capture_usage(
    options: &StreamerOptions,
    captured: &mut StreamerCapturedData,
    usage_path: &str,
    message_data: &str,
) -> Result<()> {
    if !options.capture_usage {
        return Ok(());
    }
    let mut data: Value = options.parse_json(message_data)?;
    if let Ok(usage_value) = data.x_take::<Value>(usage_path) {
        AnthropicAdapter::merge_anthropic_usage(&mut captured.usage, usage_value);
    }
    Ok(())
}

fn capture_tool_call(
    options: &StreamerOptions,
    captured: &mut StreamerCapturedData,
    id: String,
    name: String,
    input: String,
    cut_off: bool,
) -> Option<ToolCall> {
    let fn_arguments = if input.is_empty() && !cut_off {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(&input).unwrap_or_else(|e| {
            if !cut_off {
                tracing::warn!(
                    "Anthropic streamer: failed to parse tool-call input JSON ({} bytes): {e}",
                    input.len()
                );
            }
            Value::String(input)
        })
    };
    let tc = ToolCall {
        call_id: id,
        fn_name: name,
        fn_arguments,
        thought_signatures: None,
    };
    captured.push_tool_call(options.capture_tool_calls, &tc);
    (!cut_off).then_some(tc)
}
