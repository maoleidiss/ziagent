use crate::ModelIden;
use crate::adapter::inter_stream::{InterStreamEnd, InterStreamEvent, InterStreamThoughtBlock};
use crate::chat::{
    CacheControl, ChatOptionsSet, ChatStream, ChatStreamResponse, FrameCtx, StopReason, Usage,
};
use crate::resolver::{AuthData, Endpoint};
use crate::webc::{Event, EventSourceStream, FrameTap, Message, StreamRequest};
use crate::{Error, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};
use value_ext::JsonValueExt;

pub fn get_api_key(auth: AuthData, model: &ModelIden) -> Result<String> {
    auth.single_key_value()
        .map_err(|resolver_error| Error::Resolver {
            model_iden: model.clone(),
            resolver_error,
        })
}

pub fn new_frame_tap(
    model_iden: &ModelIden,
    options_set: &ChatOptionsSet<'_, '_>,
) -> Option<FrameTap> {
    let sink = options_set.raw_frame_sink()?;
    Some(FrameTap::new(sink, FrameCtx::new(model_iden.clone())))
}

#[derive(Debug)]
pub struct StreamerOptions {
    pub capture_usage: bool,
    pub capture_reasoning_content: bool,
    pub capture_content: bool,
    pub capture_tool_calls: bool,
    pub model_iden: ModelIden,
}

impl StreamerOptions {
    pub fn new(model_iden: ModelIden, options_set: ChatOptionsSet<'_, '_>) -> Self {
        Self {
            capture_usage: options_set.capture_usage().unwrap_or(false),
            capture_content: options_set.capture_content().unwrap_or(false),
            capture_reasoning_content: options_set.capture_reasoning_content().unwrap_or(false),
            capture_tool_calls: options_set.capture_tool_calls().unwrap_or(false),
            model_iden,
        }
    }

    pub fn parse_json<T: DeserializeOwned>(&self, payload: &str) -> Result<T> {
        serde_json::from_str(payload).map_err(|serde_error| Error::StreamParse {
            model_iden: self.model_iden.clone(),
            serde_error,
        })
    }

    pub fn web_stream_err(&self, error: Box<dyn std::error::Error + Send + Sync>) -> Error {
        let error = match error.downcast::<Error>() {
            Ok(inner) => return *inner,
            Err(error) => error,
        };
        let error = match error.downcast::<crate::webc::Error>() {
            Ok(webc_error) => {
                return Error::WebModelCall {
                    model_iden: self.model_iden.clone(),
                    webc_error: *webc_error,
                };
            }
            Err(error) => error,
        };
        match error.downcast::<reqwest::Error>() {
            Ok(reqwest_error) => Error::WebModelCall {
                model_iden: self.model_iden.clone(),
                webc_error: crate::webc::Error::Reqwest(*reqwest_error),
            },
            Err(error) => Error::WebStream {
                model_iden: self.model_iden.clone(),
                cause: error.to_string(),
                error,
            },
        }
    }

    pub fn chat_response_err(&self, body: Value) -> Error {
        Error::ChatResponse {
            model_iden: self.model_iden.clone(),
            body,
        }
    }
}

#[derive(Debug, Default)]
pub struct StreamerCapturedData {
    pub usage: Option<Usage>,
    pub stop_reason: Option<String>,
    pub content: Option<String>,
    pub reasoning_content: Option<String>,
    pub tool_calls: Option<Vec<crate::chat::ToolCall>>,
    pub thought_signatures: Option<Vec<String>>,
    pub binaries: Vec<crate::chat::Binary>,
    pub phase: Option<String>,
}

impl StreamerCapturedData {
    pub fn push_content(&mut self, enabled: bool, text: &str) {
        if enabled {
            self.content.get_or_insert_default().push_str(text);
        }
    }

    pub fn push_reasoning(&mut self, enabled: bool, text: &str) {
        if enabled {
            self.reasoning_content.get_or_insert_default().push_str(text);
        }
    }

    pub fn push_tool_call(&mut self, enabled: bool, tc: &crate::chat::ToolCall) {
        if enabled {
            self.tool_calls.get_or_insert_default().push(tc.clone());
        }
    }

    pub fn push_binary(&mut self, binary: crate::chat::Binary) {
        self.binaries.push(binary);
    }

    pub fn into_stream_end(
        &mut self,
        captured_usage: Option<Usage>,
        captured_tool_calls: Option<Vec<crate::chat::ToolCall>>,
        captured_thought_blocks: Option<Vec<InterStreamThoughtBlock>>,
        captured_response_id: Option<String>,
    ) -> InterStreamEnd {
        InterStreamEnd {
            captured_usage,
            captured_stop_reason: self.stop_reason.take().map(StopReason::from),
            captured_text_content: self.content.take(),
            captured_reasoning_content: self.reasoning_content.take(),
            captured_tool_calls,
            captured_thought_signatures: self.thought_signatures.take(),
            captured_thought_blocks,
            captured_binaries: std::mem::take(&mut self.binaries),
            captured_response_id,
            captured_phase: self.phase.take(),
        }
    }
}

pub fn is_reasoning_detail(custom: &crate::chat::CustomPart) -> bool {
    custom
        .typ()
        .is_some_and(|typ| typ.starts_with("reasoning."))
}

/// 跨四协议统一 SSE 流处理协议接口（仅负责解析单条 SSE 消息与可选 EOF 收尾）。
pub trait SseHandler: Unpin + Send + 'static {
    fn on_message(
        &mut self,
        message: Message,
        options: &StreamerOptions,
        captured: &mut StreamerCapturedData,
        out: &mut VecDeque<InterStreamEvent>,
    ) -> Result<()>;

    fn on_eof(
        &mut self,
        _options: &StreamerOptions,
        _captured: &mut StreamerCapturedData,
        _out: &mut VecDeque<InterStreamEvent>,
    ) {
    }
}

/// 四协议共享 SSE 流驱动器：统一管理 `FrameTap`、`done` 门闩、`pending_events` 队列、`Event::Open` 与网络错误映射。
pub struct SseStreamer<H> {
    inner: EventSourceStream,
    options: StreamerOptions,
    captured_data: StreamerCapturedData,
    pending_events: VecDeque<InterStreamEvent>,
    done: bool,
    handler: H,
}

impl<H: SseHandler + Default> SseStreamer<H> {
    pub fn new(
        inner: EventSourceStream,
        model_iden: ModelIden,
        options_set: ChatOptionsSet<'_, '_>,
    ) -> Self {
        let frame_tap = new_frame_tap(&model_iden, &options_set);
        Self {
            inner: inner.with_frame_tap(frame_tap),
            options: StreamerOptions::new(model_iden, options_set),
            captured_data: Default::default(),
            pending_events: VecDeque::new(),
            done: false,
            handler: H::default(),
        }
    }

    pub fn frame_tap(&self) -> Option<FrameTap> {
        self.inner.frame_tap()
    }
}

impl<H: SseHandler> SseStreamer<H> {
    fn pop_pending(&mut self) -> Option<InterStreamEvent> {
        let ev = self.pending_events.pop_front()?;
        if matches!(ev, InterStreamEvent::End(_)) {
            self.done = true;
        }
        Some(ev)
    }
}

impl<H: SseHandler> futures::Stream for SseStreamer<H> {
    type Item = Result<InterStreamEvent>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        if let Some(ev) = this.pop_pending() {
            return Poll::Ready(Some(Ok(ev)));
        }
        while let Poll::Ready(item) = Pin::new(&mut this.inner).poll_next(cx) {
            match item {
                Some(Ok(Event::Open)) => return Poll::Ready(Some(Ok(InterStreamEvent::Start))),
                Some(Ok(Event::Message(msg))) => {
                    if let Err(err) = this.handler.on_message(
                        msg,
                        &this.options,
                        &mut this.captured_data,
                        &mut this.pending_events,
                    ) {
                        this.done = true;
                        return Poll::Ready(Some(Err(err)));
                    }
                    if let Some(ev) = this.pop_pending() {
                        return Poll::Ready(Some(Ok(ev)));
                    }
                }
                Some(Err(err)) => {
                    tracing::error!("SSE stream error ({}): {err}", this.options.model_iden.model_name);
                    return Poll::Ready(Some(Err(this.options.web_stream_err(err))));
                }
                None => {
                    this.handler
                        .on_eof(&this.options, &mut this.captured_data, &mut this.pending_events);
                    if let Some(ev) = this.pop_pending() {
                        return Poll::Ready(Some(Ok(ev)));
                    }
                    this.done = true;
                    return Poll::Ready(None);
                }
            }
        }
        Poll::Pending
    }
}

/// 统一构建四协议的 `ChatStreamResponse`（消除 4 处重复 `EventSourceStream` + `FrameTap` 装配）。
pub fn to_chat_stream_from_sse<H: SseHandler + Default>(
    model_iden: ModelIden,
    reqwest_builder: StreamRequest,
    options_set: ChatOptionsSet<'_, '_>,
) -> Result<ChatStreamResponse> {
    let streamer = SseStreamer::<H>::new(
        EventSourceStream::new(reqwest_builder),
        model_iden.clone(),
        options_set,
    );
    let frame_tap = streamer.frame_tap();
    let stream = ChatStream::from_inter_stream(streamer).with_frame_tap(frame_tap);
    Ok(ChatStreamResponse { stream })
}

/// 将流式累积的工具调用参数 JSON 文本规范化为 `serde_json::Value`。
pub fn parse_tool_args_json(raw: &Value) -> Value {
    match raw {
        Value::String(s) if s.is_empty() => Value::Object(serde_json::Map::new()),
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| raw.clone()),
        other => other.clone(),
    }
}

/// 为 OpenAI Chat / Responses 请求注入显式 prompt cache 选项。
pub fn insert_openai_prompt_cache_options(
    payload: &mut Value,
    ttl: Option<&str>,
) -> Result<()> {
    let mut prompt_cache_options = serde_json::json!({"mode": "explicit"});
    if let Some(ttl) = ttl {
        prompt_cache_options["ttl"] = serde_json::json!(ttl);
    }
    payload.x_insert("prompt_cache_options", prompt_cache_options)?;
    Ok(())
}

/// 保留基础 URL 原始查询参数并拼接服务端点后缀（供 OpenAI Chat / Responses 共用）。
pub fn join_service_url(default_endpoint: Endpoint, suffix: &str) -> Result<String> {
    let base_url = default_endpoint.base_url();
    let parsed = reqwest::Url::parse(base_url)
        .map_err(|err| Error::Internal(format!("Cannot parse url: {base_url}. Cause:\n{err}")))?;
    let original_query_params = parsed.query().map(str::to_owned);
    let mut full_url = parsed.join(suffix).map_err(|err| {
        Error::Internal(format!(
            "Cannot join suffix '{suffix}' for url: {base_url}. Cause:\n{err}"
        ))
    })?;
    full_url.set_query(original_query_params.as_deref());
    Ok(full_url.to_string())
}

/// 写入 OpenAI Chat / Responses 通用的 `prompt_cache_key` 与 `prompt_cache_retention` 字段。
/// `send_retention` 只在原生 Responses 目标（官方端点）为真；portable 网关会拒绝
/// `prompt_cache_retention`，Chat Completions 亦非原生 Responses 目标。
pub fn insert_openai_prompt_cache(
    payload: &mut Value,
    explicit_cache_required: bool,
    options_set: &ChatOptionsSet<'_, '_>,
    send_retention: bool,
) -> Result<()> {
    if let Some(prompt_cache_key) = options_set.prompt_cache_key() {
        payload.x_insert("prompt_cache_key", prompt_cache_key)?;
    }
    if send_retention
        && !explicit_cache_required
        && let Some(cache_control) = options_set.cache_control()
    {
        let prompt_cache_retention = match cache_control {
            CacheControl::Memory | CacheControl::Ephemeral => Some("in_memory"),
            CacheControl::Ephemeral24h => Some("24h"),
            CacheControl::Ephemeral5m | CacheControl::Ephemeral1h => None,
        };
        if let Some(retention) = prompt_cache_retention {
            payload.x_insert("prompt_cache_retention", retention)?;
        }
    }
    Ok(())
}

/// OpenAI Chat / Responses 共用：向最后一个匹配类型的规范内容块写入显式 `prompt_cache_breakpoint`。
pub fn apply_openai_cache_breakpoint(content: &mut [Value], allowed_types: &[&str]) -> Result<()> {
    let Some(content_block) = content.iter_mut().rev().find(|value| {
        value
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| allowed_types.contains(&t))
    }) else {
        return Ok(());
    };
    content_block.x_insert("prompt_cache_breakpoint", serde_json::json!({"mode": "explicit"}))?;
    Ok(())
}

/// 递归合并 JSON 对象字段，避免 `extra_body` 中的嵌套配置（如 Gemini `generationConfig.thinkingConfig`、
/// Anthropic `output_config` 或 OpenAI Responses `reasoning`）把同级字段（如 `includeThoughts`、`maxOutputTokens`）浅覆盖清空。
pub fn deep_merge_json(dst: &mut serde_json::Value, src: serde_json::Value) -> Result<()> {
    use serde_json::Value;
    if src.is_null() {
        return Ok(());
    }
    match (dst, src) {
        (Value::Object(dst_map), Value::Object(src_map)) => {
            for (k, v) in src_map {
                match dst_map.get_mut(&k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        deep_merge_json(existing, v)?;
                    }
                    _ => {
                        dst_map.insert(k, v);
                    }
                }
            }
            Ok(())
        }
        (target, other) if !other.is_object() => {
            *target = other;
            Ok(())
        }
        _ => Err(Error::Internal(
            "extra_body 合并失败：目标载荷与附加配置类型不匹配".into(),
        )),
    }
}

/// Shared stream-error extraction: pull the `error` body out of a chunk.
pub(crate) fn take_stream_error(message_data: &mut Value, model_iden: &ModelIden) -> Option<Error> {
    let error_body = message_data.as_object_mut()?.remove("error")?;
    Some(Error::ChatResponse {
        model_iden: model_iden.clone(),
        body: error_body,
    })
}

pub(crate) fn usage_has_token_counts(usage: &crate::chat::Usage) -> bool {
    usage.prompt_tokens.is_some()
        || usage.completion_tokens.is_some()
        || usage.total_tokens.is_some()
        || usage.prompt_tokens_details.is_some()
        || usage.completion_tokens_details.is_some()
}
