use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use crate::completion::{AssistantContent, CompletionRequest, CompletionResponse, FinishReason, Usage};
use crate::effect::{Answered, EffectKind};
use crate::error::{ErrorKind, ErrorReport, ProviderError};
use crate::lock;
use crate::message::{
    Api, CallId, Message, Origin, Reasoning, Text, ToolCall, ToolFunction, ToolName, UserContent,
};
use crate::serve::{Dispatch, Reply};
use crate::streaming::{Item, Part, PartKind, Relayed, StreamEvent, UnknownPayload};

use super::streaming::{MOCK_PROVIDER, MockStreamEvent};

pub const MOCK_API: Api = Api::from_static("mock.script");
pub const MOCK_MODEL: &str = "mock-model";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MockError {
    Provider(String),
    Request(String),
    ProviderResponse(crate::provider_response::ProviderResponseError),
    Stalled(std::time::Duration),
}

impl MockError {
    pub fn provider(message: impl Into<String>) -> Self {
        Self::Provider(message.into())
    }

    pub fn request(message: impl Into<String>) -> Self {
        Self::Request(message.into())
    }

    pub(crate) fn into_completion_error(self) -> ProviderError {
        match self {
            Self::Provider(message) => ProviderError::Provider(message),
            Self::Request(message) => ProviderError::request(message),
            Self::ProviderResponse(response) => ProviderError::ProviderResponse(Box::new(response)),
            Self::Stalled(idle) => ProviderError::Stalled(idle),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MockTurn {
    response: Result<MockTurnResponse, MockError>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct MockTurnResponse {
    choice: Vec<AssistantContent>,
    usage: Usage,
    response_id: Option<String>,
    provider_request_id: Option<String>,
    finish_reason: Option<FinishReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raw: Option<serde_json::Value>,
}

impl MockTurn {
    pub fn text(text: impl Into<String>) -> Self {
        Self::from_content(AssistantContent::text(text.into()))
    }

    pub fn tool_call(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: serde_json::Value,
    ) -> Self {
        match ToolName::new(name) {
            Ok(name) => Self::from_content(AssistantContent::ToolCall(ToolCall::from_wire(
                id,
                ToolFunction::new(name, arguments),
            ))),
            Err(error) => Self::error(error.to_string()),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            response: Err(MockError::provider(message)),
        }
    }

    pub fn provider_response_error(
        status: http::StatusCode,
        body: impl Into<String>,
        request_id: impl Into<String>,
    ) -> Self {
        Self {
            response: Err(MockError::ProviderResponse(
                crate::provider_response::ProviderResponseError::new(status, body)
                    .with_provider_request_id(Some(request_id.into())),
            )),
        }
    }

    pub fn request_error(message: impl Into<String>) -> Self {
        Self {
            response: Err(MockError::request(message)),
        }
    }

    pub fn from_content(content: AssistantContent) -> Self {
        Self::from_contents([content])
    }

    pub fn from_contents(content: impl IntoIterator<Item = AssistantContent>) -> Self {
        Self {
            response: Ok(MockTurnResponse {
                choice: content.into_iter().collect(),
                usage: Usage::default(),
                response_id: None,
                provider_request_id: None,
                finish_reason: None,
                raw: None,
            }),
        }
    }

    pub fn with_call_id(mut self, call_id: impl Into<String>) -> Self {
        let call_id = call_id.into();
        if let Ok(response) = &mut self.response {
            for content in &mut response.choice {
                if let AssistantContent::ToolCall(tool_call) = content {
                    tool_call.id = CallId::from_wire(call_id);
                    break;
                }
            }
        }
        self
    }

    pub fn with_usage(mut self, usage: Usage) -> Self {
        if let Ok(response) = &mut self.response {
            response.usage = usage;
        }
        self
    }

    pub fn with_response_id(mut self, response_id: impl Into<String>) -> Self {
        if let Ok(response) = &mut self.response {
            response.response_id = Some(response_id.into());
        }
        self
    }

    pub fn with_provider_request_id(mut self, request_id: impl Into<String>) -> Self {
        if let Ok(response) = &mut self.response {
            response.provider_request_id = Some(request_id.into());
        }
        self
    }

    pub fn with_finish_reason(mut self, finish_reason: FinishReason) -> Self {
        if let Ok(response) = &mut self.response {
            response.finish_reason = Some(finish_reason);
        }
        self
    }

    fn into_completion_response(self) -> Result<CompletionResponse, ProviderError> {
        let response = self.response.map_err(MockError::into_completion_error)?;
        let raw = match &response.raw {
            Some(raw) => raw.clone(),
            None => serde_json::to_value(&response)?,
        };
        let mut origin = Origin::new(MOCK_API, MOCK_PROVIDER, MOCK_MODEL);
        origin.response_id = response.response_id;
        let mut completion = CompletionResponse::new(response.choice, response.usage, origin, raw)
            .with_optional_finish_reason(response.finish_reason);
        completion.provider_request_id = response.provider_request_id;
        Ok(completion)
    }
}

fn request_has_user_text(req: &CompletionRequest, needle: &str) -> bool {
    req.chat_history.iter().any(|msg| {
        let Message::User { content } = msg.as_ref() else {
            return false;
        };
        content.iter().any(|part| match part {
            UserContent::Text(Text { text, .. }) => text.contains(needle),
            _ => false,
        })
    })
}

struct RoutedStreamTurns {
    matcher: Arc<dyn Fn(&CompletionRequest) -> bool + Send + Sync>,
    stream_turns: VecDeque<Vec<MockStreamEvent>>,
}

#[derive(Default)]
struct MockState {
    turns: Mutex<VecDeque<MockTurn>>,
    stream_turns: Mutex<VecDeque<Vec<MockStreamEvent>>>,
    routes: Mutex<Vec<RoutedStreamTurns>>,
    requests: Mutex<Vec<CompletionRequest>>,
}

#[derive(Clone, Default)]
pub struct MockCompletionModel {
    state: Arc<MockState>,
}

impl MockCompletionModel {
    pub fn text(text: impl Into<String>) -> Self {
        Self::from_turns([MockTurn::text(text)])
    }

    pub fn from_turns(turns: impl IntoIterator<Item = MockTurn>) -> Self {
        Self {
            state: Arc::new(MockState {
                turns: Mutex::new(turns.into_iter().collect()),
                ..Default::default()
            }),
        }
    }

    pub fn from_stream_turns(
        stream_turns: impl IntoIterator<Item = impl IntoIterator<Item = MockStreamEvent>>,
    ) -> Self {
        Self {
            state: Arc::new(MockState {
                stream_turns: Mutex::new(
                    stream_turns
                        .into_iter()
                        .map(|turn| turn.into_iter().collect())
                        .collect(),
                ),
                ..Default::default()
            }),
        }
    }

    pub fn with_route<T, I>(
        self,
        matcher: impl Fn(&CompletionRequest) -> bool + Send + Sync + 'static,
        stream_turns: I,
    ) -> Self
    where
        I: IntoIterator<Item = T>,
        T: IntoIterator<Item = MockStreamEvent>,
    {
        lock(&self.state.routes).push(RoutedStreamTurns {
            matcher: Arc::new(matcher),
            stream_turns: stream_turns
                .into_iter()
                .map(|turn| turn.into_iter().collect())
                .collect(),
        });
        self
    }

    pub fn with_user_route<T, I>(self, needle: impl Into<String>, stream_turns: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: IntoIterator<Item = MockStreamEvent>,
    {
        let needle = needle.into();
        self.with_route(move |req| request_has_user_text(req, &needle), stream_turns)
    }

    pub fn requests(&self) -> Vec<CompletionRequest> {
        lock(&self.state.requests).clone()
    }

    pub fn request_count(&self) -> usize {
        lock(&self.state.requests).len()
    }

    pub fn script(&self) -> Vec<MockTurn> {
        lock(&self.state.turns).iter().cloned().collect()
    }

    pub(crate) async fn serve_effect(&self, kind: EffectKind, _dispatch: Dispatch) -> Reply {
        let EffectKind::Completion { request, stream } = kind else {
            return Reply::Outcome(Err(ErrorReport::new(
                ErrorKind::HandlerUnavailable,
                "mock model only handles completion effects",
            )));
        };
        let model_name = request
            .model
            .clone()
            .unwrap_or_else(|| MOCK_MODEL.to_owned());
        let owned_req = Arc::unwrap_or_clone(request);
        let routed_turn = {
            let mut routes = lock(&self.state.routes);
            routes
                .iter_mut()
                .find(|r| (r.matcher)(&owned_req))
                .map(|r| r.stream_turns.pop_front())
        };
        lock(&self.state.requests).push(owned_req);

        if !stream {
            let turn = lock(&self.state.turns).pop_front();
            let Some(turn) = turn else {
                return Reply::Outcome(Err(ErrorReport::new(
                    ErrorKind::Provider,
                    "mock completion model has no scripted completion turn",
                )));
            };
            return Reply::Outcome(
                turn.into_completion_response()
                    .map(|r| Answered::Completion(Arc::new(r)))
                    .map_err(ErrorReport::from),
            );
        }

        let scripted = match routed_turn {
            Some(Some(events)) => Some(events),
            Some(None) => {
                return Reply::Outcome(Err(ErrorReport::new(
                    ErrorKind::Provider,
                    "mock completion model routed stream has no remaining scripted turn",
                )));
            }
            None => lock(&self.state.stream_turns).pop_front(),
        };
        let events = match scripted {
            Some(events) => events,
            None => {
                // Fall back to unary turns if caller constructed via MockCompletionModel::text/from_turns
                let unary = lock(&self.state.turns).pop_front();
                match unary {
                    Some(turn) => {
                        return Reply::Outcome(
                            turn.into_completion_response()
                                .map(|r| Answered::Completion(Arc::new(r)))
                                .map_err(ErrorReport::from),
                        );
                    }
                    None => {
                        return Reply::Outcome(Err(ErrorReport::new(
                            ErrorKind::Provider,
                            "mock completion model has no scripted streaming turn",
                        )));
                    }
                }
            }
        };

        let relayed = build_stream_relayed(events, model_name);
        Reply::Stream(Box::pin(futures::stream::iter(relayed)))
    }
}

fn build_stream_relayed(
    events: Vec<MockStreamEvent>,
    model_name: String,
) -> Vec<Result<Relayed, ErrorReport>> {
    let mut origin = Origin::new(MOCK_API, MOCK_PROVIDER, model_name);
    let mut out = vec![Ok(Relayed::Origin(origin.clone()))];
    let mut choice: Vec<AssistantContent> = Vec::new();
    let mut next_part: u32 = 0;

    let mut open_text: Option<(Part, String)> = None;
    let mut open_reasoning: Option<(Part, String, String)> = None;
    let mut open_calls: HashMap<String, (Part, String, String)> = HashMap::new();
    let mut open_call_order: Vec<String> = Vec::new();

    let flush_text = |open_text: &mut Option<(Part, String)>,
                      out: &mut Vec<Result<Relayed, ErrorReport>>,
                      choice: &mut Vec<AssistantContent>| {
        if let Some((part, text)) = open_text.take() {
            let content = AssistantContent::text(text);
            out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                part,
                content: content.clone(),
            }))));
            choice.push(content);
        }
    };

    let flush_reasoning = |open_reasoning: &mut Option<(Part, String, String)>,
                           out: &mut Vec<Result<Relayed, ErrorReport>>,
                           choice: &mut Vec<AssistantContent>| {
        if let Some((part, _id, text)) = open_reasoning.take() {
            let content = AssistantContent::Reasoning(Reasoning::new(text));
            out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                part,
                content: content.clone(),
            }))));
            choice.push(content);
        }
    };

    let mut final_usage = Usage::default();
    let mut final_finish = None;
    let mut provider_request_id = None;
    let mut raw = serde_json::Value::Null;

    for event in events {
        match event {
            MockStreamEvent::RequestId(id) => {
                provider_request_id = Some(id);
            }
            MockStreamEvent::Text(delta) => {
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                let part = match &mut open_text {
                    Some((part, buf)) => {
                        buf.push_str(&delta);
                        *part
                    }
                    None => {
                        let part = Part::new(next_part);
                        next_part += 1;
                        out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                            part,
                            kind: PartKind::Text,
                            name: None,
                        }))));
                        open_text = Some((part, delta.clone()));
                        part
                    }
                };
                if !delta.is_empty() {
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Text {
                        part,
                        text: delta,
                    }))));
                }
            }
            MockStreamEvent::TextStart { .. } => {
                flush_text(&mut open_text, &mut out, &mut choice);
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                let part = Part::new(next_part);
                next_part += 1;
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                    part,
                    kind: PartKind::Text,
                    name: None,
                }))));
                open_text = Some((part, String::new()));
            }
            MockStreamEvent::TextAdditionalParams(_) => {}
            MockStreamEvent::Reasoning { id, text } => {
                flush_text(&mut open_text, &mut out, &mut choice);
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                let part = Part::new(next_part);
                next_part += 1;
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                    part,
                    kind: PartKind::Reasoning,
                    name: None,
                }))));
                if !text.is_empty() {
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Reasoning {
                        part,
                        text: text.clone(),
                    }))));
                }
                let content = AssistantContent::Reasoning(Reasoning::new(text));
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                    part,
                    content: content.clone(),
                }))));
                choice.push(content);
                let _ = id;
            }
            MockStreamEvent::ReasoningDelta { id, reasoning } => {
                flush_text(&mut open_text, &mut out, &mut choice);
                let part = match &mut open_reasoning {
                    Some((part, open_id, buf)) if *open_id == id => {
                        buf.push_str(&reasoning);
                        *part
                    }
                    _ => {
                        flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                        let part = Part::new(next_part);
                        next_part += 1;
                        out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                            part,
                            kind: PartKind::Reasoning,
                            name: None,
                        }))));
                        open_reasoning = Some((part, id, reasoning.clone()));
                        part
                    }
                };
                if !reasoning.is_empty() {
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Reasoning {
                        part,
                        text: reasoning,
                    }))));
                }
            }
            MockStreamEvent::ToolCall {
                id,
                name,
                arguments,
                call_id,
            } => {
                flush_text(&mut open_text, &mut out, &mut choice);
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                let tool_name = match ToolName::new(name) {
                    Ok(n) => n,
                    Err(err) => {
                        out.push(Err(ErrorReport::new(ErrorKind::Response, err.to_string())));
                        return out;
                    }
                };
                let part = Part::new(next_part);
                next_part += 1;
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                    part,
                    kind: PartKind::ToolCall,
                    name: Some(tool_name.clone()),
                }))));
                let wire_id = call_id.unwrap_or(id);
                let call = ToolCall::from_wire(wire_id, ToolFunction::new(tool_name, arguments));
                let content = AssistantContent::ToolCall(call);
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                    part,
                    content: content.clone(),
                }))));
                choice.push(content);
            }
            MockStreamEvent::ToolCallNameDelta { id, name } => {
                flush_text(&mut open_text, &mut out, &mut choice);
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                let entry = open_calls.entry(id.clone()).or_insert_with(|| {
                    let part = Part::new(next_part);
                    next_part += 1;
                    open_call_order.push(id.clone());
                    let tool_name = ToolName::new(name.clone()).ok();
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                        part,
                        kind: PartKind::ToolCall,
                        name: tool_name,
                    }))));
                    (part, String::new(), String::new())
                });
                entry.1.push_str(&name);
            }
            MockStreamEvent::ToolCallArgumentsDelta { id, arguments } => {
                let entry = open_calls.entry(id.clone()).or_insert_with(|| {
                    let part = Part::new(next_part);
                    next_part += 1;
                    open_call_order.push(id.clone());
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Start {
                        part,
                        kind: PartKind::ToolCall,
                        name: None,
                    }))));
                    (part, String::new(), String::new())
                });
                entry.2.push_str(&arguments);
                out.push(Ok(Relayed::Item(Item::Event(StreamEvent::Arguments {
                    part: entry.0,
                    json: arguments,
                }))));
            }
            MockStreamEvent::ToolCallEnd { id } => {
                if let Some((part, name, args_str)) = open_calls.remove(&id) {
                    open_call_order.retain(|x| x != &id);
                    let tool_name = match ToolName::new(name) {
                        Ok(n) => n,
                        Err(err) => {
                            out.push(Err(ErrorReport::new(ErrorKind::Response, err.to_string())));
                            return out;
                        }
                    };
                    let arguments = if args_str.trim().is_empty() {
                        serde_json::json!({})
                    } else {
                        serde_json::from_str(&args_str).unwrap_or_else(|_| serde_json::json!({}))
                    };
                    let call = ToolCall::from_wire(id, ToolFunction::new(tool_name, arguments));
                    let content = AssistantContent::ToolCall(call);
                    out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                        part,
                        content: content.clone(),
                    }))));
                    choice.push(content);
                }
            }
            MockStreamEvent::Unknown(value) => {
                out.push(Ok(Relayed::Item(Item::Unknown(UnknownPayload::new(value)))));
            }
            MockStreamEvent::FinalResponse(finish) => {
                flush_text(&mut open_text, &mut out, &mut choice);
                flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
                for id in std::mem::take(&mut open_call_order) {
                    if let Some((part, name, args_str)) = open_calls.remove(&id)
                        && let Ok(tool_name) = ToolName::new(name)
                    {
                        let arguments = if args_str.trim().is_empty() {
                            serde_json::json!({})
                        } else {
                            serde_json::from_str(&args_str)
                                .unwrap_or_else(|_| serde_json::json!({}))
                        };
                        let call =
                            ToolCall::from_wire(id, ToolFunction::new(tool_name, arguments));
                        let content = AssistantContent::ToolCall(call);
                        out.push(Ok(Relayed::Item(Item::Event(StreamEvent::End {
                            part,
                            content: content.clone(),
                        }))));
                        choice.push(content);
                    }
                }
                final_usage = finish.usage;
                final_finish = finish.finish_reason.clone();
                origin.response_id = finish.response_id.clone();
                raw = serde_json::to_value(&finish).unwrap_or(serde_json::Value::Null);
                if final_usage != Usage::default() {
                    out.push(Ok(Relayed::Usage(final_usage)));
                }
            }
            MockStreamEvent::Error(error) => {
                out.push(Err(ErrorReport::from(error.into_completion_error())));
                return out;
            }
        }
    }

    flush_text(&mut open_text, &mut out, &mut choice);
    flush_reasoning(&mut open_reasoning, &mut out, &mut choice);
    let mut completion = CompletionResponse::new(choice, final_usage, origin, raw)
        .with_optional_finish_reason(final_finish);
    completion.provider_request_id = provider_request_id;
    out.push(Ok(Relayed::Done(Arc::new(completion))));
    out
}
