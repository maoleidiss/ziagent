use crate::adapter::inter_stream::{InterStreamEnd, InterStreamEvent, InterStreamThoughtBlock};
use crate::chat::{ContentPart, MessageContent, StopReason, ToolCall, Usage};
use crate::webc::FrameTap;
use futures::Stream;
use serde::{Deserialize, Serialize};
use std::pin::Pin;
use std::task::{Context, Poll};

type InterStreamType = Pin<Box<dyn Stream<Item = crate::Result<InterStreamEvent>> + Send>>;

pub struct ChatStream {
    inter_stream: InterStreamType,

    frame_tap: Option<FrameTap>,
}

impl ChatStream {
    pub(crate) fn new(inter_stream: InterStreamType) -> Self {
        ChatStream {
            inter_stream,
            frame_tap: None,
        }
    }

    pub(crate) fn from_inter_stream<T>(inter_stream: T) -> Self
    where
        T: Stream<Item = crate::Result<InterStreamEvent>> + Send + 'static,
    {
        let boxed_stream: InterStreamType = Box::pin(inter_stream);
        ChatStream::new(boxed_stream)
    }

    pub(crate) fn with_frame_tap(mut self, frame_tap: Option<FrameTap>) -> Self {
        self.frame_tap = frame_tap;
        self
    }
}

impl Stream for ChatStream {
    type Item = crate::Result<ChatStreamEvent>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        match Pin::new(&mut this.inter_stream).poll_next(cx) {
            Poll::Ready(Some(Ok(event))) => {
                let chat_event = match event {
                    InterStreamEvent::Start => ChatStreamEvent::Start,
                    InterStreamEvent::Chunk(content) => {
                        ChatStreamEvent::Chunk(StreamChunk { content })
                    }
                    InterStreamEvent::ReasoningChunk(content) => {
                        ChatStreamEvent::ReasoningChunk(StreamChunk { content })
                    }
                    InterStreamEvent::ThoughtSignatureChunk(content) => {
                        ChatStreamEvent::ThoughtSignatureChunk(StreamChunk { content })
                    }
                    InterStreamEvent::ToolCallChunk(tool_call) => {
                        ChatStreamEvent::ToolCallChunk(ToolChunk { tool_call })
                    }
                    InterStreamEvent::ToolCallComplete(tool_call) => {
                        ChatStreamEvent::ToolCallComplete(ToolChunk { tool_call })
                    }
                    InterStreamEvent::Heartbeat => ChatStreamEvent::Heartbeat,
                    InterStreamEvent::End(inter_end) => ChatStreamEvent::End(inter_end.into()),
                };

                if let Some(frame_tap) = this.frame_tap.as_ref()
                    && let ChatStreamEvent::End(stream_end) = &chat_event
                {
                    frame_tap.on_stream_end(stream_end);
                }

                Poll::Ready(Some(Ok(chat_event)))
            }
            Poll::Ready(Some(Err(e))) => {
                if let Some(frame_tap) = this.frame_tap.as_ref() {
                    frame_tap.on_error(&e);
                }

                Poll::Ready(Some(Err(e)))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum ChatStreamEvent {
    Start,

    Chunk(StreamChunk),

    ReasoningChunk(StreamChunk),

    ThoughtSignatureChunk(StreamChunk),

    ToolCallChunk(ToolChunk),

    ToolCallComplete(ToolChunk),

    End(StreamEnd),

    Heartbeat,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StreamChunk {
    pub content: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ToolChunk {
    pub tool_call: ToolCall,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct StreamEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_usage: Option<Usage>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_stop_reason: Option<StopReason>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_content: Option<MessageContent>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_reasoning_content: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_response_id: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_phase: Option<String>,
}

impl From<InterStreamEnd> for StreamEnd {
    fn from(inter_end: InterStreamEnd) -> Self {
        let captured_text_content = inter_end.captured_text_content;
        let mut captured_tool_calls = inter_end.captured_tool_calls;

        let mut leading_content: Vec<ContentPart> = Vec::new();
        if let Some(captured_blocks) = inter_end.captured_thought_blocks {
            for block in captured_blocks {
                match block {
                    InterStreamThoughtBlock::Signed {
                        reasoning_content,
                        signature,
                    } => {
                        leading_content.push(ContentPart::ThoughtSignature(signature));
                        if let Some(reasoning_content) = reasoning_content {
                            leading_content.push(ContentPart::ReasoningContent(reasoning_content));
                        }
                    }
                    InterStreamThoughtBlock::Custom(custom_part) => {
                        leading_content.push(ContentPart::Custom(custom_part))
                    }
                }
            }
        }
        if let Some(captured_thoughts) = inter_end.captured_thought_signatures {
            leading_content.extend(
                captured_thoughts
                    .into_iter()
                    .map(ContentPart::ThoughtSignature),
            );
        }

        let mirrored_signatures = leading_content
            .iter()
            .filter_map(|part| part.as_thought_signature().map(str::to_string))
            .collect::<Vec<_>>();
        if !mirrored_signatures.is_empty() {
            if let Some(tool_calls) = captured_tool_calls.as_mut()
                && let Some(first_call) = tool_calls.first_mut()
            {
                first_call
                    .thought_signatures
                    .get_or_insert(mirrored_signatures);
            }
        }

        let mut captured_content =
            (!leading_content.is_empty()).then(|| MessageContent::from_parts(leading_content));
        if let Some(captured_text_content) = captured_text_content {
            if let Some(existing_content) = &mut captured_content {
                existing_content.extend(MessageContent::from_text(captured_text_content));
            } else {
                captured_content = Some(MessageContent::from_text(captured_text_content));
            }
        }
        if let Some(captured_tool_calls) = captured_tool_calls {
            if let Some(existing_content) = &mut captured_content {
                existing_content.extend(MessageContent::from_tool_calls(captured_tool_calls));
            } else {
                captured_content = Some(MessageContent::from_tool_calls(captured_tool_calls));
            }
        }
        if !inter_end.captured_binaries.is_empty() {
            let bin_parts = inter_end
                .captured_binaries
                .into_iter()
                .map(ContentPart::Binary);
            if let Some(existing_content) = &mut captured_content {
                existing_content.extend(bin_parts);
            } else {
                captured_content = Some(MessageContent::from_parts(bin_parts.collect::<Vec<_>>()));
            }
        }

        StreamEnd {
            captured_usage: inter_end.captured_usage,
            captured_stop_reason: inter_end.captured_stop_reason,
            captured_content,
            captured_reasoning_content: inter_end.captured_reasoning_content,
            captured_response_id: inter_end.captured_response_id,
            captured_phase: inter_end.captured_phase,
        }
    }
}
