use super::OpenAIModel;
use super::cache_policy::{
    OpenAiPromptCachePolicy, OpenAiProtocol, openai_prompt_cache_policy, requires_explicit_cache,
};
use super::schema::{OpenAiResponseFormatPlan, response_format_plan, tool_parameters_schema};
use crate::adapter::adapters::openai::OpenAIAdapter;
use crate::adapter::adapters::support::{
    apply_openai_cache_breakpoint, deep_merge_json, get_api_key, insert_openai_prompt_cache,
    is_reasoning_detail, join_service_url,
};
use crate::adapter::{AdapterDispatcher, AdapterKind, ServiceType, WebRequestData};
use crate::chat::{
    BinarySource, ChatOptionsSet, ChatRequest, ChatRole, ContentPart, ReasoningEffort, ToolChoice,
    Usage,
};
use crate::resolver::Endpoint;
use crate::{Headers, Result};
use crate::{ModelIden, ServiceTarget};
use serde_json::{Value, json};
use tracing::error;
use tracing::warn;
use value_ext::JsonValueExt;

pub(in crate::adapter::adapters) fn openai_rejects_sampling_params(
    adapter_kind: AdapterKind,
    model_name: &str,
    reasoning_effort: Option<&ReasoningEffort>,
) -> bool {
    if !matches!(adapter_kind, AdapterKind::OpenAI | AdapterKind::OpenAIResp) {
        return false;
    }
    if model_name.contains("-chat") {
        return false;
    }
    let model = OpenAIModel::from(model_name);
    match model.family() {
        Some("o1" | "o3" | "o4") => true,
        Some("gpt") if model.version_str() == Some("5") => true,
        Some("gpt") if model.version().is_some_and(|v| v >= 5.0) => {
            reasoning_effort.is_some_and(|e| !matches!(e, ReasoningEffort::Zero))
        }
        _ => false,
    }
}

fn insert_openai_reasoning_effort(payload: &mut Value, effort: &ReasoningEffort) -> Result<()> {
    let keyword = match effort {
        ReasoningEffort::Zero => "none",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
        ReasoningEffort::Max => "max",
        ReasoningEffort::Ultra => "ultra",
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Budget(_) => return Ok(()),
    };

    payload.x_insert("reasoning_effort", keyword)?;

    Ok(())
}

fn openai_tool_choice(tool_choice: Option<&ToolChoice>) -> Option<Value> {
    match tool_choice? {
        ToolChoice::Auto => Some(json!("auto")),
        ToolChoice::None => Some(json!("none")),
        ToolChoice::Required => Some(json!("required")),
        ToolChoice::Tool { name } => Some(json!({
            "type": "function",
            "function": { "name": name }
        })),
    }
}

impl OpenAIAdapter {
    pub(in crate::adapter::adapters) fn util_get_service_url(
        _model: &ModelIden,
        service_type: ServiceType,
        default_endpoint: Endpoint,
    ) -> Result<String> {
        let suffix = match service_type {
            ServiceType::ChatStream => "chat/completions",
        };
        join_service_url(default_endpoint, suffix)
    }

    pub(in crate::adapter::adapters) fn util_to_web_request_data(
        target: ServiceTarget,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
        custom: Option<ToWebRequestDataOptions>,
    ) -> Result<WebRequestData> {
        let ServiceTarget {
            model,
            auth,
            endpoint,
        } = target;
        let (_, model_name) = model.model_name.namespace_and_name();
        let protocol = OpenAiProtocol::ChatCompletions;
        let prompt_cache_policy = openai_prompt_cache_policy(
            model.adapter_kind,
            model_name,
            &chat_req,
            &options_set,
            protocol,
        );
        let response_format_plan = response_format_plan(&options_set);

        let url = AdapterDispatcher::get_service_url(&model, service_type, endpoint)?;

        let api_key = get_api_key(auth, &model)?;
        let headers = Headers::from(("Authorization".to_string(), format!("Bearer {api_key}")));

        let stream = matches!(service_type, ServiceType::ChatStream);
        let managed_body_thinking = custom
            .as_ref()
            .is_some_and(|custom| custom.managed_body_thinking);

        let reasoning_effort: Option<ReasoningEffort> = options_set.reasoning_effort().cloned();

        let OpenAIRequestParts { messages, tools } =
            Self::into_openai_request_parts(&model, chat_req, prompt_cache_policy.as_ref())?;
        let mut payload = json!({
            "model": model_name,
            "stream": stream
        });

        if let Some(policy) = prompt_cache_policy.as_ref() {
            crate::adapter::adapters::support::insert_openai_prompt_cache_options(
                &mut payload,
                policy.ttl,
            )?;
        }

        if let Some(reasoning_effort) = reasoning_effort.as_ref() {
            if managed_body_thinking {
                let thinking_type = if matches!(reasoning_effort, ReasoningEffort::Zero) {
                    "disabled"
                } else {
                    "enabled"
                };
                payload.x_insert("thinking", json!({"type": thinking_type}))?;

                if !matches!(reasoning_effort, ReasoningEffort::Zero) {
                    insert_openai_reasoning_effort(&mut payload, reasoning_effort)?;
                }
            } else {
                insert_openai_reasoning_effort(&mut payload, reasoning_effort)?;
            }
        }

        if let Some(verbosity) = options_set.verbosity()
            && let Some(keyword) = verbosity.as_keyword()
        {
            payload.x_insert("verbosity", keyword)?;
        }

        if let Some(tools) = tools {
            payload.x_insert("/tools", tools)?;
            if let Some(parallel) = options_set.parallel_tool_calls() {
                payload.x_insert("parallel_tool_calls", parallel)?;
            }
        }
        if let Some(tool_choice) = openai_tool_choice(options_set.tool_choice()) {
            payload.x_insert("tool_choice", tool_choice)?;
        }

        payload.x_insert("messages", messages)?;

        let response_format = match response_format_plan {
            OpenAiResponseFormatPlan::None => None,
            OpenAiResponseFormatPlan::JsonMode => Some(json!({"type": "json_object"})),
            OpenAiResponseFormatPlan::JsonSchema { name, schema } => Some(json!({
                "type": "json_schema",
                "json_schema": {
                    "name": name,
                    "strict": true,
                    "schema": schema,
                }
            })),
        };

        if let Some(response_format) = response_format {
            payload["response_format"] = response_format;
        }

        if stream & options_set.capture_usage().unwrap_or(false) {
            payload.x_insert("stream_options", json!({"include_usage": true}))?;
        }

        let max_tokens_key = if model_name.starts_with("gpt-5")
            || model_name.starts_with("gpt-6")
            || model_name.starts_with("o1")
            || model_name.starts_with("o3")
            || model_name.starts_with("o4")
        {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        if let Some(max_tokens) = options_set
            .max_tokens()
            .or_else(|| custom.as_ref().and_then(|c| c.default_max_tokens))
        {
            payload.x_insert(max_tokens_key, max_tokens)?;
        }

        let sampling_rejected = openai_rejects_sampling_params(
            model.adapter_kind,
            model_name,
            reasoning_effort.as_ref(),
        );
        let mut insert_sampling = |key: &str, val: serde_json::Result<Value>| -> Result<()> {
            if sampling_rejected {
                warn!("{key} is not supported by '{model_name}' and was not sent");
                Ok(())
            } else {
                payload.x_insert(key, val?)?;
                Ok(())
            }
        };

        if let Some(temperature) = options_set.temperature() {
            insert_sampling("temperature", serde_json::to_value(temperature).map_err(Into::into))?;
        }

        if !options_set.stop_sequences().is_empty() {
            insert_sampling(
                "stop",
                serde_json::to_value(options_set.stop_sequences()).map_err(Into::into),
            )?;
        }
        if let Some(top_p) = options_set.top_p() {
            insert_sampling("top_p", serde_json::to_value(top_p).map_err(Into::into))?;
        }
        if let Some(seed) = options_set.seed() {
            let seed_key = "seed";
            payload.x_insert(seed_key, seed)?;
        }
        if let Some(service_tier) = options_set.service_tier()
            && let Some(keyword) = service_tier.as_keyword()
        {
            payload.x_insert("service_tier", keyword)?;
        }

        // Chat Completions 非原生 Responses 目标，禁止发送 prompt_cache_retention。
        insert_openai_prompt_cache(&mut payload, requires_explicit_cache(model_name), &options_set, false)?;

        if let Some(extra_body) = options_set.extra_body() {
            deep_merge_json(&mut payload, extra_body.clone())?;
        }

        Ok(WebRequestData {
            url,
            headers,
            payload,
        })
    }

    pub(super) fn into_usage(_adapter: AdapterKind, usage_value: Value) -> Usage {
        if usage_value.is_null() {
            return Usage::default();
        }

        let usage = serde_json::from_value(usage_value).map_err(|err| {
            error!("Fail to deserialize usage. Cause: {err}");
            err
        });
        let mut usage: Usage = usage.unwrap_or_default();
        usage.compact_details();

        usage
    }

    pub(super) fn into_openai_request_parts(
        model_iden: &ModelIden,
        chat_req: ChatRequest,
        cache_policy: Option<&OpenAiPromptCachePolicy>,
    ) -> Result<OpenAIRequestParts> {
        let mut messages: Vec<Value> = Vec::new();

        if let Some(system_msg) = chat_req.system {
            messages.push(json!({"role": "system", "content": system_msg}));
        }

        for msg in chat_req.messages {
            let cache_controlled = cache_policy.is_some()
                && msg
                    .options
                    .as_ref()
                    .and_then(|options| options.cache_control.as_ref())
                    .is_some();

            match msg.role {
                ChatRole::System => {
                    if let Some(content) = msg.content.into_joined_texts() {
                        if cache_policy.is_some() {
                            // 显式缓存模式下始终使用规范 text block 数组，防止滚动断点前移后字符串/数组形态翻转击穿前缀缓存。
                            let mut values = vec![json!({"type": "text", "text": content})];
                            if cache_controlled {
                                apply_openai_cache_breakpoint(
                                    &mut values,
                                    &["text", "image_url", "input_audio", "file", "refusal"],
                                )?;
                            }
                            messages.push(json!({"role": "system", "content": values}));
                        } else {
                            messages.push(json!({"role": "system", "content": content}))
                        }
                    }
                }

                ChatRole::User => {
                    if msg.content.is_text_only() && cache_policy.is_none() {
                        let content = json!(msg.content.joined_texts().unwrap_or_else(String::new));
                        messages.push(json! ({"role": "user", "content": content}));
                    } else {
                        let mut values: Vec<Value> = Vec::new();
                        for part in msg.content {
                            match part {
                                ContentPart::Text(content) => {
                                    values.push(json!({"type": "text", "text": content}))
                                }
                                ContentPart::Binary(binary) => {
                                    let is_audio = binary.is_audio();
                                    let is_image = binary.is_image();

                                    if is_audio {
                                        match &binary.source {
                                            BinarySource::Url(_url) => {
                                                warn!(
                                                    "OpenAI doesn't support audio from URL, need to handle it gracefully"
                                                );
                                            }
                                            BinarySource::Base64(content) => {
                                                let mut format = binary
                                                    .content_type
                                                    .split('/')
                                                    .next_back()
                                                    .unwrap_or("");
                                                if format == "mpeg" {
                                                    format = "mp3";
                                                }
                                                values.push(json!({
                                                    "type": "input_audio",
                                                    "input_audio": {
                                                        "data": content,
                                                        "format": format
                                                    }
                                                }));
                                            }
                                        }
                                    } else if is_image {
                                        let image_url = binary.into_url();
                                        values.push(json!({"type": "image_url", "image_url": {"url": image_url}}));
                                    } else if binary.is_video() {
                                        let video_url = binary.into_url();
                                        values.push(json!({"type": "video_url", "video_url": {"url": video_url}}));
                                    } else if matches!(&binary.source, BinarySource::Url(_)) {
                                        warn!(
                                            "OpenAI doesn't support file from URL, need to handle it gracefully"
                                        );
                                    } else {
                                        let filename = binary.name.clone();
                                        let file_base64_url = binary.into_url();
                                        values.push(json!({"type": "file", "file": {
                                            "filename": filename,
                                            "file_data": file_base64_url
                                        }}))
                                    }
                                }

                                ContentPart::ToolCall(_) => (),
                                ContentPart::ToolResponse(_) => (),
                                ContentPart::ThoughtSignature(_) => (),
                                ContentPart::ReasoningContent(_) => (),
                                ContentPart::Custom(_) => {}
                            }
                        }
                        if cache_controlled {
                            apply_chat_cache_breakpoint(model_iden, &mut values, "message")?;
                        }
                        messages.push(json! ({"role": "user", "content": values}));
                    }
                }

                ChatRole::Assistant => {
                    let mut texts: Vec<String> = Vec::new();
                    let mut tool_calls: Vec<Value> = Vec::new();
                    let mut reasoning_parts: Vec<String> = Vec::new();
                    let mut reasoning_details: Vec<Value> = Vec::new();
                    for part in msg.content {
                        match part {
                            ContentPart::Text(text) => texts.push(text),
                            ContentPart::ToolCall(tool_call) => tool_calls.push(json!({
                                "type": "function",
                                "id": tool_call.call_id,
                                "function": {
                                    "name": tool_call.fn_name,
                                    "arguments": tool_call.fn_arguments.to_string(),
                                }
                            })),
                            ContentPart::ReasoningContent(reasoning) => {
                                reasoning_parts.push(reasoning)
                            }

                            ContentPart::Binary(_) => (),
                            ContentPart::ToolResponse(_) => (),
                            ContentPart::ThoughtSignature(_) => {}
                            ContentPart::Custom(custom) if is_reasoning_detail(&custom) => {
                                if custom
                                    .adapter_kind()
                                    .is_none_or(|kind| kind == model_iden.adapter_kind)
                                {
                                    reasoning_details.push(custom.data)
                                }
                            }
                            ContentPart::Custom(_) => {}
                        }
                    }
                    // 显式缓存模式下始终用规范数组形态，断点滚离后也不能翻回字符串，
                    // 否则同一助手消息的 JSON 字节前后不一致会击穿前缀缓存。
                    let mut message = if cache_policy.is_some() && !texts.is_empty() {
                        let mut values = texts
                            .into_iter()
                            .map(|text| json!({"type": "text", "text": text}))
                            .collect::<Vec<Value>>();
                        if cache_controlled {
                            apply_chat_cache_breakpoint(model_iden, &mut values, "message")?;
                        }
                        json!({"role": "assistant", "content": values})
                    } else if texts.is_empty() && !tool_calls.is_empty() {
                        json!({"role": "assistant"})
                    } else {
                        let content = texts.join("\n\n");
                        json!({"role": "assistant", "content": content})
                    };
                    if !tool_calls.is_empty() {
                        message.x_insert("tool_calls", tool_calls)?;
                    }
                    if !reasoning_parts.is_empty() {
                        message.x_insert("reasoning_content", reasoning_parts.join("\n"))?;
                    }
                    if !reasoning_details.is_empty() {
                        message.x_insert("reasoning_details", reasoning_details)?;
                    }
                    messages.push(message);
                }

                ChatRole::Tool => {
                    let responses: Vec<_> = msg
                        .content
                        .into_iter()
                        .filter_map(|part| match part {
                            ContentPart::ToolResponse(tr) => Some(tr),
                            _ => None,
                        })
                        .collect();
                    let last_idx = responses.len().saturating_sub(1);
                    for (idx, tool_response) in responses.into_iter().enumerate() {
                        if cache_policy.is_some() {
                            let mut values =
                                vec![json!({"type": "text", "text": tool_response.content})];
                            if cache_controlled && idx == last_idx {
                                apply_openai_cache_breakpoint(
                                    &mut values,
                                    &["text", "image_url", "input_audio", "file", "refusal"],
                                )?;
                            }
                            messages.push(json!({
                                "role": "tool",
                                "content": values,
                                "tool_call_id": tool_response.call_id,
                            }));
                        } else {
                            messages.push(json!({
                                "role": "tool",
                                "content": tool_response.content,
                                "tool_call_id": tool_response.call_id,
                            }));
                        }
                    }
                }
            }
        }

        let tools = chat_req.tools.map(|tools| {
            tools
                .into_iter()
                .map(|tool| {
                    let strict = tool.strict.unwrap_or(false);
                    let parameters = tool_parameters_schema(tool.schema, strict);

                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": parameters,
                            "strict": strict,
                        }
                    })
                })
                .collect::<Vec<Value>>()
        });

        Ok(OpenAIRequestParts { messages, tools })
    }
}

#[derive(Default)]
pub struct ToWebRequestDataOptions {
    pub default_max_tokens: Option<u32>,
    pub managed_body_thinking: bool,
}

pub(super) struct OpenAIRequestParts {
    pub(super) messages: Vec<Value>,
    pub(super) tools: Option<Vec<Value>>,
}

fn apply_chat_cache_breakpoint(
    _model_iden: &ModelIden,
    content: &mut [Value],
    _scope: &'static str,
) -> Result<()> {
    apply_openai_cache_breakpoint(
        content,
        &["text", "image_url", "input_audio", "file", "refusal"],
    )
}

pub(super) fn split_content_chunks(chunks: &[Value]) -> (Option<String>, Option<String>) {
    let mut text = String::new();
    let mut reasoning = String::new();
    for chunk in chunks {
        match chunk.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = chunk.get("text").and_then(Value::as_str) {
                    text.push_str(t);
                }
            }
            Some("thinking") => match chunk.get("thinking") {
                Some(Value::Array(inner)) => {
                    for part in inner {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            reasoning.push_str(t);
                        }
                    }
                }
                Some(Value::String(t)) => reasoning.push_str(t),
                _ => {}
            },
            _ => {}
        }
    }
    let non_empty = |s: String| (!s.is_empty()).then_some(s);
    (non_empty(text), non_empty(reasoning))
}
