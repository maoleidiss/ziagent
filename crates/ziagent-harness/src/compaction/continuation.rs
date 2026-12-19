//! A bounded, deterministic handoff. It travels with the summary, not with the
//! long-lived runtime cache: rewind/undo must not resurrect a newer checkpoint.
use super::{SummaryState, TrackedSet};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Weak};
use ziagent_core::{
    completion::Message,
    conversation::{self, Conversation, MessageId},
    execution::ArtifactRef,
    message::UserContent,
    tool::{ChangeKind, FilesChanged},
};

pub(super) const SECTION: &str = "continuation";

/// `None` means the end **at planning time**, not the end when the side call
/// returns. A tail append may also replace a message while retaining its ID.
#[derive(Clone)]
pub(super) struct Prefix {
    messages: Vec<(MessageId, Weak<Message>)>,
}

impl Prefix {
    pub(super) fn capture(conv: &Conversation, end: usize) -> Self {
        let messages = conv
            .entries()
            .zip(conv.messages())
            .take(end)
            .map(|(e, msg)| (e.id, Arc::downgrade(msg)))
            .collect();
        Self { messages }
    }

    pub(super) fn len(&self) -> usize {
        self.messages.len()
    }

    pub(super) fn boundary(
        &self,
        conv: &Conversation,
        keep: Option<MessageId>,
    ) -> Result<Option<MessageId>, String> {
        let end = self.len();
        if end == 0
            || !self
                .messages
                .iter()
                .enumerate()
                .all(|(i, (id, old))| conv.id(i) == Some(*id) && old.ptr_eq(&Arc::downgrade(&conv.messages()[i])))
            || keep.is_some() && conv.id(end) != keep
            || matches!(conv.messages().get(end).map(Arc::as_ref), Some(Message::User {content}) if content.iter().any(|p| matches!(p, UserContent::ToolResult(_))))
        {
            return Err("压缩前缀或保留边界已变化，未替换视图".into());
        }
        Ok(conv.id(end))
    }
}

// Keep a single ordered payload in SummaryState.tracked. Other tracked sets
// intentionally sort/deduplicate; they cannot represent recency or chronology.
#[derive(Default, Serialize, Deserialize)]
struct Checkpoint {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    user_excerpts_oldest_first: Vec<(MessageId, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachment_sources: Vec<(MessageId, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    file_observations: Vec<(MessageId, String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    result_refs: Vec<(MessageId, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stopped_after_input: Option<MessageId>,
}

fn excerpt(raw: &str, limit: usize) -> String {
    let (text, _) = crate::user_hooks::redact_sensitive_text(raw);
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= limit {
        return clean;
    }
    let head: String = clean.chars().take(limit / 2).collect();
    let tail: String = clean.chars().rev().take(limit / 2 - 1).collect();
    format!("{head}…{}", tail.chars().rev().collect::<String>())
}

fn push<T>(items: &mut Vec<T>, item: T, limit: usize) {
    items.push(item);
    if items.len() > limit {
        items.drain(..items.len() - limit);
    }
}

pub(super) fn user_parts(parts: &[UserContent], limit: usize) -> (String, String) {
    let mut text = Vec::new();
    let mut media = Vec::new();
    for part in parts {
        let label = match part {
            UserContent::Text(t) => {
                let raw = t.text.trim();
                if conversation::is_system_reminder_text(raw) {
                    continue;
                }
                if let Some((name, _, _)) = conversation::user_attached_file(raw) {
                    format!("file: {}", excerpt(name, 48))
                } else if let Some((name, _, _, _)) = conversation::user_attached_document(raw) {
                    format!("document: {}", excerpt(name, 48))
                } else if let Some((kind, path, _)) = conversation::user_attachment_note(raw) {
                    format!("{kind}: {}", excerpt(path, 48))
                } else if conversation::is_attachment_text(raw) {
                    "attachment".to_string()
                } else {
                    // Older clients sometimes combined the text and file blocks.
                    let mut plain = raw;
                    for marker in [
                        "<attached_file ",
                        "<attached_document ",
                        conversation::FILE_OPEN,
                        conversation::UNATTACHED_OPEN,
                        "<system-reminder",
                    ] {
                        if let Some((head, _)) = plain.split_once(marker) {
                            plain = head;
                            if marker != "<system-reminder" {
                                media.push("attachment".to_owned());
                            }
                        }
                    }
                    if !plain.is_empty() {
                        text.push(plain);
                    }
                    continue;
                }
            }
            UserContent::Image(_) => "image".into(),
            UserContent::Audio(_) => "audio".into(),
            UserContent::Video(_) => "video".into(),
            UserContent::Document(_) => "document".into(),
            UserContent::ToolResult(_) => continue,
        };
        media.push(label);
    }
    (excerpt(&text.join(" "), limit), excerpt(&media.join(", "), 144))
}

// Only standalone nudges may share a slot. A short change of mind (e.g. 取消),
// a qualification or even a question is not a nudge.
fn resume_only(text: &str) -> bool {
    let bare = text.trim_end_matches(['。', '！', '.', '!']).trim_end();
    matches!(bare, "继续" | "请继续")
        || ["continue", "please continue", "resume"]
            .iter()
            .any(|s| bare.eq_ignore_ascii_case(s))
}

// Only the summary still present in this branch is authoritative. Read its small
// metadata directly rather than deserializing the entire archived transcript.
pub(super) fn previous(conv: &Conversation) -> SummaryState {
    let Some(first) = conv.entries().next() else {
        return SummaryState::default();
    };
    let author = ziagent_memory::summary_author();
    if first.author != Some(&author) {
        return SummaryState::default();
    }
    let mut state = SummaryState::default();
    for (_, aside) in conv.asides().rev() {
        let anchor = match aside.kind.as_str() {
            ziagent_memory::COMPACTED => "summary",
            super::HANDOVER_RECORD => "inserted_id",
            _ => continue,
        };
        if aside.author != author
            || serde_json::from_value::<MessageId>(aside.value[anchor].clone()).ok() != Some(first.id)
        {
            continue;
        }
        let Ok(mut prior) = serde_json::from_value::<SummaryState>(aside.value["state"].clone()) else {
            continue;
        };
        // Upgrade old sessions when the active summary has preserved entries.
        // Do not follow missing anchors, parse model text, or scan the backing log.
        if let Some(entries) = aside.value["replaced_entries"].as_array() {
            if !prior.tracked.iter().any(|set| set.name == SECTION) {
                let recent = entries
                    .iter()
                    .rev()
                    .take(128)
                    .rev()
                    .filter_map(|raw| conversation::Entry::deserialize(raw).ok());
                attach_archived(recent, &mut prior);
            } else {
                let mut cp = Checkpoint::take(&mut prior);
                cp.repair_resumes(conv, aside, entries);
                cp.store(&mut prior);
            }
        }
        state = prior;
        break;
    }
    state
}

pub(super) fn attach(conv: &Conversation, range: std::ops::Range<usize>, state: &mut SummaryState) {
    let mut cp = Checkpoint::take(state);
    for entry in conv.entries().take(range.end).skip(range.start) {
        cp.observe(entry);
    }
    cp.store(state);
}

// Restoring into a fresh Conversation allocates new IDs. Read the archived
// identity in place, skipping entries without an unambiguous source instead.
fn attach_archived(entries: impl Iterator<Item = conversation::Entry>, state: &mut SummaryState) {
    let mut cp = Checkpoint::take(state);
    for (index, e) in entries.enumerate() {
        let Some(id) = e.id else { continue };
        cp.observe(archived_ref(&e, id, index));
    }
    cp.store(state);
}

fn archived_ref(e: &conversation::Entry, id: MessageId, index: usize) -> conversation::EntryRef<'_> {
    conversation::EntryRef {
        index,
        id,
        message: &e.message,
        author: e.author.as_ref(),
        made: e.made.unwrap_or_default(),
        facts: &e.facts,
    }
}

impl Checkpoint {
    fn take(state: &mut SummaryState) -> Self {
        let cp: Checkpoint = state
            .tracked
            .iter()
            .find(|s| s.name == SECTION)
            .and_then(|s| s.values.first())
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_default();
        state.tracked.retain(|s| s.name != SECTION);
        cp
    }

    // Older checkpoints could contain three nudges and no request. Recover
    // only user text from the current archive or its explicitly nested parent.
    // Never import stale files, side effects or instructions across a stop.
    fn repair_resumes(&mut self, conv: &Conversation, aside: &conversation::Aside, entries: &[serde_json::Value]) {
        let inputs = &mut self.user_excerpts_oldest_first;
        if inputs.len() != 3
            || self.stopped_after_input.is_some()
            || !inputs.iter().all(|(_, text)| resume_only(text))
        {
            return;
        }
        let parent = || {
            let head = entries.first()?;
            let id = MessageId::deserialize(&head["id"]).ok()?;
            if aside.kind != ziagent_memory::COMPACTED
                || aside.after != conv.id(0)
                || head["id"] != aside.value["replaced"][0]
                || conversation::Author::deserialize(&head["author"]).ok().as_ref() != Some(&aside.author)
            {
                return None;
            }
            conv.asides().rev().find_map(|(_, old)| {
                (old.kind == ziagent_memory::COMPACTED
                    && old.author == aside.author
                    && old.after == Some(id)
                    && old.value["summary"] == head["id"])
                    .then(|| old.value["replaced_entries"].as_array())
                    .flatten()
            })
        };
        let mut found = Vec::new();
        let mut matched = 0;
        let nested = std::iter::once_with(parent)
            .flatten()
            .flat_map(|rows| rows.iter().rev());
        for row in entries.iter().rev().chain(nested).take(256) {
            if row["message"]["role"] != "user" {
                continue;
            }
            let Ok(e) = conversation::Entry::deserialize(row) else {
                return;
            };
            if e.is_stop_marker() {
                break;
            }
            let Some(id) = e.id else { return };
            let entry = archived_ref(&e, id, 0);
            if !entry.is_users_own() {
                continue;
            }
            let Message::User { content } = entry.message else {
                continue;
            };
            let (text, _) = user_parts(content, 420);
            if text.is_empty() {
                continue;
            }
            if matched < inputs.len() {
                if inputs[inputs.len() - 1 - matched] != (id, text) {
                    return;
                }
                matched += 1;
            } else if !resume_only(&text) {
                found.push((id, text));
                if found.len() == 2 {
                    break;
                }
            }
        }
        if !found.is_empty() {
            inputs.splice(..2, found.into_iter().rev());
        }
    }

    fn observe(&mut self, entry: conversation::EntryRef<'_>) {
        let cp = self;
        if entry.is_stop_marker() {
            cp.stopped_after_input = cp.user_excerpts_oldest_first.last().map(|(id, _)| *id);
            return;
        }
        let Message::User { content } = entry.message else {
            return;
        };
        if entry.is_users_own() {
            let (text, attachments) = user_parts(content, 420);
            if !attachments.is_empty() {
                cp.attachment_sources.retain(|(id, _)| *id != entry.id);
                push(&mut cp.attachment_sources, (entry.id, attachments), 4);
            }
            if !text.is_empty() {
                cp.user_excerpts_oldest_first.retain(|(id, _)| *id != entry.id);
                let inputs = &mut cp.user_excerpts_oldest_first;
                if resume_only(&text)
                    && inputs
                        .last()
                        .is_some_and(|(id, last)| Some(*id) != cp.stopped_after_input && resume_only(last))
                {
                    inputs.pop();
                }
                push(inputs, (entry.id, text), 3);
            }
        }
        for (id, facts) in entry.facts.iter() {
            let mut matches = content.iter().filter_map(|p| match p {
                UserContent::ToolResult(r) if &r.call == id => Some(r),
                _ => None,
            });
            if !matches.next().is_some_and(|r| !r.is_error)
                || matches.next().is_some()
                || !matches!(
                    facts.get::<ziagent_core::tool::ExitStatus>(),
                    Ok(None) | Ok(Some(ziagent_core::tool::ExitStatus::Exited(0)))
                )
            {
                continue;
            }
            if let Ok(Some(FilesChanged(files))) = facts.get::<FilesChanged>() {
                for file in files {
                    let path = excerpt(&file.path, 220);
                    cp.file_observations.retain(|(_, prior, _)| prior != &path);
                    let status = match (file.kind, file.after.and_then(|s| s.hash)) {
                        (ChangeKind::Deleted, _) => "deleted".to_owned(),
                        (_, Some(hash)) => {
                            format!("written:{}", hash.0.chars().take(12).collect::<String>())
                        }
                        _ => "changed".to_owned(),
                    };
                    push(&mut cp.file_observations, (entry.id, path, status), 6);
                }
            }
            if let Ok(Some(artifact)) = facts.get::<ArtifactRef>()
                && artifact.uri.starts_with("blob:")
                && artifact.uri.len() <= 128
            {
                cp.result_refs.retain(|(_, prior)| prior != &artifact.uri);
                push(&mut cp.result_refs, (entry.id, artifact.uri), 3);
            }
        }
    }
    fn store(self, state: &mut SummaryState) {
        if let Ok(json) = serde_json::to_string(&self)
            && json != "{}"
        {
            // Quoted history must not be able to close the surrounding section.
            let payload = json.replace('<', "\\u003c").replace('>', "\\u003e");
            state.tracked.push(TrackedSet {
                name: SECTION.into(),
                values: [payload].into(),
            });
        }
    }
}

#[cfg(test)]
#[path = "continuation_tests.rs"]
mod tests;
