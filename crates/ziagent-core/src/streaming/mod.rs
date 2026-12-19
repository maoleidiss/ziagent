mod event;

use std::pin::Pin;
use std::sync::Arc;

use futures::Stream;
use serde::{Deserialize, Serialize};

use crate::completion::CompletionResponse;
use crate::error::ErrorReport;
pub use crate::json_utils::parse_partial_arguments;
pub use event::{
    Item, OutputStreamKind, Part, PartKind, StreamEvent, ToolEvent, ToolEventEnvelope,
};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnknownPayload(serde_json::Value);

impl UnknownPayload {
    pub fn new(value: serde_json::Value) -> Self {
        Self(value)
    }

    pub fn value(&self) -> &serde_json::Value {
        &self.0
    }
}

impl std::fmt::Debug for UnknownPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bytes = serde_json::to_vec(&self.0).map_or(0, |json| json.len());
        write!(f, "UnknownPayload({bytes} bytes redacted)")
    }
}

impl From<serde_json::Value> for UnknownPayload {
    fn from(value: serde_json::Value) -> Self {
        Self(value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Relayed {
    Origin(crate::message::Origin),
    Item(Item<StreamEvent>),
    Usage(crate::completion::Usage),
    Done(Arc<CompletionResponse>),
}

pub type StreamEvents = Pin<Box<dyn Stream<Item = Result<Relayed, ErrorReport>> + Send + 'static>>;
