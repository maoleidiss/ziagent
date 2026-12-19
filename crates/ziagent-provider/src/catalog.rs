use crate::config::validate_http_url;
use crate::{ConfigError, ModelConfig, Protocol};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Instant;
use ziagent_core::{
    catalog::{CacheSupport, ModelSpec, Pricing, ReasoningSupport},
    completion::CacheRetention,
    providers::registry::ProviderId,
};

pub fn spec(provider: ProviderId, name: &str, model: &ModelConfig) -> ModelSpec {
    let display = model
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&model.model);
    let mut spec = ModelSpec::new(provider, name)
        .with_tools(true)
        .with_display_name(display);
    spec.context_window = model.context_window;
    spec.max_output_tokens = model.max_output_tokens;
    spec.input.image = model.image_input != Some(false);
    spec.input.audio = model
        .audio_input
        .unwrap_or(model.protocol == Protocol::Gemini);
    spec.input.video = model
        .video_input
        .unwrap_or(matches!(model.protocol, Protocol::Gemini | Protocol::OpenaiChat));
    spec.input.pdf = model.pdf_input.unwrap_or(true);
    if model.reasoning.mode.is_some() {
        spec.reasoning = ReasoningSupport::Listed {
            levels: model.reasoning.levels.clone(),
            budget: model.reasoning.budget.map(|[a, b]| a..=b),
            can_disable: model.reasoning.can_disable,
            default: None,
        };
    }
    if model.cache.supported {
        let mut cache = CacheSupport::default();
        cache.retention = vec![
            CacheRetention::Short,
            CacheRetention::Long,
            CacheRetention::None,
        ];
        spec.caching = cache;
    }
    if let Some(ref p) = model.pricing {
        let mut pr = Pricing::new(p.input, p.output);
        if let Some(cr) = p.cache_read {
            pr = pr.with_cache_read(cr);
        }
        if let Some(cw) = p.cache_write {
            pr = pr.with_cache_write(cw);
        }
        spec.pricing = Some(pr);
    }
    spec
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeEndpointOutcome {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub fetch_status: &'static str,
    pub latency_ms: Option<u64>,
    pub endpoint_url: String,
    pub models: Vec<String>,
    pub error: Option<String>,
}

pub(crate) fn has_version_or_openai_suffix(cleaned: &str) -> bool {
    let lower = cleaned.to_ascii_lowercase();
    if lower.ends_with("/openai") {
        return true;
    }
    let last = lower.rsplit('/').next().unwrap_or("");
    let Some(rest) = last.strip_prefix('v') else {
        return false;
    };
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return false;
    }
    matches!(&rest[digits_len..], "" | "alpha" | "beta")
}

pub fn normalize_models_endpoint(raw_url: &str, protocol: Protocol) -> String {
    let cleaned = raw_url.trim().trim_end_matches('/');
    if cleaned.is_empty() {
        return String::new();
    }
    let base = if has_version_or_openai_suffix(cleaned) {
        cleaned.to_owned()
    } else if protocol == Protocol::Gemini
        && cleaned
            .to_ascii_lowercase()
            .contains("generativelanguage.googleapis.com")
    {
        format!("{cleaned}/v1beta")
    } else {
        format!("{cleaned}/v1")
    };
    format!("{base}/models")
}

pub async fn probe_endpoint(
    base_url: &str,
    protocol: Protocol,
    api_key: Option<&str>,
    timeout_secs: u64,
) -> ProbeEndpointOutcome {
    let clean = match validate_http_url(base_url) {
        Ok(url) => url,
        Err(err) => {
            return ProbeEndpointOutcome {
                ok: false,
                status_code: None,
                fetch_status: "error",
                latency_ms: None,
                endpoint_url: String::new(),
                models: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };
    let endpoint_url = normalize_models_endpoint(&clean, protocol);
    let client = match crate::bridge::shared_http_client(&clean, timeout_secs.clamp(5, 30)) {
        Ok(c) => c,
        Err(err) => {
            return ProbeEndpointOutcome {
                ok: false,
                status_code: None,
                fetch_status: "error",
                latency_ms: None,
                endpoint_url,
                models: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };
    let mut req = client.get(&endpoint_url);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        let lower_url = endpoint_url.to_ascii_lowercase();
        if protocol == Protocol::Gemini
            && lower_url.contains("/v1beta/models")
            && !lower_url.contains("/openai/")
        {
            req = req.header("x-goog-api-key", key);
        } else if protocol == Protocol::Anthropic && lower_url.contains("api.anthropic.com") {
            req = req
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        } else {
            req = req.bearer_auth(key);
        }
    }
    let started = Instant::now();
    let response = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let msg = if err.is_timeout() {
                "请求超时".to_owned()
            } else {
                "模型目录请求失败".to_owned()
            };
            return ProbeEndpointOutcome {
                ok: false,
                status_code: None,
                fetch_status: "error",
                latency_ms: None,
                endpoint_url,
                models: Vec::new(),
                error: Some(msg),
            };
        }
    };
    let latency_ms = Some(started.elapsed().as_millis().max(1) as u64);
    let status = response.status();
    let status_u16 = status.as_u16();
    let value: Option<serde_json::Value> = response.json().await.ok();
    if !status.is_success() {
        let fetch_status = if matches!(status_u16, 401 | 403) {
            "auth"
        } else {
            "error"
        };
        let detail = value
            .as_ref()
            .and_then(|v| {
                v["error"]["message"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .or_else(|| v["message"].as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("模型目录HTTP {status_u16}"));
        return ProbeEndpointOutcome {
            ok: false,
            status_code: Some(status_u16),
            fetch_status,
            latency_ms,
            endpoint_url,
            models: Vec::new(),
            error: Some(detail),
        };
    }
    let Some(value) = value else {
        return ProbeEndpointOutcome {
            ok: false,
            status_code: Some(status_u16),
            fetch_status: "error",
            latency_ms,
            endpoint_url,
            models: Vec::new(),
            error: Some("模型目录JSON无效".into()),
        };
    };
    let (entries, from_models_key) = if let Some(arr) = value["data"].as_array() {
        (arr, false)
    } else if let Some(arr) = value["models"].as_array() {
        (arr, true)
    } else {
        return ProbeEndpointOutcome {
            ok: false,
            status_code: Some(status_u16),
            fetch_status: "error",
            latency_ms,
            endpoint_url,
            models: Vec::new(),
            error: Some("模型目录缺少data数组".into()),
        };
    };
    let mut ids: Vec<String> = entries
        .iter()
        .filter_map(|v| {
            if let Some(s) = v.as_str() {
                Some(s)
            } else {
                v["id"].as_str().or_else(|| v["name"].as_str())
            }
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if from_models_key {
                s.strip_prefix("models/").unwrap_or(s).to_owned()
            } else {
                s.to_owned()
            }
        })
        .collect();
    ids.sort();
    ids.dedup();
    ProbeEndpointOutcome {
        ok: true,
        status_code: Some(status_u16),
        fetch_status: "ok",
        latency_ms,
        endpoint_url,
        models: ids,
        error: None,
    }
}

/// 只探测真实 ID；/v1/models 没有能力证据的字段保持未知。
pub async fn probe(config: &ModelConfig) -> Result<Vec<String>, ConfigError> {
    config.validate()?;
    let key = config.api_key()?;
    let outcome = probe_endpoint(&config.base_url, config.protocol, Some(&key), config.timeout_secs).await;
    if outcome.ok {
        Ok(outcome.models)
    } else {
        Err(ConfigError::Invalid(
            outcome.error.unwrap_or_else(|| "模型目录请求失败".into()),
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolProbeDetail {
    pub protocol: Protocol,
    pub supported: bool,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    pub endpoint_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectProtocolsOutcome {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_protocol: Option<Protocol>,
    #[serde(default)]
    pub supported_protocols: Vec<Protocol>,
    #[serde(default)]
    pub probe_details: Vec<ProtocolProbeDetail>,
    #[serde(default)]
    pub discovered_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeTier {
    Verified,
    EndpointAlive,
    AuthError,
    Unsupported,
}

fn normalize_protocol_base(clean_url: &str, protocol: Protocol) -> String {
    let base = clean_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return String::new();
    }
    if has_version_or_openai_suffix(base) {
        return format!("{base}/");
    }
    let suffix = if protocol == Protocol::Gemini {
        "/v1beta"
    } else {
        "/v1"
    };
    format!("{base}{suffix}/")
}

fn is_non_chat_probe_model(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    [
        "embedding",
        "embed-",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "rerank",
        "imagen",
        "veo",
        "transcribe",
        "realtime",
        "image-gen",
        "text-moderation",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn pick_probe_model(candidates: &[String], preferred: &[&str], fallback: &str) -> String {
    let chat_only: Vec<&str> = candidates
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !is_non_chat_probe_model(s))
        .collect();
    for kw in preferred {
        if let Some(hit) = chat_only
            .iter()
            .find(|m| m.to_ascii_lowercase().contains(kw))
        {
            return (*hit).to_owned();
        }
    }
    if let Some(first) = chat_only.first() {
        return (*first).to_owned();
    }
    if let Some(first_any) = candidates.iter().map(|s| s.trim()).find(|s| !s.is_empty()) {
        return first_any.to_owned();
    }
    fallback.to_owned()
}

fn is_html_body(content_type: &str, body: &str) -> bool {
    if content_type.to_ascii_lowercase().contains("text/html") {
        return true;
    }
    let trimmed = body.trim_start().to_ascii_lowercase();
    trimmed.starts_with("<!doctype") || trimmed.starts_with("<html")
}

fn is_route_missing_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    [
        "invalid url",
        "unknown url",
        "unknown endpoint",
        "unsupported endpoint",
        "unsupported path",
        "no route",
        "cannot post",
        "page not found",
        "method not allowed",
        "not implemented",
        "404 not found",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn classify_probe_response(
    protocol: Protocol,
    status_u16: u16,
    content_type: &str,
    body: &str,
) -> (ProbeTier, Option<String>) {
    if is_html_body(content_type, body) {
        return (ProbeTier::Unsupported, Some("返回 HTML 页面而非 API 响应".into()));
    }
    let json_val: Option<Value> = serde_json::from_str(body).ok();

    if (200..300).contains(&status_u16) {
        if let Some(ref v) = json_val {
            let has_err = v.get("error").is_some_and(|e| !e.is_null())
                || v.get("type").and_then(Value::as_str) == Some("error");
            if has_err {
                let err_msg = v["error"]["message"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .unwrap_or("上游返回错误载荷");
                if is_route_missing_message(err_msg) {
                    return (ProbeTier::Unsupported, Some(err_msg.to_owned()));
                }
                return (ProbeTier::EndpointAlive, Some(err_msg.to_owned()));
            }
            let matched = match protocol {
                Protocol::OpenaiChat => v.get("choices").and_then(Value::as_array).is_some(),
                Protocol::OpenaiResponses => {
                    v.get("output").is_some()
                        || v.get("object").and_then(Value::as_str) == Some("response")
                }
                Protocol::Anthropic => {
                    v.get("type").and_then(Value::as_str) == Some("message")
                        || v.get("content").and_then(Value::as_array).is_some()
                }
                Protocol::Gemini => {
                    v.get("candidates").and_then(Value::as_array).is_some()
                        || v.get("usageMetadata").is_some()
                }
            };
            if matched {
                return (ProbeTier::Verified, None);
            }
            return (ProbeTier::Unsupported, Some("响应体不符合目标协议格式".into()));
        }
        // 部分代理即使传了 stream=false 仍强制返回 SSE 流
        let is_sse = body.contains("data:");
        let sse_ok = is_sse
            && match protocol {
                Protocol::OpenaiChat => body.contains("\"choices\""),
                Protocol::OpenaiResponses => {
                    body.contains("\"response.") || body.contains("\"output\"")
                }
                Protocol::Anthropic => {
                    body.contains("message_start")
                        || body.contains("content_block")
                        || body.contains("\"type\":\"message\"")
                }
                Protocol::Gemini => body.contains("\"candidates\""),
            };
        if sse_ok {
            return (ProbeTier::Verified, None);
        }
        return (ProbeTier::Unsupported, Some("响应体无法识别为目标协议".into()));
    }

    if matches!(status_u16, 401 | 403) {
        let msg = json_val
            .as_ref()
            .and_then(|v| {
                v["error"]["message"]
                    .as_str()
                    .or_else(|| v["message"].as_str())
            })
            .map(str::to_owned)
            .unwrap_or_else(|| format!("鉴权失败 (HTTP {status_u16})"));
        return (ProbeTier::AuthError, Some(msg));
    }

    if matches!(status_u16, 405 | 501) {
        return (ProbeTier::Unsupported, Some(format!("HTTP {status_u16}")));
    }

    if let Some(ref v) = json_val {
        let err_msg = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .or_else(|| v["message"].as_str())
            .unwrap_or("")
            .trim()
            .to_owned();
        if !err_msg.is_empty() && is_route_missing_message(&err_msg) {
            return (ProbeTier::Unsupported, Some(err_msg));
        }
        if matches!(status_u16, 400 | 422)
            && (v.get("error").is_some() || v.get("type").and_then(Value::as_str) == Some("error"))
        {
            return (
                ProbeTier::EndpointAlive,
                Some(if err_msg.is_empty() { format!("HTTP {status_u16}") } else { err_msg }),
            );
        }
        if status_u16 == 404 {
            // 仅识别明确指向「模型不存在」而非「路由不存在」的协议报错
            let lower = err_msg.to_ascii_lowercase();
            let model_missing = (lower.contains("model") || lower.contains("models/"))
                && !lower.contains("url")
                && !lower.contains("path")
                && !lower.contains("route")
                && !lower.contains("endpoint");
            if model_missing {
                return (ProbeTier::EndpointAlive, Some(err_msg));
            }
        }
    }

    (ProbeTier::Unsupported, Some(format!("HTTP {status_u16}")))
}

async fn probe_single_protocol(
    client: &reqwest::Client,
    clean_url: &str,
    protocol: Protocol,
    api_key: Option<&str>,
    model: &str,
) -> (ProbeTier, ProtocolProbeDetail) {
    let base = normalize_protocol_base(clean_url, protocol);
    let (endpoint_url, payload) = match protocol {
        Protocol::OpenaiChat => (
            format!("{base}chat/completions"),
            json!({
                "model": model,
                "messages": [{"role": "user", "content": "hi"}],
                "max_tokens": 16,
                "stream": false,
            }),
        ),
        Protocol::OpenaiResponses => (
            format!("{base}responses"),
            json!({
                "model": model,
                "input": "hi",
                "max_output_tokens": 16,
                "stream": false,
            }),
        ),
        Protocol::Anthropic => (
            format!("{base}messages"),
            json!({
                "model": model,
                "max_tokens": 16,
                "messages": [{"role": "user", "content": "hi"}],
                "stream": false,
            }),
        ),
        Protocol::Gemini => (
            format!("{base}models/{model}:generateContent"),
            json!({
                "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                "generationConfig": {"maxOutputTokens": 64},
            }),
        ),
    };

    let mut req = client
        .post(&endpoint_url)
        .header("content-type", "application/json")
        .json(&payload);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = match protocol {
            Protocol::Anthropic => req
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            Protocol::Gemini => req.header("x-goog-api-key", key),
            Protocol::OpenaiChat | Protocol::OpenaiResponses => req.bearer_auth(key),
        };
    }

    let started = Instant::now();
    let response = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let reason = if err.is_timeout() {
                "请求超时".to_owned()
            } else {
                "连接或请求失败".to_owned()
            };
            return (
                ProbeTier::Unsupported,
                ProtocolProbeDetail {
                    protocol,
                    supported: false,
                    verified: false,
                    status_code: None,
                    latency_ms: None,
                    endpoint_url,
                    reason: Some(reason),
                },
            );
        }
    };
    let latency_ms = Some(started.elapsed().as_millis().max(1) as u64);
    let status_u16 = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = response
        .bytes()
        .await
        .map(|b| {
            let take = b.len().min(64 * 1024);
            String::from_utf8_lossy(&b[..take]).into_owned()
        })
        .unwrap_or_default();

    let (tier, reason) = classify_probe_response(protocol, status_u16, &content_type, &body);
    let verified = tier == ProbeTier::Verified;
    let supported = matches!(tier, ProbeTier::Verified | ProbeTier::EndpointAlive);
    (
        tier,
        ProtocolProbeDetail {
            protocol,
            supported,
            verified,
            status_code: Some(status_u16),
            latency_ms,
            endpoint_url,
            reason,
        },
    )
}

async fn probe_gemini_v1beta_catalog(
    client: &reqwest::Client,
    clean_url: &str,
    api_key: Option<&str>,
) -> Vec<String> {
    let base = normalize_protocol_base(clean_url, Protocol::Gemini);
    let url = format!("{base}models");
    let mut req = client.get(&url);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header("x-goog-api-key", key);
    }
    let Ok(resp) = req.send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(val) = resp.json::<Value>().await else {
        return Vec::new();
    };
    let Some(arr) = val["models"].as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v["name"].as_str().or_else(|| v["id"].as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix("models/").unwrap_or(s).to_owned())
        .collect()
}

/// 实测探测上游 URL + API Key 支持的接口协议；多协议均支持时默认优先选用 `OpenaiChat`。
pub async fn detect_protocols(
    base_url: &str,
    api_key: Option<&str>,
    hint_models: &[String],
    timeout_secs: u64,
) -> DetectProtocolsOutcome {
    let clean = match validate_http_url(base_url) {
        Ok(url) => url,
        Err(err) => {
            return DetectProtocolsOutcome {
                ok: false,
                recommended_protocol: None,
                supported_protocols: Vec::new(),
                probe_details: Vec::new(),
                discovered_models: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };
    let probe_timeout = timeout_secs.clamp(5, 15);
    let client = match crate::bridge::shared_http_client(&clean, probe_timeout) {
        Ok(c) => c,
        Err(err) => {
            return DetectProtocolsOutcome {
                ok: false,
                recommended_protocol: None,
                supported_protocols: Vec::new(),
                probe_details: Vec::new(),
                discovered_models: Vec::new(),
                error: Some(err.to_string()),
            };
        }
    };

    // 第一阶段：并发免费探测 `/models` 目录拿到真实可用模型名（0 Token 成本）
    let (v1_cat, anth_cat, gem_cat) = tokio::join!(
        probe_endpoint(&clean, Protocol::OpenaiChat, api_key, 6),
        probe_endpoint(&clean, Protocol::Anthropic, api_key, 6),
        probe_gemini_v1beta_catalog(&client, &clean, api_key),
    );

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for src in [
        hint_models,
        v1_cat.models.as_slice(),
        anth_cat.models.as_slice(),
        gem_cat.as_slice(),
    ] {
        for raw in src {
            let s = raw.trim();
            if !s.is_empty() && seen.insert(s.to_owned()) {
                candidates.push(s.to_owned());
            }
        }
    }

    let chat_model = pick_probe_model(
        &candidates,
        &["gpt-", "deepseek", "qwen", "glm", "kimi", "claude", "gemini", "llama"],
        "gpt-4o-mini",
    );
    let resp_model = pick_probe_model(
        &candidates,
        &["gpt-5", "gpt-4", "codex", "o4", "o3", "o1"],
        "gpt-4o-mini",
    );
    let anth_model = pick_probe_model(&candidates, &["claude"], "claude-sonnet-4-5");
    let gem_candidates: Vec<String> = if gem_cat.is_empty() {
        candidates.clone()
    } else {
        gem_cat.iter().chain(candidates.iter()).cloned().collect()
    };
    let gem_model = pick_probe_model(&gem_candidates, &["gemini"], "gemini-2.5-flash");

    // 第二阶段：并发实测四类协议端点，优先级永远为 OpenAI Chat > OpenAI Responses > Anthropic > Gemini
    let (r_chat, r_resp, r_anth, r_gem) = tokio::join!(
        probe_single_protocol(&client, &clean, Protocol::OpenaiChat, api_key, &chat_model),
        probe_single_protocol(&client, &clean, Protocol::OpenaiResponses, api_key, &resp_model),
        probe_single_protocol(&client, &clean, Protocol::Anthropic, api_key, &anth_model),
        probe_single_protocol(&client, &clean, Protocol::Gemini, api_key, &gem_model),
    );

    let results = [r_chat, r_resp, r_anth, r_gem];
    let verified: Vec<Protocol> = results
        .iter()
        .filter(|(tier, _)| *tier == ProbeTier::Verified)
        .map(|(_, d)| d.protocol)
        .collect();
    let alive: Vec<Protocol> = results
        .iter()
        .filter(|(tier, _)| *tier == ProbeTier::EndpointAlive)
        .map(|(_, d)| d.protocol)
        .collect();
    let any_auth = results.iter().any(|(tier, _)| *tier == ProbeTier::AuthError)
        || matches!(v1_cat.fetch_status, "auth")
        || matches!(anth_cat.fetch_status, "auth");

    let supported_protocols = if !verified.is_empty() {
        verified
    } else {
        alive
    };
    // 如果存在多个支持协议且包含 OpenAI Chat，始终默认选 OpenAI Chat
    let recommended_protocol = if supported_protocols.contains(&Protocol::OpenaiChat) {
        Some(Protocol::OpenaiChat)
    } else {
        supported_protocols.first().copied()
    };

    let mut probe_details: Vec<ProtocolProbeDetail> = results.into_iter().map(|(_, mut d)| {
        if recommended_protocol.is_some() {
            d.supported = supported_protocols.contains(&d.protocol);
        }
        d
    }).collect();
    // 保证详情顺序稳定：OpenaiChat -> OpenaiResponses -> Anthropic -> Gemini
    probe_details.sort_by_key(|d| match d.protocol {
        Protocol::OpenaiChat => 0,
        Protocol::OpenaiResponses => 1,
        Protocol::Anthropic => 2,
        Protocol::Gemini => 3,
    });

    let mut discovered_models = Vec::new();
    let mut disc_seen = HashSet::new();
    for src in [
        v1_cat.models.as_slice(),
        anth_cat.models.as_slice(),
        gem_cat.as_slice(),
    ] {
        for raw in src {
            let s = raw.trim();
            if !s.is_empty() && disc_seen.insert(s.to_owned()) {
                discovered_models.push(s.to_owned());
            }
        }
    }
    discovered_models.sort();

    if let Some(rec) = recommended_protocol {
        DetectProtocolsOutcome {
            ok: true,
            recommended_protocol: Some(rec),
            supported_protocols,
            probe_details,
            discovered_models,
            error: None,
        }
    } else {
        let error = if any_auth {
            "API Key 无效或未通过上游鉴权 (HTTP 401/403)".to_owned()
        } else {
            "未能探测到兼容的接口协议，请检查服务地址、API Key 或网络连接".to_owned()
        };
        DetectProtocolsOutcome {
            ok: false,
            recommended_protocol: None,
            supported_protocols: Vec::new(),
            probe_details,
            discovered_models,
            error: Some(error),
        }
    }
}
