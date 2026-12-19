use super::OpenAIModel;
use crate::adapter::AdapterKind;
use crate::chat::{CacheControl, ChatOptionsSet, ChatRequest};
use crate::resolver::Endpoint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenAiProtocol {
    ChatCompletions,
    Responses,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpenAiPromptCachePolicy {
    pub(crate) ttl: Option<&'static str>,
    pub(crate) controlled_message_count: usize,
}

pub(crate) fn requires_explicit_cache(model_name: &str) -> bool {
    OpenAIModel::from(model_name).requires_explicit_cache()
}

pub(crate) fn openai_prompt_cache_ttl(_cache_control: &CacheControl) -> &'static str {
    "30m"
}

pub(crate) fn supports_openai_responses_prompt_cache_options(_endpoint: &Endpoint) -> bool {
    true
}

/// `prompt_cache_retention` 只对原生 OpenAI Responses 目标有效。portable
/// 网关（如 opencode Go 转发到 DeepSeek）会直接 400 拒绝该字段
/// （`requires a native Responses target`），故只发往官方端点；其它端点
/// 省略该字段是安全的——官方默认保留时长不变，24h 延伸保留仅在原生目标生效。
pub(crate) fn supports_openai_prompt_cache_retention(endpoint: &Endpoint) -> bool {
    reqwest::Url::parse(endpoint.base_url())
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| host.eq_ignore_ascii_case("api.openai.com"))
}

pub(crate) fn openai_prompt_cache_policy(
    adapter_kind: AdapterKind,
    model_name: &str,
    chat_req: &ChatRequest,
    options: &ChatOptionsSet<'_, '_>,
    _protocol: OpenAiProtocol,
) -> Option<OpenAiPromptCachePolicy> {
    let extra_explicit = options
        .extra_body()
        .and_then(|v| v.pointer("/prompt_cache_options/mode"))
        .and_then(|v| v.as_str())
        == Some("explicit");
    if !matches!(adapter_kind, AdapterKind::OpenAI | AdapterKind::OpenAIResp)
        || (!requires_explicit_cache(model_name) && !extra_explicit)
    {
        return None;
    }

    let controlled_message_count = chat_req
        .messages
        .iter()
        .filter(|message| {
            message
                .options
                .as_ref()
                .and_then(|options| options.cache_control.as_ref())
                .is_some()
        })
        .count();

    let has_explicit_placement = controlled_message_count > 0;
    let has_general_cache_intent =
        options.prompt_cache_key().is_some() || options.cache_control().is_some();

    if !has_explicit_placement && has_general_cache_intent {
        return None;
    }

    let has_cache_control = has_explicit_placement || options.cache_control().is_some();
    let ttl = has_cache_control.then(|| openai_prompt_cache_ttl_from_request(chat_req, options));

    Some(OpenAiPromptCachePolicy {
        ttl,
        controlled_message_count,
    })
}

fn openai_prompt_cache_ttl_from_request(
    chat_req: &ChatRequest,
    options: &ChatOptionsSet<'_, '_>,
) -> &'static str {
    if let Some(cache_control) = options.cache_control() {
        return openai_prompt_cache_ttl(cache_control);
    }

    if let Some(cache_control) = chat_req.messages.iter().find_map(|message| {
        message
            .options
            .as_ref()
            .and_then(|options| options.cache_control.as_ref())
    }) {
        return openai_prompt_cache_ttl(cache_control);
    }

    "30m"
}
