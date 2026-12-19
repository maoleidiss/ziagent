use std::iter::FromIterator;
use std::slice::{Iter, IterMut};

use serde::{Deserialize, Serialize};

use crate::chat::{Binary, ContentPart, CustomPart, ToolCall, ToolResponse};
use crate::support;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageContent {
    parts: Vec<ContentPart>,
}

impl MessageContent {
    pub fn from_text(content: impl Into<String>) -> Self {
        Self { parts: vec![ContentPart::Text(content.into())] }
    }

    pub fn from_parts(parts: impl Into<Vec<ContentPart>>) -> Self {
        Self { parts: parts.into() }
    }

    pub fn from_tool_calls(tool_calls: Vec<ToolCall>) -> Self {
        Self { parts: tool_calls.into_iter().map(ContentPart::ToolCall).collect() }
    }

    pub fn push(&mut self, part: impl Into<ContentPart>) { self.parts.push(part.into()); }
    pub fn iter(&self) -> Iter<'_, ContentPart> { self.parts.iter() }
    pub fn iter_mut(&mut self) -> IterMut<'_, ContentPart> { self.parts.iter_mut() }
    pub fn parts(&self) -> &Vec<ContentPart> { &self.parts }
    pub fn is_empty(&self) -> bool { self.parts.is_empty() }
    pub fn len(&self) -> usize { self.parts.len() }

    pub fn texts(&self) -> Vec<&str> {
        self.parts.iter().filter_map(ContentPart::as_text).collect()
    }

    pub fn into_texts(self) -> Vec<String> {
        self.parts.into_iter().filter_map(ContentPart::into_text).collect()
    }

    pub fn thought_signatures(&self) -> Vec<&str> {
        self.parts.iter().filter_map(ContentPart::as_thought_signature).collect()
    }

    pub fn tool_calls(&self) -> Vec<&ToolCall> {
        self.parts.iter().filter_map(ContentPart::as_tool_call).collect()
    }

    pub fn tool_responses(&self) -> Vec<&ToolResponse> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::ToolResponse(tr) => Some(tr),
                _ => None,
            })
            .collect()
    }

    pub fn reasoning_contents(&self) -> Vec<&str> {
        self.parts.iter().filter_map(ContentPart::as_reasoning_content).collect()
    }

    pub fn joined_texts(&self) -> Option<String> {
        join_texts(self.texts().into_iter())
    }

    pub fn into_joined_texts(self) -> Option<String> {
        let texts = self.into_texts();
        if texts.len() == 1 {
            return texts.into_iter().next();
        }
        join_texts(texts.iter().map(String::as_str))
    }

    pub fn is_text_only(&self) -> bool {
        self.parts.iter().all(|p| matches!(p, ContentPart::Text(_)))
    }
}

fn join_texts<'a>(mut iter: impl Iterator<Item = &'a str>) -> Option<String> {
    let first = iter.next()?;
    let mut combined = first.to_string();
    for text in iter {
        support::combine_text_with_empty_line(&mut combined, text);
    }
    Some(combined)
}

impl Extend<ContentPart> for MessageContent {
    fn extend<T: IntoIterator<Item = ContentPart>>(&mut self, iter: T) { self.parts.extend(iter); }
}

impl IntoIterator for MessageContent {
    type Item = ContentPart;
    type IntoIter = std::vec::IntoIter<ContentPart>;
    fn into_iter(self) -> Self::IntoIter { self.parts.into_iter() }
}

impl<'a> IntoIterator for &'a MessageContent {
    type Item = &'a ContentPart;
    type IntoIter = Iter<'a, ContentPart>;
    fn into_iter(self) -> Self::IntoIter { self.parts.iter() }
}

impl<'a> IntoIterator for &'a mut MessageContent {
    type Item = &'a mut ContentPart;
    type IntoIter = IterMut<'a, ContentPart>;
    fn into_iter(self) -> Self::IntoIter { self.parts.iter_mut() }
}

impl FromIterator<ContentPart> for MessageContent {
    fn from_iter<T: IntoIterator<Item = ContentPart>>(iter: T) -> Self {
        Self { parts: iter.into_iter().collect() }
    }
}

impl From<&str> for MessageContent {
    fn from(s: &str) -> Self { Self::from_text(s) }
}
impl From<&String> for MessageContent {
    fn from(s: &String) -> Self { Self::from_text(s) }
}
impl From<String> for MessageContent {
    fn from(s: String) -> Self { Self::from_text(s) }
}
impl From<Vec<ToolCall>> for MessageContent {
    fn from(tool_calls: Vec<ToolCall>) -> Self { Self::from_tool_calls(tool_calls) }
}
impl From<ToolCall> for MessageContent {
    fn from(tool_call: ToolCall) -> Self { Self { parts: vec![ContentPart::ToolCall(tool_call)] } }
}
impl From<ToolResponse> for MessageContent {
    fn from(tr: ToolResponse) -> Self { Self { parts: vec![ContentPart::ToolResponse(tr)] } }
}
impl From<Vec<ToolResponse>> for MessageContent {
    fn from(trs: Vec<ToolResponse>) -> Self {
        Self { parts: trs.into_iter().map(ContentPart::ToolResponse).collect() }
    }
}
impl From<ContentPart> for MessageContent {
    fn from(part: ContentPart) -> Self { Self { parts: vec![part] } }
}
impl From<Binary> for MessageContent {
    fn from(bin: Binary) -> Self { Self { parts: vec![bin.into()] } }
}
impl From<CustomPart> for MessageContent {
    fn from(custom: CustomPart) -> Self { Self { parts: vec![ContentPart::Custom(custom)] } }
}
impl From<Vec<ContentPart>> for MessageContent {
    fn from(parts: Vec<ContentPart>) -> Self { Self { parts } }
}
