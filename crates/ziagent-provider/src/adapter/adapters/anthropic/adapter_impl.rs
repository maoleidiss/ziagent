use super::AnthropicStreamHandler;
use crate::ModelIden;
use crate::adapter::adapters::support::to_chat_stream_from_sse;
use crate::adapter::{Adapter, ServiceType, WebRequestData};
use crate::chat::{ChatOptionsSet, ChatRequest, ChatStreamResponse};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{Result, ServiceTarget};

pub struct AnthropicAdapter;

impl AnthropicAdapter {
    pub const API_KEY_DEFAULT_ENV_NAME: &str = "ANTHROPIC_API_KEY";
}

impl Adapter for AnthropicAdapter {
    const DEFAULT_API_KEY_ENV_NAME: Option<&'static str> = Some(Self::API_KEY_DEFAULT_ENV_NAME);

    fn get_service_url(
        _model: &ModelIden,
        service_type: ServiceType,
        endpoint: Endpoint,
    ) -> Result<String> {
        let base_url = endpoint.base_url();
        let url = match service_type {
            ServiceType::ChatStream => format!("{base_url}messages"),
        };

        Ok(url)
    }

    fn to_web_request_data(
        target: ServiceTarget,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<WebRequestData> {
        let ServiceTarget {
            endpoint,
            auth,
            model,
        } = target;
        Self::build_web_request_data(endpoint, auth, model, service_type, chat_req, options_set)
    }

    fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse> {
        to_chat_stream_from_sse::<AnthropicStreamHandler>(model_iden, reqwest_builder, options_set)
    }
}
