//! 专用生图模型 1 对 1 路由客户端（兼容 OpenAI `/v1/images/{generations,edits}` 与 Gemini `:generateContent`）。

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};
use ziagent_core::message::{ImageMediaType, MimeType as _};

use crate::{ConfigError, ModelConfig, Protocol};

#[derive(Clone, Debug)]
pub struct ImageGenInput {
    pub bytes: Vec<u8>,
    pub media_type: String,
    pub filename: String,
}

#[derive(Clone, Debug, Default)]
pub struct ImageGenRequest {
    pub prompt: String,
    pub size: Option<String>,
    pub aspect_ratio: Option<String>,
    pub count: u8,
    pub input_images: Vec<ImageGenInput>,
}

#[derive(Clone, Debug)]
pub struct GeneratedImage {
    pub bytes: Vec<u8>,
    pub media_type: String,
    pub revised_prompt: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ImageGenResponse {
    pub model: String,
    pub images: Vec<GeneratedImage>,
    pub text: Option<String>,
}

fn looks_like_openai_image_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.contains("gpt-image")
        || lower.contains("dall-e")
        || lower.contains("chatgpt-image")
        || lower.contains("flux")
        || lower.contains("kolors")
        || lower.contains("seedream")
        || lower.contains("recraft")
        || lower.contains("ideogram")
}

fn openai_v1_base(raw_base: &str) -> String {
    let clean = raw_base.trim().trim_end_matches('/');
    let lower = clean.to_ascii_lowercase();
    if lower.ends_with("/v1") || lower.ends_with("/openai") {
        clean.to_owned()
    } else if lower.ends_with("/v1beta") {
        format!("{}/v1", &clean[..clean.len() - 7])
    } else if lower.ends_with("/v1alpha") {
        format!("{}/v1", &clean[..clean.len() - 8])
    } else {
        format!("{clean}/v1")
    }
}

fn gemini_v1beta_base(raw_base: &str) -> String {
    let clean = raw_base.trim().trim_end_matches('/');
    let lower = clean.to_ascii_lowercase();
    if lower.ends_with("/v1beta") || lower.ends_with("/v1alpha") {
        clean.to_owned()
    } else if lower.ends_with("/v1") {
        format!("{}/v1beta", &clean[..clean.len() - 3])
    } else {
        format!("{clean}/v1beta")
    }
}

fn infer_media_type(bytes: &[u8], hinted: Option<&str>) -> String {
    if let Some(mt) = ImageMediaType::sniff(bytes) {
        return mt.to_mime_type().to_owned();
    }
    if let Some(raw) = hinted.map(str::trim).filter(|s| s.starts_with("image/")) {
        return raw.to_owned();
    }
    "image/png".to_owned()
}

fn decode_b64_image(raw: &str, hinted_mime: Option<&str>) -> Option<(Vec<u8>, String)> {
    let trimmed = raw.trim();
    let (data_mime, payload) = if let Some(rest) = trimmed.strip_prefix("data:")
        && let Some((head, body)) = rest.split_once(";base64,")
    {
        (Some(head.trim()), body.trim())
    } else {
        (hinted_mime, trimmed)
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    let mime = infer_media_type(&bytes, data_mime);
    Some((bytes, mime))
}

async fn download_image_url(http: &reqwest::Client, url: &str) -> Result<(Vec<u8>, String), ConfigError> {
    let resp = http
        .get(url)
        .send()
        .await
        .map_err(|e| ConfigError::Invalid(format!("下载生成图片失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(ConfigError::Invalid(format!(
            "下载生成图片失败：HTTP {}",
            resp.status()
        )));
    }
    let header_mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_owned());
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| ConfigError::Invalid(format!("读取生成图片字节失败：{e}")))?
        .to_vec();
    let mime = infer_media_type(&bytes, header_mime.as_deref());
    Ok((bytes, mime))
}

fn extract_error_detail(status: reqwest::StatusCode, text: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(text)
        && let Some(msg) = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .or_else(|| v["message"].as_str())
    {
        return format!("HTTP {}: {}", status.as_u16(), msg.trim());
    }
    let snippet: String = text.trim().chars().take(300).collect();
    if snippet.is_empty() {
        format!("HTTP {}", status.as_u16())
    } else {
        format!("HTTP {}: {snippet}", status.as_u16())
    }
}

fn build_multipart_edit_body(
    model: &str,
    prompt: &str,
    size: Option<&str>,
    count: u8,
    inputs: &[ImageGenInput],
) -> (String, Vec<u8>) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let boundary = format!("----ZiAgentImageEditBoundary{nanos}");
    let mut body = Vec::new();
    let push_text = |buf: &mut Vec<u8>, name: &str, val: &str| {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n").as_bytes(),
        );
    };
    push_text(&mut body, "model", model);
    push_text(&mut body, "prompt", prompt);
    push_text(&mut body, "n", &count.to_string());
    if let Some(sz) = size.map(str::trim).filter(|s| !s.is_empty()) {
        push_text(&mut body, "size", sz);
    }
    let field_name = if inputs.len() > 1 { "image[]" } else { "image" };
    for (idx, img) in inputs.iter().enumerate() {
        let fname = if img.filename.trim().is_empty() {
            format!("image_{idx}.png")
        } else {
            img.filename.replace('"', "_")
        };
        let mime = if img.media_type.trim().is_empty() {
            "image/png"
        } else {
            img.media_type.trim()
        };
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"{field_name}\"; filename=\"{fname}\"\r\nContent-Type: {mime}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(&img.bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn parse_openai_images_response(
    http: &reqwest::Client,
    model: &str,
    body: Value,
) -> Result<ImageGenResponse, ConfigError> {
    let arr = body["data"]
        .as_array()
        .ok_or_else(|| ConfigError::Invalid("生图接口返回缺少 data 数组".into()))?;
    let mut images = Vec::with_capacity(arr.len());
    for item in arr {
        let revised = item["revised_prompt"].as_str().map(str::to_owned);
        if let Some(b64) = item["b64_json"].as_str()
            && let Some((bytes, media_type)) = decode_b64_image(b64, None)
        {
            images.push(GeneratedImage {
                bytes,
                media_type,
                revised_prompt: revised,
            });
            continue;
        }
        if let Some(url) = item["url"].as_str().map(str::trim).filter(|u| !u.is_empty()) {
            let (bytes, media_type) = download_image_url(http, url).await?;
            images.push(GeneratedImage {
                bytes,
                media_type,
                revised_prompt: revised,
            });
        }
    }
    if images.is_empty() {
        return Err(ConfigError::Invalid("生图接口未返回有效图片数据".into()));
    }
    Ok(ImageGenResponse {
        model: model.to_owned(),
        images,
        text: None,
    })
}

async fn call_openai_images(
    http: &reqwest::Client,
    cfg: &ModelConfig,
    api_key: &str,
    req: &ImageGenRequest,
) -> Result<ImageGenResponse, ConfigError> {
    let v1 = openai_v1_base(&cfg.base_url);
    let count = req.count.clamp(1, 4);
    let resp = if req.input_images.is_empty() {
        let url = format!("{v1}/images/generations");
        let mut payload = json!({
            "model": cfg.model,
            "prompt": req.prompt,
            "n": count,
            "response_format": "b64_json",
        });
        if let Some(size) = req.size.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            payload["size"] = Value::String(size.to_owned());
        }
        let mut r = http
            .post(&url)
            .bearer_auth(api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ConfigError::Invalid(format!("调用生图接口失败：{e}")))?;
        if r.status() == reqwest::StatusCode::BAD_REQUEST {
            let text = r.text().await.unwrap_or_default();
            if text.to_ascii_lowercase().contains("response_format") {
                payload.as_object_mut().map(|m| m.remove("response_format"));
                r = http
                    .post(&url)
                    .bearer_auth(api_key)
                    .json(&payload)
                    .send()
                    .await
                    .map_err(|e| ConfigError::Invalid(format!("调用生图接口失败：{e}")))?;
            } else {
                return Err(ConfigError::Invalid(format!(
                    "生图请求失败（{}）",
                    extract_error_detail(reqwest::StatusCode::BAD_REQUEST, &text)
                )));
            }
        }
        r
    } else {
        let url = format!("{v1}/images/edits");
        let (ct, body) = build_multipart_edit_body(
            &cfg.model,
            &req.prompt,
            req.size.as_deref(),
            count,
            &req.input_images,
        );
        http.post(&url)
            .bearer_auth(api_key)
            .header(reqwest::header::CONTENT_TYPE, ct)
            .body(body)
            .send()
            .await
            .map_err(|e| ConfigError::Invalid(format!("调用图生图/编辑接口失败：{e}")))?
    };

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| ConfigError::Invalid(format!("读取生图响应失败：{e}")))?;
    if !status.is_success() {
        return Err(ConfigError::Invalid(format!(
            "生图请求失败（{}）",
            extract_error_detail(status, &text)
        )));
    }
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| ConfigError::Invalid(format!("解析生图响应 JSON 失败：{e}")))?;
    parse_openai_images_response(http, &cfg.model, val).await
}

async fn call_gemini_generate_image(
    http: &reqwest::Client,
    cfg: &ModelConfig,
    api_key: &str,
    req: &ImageGenRequest,
) -> Result<ImageGenResponse, (bool, ConfigError)> {
    let base = gemini_v1beta_base(&cfg.base_url);
    let url = format!("{base}/models/{}:generateContent", cfg.model);
    let mut parts = Vec::with_capacity(1 + req.input_images.len());
    for img in &req.input_images {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&img.bytes);
        parts.push(json!({
            "inlineData": {
                "mimeType": img.media_type,
                "data": encoded,
            }
        }));
    }
    parts.push(json!({ "text": req.prompt }));
    let mut gen_cfg = json!({
        "responseModalities": ["TEXT", "IMAGE"],
    });
    if let Some(ar) = req
        .aspect_ratio
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        gen_cfg["imageConfig"] = json!({ "aspectRatio": ar });
    }
    let payload = json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": gen_cfg,
    });
    let resp = http
        .post(&url)
        .header("x-goog-api-key", api_key)
        .bearer_auth(api_key)
        .json(&payload)
        .send()
        .await
        .map_err(|e| (false, ConfigError::Invalid(format!("调用 Gemini 生图失败：{e}"))))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| (false, ConfigError::Invalid(format!("读取 Gemini 响应失败：{e}"))))?;
    if !status.is_success() {
        let lower = text.to_ascii_lowercase();
        let should_fallback_openai = lower.contains("/v1/images/generations")
            || lower.contains("/v1/images/edits")
            || status == reqwest::StatusCode::NOT_FOUND;
        return Err((
            should_fallback_openai,
            ConfigError::Invalid(format!(
                "生图请求失败（{}）",
                extract_error_detail(status, &text)
            )),
        ));
    }
    let val: Value = serde_json::from_str(&text)
        .map_err(|e| (false, ConfigError::Invalid(format!("解析 Gemini 响应失败：{e}"))))?;
    let mut images = Vec::new();
    let mut texts = Vec::new();
    if let Some(cands) = val["candidates"].as_array() {
        for cand in cands {
            if let Some(cparts) = cand["content"]["parts"].as_array() {
                for p in cparts {
                    if let Some(t) = p["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        texts.push(t.to_owned());
                    }
                    let inline = p.get("inlineData").or_else(|| p.get("inline_data"));
                    if let Some(inline) = inline
                        && let Some(data) = inline["data"].as_str()
                    {
                        let mime = inline["mimeType"]
                            .as_str()
                            .or_else(|| inline["mime_type"].as_str());
                        if let Some((bytes, media_type)) = decode_b64_image(data, mime) {
                            images.push(GeneratedImage {
                                bytes,
                                media_type,
                                revised_prompt: None,
                            });
                        }
                    }
                }
            }
        }
    }
    if images.is_empty() {
        let hint = texts.join("\n");
        let msg = if hint.is_empty() {
            "Gemini 生图接口未返回图片数据".to_owned()
        } else {
            format!("生图模型未返回图片：{hint}")
        };
        return Err((false, ConfigError::Invalid(msg)));
    }
    Ok(ImageGenResponse {
        model: cfg.model.clone(),
        images,
        text: (!texts.is_empty()).then(|| texts.join("\n")),
    })
}

pub async fn generate_images(
    config: &ModelConfig,
    req: ImageGenRequest,
) -> Result<ImageGenResponse, ConfigError> {
    if req.prompt.trim().is_empty() {
        return Err(ConfigError::Invalid("生图提示词 prompt 不能为空".into()));
    }
    let Some((_, model_cfg)) = config.resolved_image_model_config()? else {
        return Err(ConfigError::Invalid(
            "尚未配置生图模型，请先在「设置 → 模型 → 生图模型」中选择生图模型".into(),
        ));
    };
    let api_key = model_cfg.api_key()?;
    let http = crate::bridge::shared_http_client(
        &model_cfg.base_url,
        model_cfg.timeout_secs.clamp(30, 300),
    )?;
    if model_cfg.protocol == Protocol::Gemini && !looks_like_openai_image_model(&model_cfg.model) {
        match call_gemini_generate_image(&http, &model_cfg, &api_key, &req).await {
            Ok(res) => Ok(res),
            Err((true, _)) => call_openai_images(&http, &model_cfg, &api_key, &req).await,
            Err((false, err)) => Err(err),
        }
    } else {
        call_openai_images(&http, &model_cfg, &api_key, &req).await
    }
}
