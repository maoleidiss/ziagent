use super::OpenAIRespStreamHandler;
use crate::adapter::adapters::openai::cache_policy::{
    OpenAiPromptCachePolicy, OpenAiProtocol, openai_prompt_cache_policy, requires_explicit_cache,
    supports_openai_prompt_cache_retention, supports_openai_responses_prompt_cache_options,
};
use crate::adapter::adapters::openai::openai_rejects_sampling_params;
use crate::adapter::adapters::openai::schema::{
    OpenAiResponseFormatPlan, response_format_plan, tool_parameters_schema,
};
use crate::adapter::adapters::support::{
    apply_openai_cache_breakpoint, deep_merge_json, get_api_key, insert_openai_prompt_cache,
    join_service_url, to_chat_stream_from_sse,
};
use crate::adapter::{Adapter, AdapterDispatcher, AdapterKind, ServiceType, WebRequestData};
use crate::chat::{
    BinarySource, ChatOptionsSet, ChatRequest, ChatRole, ChatStreamResponse, ContentPart, ReasoningEffort, Tool,
    ToolChoice, ToolConfig, ToolName,
};
use crate::resolver::Endpoint;
use crate::webc::StreamRequest as RequestBuilder;
use crate::{Error, Headers, Result};
use crate::{ModelIden, ServiceTarget};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use value_ext::JsonValueExt;

pub struct OpenAIRespAdapter;

fn openai_resp_tool_choice(tool_choice: Option<&ToolChoice>) -> Option<Value> {
    match tool_choice? {
        ToolChoice::Auto => Some(json!("auto")),
        ToolChoice::None => Some(json!("none")),
        ToolChoice::Required => Some(json!("required")),
        ToolChoice::Tool { name } => Some(json!({
            "type": "function",
            "name": name
        })),
    }
}

impl OpenAIRespAdapter {
    pub const API_KEY_DEFAULT_ENV_NAME: &str = "OPENAI_API_KEY";
}

impl Adapter for OpenAIRespAdapter {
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
        let ServiceTarget {
            model,
            auth,
            endpoint,
        } = target;
        let (_, model_name) = model.model_name.namespace_and_name();
        let adapter_kind = model.adapter_kind;
        let protocol = OpenAiProtocol::Responses;
        let prompt_cache_policy = if supports_openai_responses_prompt_cache_options(&endpoint) {
            openai_prompt_cache_policy(adapter_kind, model_name, &chat_req, &chat_options, protocol)
        } else {
            None
        };
        let send_prompt_cache_retention = supports_openai_prompt_cache_retention(&endpoint);
        let response_format_plan = response_format_plan(&chat_options);

        let api_key = get_api_key(auth, &model)?;

        let url = AdapterDispatcher::get_service_url(&model, service_type, endpoint)?;

        let headers = Headers::from(("Authorization".to_string(), format!("Bearer {api_key}")));

        let stream = matches!(service_type, ServiceType::ChatStream);

        let reasoning_effort: Option<ReasoningEffort> =
            if matches!(adapter_kind, AdapterKind::OpenAIResp) {
                chat_options.reasoning_effort().cloned()
            } else {
                None
            };

        let instructions = chat_req.system.clone();
        let mut chat_req = chat_req;
        chat_req.system = None;

        let previous_response_id = chat_req.previous_response_id.clone();
        let explicit_store = chat_req.store;

        let OpenAIRespRequestParts {
            input_items: messages,
            tools,
        } = Self::into_openai_request_parts(&model, chat_req, prompt_cache_policy.as_ref())?;

        let store = explicit_store.unwrap_or(false);
        if previous_response_id.is_some() && explicit_store != Some(true) {
            tracing::warn!(
                "previous_response_id is set but store is not explicitly true — \
				 stateful session requires store=true to work. Set `store: Some(true)` explicitly."
            );
        }

        let mut payload = json!({
            "store": store,
            "model": model_name,
            "stream": stream,
        });

        if let Some(policy) = prompt_cache_policy.as_ref() {
            crate::adapter::adapters::support::insert_openai_prompt_cache_options(
                &mut payload,
                policy.ttl,
            )?;
        }

        if let Some(instructions) = &instructions {
            payload.x_insert("instructions", instructions.as_str())?;
        }

        if let Some(prev_id) = &previous_response_id {
            payload.x_insert("previous_response_id", prev_id.as_str())?;
        }

        let capture_reasoning = chat_options.capture_reasoning_content() == Some(true);
        let extra_has_reasoning = chat_options
            .extra_body()
            .and_then(|v| v.get("reasoning"))
            .is_some_and(|cfg| {
                !matches!(
                    cfg.get("effort").and_then(Value::as_str),
                    Some(s) if s.eq_ignore_ascii_case("none")
                )
            });
        let sampling_rejected =
            openai_rejects_sampling_params(adapter_kind, model_name, reasoning_effort.as_ref());
        let effort_keyword = reasoning_effort.and_then(|effort| match effort {
            ReasoningEffort::Zero => Some("none"),
            _ => effort.as_keyword(),
        });
        let reasoning_active =
            effort_keyword.is_some_and(|k| k != "none") || extra_has_reasoning;

        if effort_keyword.is_some() || (capture_reasoning && extra_has_reasoning) {
            let mut reasoning_obj = json!({});
            if let Some(keyword) = effort_keyword {
                reasoning_obj
                    .x_insert("effort", keyword)
                    .map_err(|e| Error::Internal(format!("reasoning effort insert: {e}")))?;
            }
            if capture_reasoning && reasoning_active {
                reasoning_obj
                    .x_insert("summary", "detailed")
                    .map_err(|e| Error::Internal(format!("reasoning summary insert: {e}")))?;
            }
            payload.x_insert("reasoning", reasoning_obj)?;
        }

        if capture_reasoning && reasoning_active {
            payload.x_insert("include", json!(["reasoning.encrypted_content"]))?;
        }

        if let Some(tools) = tools {
            payload.x_insert("/tools", tools)?;
            if let Some(parallel) = chat_options.parallel_tool_calls() {
                payload.x_insert("parallel_tool_calls", parallel)?;
            }
        }
        if let Some(tool_choice) = openai_resp_tool_choice(chat_options.tool_choice()) {
            payload.x_insert("tool_choice", tool_choice)?;
        }

        payload.x_insert("input", messages)?;

        let response_format = match response_format_plan {
            OpenAiResponseFormatPlan::None => None,
            OpenAiResponseFormatPlan::JsonMode => Some(json!({"type": "json_object"})),
            OpenAiResponseFormatPlan::JsonSchema { name, schema } => Some(json!({
                "type": "json_schema",
                "name": name,
                "strict": true,
                "schema": schema,
            })),
        };

        let verbosity = chat_options.verbosity().and_then(|v| v.as_keyword());

        if response_format.is_some() || verbosity.is_some() {
            let mut value_map = Map::new();
            if let Some(verbosity) = verbosity {
                value_map.insert("verbosity".into(), verbosity.into());
            }
            if let Some(response_format) = response_format {
                value_map.insert("format".into(), response_format);
            }

            payload.x_insert("text", value_map)?;
        }

        if let Some(temperature) = chat_options.temperature() {
            if sampling_rejected {
                tracing::warn!("temperature is not supported by '{model_name}' and was not sent");
            } else {
                payload.x_insert("temperature", temperature)?;
            }
        }

        if !chat_options.stop_sequences().is_empty() {
            tracing::warn!(
                "stop sequences are not supported by the OpenAI Responses API and were not sent"
            );
        }

        if let Some(max_tokens) = chat_options.max_tokens() {
            payload.x_insert("max_output_tokens", max_tokens)?;
        }
        if let Some(top_p) = chat_options.top_p() {
            if sampling_rejected {
                tracing::warn!("top_p is not supported by '{model_name}' and was not sent");
            } else {
                payload.x_insert("top_p", top_p)?;
            }
        }
        if chat_options.seed().is_some() {
            tracing::warn!("seed is not supported by the OpenAI Responses API and was not sent");
        }

        insert_openai_prompt_cache(&mut payload, requires_explicit_cache(model_name), &chat_options, send_prompt_cache_retention)?;

        if let Some(extra_body) = chat_options.extra_body() {
            deep_merge_json(&mut payload, extra_body.clone())?;
        }
        Ok(WebRequestData {
            url,
            headers,
            payload,
        })
    }

    fn to_chat_stream(
        model_iden: ModelIden,
        reqwest_builder: RequestBuilder,
        options_sets: ChatOptionsSet<'_, '_>,
    ) -> Result<ChatStreamResponse> {
        to_chat_stream_from_sse::<OpenAIRespStreamHandler>(
            model_iden,
            reqwest_builder,
            options_sets,
        )
    }
}

impl OpenAIRespAdapter {
    pub(in crate::adapter::adapters) fn util_get_service_url(
        _model: &ModelIden,
        service_type: ServiceType,
        default_endpoint: Endpoint,
    ) -> Result<String> {
        let suffix = match service_type {
            ServiceType::ChatStream => "responses",
        };
        join_service_url(default_endpoint, suffix)
    }

    pub(in crate::adapter::adapters) fn into_openai_request_parts(
        model_iden: &ModelIden,
        chat_req: ChatRequest,
        cache_policy: Option<&OpenAiPromptCachePolicy>,
    ) -> Result<OpenAIRespRequestParts> {
        let mut input_items: Vec<Value> = Vec::new();
        let custom_tool_names = chat_req
            .tools
            .as_ref()
            .into_iter()
            .flatten()
            .filter(|tool| tool.custom_format.is_some())
            .map(|tool| tool.name.as_str().to_string())
            .collect::<BTreeSet<_>>();
        let mut custom_call_ids = BTreeSet::new();

        // `chat_req.system` 已由外层 `build_openai_request_payload` 放入顶层 `instructions`，此处不再重复塞入 `input`（防止 2x system token 与缓存前缀分裂）。
        let mut unamed_file_count = 0;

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
                            // 显式缓存模式下始终使用规范 input_text 数组，防止滚动断点前移后形态翻转击穿缓存。
                            let mut values = vec![json!({"type": "input_text", "text": content})];
                            if cache_controlled {
                                apply_openai_cache_breakpoint(
                                    &mut values,
                                    &["input_text", "input_image", "input_file"],
                                )?;
                            }
                            input_items.push(json!({"role": "system", "content": values}));
                        } else {
                            input_items.push(json!({"role": "system", "content": content}))
                        }
                    }
                }

                ChatRole::User => {
                    if msg.content.is_text_only() && cache_policy.is_none() {
                        let content = json!(msg.content.joined_texts().unwrap_or_else(String::new));
                        input_items.push(json! ({"role": "user", "content": content}));
                    } else {
                        let mut values: Vec<Value> = Vec::new();

                        for part in msg.content {
                            match part {
                                ContentPart::Text(content) => {
                                    values.push(json!({"type": "input_text", "text": content}))
                                }
                                ContentPart::Binary(mut binary) => {
                                    let is_image = binary.is_image();
                                    // 音频走 Responses 原生 input_audio（仅 base64 的 wav/mp3）；其余二进制按 input_file 通用发送。
                                    let audio_format = if binary.is_audio()
                                        && matches!(binary.source, BinarySource::Base64(_))
                                    {
                                        match binary.content_type.trim().to_ascii_lowercase().as_str() {
                                            "audio/mpeg" | "audio/mp3" => Some("mp3"),
                                            "audio/wav" | "audio/x-wav" | "audio/wave" => Some("wav"),
                                            _ => None,
                                        }
                                    } else {
                                        None
                                    };

                                    if is_image {
                                        let image_url = binary.into_url();
                                        let input_image = json!({
                                            "type": "input_image",
                                            "detail": "auto",
                                            "image_url": image_url
                                        });
                                        values.push(input_image);
                                    } else if let Some(format) = audio_format {
                                        let url = binary.into_url();
                                        let data = url.split_once(',').map(|(_, d)| d).unwrap_or(&url);
                                        values.push(json!({
                                            "type": "input_audio",
                                            "input_audio": { "data": data, "format": format }
                                        }));
                                    } else {
                                        let mut input_file = Map::new();
                                        input_file.insert("type".into(), "input_file".into());

                                        if let Some(file_name) = binary.name.take() {
                                            input_file.insert("filename".into(), file_name.into());
                                        } else {
                                            unamed_file_count += 1;
                                            input_file.insert(
                                                "filename".into(),
                                                format!("file-{unamed_file_count}").into(),
                                            );
                                        }

                                        let file_url = binary.into_url();
                                        if file_url.starts_with("data") {
                                            input_file.insert("file_data".into(), file_url.into());
                                        } else {
                                            input_file.insert("file_url".into(), file_url.into());
                                        }
                                        let input_file: Value = input_file.into();

                                        values.push(input_file);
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
                            apply_resp_cache_breakpoint(model_iden, &mut values, "message")?;
                        }
                        input_items.push(json! ({"role": "user", "content": values}));
                    }
                }

                ChatRole::Assistant => {
                    let msg_phase = msg.options.as_ref().and_then(|o| o.phase.clone());
                    let push_assistant_msg = |items: &mut Vec<Value>, content: Vec<Value>| {
                        let mut obj = json!({
                            "type": "message",
                            "role": "assistant",
                            "content": content
                        });
                        if let Some(ref p) = msg_phase {
                            obj["phase"] = Value::String(p.clone());
                        }
                        items.push(obj);
                    };
                    let mut item_message_content: Vec<Value> = Vec::new();

                    let mut has_top_level_thought_signatures = false;
                    for part in msg.content.iter() {
                        if let ContentPart::ThoughtSignature(blob) = part {
                            has_top_level_thought_signatures = true;
                            input_items.push(json!({
                                "type": "reasoning",
                                "encrypted_content": blob,
                                "summary": [],
                            }));
                        }
                    }
                    if !has_top_level_thought_signatures {
                        for part in msg.content.iter() {
                            if let ContentPart::ToolCall(tool_call) = part
                                && let Some(sigs) = tool_call.thought_signatures.as_ref()
                            {
                                for blob in sigs {
                                    input_items.push(json!({
                                        "type": "reasoning",
                                        "encrypted_content": blob,
                                        "summary": [],
                                    }));
                                }
                            }
                        }
                    }

                    for part in msg.content {
                        match part {
                            ContentPart::Text(text) => {
                                item_message_content.push(json!({
                                        "type": "output_text",
                                        "text": text
                                }));
                            }
                            ContentPart::ToolCall(tool_call) => {
                                if !item_message_content.is_empty() {
                                    push_assistant_msg(&mut input_items, std::mem::take(&mut item_message_content));
                                }
                                if custom_tool_names.contains(&tool_call.fn_name) {
                                    let input = tool_call.fn_arguments.as_str().map_or_else(
                                        || tool_call.fn_arguments.to_string(),
                                        str::to_string,
                                    );
                                    custom_call_ids.insert(tool_call.call_id.clone());
                                    input_items.push(json!({
                                        "type": "custom_tool_call",
                                        "call_id": tool_call.call_id,
                                        "name": tool_call.fn_name,
                                        "input": input,
                                    }));
                                } else {
                                    input_items.push(json!({
                                        "type": "function_call",
                                        "call_id": tool_call.call_id,
                                        "name": tool_call.fn_name,
                                        "arguments": tool_call.fn_arguments.to_string(),
                                    }));
                                }
                            }

                            ContentPart::Binary(_) => {}
                            ContentPart::ToolResponse(_) => {}
                            ContentPart::ThoughtSignature(_) => {}
                            ContentPart::ReasoningContent(_) => {}
                            ContentPart::Custom(_) => {}
                        }
                    }

                    if !item_message_content.is_empty() {
                        if cache_controlled {
                            apply_resp_cache_breakpoint(model_iden, &mut item_message_content, "message")?;
                        }
                        push_assistant_msg(&mut input_items, item_message_content);
                    }
                }

                ChatRole::Tool => {
                    for part in msg.content {
                        if let ContentPart::ToolResponse(tool_response) = part {
                            let response_type = if custom_call_ids.contains(&tool_response.call_id)
                            {
                                "custom_tool_call_output"
                            } else {
                                "function_call_output"
                            };
                            input_items.push(json!({
                                "type": response_type,
                                "call_id": tool_response.call_id,
                                "output": tool_response.content,
                            }));
                        }
                    }
                }
            }
        }

        let tools = chat_req
            .tools
            .map(|tools| {
                tools
                    .into_iter()
                    .map(Self::tool_to_openai_tool)
                    .collect::<Result<Vec<Value>>>()
            })
            .transpose()?;

        Ok(OpenAIRespRequestParts { input_items, tools })
    }

    fn tool_to_openai_tool(tool: Tool) -> Result<Value> {
        let Tool {
            name,
            description,
            schema,
            custom_format,
            strict,
            config,
            ..
        } = tool;

        let name = match name {
            ToolName::WebSearch => "web_search".to_string(),
            ToolName::Custom(name) => name,
        };

        let tool_value = if let Some(format) = custom_format {
            json!({
                "type": "custom",
                "name": name,
                "description": description,
                "format": format,
            })
        } else {
            match name.as_ref() {
                "web_search" => {
                    let mut tool_value = json!({"type": "web_search"});
                    match config {
                        Some(ToolConfig::WebSearch(_ws_config)) => {}
                        Some(ToolConfig::Custom(config_value)) => {
                            tool_value.x_merge(config_value)?;
                        }
                        None => (),
                    };
                    tool_value
                }
                name => {
                    let parameters = tool_parameters_schema(schema, strict == Some(true));

                    let mut tool_value = json!({
                        "type": "function",
                        "name": name,
                        "parameters": parameters,
                    });
                    if let Some(description) = description {
                        tool_value.x_insert("description", description)?;
                    }
                    if let Some(strict) = strict {
                        tool_value.x_insert("strict", strict)?;
                    }
                    tool_value
                }
            }
        };

        Ok(tool_value)
    }
}

pub(in crate::adapter::adapters) struct OpenAIRespRequestParts {
    pub(in crate::adapter::adapters) input_items: Vec<Value>,
    pub(in crate::adapter::adapters) tools: Option<Vec<Value>>,
}

fn apply_resp_cache_breakpoint(
    _model_iden: &ModelIden,
    content: &mut [Value],
    _scope: &'static str,
) -> Result<()> {
    apply_openai_cache_breakpoint(content, &["input_text", "input_image", "input_file", "output_text"])
}
