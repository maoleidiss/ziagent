use crate::completion::{CompletionResponse, FinishReason, Usage};
use crate::message::{AssistantContent, Opaque};
use crate::streaming::{Item, Part, StreamEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion;

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Finish {
    pub usage: Usage,
    pub response_id: Option<String>,
    pub finish_reason: Option<FinishReason>,
}

pub(crate) fn canonical(block: AssistantContent) -> AssistantContent {
    match block {
        AssistantContent::Opaque(opaque) => AssistantContent::Opaque(Opaque {
            replay: false,
            ..opaque
        }),
        block => block.into_canonical(),
    }
}

pub(crate) fn events_of(response: &CompletionResponse) -> Vec<Item<StreamEvent>> {
    let parts = (0..).zip(&response.choice);
    let events = parts.flat_map(|(at, content)| StreamEvent::whole(Part::new(at), content));
    events.map(Item::Event).collect()
}
