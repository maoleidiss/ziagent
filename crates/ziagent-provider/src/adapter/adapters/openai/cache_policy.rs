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

    // 只有模型名、没有断点或显式配置时，不应凭空注入缓存选项（包括撤下缓存键后）。
    let placement = chat_req
        .messages
        .iter()
        .find_map(|message| message.options.as_ref()?.cache_control.as_ref());
    if placement.is_none()
        && (!extra_explicit
            || options.prompt_cache_key().is_some()
            || options.cache_control().is_some())
    {
        return None;
    }

    Some(OpenAiPromptCachePolicy {
        ttl: options
            .cache_control()
            .or(placement)
            .map(openai_prompt_cache_ttl),
    })
}
