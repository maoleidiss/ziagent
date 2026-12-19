use crate::chat::{ChatOptionsSet, ChatRequest, ChatStreamResponse};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{Headers, ModelIden};
use crate::{Result, ServiceTarget};
use serde_json::Value;

pub trait Adapter {
    const DEFAULT_API_KEY_ENV_NAME: Option<&'static str>;

    fn get_service_url(
        model_iden: &ModelIden,
        service_type: ServiceType,
        endpoint: Endpoint,
    ) -> Result<String>;

    fn to_web_request_data(
        service_target: ServiceTarget,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<WebRequestData>;

    fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse>;
}

#[derive(Debug, Clone, Copy)]
pub enum ServiceType {
    ChatStream,
}

#[derive(Debug, Clone)]
pub struct WebRequestData {
    pub url: String,
    pub headers: Headers,
    pub payload: Value,
}
