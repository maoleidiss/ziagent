use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ziagent_core::completion::Message;
use ziagent_core::conversation::{Author, Conversation, MessageId};
use ziagent_core::message::{ToolCall, ToolResult, ToolResultContent, UserContent};

use crate::HeuristicTokenCounter;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub results: usize,

    pub tokens: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClearToolOutputs {
    pub keep_tokens: usize,

    pub keep_under: usize,

    pub keep_images: usize,
}

impl Default for ClearToolOutputs {
    fn default() -> Self {
        Self {
            keep_tokens: 20_000,
            keep_under: 500,
            keep_images: 2,
        }
    }
}

impl ClearToolOutputs {
    pub const PLACEHOLDER: &'static str =
        "[earlier tool output archived locally; read by artifact ref, do not rerun]";

    pub fn new(keep_tokens: usize) -> Self {
        Self {
            keep_tokens,
            ..Self::default()
        }
    }

    pub fn with_keep_under(mut self, keep_under: usize) -> Self {
        self.keep_under = keep_under;
        self
    }

    pub fn with_keep_images(mut self, keep_images: usize) -> Self {
        self.keep_images = keep_images;
        self
    }

    pub fn clear_conversation(&self, conversation: &mut Conversation, by: Author) -> Cleared {
        self.plan(conversation).apply(conversation, None, by)
    }

    pub fn plan(&self, conversation: &Conversation) -> ClearPlan {
        self.plan_with(conversation, false)
    }

    pub fn plan_including_latest(&self, conversation: &Conversation) -> ClearPlan {
        self.plan_with(conversation, true)
    }

    fn plan_with(&self, conversation: &Conversation, include_latest: bool) -> ClearPlan {
        let (targets, cleared) = self.targets(conversation.messages(), include_latest);
        let through = targets
            .keys()
            .next_back()
            .and_then(|&at| conversation.id(at));
        let messages = conversation.messages();
        let mut planned = Vec::new();
        let mut by_id = BTreeMap::new();
        for (at, items) in targets {
            let (Some(id), Some(message)) = (conversation.id(at), messages.get(at)) else {
                continue;
            };
            planned.push((id, message.clone()));
            by_id.insert(id, items);
        }
        ClearPlan {
            cleared,
            through,
            targets: by_id,
            planned,
        }
    }

    fn targets(
        &self,
        messages: &[impl Borrow<Message>],
        include_latest: bool,
    ) -> (BTreeMap<usize, Vec<usize>>, Cleared) {
        let counter = HeuristicTokenCounter::default();
        let mut cleared = Cleared::default();
        let mut targets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut kept = 0;
        let mut kept_images = 0usize;
        let earlier = if include_latest {
            messages
        } else {
            messages
                .split_last()
                .map_or(&[][..], |(_, earlier)| earlier)
        };
        for (at, message) in earlier.iter().enumerate().rev() {
            let Message::User { content } = message.borrow() else {
                continue;
            };
            for (item_at, item) in content.iter().enumerate().rev() {
                let tokens = counter.count_user(item);
                let UserContent::ToolResult(result) = item else {
                    continue;
                };
                if is_cleared(&result.content) {
                    continue;
                }
                // L1 默认尽量保留短错误输出帮助排障；但对 L2 紧急清理（include_latest）或超大错误日志（>= 4x keep_under）允许归档清理，防止大编译报错卡死压缩。
                if result.is_error
                    && !include_latest
                    && tokens < self.keep_under.saturating_mul(4).max(1600)
                {
                    continue;
                }
                let images = result
                    .content
                    .iter()
                    .filter(|c| matches!(c, ToolResultContent::Image(_)))
                    .count();
                if images > 0 {
                    kept_images = kept_images.saturating_add(images);
                    if kept_images > self.keep_images {
                        targets.entry(at).or_default().push(item_at);
                        cleared.results += 1;
                        cleared.tokens += tokens;
                        continue;
                    }
                }
                if tokens < self.keep_under {
                    continue;
                }
                kept += tokens;
                if kept <= self.keep_tokens {
                    continue;
                }
                targets.entry(at).or_default().push(item_at);
                cleared.results += 1;
                cleared.tokens += tokens;
            }
        }
        (targets, cleared)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClearPlan {
    pub cleared: Cleared,

    pub through: Option<MessageId>,
    targets: BTreeMap<MessageId, Vec<usize>>,

    planned: Vec<(MessageId, Arc<Message>)>,
}

impl ClearPlan {
    pub fn entries(&self) -> impl Iterator<Item = (MessageId, &Arc<Message>)> {
        self.planned.iter().map(|(id, message)| (*id, message))
    }

    pub fn apply_archived(
        &self,
        conversation: &mut Conversation,
        references: &BTreeMap<MessageId, String>,
        by: Author,
    ) -> Cleared {
        self.apply_using(conversation, None, by, references)
    }

    pub fn holds(&self, conversation: &Conversation) -> bool {
        self.planned.iter().all(|(id, was)| {
            let now = conversation
                .index_of(*id)
                .and_then(|at| conversation.messages().get(at));
            now.is_some_and(|now| Arc::ptr_eq(now, was) || now == was)
        })
    }

    pub fn calls<'c>(
        &self,
        conversation: &'c Conversation,
    ) -> impl Iterator<Item = (Option<&'c ToolCall>, &'c ToolResult)> {
        let mut reply = None;
        conversation.entries().flat_map(move |entry| {
            let content = match entry.message {
                Message::User { content } => content.as_slice(),
                Message::Assistant(answer) => {
                    reply = Some(answer);
                    &[]
                }
                Message::System { .. } => &[],
            };
            let reply = reply;
            let items = self.targets.get(&entry.id).into_iter().flatten();
            items.filter_map(move |&at| match content.get(at) {
                Some(UserContent::ToolResult(result)) => {
                    let mut calls = reply.into_iter().flat_map(|reply| reply.tool_calls());
                    Some((calls.find(|call| call.id == result.call), result))
                }
                _ => None,
            })
        })
    }

    pub fn apply(
        &self,
        conversation: &mut Conversation,
        notes: Option<&str>,
        by: Author,
    ) -> Cleared {
        self.apply_using(conversation, notes, by, &BTreeMap::new())
    }

    fn apply_using(
        &self,
        conversation: &mut Conversation,
        notes: Option<&str>,
        by: Author,
        references: &BTreeMap<MessageId, String>,
    ) -> Cleared {
        let placed = |notes: &str| {
            let through = self.through.and_then(|id| conversation.index_of(id));
            let message = through.and_then(|at| conversation.messages().get(at));
            !notes.trim().is_empty()
                && matches!(message.map(|it| &**it), Some(Message::User { .. }))
        };
        if notes.is_some_and(|notes| !placed(notes)) {
            return Cleared::default();
        }
        let mut call_map: BTreeMap<ziagent_core::message::CallId, ToolCall> = BTreeMap::new();
        for entry in conversation.entries() {
            if let Message::Assistant(answer) = entry.message {
                for call in answer.tool_calls() {
                    call_map.insert(call.id.clone(), call.clone());
                }
            }
        }
        conversation.edit_each(by, |entry| {
            let items = self.targets.get(&entry.id);
            let notes = notes.filter(|_| self.through == Some(entry.id));
            if items.is_none() && notes.is_none() {
                return None;
            }
            let items = items.map_or(&[][..], Vec::as_slice);
            let mut message = entry.message.clone();
            clear_items(
                &mut message,
                items,
                references.get(&entry.id).map(String::as_str),
                &call_map,
            );
            let noted = match (notes, &mut message) {
                (Some(notes), Message::User { content }) => {
                    content.push(UserContent::text(format!(
                        "{NOTES_OPEN}{}{NOTES_CLOSE}",
                        notes.trim()
                    )));
                    true
                }
                _ => false,
            };
            (!items.is_empty() || noted).then_some(message)
        });
        self.cleared
    }
}

const NOTES_OPEN: &str = "<cleared-output-notes>\nNotes on the tool outputs above, written \
     before they were cleared:\n";

const NOTES_CLOSE: &str = "\n</cleared-output-notes>";

pub fn is_output_notes(text: &str) -> bool {
    text.starts_with(NOTES_OPEN) && text.ends_with(NOTES_CLOSE)
}

fn clear_items(
    message: &mut Message,
    items: &[usize],
    reference: Option<&str>,
    call_map: &BTreeMap<ziagent_core::message::CallId, ToolCall>,
) {
    let Message::User { content } = message else {
        return;
    };
    for (at, item) in content.iter_mut().enumerate() {
        if let UserContent::ToolResult(result) = item
            && items.contains(&at)
        {
            let summary = crate::tool_summary::summarize_tool_call(call_map.get(&result.call), result);
            let text = match (summary.is_empty(), reference) {
                (false, Some(r)) => format!(
                    "{}\nSummary: {summary}\nFull output: {r}",
                    ClearToolOutputs::PLACEHOLDER
                ),
                (false, None) => format!("{}\nSummary: {summary}", ClearToolOutputs::PLACEHOLDER),
                (true, Some(r)) => format!("{}\nFull output: {r}", ClearToolOutputs::PLACEHOLDER),
                (true, None) => ClearToolOutputs::PLACEHOLDER.into(),
            };
            result.content = vec![ToolResultContent::text(text)];
        }
    }
}

pub(crate) fn is_cleared(content: &[ToolResultContent]) -> bool {
    matches!(content, [only] if only.as_text().is_some_and(|s|s.starts_with(ClearToolOutputs::PLACEHOLDER)))
}
