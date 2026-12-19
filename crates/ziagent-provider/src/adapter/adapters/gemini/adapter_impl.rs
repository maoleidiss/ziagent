use crate::adapter::adapters::gemini::GeminiStreamHandler;
use crate::adapter::adapters::support::{
    deep_merge_json, get_api_key, to_chat_stream_from_sse,
};
use crate::adapter::{Adapter, ServiceType, WebRequestData};
use crate::chat::{
    Binary, BinarySource, ChatOptionsSet, ChatRequest, ChatResponseFormat, ChatRole,
    ChatStreamResponse, CompletionTokensDetails, ContentPart, MessageContent, PromptTokensDetails,
    ReasoningEffort, Tool, ToolCall, ToolChoice, ToolConfig, ToolName, ToolResponse, Usage,
};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{Error, Headers, ModelIden, Result, ServiceTarget};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use value_ext::JsonValueExt;

pub struct GeminiAdapter;

fn insert_gemini_thinking_budget_value(
    payload: &mut Value,
    effort: &ReasoningEffort,
) -> Result<()> {
    let budget = match effort {
        ReasoningEffort::Zero => Some(0),
        ReasoningEffort::Budget(tokens) => Some(*tokens),
        _ => {
            return Err(Error::Internal(
                "旧版Gemini只接受显式原生预算，不把档位换算成预算".into(),
            ));
        }
    };

    if let Some(budget) = budget {
        payload.x_insert("/generationConfig/thinkingConfig/thinkingBudget", budget)?;
    }
    Ok(())
}

pub(super) const GEMINI_BUILTIN_TOOL_NAMES: &[&str] = &[
    "googleSearch",
    "googleSearchRetrieval",
    "codeExecution",
    "urlContext",
];

fn needs_server_side_tool_invocations(tools: &[Value]) -> bool {
    let has_builtin = tools.iter().any(|tool| {
        tool.as_object().is_some_and(|obj| {
            obj.keys()
                .any(|key| GEMINI_BUILTIN_TOOL_NAMES.contains(&key.as_str()))
        })
    });
    let has_functions = tools
        .iter()
        .any(|tool| tool.get("functionDeclarations").is_some());

    has_builtin && has_functions
}

fn gemini_tool_config(tool_choice: Option<&ToolChoice>) -> Option<Value> {
    let tool_choice = tool_choice?;
    let mut config = json!({
        "functionCallingConfig": {
            "mode": match tool_choice {
                ToolChoice::Auto => "AUTO",
                ToolChoice::None => "NONE",
                ToolChoice::Required | ToolChoice::Tool { .. } => "ANY",
            }
        }
    });
    if let Some(name) = tool_choice.tool_name() {
        config["functionCallingConfig"]["allowedFunctionNames"] = json!([name]);
    }
    Some(config)
}

impl GeminiAdapter {
    pub const API_KEY_DEFAULT_ENV_NAME: &str = "GEMINI_API_KEY";
}

impl Adapter for GeminiAdapter {
    const DEFAULT_API_KEY_ENV_NAME: Option<&'static str> = Some(Self::API_KEY_DEFAULT_ENV_NAME);

    fn get_service_url(
        model: &ModelIden,
        service_type: ServiceType,
        endpoint: Endpoint,
    ) -> Result<String> {
        let base_url = endpoint.base_url();
        let (_, model_name) = model.model_name.namespace_and_name();
        let url = match service_type {
            ServiceType::ChatStream => {
                format!("{base_url}models/{model_name}:streamGenerateContent?alt=sse")
            }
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
        let (_, model_name) = model.model_name.namespace_and_name();

        let api_key = get_api_key(auth, &model)?;
        let headers = Headers::from(("x-goog-api-key".to_string(), api_key.to_string()));

        let (payload, provider_model_name) =
            Self::build_gemini_request_payload(&model, model_name, chat_req, options_set)?;

        let provider_model = model.from_name(&provider_model_name);
        let url = Self::get_service_url(&provider_model, service_type, endpoint)?;

        Ok(WebRequestData {
            url,
            headers,
            payload,
        })
    }

    fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse> {
        to_chat_stream_from_sse::<GeminiStreamHandler>(model_iden, reqwest_builder, options_set)
    }
}

impl GeminiAdapter {
    pub(in crate::adapter) fn body_to_gemini_chat_response(
        model_iden: &ModelIden,
        mut body: Value,
    ) -> Result<GeminiChatResponse> {
        if body.get("candidates").is_none()
            && body.get("usageMetadata").is_none()
            && body.get("error").is_none()
            && body.get("promptFeedback").is_none()
            && let Some(inner) = body
                .x_take::<Value>("response")
                .ok()
                .filter(Value::is_object)
        {
            body = inner;
        }

        if body.get("error").is_some()
            || body
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item.get("error").is_some()))
        {
            return Err(Error::ChatResponse {
                model_iden: model_iden.clone(),
                body,
            });
        }

        if body
            .pointer("/promptFeedback/blockReason")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(Error::ChatResponse {
                model_iden: model_iden.clone(),
                body,
            });
        }

        if !body.is_object() {
            return Err(Error::ChatResponse {
                model_iden: model_iden.clone(),
                body,
            });
        }

        let mut content: Vec<GeminiPart> = Vec::new();

        let usage = body
            .x_take::<Value>("usageMetadata")
            .ok()
            .filter(|v| !v.is_null())
            .map(Self::into_usage)
            .unwrap_or_default();

        let parts = match body.x_take::<Vec<Value>>("/candidates/0/content/parts") {
            Ok(parts) => parts,
            Err(_) => {
                let finish_reason = body
                    .x_remove::<String>("/candidates/0/finishReason")
                    .ok()
                    .or_else(|| body.x_remove::<String>("/candidates/finishReason").ok())
                    .or_else(|| body.x_remove::<String>("/finishReason").ok())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());

                // 兼容仅含 usageMetadata、空 candidates 或代理心跳/元信息（无 error/blockReason）的 SSE 帧，
                // 避免将正常流尾或心跳帧误判为不可重试的 Error::ChatResponse。
                return Ok(GeminiChatResponse {
                    content,
                    usage,
                    stop_reason: finish_reason,
                });
            }
        };

        let mut tool_call_counter: usize = 0;
        for mut part in parts {
            let thought_signature = take_string(&mut part, "thoughtSignature");
            let is_thought = take_bool(&mut part, "thought");

            let data = if let Ok(fc) = part.x_take::<Value>("functionCall") {
                let has_partial = fc.get("partialArgs").is_some()
                    || fc.get("willContinue").and_then(Value::as_bool) == Some(true);
                if has_partial {
                    let fn_name = fc
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .filter(|s| !s.is_empty());
                    let call_id = fc
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .filter(|s| !s.is_empty());
                    let partial_args = fc
                        .get("partialArgs")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let will_continue = fc
                        .get("willContinue")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    GeminiPartData::PartialToolCall(GeminiPartialToolCall {
                        call_id,
                        fn_name,
                        partial_args,
                        will_continue,
                        thought_signature: thought_signature.clone(),
                    })
                } else {
                    let fn_name: String = fc.x_get("name").unwrap_or_default();
                    let call_id: String = fc
                        .x_get("id")
                        .unwrap_or_else(|_| format!("call#{}#{}", fn_name, tool_call_counter));
                    tool_call_counter += 1;
                    GeminiPartData::ToolCall(ToolCall {
                        call_id,
                        fn_name,
                        fn_arguments: fc.x_get("args").unwrap_or(Value::Null),
                        thought_signatures: thought_signature
                            .clone()
                            .map(|signature| vec![signature]),
                    })
                }
            } else if let Some(text) = take_string(&mut part, "text") {
                if is_thought {
                    GeminiPartData::Reasoning(text)
                } else {
                    GeminiPartData::Text(text)
                }
            } else if let Ok(inline_data) = part
                .x_take::<Value>("inlineData")
                .or_else(|_| part.x_take::<Value>("inline_data"))
                && let Ok(mime_type) = inline_data
                    .x_get::<String>("mimeType")
                    .or_else(|_| inline_data.x_get::<String>("mime_type"))
                && let Ok(data) = inline_data.x_get::<String>("data")
            {
                GeminiPartData::Binary(Binary::from_base64(mime_type, data, None))
            } else if thought_signature.is_some() {
                GeminiPartData::Text(String::new())
            } else {
                continue;
            };

            content.push(GeminiPart {
                data,
                thought_signature,
            });
        }
        let stop_reason: Option<String> = body
            .x_take::<String>("/candidates/0/finishReason")
            .ok()
            .or_else(|| body.x_take::<String>("/candidates/finishReason").ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        Ok(GeminiChatResponse {
            content,
            usage,
            stop_reason,
        })
    }

    pub(in crate::adapter) fn build_gemini_request_payload(
        model: &ModelIden,
        model_name: &str,
        chat_req: ChatRequest,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Result<(Value, String)> {
        let provider_model_name = model_name;
        let computed_reasoning_effort = options_set.reasoning_effort().cloned();

        let GeminiChatRequestParts {
            system,
            contents,
            tools,
        } = Self::into_gemini_request_parts(model, chat_req)?;

        let mut payload = json!({});

        if let Some(ref computed_reasoning_effort) = computed_reasoning_effort {
            let level = match computed_reasoning_effort {
                ReasoningEffort::Minimal => Some("MINIMAL"),
                ReasoningEffort::Low => Some("LOW"),
                ReasoningEffort::Medium => Some("MEDIUM"),
                ReasoningEffort::High => Some("HIGH"),
                ReasoningEffort::XHigh => Some("XHIGH"),
                ReasoningEffort::Max => Some("MAX"),
                ReasoningEffort::Ultra => Some("ULTRA"),
                ReasoningEffort::Zero if takes_thinking_level(provider_model_name) => Some("NONE"),
                ReasoningEffort::Zero | ReasoningEffort::Budget(_) => None,
            };
            if let Some(thinking_level) = level {
                payload.x_insert(
                    "/generationConfig/thinkingConfig/thinkingLevel",
                    thinking_level,
                )?;
            } else {
                insert_gemini_thinking_budget_value(&mut payload, computed_reasoning_effort)?;
            }
        }

        let extra_has_thinking = options_set
            .extra_body()
            .and_then(|v| v.pointer("/generationConfig/thinkingConfig"))
            .is_some_and(|cfg| {
                cfg.get("thinkingBudget").and_then(Value::as_i64) != Some(0)
                    && !matches!(
                        cfg.get("thinkingLevel").and_then(Value::as_str),
                        Some(s) if s.eq_ignore_ascii_case("NONE")
                    )
            });
        let thinking_active = computed_reasoning_effort
            .as_ref()
            .is_some_and(|e| !matches!(e, ReasoningEffort::Zero))
            || extra_has_thinking;
        if options_set.capture_reasoning_content() == Some(true) && thinking_active {
            payload.x_insert("/generationConfig/thinkingConfig/includeThoughts", true)?;
        }

        if let Some(system) = system {
            payload.x_insert(
                "systemInstruction",
                json!({ "parts": [{ "text": system }] }),
            )?;
        }

        let server_side_invocations = tools
            .as_deref()
            .is_some_and(needs_server_side_tool_invocations);
        if let Some(tools) = tools {
            payload.x_insert("tools", tools)?;
        }

        let tool_config = gemini_tool_config(options_set.tool_choice());
        if tool_config.is_some() || server_side_invocations {
            let mut tool_config = tool_config.unwrap_or_else(|| json!({}));
            if server_side_invocations {
                tool_config.x_insert("includeServerSideToolInvocations", true)?;
            }
            payload.x_insert("toolConfig", tool_config)?;
        }

        payload.x_insert("contents", contents)?;

        if let Some(ChatResponseFormat::JsonSpec(st_json)) = options_set.response_format() {
            payload.x_insert("/generationConfig/responseMimeType", "application/json")?;
            payload.x_insert(
                "/generationConfig/responseJsonSchema",
                st_json.schema.clone(),
            )?;
        }

        if let Some(temperature) = options_set.temperature() {
            payload.x_insert("/generationConfig/temperature", temperature)?;
        }
        if !options_set.stop_sequences().is_empty() {
            payload.x_insert(
                "/generationConfig/stopSequences",
                options_set.stop_sequences(),
            )?;
        }
        if let Some(max_tokens) = options_set.max_tokens() {
            payload.x_insert("/generationConfig/maxOutputTokens", max_tokens)?;
        }
        if let Some(top_p) = options_set.top_p() {
            payload.x_insert("/generationConfig/topP", top_p)?;
        }
        if let Some(seed) = options_set.seed() {
            payload.x_insert("/generationConfig/seed", seed)?;
        }
        if let Some(extra_body) = options_set.extra_body() {
            deep_merge_json(&mut payload, extra_body.clone())?;
        }

        Ok((payload, provider_model_name.to_string()))
    }

    pub(in crate::adapter) fn into_usage(mut usage_value: Value) -> Usage {
        let total_tokens: Option<i32> = usage_value.x_take("totalTokenCount").ok();

        let prompt_tokens: Option<i32> = usage_value.x_take("promptTokenCount").ok();
        let g_cached_tokens: Option<i32> = usage_value.x_take("cachedContentTokenCount").ok();

        let g_tool_use_tokens: Option<i32> = usage_value.x_take("toolUsePromptTokenCount").ok();
        let prompt_tokens = match (prompt_tokens, g_tool_use_tokens) {
            (Some(prompt), Some(tool_use)) => Some(prompt + tool_use),
            (None, Some(tool_use)) => Some(tool_use),
            (prompt, None) => prompt,
        };

        let prompt_tokens_details = g_cached_tokens.map(|g_cached_tokens| PromptTokensDetails {
            cache_creation_tokens: None,
            cache_creation_details: None,
            cached_tokens: Some(g_cached_tokens),
            audio_tokens: None,
        });
        if let Some(p) = prompt_tokens.filter(|&p| p > 0) {
            let cached = g_cached_tokens.unwrap_or(0);
            if cached > 0 || p >= 4096 {
                let hit_pct = (f64::from(cached) / f64::from(p)) * 100.0;
                tracing::debug!(
                    prompt_tokens = p,
                    cached_tokens = cached,
                    cache_hit_pct = format_args!("{hit_pct:.1}%"),
                    "gemini implicit/explicit prompt cache usage"
                );
            }
        }

        let g_candidate_tokens: Option<i32> = usage_value.x_take("candidatesTokenCount").ok();
        let g_thoughts_tokens: Option<i32> = usage_value.x_take("thoughtsTokenCount").ok();
        let (completion_tokens, completion_tokens_details) =
            match (g_candidate_tokens, g_thoughts_tokens) {
                (Some(c_tokens), Some(t_tokens)) => (
                    Some(c_tokens + t_tokens),
                    Some(CompletionTokensDetails {
                        accepted_prediction_tokens: None,
                        rejected_prediction_tokens: None,
                        reasoning_tokens: Some(t_tokens),
                        audio_tokens: None,
                    }),
                ),
                (None, Some(t_tokens)) => {
                    (
                        None,
                        Some(CompletionTokensDetails {
                            accepted_prediction_tokens: None,
                            rejected_prediction_tokens: None,
                            reasoning_tokens: Some(t_tokens), // should be safe enough
                            audio_tokens: None,
                        }),
                    )
                }
                (c_tokens, None) => (c_tokens, None),
            };

        Usage {
            prompt_tokens,
            prompt_tokens_details,

            completion_tokens,

            completion_tokens_details,

            total_tokens,
        }
    }

    pub(in crate::adapter) fn into_gemini_request_parts(
        model_iden: &ModelIden, // use for error reporting
        chat_req: ChatRequest,
    ) -> Result<GeminiChatRequestParts> {
        let mut contents: Vec<Value> = Vec::new();
        let mut systems: Vec<String> = Vec::new();
        let mut call_names: HashMap<String, String> = HashMap::new();

        if let Some(system) = chat_req.system {
            systems.push(system);
        }

        for msg in chat_req.messages {
            for call in msg.content.tool_calls() {
                call_names.insert(call.call_id.clone(), call.fn_name.clone());
            }
            match msg.role {
                ChatRole::System => {
                    if let Some(content) = msg.content.into_joined_texts() {
                        systems.push(content);
                    }
                }
                ChatRole::User => {
                    let mut parts_values: Vec<Value> = Vec::new();
                    for part in msg.content {
                        match part {
                            ContentPart::Text(text) => parts_values.push(json!({"text": text})),
                            ContentPart::Binary(binary) => {
                                let Binary {
                                    content_type,
                                    source,
                                    ..
                                } = binary;
                                match &source {
                                    BinarySource::Url(url) => parts_values.push(json!({
                                        "file_data": {
                                            "mime_type": content_type,
                                            "file_uri": url
                                        }
                                    })),
                                    BinarySource::Base64(content) => parts_values.push(json!({
                                        "inline_data": {
                                            "mime_type": content_type,
                                            "data": content
                                        }
                                    })),
                                }
                            }
                            ContentPart::ToolCall(tool_call) => {
                                parts_values.push(gemini_function_call_part(tool_call)?);
                            }
                            ContentPart::ToolResponse(tool_response) => {
                                parts_values.push(gemini_function_response_part(
                                    tool_response,
                                    &call_names,
                                )?);
                            }
                            ContentPart::ThoughtSignature(thought) => {
                                parts_values.push(json!({
                                    "thoughtSignature": thought
                                }));
                            }

                            ContentPart::ReasoningContent(_) => {}
                            ContentPart::Custom(_) => {}
                        }
                    }

                    contents.push(json!({"role": "user", "parts": parts_values}));
                }
                ChatRole::Assistant => {
                    let signs_first_call = is_gemini_3_or_later(&model_iden.model_name);
                    let parts =
                        GeminiModelPart::from_assistant_content(msg.content, signs_first_call);
                    if !parts.is_empty() {
                        contents
                            .push(json!({"role": "model", "parts": serde_json::to_value(parts)?}));
                    }
                }
                ChatRole::Tool => {
                    let mut parts_values: Vec<Value> = Vec::new();
                    for part in msg.content {
                        match part {
                            ContentPart::ToolCall(tool_call) => {
                                parts_values.push(gemini_function_call_part(tool_call)?);
                            }
                            ContentPart::ToolResponse(tool_response) => {
                                parts_values.push(gemini_function_response_part(
                                    tool_response,
                                    &call_names,
                                )?);
                            }
                            ContentPart::ThoughtSignature(thought) => {
                                parts_values.push(json!({
                                    "thoughtSignature": thought
                                }));
                            }
                            ContentPart::ReasoningContent(_) => {}
                            _ => {
                                return Err(Error::MessageContentTypeNotSupported {
                                    model_iden: model_iden.clone(),
                                    cause: "ChatRole::Tool can only contain ToolCall, ToolResponse, or Thought content parts",
                                });
                            }
                        }
                    }

                    contents.push(json!({"role": "user", "parts": parts_values}));
                }
            }
        }

        let system = if !systems.is_empty() {
            Some(systems.join("\n"))
        } else {
            None
        };

        let contents = Self::merge_consecutive_tool_response_entries(contents);

        let tools = if let Some(req_tools) = chat_req.tools {
            let mut tools: Vec<Value> = Vec::new();
            let mut function_declarations: Vec<Value> = Vec::new();
            for req_tool in req_tools {
                match Self::tool_to_gemini_tool(req_tool)? {
                    GeminiTool::Builtin(value) => tools.push(value),
                    GeminiTool::User(value) => function_declarations.push(value),
                }
            }
            if !function_declarations.is_empty() {
                tools.push(json!({"functionDeclarations": function_declarations}));
            }
            Some(tools)
        } else {
            None
        };

        Ok(GeminiChatRequestParts {
            system,
            contents,
            tools,
        })
    }

    fn tool_to_gemini_tool(tool: Tool) -> Result<GeminiTool> {
        let Tool {
            name,
            description,
            schema,
            config,
            ..
        } = tool;

        let name_str = match &name {
            ToolName::WebSearch => "googleSearch",
            ToolName::Custom(name) => name.as_str(),
        };

        if GEMINI_BUILTIN_TOOL_NAMES.contains(&name_str) {
            let config = match config {
                Some(ToolConfig::WebSearch(_config)) => Some(json!({})),
                Some(ToolConfig::Custom(config)) => Some(config),
                None => None,
            };
            Ok(GeminiTool::Builtin(json!({ name_str: config })))
        } else {
            let parameters = schema.filter(|s| !s.is_null());
            Ok(GeminiTool::User(json!({
                "name": name_str,
                "description": description,
                "parametersJsonSchema": parameters,
            })))
        }
    }
}

impl GeminiAdapter {
    /// 合并连续的 `role: "user"` 条目（含连续 `functionResponse` 以及紧随其后的 `<system-reminder>` / 图片等 user parts），
    /// 保证 Gemini `contents` 严格交替 `user`/`model`，消除尾部拆分成连续双 `user` 轮次引发的 KV 缓存接缝回退。
    pub(super) fn merge_consecutive_tool_response_entries(contents: Vec<Value>) -> Vec<Value> {
        let mut result: Vec<Value> = Vec::with_capacity(contents.len());
        for entry in contents {
            let is_user = entry.get("role").and_then(|r| r.as_str()) == Some("user");
            if is_user
                && let Some(prev) = result.last_mut()
                && prev.get("role").and_then(|r| r.as_str()) == Some("user")
                && let (Some(prev_parts), Some(new_parts)) = (
                    prev.get_mut("parts").and_then(|p| p.as_array_mut()),
                    entry.get("parts").and_then(|p| p.as_array()),
                )
            {
                prev_parts.extend(new_parts.iter().cloned());
                continue;
            }
            result.push(entry);
        }
        result
    }
}

pub enum GeminiTool {
    Builtin(Value),
    User(Value),
}

pub(in crate::adapter) struct GeminiChatResponse {
    pub content: Vec<GeminiPart>,
    pub usage: Usage,
    pub stop_reason: Option<String>,
}

pub(in crate::adapter) struct GeminiPart {
    pub data: GeminiPartData,
    pub thought_signature: Option<String>,
}

pub(in crate::adapter) struct GeminiPartialToolCall {
    pub call_id: Option<String>,
    pub fn_name: Option<String>,
    pub partial_args: Vec<Value>,
    pub will_continue: bool,
    pub thought_signature: Option<String>,
}

pub(in crate::adapter) enum GeminiPartData {
    Text(String),
    Binary(Binary),
    ToolCall(ToolCall),
    PartialToolCall(GeminiPartialToolCall),
    Reasoning(String),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelPart {
    #[serde(flatten)]
    data: GeminiModelPartData,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought_signature: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum GeminiModelPartData {
    Text(String),
    FunctionCall {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        name: String,
        args: Value,
    },
}

impl GeminiModelPart {
    fn from_assistant_content(content: MessageContent, _signs_first_call: bool) -> Vec<Self> {
        let call_signatures: HashSet<String> = content
            .tool_calls()
            .into_iter()
            .filter_map(|call| call.thought_signatures.clone())
            .flatten()
            .collect();

        let mut parts: Vec<Self> = Vec::new();
        let mut pending_signature: Option<String> = None;

        for part in content {
            match part {
                ContentPart::ThoughtSignature(signature)
                    if call_signatures.contains(&signature) => {}
                ContentPart::ThoughtSignature(signature) => pending_signature = Some(signature),
                ContentPart::Text(text) => parts.push(Self {
                    data: GeminiModelPartData::Text(text),
                    thought_signature: pending_signature.take(),
                }),
                ContentPart::ToolCall(call) => {
                    let thought_signature = call
                        .thought_signatures
                        .and_then(|signatures| signatures.into_iter().next())
                        .or_else(|| pending_signature.take());
                    parts.push(Self {
                        data: GeminiModelPartData::FunctionCall {
                            id: gemini_call_id(&call.call_id).map(str::to_string),
                            name: call.fn_name,
                            args: call.fn_arguments,
                        },
                        thought_signature,
                    });
                }
                ContentPart::Binary(_)
                | ContentPart::ToolResponse(_)
                | ContentPart::ReasoningContent(_)
                | ContentPart::Custom(_) => {}
            }
        }

        parts
    }
}

pub(in crate::adapter) struct GeminiChatRequestParts {
    pub system: Option<String>,
    pub contents: Vec<Value>,

    pub tools: Option<Vec<Value>>,
}

pub(super) fn gemini_generation(model_name: &str) -> Option<u32> {
    let start = model_name.find("gemini-")? + "gemini-".len();
    let digits: String = model_name[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn is_gemini_3_or_later(model_name: &str) -> bool {
    gemini_generation(model_name).is_some_and(|generation| generation >= 3)
}

pub(crate) fn takes_thinking_level(model_name: &str) -> bool {
    is_gemini_3_or_later(model_name) || model_name.contains("gemma-4")
}

fn take_string(v: &mut Value, key: &str) -> Option<String> {
    v.as_object_mut().and_then(|m| m.remove(key)).and_then(|v| {
        if let Value::String(s) = v {
            Some(s)
        } else {
            None
        }
    })
}

fn take_bool(v: &mut Value, key: &str) -> bool {
    v.as_object_mut()
        .and_then(|m| m.remove(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn gemini_function_call_part(tool_call: ToolCall) -> Result<Value> {
    let mut function_call = json!({
        "name": tool_call.fn_name,
        "args": tool_call.fn_arguments,
    });
    if let Some(id) = gemini_call_id(&tool_call.call_id) {
        function_call.x_insert("id", id)?;
    }
    Ok(json!({ "functionCall": function_call }))
}

pub(super) fn gemini_function_response_part(
    tool_response: ToolResponse,
    call_names: &HashMap<String, String>,
) -> Result<Value> {
    let fn_name = tool_response
        .fn_name
        .or_else(|| call_names.get(&tool_response.call_id).cloned())
        .or_else(|| infer_gemini_synthetic_call_fn_name(&tool_response.call_id));
    let id = call_names
        .contains_key(&tool_response.call_id)
        .then(|| gemini_call_id(&tool_response.call_id))
        .flatten();
    let fn_name = fn_name.as_deref().unwrap_or(&tool_response.call_id);
    let mut function_response = json!({
        "name": fn_name,
        "response": {
            "name": fn_name,
            "content": tool_response.content,
        }
    });
    if let Some(id) = id {
        function_response.x_insert("id", id)?;
    }
    Ok(json!({ "functionResponse": function_response }))
}

fn gemini_call_id(call_id: &str) -> Option<&str> {
    (!call_id.is_empty() && infer_gemini_synthetic_call_fn_name(call_id).is_none())
        .then_some(call_id)
}

fn infer_gemini_synthetic_call_fn_name(call_id: &str) -> Option<String> {
    let rest = call_id.strip_prefix("call#")?;
    let (name, counter) = rest.rsplit_once('#')?;
    if name.is_empty() || counter.parse::<usize>().is_err() {
        return None;
    }
    Some(name.to_string())
}
