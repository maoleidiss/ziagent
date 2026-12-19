//! 多平台 IM 入站监听与流式/分片回复适配器（Telegram/Discord/飞书/QQ/微信/企业微信）。
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as WsMsg;

use super::codec::{
    BoundedDedup, DEDUP_CAP, FeishuPbFrame, chunk_markdown_safe, markdown_to_qq_plain,
    persist_platform_field, save_platform_profile,
};
use super::gateway_qr;
use super::qq_media::{
    QqInboundAttachment, qq_ark_text, qq_download_attachments, qq_effective_session_name,
    qq_group_on_output, qq_handle_command, qq_parse_attachments, qq_quoted_text,
    qq_send_pending_media, qq_send_reply_text,
};
use super::media_out;
use super::{ChannelRuntime, ConnectionState, PlatformConfig, PlatformId, TurnProgress, dispatch_inbound_draft, dispatch_inbound_final};
use crate::protocol::{DisplayAttachment, ImageInput};
use ziagent_harness::command_service::AttachmentInput;

fn inbound_cap(kind: &str) -> u64 {
    match kind {
        "image" => 20 * 1024 * 1024,
        "audio" => 50 * 1024 * 1024,
        _ => 100 * 1024 * 1024,
    }
}

/// 入站媒体落盘路由：图片走视觉输入，其余作附件输入，并追加 [附件: ...] 注记；
/// 下载失败/超限由调用方写注记，禁止静默丢弃。
fn route_inbound(
    filename: &str,
    kind: &str,
    media_type: &str,
    bytes: Vec<u8>,
    images: &mut Vec<ImageInput>,
    attachments: &mut Vec<AttachmentInput>,
    notes: &mut Vec<String>,
) {
    let size = bytes.len();
    let label = match kind {
        "image" => "图片",
        "audio" => "音频",
        "video" => "视频",
        _ => "文件",
    };
    notes.push(format!("[附件: {filename}（{label}，{size} 字节）]"));
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    if kind == "image" {
        let mt = if media_type.is_empty() { "image/png" } else { media_type };
        images.push(ImageInput { label: filename.to_owned(), media_type: mt.to_owned(), base64: encoded });
    } else {
        attachments.push(AttachmentInput {
            label: filename.to_owned(),
            kind: kind.to_owned(),
            media_type: (!media_type.is_empty()).then(|| media_type.to_owned()),
            path: None,
            base64: Some(encoded),
            blob_sha256: None,
            text: None,
            size_bytes: Some(size as u64),
        });
    }
}

fn append_notes(mut text: String, notes: &[String]) -> String {
    for note in notes {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(note);
    }
    if text.trim().is_empty() {
        "[附件消息]".to_owned()
    } else {
        text
    }
}

// ── 1. Telegram (getUpdates 长轮询 + editMessageText 流式编辑) ──────────

pub(super) async fn run_telegram(ctx: &ChannelRuntime) -> Result<(), String> {
    let token = ctx
        .config
        .field(&["botToken", "bot_token"])
        .ok_or("缺少 Bot Token")?;
    let base = format!("https://api.telegram.org/bot{token}");
    let me = ctx
        .http
        .get(format!("{base}/getMe"))
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| format!("Telegram 连接失败：{e}"))?;
    if !me.status().is_success() {
        return Err(format!("Telegram 鉴权失败（HTTP {}）", me.status()));
    }
    ctx.set_state(ConnectionState::Connected, Some("已连接（Long Polling）".into()), None)
        .await;

    let mut offset: i64 = 0;
    let mut stop_rx = ctx.stop.clone();
    loop {
        if *stop_rx.borrow() {
            return Ok(());
        }
        let req = ctx
            .http
            .get(format!("{base}/getUpdates?timeout=30&offset={offset}"))
            .timeout(Duration::from_secs(40))
            .send();
        let resp = tokio::select! {
            r = req => r,
            _ = stop_rx.changed() => return Ok(()),
        };
        let resp = match resp {
            Ok(r) => r,
            Err(_) => {
                if !gateway_qr::sleep_or_stop(&mut stop_rx, Duration::from_secs(3)).await {
                    return Ok(());
                }
                continue;
            }
        };
        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => {
                if !gateway_qr::sleep_or_stop(&mut stop_rx, Duration::from_secs(3)).await {
                    return Ok(());
                }
                continue;
            }
        };
        if body.get("ok").and_then(Value::as_bool) != Some(true) {
            let code = body.get("error_code").and_then(Value::as_i64).unwrap_or(0);
            let desc = body.get("description").and_then(Value::as_str).unwrap_or("");
            if code == 401 {
                return Err(format!("Telegram 鉴权失败（401）：{desc}"));
            }
            let wait = if code == 429 {
                body.pointer("/parameters/retry_after")
                    .and_then(Value::as_i64)
                    .unwrap_or(5)
                    .clamp(1, 60)
            } else if code == 409 {
                5
            } else {
                3
            };
            if !gateway_qr::sleep_or_stop(&mut stop_rx, Duration::from_secs(wait as u64)).await {
                return Ok(());
            }
            continue;
        }
        let Some(updates) = body.get("result").and_then(Value::as_array) else {
            continue;
        };
        for upd in updates {
            let uid = upd.get("update_id").and_then(Value::as_i64).unwrap_or(0);
            if let Some(msg) = upd.get("message")
                && let Some(chat_id) = msg.pointer("/chat/id").and_then(Value::as_i64)
            {
                let sender = msg
                    .pointer("/from/username")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                    .or_else(|| msg.pointer("/from/id").and_then(Value::as_i64).map(|i| i.to_string()))
                    .unwrap_or_default();
                let msg_id = msg
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| uid.to_string());
                let mut text = msg
                    .get("text")
                    .and_then(Value::as_str)
                    .or_else(|| msg.get("caption").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_owned();
                // 入站富媒体：photo/document/voice/video/video_note/audio/download 后走视觉/附件输入；
                // 下载失败或超限写注记进文本，禁止静默丢弃。
                let (mut images, mut in_atts, mut notes): (Vec<ImageInput>, Vec<AttachmentInput>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
                let mut specs: Vec<(String, String, String, String, u64)> = Vec::new();
                let fid = |o: &Value| o.get("file_id").and_then(Value::as_str).unwrap_or("").to_owned();
                let fsize = |o: &Value| o.get("file_size").and_then(Value::as_u64).unwrap_or(0);
                if let Some(p) = msg.get("photo").and_then(Value::as_array).and_then(|a| a.last()) {
                    specs.push((fid(p), format!("telegram_photo_{uid}.jpg"), "image".into(), "image/jpeg".into(), fsize(p)));
                }
                if let Some(doc) = msg.get("document") {
                    let mime = doc.get("mime_type").and_then(Value::as_str).unwrap_or("").to_owned();
                    let kind = if mime.starts_with("image/") { "image" } else if mime.starts_with("video/") { "video" } else if mime.starts_with("audio/") { "audio" } else { "file" };
                    let name = doc.get("file_name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(ToOwned::to_owned).unwrap_or_else(|| format!("telegram_file_{uid}"));
                    specs.push((fid(doc), name, kind.into(), mime, fsize(doc)));
                }
                if let Some(v) = msg.get("voice") {
                    specs.push((fid(v), format!("telegram_voice_{uid}.ogg"), "audio".into(), "audio/ogg".into(), fsize(v)));
                }
                if let Some(v) = msg.get("video") {
                    let name = v.get("file_name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(ToOwned::to_owned).unwrap_or_else(|| format!("telegram_video_{uid}.mp4"));
                    let mime = v.get("mime_type").and_then(Value::as_str).unwrap_or("video/mp4").to_owned();
                    specs.push((fid(v), name, "video".into(), mime, fsize(v)));
                }
                if let Some(v) = msg.get("video_note") {
                    specs.push((fid(v), format!("telegram_video_note_{uid}.mp4"), "video".into(), "video/mp4".into(), fsize(v)));
                }
                if let Some(a) = msg.get("audio") {
                    let name = a.get("file_name").and_then(Value::as_str).filter(|s| !s.is_empty())
                        .or_else(|| a.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()))
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| format!("telegram_audio_{uid}.mp3"));
                    let mime = a.get("mime_type").and_then(Value::as_str).unwrap_or("audio/mpeg").to_owned();
                    specs.push((fid(a), name, "audio".into(), mime, fsize(a)));
                }
                for (file_id, filename, kind, mime, size) in &specs {
                    if file_id.is_empty() {
                        notes.push(format!("[附件无法下载: {filename}（无 file_id）]"));
                        continue;
                    }
                    let cap = inbound_cap(kind).min(20 * 1024 * 1024); // Bot API 下载上限 20MB
                    if *size > cap {
                        notes.push(format!("[附件过大已跳过: {filename}]"));
                        continue;
                    }
                    match tg_download_file(&ctx.http, &base, &token, file_id, cap).await {
                        Ok(bytes) => route_inbound(filename, kind, mime, bytes, &mut images, &mut in_atts, &mut notes),
                        Err(e) => notes.push(format!("[附件下载失败: {filename}（{e}）]")),
                    }
                }
                let has_content = !text.trim().is_empty() || !notes.is_empty() || !images.is_empty() || !in_atts.is_empty();
                text = append_notes(text, &notes);
                if has_content {
                    let (http_s, base_s) = (ctx.http.clone(), base.clone());
                    let (http_e, base_e) = (ctx.http.clone(), base.clone());
                    let media_sink = Arc::new(Mutex::new(Vec::<DisplayAttachment>::new()));
                    dispatch_inbound_draft(
                        ctx,
                        &sender,
                        &chat_id.to_string(),
                        &msg_id,
                        &text,
                        900,
                        4000,
                        move |chunk| {
                            let (http, base) = (http_s.clone(), base_s.clone());
                            async move { tg_send(&http, &base, chat_id, &chunk).await.map(|id| (id > 0).then_some(id)) }
                        },
                        move |mid, chunk| {
                            let (http, base) = (http_e.clone(), base_e.clone());
                            async move { tg_edit(&http, &base, chat_id, mid, &chunk).await }
                        },
                        images,
                        in_atts,
                        media_sink.clone(),
                    )
                    .await;
                    let pending = media_sink.lock().await.drain(..).collect::<Vec<_>>();
                    if !pending.is_empty() {
                        let sname = super::gateway_session_prefix(super::PlatformId::Telegram, &chat_id.to_string());
                        let sdir = ctx.manager.session_dir_by_name(&sname).await;
                        let outcome = tg_flush_media(&ctx.http, &base, chat_id, pending, sdir.as_deref()).await;
                        ctx.notify_delivery(&sname, "telegram", &outcome).await;
                    }
                }
            }
            if uid >= offset {
                offset = uid + 1;
            }
        }
    }
}

pub(super) async fn send_req(req: reqwest::RequestBuilder, label: &str) -> Result<Value, String> {
    let resp = req
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("{label} HTTP {}", resp.status()));
    }
    Ok(resp.json().await.unwrap_or(Value::Null))
}

pub(super) async fn send_req_empty(req: reqwest::RequestBuilder, label: &str) -> Result<(), String> {
    send_req(req, label).await.map(|_| ())
}

async fn send_req_str(req: reqwest::RequestBuilder, label: &str, pointer: &str) -> Result<String, String> {
    let v = send_req(req, label).await?;
    Ok(v.pointer(pointer).and_then(Value::as_str).unwrap_or("").to_owned())
}

async fn run_opcode_ws<F, Fut>(
    ctx: &ChannelRuntime,
    ws_url: &str,
    label: &str,
    identify: Value,
    connected_detail: &str,
    event_types: &[&str],
    wait_ready: bool,
    mut on_event: F,
) -> Result<(), String>
where
    F: FnMut(String, Value, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let (ws, _) = tokio_tungstenite::connect_async(ws_url)
        .await
        .map_err(|e| format!("{label} WS 连接失败：{e}"))?;
    let (mut write, mut read) = ws.split();
    let hello = read.next().await.ok_or_else(|| format!("{label} 未收到 Hello"))?.map_err(|e| e.to_string())?;
    let hello_v: Value = serde_json::from_str(&hello.to_string()).map_err(|e| e.to_string())?;
    let hb_ms = hello_v.pointer("/d/heartbeat_interval").and_then(Value::as_u64).unwrap_or(41_250);
    write.send(WsMsg::Text(identify.to_string().into())).await.map_err(|e| e.to_string())?;
    if !wait_ready {
        ctx.set_state(ConnectionState::Connected, Some(connected_detail.into()), None).await;
    }
    let mut hb = tokio::time::interval(Duration::from_millis(hb_ms));
    hb.tick().await;
    let mut seq: Option<i64> = None;
    let mut ready_announced = !wait_ready;
    let mut dedup = BoundedDedup::new(DEDUP_CAP);
    let mut stop_rx = ctx.stop.clone();

    loop {
        tokio::select! {
            _ = stop_rx.changed() => return Ok(()),
            _ = hb.tick() => {
                let _ = write.send(WsMsg::Text(json!({ "op": 1, "d": seq }).to_string().into())).await;
            }
            frame = read.next() => {
                let msg = match frame {
                    Some(Ok(WsMsg::Close(cf))) => {
                        let code: u16 = cf.as_ref().map(|f| f.code.into()).unwrap_or(0);
                        return Err(match code {
                            4014 => format!("{label} 拒绝意图权限（4014）：请在开发者后台为该机器人开启 MESSAGE_CONTENT 等特权意图后重连"),
                            4004 => format!("{label} 鉴权失败（4004）：Token 无效或已过期，请检查机器人 Token"),
                            _ => format!("{label} WS 连接中断（关闭码 {code}）"),
                        });
                    }
                    Some(Ok(m)) => m,
                    _ => return Err(format!("{label} WS 连接中断")),
                };
                if !msg.is_text() { continue; }
                let Ok(mut v) = serde_json::from_str::<Value>(&msg.to_string()) else { continue };
                if let Some(s) = v.get("s").and_then(Value::as_i64) { seq = Some(s); }
                let ev_type = v.get("t").and_then(Value::as_str).unwrap_or("").to_owned();
                if v.get("op").and_then(Value::as_i64) == Some(7) {
                    return Err(format!("{label} 网关要求重连（op 7），正在重新建立会话"));
                }
                if ev_type == "READY" && !ready_announced {
                    ready_announced = true;
                    ctx.set_state(ConnectionState::Connected, Some(connected_detail.into()), None).await;
                }
                if !event_types.contains(&ev_type.as_str()) { continue; }
                let Some(d) = v.get_mut("d").map(Value::take) else { continue };
                let msg_id = d.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
                if !dedup.insert_if_new(msg_id.clone()) { continue; }
                on_event(ev_type, d, msg_id).await;
            }
        }
    }
}

pub(super) async fn tg_send(http: &reqwest::Client, base: &str, chat_id: i64, text: &str) -> Result<i64, String> {
    let v = send_req(
        http.post(format!("{base}/sendMessage"))
            .json(&json!({ "chat_id": chat_id, "text": text })),
        "Telegram send",
    )
    .await?;
    Ok(v.pointer("/result/message_id").and_then(Value::as_i64).unwrap_or(0))
}

async fn tg_edit(http: &reqwest::Client, base: &str, chat_id: i64, msg_id: i64, text: &str) -> Result<(), String> {
    send_req_empty(
        http.post(format!("{base}/editMessageText"))
            .json(&json!({ "chat_id": chat_id, "message_id": msg_id, "text": text })),
        "Telegram edit",
    )
    .await
}

async fn tg_download_file(http: &reqwest::Client, base: &str, token: &str, file_id: &str, cap: u64) -> Result<Vec<u8>, String> {
    let v = send_req(http.get(format!("{base}/getFile")).query(&[("file_id", file_id)]), "Telegram getFile").await?;
    let path = v.pointer("/result/file_path").and_then(Value::as_str).ok_or("Telegram 未返回 file_path")?;
    media_out::download_limited(http, &format!("https://api.telegram.org/file/bot{token}/{path}"), cap).await
}

/// Telegram 媒体发送：图片/视频/语音/任意文件默认全量支持（URL 直传或 multipart 上传）；
/// 任一失败汇总回执，禁止静默丢失。
async fn tg_flush_media(http: &reqwest::Client, base: &str, chat_id: i64, pending: Vec<DisplayAttachment>, session_dir: Option<&std::path::Path>) -> media_out::DeliveryOutcome {
    let mut sent = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    for att in &pending {
        match tg_send_one(http, base, chat_id, att, session_dir).await {
            Ok(()) => sent += 1,
            Err(e) => {
                crate::daemon_log::write("WARN", &format!("gateway telegram attachment send failed: {e}"));
                failures.push((media_out::attachment_title(att), e));
            }
        }
    }
    if !failures.is_empty() {
        let _ = tg_send(http, base, chat_id, &media_out::failure_note(&failures)).await;
    }
    media_out::DeliveryOutcome { sent, failed: failures.into_iter().map(|(title, _)| title).collect() }
}

pub(super) async fn tg_send_one(http: &reqwest::Client, base: &str, chat_id: i64, att: &DisplayAttachment, session_dir: Option<&std::path::Path>) -> Result<(), String> {
    const TG_CAP: u64 = 50 * 1024 * 1024;
    let r = media_out::resolve(att, session_dir, TG_CAP)?;
    let (method, field) = match r.bucket {
        media_out::MediaBucket::Image => ("sendPhoto", "photo"),
        media_out::MediaBucket::Video => ("sendVideo", "video"),
        media_out::MediaBucket::Audio => {
            if ["ogg", "opus"].contains(&media_out::ext_of(&r.filename).as_str()) {
                ("sendVoice", "voice")
            } else {
                ("sendAudio", "audio")
            }
        }
        media_out::MediaBucket::File => ("sendDocument", "document"),
    };
    let label = format!("Telegram {method}");
    let resp = match &r.source {
        media_out::MediaSource::Url(u) => {
            http.post(format!("{base}/{method}")).timeout(Duration::from_secs(60)).json(&json!({ "chat_id": chat_id, field: u })).send().await
        }
        media_out::MediaSource::Bytes(b) => {
            if (b.len() as u64) > TG_CAP {
                return Err(media_out::byte_cap_note(&r.filename, b.len(), TG_CAP));
            }
            let part = reqwest::multipart::Part::bytes(b.clone())
                .file_name(r.filename.clone())
                .mime_str(&r.media_type)
                .map_err(|e| e.to_string())?;
            let form = reqwest::multipart::Form::new().part(field, part).text("chat_id", chat_id.to_string());
            http.post(format!("{base}/{method}")).timeout(Duration::from_secs(180)).multipart(form).send().await
        }
    };
    let resp = resp.map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("{label} HTTP {status}: {}", body.chars().take(160).collect::<String>()));
    }
    if let Ok(v) = serde_json::from_str::<Value>(&body)
        && v.get("ok").and_then(Value::as_bool) == Some(false)
    {
        return Err(format!("{label}: {}", v.get("description").and_then(Value::as_str).unwrap_or("失败")));
    }
    Ok(())
}

// ── 2. Discord (Gateway WebSocket v10 + PATCH 流式编辑) ─────────────────

pub(super) async fn run_discord(ctx: &ChannelRuntime) -> Result<(), String> {
    let token = ctx.config.field(&["botToken", "bot_token"]).ok_or("缺少 Discord Bot Token")?;
    let gw_resp = send_req(
        ctx.http
            .get("https://discord.com/api/v10/gateway/bot")
            .header("Authorization", format!("Bot {token}")),
        "Discord Gateway 获取失败",
    )
    .await?;
    let gw_url = gw_resp.get("url").and_then(Value::as_str).ok_or("Discord 未返回 gateway url（请检查 Bot Token）")?;
    // Intents: GUILDS(1) | GUILD_MESSAGES(512) | DIRECT_MESSAGES(4096) | MESSAGE_CONTENT(32768)
    let identify = json!({
        "op": 2,
        "d": {
            "token": token,
            "intents": 1 | 512 | 4096 | 32768,
            "properties": { "os": "windows", "browser": "ziagent", "device": "ziagent" }
        }
    });
    run_opcode_ws(
        ctx,
        &format!("{gw_url}/?v=10&encoding=json"),
        "Discord",
        identify,
        "已连接（Gateway WS）",
        &["MESSAGE_CREATE"],
        true,
        |_, d, msg_id| {
            let token = token.clone();
            async move {
                if d.pointer("/author/bot").and_then(Value::as_bool).unwrap_or(false) || msg_id.is_empty() {
                    return;
                }
                let Some(channel_id) = d.get("channel_id").and_then(Value::as_str) else { return };
                let sender = d.pointer("/author/id").and_then(Value::as_str).unwrap_or("");
                let mut text = d.get("content").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                // 入站附件：attachments[] 下载后走视觉/附件输入；失败/超限写注记，禁止静默丢弃。
                let (mut images, mut in_atts, mut notes): (Vec<ImageInput>, Vec<AttachmentInput>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
                if let Some(atts) = d.get("attachments").and_then(Value::as_array) {
                    for a in atts {
                        let url = a.get("url").and_then(Value::as_str).unwrap_or("");
                        let filename = a.get("filename").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("attachment").to_owned();
                        let ct = a.get("content_type").and_then(Value::as_str).unwrap_or("").to_owned();
                        let size = a.get("size").and_then(Value::as_u64).unwrap_or(0);
                        let kind = if ct.starts_with("image/") {
                            "image"
                        } else if ct.starts_with("video/") {
                            "video"
                        } else if ct.starts_with("audio/") {
                            "audio"
                        } else {
                            media_out::classify(&DisplayAttachment { kind: "file".into(), media_type: None, uri: None, title: Some(filename.clone()), size_bytes: None, artifact: None }, &filename).kind_name()
                        };
                        let cap = inbound_cap(kind);
                        if url.is_empty() {
                            notes.push(format!("[附件无法下载: {filename}（无下载地址）]"));
                            continue;
                        }
                        if size > cap {
                            notes.push(format!("[附件过大已跳过: {filename}]"));
                            continue;
                        }
                        match media_out::download_limited(&ctx.http, url, cap).await {
                            Ok(bytes) => route_inbound(&filename, kind, &ct, bytes, &mut images, &mut in_atts, &mut notes),
                            Err(e) => notes.push(format!("[附件下载失败: {filename}（{e}）]")),
                        }
                    }
                }
                text = append_notes(text, &notes);
                if text.trim().is_empty() && images.is_empty() && in_atts.is_empty() {
                    return;
                }
                let (http_s, tok_s, ch_s) = (ctx.http.clone(), token.clone(), channel_id.to_owned());
                let (http_e, tok_e, ch_e) = (ctx.http.clone(), token.clone(), channel_id.to_owned());
                let media_sink = Arc::new(Mutex::new(Vec::<DisplayAttachment>::new()));
                dispatch_inbound_draft(
                    ctx,
                    sender,
                    channel_id,
                    &msg_id,
                    &text,
                    1000,
                    1950,
                    move |chunk| {
                        let (http, tok, ch) = (http_s.clone(), tok_s.clone(), ch_s.clone());
                        async move { discord_send(&http, &tok, &ch, &chunk).await.map(|id| (!id.is_empty()).then_some(id)) }
                    },
                    move |mid, chunk| {
                        let (http, tok, ch) = (http_e.clone(), tok_e.clone(), ch_e.clone());
                        async move { discord_edit(&http, &tok, &ch, &mid, &chunk).await }
                    },
                    images,
                    in_atts,
                    media_sink.clone(),
                )
                .await;
                let pending = media_sink.lock().await.drain(..).collect::<Vec<_>>();
                if !pending.is_empty() {
                    let sname = super::gateway_session_prefix(super::PlatformId::Discord, channel_id);
                    let sdir = ctx.manager.session_dir_by_name(&sname).await;
                    let outcome = discord_flush_media(&ctx.http, &token, channel_id, pending, sdir.as_deref()).await;
                    ctx.notify_delivery(&sname, "discord", &outcome).await;
                }
            }
        },
    )
    .await
}

pub(super) async fn discord_send(http: &reqwest::Client, token: &str, channel_id: &str, content: &str) -> Result<String, String> {
    send_req_str(
        http.post(format!("https://discord.com/api/v10/channels/{channel_id}/messages"))
            .header("Authorization", format!("Bot {token}"))
            .json(&json!({ "content": content })),
        "Discord send",
        "/id",
    )
    .await
}

async fn discord_edit(http: &reqwest::Client, token: &str, channel_id: &str, msg_id: &str, content: &str) -> Result<(), String> {
    send_req_empty(
        http.patch(format!("https://discord.com/api/v10/channels/{channel_id}/messages/{msg_id}"))
            .header("Authorization", format!("Bot {token}"))
            .json(&json!({ "content": content })),
        "Discord edit",
    )
    .await
}

/// Discord 媒体发送：任意附件 multipart 上传（payload_json + files[n]），URL 来源先下载字节；
/// 任一失败汇总回执，禁止静默丢失。
async fn discord_flush_media(http: &reqwest::Client, token: &str, channel_id: &str, pending: Vec<DisplayAttachment>, session_dir: Option<&std::path::Path>) -> media_out::DeliveryOutcome {
    let mut sent = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    for att in &pending {
        match discord_send_one(http, token, channel_id, att, session_dir).await {
            Ok(()) => sent += 1,
            Err(e) => {
                crate::daemon_log::write("WARN", &format!("gateway discord attachment send failed: {e}"));
                failures.push((media_out::attachment_title(att), e));
            }
        }
    }
    if !failures.is_empty() {
        let _ = discord_send(http, token, channel_id, &media_out::failure_note(&failures)).await;
    }
    media_out::DeliveryOutcome { sent, failed: failures.into_iter().map(|(title, _)| title).collect() }
}

pub(super) async fn discord_send_one(http: &reqwest::Client, token: &str, channel_id: &str, att: &DisplayAttachment, session_dir: Option<&std::path::Path>) -> Result<(), String> {
    const DC_CAP: u64 = 25 * 1024 * 1024;
    let r = media_out::resolve(att, session_dir, DC_CAP)?;
    let bytes = match &r.source {
        media_out::MediaSource::Bytes(b) => b.clone(),
        media_out::MediaSource::Url(u) => media_out::download_limited(http, u, DC_CAP).await?,
    };
    if (bytes.len() as u64) > DC_CAP {
        return Err(media_out::byte_cap_note(&r.filename, bytes.len(), DC_CAP));
    }
    let payload = json!({ "content": "", "attachments": [{ "id": 0, "filename": r.filename }] }).to_string();
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(r.filename.clone())
        .mime_str(&r.media_type)
        .map_err(|e| e.to_string())?;
    let form = reqwest::multipart::Form::new().text("payload_json", payload).part("files[0]", part);
    let resp = http
        .post(format!("https://discord.com/api/v10/channels/{channel_id}/messages"))
        .header("Authorization", format!("Bot {token}"))
        .timeout(Duration::from_secs(180))
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Discord send attachment HTTP {status}: {}", body.chars().take(160).collect::<String>()));
    }
    Ok(())
}

// ── 3. 飞书 (官方 WS 长连接 + pbbp2.proto + Card 2.0) ───────────────────

fn feishu_ping_frame(seq_id: u64, service: i32) -> FeishuPbFrame {
    FeishuPbFrame {
        seq_id,
        log_id: 0,
        service,
        method: 0,
        headers: vec![("type".into(), "ping".into())],
        payload: Vec::new(),
    }
}

pub(super) fn feishu_open_base(config: &PlatformConfig) -> &'static str {
    if config.field(&["brand"]).as_deref() == Some("lark") {
        "https://open.larksuite.com"
    } else {
        "https://open.feishu.cn"
    }
}

pub(super) async fn run_feishu(ctx: &mut ChannelRuntime) -> Result<(), String> {
    gateway_qr::ensure_feishu_credentials(ctx).await?;
    if *ctx.stop.borrow() {
        return Ok(());
    }
    let ctx: &ChannelRuntime = &*ctx;
    let app_id = ctx.config.field(&["appId", "app_id"]).ok_or("缺少飞书 App ID")?;
    let app_secret = ctx.config.field(&["appSecret", "app_secret"]).ok_or("缺少飞书 App Secret")?;
    let open_base = feishu_open_base(&ctx.config);
    let ep = send_req(
        ctx.http
            .post(format!("{open_base}/callback/ws/endpoint"))
            .header("locale", "zh")
            .json(&json!({ "AppID": app_id, "AppSecret": app_secret })),
        "飞书 WS 入口获取失败",
    )
    .await?;
    if ep.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err(format!(
            "飞书鉴权失败：{}",
            ep.get("msg").and_then(Value::as_str).unwrap_or("unknown")
        ));
    }
    let wss_url = ep
        .pointer("/data/URL")
        .and_then(Value::as_str)
        .ok_or("飞书未返回 WS URL")?;
    let ping_secs = ep
        .pointer("/data/ClientConfig/PingInterval")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .max(15);
    let service_id = url::Url::parse(wss_url)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "service_id")
                .and_then(|(_, v)| v.parse::<i32>().ok())
        })
        .unwrap_or(0);

    let (ws, _) = tokio_tungstenite::connect_async(wss_url)
        .await
        .map_err(|e| format!("飞书 WS 连接失败：{e}"))?;
    let (mut write, mut read) = ws.split();
    ctx.set_state(ConnectionState::Connected, Some("已连接（飞书长连接）".into()), None)
        .await;

    let mut seq = 1u64;
    let _ = write.send(WsMsg::Binary(feishu_ping_frame(seq, service_id).encode().into())).await;

    let mut hb = tokio::time::interval(Duration::from_secs(ping_secs));
    hb.tick().await;
    let mut dedup = BoundedDedup::new(DEDUP_CAP);
    let mut stop_rx = ctx.stop.clone();
    let mut cached_token: Option<(String, Instant)> = None;

    loop {
        tokio::select! {
            _ = stop_rx.changed() => return Ok(()),
            _ = hb.tick() => {
                seq = seq.wrapping_add(1);
                let _ = write.send(WsMsg::Binary(feishu_ping_frame(seq, service_id).encode().into())).await;
            }
            item = read.next() => {
                let Some(Ok(WsMsg::Binary(bin))) = item else {
                    if item.is_none() { return Err("飞书 WS 连接断开".into()); }
                    continue;
                };
                let Ok(frame) = FeishuPbFrame::decode(&bin) else { continue };
                if frame.method != 1 || frame.header("type") != "event" { continue; }
                // 立即回 ACK 防止飞书重发
                let ack = FeishuPbFrame {
                    seq_id: frame.seq_id,
                    log_id: frame.log_id,
                    service: frame.service,
                    method: frame.method,
                    headers: frame.headers.clone(),
                    payload: br#"{"code":200}"#.to_vec(),
                };
                let _ = write.send(WsMsg::Binary(ack.encode().into())).await;

                let Ok(ev) = serde_json::from_slice::<Value>(&frame.payload) else { continue };
                if ev.pointer("/header/event_type").and_then(Value::as_str) != Some("im.message.receive_v1") {
                    continue;
                }
                let msg_id = ev.pointer("/event/message/message_id").and_then(Value::as_str).unwrap_or("");
                if !dedup.insert_if_new(msg_id.to_owned()) { continue; }
                let chat_id = ev.pointer("/event/message/chat_id").and_then(Value::as_str).unwrap_or("");
                let sender = ev.pointer("/event/sender/sender_id/open_id").and_then(Value::as_str).unwrap_or("");
                let message_type = ev.pointer("/event/message/message_type").and_then(Value::as_str).unwrap_or("");
                let raw_content = ev.pointer("/event/message/content").and_then(Value::as_str).unwrap_or("");
                let content_val: Value = serde_json::from_str(raw_content).unwrap_or(Value::Null);
                let mut text = content_val.get("text").and_then(Value::as_str).map(ToOwned::to_owned).unwrap_or_default();
                if message_type == "post" {
                    text = feishu_post_text(&content_val);
                }
                let text = text.trim().to_owned();
                // 入站富媒体：image/file/audio/media 事件按官方资源接口下载；失败/超限写注记，禁止静默丢弃。
                let mut media_specs: Vec<(String, String, String, String, String)> = Vec::new();
                let ckey = |key: &str| content_val.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                let cname = |key: &str| content_val.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                match message_type {
                    "image" => {
                        let name = cname("file_name");
                        let name = if name.is_empty() { format!("feishu_image_{msg_id}.jpg") } else { name };
                        media_specs.push((ckey("image_key"), "image".into(), name, "image".into(), "image/jpeg".into()));
                    }
                    "file" | "audio" | "media" => {
                        let name = cname("file_name");
                        let name = if name.is_empty() {
                            match message_type {
                                "audio" => format!("feishu_audio_{msg_id}.opus"),
                                "media" => format!("feishu_video_{msg_id}.mp4"),
                                _ => format!("feishu_file_{msg_id}"),
                            }
                        } else {
                            name
                        };
                        let kind = match message_type {
                            "audio" => "audio",
                            "media" => "video",
                            _ => media_out::classify(&DisplayAttachment { kind: "file".into(), media_type: None, uri: None, title: Some(name.clone()), size_bytes: None, artifact: None }, &name).kind_name(),
                        };
                        let mime = media_out::media_type_for_ext(&media_out::ext_of(&name)).to_owned();
                        media_specs.push((ckey("file_key"), "file".into(), name, kind.into(), mime));
                    }
                    _ => {}
                }
                if chat_id.is_empty() || (text.is_empty() && media_specs.is_empty()) { continue; }
                let token = match &cached_token {
                    Some((tok, exp)) if Instant::now() < *exp => tok.clone(),
                    _ => {
                        let fresh = feishu_tenant_token(&ctx.http, open_base, &app_id, &app_secret).await?;
                        cached_token = Some((fresh.clone(), Instant::now() + Duration::from_secs(5400)));
                        fresh
                    }
                };
                let (mut images, mut in_atts, mut notes): (Vec<ImageInput>, Vec<AttachmentInput>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
                for (key, res_type, filename, kind, mime) in &media_specs {
                    let cap = inbound_cap(kind);
                    if key.is_empty() {
                        notes.push(format!("[附件无法下载: {filename}（无资源键）]"));
                        continue;
                    }
                    let url = format!("{open_base}/open-apis/im/v1/messages/{msg_id}/resources/{key}?type={res_type}");
                    match media_out::download_limited_auth(&ctx.http, &url, cap, Some(("Authorization", format!("Bearer {token}")))).await {
                        Ok(bytes) => route_inbound(filename, kind, mime, bytes, &mut images, &mut in_atts, &mut notes),
                        Err(e) => notes.push(format!("[附件下载失败: {filename}（{e}）]")),
                    }
                }
                let text = append_notes(text, &notes);
                let (http_s, tok_s, cid_s, base_s) = (ctx.http.clone(), token.clone(), chat_id.to_owned(), open_base.to_owned());
                let (http_e, tok_e, base_e) = (ctx.http.clone(), token.clone(), open_base.to_owned());
                let media_sink = Arc::new(Mutex::new(Vec::<DisplayAttachment>::new()));
                dispatch_inbound_draft(
                    ctx,
                    sender,
                    chat_id,
                    msg_id,
                    &text,
                    1000,
                    24_000,
                    move |chunk| {
                        let (http, tok, cid, base) = (http_s.clone(), tok_s.clone(), cid_s.clone(), base_s.clone());
                        async move { feishu_send_card(&http, &base, &tok, &cid, &chunk).await.map(|id| (!id.is_empty()).then_some(id)) }
                    },
                    move |mid, chunk| {
                        let (http, tok, base) = (http_e.clone(), tok_e.clone(), base_e.clone());
                        async move { feishu_patch_card(&http, &base, &tok, &mid, &chunk).await }
                    },
                    images,
                    in_atts,
                    media_sink.clone(),
                )
                .await;
                let pending = media_sink.lock().await.drain(..).collect::<Vec<_>>();
                if !pending.is_empty() {
                    let sname = super::gateway_session_prefix(super::PlatformId::Feishu, chat_id);
                    let sdir = ctx.manager.session_dir_by_name(&sname).await;
                    let outcome = feishu_flush_media(&ctx.http, open_base, &token, chat_id, pending, sdir.as_deref()).await;
                    ctx.notify_delivery(&sname, "feishu", &outcome).await;
                }
            }
        }
    }
}

pub(super) async fn feishu_tenant_token(
    http: &reqwest::Client,
    open_base: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<String, String> {
    let v = send_req(
        http.post(format!("{open_base}/open-apis/auth/v3/tenant_access_token/internal"))
            .json(&json!({ "app_id": app_id, "app_secret": app_secret })),
        "飞书鉴权",
    )
    .await?;
    v.get("tenant_access_token")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| "获取飞书 tenant_access_token 失败".into())
}

fn feishu_card_body(markdown: &str) -> String {
    json!({ "schema": "2.0", "body": { "elements": [{ "tag": "markdown", "content": markdown }] } }).to_string()
}

pub(super) async fn feishu_send_card(
    http: &reqwest::Client,
    open_base: &str,
    token: &str,
    chat_id: &str,
    markdown: &str,
) -> Result<String, String> {
    send_req_str(
        http.post(format!("{open_base}/open-apis/im/v1/messages?receive_id_type=chat_id"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "receive_id": chat_id, "msg_type": "interactive", "content": feishu_card_body(markdown) })),
        "飞书发消息失败",
        "/data/message_id",
    )
    .await
}

async fn feishu_patch_card(
    http: &reqwest::Client,
    open_base: &str,
    token: &str,
    msg_id: &str,
    markdown: &str,
) -> Result<(), String> {
    send_req_empty(
        http.patch(format!("{open_base}/open-apis/im/v1/messages/{msg_id}"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "content": feishu_card_body(markdown) })),
        "飞书 PATCH 卡片失败",
    )
    .await
}

/// 飞书富文本（post）事件的纯文本提取：递归收集所有 text 节点。
fn feishu_post_text(v: &Value) -> String {
    fn walk(v: &Value, out: &mut String) {
        match v {
            Value::Object(fields) => {
                if let Some(t) = fields.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                } else if let Some(t) = fields.get("content").and_then(Value::as_str) {
                    out.push_str(t);
                }
                for (k, val) in fields {
                    if k != "text" {
                        walk(val, out);
                    }
                }
            }
            Value::Array(items) => {
                for it in items {
                    walk(it, out);
                }
            }
            _ => {}
        }
    }
    let mut s = String::new();
    walk(v, &mut s);
    s
}

async fn feishu_api_json(req: reqwest::RequestBuilder, label: &str) -> Result<Value, String> {
    let resp = req.timeout(Duration::from_secs(120)).send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("{label} HTTP {status}: {}", body.chars().take(160).collect::<String>()));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    if let Some(code) = v.get("code").and_then(Value::as_i64)
        && code != 0
    {
        return Err(format!("{label}: {}", v.get("msg").and_then(Value::as_str).unwrap_or("失败")));
    }
    Ok(v)
}

/// 飞书媒体发送：图片走图片上传+image 消息；其余（视频/音频/任意文件）走文件上传+file 消息；
/// 任一失败汇总回执，禁止静默丢失。
async fn feishu_flush_media(http: &reqwest::Client, open_base: &str, token: &str, chat_id: &str, pending: Vec<DisplayAttachment>, session_dir: Option<&std::path::Path>) -> media_out::DeliveryOutcome {
    let mut sent = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    for att in &pending {
        match feishu_send_one(http, open_base, token, chat_id, att, session_dir).await {
            Ok(()) => sent += 1,
            Err(e) => {
                crate::daemon_log::write("WARN", &format!("gateway feishu attachment send failed: {e}"));
                failures.push((media_out::attachment_title(att), e));
            }
        }
    }
    if !failures.is_empty() {
        let _ = feishu_send_card(http, open_base, token, chat_id, &media_out::failure_note(&failures)).await;
    }
    media_out::DeliveryOutcome { sent, failed: failures.into_iter().map(|(title, _)| title).collect() }
}

async fn feishu_send_typed(http: &reqwest::Client, open_base: &str, token: &str, chat_id: &str, msg_type: &str, content: Value) -> Result<(), String> {
    feishu_api_json(
        http.post(format!("{open_base}/open-apis/im/v1/messages?receive_id_type=chat_id"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "receive_id": chat_id, "msg_type": msg_type, "content": content.to_string() })),
        "飞书发送媒体消息",
    )
    .await?;
    Ok(())
}

pub(super) async fn feishu_send_one(http: &reqwest::Client, open_base: &str, token: &str, chat_id: &str, att: &DisplayAttachment, session_dir: Option<&std::path::Path>) -> Result<(), String> {
    const FS_CAP: u64 = 30 * 1024 * 1024;
    let r = media_out::resolve(att, session_dir, FS_CAP)?;
    let bytes = match &r.source {
        media_out::MediaSource::Bytes(b) => b.clone(),
        media_out::MediaSource::Url(u) => media_out::download_limited(http, u, FS_CAP).await?,
    };
    if (bytes.len() as u64) > FS_CAP {
        return Err(media_out::byte_cap_note(&r.filename, bytes.len(), FS_CAP));
    }
    match r.bucket {
        media_out::MediaBucket::Image => {
            let part = reqwest::multipart::Part::bytes(bytes)
                .file_name(r.filename.clone())
                .mime_str(&r.media_type)
                .map_err(|e| e.to_string())?;
            let form = reqwest::multipart::Form::new().text("image_type", "message").part("image", part);
            let v = feishu_api_json(
                http.post(format!("{open_base}/open-apis/im/v1/images"))
                    .header("Authorization", format!("Bearer {token}"))
                    .multipart(form),
                "飞书上传图片",
            )
            .await?;
            let key = v.pointer("/data/image_key").and_then(Value::as_str).ok_or("飞书未返回 image_key")?.to_owned();
            feishu_send_typed(http, open_base, token, chat_id, "image", json!({ "image_key": key })).await
        }
        _ => {
            let ext = media_out::ext_of(&r.filename);
            let file_type = match ext.as_str() {
                "pdf" => "pdf",
                "mp4" | "mov" => "mp4",
                "mp3" => "mp3",
                "opus" => "opus",
                "doc" | "docx" => "doc",
                "xls" | "xlsx" => "xls",
                "ppt" | "pptx" => "ppt",
                _ => "stream",
            };
            let part = reqwest::multipart::Part::bytes(bytes)
                .file_name(r.filename.clone())
                .mime_str(&r.media_type)
                .map_err(|e| e.to_string())?;
            let form = reqwest::multipart::Form::new()
                .text("file_type", file_type.to_owned())
                .text("file_name", r.filename.clone())
                .part("file", part);
            let v = feishu_api_json(
                http.post(format!("{open_base}/open-apis/im/v1/files"))
                    .header("Authorization", format!("Bearer {token}"))
                    .multipart(form),
                "飞书上传文件",
            )
            .await?;
            let key = v.pointer("/data/file_key").and_then(Value::as_str).ok_or("飞书未返回 file_key")?.to_owned();
            feishu_send_typed(http, open_base, token, chat_id, "file", json!({ "file_key": key })).await
        }
    }
}

// ── 4. QQ 官方机器人 (OAuth2 + Gateway WS + 被动回复) ───────────────────

pub(super) async fn fetch_qq_access_token(
    http: &reqwest::Client,
    app_id: &str,
    secret: &str,
) -> Result<(String, Instant), String> {
    let tok_v = send_req(
        http.post("https://bots.qq.com/app/getAppAccessToken")
            .json(&json!({ "appId": app_id, "clientSecret": secret })),
        "QQ Token 请求失败",
    )
    .await?;
    let token = tok_v
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("QQ 鉴权失败（未返回 access_token）")?
        .to_owned();
    let ttl = tok_v
        .get("expires_in")
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(7200)
        .saturating_sub(300)
        .max(60);
    Ok((token, Instant::now() + Duration::from_secs(ttl)))
}

pub(super) async fn run_qq(ctx: &mut ChannelRuntime) -> Result<(), String> {
    gateway_qr::ensure_qq_credentials(ctx).await?;
    if *ctx.stop.borrow() {
        return Ok(());
    }
    let ctx: &ChannelRuntime = &*ctx;
    let app_id = ctx.config.field(&["appId", "app_id"]).ok_or("缺少 QQ App ID")?;
    let secret = ctx.config.field(&["secret", "appSecret", "app_secret"]).ok_or("缺少 QQ App Secret")?;
    let (init_token, init_exp) = fetch_qq_access_token(&ctx.http, &app_id, &secret).await?;
    let token_cache = Arc::new(Mutex::new((init_token.clone(), init_exp)));
    let gw_v = send_req(
        ctx.http.get("https://api.sgroup.qq.com/gateway").header("Authorization", format!("QQBot {init_token}")),
        "QQ 网关获取失败",
    )
    .await?;
    let gw_url = gw_v.get("url").and_then(Value::as_str).ok_or("QQ 未返回 gateway url")?;
    // GROUP_AND_C2C_EVENT = 1 << 25
    let identify = json!({
        "op": 2,
        "d": { "token": format!("QQBot {init_token}"), "intents": 1u64 << 25, "shard": [0, 1] }
    });
    run_opcode_ws(
        ctx,
        gw_url,
        "QQ",
        identify,
        "已连接（QQ Bot WS）",
        &["C2C_MESSAGE_CREATE", "GROUP_AT_MESSAGE_CREATE"],
        false,
        |ev_type, d, msg_id| {
            let token_cache = token_cache.clone();
            let app_id = app_id.clone();
            let secret = secret.clone();
            async move {
                let content_owned = d.get("content").and_then(Value::as_str).unwrap_or("").to_owned();
                let atts = qq_parse_attachments(&d);
                let mut content = content_owned.trim().to_owned();
                if content.is_empty() {
                    let quoted = qq_quoted_text(&d);
                    if !quoted.is_empty() {
                        content = quoted;
                    }
                }
                if content.is_empty() && atts.is_empty() {
                    let ark = qq_ark_text(&d);
                    if ark.is_empty() { return; }
                    content = ark;
                }
                let (scope, target_id, sender) = if ev_type == "GROUP_AT_MESSAGE_CREATE" {
                    let gid = d.get("group_openid").and_then(Value::as_str).unwrap_or("");
                    let sid = d.pointer("/author/member_openid").and_then(Value::as_str).unwrap_or("");
                    ("groups", gid, sid)
                } else {
                    let uid = d.pointer("/author/user_openid").and_then(Value::as_str).unwrap_or("");
                    ("users", uid, uid)
                };
                if target_id.is_empty() { return; }
                let token = {
                    let mut guard = token_cache.lock().await;
                    if Instant::now() >= guard.1
                        && let Ok(fresh) = fetch_qq_access_token(&ctx.http, &app_id, &secret).await
                    {
                        *guard = fresh;
                    }
                    guard.0.clone()
                };
                dispatch_qq_turn(ctx, scope, target_id, sender, &msg_id, &content, atts, token).await;
            }
        },
    )
    .await
}

pub(super) async fn qq_reply(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    content: &str,
    msg_seq: u32,
) -> Result<(), String> {
    send_req_empty(
        http.post(format!("https://api.sgroup.qq.com/v2/{scope}/{target_id}/messages"))
            .header("Authorization", format!("QQBot {token}"))
            .json(&json!({ "content": content, "msg_type": 0, "msg_id": msg_id, "msg_seq": msg_seq })),
        "QQ 回复失败",
    )
    .await
}

// ── 4b. QQ 单聊流式（stream_messages，官方原生） ─────────────────────────
// 仅单聊可用：群聊无流式参数。约定（官方文档）：首片不传 stream_msg_id、
// 服务端返回 id 后续携带；同一条流内 msg_seq 一致、index 从 0 递增；
// input_state=1 生成中、10 结束（结束片 content_raw 须以 \n 结尾，否则 QQ
// 客户端会一直停在生成中甚至回滚到首片）。采用 append 增量模式只发新增量。
const QQ_STREAM_SEGMENT_MAX_CHARS: usize = 3000;
const QQ_STREAM_INTERVAL_MS: u64 = 700;

#[derive(Default)]
pub(super) struct QqStreamState {
    stream_id: Option<String>,
    index: u32,
    seq: u32,
    /// 当前分片段已下发原文（不含合成的收尾换行）。
    sent: String,
    sent_chars: usize,
    /// 当前代（同一段答复生成）已下发的全文前缀，跨分段滚动与过程气泡保留，
    /// 用于定位增量起点与判断是否切换到新一代生成。
    gen_sent: String,
    opened: bool,
    closed: bool,
    failed: bool,
    /// 已用过的最大被动回复序号（流式段/纯文本/富媒体共用递增域）。
    pub(super) seq_high: u32,
    /// 回合结束时待发送的答复附件。
    pub(super) pending_media: Vec<DisplayAttachment>,
    /// 过程状态聚合：已完成工具（去重累计）、最近活跃工具、已用时；dirty=有未呈现的状态。
    pub(super) status_done: Vec<String>,
    pub(super) status_active: Vec<String>,
    pub(super) status_elapsed: u64,
    pub(super) status_dirty: bool,
    pub(super) last_status_flush: Option<Instant>,
}

impl QqStreamState {
    pub(super) fn new() -> Self {
        Self {
            seq: 1,
            ..Self::default()
        }
    }

    fn roll_segment(&mut self) {
        self.stream_id = None;
        self.index = 0;
        self.seq += 1;
        self.sent.clear();
        self.sent_chars = 0;
        self.opened = false;
        self.closed = false;
    }

    fn reset_generation(&mut self) {
        self.gen_sent.clear();
        self.roll_segment();
    }
}

async fn qq_stream_chunk(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &QqStreamState,
    delta: &str,
    is_final: bool,
) -> Result<String, String> {
    let content_raw = if is_final && !delta.ends_with('\n') {
        format!("{delta}\n")
    } else {
        delta.to_owned()
    };
    let mut body = json!({
        "input_mode": "append",
        "input_state": if is_final { 10 } else { 1 },
        "index": state.index,
        "content_type": "markdown",
        "content_raw": content_raw,
        "msg_id": msg_id,
        "msg_seq": state.seq,
    });
    if let Some(id) = &state.stream_id {
        body["stream_msg_id"] = Value::String(id.clone());
    }
    let resp = http
        .post(format!(
            "https://api.sgroup.qq.com/v2/users/{target_id}/stream_messages"
        ))
        .header("Authorization", format!("QQBot {token}"))
        .json(&body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "QQ 流式消息 HTTP {status}: {}",
            text.chars().take(200).collect::<String>()
        ));
    }
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok(v.get("id").and_then(Value::as_str).unwrap_or("").to_owned())
}

async fn qq_stream_push(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    delta: &str,
    is_final: bool,
) -> Result<(), String> {
    let id = qq_stream_chunk(http, token, target_id, msg_id, state, delta, is_final).await?;
    if !id.is_empty() {
        state.stream_id = Some(id);
    }
    state.opened = true;
    state.seq_high = state.seq_high.max(state.seq);
    state.index += 1;
    Ok(())
}

async fn qq_stream_close_segment(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
) -> Result<(), String> {
    if state.opened && !state.closed {
        qq_stream_push(http, token, target_id, msg_id, state, "", true).await?;
        state.closed = true;
    }
    Ok(())
}

async fn qq_stream_fail(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
) {
    state.failed = true;
    if state.opened && !state.closed {
        // 尽量补结束帧保住已下发部分，避免客户端超时回滚到首片。
        let _ = qq_stream_close_segment(http, token, target_id, msg_id, state).await;
    }
}

pub(super) async fn qq_send_plain_chunks(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    plain: &str,
    start_seq: u32,
) -> u32 {
    if plain.trim().is_empty() {
        return 0;
    }
    let chunks = chunk_markdown_safe(plain, 3000);
    let sent = chunks.len() as u32;
    for (i, chunk) in chunks.into_iter().enumerate() {
        let _ = qq_reply(
            http,
            token,
            scope,
            target_id,
            msg_id,
            &chunk,
            start_seq + i as u32,
        )
        .await;
    }
    sent
}

async fn qq_stream_fallback(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    out: &str,
) {
    let remainder: &str = if !state.gen_sent.is_empty() && out.starts_with(state.gen_sent.as_str()) {
        &out[state.gen_sent.len()..]
    } else {
        out
    };
    if !remainder.trim().is_empty() {
        let plain = markdown_to_qq_plain(remainder);
        let start_seq = state.seq_high.saturating_add(1).max(1);
        let sent = qq_send_plain_chunks(http, token, "users", target_id, msg_id, &plain, start_seq).await;
        if sent > 0 {
            state.seq_high = start_seq + sent - 1;
        }
    }
    state.gen_sent = out.to_owned();
    state.sent.clear();
    state.sent_chars = 0;
    state.closed = true;
}

fn qq_split_delta(s: &str, budget_chars: usize) -> usize {
    let hard = s
        .char_indices()
        .nth(budget_chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    if hard == 0 {
        return hard;
    }
    match s[..hard].rfind('\n') {
        Some(pos) if s[..pos].chars().count() >= budget_chars / 2 => pos + 1,
        _ => hard,
    }
}

pub(super) async fn qq_stream_on_output(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    out: &str,
    is_final: bool,
) {
    if state.failed {
        if is_final {
            qq_stream_fallback(http, token, target_id, msg_id, state, out).await;
        }
        return;
    }
    // 新一代生成（工具调用后重新生成）与已下发全文前缀不一致：收尾旧段、另起新代。
    if !state.gen_sent.is_empty() && !out.starts_with(state.gen_sent.as_str()) {
        match qq_stream_close_segment(http, token, target_id, msg_id, state).await {
            Ok(()) => state.reset_generation(),
            Err(_) => state.failed = true,
        }
        if state.failed {
            if is_final {
                qq_stream_fallback(http, token, target_id, msg_id, state, out).await;
            }
            return;
        }
    }
    let mut rest_start = state.gen_sent.len();
    loop {
        if state.failed {
            break;
        }
        if rest_start >= out.len() {
            if is_final
                && qq_stream_close_segment(http, token, target_id, msg_id, state)
                    .await
                    .is_err()
            {
                state.failed = true;
            }
            break;
        }
        let delta = &out[rest_start..];
        let dchars = delta.chars().count();
        if state.sent_chars + dchars <= QQ_STREAM_SEGMENT_MAX_CHARS {
            match qq_stream_push(http, token, target_id, msg_id, state, delta, is_final).await {
                Ok(()) => {
                    state.sent.push_str(delta);
                    state.gen_sent.push_str(delta);
                    state.sent_chars += dchars;
                    if is_final {
                        state.closed = true;
                    }
                }
                Err(_) => qq_stream_fail(http, token, target_id, msg_id, state).await,
            }
            break;
        }
        // 当前段将超长上限：填满后以结束帧收尾，滚动到下一段继续发剩余。
        let budget = QQ_STREAM_SEGMENT_MAX_CHARS.saturating_sub(state.sent_chars);
        if budget == 0 {
            match qq_stream_close_segment(http, token, target_id, msg_id, state).await {
                Ok(()) => state.roll_segment(),
                Err(_) => state.failed = true,
            }
            continue;
        }
        let split = qq_split_delta(delta, budget);
        let part = &delta[..split];
        match qq_stream_push(http, token, target_id, msg_id, state, part, true).await {
            Ok(()) => {
                state.gen_sent.push_str(part);
                state.roll_segment();
                rest_start = state.gen_sent.len();
            }
            Err(_) => qq_stream_fail(http, token, target_id, msg_id, state).await,
        }
    }
    if state.failed && is_final {
        qq_stream_fallback(http, token, target_id, msg_id, state, out).await;
    }
}

async fn qq_stream_progress_status(
    http: &reqwest::Client,
    token: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    status: &str,
) {
    if state.failed || status.trim().is_empty() {
        return;
    }
    // 先收尾答复段，再以独立一段发送状态行，最后滚到新段等待后续正文增量；
    // gen_sent 保留，下一代正文仍按已发前缀续发，不会重复已发内容。
    if state.opened && !state.closed {
        if qq_stream_close_segment(http, token, target_id, msg_id, state)
            .await
            .is_err()
        {
            qq_stream_fail(http, token, target_id, msg_id, state).await;
            return;
        }
    }
    state.roll_segment();
    match qq_stream_push(http, token, target_id, msg_id, state, status, true).await {
        Ok(()) => {
            state.closed = true;
            state.roll_segment();
        }
        Err(_) => qq_stream_fail(http, token, target_id, msg_id, state).await,
    }
}

/// 聚合一帧过程状态（已完成去重累计、活跃以最新为准）；渠道只合并呈现一段，禁止逐条拆发。
fn qq_accumulate_status(state: &mut QqStreamState, done: Vec<String>, active: Vec<String>, elapsed_secs: u64) {
    for name in done {
        if !state.status_done.contains(&name) {
            state.status_done.push(name);
        }
    }
    state.status_active = active;
    state.status_elapsed = elapsed_secs;
    state.status_dirty = true;
}

/// 状态节流发送：单聊走独立流式段、群聊走普通消息，一次一句话小结。
/// 非强制阈值 25 秒起、间隔至少 25 秒；强制（回合收尾）阈值 40 秒起、间隔至少 15 秒。
/// 短任务全程不发任何状态消息。
async fn qq_maybe_flush_status(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    force: bool,
) {
    if !state.status_dirty || state.failed {
        return;
    }
    let (min_elapsed, min_gap) = if force { (40, 15) } else { (25, 25) };
    if state.status_elapsed < min_elapsed {
        return;
    }
    if let Some(last) = state.last_status_flush
        && last.elapsed().as_secs() < min_gap
    {
        return;
    }
    let line = media_out::format_process_status(state.status_done.len(), &state.status_active, state.status_elapsed);
    if line.is_empty() {
        state.status_dirty = false;
        return;
    }
    if scope == "users" {
        qq_stream_progress_status(http, token, target_id, msg_id, state, &line).await;
    } else {
        let start = state.seq_high + 1;
        let sent = qq_send_plain_chunks(http, token, scope, target_id, msg_id, &line, start).await;
        if sent > 0 {
            state.seq_high = start + sent - 1;
        }
    }
    state.last_status_flush = Some(Instant::now());
    state.status_dirty = false;
}

async fn dispatch_qq_turn(
    ctx: &ChannelRuntime,
    scope: &str,
    target_id: &str,
    sender: &str,
    msg_id: &str,
    content: &str,
    atts: Vec<QqInboundAttachment>,
    token: String,
) {
    match ctx.authorize_or_bind(sender, content).await {
        Ok(Some(reply)) => {
            let plain = markdown_to_qq_plain(&reply);
            let _ = qq_send_plain_chunks(&ctx.http, &token, scope, target_id, msg_id, &plain, 1).await;
        }
        Ok(None) => {
            if atts.is_empty()
                && let Some(reply) = qq_handle_command(ctx, scope, target_id, content).await
            {
                let mut st = QqStreamState::new();
                qq_send_reply_text(&ctx.http, &token, scope, target_id, msg_id, &reply, &mut st).await;
                return;
            }
            let (images, in_attachments, notes) = qq_download_attachments(&ctx.http, &atts).await;
            let mut text = content.to_owned();
            for note in notes {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&note);
            }
            if text.trim().is_empty() {
                text = "[附件消息]".into();
            }
            let session_name = qq_effective_session_name(scope, target_id);
            let chat_key = format!("{scope}:{target_id}");
            let is_c2c = scope == "users";
            let state = Arc::new(Mutex::new(QqStreamState::new()));
            let state_c = state.clone();
            let state_p = state.clone();
            let (http_f, tok_f, tid_f, mid_f) = (
                ctx.http.clone(),
                token.clone(),
                target_id.to_owned(),
                msg_id.to_owned(),
            );
            let (http_p, tok_p, tid_p, mid_p) = (
                ctx.http.clone(),
                token.clone(),
                target_id.to_owned(),
                msg_id.to_owned(),
            );
            let scope_o = scope.to_owned();
            let scope_p = scope.to_owned();
            let _ = ctx
                .run_turn_streaming_progress(
                    &chat_key,
                    msg_id,
                    &text,
                    if is_c2c {
                        Some(Duration::from_millis(QQ_STREAM_INTERVAL_MS))
                    } else {
                        None
                    },
                    move |out, is_final| {
                        let state = state.clone();
                        let http = http_f.clone();
                        let tok = tok_f.clone();
                        let tid = tid_f.clone();
                        let mid = mid_f.clone();
                        let scope = scope_o.clone();
                        async move {
                            let mut guard = state.lock().await;
                            if scope == "users" {
                                qq_stream_on_output(&http, &tok, &tid, &mid, &mut guard, &out, is_final)
                                    .await;
                            } else {
                                qq_group_on_output(
                                    &http, &tok, &scope, &tid, &mid, &mut guard, &out, is_final,
                                )
                                .await;
                            }
                            Ok(())
                        }
                    },
                    move |ev| {
                        let state = state_p.clone();
                        let http = http_p.clone();
                        let tok = tok_p.clone();
                        let tid = tid_p.clone();
                        let mid = mid_p.clone();
                        let scope = scope_p.clone();
                        async move {
                            let mut guard = state.lock().await;
                            match ev {
                                TurnProgress::Text(segment) => {
                                    if segment.trim().is_empty() {
                                        // 空段忽略
                                    } else if scope == "users" {
                                        // 阶段语句直接发出（独立流式段收尾）
                                        qq_stream_on_output(
                                            &http, &tok, &tid, &mid, &mut guard, &segment, true,
                                        )
                                        .await;
                                    } else {
                                        // 群聊：阶段语句以普通消息直接发出，与终答共用序号域
                                        let plain = markdown_to_qq_plain(&segment);
                                        let start = guard.seq_high + 1;
                                        let sent = qq_send_plain_chunks(&http, &tok, &scope, &tid, &mid, &plain, start).await;
                                        if sent > 0 {
                                            guard.seq_high = start + sent - 1;
                                        }
                                    }
                                }
                                TurnProgress::Status { done, active, elapsed_secs } => {
                                    qq_accumulate_status(&mut guard, done, active, elapsed_secs);
                                    qq_maybe_flush_status(&http, &tok, &scope, &tid, &mid, &mut guard, false).await;
                                }
                                TurnProgress::Attachments(list) => {
                                    // 长任务收尾前把累积状态合并为最后一段小结；短任务不发状态消息。
                                    qq_maybe_flush_status(&http, &tok, &scope, &tid, &mid, &mut guard, true).await;
                                    guard.pending_media.extend(list);
                                }
                            }
                            Ok(())
                        }
                    },
                    images,
                    in_attachments,
                    Some(session_name.clone()),
                )
                .await;
            let mut guard = state_c.lock().await;
            if is_c2c && guard.opened && !guard.closed && !guard.failed {
                let _ = qq_stream_close_segment(&ctx.http, &token, target_id, msg_id, &mut guard).await;
            }
            let session_dir = ctx.manager.session_dir_by_name(&session_name).await;
            let outcome = qq_send_pending_media(&ctx.http, &token, scope, target_id, msg_id, &mut guard, session_dir.as_deref()).await;
            ctx.notify_delivery(&session_name, "qq", &outcome).await;
        }
        Err(()) => {}
    }
}

// ── 5. 微信 (企业微信智能机器人 WS 真流式 / 个人微信 iLink 扫码长轮询) ─

pub(super) async fn run_wechat(ctx: &mut ChannelRuntime) -> Result<(), String> {
    let is_wecom = ctx.mode.contains("企业微信") || ctx.mode.contains("wecom");
    if is_wecom {
        gateway_qr::ensure_wecom_credentials(ctx).await?;
        if *ctx.stop.borrow() {
            return Ok(());
        }
        run_wecom_ws(ctx).await
    } else {
        run_wechat_ilink(ctx).await
    }
}

async fn run_wecom_ws(ctx: &ChannelRuntime) -> Result<(), String> {
    let bot_id = ctx.config.field(&["corpId", "botId", "bot_id"]).ok_or("缺少企业微信 BotID/CorpID")?;
    let secret = ctx.config.field(&["secret", "appSecret"]).ok_or("缺少企业微信 Secret")?;
    let (ws, _) = tokio_tungstenite::connect_async("wss://openws.work.weixin.qq.com")
        .await
        .map_err(|e| format!("企业微信 WS 连接失败：{e}"))?;
    let (mut write, mut read) = ws.split();
    let sub_req = json!({
        "cmd": "aibot_subscribe",
        "headers": { "req_id": uuid::Uuid::new_v4().simple().to_string() },
        "body": { "bot_id": bot_id, "secret": secret }
    });
    write.send(WsMsg::Text(sub_req.to_string().into())).await.map_err(|e| e.to_string())?;
    ctx.set_state(ConnectionState::Connected, Some("已连接（企业微信流式 WS）".into()), None)
        .await;

    let mut ping = tokio::time::interval(Duration::from_secs(30));
    ping.tick().await;
    let mut dedup = BoundedDedup::new(DEDUP_CAP);
    struct WecomTurnState {
        current_stream: String,
        status_line: String,
        done_seen: Vec<String>,
        stash: Vec<DisplayAttachment>,
        last_finalized: String,
    }
    let mut stop_rx = ctx.stop.clone();

    loop {
        tokio::select! {
            _ = stop_rx.changed() => return Ok(()),
            _ = ping.tick() => {
                let frame = json!({ "cmd": "ping", "headers": { "req_id": uuid::Uuid::new_v4().simple().to_string() } });
                let _ = write.send(WsMsg::Text(frame.to_string().into())).await;
            }
            item = read.next() => {
                let Some(Ok(msg)) = item else { return Err("企业微信 WS 连接断开".into()); };
                if !msg.is_text() { continue; }
                let Ok(v) = serde_json::from_str::<Value>(&msg.to_string()) else { continue };
                if v.get("cmd").and_then(Value::as_str) != Some("aibot_msg_callback") { continue; }
                let req_id = v.pointer("/headers/req_id").and_then(Value::as_str).unwrap_or("").to_owned();
                let msg_id = v.pointer("/body/msgid").and_then(Value::as_str).unwrap_or("");
                if !dedup.insert_if_new(msg_id.to_owned()) { continue; }
                let sender = v.pointer("/body/from/userid").and_then(Value::as_str).unwrap_or("");
                let chat_id = v.pointer("/body/chatid").and_then(Value::as_str).unwrap_or(sender);
                let msgtype = v.pointer("/body/msgtype").and_then(Value::as_str).unwrap_or("");
                let mut text = v.pointer("/body/text/content").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                if text.is_empty()
                    && let Some(t) = v.pointer("/body/voice/content").and_then(Value::as_str)
                {
                    text = t.trim().to_owned();
                }
                if !msgtype.is_empty() && msgtype != "text" {
                    // 媒体回调（image/file/voice/video/mixed）：本通道暂不支持下载媒体到本地，
                    // 形成注记交给会话回应，禁止静默丢弃。
                    let note = format!("[收到媒体消息（{msgtype}），当前企业微信机器人通道暂不支持下载该媒体到本地处理]");
                    if text.is_empty() {
                        text = note;
                    } else {
                        text.push('\n');
                        text.push_str(&note);
                    }
                }
                if text.is_empty() { continue; }
                let stream_id = format!("s_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
                match ctx.authorize_or_bind(sender, &text).await {
                    Ok(Some(reply)) => {
                        let f = wecom_stream_frame(&req_id, &stream_id, &reply, true);
                        let _ = write.send(WsMsg::Text(f.to_string().into())).await;
                    }
                    Ok(None) => {
                        if let Some(cmd) = super::parse_remote_command(&text, false) {
                            let reply = ctx.handle_remote_command(chat_id, cmd).await;
                            let f = wecom_stream_frame(&req_id, &stream_id, &reply, true);
                            let _ = write.send(WsMsg::Text(f.to_string().into())).await;
                        } else {
                        let (tx_out, mut rx_out) = tokio::sync::mpsc::channel::<String>(32);
                        let req_id_c = req_id.clone();
                        let wstate = Arc::new(Mutex::new(WecomTurnState {
                            current_stream: stream_id.clone(),
                            status_line: String::new(),
                            done_seen: Vec::new(),
                            stash: Vec::new(),
                            last_finalized: String::new(),
                        }));
                        let (out_state, out_tx, out_req) = (wstate.clone(), tx_out.clone(), req_id_c.clone());
                        let (prog_state, prog_tx, prog_req) = (wstate.clone(), tx_out.clone(), req_id_c.clone());
                        let run_fut = ctx.run_turn_streaming_progress(
                            chat_id,
                            msg_id,
                            &text,
                            Some(Duration::from_millis(500)),
                            move |out, is_final| {
                                let state = out_state.clone();
                                let tx_out = out_tx.clone();
                                let req_id = out_req.clone();
                                async move {
                                    let mut g = state.lock().await;
                                    if is_final {
                                        if out == g.last_finalized {
                                            return Ok(()); // 已定稿发出，避免重复
                                        }
                                        let suffix = if g.stash.is_empty() {
                                            String::new()
                                        } else {
                                            let names: Vec<String> = g.stash.iter().map(media_out::attachment_title).collect();
                                            g.stash.clear();
                                            format!("\n\n以下附件无法在本渠道发送：{}（企业微信流式机器人暂不支持附件发送，请到桌面端查看对应文件）。", names.join("、"))
                                        };
                                        let stream = g.current_stream.clone();
                                        let content = format!("{out}{suffix}");
                                        drop(g);
                                        let f = wecom_stream_frame(&req_id, &stream, &content, true);
                                        let _ = tx_out.send(f.to_string()).await;
                                    } else {
                                        // 状态只并入同一条流的帧后缀滚动更新，不单独发消息。
                                        let suffix = g.status_line.clone();
                                        let stream = g.current_stream.clone();
                                        drop(g);
                                        let content = if suffix.is_empty() { out } else { format!("{out}\n\n{suffix}") };
                                        let f = wecom_stream_frame(&req_id, &stream, &content, false);
                                        let _ = tx_out.send(f.to_string()).await;
                                    }
                                    Ok(())
                                }
                            },
                            move |ev| {
                                let state = prog_state.clone();
                                let tx_out = prog_tx.clone();
                                let req_id = prog_req.clone();
                                async move {
                                    match ev {
                                        TurnProgress::Text(segment) => {
                                            if segment.trim().is_empty() {
                                                return Ok(());
                                            }
                                            // 阶段语句定稿：finish 帧收尾当前流，再起新流承接后续生成。
                                            let mut g = state.lock().await;
                                            let stream = g.current_stream.clone();
                                            g.last_finalized = segment.clone();
                                            g.status_line.clear();
                                            g.current_stream = format!("s_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
                                            drop(g);
                                            let f = wecom_stream_frame(&req_id, &stream, &segment, true);
                                            let _ = tx_out.send(f.to_string()).await;
                                        }
                                        TurnProgress::Status { done, active, elapsed_secs } => {
                                            let mut g = state.lock().await;
                                            for name in done {
                                                if !g.done_seen.contains(&name) {
                                                    g.done_seen.push(name);
                                                }
                                            }
                                            g.status_line = media_out::format_process_status(g.done_seen.len(), &active, elapsed_secs);
                                        }
                                        TurnProgress::Attachments(list) => {
                                            state.lock().await.stash.extend(list);
                                        }
                                    }
                                    Ok(())
                                }
                            },
                            Vec::new(),
                            Vec::new(),
                            None,
                        );
                        tokio::pin!(run_fut);
                        let mut done = false;
                        while !done {
                            tokio::select! {
                                _ = &mut run_fut => { done = true; }
                                Some(payload) = rx_out.recv() => {
                                    let _ = write.send(WsMsg::Text(payload.into())).await;
                                }
                            }
                        }
                        while let Ok(payload) = rx_out.try_recv() {
                            let _ = write.send(WsMsg::Text(payload.into())).await;
                        }
                        }
                    }
                    Err(()) => {}
                }
            }
        }
    }
}

fn wecom_stream_frame(req_id: &str, stream_id: &str, content: &str, finish: bool) -> Value {
    json!({
        "cmd": "aibot_respond_msg",
        "headers": { "req_id": req_id },
        "body": {
            "msgtype": "stream",
            "stream": { "id": stream_id, "finish": finish, "content": content }
        }
    })
}

pub(super) fn ilink_base_url(config: &PlatformConfig) -> String {
    let raw = config
        .field(&["baseUrl", "base_url"])
        .unwrap_or_else(|| "https://ilinkai.weixin.qq.com".to_owned());
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.ends_with("/ilink/bot") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/ilink/bot")
    }
}

fn wechat_uin_header() -> String {
    let bytes = uuid::Uuid::new_v4();
    let num = u32::from_le_bytes([bytes.as_bytes()[0], bytes.as_bytes()[1], bytes.as_bytes()[2], bytes.as_bytes()[3]]);
    base64::engine::general_purpose::STANDARD.encode(num.to_string().as_bytes())
}

async fn run_wechat_ilink(ctx: &mut ChannelRuntime) -> Result<(), String> {
    let mut base = ilink_base_url(&ctx.config);
    let mut token = if ctx.config.qr_login {
        String::new()
    } else {
        ctx.config.field(&["token"]).unwrap_or_default()
    };
    let mut stop_rx = ctx.stop.clone();

    if token.is_empty() {
        let qr_req = ctx
            .http
            .get(format!("{base}/get_bot_qrcode?bot_type=3"))
            .timeout(Duration::from_secs(15))
            .send();
        let qr_resp = tokio::select! {
            r = qr_req => r.map_err(|e| format!("获取微信扫码登录码失败：{e}"))?,
            _ = stop_rx.changed() => return Ok(()),
        };
        let qr_v: Value = qr_resp.json().await.map_err(|e| e.to_string())?;
        let qrcode = qr_v.get("qrcode").and_then(Value::as_str).ok_or("微信未返回 qrcode")?;
        let qr_url = qr_v
            .get("qrcode_img_content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(qrcode)
            .to_owned();
        ctx.set_state(
            ConnectionState::Pairing,
            Some("请使用微信扫描二维码登录".into()),
            Some(qr_url.clone()),
        )
        .await;
        let deadline = Instant::now() + Duration::from_secs(300);
        while Instant::now() < deadline {
            if *stop_rx.borrow() {
                return Ok(());
            }
            let st_req = ctx
                .http
                .get(format!("{base}/get_qrcode_status?qrcode={qrcode}"))
                .header("iLink-App-ClientVersion", "1")
                .timeout(Duration::from_secs(35))
                .send();
            let resp = tokio::select! {
                r = st_req => r.map_err(|e| format!("轮询微信扫码状态失败：{e}"))?,
                _ = stop_rx.changed() => return Ok(()),
            };
            let st: Value = resp.json().await.map_err(|e| e.to_string())?;
            if let Some(bt) = st.get("bot_token").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                token = bt.to_owned();
                ctx.config.fields.insert("token".into(), token.clone());
                if let Some(bu) = st.get("baseurl").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    ctx.config.fields.insert("baseUrl".into(), bu.to_owned());
                    base = ilink_base_url(&ctx.config);
                }
                let uid = st.get("ilink_user_id").and_then(Value::as_str).map(ToOwned::to_owned);
                ctx.config.qr_login = false;
                gateway_qr::auto_allow_user(ctx, uid.as_deref()).await;
                save_platform_profile(PlatformId::Wechat, &ctx.config);
                ctx.in_pairing_phase.store(false, Ordering::Release);
                ctx.set_state(
                    ConnectionState::Connecting,
                    Some("微信扫码成功，正在建立长轮询…".into()),
                    None,
                )
                .await;
                break;
            }
            match st.get("status").and_then(Value::as_str) {
                Some("scaned" | "scanned") => {
                    ctx.set_state(
                        ConnectionState::Pairing,
                        Some("已扫码，请在手机微信上点击「确认登录」".into()),
                        Some(qr_url.clone()),
                    )
                    .await;
                }
                Some("expired") => return Err("微信登录二维码已过期，请点击刷新重新生成".into()),
                _ => {}
            }
            if !gateway_qr::sleep_or_stop(&mut stop_rx, Duration::from_secs(2)).await {
                return Ok(());
            }
        }
        if token.is_empty() {
            return Err("微信扫码登录超时，请点击刷新重试".into());
        }
    }

    ctx.set_state(ConnectionState::Connected, Some("已连接（微信 iLink）".into()), None)
        .await;
    let mut cursor = String::new();
    let mut dedup = BoundedDedup::new(DEDUP_CAP);

    loop {
        if *stop_rx.borrow() {
            return Ok(());
        }
        let poll_req = ctx
            .http
            .post(format!("{base}/getupdates"))
            .header("Authorization", format!("Bearer {token}"))
            .header("authorizationtype", "ilink_bot_token")
            .header("X-WECHAT-UIN", wechat_uin_header())
            .json(&json!({ "get_updates_buf": cursor, "base_info": { "channel_version": "0.1" } }))
            .timeout(Duration::from_secs(42))
            .send();
        let resp = tokio::select! {
            r = poll_req => r.map_err(|e| format!("微信 getupdates 失败：{e}"))?,
            _ = stop_rx.changed() => return Ok(()),
        };
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        if body.get("errcode").and_then(Value::as_i64) == Some(-14) {
            ctx.config.fields.remove("token");
            save_platform_profile(PlatformId::Wechat, &ctx.config);
            ctx.in_pairing_phase.store(true, Ordering::Release);
            return Err("微信会话已过期，请重新扫码连接".into());
        }
        if let Some(msgs) = body.get("msgs").and_then(Value::as_array) {
            for m in msgs {
                let msg_id = m
                    .get("message_id")
                    .and_then(|v| v.as_str().map(ToOwned::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
                    .unwrap_or_default();
                if !dedup.insert_if_new(msg_id.clone()) {
                    continue;
                }
                let sender = m.get("from_user_id").and_then(Value::as_str).unwrap_or("");
                let ctx_tok = m.get("context_token").and_then(Value::as_str).unwrap_or("");
                let mut text_owned = m
                    .get("item_list")
                    .and_then(Value::as_array)
                    .and_then(|items| {
                        items.iter().find_map(|i| {
                            i.pointer("/text_item/text")
                                .and_then(Value::as_str)
                                .or_else(|| i.pointer("/voice_item/text").and_then(Value::as_str))
                        })
                    })
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                // 媒体 item（图片/文件/视频/语音二进制）：iLink 媒体需加密 CDN 下载后才能落盘，
                // 当前先形成注记交给会话回应，禁止静默丢弃。
                if let Some(items) = m.get("item_list").and_then(Value::as_array) {
                    let has_media = items.iter().any(|i| {
                        i.get("image_item").is_some()
                            || i.get("file_item").is_some()
                            || i.get("video_item").is_some()
                            || (i.get("voice_item").is_some()
                                && i.pointer("/voice_item/text").and_then(Value::as_str).map_or(true, |t| t.trim().is_empty()))
                    });
                    if has_media {
                        let note = "[收到媒体附件（图片/文件/媒体），当前微信通道暂不支持下载该媒体到本地处理]";
                        if text_owned.is_empty() {
                            text_owned = note.to_owned();
                        } else {
                            text_owned.push('\n');
                            text_owned.push_str(note);
                        }
                    }
                }
                let text = text_owned.as_str();
                if sender.is_empty() || text.is_empty() {
                    continue;
                }
                // 记住该联系人最近一次对话的上下文令牌，供普通页面主动发送微信文本时使用。
                if !ctx_tok.is_empty() {
                    persist_platform_field(
                        PlatformId::Wechat,
                        &format!("ctx:{}", super::sanitize_session_key(sender)),
                        ctx_tok.to_owned(),
                    );
                }
                let (http, base_c, tok, to, ctok) = (
                    ctx.http.clone(),
                    base.clone(),
                    token.clone(),
                    sender.to_owned(),
                    ctx_tok.to_owned(),
                );
                // iLink 不支持编辑消息：不发占位废话，仅终态发送
                dispatch_inbound_final(ctx, sender, sender, &msg_id, text, Vec::new(), Vec::new(), move |out| {
                    let (http, base_c, tok, to, ctok) =
                        (http.clone(), base_c.clone(), tok.clone(), to.clone(), ctok.clone());
                    async move {
                        let _ = ilink_send(&http, &base_c, &tok, &to, &ctok, &out).await;
                    }
                })
                .await;
            }
        }
        if let Some(next_buf) = body.get("get_updates_buf").and_then(Value::as_str)
            && !next_buf.is_empty()
        {
            cursor = next_buf.to_owned();
        }
    }
}

pub(super) async fn ilink_send(
    http: &reqwest::Client,
    base: &str,
    token: &str,
    to_user: &str,
    context_token: &str,
    text: &str,
) -> Result<(), String> {
    send_req_empty(
        http.post(format!("{base}/sendmessage"))
            .header("Authorization", format!("Bearer {token}"))
            .header("authorizationtype", "ilink_bot_token")
            .header("X-WECHAT-UIN", wechat_uin_header())
            .json(&json!({
                "msg": {
                    "from_user_id": "",
                    "to_user_id": to_user,
                    "client_id": uuid::Uuid::new_v4().simple().to_string(),
                    "message_type": 2,
                    "message_state": 2,
                    "context_token": context_token,
                    "item_list": [{ "type": 1, "text_item": { "text": text } }]
                },
                "base_info": { "channel_version": "0.1" }
            })),
        "微信 sendmessage 失败",
    )
    .await
}
