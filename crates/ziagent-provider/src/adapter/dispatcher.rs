use crate::ModelIden;
use crate::adapter::adapters::{AnthropicAdapter, GeminiAdapter, OpenAIAdapter, OpenAIRespAdapter};
use crate::adapter::{Adapter, AdapterKind, ServiceType, WebRequestData};
use crate::chat::{ChatOptionsSet, ChatRequest, ChatStreamResponse};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{Result, ServiceTarget};

macro_rules! dispatch_adapter {
    ($kind:expr, $body:expr) => {
        match $kind {
            AdapterKind::OpenAI => {
                type A = OpenAIAdapter;
                $body
            }
            AdapterKind::OpenAIResp => {
                type A = OpenAIRespAdapter;
                $body
            }
            AdapterKind::Gemini => {
                type A = GeminiAdapter;
                $body
            }
            AdapterKind::Anthropic => {
                type A = AnthropicAdapter;
                $body
            }
        }
    };
}

pub struct AdapterDispatcher;

impl AdapterDispatcher {
    pub fn get_service_url(
        model: &ModelIden,
        service_type: ServiceType,
        endpoint: Endpoint,
    ) -> Result<String> {
        dispatch_adapter!(
            model.adapter_kind,
            A::get_service_url(model, service_type, endpoint)
        )
    }

    pub fn to_web_request_data(
        target: ServiceTarget,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<WebRequestData> {
        let adapter_kind = target.model.adapter_kind;
        dispatch_adapter!(
            adapter_kind,
            A::to_web_request_data(target, service_type, chat_req, options_set)
        )
    }

    pub fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse> {
        let adapter_kind = model_iden.adapter_kind;
        dispatch_adapter!(
            adapter_kind,
            A::to_chat_stream(model_iden, reqwest_builder, options_set)
        )
    }
}
