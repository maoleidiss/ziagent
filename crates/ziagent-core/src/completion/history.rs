use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use base64::Engine as _;
use base64::prelude::{BASE64_STANDARD, BASE64_STANDARD_NO_PAD};

use crate::completion::CachePoint;
use crate::conversation::pairing::is_result;
use crate::message::{
    Api, AssistantContent, AssistantMessage, CallId, DocumentData, DocumentMediaType,
    DocumentSourceKind, ImageMediaType, Message, Origin, StopReason, Text, ToolResult,
    ToolResultContent, UserContent,
};
use crate::tool::feedback;

pub const IMAGE_OMITTED: &str = "(image omitted: model does not support images)";
pub const TOOL_IMAGE_OMITTED: &str = "(tool image omitted: model does not support images)";
pub const IMAGE_UNSENDABLE: &str = "(image omitted: the provider cannot receive it in this form)";
pub const AUDIO_UNSENDABLE: &str = "(audio omitted: the provider cannot receive it in this form)";
pub const VIDEO_UNSENDABLE: &str = "(video omitted: the provider cannot receive it in this form)";
pub const DOCUMENT_UNSENDABLE: &str =
    "(document omitted: the provider cannot receive it in this form)";
pub const TOOL_IMAGE_ATTACHED: &str = "(see attached image)";
pub const TOOL_IMAGES_HEADING: &str = "Attached image(s) from tool result:";
pub const NO_TOOL_OUTPUT: &str = "(no tool output)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepts {
    pub user_images: bool,
    pub assistant_images: bool,
    pub tool_result_images: bool,
}

impl Accepts {
    pub const ALL: Self = Self {
        user_images: true,
        assistant_images: true,
        tool_result_images: true,
    };

    pub const TEXT: Self = Self {
        user_images: false,
        assistant_images: false,
        tool_result_images: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    User,
    ToolResult,
    Assistant,
}

#[derive(Debug, Clone, Copy)]
pub enum Media<'a> {
    Image(&'a crate::message::Image, Place),
    Audio(&'a crate::message::Audio),
    Video(&'a crate::message::Video),
    Document(&'a crate::message::DocumentContent),
}

pub trait ReplayTarget: std::fmt::Debug + Sync {
    fn api(&self) -> Api;
    fn provider(&self) -> &str;
    fn model(&self) -> &str;
    fn accepts(&self, model: &str) -> Accepts;

    fn encodes(&self, model: &str, media: Media<'_>) -> bool {
        let _ = (model, media);
        true
    }

    fn normalize_tool_call_id(&self, id: &str, model: &str, source: Option<&Origin>) -> String {
        let _ = (model, source);
        id.to_owned()
    }

    fn takes_documents(&self) -> bool {
        false
    }
}

/// 零深拷贝历史适配：未改动的 `Arc<Message>` 直接共享引用计数，仅对换模型/中断/损坏配对/不兼容媒体节点按需重写。
pub fn adapt(history: &[Arc<Message>], target: &dyn ReplayTarget) -> Vec<Arc<Message>> {
    let model = target.model();
    let api = target.api();
    let provider = target.provider();
    let form = Form {
        target,
        model,
        accepts: target.accepts(model),
    };
    let mut ids = Renamed::default();
    let mut shaped: Vec<Option<Arc<Message>>> = Vec::with_capacity(history.len());
    for (at, message) in history.iter().enumerate() {
        match &**message {
            Message::System { content } => {
                if !content.trim().is_empty() {
                    shaped.push(Some(Arc::clone(message)));
                }
            }
            Message::User { content } => {
                shaped.extend(user(message, content, &mut ids, &form).into_iter().map(Some));
            }
            Message::Assistant(turn) if matches!(turn.stop, Some(StopReason::Aborted(_))) => {
                shaped.push(stopped(turn, &results_after(history, at)));
            }
            Message::Assistant(turn)
                if turn.stop.as_ref().is_some_and(StopReason::is_failure) =>
            {
                shaped.push(None);
            }
            Message::Assistant(turn) => {
                let same = turn
                    .origin
                    .as_ref()
                    .is_some_and(|origin| origin.same_model(&api, provider, model));
                shaped.push(assistant(message, turn, &form, same, &mut ids));
            }
        }
    }
    if is_settled(&shaped) {
        return shaped.into_iter().flatten().collect();
    }
    let pairing = crate::conversation::pairing::Pairing {
        stored: false,
        answers: true,
    };
    let owned: Vec<Option<Message>> = shaped
        .into_iter()
        .map(|message| message.map(Arc::unwrap_or_clone))
        .collect();
    let repaired = merge_users(crate::conversation::pairing::pair(owned, pairing).messages);
    repaired.into_iter().map(Arc::new).collect()
}

/// 将原始会话上的 `CachePoint` 重新映射到 `adapt` 后的消息索引（零额外历史深拷贝）。
pub fn remap_cache_points(
    points: &[CachePoint],
    written: &[Arc<Message>],
    adapted: &[Arc<Message>],
    target: &dyn ReplayTarget,
) -> Vec<CachePoint> {
    let prefix_of = |turns: usize, items: Option<usize>| -> Option<Vec<Arc<Message>>> {
        let mut prefix = Vec::new();
        let mut counted = 0;
        for message in written {
            if counted == turns {
                break;
            }
            let mut message = Arc::clone(message);
            if !matches!(*message, Message::System { .. }) {
                counted += 1;
            }
            if let Some(items) = items.filter(|_| counted == turns) {
                match Arc::make_mut(&mut message) {
                    Message::User { content } => content.truncate(items),
                    Message::Assistant(turn) => turn.content.truncate(items),
                    Message::System { .. } => {}
                }
            }
            prefix.push(message);
        }
        (counted == turns).then_some(prefix)
    };
    points
        .iter()
        .filter_map(|point| {
            let prefix = match *point {
                CachePoint::Tools
                | CachePoint::ToolsThrough(_)
                | CachePoint::System
                | CachePoint::Messages(0) => return Some(*point),
                CachePoint::Messages(turns) => prefix_of(turns, None),
                CachePoint::Within { message, items } => message
                    .checked_add(1)
                    .and_then(|turns| prefix_of(turns, Some(items))),
            }?;
            let adapted_prefix = adapt(&prefix, target);
            Some(shared_prefix(adapted, &adapted_prefix))
        })
        .collect()
}

fn is_settled(history: &[Option<Arc<Message>>]) -> bool {
    let mut last: Option<&Message> = None;
    let mut waiting: Vec<&CallId> = Vec::new();
    for message in history {
        let Some(message) = message.as_deref() else {
            return false;
        };
        match (message, last) {
            (Message::System { .. }, None) => continue,
            (Message::System { .. }, Some(_))
            | (Message::User { .. }, Some(Message::User { .. }))
            | (Message::Assistant(_), Some(Message::Assistant(_))) => return false,
            (Message::Assistant(turn), _) => {
                waiting.extend(turn.tool_calls().map(|call| &call.id));
            }
            (Message::User { content }, _) => {
                let results = content.iter().take_while(|part| is_result(part)).count();
                let answered = content.iter().take(results).all(|part| match part {
                    UserContent::ToolResult(result) => waiting
                        .iter()
                        .position(|id| **id == result.call)
                        .map(|at| waiting.remove(at))
                        .is_some(),
                    _ => false,
                });
                if content.is_empty()
                    || !answered
                    || !waiting.is_empty()
                    || content.iter().skip(results).any(is_result)
                {
                    return false;
                }
            }
        }
        last = Some(message);
    }
    waiting.is_empty()
}

fn shared_prefix(history: &[Arc<Message>], prefix: &[Arc<Message>]) -> CachePoint {
    fn turns(history: &[Arc<Message>]) -> impl Iterator<Item = &Message> {
        history
            .iter()
            .map(Arc::as_ref)
            .filter(|message| !matches!(message, Message::System { .. }))
    }
    fn lead<T: PartialEq>(whole: &[T], part: &[T]) -> (usize, usize, usize) {
        let shared = whole
            .iter()
            .zip(part)
            .take_while(|(whole, part)| whole == part)
            .count();
        (shared, whole.len(), part.len())
    }
    let mut message = 0;
    for (whole, part) in turns(history).zip(turns(prefix)) {
        let (shared, whole, part) = match (whole, part) {
            (Message::User { content: whole }, Message::User { content: part }) => {
                lead(whole, part)
            }
            (Message::Assistant(whole), Message::Assistant(part)) => {
                lead(&whole.content, &part.content)
            }
            _ => (0, 1, 1),
        };
        if shared == whole && shared == part {
            message += 1;
            continue;
        }
        return if shared == 0 {
            CachePoint::Messages(message)
        } else {
            CachePoint::Within {
                message,
                items: shared,
            }
        };
    }
    CachePoint::Messages(message)
}

#[derive(Default)]
struct Renamed<'a> {
    to: Vec<(Cow<'a, CallId>, Cow<'a, CallId>)>,
    taken: HashSet<Cow<'a, str>>,
}

impl<'a> Renamed<'a> {
    fn turn(&mut self) {
        self.to.clear();
    }

    fn claim(&mut self, source: Cow<'a, CallId>, wanted: Cow<'a, str>) -> Cow<'a, CallId> {
        let id = match &*source {
            CallId::Local(_) => source.clone(),
            CallId::Provider(_) => {
                let mut id = wanted.clone();
                let mut attempt: u64 = 1;
                while self.taken.contains(&id) {
                    id = Cow::Owned(with_counter(&wanted, attempt));
                    attempt += 1;
                }
                self.taken.insert(id.clone());
                if id == source.wire() {
                    source.clone()
                } else {
                    Cow::Owned(CallId::from_wire(id))
                }
            }
        };
        self.to.push((source, id.clone()));
        id
    }

    fn answer(&mut self, source: &CallId) -> Option<Cow<'a, CallId>> {
        let mut calls = self
            .to
            .iter()
            .enumerate()
            .filter(|(_, (from, _))| from.as_ref() == source)
            .map(|(at, _)| at);
        let first = calls.next()?;
        if calls.next().is_some() {
            Some(self.to.remove(first).1)
        } else {
            self.to.get(first).map(|(_, id)| id.clone())
        }
    }
}

fn with_counter(id: &str, attempt: u64) -> String {
    let mut digits = Vec::new();
    let mut value = attempt;
    while value > 0 {
        digits.push(char::from_digit((value % 36) as u32, 36).unwrap_or('0'));
        value /= 36;
    }
    digits.reverse();
    let keep = id.chars().count().saturating_sub(digits.len());
    id.chars().take(keep).chain(digits).collect()
}

struct Form<'a> {
    target: &'a dyn ReplayTarget,
    model: &'a str,
    accepts: Accepts,
}

impl Form<'_> {
    fn sends(&self, image: &crate::message::Image, place: Place) -> bool {
        let reads = match place {
            Place::User => self.accepts.user_images,
            Place::ToolResult => self.accepts.tool_result_images,
            Place::Assistant => self.accepts.assistant_images,
        };
        reads
            && !matches!(image.data, DocumentSourceKind::Unknown)
            && self.target.encodes(self.model, Media::Image(image, place))
    }
}

fn assistant<'a>(
    message: &Arc<Message>,
    turn: &'a AssistantMessage,
    form: &Form<'_>,
    same: bool,
    ids: &mut Renamed<'a>,
) -> Option<Arc<Message>> {
    let Form {
        target,
        model,
        accepts,
    } = *form;
    ids.turn();
    let content: Vec<Cow<'a, AssistantContent>> = turn
        .content
        .iter()
        .filter_map(|block| {
            let block = if same {
                match block {
                    AssistantContent::ToolCall(call) => {
                        let id = ids.claim(Cow::Borrowed(&call.id), call.id.wire());
                        if *id == call.id {
                            Cow::Borrowed(block)
                        } else {
                            let mut renamed = AssistantContent::ToolCall(crate::message::ToolCall {
                                id: id.into_owned(),
                                ..call.clone()
                            });
                            if let Some(Some(native)) = renamed.native_slot() {
                                native.edited = true;
                            }
                            Cow::Owned(renamed)
                        }
                    }
                    AssistantContent::Image(_) if !accepts.assistant_images => return None,
                    block => Cow::Borrowed(block),
                }
            } else {
                Cow::Owned(match block.canonical() {
                    AssistantContent::Reasoning(reasoning) => {
                        if reasoning.redacted || reasoning.text.trim().is_empty() {
                            return None;
                        }
                        AssistantContent::Text(Text::new(reasoning.text))
                    }
                    AssistantContent::Opaque(_) => return None,
                    AssistantContent::Image(_) if !accepts.assistant_images => {
                        AssistantContent::Text(Text::new(IMAGE_OMITTED))
                    }
                    AssistantContent::ToolCall(mut call) => {
                        let normalized = target.normalize_tool_call_id(
                            &call.id.wire(),
                            model,
                            turn.origin.as_ref(),
                        );
                        let source = Cow::Owned(call.id);
                        call.id = ids.claim(source, Cow::Owned(normalized)).into_owned();
                        AssistantContent::ToolCall(call)
                    }
                    block => block,
                })
            };
            if block.is_blank() {
                return None;
            }
            Some(match &*block {
                AssistantContent::Image(image) if image.native.is_none() => {
                    if sendable_as_is(image) && form.sends(image, Place::Assistant) {
                        return Some(block);
                    }
                    let image = sendable_image(image.clone());
                    Cow::Owned(
                        if matches!(image.data, DocumentSourceKind::Unknown)
                            || !target.encodes(model, Media::Image(&image, Place::Assistant))
                        {
                            AssistantContent::Text(Text::new(IMAGE_UNSENDABLE))
                        } else {
                            AssistantContent::Image(image)
                        },
                    )
                }
                _ => block,
            })
        })
        .collect();
    if !turn.content.is_empty() && content.is_empty() {
        return None;
    }
    if content.len() == turn.content.len()
        && content.iter().all(|block| matches!(block, Cow::Borrowed(_)))
    {
        return Some(Arc::clone(message));
    }
    Some(Arc::new(Message::Assistant(AssistantMessage {
        content: content.into_iter().map(Cow::into_owned).collect(),
        origin: turn.origin.clone(),
        stop: turn.stop.clone(),
        phase: turn.phase,
    })))
}

fn stopped(turn: &AssistantMessage, answered: &HashSet<&CallId>) -> Option<Arc<Message>> {
    let text = turn
        .content
        .iter()
        .filter(|block| matches!(block, AssistantContent::Text(_)))
        .map(AssistantContent::canonical)
        .filter(|block| !block.is_blank());
    let notes = turn
        .tool_calls()
        .filter(|call| !answered.contains(&call.id))
        .map(|call| AssistantContent::text(feedback::stopped_call_note(call)));
    let content: Vec<AssistantContent> = text.chain(notes).collect();
    (!content.is_empty()).then(|| Arc::new(Message::Assistant(AssistantMessage::new(content))))
}

fn results_after(history: &[Arc<Message>], at: usize) -> HashSet<&CallId> {
    let next = history.get(at.saturating_add(1)).map(Arc::as_ref);
    let content = match next {
        Some(Message::User { content }) => content.as_slice(),
        _ => &[],
    };
    content
        .iter()
        .filter_map(|item| match item {
            UserContent::ToolResult(result) => Some(&result.call),
            _ => None,
        })
        .collect()
}

fn user<'a>(
    message: &Arc<Message>,
    content: &'a [UserContent],
    ids: &mut Renamed<'a>,
    form: &Form<'_>,
) -> Vec<Arc<Message>> {
    let mut shaped: Vec<Cow<'_, UserContent>> = Vec::with_capacity(content.len());
    let mut attached = Vec::new();
    for part in content {
        let placeholder = match part {
            UserContent::Image(image)
                if sendable_as_is(image) && form.sends(image, Place::User) =>
            {
                shaped.push(Cow::Borrowed(part));
                continue;
            }
            UserContent::Image(image) => {
                let image = sendable_image(image.clone());
                if form.sends(&image, Place::User) {
                    shaped.push(Cow::Owned(UserContent::Image(image)));
                    continue;
                }
                if form.accepts.user_images {
                    IMAGE_UNSENDABLE
                } else {
                    IMAGE_OMITTED
                }
            }
            UserContent::Audio(audio) => {
                let mut audio = audio.clone();
                audio.data = sendable(audio.data);
                if !matches!(audio.data, DocumentSourceKind::Unknown)
                    && form.target.encodes(form.model, Media::Audio(&audio))
                {
                    shaped.push(Cow::Owned(UserContent::Audio(audio)));
                    continue;
                }
                AUDIO_UNSENDABLE
            }
            UserContent::Video(video) => {
                let mut video = video.clone();
                video.data = sendable(video.data);
                if !matches!(video.data, DocumentSourceKind::Unknown)
                    && form.target.encodes(form.model, Media::Video(&video))
                {
                    shaped.push(Cow::Owned(UserContent::Video(video)));
                    continue;
                }
                VIDEO_UNSENDABLE
            }
            UserContent::Document(document) => {
                let mut document = document.clone();
                if let DocumentData::File(source) = document.data {
                    document.data = DocumentData::File(sendable(source));
                }
                if document.data != DocumentData::File(DocumentSourceKind::Unknown)
                    && form.target.encodes(form.model, Media::Document(&document))
                {
                    shaped.push(Cow::Owned(UserContent::Document(document)));
                    continue;
                }
                let text = match document.data {
                    DocumentData::Text(text) => Some(text),
                    DocumentData::File(DocumentSourceKind::Base64(data))
                        if !matches!(document.media_type, None | Some(DocumentMediaType::PDF)) =>
                    {
                        BASE64_STANDARD
                            .decode(data.as_bytes())
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok())
                    }
                    DocumentData::File(_) => None,
                };
                if let Some(text) = text {
                    shaped.push(Cow::Owned(UserContent::text(text)));
                    continue;
                }
                DOCUMENT_UNSENDABLE
            }
            UserContent::ToolResult(result) => {
                let answer = ids.answer(&result.call);
                let parts = form.accepts.tool_result_images;
                if answer.as_ref().is_none_or(|id| **id == result.call)
                    && result_as_is(result, form, parts)
                {
                    shaped.push(Cow::Borrowed(part));
                    continue;
                }
                let mut result = result.clone();
                if let Some(id) = answer {
                    result.call = id.into_owned();
                }
                result.content = result_images(result.content, form, &mut attached);
                result.content = result_text_parts(result.content, parts, result.is_error);
                shaped.push(Cow::Owned(UserContent::ToolResult(result)));
                continue;
            }
            UserContent::Text(text) if text.text.trim().is_empty() => continue,
            UserContent::Text(_) => {
                shaped.push(Cow::Borrowed(part));
                continue;
            }
        };
        let repeated = matches!(
            shaped.last().map(|part| &**part),
            Some(UserContent::Text(text)) if text.text == placeholder
        );
        if !repeated {
            shaped.push(Cow::Owned(UserContent::text(placeholder)));
        }
    }
    let unchanged =
        shaped.len() == content.len() && shaped.iter().all(|part| matches!(part, Cow::Borrowed(_)));
    if !shaped.is_empty() && unchanged && attached.is_empty() {
        return vec![Arc::clone(message)];
    }
    let mut messages = Vec::new();
    if !shaped.is_empty() {
        let content = shaped.into_iter().map(Cow::into_owned).collect();
        messages.push(Arc::new(Message::User { content }));
    }
    if !attached.is_empty() {
        let mut content = vec![UserContent::text(TOOL_IMAGES_HEADING)];
        content.extend(attached.into_iter().map(UserContent::Image));
        messages.push(Arc::new(Message::User { content }));
    }
    messages
}

fn result_as_is(result: &ToolResult, form: &Form<'_>, parts: bool) -> bool {
    let images = result.content.iter().all(|part| match part {
        ToolResultContent::Image(image) => {
            sendable_as_is(image) && form.sends(image, Place::ToolResult)
        }
        ToolResultContent::Text(_) | ToolResultContent::Json { .. } => true,
    });
    images && !says_nothing(&result.content) && (parts || texts(&result.content) < 2)
}

fn result_text_parts(
    content: Vec<ToolResultContent>,
    parts: bool,
    is_error: bool,
) -> Vec<ToolResultContent> {
    if says_nothing(&content) {
        let text = if is_error {
            format!("[tool error] {NO_TOOL_OUTPUT}")
        } else {
            NO_TOOL_OUTPUT.to_owned()
        };
        return vec![ToolResultContent::text(text)];
    }
    if parts || texts(&content) < 2 {
        return content;
    }
    let mut joined: Vec<String> = Vec::new();
    let mut images = Vec::new();
    for part in content {
        match part {
            ToolResultContent::Text(text) => joined.push(text.text),
            ToolResultContent::Json { value } => joined.push(value.to_string()),
            image @ ToolResultContent::Image(_) => images.push(image),
        }
    }
    std::iter::once(ToolResultContent::text(joined.join("\n")))
        .chain(images)
        .collect()
}

fn says_nothing(content: &[ToolResultContent]) -> bool {
    content.iter().all(|part| match part {
        ToolResultContent::Text(text) => text.text.trim().is_empty(),
        ToolResultContent::Json { .. } | ToolResultContent::Image(_) => false,
    })
}

fn texts(content: &[ToolResultContent]) -> usize {
    content
        .iter()
        .filter(|part| !matches!(part, ToolResultContent::Image(_)))
        .count()
}

fn result_images(
    content: Vec<ToolResultContent>,
    form: &Form<'_>,
    attached: &mut Vec<crate::message::Image>,
) -> Vec<ToolResultContent> {
    let mut shaped: Vec<ToolResultContent> = Vec::with_capacity(content.len());
    for part in content {
        match part {
            ToolResultContent::Image(image) => {
                let image = sendable_image(image);
                if form.sends(&image, Place::ToolResult) {
                    shaped.push(ToolResultContent::Image(image));
                    continue;
                }
                let placeholder = if form.sends(&image, Place::User) {
                    attached.push(image);
                    TOOL_IMAGE_ATTACHED
                } else {
                    TOOL_IMAGE_OMITTED
                };
                if shaped.last().and_then(ToolResultContent::as_text) != Some(placeholder) {
                    shaped.push(ToolResultContent::text(placeholder));
                }
            }
            part => shaped.push(part),
        }
    }
    shaped
}

fn sendable(source: DocumentSourceKind) -> DocumentSourceKind {
    match source {
        DocumentSourceKind::Raw(bytes) => DocumentSourceKind::Base64(BASE64_STANDARD.encode(bytes)),
        source => source,
    }
}

fn sendable_as_is(image: &crate::message::Image) -> bool {
    match &image.data {
        DocumentSourceKind::Raw(_) => false,
        DocumentSourceKind::Base64(data) => image.media_type.is_some() || sniffed(data).is_none(),
        _ => true,
    }
}

fn sendable_image(mut image: crate::message::Image) -> crate::message::Image {
    image.data = sendable(image.data);
    if image.media_type.is_none()
        && let DocumentSourceKind::Base64(data) = &image.data
    {
        image.media_type = sniffed(data);
    }
    image
}

fn sniffed(data: &str) -> Option<ImageMediaType> {
    let head: String = data.chars().take(24).collect();
    let bytes = BASE64_STANDARD
        .decode(head.as_bytes())
        .or_else(|_| BASE64_STANDARD_NO_PAD.decode(head.as_bytes()))
        .ok()?;
    ImageMediaType::sniff(&bytes)
}

fn merge_users(history: Vec<Message>) -> Vec<Message> {
    let mut merged: Vec<Message> = Vec::with_capacity(history.len());
    for message in history {
        match (merged.last_mut(), message) {
            (Some(Message::User { content: previous }), Message::User { content })
                if !previous.is_empty() && !content.is_empty() =>
            {
                previous.extend(content);
            }
            (_, message) => merged.push(message),
        }
    }
    merged
}
