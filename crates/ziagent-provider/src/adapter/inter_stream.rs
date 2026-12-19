use crate::chat::{CustomPart, StopReason, Usage};

#[derive(Debug)]
pub enum InterStreamThoughtBlock {
    Signed {
        reasoning_content: Option<String>,
        signature: String,
    },
    Custom(CustomPart),
}

#[derive(Debug, Default)]
pub struct InterStreamEnd {
    pub captured_usage: Option<Usage>,

    pub captured_stop_reason: Option<StopReason>,

    pub captured_text_content: Option<String>,

    pub captured_reasoning_content: Option<String>,

    pub captured_tool_calls: Option<Vec<crate::chat::ToolCall>>,

    pub captured_thought_signatures: Option<Vec<String>>,

    pub captured_thought_blocks: Option<Vec<InterStreamThoughtBlock>>,

    pub captured_binaries: Vec<crate::chat::Binary>,

    pub captured_response_id: Option<String>,

    pub captured_phase: Option<String>,
}

#[derive(Debug)]
pub enum InterStreamEvent {
    Start,
    Chunk(String),
    ReasoningChunk(String),
    ThoughtSignatureChunk(String),
    ToolCallChunk(crate::chat::ToolCall),
    ToolCallComplete(crate::chat::ToolCall),
    Heartbeat,
    End(InterStreamEnd),
}
