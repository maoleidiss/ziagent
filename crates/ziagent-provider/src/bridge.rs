use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use crate::adapter::AdapterKind;
use crate::chat::{
    self as sdk, ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, ContentPart,
    MessageContent,
};
use crate::resolver::{AuthData, Endpoint};
use crate::{Client, ModelIden, ServiceTarget};
use serde_json::{Value, json};
use ziagent_core::completion::{
    CompletionIntegrity, CompletionRequest, CompletionResponse, Effort, FinishReason,
    ProviderCapabilities, Reasoning, Usage,
};
use ziagent_core::effect::{self, Answered, EffectKind, FamilyDescriptor, HandlerDescriptor};
use ziagent_core::error::{ErrorKind, ErrorReport};
use ziagent_core::message::{
    AssistantContent, Message, Opaque, Origin, ToolFunction, ToolName, UserContent,
};
use ziagent_core::serve::{Dispatch, Reply, Serve};
use ziagent_core::streaming::{Item, Part, PartKind, Relayed, StreamEvent};

use crate::{ConfigError, ModelConfig, Protocol};

#[derive(Clone)]
pub(crate) struct ProviderHandler {
    config: ModelConfig,
    client: Client,
    target: ServiceTarget,
    handle: tokio::runtime::Handle,
    downgraded_long_cache: Arc<AtomicBool>,
    downgraded_cache_retention: Arc<AtomicBool>,
    downgraded_cache_key: Arc<AtomicBool>,
    downgraded_eager_tools: Arc<AtomicBool>,
    downgraded_images: Arc<AtomicBool>,
    downgraded_audio: Arc<AtomicBool>,
    downgraded_video: Arc<AtomicBool>,
    downgraded_documents: Arc<AtomicBool>,
    /// 上游明确拒绝 reasoning.effort 后学到的档位上限（rank；7=省略档位，255=未学到）。
    learned_effort_cap: Arc<std::sync::atomic::AtomicU8>,
    prefix_hashes: Arc<std::sync::Mutex<std::collections::HashMap<String, (String, bool, u8)>>>,
}

fn is_eager_streaming_rejection(err: &ErrorReport) -> bool {
    if !matches!(err.http_status, Some(400 | 422)) || err.is_context_overflow() {
        return false;
    }
    let msg = err.message.to_ascii_lowercase();
    msg.contains("eager_input_streaming") || msg.contains("fine-grained-tool-streaming")
}

fn static_prefix_hash(chat: &ChatRequest) -> String {
    let mut buf = Vec::with_capacity(4096);
    if let Some(system) = &chat.system {
        buf.extend_from_slice(b"S:");
        buf.extend_from_slice(system.as_bytes());
    }
    for msg in &chat.messages {
        if matches!(msg.role, sdk::ChatRole::System) {
            buf.extend_from_slice(b"|M:");
            for text in msg.content.texts() {
                buf.extend_from_slice(text.as_bytes());
            }
        }
    }
    if let Some(tools) = &chat.tools {
        for tool in tools {
            buf.extend_from_slice(b"|T:");
            buf.extend_from_slice(format!("{:?}", tool.name).as_bytes());
            if let Some(desc) = &tool.description {
                buf.push(b':');
                buf.extend_from_slice(desc.as_bytes());
            }
            if let Some(schema) = &tool.schema {
                buf.push(b':');
                write_canonical_json(&mut buf, schema);
            }
        }
    }
    let hex = ziagent_core::tool::content_hash(&buf).0;
    hex.get(..16).unwrap_or(&hex).to_owned()
}

/// 零克隆流式规范化 JSON 写入（按键排序），替代每轮请求递归深拷贝整棵 Schema 树。
fn write_canonical_json(buf: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Object(map) => {
            buf.push(b'{');
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    buf.push(b',');
                }
                let _ = serde_json::to_writer(&mut *buf, k);
                buf.push(b':');
                write_canonical_json(buf, &map[k]);
            }
            buf.push(b'}');
        }
        Value::Array(items) => {
            buf.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    buf.push(b',');
                }
                write_canonical_json(buf, item);
            }
            buf.push(b']');
        }
        other => {
            let _ = serde_json::to_writer(&mut *buf, other);
        }
    }
}

fn is_cache_key_rejection(err: &ErrorReport) -> bool {
    if !matches!(err.http_status, Some(400 | 422)) || err.is_context_overflow() {
        return false;
    }
    // 只检查实际报错的字段，不能让回显的请求体或另一条校验错误永久禁用缓存键。
    let body = err.provider_response_body().unwrap_or(&err.message);
    let rejected = |s: &str| {
        ["unknown parameter", "unknown_parameter", "unknown field", "unrecognized", "unsupported",
         "not supported", "not permitted", "extra_forbidden", "unexpected keyword", "不支持"]
            .iter().any(|marker| s.contains(marker))
    };
    let mentions_key = |s: &str| {
        s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|part| part == "prompt_cache_key")
    };
    let body = body.to_ascii_lowercase();
    let Ok(doc) = serde_json::from_str::<Value>(&body) else {
        return body.lines().any(|s| mentions_key(s) && rejected(s));
    };
    let check = |item: &Value| {
        let msg = item
            .as_str()
            .or_else(|| item["message"].as_str())
            .or_else(|| item["msg"].as_str())
            .unwrap_or("");
        let param = item["param"].as_str().or_else(|| item["loc"].as_array()?.last()?.as_str());
        param.map_or_else(|| mentions_key(msg), |p| p == "prompt_cache_key")
            && (rejected(msg)
                || item["code"].as_str().is_some_and(rejected)
                || item["type"].as_str().is_some_and(rejected))
    };
    let error = doc.get("error").or_else(|| doc.get("detail")).unwrap_or(&doc);
    match error.as_array() {
        Some(items) => items.iter().any(check),
        None => check(error),
    }
}

fn is_long_cache_rejection(err: &ErrorReport) -> bool {
    if err.http_status != Some(400) || err.is_context_overflow() {
        return false;
    }
    let msg = err.message.to_ascii_lowercase();
    msg.contains("ttl")
        || msg.contains("prompt_cache_retention")
        || msg.contains("cache_control")
        || msg.contains("retention")
        || msg.contains("ephemeral")
}

fn is_official_endpoint(config: &ModelConfig) -> bool {
    url::Url::parse(&config.base_url).ok().is_some_and(|u| {
        matches!(
            u.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("generativelanguage.googleapis.com" | "api.anthropic.com" | "api.openai.com")
        )
    })
}

fn highest_declared_effort(levels: &[Effort]) -> Option<Effort> {
    [
        Effort::Ultra,
        Effort::Max,
        Effort::XHigh,
        Effort::High,
        Effort::Medium,
        Effort::Low,
        Effort::Minimal,
    ]
    .into_iter()
    .find(|candidate| levels.contains(candidate))
}

fn anthropic_model_max_tokens_u32(
    cap: crate::adapter::adapters::anthropic::AnthropicMaxTokens,
) -> u32 {
    use crate::adapter::adapters::anthropic::AnthropicMaxTokens;
    match cap {
        AnthropicMaxTokens::Tokens4K => 4_096,
        AnthropicMaxTokens::Tokens8K => 8_192,
        AnthropicMaxTokens::Tokens32K => 32_000,
        AnthropicMaxTokens::Tokens64K => 64_000,
        AnthropicMaxTokens::Tokens128K => 128_000,
    }
}

fn openai_official_max_effort(model: &str) -> Effort {
    let lower = model.trim().to_ascii_lowercase();
    let clean = lower.rsplit("::").next().unwrap_or(&lower);
    if clean.contains("codex-max")
        || clean.contains("-max")
        || clean.starts_with("gpt-5.2")
        || clean.starts_with("gpt-5.3")
        || clean.starts_with("gpt-5.4")
        || clean.starts_with("gpt-5.5")
        || clean.starts_with("gpt-5.6")
        || clean.starts_with("gpt-6")
    {
        Effort::XHigh
    } else {
        Effort::High
    }
}

fn effort_rank(effort: Effort) -> u8 {
    match effort {
        Effort::Minimal => 0,
        Effort::Low => 1,
        Effort::Medium => 2,
        Effort::High => 3,
        Effort::XHigh => 4,
        Effort::Max => 5,
        Effort::Ultra => 6,
        _ => 6,
    }
}

fn effort_from_rank(rank: u8) -> Option<Effort> {
    match rank {
        0 => Some(Effort::Minimal),
        1 => Some(Effort::Low),
        2 => Some(Effort::Medium),
        3 => Some(Effort::High),
        4 => Some(Effort::XHigh),
        5 => Some(Effort::Max),
        6 => Some(Effort::Ultra),
        _ => None,
    }
}

/// 兼容回退的下一档（严格下降，保证回退循环有界）：Minimal 之下为省略档位。
fn next_lower_reasoning(current: Option<Reasoning>) -> Option<Reasoning> {
    let Reasoning::Effort(level) = current? else {
        return None;
    };
    match level {
        Effort::Ultra => Some(Reasoning::Effort(Effort::Max)),
        Effort::Max => Some(Reasoning::Effort(Effort::XHigh)),
        Effort::XHigh => Some(Reasoning::Effort(Effort::High)),
        Effort::High => Some(Reasoning::Effort(Effort::Medium)),
        Effort::Medium => Some(Reasoning::Effort(Effort::Low)),
        Effort::Low => Some(Reasoning::Effort(Effort::Minimal)),
        Effort::Minimal => None,
        _ => None,
    }
}

/// 上游是否明确拒绝了本次发送的 reasoning effort（400/422 且错误指向推理档位字段，
/// 或网关通用无效请求码 [400001]/MaaS 而本次确实带了档位）。
fn is_effort_rejection(err: &ErrorReport, sent: Option<Reasoning>) -> bool {
    if !matches!(sent, Some(Reasoning::Effort(_))) {
        return false;
    }
    if !matches!(err.http_status, Some(400 | 422)) || err.is_context_overflow() {
        return false;
    }
    let m = err.message.to_ascii_lowercase();
    m.contains("reasoning.effort")
        || m.contains("reasoning_effort")
        || m.contains("thinkingconfig")
        || m.contains("thinking_level")
        || m.contains("thinkinglevel")
        || m.contains("\"effort\"")
        || m.contains("400001")
        || m.contains("internal maas")
        || (m.contains("reasoning")
            && (m.contains("effort")
                || m.contains("thinking")
                || m.contains("unknown variant")
                || m.contains("未知变体")
                || m.contains("invalid value")))
}

fn effective_wire_reasoning(config: &ModelConfig, reasoning: Option<Reasoning>) -> Option<Reasoning> {
    let Some(Reasoning::Effort(level)) = reasoning else {
        return reasoning;
    };
    if !matches!(level, Effort::Ultra | Effort::Max) {
        return reasoning;
    }
    // 已声明档位：ultra/max 向下收敛到声明最高档，绝不升档（静态等价映射，非动态 effort）。
    if let Some(best) = highest_declared_effort(&config.reasoning.levels) {
        return if effort_rank(best) < effort_rank(level) {
            Some(Reasoning::Effort(best))
        } else {
            reasoning
        };
    }
    // 未声明档位：非官方端点同样绝不直传 ultra —— ultra 是本产品内部最高档语义
    // （线缆 max + 深度思考说明 overlay + 子代理策略），上游普遍只认到 max（Gemini 只认到 high）。
    // 这里投影到协议通用安全最高档；仍被拒时由流循环的 effort 兼容回退逐级降档。
    if !is_official_endpoint(config) {
        return Some(Reasoning::Effort(match config.protocol {
            Protocol::Gemini => Effort::High,
            _ => Effort::Max,
        }));
    }
    let model_lc = config.model.trim().to_ascii_lowercase();
    match config.protocol {
        Protocol::Anthropic => {
            let caps = crate::adapter::adapters::anthropic::AnthropicModel::parse(&model_lc)
                .capabilities();
            if config.reasoning.mode.as_deref() == Some("anthropic_budget")
                || !caps.supports_adaptive_thinking
            {
                let cap = anthropic_model_max_tokens_u32(caps.max_tokens);
                let budget = config
                    .reasoning
                    .budget
                    .map(|[_, hi]| hi)
                    .unwrap_or_else(|| cap.saturating_sub(4_096).min(32_000))
                    .clamp(1_024, cap.saturating_sub(4_096).max(1_024));
                Some(Reasoning::Budget { tokens: budget })
            } else {
                Some(Reasoning::Effort(Effort::Max))
            }
        }
        Protocol::OpenaiChat | Protocol::OpenaiResponses => {
            Some(Reasoning::Effort(openai_official_max_effort(&model_lc)))
        }
        Protocol::Gemini => {
            if config.reasoning.mode.as_deref() == Some("gemini_budget")
                || !crate::adapter::adapters::gemini::takes_thinking_level(&model_lc)
            {
                let budget = config.reasoning.budget.map(|[_, hi]| hi).unwrap_or(24_576);
                Some(Reasoning::Budget { tokens: budget })
            } else {
                Some(Reasoning::Effort(Effort::High))
            }
        }
    }
}

fn supports_64k_output(config: &ModelConfig) -> bool {
    let model_lc = config.model.trim().to_ascii_lowercase();
    match config.protocol {
        Protocol::Anthropic => {
            crate::adapter::adapters::anthropic::AnthropicModel::parse(&model_lc)
                .capabilities()
                .supports_adaptive_thinking
        }
        Protocol::OpenaiChat | Protocol::OpenaiResponses => {
            model_lc.contains("gpt-5")
                || model_lc.contains("o1")
                || model_lc.contains("o3")
                || model_lc.contains("o4")
        }
        Protocol::Gemini => {
            model_lc.contains("gemini-2.5")
                || model_lc.contains("gemini-3")
                || model_lc.contains("gemini-4")
        }
    }
}

fn effective_output_max_tokens(
    config: &ModelConfig,
    request_max_tokens: Option<u64>,
    reasoning: Option<Reasoning>,
) -> Option<u64> {
    if request_max_tokens.is_some() {
        return request_max_tokens;
    }
    let base = config.max_output_tokens.map(u64::from);
    match reasoning {
        Some(Reasoning::Budget { tokens }) => {
            let needed = u64::from(tokens).saturating_add(4_096);
            match base {
                Some(cur) if cur <= u64::from(tokens) => Some(needed),
                None if config.protocol == Protocol::Anthropic && tokens >= 64_000 => Some(needed),
                other => other,
            }
        }
        Some(Reasoning::Effort(level))
            if matches!(level, Effort::High | Effort::XHigh | Effort::Max | Effort::Ultra) =>
        {
            if let Some(cur) = base {
                let min_floor = if matches!(level, Effort::XHigh | Effort::Max | Effort::Ultra) {
                    64_000
                } else {
                    32_768
                };
                if cur < min_floor && supports_64k_output(config) {
                    Some(min_floor)
                } else {
                    Some(cur)
                }
            } else {
                None
            }
        }
        _ => base,
    }
}

fn should_send_session_headers(config: &ModelConfig) -> bool {
    if let Some(explicit) = config.cache.session_headers {
        return explicit;
    }
    if !config.cache.supported {
        return false;
    }
    url::Url::parse(&config.base_url).ok().is_some_and(|u| {
        !matches!(
            u.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("generativelanguage.googleapis.com" | "api.anthropic.com" | "api.openai.com")
        )
    })
}

fn invalid(reason: impl Into<String>) -> ErrorReport {
    ErrorReport::new(ErrorKind::Request, reason)
}

/// 共享 HTTP 客户端池：按 (是否本地端点, 超时秒) 缓存 `reqwest::Client`。
///
/// `Client` 本身 clone 即共享其内部连接池与 TLS 连接器（含会话缓存），
/// 因此本映射只是引用表——清空它仅释放池持有的引用。
static HTTP_CLIENT_POOL: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<(bool, u64), reqwest::Client>>,
> = std::sync::OnceLock::new();

/// 清空共享 HTTP 客户端池（映射表），连同池中 Client 持有的 TLS 会话缓存一并释放。
///
/// 只清映射表：已借出的 `Client` clone 由调用方 Arc 自然存活，正在途的请求不受影响；
/// 其 TLS 会话缓存随最后一个 clone 释放时回收。此后新请求会重新构建 Client。
pub(crate) fn clear_http_client_pool() {
    let Some(pool) = HTTP_CLIENT_POOL.get() else {
        return;
    };
    // 先在锁内摘下映射表，再于锁外释放旧表，避免持锁做 Client 析构（潜在连接回收）。
    let drained = {
        let mut guard = pool.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *guard)
    };
    drop(drained);
}

pub(crate) fn shared_http_client(
    base_url: &str,
    timeout_secs: u64,
) -> Result<reqwest::Client, ConfigError> {
    let local = url::Url::parse(base_url)
        .ok()
        .is_some_and(|url| matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1")));
    let key = (local, timeout_secs);
    let pool = HTTP_CLIENT_POOL.get_or_init(Default::default);
    if let Some(client) = pool
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .cloned()
    {
        return Ok(client);
    }
    let mut http = {
        crate::ensure_tls_provider();
        reqwest::Client::builder()
    }
    .connect_timeout(Duration::from_secs(10))
        // 空闲读下限 300s：max 推理在生成超长工具参数前可能长时间无块，120s 曾误杀在途流。
        .read_timeout(Duration::from_secs(timeout_secs.max(300)))
        // 强制 HTTP/1.1：实测确认（隔离复现）某些网关/代理会在同一 HTTP/2 连接上
        // 并发同会话流时整条连接无 TLS close_notify 地掐断，多路复用的所有流同时
        // 报“error decoding response body”；HTTP/1.1 每流一条连接互不牵连。
        // 模型流式请求以长连接 SSE 为主，多路复用收益可忽略，隔离性更重要。
        .http1_only()
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(20))
        // 有限空闲复用：每主机保留至多 4 条空闲连接、空闲 30 秒回收。
        // 2026-12-17 实测复盘：完全禁用复用后每条请求都新建 TLS 连接，1214 经 Go 网关
        // 时握手 EOF/连接超时/被重置的失败全部落在建连期，且首字抖动显著（真实复现 A/B：
        // 复用组首字中位快约三成、最大值从 6.8s 降至 2.1s）；并发流在 HTTP/1.1 下仍各自
        // 独立连接、不共享命运，30 秒空闲窗与闲时清池共同限制半死连接被复用的窗口。
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(30))
        .gzip(true);
    if local {
        http = http.no_proxy();
    }
    let built = http
        .build()
        .map_err(|_| ConfigError::Invalid("无法创建模型 HTTP 客户端".into()))?;
    let mut guard = pool
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.len() >= 8 {
        guard.clear();
    }
    Ok(guard.entry(key).or_insert(built).clone())
}

pub(crate) async fn preconnect_model_config(config: &ModelConfig) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    let endpoint = config.endpoint();
    let Ok(parsed) = url::Url::parse(&endpoint) else {
        return;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return;
    }
    let Some(host) = parsed.host_str() else {
        return;
    };
    if matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return;
    }
    let key = format!(
        "{}://{}:{}",
        parsed.scheme(),
        host,
        parsed.port_or_known_default().unwrap_or(443)
    );
    static LAST_PRECONNECT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let cache = LAST_PRECONNECT.get_or_init(Default::default);
    {
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if let Some(prev) = guard.get(&key)
            && now.duration_since(*prev) < Duration::from_secs(20)
        {
            return;
        }
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(key, now);
    }
    if let Ok(http) = shared_http_client(&config.base_url, config.timeout_secs) {
        let _ = http
            .head(&endpoint)
            .header("Accept-Encoding", "identity")
            .timeout(Duration::from_secs(4))
            .send()
            .await;
    }
}

struct DiagnosticFrameSink {
    identity: Value,
}

impl crate::chat::ChatFrameSink for DiagnosticFrameSink {
    fn on_open(&self, _ctx: &crate::chat::FrameCtx, meta: crate::chat::HttpOpenMeta<'_>) {
        ziagent_core::telemetry::diagnostic::event(
            "model.headers",
            json!({
                "request": self.identity,
                "status": meta.status,
                "http_version": meta.version,
                "ttfb_ms": (meta.ttfb_us as f64 / 10.0).round() / 100.0,
                "content_encoding": meta.content_encoding,
            }),
        );
    }

    fn on_frame(&self, _ctx: &crate::chat::FrameCtx, frame: crate::chat::RawFrameRef<'_>) {
        if frame.index == 0 {
            ziagent_core::telemetry::diagnostic::event(
                "model.first_frame",
                json!({
                    "request": self.identity,
                    "elapsed_us": frame.elapsed_us,
                    "elapsed_ms": (frame.elapsed_us as f64 / 10.0).round() / 100.0,
                }),
            );
        }
    }
}

impl ProviderHandler {
    pub(crate) fn new(
        config: ModelConfig,
        handle: tokio::runtime::Handle,
    ) -> Result<Self, ConfigError> {
        let http = shared_http_client(&config.base_url, config.timeout_secs)?;
        let kind = match config.protocol {
            Protocol::Gemini => AdapterKind::Gemini,
            Protocol::OpenaiChat => AdapterKind::OpenAI,
            Protocol::OpenaiResponses => AdapterKind::OpenAIResp,
            Protocol::Anthropic => AdapterKind::Anthropic,
        };
        let target = ServiceTarget {
            endpoint: Endpoint::from_owned(config.endpoint()),
            auth: AuthData::Key(config.api_key()?),
            model: ModelIden::new(kind, config.model.clone()),
        };
        let client = Client::from_reqwest(http);
        Ok(Self {
            config,
            client,
            target,
            handle,
            downgraded_long_cache: Arc::new(AtomicBool::new(false)),
            downgraded_cache_retention: Arc::new(AtomicBool::new(false)),
            downgraded_cache_key: Arc::new(AtomicBool::new(false)),
            downgraded_eager_tools: Arc::new(AtomicBool::new(false)),
            downgraded_images: Arc::new(AtomicBool::new(false)),
            downgraded_audio: Arc::new(AtomicBool::new(false)),
            downgraded_video: Arc::new(AtomicBool::new(false)),
            downgraded_documents: Arc::new(AtomicBool::new(false)),
            learned_effort_cap: Arc::new(std::sync::atomic::AtomicU8::new(u8::MAX)),
            prefix_hashes: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        })
    }

    fn media_policy(&self) -> crate::media_compat::MediaPolicy {
        crate::media_compat::MediaPolicy::new(
            self.config.image_input != Some(false) && !self.downgraded_images.load(Ordering::Relaxed),
            self.config
                .audio_input
                .unwrap_or(matches!(
                    self.config.protocol,
                    Protocol::Gemini | Protocol::OpenaiChat
                ))
                && !self.downgraded_audio.load(Ordering::Relaxed),
            self.config
                .video_input
                .unwrap_or(matches!(
                    self.config.protocol,
                    Protocol::Gemini | Protocol::OpenaiChat
                ))
                && !self.downgraded_video.load(Ordering::Relaxed),
            self.config
                .pdf_input
                .unwrap_or(true)
                && !self.downgraded_documents.load(Ordering::Relaxed),
        )
    }

    fn origin(&self) -> Origin {
        Origin::new(
            self.config.protocol.api().to_owned(),
            self.config.catalog_id.as_deref().unwrap_or("configured"),
            self.config.model.clone(),
        )
    }

    /// 已声明/官方收敛之上再叠加“上游拒绝后学到的上限”（7=省略档位）。
    fn effective_wire_reasoning_capped(&self, reasoning: Option<Reasoning>) -> Option<Reasoning> {
        let eff = effective_wire_reasoning(&self.config, reasoning);
        let cap = self.learned_effort_cap.load(Ordering::Relaxed);
        if cap == u8::MAX {
            return eff;
        }
        if cap >= 7 {
            return None;
        }
        match eff {
            Some(Reasoning::Effort(level)) if effort_rank(level) > cap => {
                effort_from_rank(cap).map(Reasoning::Effort)
            }
            other => other,
        }
    }

    fn options_with_agent(
        &self,
        request: &CompletionRequest,
        agent_id: Option<&str>,
    ) -> Result<ChatOptions, ErrorReport> {
        let mut options = ChatOptions::default()
            .with_capture_usage(true)
            .with_capture_content(true)
            .with_capture_tool_calls(true)
            .with_capture_reasoning_content(true);
        let effective_reasoning = self.effective_wire_reasoning_capped(request.options.reasoning);
        if let Some(tokens) =
            effective_output_max_tokens(&self.config, request.max_tokens, effective_reasoning)
        {
            options = options.with_max_tokens(
                u32::try_from(tokens).map_err(|_| invalid("输出预算超出适配器范围"))?,
            );
        }
        if let Some(temperature) = request.temperature {
            options = options.with_temperature(temperature);
        }
        if self.config.cache.supported
            && matches!(self.config.protocol, Protocol::OpenaiChat | Protocol::OpenaiResponses)
            && !self.downgraded_cache_key.load(Ordering::Relaxed)
        {
            options.prompt_cache_key = request.options.cache_key.clone();
        }
        if should_send_session_headers(&self.config) {
            fn clean(s: Option<&str>) -> Option<&str> {
                s.map(str::trim).filter(|v| !v.is_empty())
            }
            let parent_id = clean(request.options.parent_cache_key.as_deref());
            let agent_clean = clean(agent_id);
            let session_id = match (parent_id, agent_clean) {
                (Some(_), Some(aid)) => Some(aid),
                _ => clean(request.options.cache_key.as_deref()).or(agent_clean),
            };
            if let Some(sid) = session_id {
                let mut hdrs = crate::Headers::from(("X-Session-Id", sid));
                if let Some(pid) = parent_id.filter(|&pid| pid != sid) {
                    hdrs.merge(("X-Parent-Session-Id", pid));
                }
                options.extra_headers = Some(hdrs);
            }
        }
        let mut wire = self
            .config
            .reasoning
            .wire(self.config.protocol, effective_reasoning)
            .map_err(|e| invalid(e.to_string()))?;
        if self.config.cache.supported
            && self.config.cache.prompt_cache_options
            && matches!(
                self.config.protocol,
                Protocol::OpenaiChat | Protocol::OpenaiResponses
            )
        {
            wire["prompt_cache_options"] = json!({"mode":"explicit"});
        }
        if !self.config.cache.supported
            && request
                .options
                .cache
                .is_some_and(|c| c != ziagent_core::completion::CacheRetention::None)
        {
            return Err(invalid("该模型配置未声明缓存支持"));
        }
        if wire.as_object().is_some_and(|o| !o.is_empty()) {
            options = options.with_extra_body(wire);
        }
        if self.config.cache.supported
            && matches!(
                self.config.protocol,
                Protocol::OpenaiChat | Protocol::OpenaiResponses
            )
            && request
                .options
                .cache
                .is_some_and(|c| c != ziagent_core::completion::CacheRetention::None)
        {
            options = options.with_cache_control(sdk_cache_control(
                self.config.protocol.api(),
                request.options.cache,
            ));
        }
        if let Some(parallel) = request.options.parallel_tool_calls
            && matches!(
                self.config.protocol,
                Protocol::OpenaiChat | Protocol::OpenaiResponses
            )
        {
            options = options.with_parallel_tool_calls(parallel);
        }
        if let Some(choice) = &request.tool_choice {
            options = options.with_tool_choice(match choice {
                ziagent_core::message::ToolChoice::Auto => sdk::ToolChoice::Auto,
                ziagent_core::message::ToolChoice::None => sdk::ToolChoice::None,
                ziagent_core::message::ToolChoice::Required => sdk::ToolChoice::Required,
                ziagent_core::message::ToolChoice::Specific { function_names }
                    if function_names.len() == 1 =>
                {
                    sdk::ToolChoice::tool(function_names[0].as_str())
                }
                _ => return Err(invalid("此工具选择方式尚未支持")),
            });
        }
        Ok(options)
    }

    /// Track static-prefix drift per cache key; returns whether the
    /// previous request for this key hit the KV cache with the same prefix.
    fn track_prefix_drift(&self, cache_key: &str, prefix_hash: &str, identity: &Value) -> bool {
        let mut guard = self
            .prefix_hashes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= 64 && !guard.contains_key(cache_key) {
            guard.clear();
        }
        let mut prior_hit = false;
        // A new serialized prefix starts a new cache lineage. Carrying the old
        // low-hit streak across it can emit a false collapse after only two
        // requests on the new prefix.
        let streak = guard
            .get(cache_key)
            .filter(|entry| entry.0 == prefix_hash)
            .map(|entry| entry.2)
            .unwrap_or(0);
        if let Some((prev, hit, _)) = guard.insert(cache_key.to_owned(), (prefix_hash.to_owned(), false, streak)) {
            if prev != prefix_hash {
                tracing::warn!(
                    cache_key,
                    previous_prefix_hash = %prev,
                    current_prefix_hash = %prefix_hash,
                    "kv_prefix_drift: static tools/system prefix changed mid-session"
                );
                ziagent_core::telemetry::diagnostic::event(
                    "model.prefix_drift",
                    json!({
                        "request": identity,
                        "cache_key": cache_key,
                        "previous": prev,
                        "current": prefix_hash,
                    }),
                );
            } else {
                prior_hit = hit;
                if hit && let Some(entry) = guard.get_mut(cache_key) {
                    entry.1 = true;
                }
            }
        }
        prior_hit
    }

    fn record_prefix_usage(
        &self,
        cache_key: &str,
        prefix_hash: &str,
        input_tokens: u64,
        cached_tokens: u64,
    ) -> Option<u8> {
        let mut prefixes = self
            .prefix_hashes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // 并发旧请求可能在前缀漂移后才结束，不得污染新前缀的命中标记、计数或诊断。
        let entry = prefixes
            .get_mut(cache_key)
            .filter(|entry| entry.0 == prefix_hash)?;
        entry.1 |= cached_tokens > 0;
        entry.2 = cache_collapse_streak(entry.2, input_tokens, cached_tokens);
        Some(entry.2)
    }

    async fn stream(
        &self,
        request: &CompletionRequest,
        tx: &async_channel::Sender<Result<Relayed, ErrorReport>>,
        identity: &Value,
    ) -> Result<(), ErrorReport> {
        let mut adjusted: Option<CompletionRequest> = None;
        if self.downgraded_cache_retention.load(Ordering::Relaxed)
            && request.options.cache.is_some_and(|c| {
                c != ziagent_core::completion::CacheRetention::None
            })
        {
            // 网关已拒绝过 retention（portable 路由）：本 handler 生命周期内停发缓存保留。
            let mut copy = request.clone();
            copy.options.cache = Some(ziagent_core::completion::CacheRetention::None);
            adjusted = Some(copy);
        } else if request.options.cache == Some(ziagent_core::completion::CacheRetention::Long)
            && self.downgraded_long_cache.load(Ordering::Relaxed)
        {
            let mut copy = request.clone();
            copy.options.cache = Some(ziagent_core::completion::CacheRetention::Short);
            adjusted = Some(copy);
        }
        let eff_req = adjusted.as_ref().unwrap_or(request);
        let mut chat = to_request_with_policy(
            eff_req,
            &self.origin(),
            self.media_policy(),
            self.config.cache.supported,
        )?;
        // Prefix-drift detection only applies when a cache_key scopes the
        // session; without one, skip the canonical serialization of the
        // whole tools/system prefix on every request.
        let tracked_key = eff_req.options.cache_key.as_deref().filter(|_| self.config.cache.supported);
        let prefix_hash = tracked_key.map(|_| static_prefix_hash(&chat)).unwrap_or_default();
        let prior_hit = match tracked_key {
            Some(cache_key) => self.track_prefix_drift(cache_key, &prefix_hash, identity),
            None => false,
        };
        let agent_id = identity.get("agent_id").and_then(Value::as_str);
        let mut options = self.options_with_agent(eff_req, agent_id)?;
        let started_at = std::time::Instant::now();
        if ziagent_core::telemetry::diagnostic::enabled() {
            options = options.with_raw_frame_sink(DiagnosticFrameSink {
                identity: identity.clone(),
            });
        }
        ziagent_core::telemetry::diagnostic::event(
            "model.prepare",
            json!({
                "request": identity,
                "messages": chat.messages.len(),
                "tools": chat.tools.as_ref().map_or(0, Vec::len),
                "prefix_hash": prefix_hash,
                "cache_key": eff_req.options.cache_key,
                "parent_cache_key": eff_req.options.parent_cache_key,
                "session_headers": should_send_session_headers(&self.config),
                "reasoning": eff_req.options.reasoning,
                "wire_extra_body": options.extra_body,
            }),
        );
        let mut cur_req_owned: Option<CompletionRequest> = None;
        let (mut stream, mut pending_first) = {
            let mut attempt = 0u8;
            loop {
                attempt += 1;
                // 请求重建会重新附加 eager_input_streaming，必须在每次送出前应用兼容策略。
                let mut sent_eager = false;
                if self.config.protocol == Protocol::Anthropic
                    && let Some(tools) = chat.tools.as_mut()
                {
                    let disabled = self.downgraded_eager_tools.load(Ordering::Relaxed);
                    for t in tools {
                        if disabled {
                            t.eager_input_streaming = None;
                        }
                        sent_eager |= t.eager_input_streaming == Some(true);
                    }
                }
                let media_flags = crate::media_compat::chat_media_flags(&chat);
                let res = self
                    .client
                    .exec_chat_stream(
                        self.target.clone(),
                        std::mem::take(&mut chat),
                        Some(&options),
                    )
                    .await
                    .map_err(sdk_error);
                let err: ErrorReport = match res {
                    Ok(mut resp) => {
                        ziagent_core::telemetry::diagnostic::event("model.stream_created", identity.clone());
                        match resp.stream.next().await {
                            Some(Ok(evt)) => break (resp.stream, Some(evt)),
                            Some(Err(err)) => sdk_error(err),
                            None => break (resp.stream, None),
                        }
                    }
                    Err(err) => err,
                };
                match err {
                    // 转发端不认请求体缓存键：只撤下这个字段，保留会话头、断点和推理参数。
                    err if attempt < 5 && options.prompt_cache_key.is_some() && is_cache_key_rejection(&err) => {
                        self.downgraded_cache_key.store(true, Ordering::Relaxed);
                        options.prompt_cache_key = None;
                    }
                    err if attempt < 5 && cur_req_owned.as_ref().unwrap_or(eff_req).options.cache == Some(ziagent_core::completion::CacheRetention::Long) && is_long_cache_rejection(&err) => {
                        self.downgraded_long_cache.store(true, Ordering::Relaxed);
                        let mut fallback = cur_req_owned.take().unwrap_or_else(|| eff_req.clone());
                        fallback.options.cache = Some(ziagent_core::completion::CacheRetention::Short);
                        options = self.options_with_agent(&fallback, agent_id)?;
                        if ziagent_core::telemetry::diagnostic::enabled() {
                            options = options.with_raw_frame_sink(DiagnosticFrameSink { identity: identity.clone() });
                        }
                        cur_req_owned = Some(fallback);
                    }
                    err if attempt < 5 && matches!(self.config.protocol, Protocol::OpenaiChat | Protocol::OpenaiResponses) && cur_req_owned.as_ref().unwrap_or(eff_req).options.cache == Some(ziagent_core::completion::CacheRetention::Short) && is_long_cache_rejection(&err) => {
                        self.downgraded_cache_retention.store(true, Ordering::Relaxed);
                        let mut fallback = cur_req_owned.take().unwrap_or_else(|| eff_req.clone());
                        fallback.options.cache = Some(ziagent_core::completion::CacheRetention::None);
                        options = self.options_with_agent(&fallback, agent_id)?;
                        if ziagent_core::telemetry::diagnostic::enabled() {
                            options = options.with_raw_frame_sink(DiagnosticFrameSink { identity: identity.clone() });
                        }
                        cur_req_owned = Some(fallback);
                    }
                    err if attempt < 5 && sent_eager && is_eager_streaming_rejection(&err) => {
                        self.downgraded_eager_tools.store(true, Ordering::Relaxed);
                    }
                    err if attempt < 8 && is_effort_rejection(&err, self.effective_wire_reasoning_capped(cur_req_owned.as_ref().unwrap_or(eff_req).options.reasoning)) => {
                        // 上游明确拒绝推理档位（含 [400001] MaaS 通用拒绝）：同轮逐级降档重试并记住上限，
                        // 避免用户选 ultra/max 时整轮硬失败；诊断事件可追踪（model.effort_downgrade）。
                        let sent = self.effective_wire_reasoning_capped(cur_req_owned.as_ref().unwrap_or(eff_req).options.reasoning);
                        let lower = next_lower_reasoning(sent);
                        let cap = match lower {
                            Some(Reasoning::Effort(l)) => effort_rank(l),
                            _ => 7,
                        };
                        self.learned_effort_cap.store(cap, Ordering::Relaxed);
                        ziagent_core::telemetry::diagnostic::event(
                            "model.effort_downgrade",
                            json!({"request": identity, "from": sent, "to": lower, "http_status": err.http_status}),
                        );
                        let mut fallback = cur_req_owned.take().unwrap_or_else(|| eff_req.clone());
                        fallback.options.reasoning = lower;
                        options = self.options_with_agent(&fallback, agent_id)?;
                        if ziagent_core::telemetry::diagnostic::enabled() {
                            options = options.with_raw_frame_sink(DiagnosticFrameSink { identity: identity.clone() });
                        }
                        cur_req_owned = Some(fallback);
                    }
                    err if attempt < 5 && let Some(kind) = crate::media_compat::detect_media_rejection_flags(&err, media_flags) => {
                        use crate::media_compat::MediaDowngradeKind;
                        match kind {
                            MediaDowngradeKind::Images => self.downgraded_images.store(true, Ordering::Relaxed),
                            MediaDowngradeKind::Audio => self.downgraded_audio.store(true, Ordering::Relaxed),
                            MediaDowngradeKind::Video => self.downgraded_video.store(true, Ordering::Relaxed),
                            MediaDowngradeKind::Documents => self.downgraded_documents.store(true, Ordering::Relaxed),
                        }
                    }
                    err => return Err(err),
                }
                chat = to_request_with_policy(
                    cur_req_owned.as_ref().unwrap_or(eff_req),
                    &self.origin(),
                    self.media_policy(),
                    self.config.cache.supported,
                )?;
            }
        };
        let (mut text, mut open) = (String::new(), false);
        let mut reasoning = String::new();
        let mut reasoning_part = None;
        let mut next_part = 1u32;
        let mut plans = std::collections::HashMap::<String, Part>::new();
        let mut completed_calls = std::collections::HashSet::<String>::new();
        let mut completed_tool_calls: Vec<AssistantContent> = Vec::new();
        let mut ended = false;
        let mut first = true;
        let mut first_data = false;
        // 停顿观测：相邻事件间隔超过 60 秒时记一条诊断（仅诊断开关开启时落盘），
        // 便于区分“网关在沉默思考”与“连接已被中间层掉死”。
        let mut last_event_at = std::time::Instant::now();
        let mut first_gap = true;
        loop {
            let event = if let Some(evt) = pending_first.take() {
                evt
            } else {
                let Some(next) = stream.next().await else {
                    break;
                };
                match next {
                    Ok(evt) => evt,
                    Err(e) => {
                        // 流中途断裂：只要已收到非空文本或已完整结算的工具调用，就保住本轮成果
                        // 直接收尾（未完成的工具调用片段丢弃不执行）；什么都不剩才交给运行时重试。
                        if !completed_tool_calls.is_empty() || !text.trim().is_empty() {
                            break;
                        }
                        let mut report = sdk_error(e);
                        // 保留 SSE 内显式限流等服务端错误码；只给实际断流走快速重连。
                        if first_data && report.provider_response.is_none() && report.is_retryable() {
                            report = report.with_code(ErrorReport::STREAM_INTERRUPTED_CODE);
                        }
                        return Err(report);
                    }
                }
            };
            if first {
                first = false;
                ziagent_core::telemetry::diagnostic::event(
                    "model.first_event",
                    json!({"request": identity, "elapsed_ms": started_at.elapsed().as_millis() as u64}),
                );
            }
            if !matches!(&event, ChatStreamEvent::Start | ChatStreamEvent::Heartbeat) && !first_data
            {
                first_data = true;
                ziagent_core::telemetry::diagnostic::event(
                    "model.first_data",
                    json!({"request": identity, "elapsed_ms": started_at.elapsed().as_millis() as u64}),
                );
            }
            if first_data && !first_gap && last_event_at.elapsed() >= std::time::Duration::from_secs(60) {
                ziagent_core::telemetry::diagnostic::event(
                    "model.stream_stall",
                    json!({"request": identity, "gap_ms": last_event_at.elapsed().as_millis() as u64}),
                );
            }
            first_gap = false;
            last_event_at = std::time::Instant::now();
            match event {
                ChatStreamEvent::Start => send(tx, Relayed::Origin(self.origin())).await?,
                ChatStreamEvent::Chunk(chunk) => {
                    if !open {
                        open = true;
                        emit(
                            tx,
                            StreamEvent::Start {
                                part: Part::new(0),
                                kind: PartKind::Text,
                                name: None,
                            },
                        )
                        .await?;
                    }
                    text.push_str(&chunk.content);
                    emit(
                        tx,
                        StreamEvent::Text {
                            part: Part::new(0),
                            text: chunk.content,
                        },
                    )
                    .await?;
                }
                ChatStreamEvent::ToolCallChunk(chunk) => {
                    let call = chunk.tool_call;
                    if !call.call_id.is_empty()
                        && let Ok(name) = ToolName::new(call.fn_name.clone())
                    {
                        let part = if let Some(&part) = plans.get(&call.call_id) {
                            part
                        } else {
                            let part = Part::new(next_part);
                            next_part += 1;
                            emit(
                                tx,
                                StreamEvent::Start {
                                    part,
                                    kind: PartKind::ToolCall,
                                    name: Some(name),
                                },
                            )
                            .await?;
                            plans.insert(call.call_id.clone(), part);
                            part
                        };
                        let delta = match call.fn_arguments {
                            Value::String(value) => value,
                            value => value.to_string(),
                        };
                        if !delta.is_empty() {
                            emit(
                                tx,
                                StreamEvent::Arguments {
                                    part,
                                    json: delta,
                                },
                            )
                            .await?;
                        }
                    }
                }
                ChatStreamEvent::ToolCallComplete(chunk) => {
                    let call = chunk.tool_call;
                    if !call.call_id.is_empty()
                        && call.fn_arguments.is_object()
                        && !completed_calls.contains(&call.call_id)
                        && let Ok(name) = ToolName::new(call.fn_name.clone())
                    {
                        let part = if let Some(&part) = plans.get(&call.call_id) {
                            part
                        } else {
                            let part = Part::new(next_part);
                            next_part += 1;
                            emit(
                                tx,
                                StreamEvent::Start {
                                    part,
                                    kind: PartKind::ToolCall,
                                    name: Some(name.clone()),
                                },
                            )
                            .await?;
                            plans.insert(call.call_id.clone(), part);
                            part
                        };
                        let tc = ziagent_core::message::ToolCall::from_wire(
                            call.call_id.clone(),
                            ToolFunction::new(name, call.fn_arguments),
                        );
                        completed_calls.insert(call.call_id);
                        completed_tool_calls.push(AssistantContent::ToolCall(tc.clone()));
                        emit(
                            tx,
                            StreamEvent::End {
                                part,
                                content: AssistantContent::ToolCall(tc),
                            },
                        )
                        .await?;
                    }
                }
                ChatStreamEvent::ReasoningChunk(chunk) => {
                    let part = match reasoning_part {
                        Some(part) => part,
                        None => {
                            let part = Part::new(next_part);
                            next_part += 1;
                            reasoning_part = Some(part);
                            emit(
                                tx,
                                StreamEvent::Start {
                                    part,
                                    kind: PartKind::Reasoning,
                                    name: None,
                                },
                            )
                            .await?;
                            part
                        }
                    };
                    reasoning.push_str(&chunk.content);
                    emit(
                        tx,
                        StreamEvent::Reasoning {
                            part,
                            text: chunk.content,
                        },
                    )
                    .await?;
                }
                ChatStreamEvent::ThoughtSignatureChunk(_) | ChatStreamEvent::Heartbeat => {}
                ChatStreamEvent::End(end) => {
                    ended = true;
                    if end.captured_stop_reason.is_none() {
                        return Err(ErrorReport::new(
                            ErrorKind::Response,
                            "模型流意外结束，缺少完整终态（finishReason 缺失）；工具没有执行",
                        )
                        .with_retryable(true));
                    }
                    let usage = usage(end.captured_usage.as_ref());
                    let finish = finish(end.captured_stop_reason.as_ref());
                    let content = end.captured_content.unwrap_or_default();
                    let mut choice = from_content(content)?;
                    let has_calls = choice
                        .iter()
                        .any(|b| matches!(b, AssistantContent::ToolCall(_)));
                    let has_answer = choice.iter().any(AssistantContent::is_answer);
                    if let FinishReason::Other(ref raw) = finish
                        && ((is_retryable_finish_reason(raw)
                            && (!has_answer || has_calls || is_recoverable_tool_glitch_reason(raw)))
                            || (!has_answer && !has_calls && !is_non_retryable_finish_reason(raw)))
                    {
                        return Err(ErrorReport::new(
                            ErrorKind::Response,
                            format!("模型返回异常终态（{raw}），未能完成有效响应"),
                        )
                        .with_retryable(true));
                    }
                    if matches!(finish, FinishReason::Stop) && !has_answer && !has_calls {
                        return Err(ErrorReport::new(
                            ErrorKind::Response,
                            "模型结束响应但未输出任何有效文本、图片或工具调用",
                        )
                        .with_retryable(true));
                    }
                    if let Some(part) = reasoning_part {
                        emit(
                            tx,
                            StreamEvent::End {
                                part,
                                content: AssistantContent::reasoning(reasoning.clone()),
                            },
                        )
                        .await?;
                    }
                    // Gemini 正常工具回复也使用 STOP；按已采用内核的统一语义归一化。
                    let finish = finish.reconcile_with_output(has_calls);
                    if has_calls && finish != FinishReason::ToolCalls {
                        return Err(invalid("模型未正常完成工具计划，未执行任何调用"));
                    }
                    if open {
                        emit(
                            tx,
                            StreamEvent::End {
                                part: Part::new(0),
                                content: AssistantContent::text(text.clone()),
                            },
                        )
                        .await?;
                    }
                    for block in &choice {
                        if open && matches!(block, AssistantContent::Text(_)) {
                            continue;
                        }
                        if let AssistantContent::ToolCall(call) = block
                            && let Some(part) = plans.remove(call.id.wire().as_ref())
                        {
                            if !completed_calls.contains(call.id.wire().as_ref()) {
                                emit(
                                    tx,
                                    StreamEvent::End {
                                        part,
                                        content: block.clone(),
                                    },
                                )
                                .await?;
                            }
                            continue;
                        }
                        for event in StreamEvent::whole(Part::new(next_part), block) {
                            emit(tx, event).await?;
                        }
                        next_part += 1;
                    }
                    // 只有明确的正常/工具终态可触发副作用；截断、过滤和缺终态不得伪装为完整调用。
                    if !plans.is_empty() {
                        return Err(invalid("模型流中的工具片段没有完整结算，未执行调用"));
                    }
                    // Provider 的公开流式摘要可能独立于原生重放块。把它保留为
                    // 展示用 Reasoning，未标原生载荷，后续请求装配会跳过它。
                    if matches!(
                        self.config.protocol.api(),
                        "gemini" | "openai_responses" | "anthropic" | "openai_chat"
                    ) && !reasoning.trim().is_empty()
                        && !choice.iter().any(|part| matches!(part, AssistantContent::Reasoning(_)))
                    {
                        choice.insert(0, AssistantContent::reasoning(reasoning.chars().take(6000).collect::<String>()));
                    }
                    let phase = end
                        .captured_phase
                        .as_deref()
                        .and_then(ziagent_core::completion::MessagePhase::parse_wire);
                    let mut response =
                        CompletionResponse::new(choice, usage, self.origin(), Value::Null)
                            .with_finish_reason(finish)
                            .with_phase(phase);
                    response.origin.response_id = end.captured_response_id;
                    let tool_call_count = response
                        .choice
                        .iter()
                        .filter(|b| b.as_tool_call().is_some())
                        .count();
                    let finish_label = format!("{:?}", response.finish_reason());
                    let input_tokens = usage.input_tokens.unwrap_or(0);
                    let cached_tokens = usage.cached_input_tokens.unwrap_or(0);
                    if let Some(cache_key) = tracked_key
                        && let Some(streak) = self.record_prefix_usage(
                            cache_key, &prefix_hash, input_tokens, cached_tokens,
                        )
                    {
                        if prior_hit && streak == 3 {
                            tracing::warn!(
                                cache_key,
                                input_tokens,
                                cached_tokens,
                                "kv_cache_collapse: hit ratio stayed below one eighth for 3 consecutive calls with a stable static prefix"
                            );
                            ziagent_core::telemetry::diagnostic::event(
                                "model.cache_collapse",
                                json!({
                                    "request": identity,
                                    "cache_key": cache_key,
                                    "input_tokens": usage.input_tokens,
                                    "cached_input_tokens": usage.cached_input_tokens,
                                    "prefix_hash": prefix_hash,
                                    "streak": streak,
                                }),
                            );
                        } else if cached_tokens == 0 && prior_hit && input_tokens >= 20_000 {
                            tracing::warn!(
                                cache_key,
                                input_tokens = usage.input_tokens.unwrap_or(0),
                                "kv_cache_drop: cached_input_tokens dropped to 0 despite stable static prefix"
                            );
                            ziagent_core::telemetry::diagnostic::event(
                                "model.cache_miss",
                                json!({
                                    "request": identity,
                                    "cache_key": cache_key,
                                    "input_tokens": usage.input_tokens,
                                    "prefix_hash": prefix_hash,
                                }),
                            );
                        }
                    }
                    send(tx, Relayed::Usage(usage)).await?;
                    send(tx, Relayed::Done(Arc::new(response))).await?;
                    ziagent_core::telemetry::diagnostic::event(
                        "model.end",
                        json!({
                            "request": identity,
                            "elapsed_ms": started_at.elapsed().as_millis() as u64,
                            "finish_reason": finish_label,
                            "tool_calls": tool_call_count,
                            "usage": usage,
                        }),
                    );
                    break;
                }
            }
        }
        if !ended {
            // 无终态结束（传输中断/网关截断）：已完整结算的工具调用或非空文本可直接收尾本轮，
            // 不再整轮重发；未完成的工具调用片段丢弃不执行。
            if !completed_tool_calls.is_empty() || !text.trim().is_empty() {
                if let Some(part) = reasoning_part {
                    emit(tx, StreamEvent::End { part, content: AssistantContent::reasoning(reasoning.clone()) }).await?;
                }
                if open {
                    emit(tx, StreamEvent::End { part: Part::new(0), content: AssistantContent::text(text.clone()) }).await?;
                }
                let mut choice: Vec<AssistantContent> = Vec::new();
                if !reasoning.trim().is_empty() {
                    choice.push(AssistantContent::reasoning(reasoning.chars().take(6000).collect::<String>()));
                }
                if !text.is_empty() {
                    choice.push(AssistantContent::text(text.clone()));
                }
                choice.extend(completed_tool_calls.iter().cloned());
                let has_calls = choice.iter().any(|b| matches!(b, AssistantContent::ToolCall(_)));
                let finish = if has_calls { FinishReason::ToolCalls } else { FinishReason::Stop };
                let finish_label = format!("{finish:?}");
                // 无终态抢救必须显式标记中断类别；流中没有可用的已报 usage
                // （usage 仅随正常 End 的 captured_usage 到达，此分支无 End），保持空 usage。
                let integrity = if has_calls {
                    CompletionIntegrity::InterruptedWithCalls
                } else {
                    CompletionIntegrity::InterruptedPartial
                };
                let integrity_label = format!("{integrity:?}");
                let response = CompletionResponse::new(choice, usage(None), self.origin(), Value::Null)
                    .with_finish_reason(finish)
                    .with_completion_integrity(integrity);
                send(tx, Relayed::Usage(usage(None))).await?;
                send(tx, Relayed::Done(Arc::new(response))).await?;
                ziagent_core::telemetry::diagnostic::event(
                    "model.end",
                    json!({"request": identity, "elapsed_ms": started_at.elapsed().as_millis() as u64, "finish_reason": finish_label, "integrity": integrity_label, "salvaged": true, "tool_calls": completed_tool_calls.len(), "discarded_partial_calls": plans.len()}),
                );
                return Ok(());
            }
            let mut report = ErrorReport::new(
                ErrorKind::Response,
                "模型流意外结束，缺少完整终态；工具没有执行",
            )
            .with_retryable(true);
            if first_data {
                report = report.with_code(ErrorReport::STREAM_INTERRUPTED_CODE);
            }
            return Err(report);
        }
        Ok(())
    }
}

impl Serve for ProviderHandler {
    type Family = effect::family::Completion;

    fn descriptor(&self) -> HandlerDescriptor {
        let model = format!(
            "configured/{}",
            self.config
                .catalog_id
                .as_deref()
                .unwrap_or(&self.config.model)
        );
        HandlerDescriptor {
            key: effect::model_key(&model),
            family: FamilyDescriptor::Completion {
                model: model.into(),
                capabilities: ProviderCapabilities::new(),
            },
            layers: Vec::new(),
        }
    }

    fn connectivity_target(&self) -> Option<String> {
        Some(self.config.base_url.clone())
    }

    async fn serve(&self, kind: EffectKind, dispatch: Dispatch) -> Reply {
        let EffectKind::Completion { request, stream } = kind else {
            return Reply::Outcome(Err(invalid("模型适配器只接受 Completion")));
        };
        let (tx, rx) = async_channel::bounded(64);
        let handler = self.clone();
        let origin = dispatch.scope::<ziagent_core::serve::DispatchContext>();
        let identity = json!({"request_id":dispatch.id().as_u64(),"agent_id":origin.as_ref().and_then(|c|c.scope.clone()),"execution":origin.as_ref().and_then(|c|c.execution.clone()),"model":self.config.model,"protocol":self.config.protocol.api()});
        ziagent_core::telemetry::diagnostic::event("model.dispatched", identity.clone());
        // 网络 Future 在同一受控 Tokio runtime 执行。
        let started_at = std::time::Instant::now();
        let task = AbortRequest(self.handle.spawn(async move {
            if let Err(error) = handler.stream(&request, &tx, &identity).await {
                ziagent_core::telemetry::diagnostic::event(
                    "model.error",
                    json!({
                        "request": identity,
                        "elapsed_ms": started_at.elapsed().as_millis() as u64,
                        "kind": format!("{:?}", error.kind),
                        "http_status": error.http_status,
                        "retryable": error.is_retryable(),
                    }),
                );
                let _ = tx.send(Err(error)).await;
            }
        }));
        let relayed = async_stream::stream! {
            let _cancel_on_drop = task;
            while let Ok(event) = rx.recv().await { yield event; }
        };
        if stream {
            Reply::Stream(Box::pin(relayed))
        } else {
            // 非流式调用使用同一映射与终态校验，只在最后返回结果。
            let mut relayed = Box::pin(relayed);
            while let Some(event) = relayed.next().await {
                match event {
                    Ok(Relayed::Done(response)) => {
                        return Reply::Outcome(Ok(Answered::Completion(response)));
                    }
                    Err(error) => return Reply::Outcome(Err(error)),
                    _ => {}
                }
            }
            Reply::Outcome(Err(invalid("模型没有返回完整结果")))
        }
    }
}

struct AbortRequest(tokio::task::JoinHandle<()>);
impl Drop for AbortRequest {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn send(
    tx: &async_channel::Sender<Result<Relayed, ErrorReport>>,
    event: Relayed,
) -> Result<(), ErrorReport> {
    tx.send(Ok(event))
        .await
        .map_err(|_| ErrorReport::new(ErrorKind::Cancelled, "请求已取消"))
}
async fn emit(
    tx: &async_channel::Sender<Result<Relayed, ErrorReport>>,
    event: StreamEvent,
) -> Result<(), ErrorReport> {
    send(tx, Relayed::Item(Item::Event(event))).await
}

fn header_request_id(headers: &reqwest::header::HeaderMap) -> Option<String> {
    ["x-request-id", "request-id", "anthropic-request-id"]
        .iter()
        .find_map(|name| headers.get(*name))
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn response_error_report(
    status: reqwest::StatusCode,
    body: String,
    headers: reqwest::header::HeaderMap,
    display_message: &str,
) -> ErrorReport {
    let request_id = header_request_id(&headers);
    let response = ziagent_core::ProviderResponseError::new(status, body)
        .with_headers(Some(headers))
        .with_provider_request_id(request_id);
    let mut report = ErrorReport::from(&ziagent_core::ProviderError::ProviderResponse(Box::new(response)));
    // 已收到网关 HTTP 响应，Gateway Timeout 等文案并不表示本机离线。
    report.message = format!("模型请求失败：{display_message}");
    report
}

fn sdk_error(error: crate::Error) -> ErrorReport {
    // SDK Debug 可能包含请求/响应；用户可见诊断只输出 Display，并屏蔽认证值。
    let message = error.to_string();
    // 保留完整错误链：真正的底层原因（如连接中途关闭、压缩截断）只存在于 source 里，
    // 顶层文案会吞掉它，使“error decoding response body”这类失败无法定位是哪一层断的。
    let chained = {
        use std::error::Error as _;
        let mut parts = vec![message.clone()];
        let mut cur = error.source();
        while let Some(e) = cur {
            parts.push(e.to_string());
            cur = e.source();
        }
        parts.join(" <- ")
    };
    match error {
        crate::Error::HttpError {
            status,
            body,
            headers,
            ..
        } => response_error_report(status, body, *headers, &message),
        crate::Error::WebModelCall { webc_error, .. }
        | crate::Error::WebAdapterCall { webc_error, .. } => match webc_error {
            crate::webc::Error::ResponseFailedStatus {
                status,
                body,
                headers,
            } => response_error_report(status, body, *headers, &message),
            crate::webc::Error::Reqwest(reqwest_error) => {
                // reqwest 自身的错误链（hyper/IO 层）才是真因所在；上层 thiserror
                // 包装不透传 source，必须从 reqwest_error 本身走链。
                let full = {
                    use std::error::Error as _;
                    let mut parts = Vec::new();
                    let mut cur = reqwest_error.source();
                    while let Some(e) = cur {
                        parts.push(e.to_string());
                        cur = e.source();
                    }
                    if parts.is_empty() {
                        chained.clone()
                    } else {
                        format!("{chained} <- {}", parts.join(" <- "))
                    }
                };
                if let Some(status) = reqwest_error.status() {
                    let response =
                        ziagent_core::ProviderResponseError::new(status, full.clone());
                    let mut report = ErrorReport::from(
                        &ziagent_core::ProviderError::ProviderResponse(Box::new(response)),
                    );
                    report.message = format!("模型请求失败：{full}");
                    report
                } else if reqwest_error.is_timeout() {
                    ErrorReport::new(ErrorKind::Timeout, format!("模型请求失败：{full}"))
                        .with_network_offline()
                } else if reqwest_error.is_connect()
                    || ((reqwest_error.is_request() || reqwest_error.is_body() || reqwest_error.is_decode())
                        && ziagent_core::error::text_looks_offline(&full))
                {
                    ErrorReport::new(ErrorKind::Http, format!("模型请求失败：{full}"))
                        .with_network_offline()
                } else if reqwest_error.is_request()
                    || reqwest_error.is_body()
                    || reqwest_error.is_decode()
                {
                    ErrorReport::new(ErrorKind::Http, format!("模型请求失败：{full}"))
                        .with_retryable(true)
                } else {
                    ErrorReport::new(ErrorKind::Http, format!("模型请求失败：{full}"))
                }
            }
            crate::webc::Error::ResponseFailedNotJson { .. }
            | crate::webc::Error::ResponseFailedInvalidJson { .. }
            | crate::webc::Error::JsonValueExt(_) => {
                ErrorReport::new(ErrorKind::Response, format!("模型请求失败：{message}"))
            }
        },
        crate::Error::ChatResponse { body, .. } => {
            let raw = body.to_string();
            let lower = raw.to_ascii_lowercase();
            let response = ziagent_core::ProviderResponseError::from_body(raw);
            let mut report =
                ErrorReport::from(&ziagent_core::ProviderError::ProviderResponse(Box::new(response)));
            if lower.contains("internal_server_error")
                || lower.contains("server_error")
                || lower.contains("unexpected eof")
                || lower.contains("overloaded")
                || lower.contains("temporarily_unavailable")
                || lower.contains("service_unavailable")
                || lower.contains("service unavailable")
                || lower.contains("bad gateway")
                || lower.contains("gateway timeout")
                || lower.contains("resource_exhausted")
                || lower.contains("too many requests")
                || lower.contains("connection reset")
                || lower.contains("stream closed")
                || lower.contains("rate_limit")
                || lower.contains("internal error")
                || lower.contains("\"status\":\"internal\"")
                || lower.contains("\"status\": \"internal\"")
                || lower.contains("malformed_function_call")
                || lower.contains("unexpected_tool_call")
                || lower.contains("missing_thought_signature")
                || lower.contains("\"finishreason\":null")
                || lower.contains("502")
                || lower.contains("503")
                || lower.contains("504")
                || lower.contains("529")
            {
                report = report.with_retryable(true);
            }
            report.message = format!("模型请求失败：{message}");
            report
        }
        crate::Error::StreamParse { .. } => {
            ErrorReport::new(ErrorKind::Response, format!("模型请求失败：{message}"))
                .with_retryable(true)
        }
        crate::Error::WebStream { cause, error, .. } => {
            let r = ErrorReport::new(ErrorKind::Response, format!("模型请求失败：{message}"));
            if error.is::<crate::webc::StreamTimeout>() || ziagent_core::error::text_looks_offline(&cause) || ziagent_core::error::text_looks_offline(&message) {
                r.with_network_offline()
            } else {
                r.with_retryable(true)
            }
        }
        crate::Error::NoChatResponse { .. } => {
            ErrorReport::new(ErrorKind::Response, format!("模型请求失败：{message}"))
                .with_retryable(true)
        }
        _ => ErrorReport::new(ErrorKind::Provider, format!("模型请求失败：{message}")),
    }
}

fn is_recoverable_tool_glitch_reason(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("malformed_function_call")
        || lower.contains("unexpected_tool_call")
        || lower.contains("too_many_tool_calls")
        || lower.contains("missing_thought_signature")
}

fn is_retryable_finish_reason(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    is_recoverable_tool_glitch_reason(&lower)
        || matches!(
            lower.as_str(),
            "finish_reason_unspecified" | "unspecified" | "other" | "unknown" | "aborted" | "error"
        )
        || lower.contains("unspecified")
}

fn is_non_retryable_finish_reason(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("safety")
        || lower.contains("refusal")
        || lower.contains("content_filter")
        || lower.contains("blocklist")
        || lower.contains("prohibited")
        || lower.contains("recitation")
        || lower.contains("spii")
        || lower.contains("toxic")
        || lower.contains("policy")
}

fn finish(reason: Option<&sdk::StopReason>) -> FinishReason {
    match reason {
        Some(sdk::StopReason::Completed(_) | sdk::StopReason::StopSequence(_)) => {
            FinishReason::Stop
        }
        Some(sdk::StopReason::ToolCall(_)) => FinishReason::ToolCalls,
        Some(sdk::StopReason::MaxTokens(_)) => FinishReason::Length,
        Some(sdk::StopReason::ContentFilter(_)) => FinishReason::ContentFilter,
        Some(sdk::StopReason::Other(raw)) => {
            let trimmed = raw.trim();
            FinishReason::Other(if trimmed.is_empty() {
                "模型终态为空".into()
            } else {
                trimmed.to_owned()
            })
        }
        None => FinishReason::Other("模型流缺少终态".into()),
    }
}

fn usage(reported: Option<&sdk::Usage>) -> Usage {
    let Some(reported) = reported else {
        return Usage::new();
    };
    let count = |value: Option<i32>| value.and_then(|v| u64::try_from(v).ok());
    Usage::new()
        .input_tokens(count(reported.prompt_tokens))
        .output_tokens(count(reported.completion_tokens))
        .total_tokens(count(reported.total_tokens))
        .cached_input_tokens(count(
            reported
                .prompt_tokens_details
                .as_ref()
                .and_then(|v| v.cached_tokens),
        ))
        .cache_creation_input_tokens(count(
            reported
                .prompt_tokens_details
                .as_ref()
                .and_then(|v| v.cache_creation_tokens),
        ))
        .reasoning_tokens(count(
            reported
                .completion_tokens_details
                .as_ref()
                .and_then(|v| v.reasoning_tokens),
        ))
}

fn from_content(content: MessageContent) -> Result<Vec<AssistantContent>, ErrorReport> {
    let mut calls = std::collections::HashMap::new();
    content
        .iter()
        .try_fold(Vec::with_capacity(content.len()), |mut choice, part| {
            // 终态独立于 ToolCallComplete 汇总。网关重复帧只结算一次，同 ID 冲突则不执行。
            if let ContentPart::ToolCall(call) = part
                && let Some(prev) = calls.insert(&call.call_id, call)
            {
                if prev.fn_name != call.fn_name || prev.fn_arguments != call.fn_arguments
                    || prev.thought_signatures != call.thought_signatures
                {
                    return Err(invalid("模型返回同一 ID 的冲突工具调用，未执行"));
                }
                return Ok(choice);
            }
            let native = json!({"ziagent_sdk_part": part});
            choice.push(match part {
                ContentPart::Text(text) => AssistantContent::text(text.clone()).with_native(native),
                ContentPart::ReasoningContent(text) => {
                    AssistantContent::reasoning(text.clone()).with_native(native)
                }
                ContentPart::ToolCall(call) => {
                    if call.call_id.is_empty() || !call.fn_arguments.is_object() {
                        return Err(invalid("模型工具 ID 或参数无效，未执行"));
                    }
                    let name = ToolName::new(call.fn_name.clone())
                        .map_err(|_| invalid("模型工具名称为空"))?;
                    AssistantContent::ToolCall(ziagent_core::message::ToolCall::from_wire(
                        call.call_id.clone(),
                        ToolFunction::new(name, call.fn_arguments.clone()),
                    ))
                    .with_native(native)
                }
                ContentPart::ThoughtSignature(_) | ContentPart::Custom(_) => {
                    AssistantContent::Opaque(Opaque {
                        item: native,
                        replay: true,
                    })
                }
                ContentPart::Binary(bin) if bin.is_image() => {
                    use ziagent_core::message::{DocumentSourceKind, Image, ImageMediaType, MimeType as _};
                    let data = match &bin.source {
                        crate::chat::BinarySource::Base64(b64) => {
                            DocumentSourceKind::base64(b64.as_ref())
                        }
                        crate::chat::BinarySource::Url(url) => DocumentSourceKind::Url(url.clone()),
                    };
                    let media_type = ImageMediaType::from_mime_type(&bin.content_type)
                        .or(Some(ImageMediaType::PNG));
                    AssistantContent::Image(Image {
                        data,
                        media_type,
                        detail: None,
                        native: None,
                    })
                    .with_native(native)
                }
                _ => return Err(invalid("此批暂不支持模型返回的多媒体内容")),
            });
            Ok(choice)
        })
}

#[cfg(test)]
fn to_request(
    request: &CompletionRequest,
    origin: &Origin,
    images_allowed: bool,
    cache_supported: bool,
) -> Result<ChatRequest, ErrorReport> {
    to_request_with_policy(
        request,
        origin,
        crate::media_compat::MediaPolicy::strict_legacy(images_allowed),
        cache_supported,
    )
}

fn to_request_with_policy(
    request: &CompletionRequest,
    origin: &Origin,
    policy: crate::media_compat::MediaPolicy,
    cache_supported: bool,
) -> Result<ChatRequest, ErrorReport> {
    let target = crate::media_compat::BridgeTarget {
        origin: origin.clone(),
        policy,
    };
    let adapted = request.chat_history.iter().any(|m| {
        matches!(
            m.as_ref(),
            Message::Assistant(a)
                if a.origin
                    .as_ref()
                    .is_some_and(|old| !old.same_model(&origin.api, &origin.provider, &origin.model))
                    || matches!(a.stop, Some(ziagent_core::message::StopReason::Aborted(_)))
                    || a.stop.as_ref().is_some_and(|s| s.is_failure())
        )
    }) || ziagent_core::conversation::pairing::validate(&request.chat_history).is_err();
    let adapted_history = adapted.then(|| {
        ziagent_core::completion::history::adapt(&request.chat_history, &target)
    });
    let mut messages = Vec::new();
    let history: &[Arc<Message>] = adapted_history.as_deref().unwrap_or(&request.chat_history);
    let caching = cache_supported
        && matches!(
            origin.api.as_str(),
            "anthropic" | "openai_chat" | "openai_responses"
        )
        && request
            .options
            .cache
            .is_some_and(|c| c != ziagent_core::completion::CacheRetention::None);
    let remapped_points = adapted_history.as_ref().map(|adapted| {
        ziagent_core::completion::history::remap_cache_points(
            &request.cache_points,
            &request.chat_history,
            adapted,
            &target,
        )
    });
    let active_cache_points = remapped_points.as_deref().unwrap_or(&request.cache_points);
    // 支持至多 2 个历史滚动缓存断点（含 `Messages(n)` 与换模型合并用户消息后的 `Within { message, items }`），
    // 与 Tools + System 合计严格 <= 4（Anthropic 硬上限），统一按非 System 消息计数。
    let mut history_points: Vec<(usize, Option<usize>)> = active_cache_points
        .iter()
        .filter_map(|p| match *p {
            ziagent_core::completion::CachePoint::Messages(n) if n > 0 => Some((n, None)),
            ziagent_core::completion::CachePoint::Within { message, items } if items > 0 => {
                Some((message + 1, Some(items)))
            }
            _ => None,
        })
        .collect();
    history_points.sort_unstable();
    history_points.dedup();
    if history_points.len() > 2 {
        let drop = history_points.len() - 2;
        history_points.drain(..drop);
    }
    let cache_cc = sdk_cache_control(origin.api.as_str(), request.options.cache);
    let responses_instructions = origin.api.as_str() == "openai_responses"
        && !(caching && crate::adapter::adapters::openai::requires_explicit_cache(&origin.model));
    let mut top_system: Option<String> = None;
    let mut history_message_indices: Vec<usize> = Vec::new();
    let mut non_system_count = 0usize;
    for message in history {
        let message = message.as_ref();
        let is_system = matches!(message, Message::System { .. });
        let before_len = messages.len();
        let next_non_sys = non_system_count + usize::from(!is_system);
        let split_at = (!is_system).then(|| {
            history_points
                .iter()
                .find_map(|&(turn, items)| (turn == next_non_sys).then_some(items).flatten())
        }).flatten();
        match message {
            Message::System { content } => {
                if responses_instructions && top_system.is_none() && messages.is_empty() {
                    top_system = Some(content.clone());
                } else {
                    messages.push(ChatMessage::system(content.clone()));
                }
            }
            Message::User { content } => {
                let mut text = Vec::new();
                let mut images = Vec::new();
                let mut within_idx = None;
                let (mut img_idx, mut aud_idx, mut vid_idx, mut pdf_idx) = (0usize, 0usize, 0usize, 0usize);
                for (part_idx, part) in content.iter().enumerate() {
                    if split_at == Some(part_idx) {
                        text.extend(std::mem::take(&mut images));
                        if !text.is_empty() {
                            messages.push(ChatMessage::user(MessageContent::from_parts(
                                std::mem::take(&mut text),
                            )));
                        }
                        if messages.len() > before_len {
                            within_idx = Some(messages.len() - 1);
                        }
                    }
                    match part {
                        UserContent::Text(value) => {
                            text.push(ContentPart::Text(value.text.clone()))
                        }
                        UserContent::ToolResult(result) => {
                            if !text.is_empty() {
                                messages.push(ChatMessage::user(MessageContent::from_parts(
                                    std::mem::take(&mut text),
                                )));
                            }
                            for part in &result.content {
                                if let ziagent_core::message::ToolResultContent::Image(img) = part {
                                    match crate::media_compat::image_part_for_api(origin.api.as_str(), img, policy)
                                        .map_err(invalid)?
                                    {
                                        Some(bin) => {
                                            images.push(ContentPart::Text(format!(
                                                "工具 {}（调用 {}）的图片：",
                                                result.name,
                                                result.call.wire()
                                            )));
                                            images.push(bin);
                                        }
                                        None => images.push(ContentPart::Text(
                                            crate::media_compat::image_fallback_text(policy, true).to_owned(),
                                        )),
                                    }
                                }
                            }
                            let output = result
                                .content
                                .iter()
                                .map(|p| p.to_text(""))
                                .collect::<Vec<_>>()
                                .join("\n");
                            messages.push(
                                sdk::ToolResponse::new(result.call.wire().to_string(), output)
                                    .with_fn_name(result.name.as_str())
                                    .into(),
                            );
                        }
                        UserContent::Image(img) => {
                            img_idx += 1;
                            match crate::media_compat::image_part_for_api(origin.api.as_str(), img, policy)
                                .map_err(invalid)?
                            {
                                Some(bin) => {
                                    text.push(ContentPart::Text(format!("[图片 {img_idx}]")));
                                    text.push(bin);
                                }
                                None => text.push(ContentPart::Text(
                                    crate::media_compat::image_fallback_text(policy, false).to_owned(),
                                )),
                            }
                        }
                        UserContent::Audio(audio) => {
                            aud_idx += 1;
                            let part = crate::media_compat::audio_part_for_api(origin.api.as_str(), audio, policy);
                            if matches!(part, ContentPart::Binary(_)) {
                                text.push(ContentPart::Text(format!("[音频 {aud_idx}]")));
                            }
                            text.push(part);
                        }
                        UserContent::Video(video) => {
                            vid_idx += 1;
                            let part = crate::media_compat::video_part_for_api(origin.api.as_str(), video, policy);
                            if matches!(part, ContentPart::Binary(_)) {
                                let label = crate::media_compat::media_filename(video.additional_params.as_ref())
                                    .map(|n| format!("[视频 {vid_idx}: {n}]"))
                                    .unwrap_or_else(|| format!("[视频 {vid_idx}]"));
                                text.push(ContentPart::Text(label));
                            }
                            text.push(part);
                        }
                        UserContent::Document(doc) => {
                            let part = crate::media_compat::document_part_for_api(origin.api.as_str(), doc, policy);
                            if matches!(part, ContentPart::Binary(_)) {
                                pdf_idx += 1;
                                let label = crate::media_compat::media_filename(doc.additional_params.as_ref())
                                    .map(|n| format!("[PDF {pdf_idx}: {n}]"))
                                    .unwrap_or_else(|| format!("[PDF {pdf_idx}]"));
                                text.push(ContentPart::Text(label));
                            }
                            text.push(part);
                        }
                    }
                }
                text.extend(images);
                if !text.is_empty() {
                    messages.push(ChatMessage::user(MessageContent::from_parts(text)));
                }
                if let Some(idx) = within_idx && history_message_indices.last() != Some(&idx) {
                    history_message_indices.push(idx);
                }
            }
            Message::Assistant(assistant) => {
                let same = assistant
                    .origin
                    .as_ref()
                    .is_none_or(|old| old.same_model(&origin.api, &origin.provider, &origin.model));
                let mut parts = Vec::new();
                for block in &assistant.content {
                    let native = block.native_item().or_else(|| match block {
                        AssistantContent::Opaque(v) if v.replay => Some(&v.item),
                        _ => None,
                    });
                    if let Some(part) = native.and_then(|v| v.get("ziagent_sdk_part")) {
                        if !same {
                            continue;
                        }
                        parts.push(
                            serde_json::from_value(part.clone())
                                .map_err(|_| invalid("会话原生续接信息损坏"))?,
                        );
                        continue;
                    }
                    match block {
                        AssistantContent::Text(value) => parts.push(ContentPart::Text(value.text.clone())),
                        AssistantContent::ToolCall(call) => parts.push(ContentPart::ToolCall(sdk::ToolCall {
                            call_id: call.id.wire().to_string(),
                            fn_name: call.function.name.to_string(),
                            fn_arguments: call.function.arguments_value(),
                            thought_signatures: None,
                        })),
                        AssistantContent::Reasoning(_) => {}
                        AssistantContent::Image(image) => {
                            if let Ok(Some(part)) = crate::media_compat::image_part_for_api(origin.api.as_str(), image, policy) {
                                parts.push(part);
                            } else {
                                parts.push(ContentPart::Text(ziagent_core::completion::history::IMAGE_OMITTED.to_owned()));
                            }
                        }
                        AssistantContent::Opaque(opaque) => {
                            if !same || !opaque.replay || opaque.item.is_null() {
                                if opaque.replay && opaque.item.is_null() {
                                    tracing::warn!(
                                        model = %origin.model,
                                        "skipping unhydrated null AssistantContent::Opaque block during request build"
                                    );
                                }
                                continue;
                            }
                            if let Ok(sdk_part) = serde_json::from_value::<ContentPart>(opaque.item.clone()) {
                                parts.push(sdk_part);
                            } else {
                                tracing::warn!(
                                    model = %origin.model,
                                    opaque_kind = ?opaque.kind(),
                                    "skipping unsupported AssistantContent::Opaque block during request build"
                                );
                            }
                        }
                        other => {
                            let kind: String = format!("{other:?}").chars().take(96).collect();
                            return Err(invalid(format!("会话包含尚未支持的内容（未处理块：{kind}）")));
                        }
                    }
                }
                if !parts.is_empty() {
                    let mut msg = ChatMessage::assistant(MessageContent::from_parts(parts));
                    if same && let Some(phase) = assistant.phase {
                        msg.options.get_or_insert_with(Default::default).phase = Some(phase.as_str().to_owned());
                    }
                    messages.push(msg);
                }
            }
        }
        if !is_system {
            non_system_count += 1;
            if messages.len() > before_len && history_points.contains(&(non_system_count, None)) {
                let idx = messages.len() - 1;
                if history_message_indices.last() != Some(&idx) { history_message_indices.push(idx); }
            }
        }
    }
    if caching {
        if let Some(m) = messages.iter_mut().find(|m| matches!(m.role, sdk::ChatRole::System)) {
            m.options.get_or_insert_with(Default::default).cache_control = Some(cache_cc.clone());
        }
        for idx in history_message_indices {
            if idx >= messages.len() {
                continue;
            }
            // 锚点落在写不进断点的消息（纯工具调用助手消息、响应协议工具输出）
            // 时回退到最近的可写消息，避免滚动断点被适配层静默丢弃。
            let mut at = idx;
            while at > 0 && !cache_breakpoint_capable(&messages[at], origin.api.as_str()) {
                at -= 1;
            }
            if let Some(m) = messages.get_mut(at).filter(|m| !matches!(m.role, sdk::ChatRole::System)) {
                m.options.get_or_insert_with(Default::default).cache_control = Some(cache_cc.clone());
            }
        }
    }
    let mut chat = ChatRequest::new(messages);
    if let Some(sys) = top_system { chat.system = Some(sys); }
    if !request.tools.is_empty() {
        let is_anthropic = origin.api.as_str() == "anthropic";
        chat = chat.with_tools(request.tools.iter().map(|tool| {
            let mut sdk_tool = sdk::Tool::new(tool.name.as_str()).with_description(&tool.description).with_schema(tool.parameters.clone());
            if is_anthropic && matches!(tool.name.as_str(), "write" | "edit" | "ptc") { sdk_tool.eager_input_streaming = Some(true); }
            sdk_tool
        }));
    }
    if caching && origin.api.as_str() == "anthropic" {
        let count = request.cache_points.iter().find_map(|p| match p {
            ziagent_core::completion::CachePoint::ToolsThrough(n) => Some(*n),
            _ => None,
        }).unwrap_or(request.tools.len());
        if let Some(tool) = chat.tools.as_mut().and_then(|t| count.checked_sub(1).and_then(|i| t.get_mut(i))) {
            tool.cache_control = Some(cache_cc);
        }
    }
    Ok(chat)
}

fn sdk_cache_control(api: &str, retention: Option<ziagent_core::completion::CacheRetention>) -> sdk::CacheControl {
    match (api, retention) {
        ("anthropic", Some(ziagent_core::completion::CacheRetention::Long)) => sdk::CacheControl::Ephemeral1h,
        ("openai_chat" | "openai_responses", Some(ziagent_core::completion::CacheRetention::Long)) => sdk::CacheControl::Ephemeral24h,
        _ => sdk::CacheControl::Ephemeral,
    }
}

/// 大输入下缓存命中率持续低于八分之一记为一次塌陷；输入不足或命中健康则清零。
fn cache_collapse_streak(prev: u8, input_tokens: u64, cached_tokens: u64) -> u8 {
    if input_tokens >= 20_000 && cached_tokens.saturating_mul(8) < input_tokens {
        prev.saturating_add(1)
    } else {
        0
    }
}

/// OpenAI 系缓存断点只能落在带文本内容块的消息上：聊天协议的工具结果可写、
/// 响应协议的工具输出不可写；响应协议的助手消息只有尾部带文字段时可写。
fn cache_breakpoint_capable(msg: &sdk::ChatMessage, api: &str) -> bool {
    if !api.starts_with("openai") {
        return true;
    }
    match msg.role {
        sdk::ChatRole::Assistant if api == "openai_responses" => {
            let mut capable = false;
            for part in msg.content.iter() {
                match part {
                    ContentPart::Text(_) => capable = true,
                    ContentPart::ToolCall(_) => capable = false,
                    _ => {}
                }
            }
            capable
        }
        sdk::ChatRole::Assistant => msg.content.iter().any(|p| matches!(p, ContentPart::Text(_))),
        sdk::ChatRole::Tool => api == "openai_chat",
        _ => msg.content.iter().any(|p| matches!(p, ContentPart::Text(_) | ContentPart::Binary(_))),
    }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod checks;
