use super::AnthropicAdapter;
use super::ant_model::{AnthropicMaxTokens, AnthropicModel, AnthropicModelCapabilities};
use crate::Result;
use crate::adapter::adapters::anthropic::ant_reasoning::insert_anthropic_reasoning;
use crate::adapter::adapters::support::{get_api_key, is_reasoning_detail};
use crate::adapter::{Adapter, ServiceType, WebRequestData};
use crate::chat::{
    Binary, BinarySource, CacheControl, CacheCreationDetails, ChatOptionsSet, ChatRequest,
    ChatResponseFormat, ChatRole, CompletionTokensDetails, ContentPart, JsonSchemaDialect,
    PromptTokensDetails, Tool, ToolChoice, ToolConfig, ToolName, Usage, sanitize_json_schema,
};
use crate::resolver::{AuthData, Endpoint};
use crate::{Headers, ModelIden};
use serde_json::{Map, Value, json};
use tracing::warn;
use value_ext::JsonValueExt;

const ANTHROPIC_VERSION: &str = "2023-06-01";

pub(in crate::adapter::adapters) const MAX_TOKENS_64K: u32 = 64000; // claude-opus-4-5 claude-sonnet... (4 and above), claude-haiku..., claude-3-7-sonnet,
pub(in crate::adapter::adapters) const MAX_TOKENS_128K: u32 = 128000; // claude-opus-4-8 fable mythos
pub(in crate::adapter::adapters) const MAX_TOKENS_32K: u32 = 32000; // claude-opus-4
pub(in crate::adapter::adapters) const MAX_TOKENS_8K: u32 = 8192; // claude-3-5-sonnet, claude-3-5-haiku
pub(in crate::adapter::adapters) const MAX_TOKENS_4K: u32 = 4096; // claude-3-opus, claude-3-haiku

impl AnthropicAdapter {
    pub(in crate::adapter::adapters) fn resolve_max_tokens_for_capabilities(
        capabilities: &AnthropicModelCapabilities,
        options_set: &ChatOptionsSet,
    ) -> u32 {
        options_set.max_tokens().unwrap_or({
            match capabilities.max_tokens {
                AnthropicMaxTokens::Tokens128K => MAX_TOKENS_128K,
                AnthropicMaxTokens::Tokens64K => MAX_TOKENS_64K,
                AnthropicMaxTokens::Tokens32K => MAX_TOKENS_32K,
                AnthropicMaxTokens::Tokens8K => MAX_TOKENS_8K,
                AnthropicMaxTokens::Tokens4K => MAX_TOKENS_4K,
            }
        })
    }

    pub(super) fn merge_anthropic_usage(captured: &mut Option<Usage>, mut usage_value: Value) {
        let input_tokens = usage_value.x_take::<i32>("input_tokens").ok();
        let output_tokens = usage_value.x_take::<i32>("output_tokens").ok();
        let thinking_tokens = usage_value
            .get("output_tokens_details")
            .and_then(|details| details.get("thinking_tokens"))
            .and_then(Value::as_i64)
            .map(|tokens| tokens as i32)
            .filter(|&tokens| tokens > 0);
        let cache_creation: i32 = usage_value
            .x_get("cache_creation_input_tokens")
            .unwrap_or(0);
        let cache_read: i32 = usage_value.x_get("cache_read_input_tokens").unwrap_or(0);
        let cache_creation_details = usage_value
            .get("cache_creation")
            .and_then(parse_cache_creation_details);
        let has_cache = cache_creation > 0 || cache_read > 0 || cache_creation_details.is_some();

        if input_tokens.is_none()
            && output_tokens.is_none()
            && thinking_tokens.is_none()
            && !has_cache
        {
            return;
        }

        let usage = captured.get_or_insert_with(Usage::default);
        if let Some(input_tokens) = input_tokens {
            usage.prompt_tokens = Some(input_tokens + cache_creation + cache_read);
        }
        if let Some(output_tokens) = output_tokens {
            usage.completion_tokens = Some(output_tokens);
        }
        if let Some(reasoning_tokens) = thinking_tokens {
            usage.completion_tokens_details = Some(CompletionTokensDetails {
                accepted_prediction_tokens: None,
                rejected_prediction_tokens: None,
                reasoning_tokens: Some(reasoning_tokens),
                audio_tokens: None,
            });
        }
        if has_cache {
            let cache_creation_details = cache_creation_details.or_else(|| {
                usage
                    .prompt_tokens_details
                    .as_ref()
                    .and_then(|details| details.cache_creation_details.clone())
            });
            usage.prompt_tokens_details = Some(PromptTokensDetails {
                cache_creation_tokens: Some(cache_creation),
                cache_creation_details,
                cached_tokens: Some(cache_read),
                audio_tokens: None,
            });
        }
    }

    pub(in crate::adapter::adapters) fn into_anthropic_request_parts(
        mut chat_req: ChatRequest,
        request_cache_control: Option<CacheControl>,
    ) -> Result<AnthropicRequestParts> {
        let mut messages: Vec<Value> = Vec::new();
        let mut systems: Vec<(String, Option<CacheControl>)> = Vec::new();

        let mut seen_5m_cache = false;

        if let Some(system) = chat_req.system {
            systems.push((system, None));
        }

        let mut has_msg_cache = false;

        for msg in chat_req.messages {
            let cache_control = msg.options.and_then(|o| o.cache_control);
            if cache_control.is_some() {
                has_msg_cache = true;
            }

            if let Some(ref cc) = cache_control {
                match cc {
                    CacheControl::Memory | CacheControl::Ephemeral | CacheControl::Ephemeral5m => {
                        seen_5m_cache = true;
                    }
                    CacheControl::Ephemeral1h | CacheControl::Ephemeral24h => {
                        if seen_5m_cache {
                            warn!(
                                "Anthropic cache TTL ordering violation: a longer-TTL entry (Ephemeral1h/Ephemeral24h) appears after Ephemeral/Ephemeral5m. \
								Longer-TTL cache entries must appear before shorter (5-minute) entries. \
								See: https://docs.anthropic.com/en/docs/build-with-claude/prompt-caching#mixing-different-ttls"
                            );
                        }
                    }
                }
            }

            match msg.role {
                ChatRole::System => {
                    if let Some(system_text) = msg.content.joined_texts() {
                        systems.push((system_text, cache_control));
                    }
                }

                ChatRole::User => {
                    if msg.content.is_text_only() {
                        let text = msg.content.joined_texts().unwrap_or_else(String::new);
                        let content = apply_cache_control_to_text(cache_control.as_ref(), text);
                        push_anthropic_user_content(&mut messages, content);
                    } else {
                        let mut values: Vec<Value> = Vec::new();
                        for part in msg.content {
                            match part {
                                ContentPart::Text(text) => {
                                    values.push(json!({"type": "text", "text": text}));
                                }
                                ContentPart::Binary(binary) => {
                                    let is_image = binary.is_image();
                                    let Binary {
                                        content_type,
                                        source,
                                        ..
                                    } = binary;

                                    if is_image {
                                        match &source {
                                            BinarySource::Url(_) => {
                                                warn!(
                                                    "Anthropic doesn't support images from URL, need to handle it gracefully"
                                                );
                                            }
                                            BinarySource::Base64(content) => {
                                                values.push(json!({
                                                    "type": "image",
                                                    "source": {
                                                        "type": "base64",
                                                        "media_type": content_type,
                                                        "data": content,
                                                    }
                                                }));
                                            }
                                        }
                                    } else {
                                        match &source {
                                            BinarySource::Url(url) => {
                                                values.push(json!({
                                                    "type": "document",
                                                    "source": {
                                                        "type": "url",
                                                        "url": url,
                                                    }
                                                }));
                                            }
                                            BinarySource::Base64(b64) => {
                                                values.push(json!({
                                                    "type": "document",
                                                    "source": {
                                                        "type": "base64",
                                                        "media_type": content_type,
                                                        "data": b64,
                                                    }
                                                }));
                                            }
                                        }
                                    }
                                }
                                ContentPart::ToolCall(_tc) => {}
                                ContentPart::ToolResponse(tool_response) => {
                                    values.push(json!({
                                        "type": "tool_result",
                                        "content": tool_response.content,
                                        "tool_use_id": tool_response.call_id,
                                    }));
                                }
                                ContentPart::ThoughtSignature(_) => {}
                                ContentPart::ReasoningContent(_) => {}
                                ContentPart::Custom(custom_part) => values.push(custom_part.data),
                            }
                        }
                        let values = apply_cache_control_to_parts(cache_control.as_ref(), values);
                        push_anthropic_user_blocks(&mut messages, values);
                    }
                }

                ChatRole::Assistant => {
                    let mut values: Vec<Value> = Vec::new();
                    let mut thought_signatures: Vec<String> = Vec::new();
                    let mut reasoning_contents: Vec<String> = Vec::new();
                    let mut thinking_blocks: Vec<Option<Value>> = Vec::new();
                    let mut other_parts: Vec<ContentPart> = Vec::new();

                    for part in msg.content {
                        match part {
                            ContentPart::ThoughtSignature(signature) => {
                                thought_signatures.push(signature);
                                thinking_blocks.push(None);
                            }
                            ContentPart::ReasoningContent(reasoning) => {
                                reasoning_contents.push(reasoning)
                            }
                            ContentPart::Custom(custom_part)
                                if is_thinking_block(&custom_part.data) =>
                            {
                                thinking_blocks.push(Some(custom_part.data));
                            }
                            other => other_parts.push(other),
                        }
                    }

                    if thought_signatures.is_empty()
                        && let Some(mirrored) = other_parts.iter().find_map(|part| match part {
                            ContentPart::ToolCall(tool_call) => {
                                tool_call.thought_signatures.clone()
                            }
                            _ => None,
                        })
                    {
                        thinking_blocks = std::iter::repeat_n(None, mirrored.len())
                            .chain(thinking_blocks)
                            .collect();
                        thought_signatures = mirrored;
                    }

                    if reasoning_contents.len() == thought_signatures.len() {
                        let mut signed = reasoning_contents
                            .into_iter()
                            .zip(thought_signatures)
                            .map(|(thinking, signature)| {
                                json!({
                                    "type": "thinking",
                                    "thinking": thinking,
                                    "signature": signature,
                                })
                            });
                        for block in thinking_blocks {
                            values.extend(block.or_else(|| signed.next()));
                        }
                    } else if !reasoning_contents.is_empty() || !thought_signatures.is_empty() {
                        tracing::warn!(
                            reasoning_count = reasoning_contents.len(),
                            signature_count = thought_signatures.len(),
                            "anthropic - assistant message has unpaired reasoning content and thought signatures; \
							 omitting thinking blocks from this message"
                        );
                        values.extend(thinking_blocks.into_iter().flatten());
                    }

                    for part in other_parts {
                        match part {
                            ContentPart::Text(text) => {
                                values.push(json!({"type": "text", "text": text}));
                            }
                            ContentPart::ToolCall(tool_call) => {
                                let input = if tool_call.fn_arguments.is_null() {
                                    Value::Object(Map::new())
                                } else {
                                    tool_call.fn_arguments
                                };
                                values.push(json!({
                                    "type": "tool_use",
                                    "id": tool_call.call_id,
                                    "name": tool_call.fn_name,
                                    "input": input,
                                }));
                            }
                            ContentPart::Binary(_) => {}
                            ContentPart::ToolResponse(_) => {}
                            ContentPart::ThoughtSignature(_) | ContentPart::ReasoningContent(_) => {
                            }
                            ContentPart::Custom(custom_part)
                                if is_reasoning_detail(&custom_part) => {}
                            ContentPart::Custom(custom_part) => values.push(custom_part.data),
                        }
                    }

                    let values = apply_cache_control_to_parts(cache_control.as_ref(), values);
                    messages.push(json!({"role": "assistant", "content": values}));
                }

                ChatRole::Tool => {
                    let mut values: Vec<Value> = Vec::new();
                    let mut text_values: Vec<Value> = Vec::new();
                    for part in msg.content {
                        match part {
                            ContentPart::ToolResponse(tool_response) => {
                                values.push(json!({
                                    "type": "tool_result",
                                    "content": tool_response.content,
                                    "tool_use_id": tool_response.call_id,
                                }));
                            }
                            ContentPart::Text(text) => {
                                text_values.push(json!({"type": "text", "text": text}))
                            }
                            ContentPart::Custom(custom_part) => values.push(custom_part.data),
                            _ => {}
                        }
                    }
                    values.extend(text_values);
                    if !values.is_empty() {
                        let values = apply_cache_control_to_parts(cache_control.as_ref(), values);
                        push_anthropic_user_blocks(&mut messages, values);
                    }
                }
            }
        }

        if let Some(req_cc) = request_cache_control {
            let has_tool_cache = chat_req
                .tools
                .as_ref()
                .map(|tools| tools.iter().any(|t| t.cache_control.is_some()))
                .unwrap_or(false);

            if !has_msg_cache && !has_tool_cache {
                if let Some(last_system) = systems.last_mut() {
                    last_system.1 = Some(req_cc);
                } else if let Some(last_tool) =
                    chat_req.tools.as_mut().and_then(|tools| tools.last_mut())
                {
                    last_tool.cache_control = Some(req_cc);
                }
            }
        }

        let system = if !systems.is_empty() {
            // 始终使用规范块数组序列化 system，避免 cache_control 增减时字符串与数组形态翻转击穿前缀缓存。
            let parts: Vec<Value> = systems
                .iter()
                .map(|(content, cc)| {
                    if let Some(cc) = cc {
                        json!({"type": "text", "text": content, "cache_control": cache_control_to_json(cc)})
                    } else {
                        json!({"type": "text", "text": content})
                    }
                })
                .collect();
            Some(json!(parts))
        } else {
            None
        };

        let tools: Option<Vec<Value>> = chat_req
            .tools
            .map(|tools| {
                tools
                    .into_iter()
                    .map(Self::tool_to_anthropic_tool)
                    .collect::<Result<Vec<Value>>>()
            })
            .transpose()?;

        Ok(AnthropicRequestParts {
            system,
            messages,
            tools,
        })
    }

    pub(in crate::adapter::adapters) fn build_web_request_data(
        endpoint: Endpoint,
        auth: AuthData,
        model: ModelIden,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<WebRequestData> {
        let api_key = get_api_key(auth, &model)?;

        let url = Self::get_service_url(&model, service_type, endpoint)?;

        let headers = Headers::from(vec![
            ("x-api-key".to_string(), api_key),
            (
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            ),
        ]);

        let payload =
            Self::build_anthropic_request_payload(&model, service_type, chat_req, options_set)?;

        Ok(WebRequestData {
            url,
            headers,
            payload,
        })
    }

    pub(in crate::adapter::adapters) fn build_anthropic_request_payload(
        model: &ModelIden,
        service_type: ServiceType,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<Value> {
        let response_schema = options_set
            .response_format()
            .and_then(|format| match format {
                ChatResponseFormat::JsonSpec(spec) => Some(sanitize_json_schema(
                    &spec.schema,
                    JsonSchemaDialect::AnthropicStructured,
                )),
                ChatResponseFormat::JsonMode => None,
            });

        let AnthropicRequestParts {
            system,
            messages,
            tools,
        } = Self::into_anthropic_request_parts(chat_req, options_set.cache_control().cloned())?;

        let (_, raw_model_name) = model.model_name.namespace_and_name();

        let (model_name, computed_reasoning_effort) =
            (raw_model_name, options_set.reasoning_effort().cloned());
        let anthropic_model = AnthropicModel::parse(model_name);
        let capabilities = anthropic_model.capabilities();

        let stream = matches!(service_type, ServiceType::ChatStream);
        let mut payload = json!({
            "model": anthropic_model.normalized_name.to_string(),
            "stream": stream
        });

        if let Some(system) = system {
            payload.x_insert("system", system)?;
        }

        if let Some(tools) = tools {
            payload.x_insert("/tools", tools)?;
        }
        if let Some(tool_choice) = anthropic_tool_choice(options_set.tool_choice()) {
            payload.x_insert("tool_choice", tool_choice)?;
        }

        payload.x_insert("messages", messages)?;

        let mut output_config: Map<String, Value> = Map::new();

        if let Some(computed_reasoning_effort) = computed_reasoning_effort {
            let capture_reasoning_content =
                options_set.capture_reasoning_content().unwrap_or_default();
            insert_anthropic_reasoning(
                &mut payload,
                &mut output_config,
                &capabilities,
                &computed_reasoning_effort,
                capture_reasoning_content,
            )?;
        }

        if let Some(schema) = response_schema {
            output_config.insert(
                "format".to_string(),
                json!({
                    "type": "json_schema",
                    "schema": schema,
                }),
            );
        }

        if !output_config.is_empty() {
            payload.x_insert("output_config", Value::Object(output_config))?;
        }

        if let Some(temperature) = options_set.temperature() {
            if capabilities.supports_sampling_params {
                payload.x_insert("temperature", temperature)?;
            } else {
                tracing::warn!("temperature is not supported by '{model_name}' and was not sent");
            }
        }

        if !options_set.stop_sequences().is_empty() {
            payload.x_insert("stop_sequences", options_set.stop_sequences())?;
        }

        let max_tokens = Self::resolve_max_tokens_for_capabilities(&capabilities, &options_set);
        payload.x_insert("max_tokens", max_tokens)?; // required for Anthropic

        if let Some(top_p) = options_set.top_p() {
            if capabilities.supports_sampling_params {
                payload.x_insert("top_p", top_p)?;
            } else {
                tracing::warn!("top_p is not supported by '{model_name}' and was not sent");
            }
        }

        if let Some(extra_body) = options_set.extra_body() {
            crate::adapter::adapters::support::deep_merge_json(&mut payload, extra_body.clone())?;
        }

        Ok(payload)
    }

    fn tool_to_anthropic_tool(tool: Tool) -> Result<Value> {
        let Tool {
            name,
            description,
            schema,
            config,
            cache_control,
            eager_input_streaming,
            strict,
            ..
        } = tool;

        let name = match name {
            ToolName::WebSearch => "web_search".to_string(),
            ToolName::Custom(name) => name,
        };

        let mut tool_value = json!({"name": name});

        #[allow(clippy::single_match)] // will have more
        match name.as_str() {
            "web_search" => {
                tool_value.x_insert("type", "web_search_20250305")?;
            }
            _ => (),
        }

        if tool_value.get("type").is_some() {
            if let Some(config) = config {
                match config {
                    ToolConfig::WebSearch(config) => {
                        if let Some(max_uses) = config.max_uses {
                            let _ = tool_value.x_insert("max_uses", max_uses);
                        }
                        if let Some(allowed_domains) = config.allowed_domains {
                            let _ = tool_value.x_insert("allowed_domains", allowed_domains);
                        }
                        if let Some(blocked_domains) = config.blocked_domains {
                            let _ = tool_value.x_insert("blocked_domains", blocked_domains);
                        }
                    }
                    ToolConfig::Custom(config) => {
                        tool_value.x_merge(config)?;
                    }
                }
            }
        } else {
            let schema = if strict == Some(true) {
                schema.map(|schema| {
                    sanitize_json_schema(&schema, JsonSchemaDialect::AnthropicStructured)
                })
            } else {
                schema
            };
            tool_value.x_insert("input_schema", schema)?;
            if let Some(strict) = strict {
                tool_value.x_insert("strict", strict)?;
            }
            if let Some(description) = description {
                let _ = tool_value.x_insert("description", description);
            }
            if eager_input_streaming == Some(true) {
                let _ = tool_value.x_insert("eager_input_streaming", true);
            }
        }

        if let Some(cc) = cache_control {
            let _ = tool_value.x_insert("cache_control", cache_control_to_json(&cc));
        }

        Ok(tool_value)
    }
}

pub(in crate::adapter) struct AnthropicRequestParts {
    pub system: Option<Value>,
    pub messages: Vec<Value>,
    pub tools: Option<Vec<Value>>,
}

pub(super) fn cache_control_to_json(cache_control: &CacheControl) -> Value {
    match cache_control {
        CacheControl::Ephemeral => {
            json!({"type": "ephemeral"})
        }
        CacheControl::Memory => {
            json!({"type": "ephemeral"})
        }
        CacheControl::Ephemeral5m => {
            json!({"type": "ephemeral", "ttl": "5m"})
        }
        CacheControl::Ephemeral1h => {
            json!({"type": "ephemeral", "ttl": "1h"})
        }
        CacheControl::Ephemeral24h => {
            json!({"type": "ephemeral", "ttl": "1h"})
        }
    }
}

pub(super) fn parse_cache_creation_details(cache_creation: &Value) -> Option<CacheCreationDetails> {
    let ephemeral_5m_tokens = cache_creation
        .get("ephemeral_5m_input_tokens")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let ephemeral_1h_tokens = cache_creation
        .get("ephemeral_1h_input_tokens")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);

    if ephemeral_5m_tokens.is_some() || ephemeral_1h_tokens.is_some() {
        Some(CacheCreationDetails {
            ephemeral_5m_tokens,
            ephemeral_1h_tokens,
        })
    } else {
        None
    }
}

fn apply_cache_control_to_text(cache_control: Option<&CacheControl>, content: String) -> Value {
    // 始终使用规范 text block 数组，确保滚动 cache_control 前移后历史消息 JSON 字节结构 100% 不变。
    let value = if let Some(cc) = cache_control {
        json!({"type": "text", "text": content, "cache_control": cache_control_to_json(cc)})
    } else {
        json!({"type": "text", "text": content})
    };
    json!(vec![value])
}

pub(super) fn apply_cache_control_to_parts(
    cache_control: Option<&CacheControl>,
    parts: Vec<Value>,
) -> Vec<Value> {
    let mut parts = parts;
    if let Some(cc) = cache_control
        && !parts.is_empty()
        && let Some(last_value) = parts.last_mut()
    {
        let _ = last_value.x_insert("cache_control", cache_control_to_json(cc));
    }
    parts
}

fn anthropic_tool_choice(tool_choice: Option<&ToolChoice>) -> Option<Value> {
    match tool_choice? {
        ToolChoice::Auto => Some(json!({"type": "auto"})),
        ToolChoice::None => Some(json!({"type": "none"})),
        ToolChoice::Required => Some(json!({"type": "any"})),
        ToolChoice::Tool { name } => Some(json!({
            "type": "tool",
            "name": name
        })),
    }
}

fn is_thinking_block(data: &Value) -> bool {
    matches!(
        data.get("type").and_then(Value::as_str),
        Some("thinking" | "redacted_thinking")
    )
}

fn push_anthropic_user_blocks(messages: &mut Vec<Value>, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    push_anthropic_user_content(messages, Value::Array(blocks));
}

fn push_anthropic_user_content(messages: &mut Vec<Value>, content: Value) {
    let is_prev_user = messages
        .last()
        .and_then(|msg| msg.get("role"))
        .and_then(Value::as_str)
        == Some("user");
    if is_prev_user && let Some(prev) = messages.last_mut() {
        let mut combined = match prev.get_mut("content").map(Value::take) {
            Some(Value::Array(arr)) => arr,
            Some(Value::String(s)) if !s.is_empty() => vec![json!({"type": "text", "text": s})],
            _ => Vec::new(),
        };
        match content {
            Value::Array(arr) => combined.extend(arr),
            Value::String(s) if !s.is_empty() => combined.push(json!({"type": "text", "text": s})),
            _ => {}
        }
        prev["content"] = Value::Array(combined);
    } else {
        messages.push(json!({"role": "user", "content": content}));
    }
}
