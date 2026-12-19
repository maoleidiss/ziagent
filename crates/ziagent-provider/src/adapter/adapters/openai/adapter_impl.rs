use super::OpenAIStreamHandler;
use crate::adapter::adapters::support::to_chat_stream_from_sse;
use crate::adapter::{Adapter, ServiceType, WebRequestData};
use crate::chat::{ChatOptionsSet, ChatRequest, ChatStreamResponse};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{ModelIden, Result, ServiceTarget};

pub struct OpenAIAdapter;

impl OpenAIAdapter {
    pub const API_KEY_DEFAULT_ENV_NAME: &str = "OPENAI_API_KEY";
}

impl Adapter for OpenAIAdapter {
    const DEFAULT_API_KEY_ENV_NAME: Option<&'static str> = Some(Self::API_KEY_DEFAULT_ENV_NAME);

    fn get_service_url(
        model: &ModelIden,
        service_type: ServiceType,
        endpoint: Endpoint,
    ) -> Result<String> {
        Self::util_get_service_url(model, service_type, endpoint)
    }

    fn to_web_request_data(
        target: ServiceTarget,
        service_type: ServiceType,
        chat_req: ChatRequest,
        chat_options: ChatOptionsSet<'_, '_>,
    ) -> Result<WebRequestData> {
        OpenAIAdapter::util_to_web_request_data(target, service_type, chat_req, chat_options, None)
    }

    fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_sets: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse> {
        to_chat_stream_from_sse::<OpenAIStreamHandler>(model_iden, reqwest_builder, options_sets)
    }
}
