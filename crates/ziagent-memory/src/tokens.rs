use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ziagent_core::catalog::ModelSpec;
use ziagent_core::completion::{CompletionRequest, Message, ToolDefinition, Usage};
use ziagent_core::conversation::{Conversation, MessageId};

#[derive(Debug, Clone, Copy)]
pub struct HeuristicTokenCounter {
    bytes_per_token: f32,
    per_message_overhead: usize,
    per_attachment_tokens: usize,
}

impl HeuristicTokenCounter {
    fn bytes_to_tokens(&self, bytes: usize) -> usize {
        let tokens = (bytes as f32) / self.bytes_per_token;
        tokens.ceil() as usize
    }

    /// 中日韩/多字节 UTF-8 文本按每 2 字节约 1 token 估算，纯 ASCII 保持原每 4 字节 1 token 快路径。
    pub fn str_to_tokens(&self, text: &str) -> usize {
        if text.is_ascii() {
            return self.bytes_to_tokens(text.len());
        }
        let ascii = text.bytes().filter(u8::is_ascii).count();
        let non_ascii = text.len().saturating_sub(ascii);
        self.bytes_to_tokens(ascii).saturating_add(non_ascii.div_ceil(2))
    }

    pub fn count_tool(&self, tool: &ToolDefinition) -> usize {
        let bytes = tool.name.len().saturating_add(tool.description.len());
        self.bytes_to_tokens(bytes.saturating_add(json_len(&tool.parameters)))
            .saturating_add(self.per_message_overhead)
    }

    pub fn count_user(&self, content: &ziagent_core::message::UserContent) -> usize {
        use ziagent_core::message::UserContent;
        match content {
            UserContent::Text(text) => self.str_to_tokens(&text.text),
            UserContent::ToolResult(result) => result
                .content
                .iter()
                .map(|c| match c {
                    ziagent_core::message::ToolResultContent::Text(t) => {
                        self.str_to_tokens(&t.text)
                    }
                    ziagent_core::message::ToolResultContent::Json { value } => {
                        self.bytes_to_tokens(json_len(value))
                    }
                    ziagent_core::message::ToolResultContent::Image(_) => {
                        self.per_attachment_tokens
                    }
                })
                .fold(0, usize::saturating_add),
            UserContent::Image(_)
            | UserContent::Audio(_)
            | UserContent::Video(_)
            | UserContent::Document(_) => self.per_attachment_tokens,
        }
    }

    fn count_assistant(&self, content: &ziagent_core::message::AssistantContent) -> usize {
        use ziagent_core::message::AssistantContent;
        match content {
            AssistantContent::Text(text) => self.str_to_tokens(&text.text),
            AssistantContent::Reasoning(reasoning) => self.str_to_tokens(&reasoning.text),
            AssistantContent::ToolCall(call) => {
                let name_bytes = call.function.name.len();
                let args_bytes = json_len(&call.function.arguments);
                self.bytes_to_tokens(name_bytes + args_bytes)
            }
            AssistantContent::Image(_) => self.per_attachment_tokens,

            AssistantContent::Opaque(opaque) => self.bytes_to_tokens(json_len(&opaque.item)),
            other => self.bytes_to_tokens(json_len(other)),
        }
    }
}

fn json_len(value: &impl serde::Serialize) -> usize {
    struct Len(usize);
    impl io::Write for Len {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut len = Len(0);
    serde_json::to_writer(&mut len, value).map_or(0, |()| len.0)
}

pub const ATTACHMENT_TOKENS: usize = 1_200;

impl Default for HeuristicTokenCounter {
    fn default() -> Self {
        Self {
            bytes_per_token: 4.0,
            per_message_overhead: 4,
            per_attachment_tokens: ATTACHMENT_TOKENS,
        }
    }
}

impl HeuristicTokenCounter {
    pub fn count(&self, message: &Message) -> usize {
        let content_tokens: usize = match message {
            Message::User { content } => content
                .iter()
                .map(|c| self.count_user(c))
                .fold(0, usize::saturating_add),
            Message::Assistant(turn) => turn
                .content
                .iter()
                .map(|c| self.count_assistant(c))
                .fold(0, usize::saturating_add),
            Message::System { content } => self.str_to_tokens(content),
        };
        content_tokens.saturating_add(self.per_message_overhead)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub usage: Usage,

    pub through: MessageId,
}

#[derive(Clone, Copy, Debug)]
pub struct Prepared<'a> {
    pub model: &'a str,

    pub prompt: Option<&'a str>,

    pub tools: &'a [Arc<ToolDefinition>],

    pub history: &'a Conversation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestStart {
    fingerprint: u64,
    messages: usize,
}

impl Prepared<'_> {
    pub fn start(&self) -> RequestStart {
        let messages = self.history.messages().len();
        RequestStart {
            fingerprint: self.fingerprint(messages),
            messages,
        }
    }

    fn fingerprint(&self, messages: usize) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.model, self.prompt).hash(&mut hasher);
        for tool in self.tools {
            let mut bytes = HashWriter(&mut hasher);
            let _ = serde_json::to_writer(&mut bytes, &**tool);
        }
        for entry in self.history.entries().take(messages) {
            (entry.key(), std::ptr::from_ref(entry.message).addr()).hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn whole_tokens(&self) -> u64 {
        estimate_sent(self.prompt, self.tools, self.history.messages())
    }
}

pub fn request_estimate(request: &CompletionRequest) -> u64 {
    estimate_sent(None, &request.tools, &request.chat_history)
}

fn estimate_sent(
    prompt: Option<&str>,
    tools: &[Arc<ToolDefinition>],
    messages: &[Arc<Message>],
) -> u64 {
    let counter = HeuristicTokenCounter::default();
    let prompt = prompt.map_or(0, |prompt| counter.count(&Message::system(prompt)));
    let tools = tools.iter().map(|tool| counter.count_tool(tool));
    let tools = tools.fold(0, usize::saturating_add);
    (prompt.saturating_add(tools) as u64).saturating_add(crate::estimate_tokens(messages))
}

struct HashWriter<'h>(&'h mut DefaultHasher);

impl io::Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn next_request_tokens(
    anchor: Option<&Anchor>,
    sent: Option<RequestStart>,
    request: &Prepared<'_>,
) -> u64 {
    let anchored = anchor.zip(sent).and_then(|(anchor, sent)| {
        let at = request.history.index_of(anchor.through)?;
        let follows = at == sent.messages || at.saturating_add(1) == sent.messages;
        let same = follows && request.fingerprint(sent.messages) == sent.fingerprint;
        let reported = anchor.usage.context_tokens().filter(|_| same)?;
        let after = request.history.messages().get(at.saturating_add(1)..);
        Some(reported.saturating_add(crate::estimate_tokens(after.unwrap_or_default())))
    });
    anchored.unwrap_or_else(|| request.whole_tokens())
}

const OUTPUT_MARGIN: u64 = 4_096;

pub fn output_room(spec: &ModelSpec, tokens: u64, asked: u64) -> u64 {
    spec.context_window.map_or(asked, |window| {
        asked.min(u64::from(window).saturating_sub(tokens.saturating_add(OUTPUT_MARGIN)))
    })
}

pub fn fits(spec: &ModelSpec, tokens: u64, asked: u64, least: u64) -> bool {
    spec.input_limit()
        .is_none_or(|limit| tokens <= u64::from(limit))
        && output_room(spec, tokens, asked) >= least
}
