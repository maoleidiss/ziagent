//! QQ 附件收发与历史会话（入站下载、出站上传富媒体、会话列表/切换/历史查看）。
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use super::channels::{
    QqStreamState, qq_reply, qq_send_plain_chunks, qq_stream_on_output, send_req, send_req_empty,
};
use super::codec::markdown_to_qq_plain;
use super::media_out;
use super::{ChannelRuntime, PlatformId};
use crate::protocol::{DisplayAttachment, ImageInput};
use ziagent_harness::command_service::AttachmentInput;

// ── 4c. QQ 附件收发与历史会话 ───────────────────────────────────────────
// 入站：事件 attachments（图片/语音/视频/文件）下载后，图片走视觉输入，
// 其余作为附件输入交给会话，并以文本注记说明文件名、语音转写文本。
// 出站：最终答复附带的附件先上传（URL 直传 / 小文件 base64 直传 / 大文件分片）
// 取得 file_info，再以富媒体消息发送。出站类型不被支持时降级为文件类型重试。
// 历史：每会话固定一个会话名，退出后在 QQ 内用 /历史 查看、/会话列表 列出、
// /切换 回到旧会话、/新对话 开新会话；指针保存在平台配置中。

#[derive(Clone, Debug, Default)]
pub(super) struct QqInboundAttachment {
    pub(super) url: String,
    pub(super) filename: String,
    pub(super) content_type: String,
    pub(super) size: u64,
    pub(super) voice_wav_url: String,
    pub(super) asr_refer_text: String,
}

fn qq_collect_attachments(v: &Value, out: &mut Vec<QqInboundAttachment>) {
    if let Some(arr) = v.get("attachments").and_then(Value::as_array) {
        for a in arr {
            let att = QqInboundAttachment {
                url: a.get("url").and_then(Value::as_str).unwrap_or("").to_owned(),
                filename: a.get("filename").and_then(Value::as_str).unwrap_or("").to_owned(),
                content_type: a
                    .get("content_type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                size: a.get("size").and_then(Value::as_u64).unwrap_or(0),
                voice_wav_url: a
                    .get("voice_wav_url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                asr_refer_text: a
                    .get("asr_refer_text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            };
            if !att.url.is_empty() || !att.voice_wav_url.is_empty() {
                out.push(att);
            }
        }
    }
    if let Some(elements) = v.get("msg_elements").and_then(Value::as_array) {
        for el in elements {
            qq_collect_attachments(el, out);
        }
    }
}

pub(super) fn qq_parse_attachments(d: &Value) -> Vec<QqInboundAttachment> {
    let mut out = Vec::new();
    qq_collect_attachments(d, &mut out);
    out.truncate(9);
    out
}

fn qq_element_texts(v: &Value, out: &mut Vec<String>) {
    if let Some(elements) = v.get("msg_elements").and_then(Value::as_array) {
        for el in elements {
            if let Some(t) = el.get("content").and_then(Value::as_str) {
                let t = t.trim();
                if !t.is_empty() {
                    out.push(t.to_owned());
                }
            }
            qq_element_texts(el, out);
        }
    }
}

pub(super) fn qq_quoted_text(d: &Value) -> String {
    let mut v = Vec::new();
    qq_element_texts(d, &mut v);
    v.join("\n")
}

pub(super) fn qq_ark_text(d: &Value) -> String {
    let Some(ark) = d.get("ark_data") else {
        return String::new();
    };
    let fields = ark.get("fields");
    let get = |obj: Option<&Value>, data: &Value, key: &str| -> String {
        obj.and_then(|f| f.get(key))
            .or_else(|| data.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let title = get(fields, ark, "title");
    let desc = get(fields, ark, "desc");
    let prompt = ark.get("prompt").and_then(Value::as_str).unwrap_or("").trim();
    let mut parts: Vec<String> = Vec::new();
    if !title.is_empty() {
        parts.push(title);
    }
    if !desc.is_empty() {
        parts.push(desc);
    }
    if parts.is_empty() && !prompt.is_empty() {
        parts.push(prompt.to_owned());
    }
    parts.join("\n")
}

fn qq_attachment_kind(att: &QqInboundAttachment) -> &'static str {
    let ct = att.content_type.to_ascii_lowercase();
    let ext = att
        .filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct == "voice"
        || ct.starts_with("audio/")
        || ["mp3", "wav", "ogg", "flac", "m4a", "aac", "silk", "amr"].contains(&ext.as_str())
    {
        return "audio";
    }
    if ct.starts_with("image/")
        || ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&ext.as_str())
    {
        return "image";
    }
    if ct.starts_with("video/") || ["mp4", "mov", "mkv", "webm", "avi"].contains(&ext.as_str()) {
        return "video";
    }
    "file"
}

fn qq_guess_media_type(kind: &str, att: &QqInboundAttachment) -> String {
    let ct = att.content_type.to_ascii_lowercase();
    if ct.starts_with("image/") || ct.starts_with("audio/") || ct.starts_with("video/") {
        return ct;
    }
    let ext = att
        .filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png".into(),
        "jpg" | "jpeg" => "image/jpeg".into(),
        "gif" => "image/gif".into(),
        "webp" => "image/webp".into(),
        "mp3" => "audio/mpeg".into(),
        "wav" => "audio/wav".into(),
        "ogg" => "audio/ogg".into(),
        "flac" => "audio/flac".into(),
        "m4a" => "audio/mp4".into(),
        "mp4" => "video/mp4".into(),
        "mov" => "video/quicktime".into(),
        _ => match kind {
            "image" => "image/png".into(),
            "audio" => "audio/wav".into(),
            "video" => "video/mp4".into(),
            _ => String::new(),
        },
    }
}

fn qq_ext_suffix(att: &QqInboundAttachment) -> &'static str {
    match att.content_type.to_ascii_lowercase().as_str() {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "voice" => ".wav",
        "video/mp4" => ".mp4",
        "audio/mpeg" => ".mp3",
        "audio/wav" => ".wav",
        "audio/ogg" => ".ogg",
        _ => "",
    }
}

async fn qq_download_limited(
    http: &reqwest::Client,
    url: &str,
    cap: u64,
) -> Result<Vec<u8>, String> {
    media_out::download_limited(http, url, cap).await
}

pub(super) async fn qq_download_attachments(
    http: &reqwest::Client,
    atts: &[QqInboundAttachment],
) -> (Vec<ImageInput>, Vec<AttachmentInput>, Vec<String>) {
    let mut images: Vec<ImageInput> = Vec::new();
    let mut attachments: Vec<AttachmentInput> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for (idx, att) in atts.iter().enumerate() {
        let kind = qq_attachment_kind(att);
        let is_voice = att.content_type == "voice";
        let url = if is_voice && !att.voice_wav_url.is_empty() {
            &att.voice_wav_url
        } else {
            &att.url
        };
        let filename = if att.filename.trim().is_empty() {
            format!("attachment_{}{}", idx + 1, qq_ext_suffix(att))
        } else {
            att.filename.clone()
        };
        if url.is_empty() {
            notes.push(format!("[附件无法下载: {filename}（无下载地址）]"));
            continue;
        }
        let cap: u64 = match kind {
            "image" => 20 * 1024 * 1024,
            "audio" => 50 * 1024 * 1024,
            _ => 100 * 1024 * 1024,
        };
        if att.size > cap {
            notes.push(format!("[附件过大已跳过: {filename}]"));
            continue;
        }
        let bytes = match qq_download_limited(http, url, cap).await {
            Ok(b) => b,
            Err(e) => {
                notes.push(format!("[附件下载失败: {filename}（{e}）]"));
                continue;
            }
        };
        if is_voice && !att.asr_refer_text.trim().is_empty() {
            notes.push(format!("[语音转写] {}", att.asr_refer_text.trim()));
        }
        let kind_label = match kind {
            "image" => "图片",
            "audio" => {
                if is_voice {
                    "语音"
                } else {
                    "音频"
                }
            }
            "video" => "视频",
            _ => "文件",
        };
        notes.push(format!(
            "[附件: {filename}（{kind_label}，{} 字节）]",
            bytes.len()
        ));
        let media_type = qq_guess_media_type(kind, att);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        if kind == "image" {
            images.push(ImageInput {
                label: filename,
                media_type,
                base64: encoded,
            });
        } else {
            attachments.push(AttachmentInput {
                label: filename,
                kind: kind.to_owned(),
                media_type: (!media_type.is_empty()).then_some(media_type),
                path: None,
                base64: Some(encoded),
                blob_sha256: None,
                text: None,
                size_bytes: Some(bytes.len() as u64),
            });
        }
    }
    (images, attachments, notes)
}

fn qq_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn qq_md5_hex(data: &[u8]) -> String {
    use digest::Digest as _;
    qq_hex(&md5::Md5::digest(data))
}

fn qq_sha1_hex(data: &[u8]) -> String {
    use digest::Digest as _;
    qq_hex(&sha1::Sha1::digest(data))
}

fn qq_media_file_type(kind: &str, media_type: &str, filename: &str) -> u32 {
    let mt = media_type.to_ascii_lowercase();
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match kind {
        "image"
            if ["png", "jpg", "jpeg"].contains(&ext.as_str())
                || mt == "image/png"
                || mt == "image/jpeg" =>
        {
            1
        }
        "video" if ext == "mp4" || mt == "video/mp4" => 2,
        "audio" if ["silk", "mp3", "wav", "flac", "ogg"].contains(&ext.as_str()) => 3,
        _ => 4,
    }
}

enum QqMediaSource {
    Url(String),
    Bytes(Vec<u8>),
}

fn qq_resolve_media_source(att: &DisplayAttachment, session_dir: Option<&Path>) -> Result<(QqMediaSource, String), String> {
    let resolved = media_out::resolve(att, session_dir, 200 * 1024 * 1024)?;
    let source = match resolved.source {
        media_out::MediaSource::Url(u) => QqMediaSource::Url(u),
        media_out::MediaSource::Bytes(b) => QqMediaSource::Bytes(b),
    };
    Ok((source, resolved.filename))
}

async fn qq_upload_media(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    file_type: u32,
    filename: &str,
    source: &QqMediaSource,
) -> Result<String, String> {
    let base = format!("https://api.sgroup.qq.com/v2/{scope}/{target_id}");
    let auth = format!("QQBot {token}");
    let file_info_of = |v: &Value| -> Result<String, String> {
        v.get("file_info")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| "QQ 上传未返回 file_info".to_owned())
    };
    match source {
        QqMediaSource::Url(url) => {
            let v = send_req(
                http.post(format!("{base}/files"))
                    .header("Authorization", &auth)
                    .json(&json!({ "file_type": file_type, "url": url, "srv_send_msg": false })),
                "QQ 上传附件失败",
            )
            .await?;
            file_info_of(&v)
        }
        QqMediaSource::Bytes(bytes) if bytes.len() <= 4_900_000 => {
            let v = send_req(
                http.post(format!("{base}/files"))
                    .header("Authorization", &auth)
                    .json(&json!({
                        "file_type": file_type,
                        "file_name": filename,
                        "file_data": base64::engine::general_purpose::STANDARD.encode(bytes),
                        "srv_send_msg": false,
                    })),
                "QQ 上传附件失败",
            )
            .await?;
            file_info_of(&v)
        }
        QqMediaSource::Bytes(bytes) => {
            let prep = send_req(
                http.post(format!("{base}/upload_prepare"))
                    .header("Authorization", &auth)
                    .json(&json!({
                        "file_type": file_type,
                        "file_name": filename,
                        "file_size": bytes.len().to_string(),
                        "md5": qq_md5_hex(bytes),
                        "sha1": qq_sha1_hex(bytes),
                        "md5_10m": qq_md5_hex(&bytes[..bytes.len().min(10_002_432)]),
                    })),
                "QQ 上传准备失败",
            )
            .await?;
            let upload_id = prep
                .get("upload_id")
                .and_then(Value::as_str)
                .ok_or("QQ 未返回 upload_id")?
                .to_owned();
            let mut parts: Vec<Value> = prep
                .get("parts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            parts.sort_by_key(|p| p.get("index").and_then(Value::as_u64).unwrap_or(0));
            if parts.is_empty() {
                return Err("QQ 未返回上传分片".into());
            }
            let mut offset = 0usize;
            for part in &parts {
                if offset >= bytes.len() {
                    break;
                }
                let url = part
                    .get("presigned_url")
                    .and_then(Value::as_str)
                    .ok_or("QQ 未返回分片地址")?;
                let block_size: usize = part
                    .get("block_size")
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                    .unwrap_or(5 * 1024 * 1024) as usize;
                let end = (offset + block_size).min(bytes.len());
                let slice = &bytes[offset..end];
                let resp = http
                    .put(url)
                    .body(slice.to_vec())
                    .timeout(Duration::from_secs(120))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("QQ 分片上传 HTTP {}", resp.status()));
                }
                let _ = send_req(
                    http.post(format!("{base}/upload_part_finish"))
                        .header("Authorization", &auth)
                        .json(&json!({
                            "upload_id": upload_id,
                            "part_index": part.get("index").and_then(Value::as_u64).unwrap_or(0),
                            "block_size": slice.len().to_string(),
                            "md5": qq_md5_hex(slice),
                        })),
                    "QQ 分片完成失败",
                )
                .await?;
                offset = end;
            }
            let v = send_req(
                http.post(format!("{base}/files"))
                    .header("Authorization", &auth)
                    .json(&json!({
                        "file_type": file_type,
                        "file_name": filename,
                        "upload_id": upload_id,
                        "srv_send_msg": false,
                    })),
                "QQ 上传附件失败",
            )
            .await?;
            file_info_of(&v)
        }
    }
}

pub(super) async fn qq_send_one_media(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    att: &DisplayAttachment,
    seq: u32,
    session_dir: Option<&Path>,
) -> Result<(), String> {
    let (source, filename) = qq_resolve_media_source(att, session_dir)?;
    if let QqMediaSource::Bytes(b) = &source
        && b.len() > 200 * 1024 * 1024
    {
        return Err("文件超过 200MB 上限".into());
    }
    let file_type = qq_media_file_type(
        &att.kind,
        att.media_type.as_deref().unwrap_or(""),
        &filename,
    );
    let file_info = match qq_upload_media(http, token, scope, target_id, file_type, &filename, &source).await {
        Ok(v) => v,
        Err(e) => {
            if file_type == 4 {
                return Err(e);
            }
            qq_upload_media(http, token, scope, target_id, 4, &filename, &source).await?
        }
    };
    send_req_empty(
        http.post(format!(
            "https://api.sgroup.qq.com/v2/{scope}/{target_id}/messages"
        ))
        .header("Authorization", format!("QQBot {token}"))
        .json(&json!({
            "msg_type": 7,
            "media": { "file_info": file_info },
            "msg_id": msg_id,
            "msg_seq": seq,
        })),
        "QQ 发送附件失败",
    )
    .await
}

pub(super) async fn qq_send_pending_media(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    session_dir: Option<&Path>,
) -> media_out::DeliveryOutcome {
    if state.pending_media.is_empty() {
        return media_out::DeliveryOutcome::default();
    }
    let pending: Vec<DisplayAttachment> = state.pending_media.drain(..).collect();
    let mut sent = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    for att in &pending {
        let seq = state.seq_high + 1;
        match qq_send_one_media(http, token, scope, target_id, msg_id, att, seq, session_dir).await {
            Ok(()) => {
                state.seq_high = seq;
                sent += 1;
            }
            Err(e) => {
                crate::daemon_log::write("WARN", &format!("gateway qq attachment send failed: {e}"));
                failures.push((media_out::attachment_title(att), e));
            }
        }
    }
    if !failures.is_empty() {
        let note = media_out::failure_note(&failures);
        let seq = state.seq_high + 1;
        match qq_reply(http, token, scope, target_id, msg_id, &note, seq).await {
            Ok(()) => state.seq_high = seq,
            Err(e) => crate::daemon_log::write("WARN", &format!("gateway qq attachment failure note failed: {e}")),
        }
    }
    media_out::DeliveryOutcome { sent, failed: failures.into_iter().map(|(title, _)| title).collect() }
}

pub(super) fn qq_effective_session_name(scope: &str, target_id: &str) -> String {
    super::gateway_effective_session_name(PlatformId::Qq, &format!("{scope}:{target_id}"))
}

pub(super) fn qq_format_ts(ms: u64) -> String {
    if ms == 0 {
        return "未知时间".into();
    }
    let secs = (ms / 1000).saturating_add(8 * 3600);
    let days = (secs / 86400) as i64;
    let tod = secs % 86400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", tod / 3600, (tod % 3600) / 60)
}

pub(super) async fn qq_handle_command(
    ctx: &ChannelRuntime,
    scope: &str,
    target_id: &str,
    content: &str,
) -> Option<String> {
    // 远程命令统一由网关共享解析/执行（全渠道共用，含会话指针与历史格式化）；
    // QQ 仅保留流式发送通道差异。
    let cmd = super::parse_remote_command(content, false)?;
    Some(ctx.handle_remote_command(&format!("{scope}:{target_id}"), cmd).await)
}

pub(super) async fn qq_send_reply_text(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    text: &str,
    state: &mut QqStreamState,
) {
    let plain = markdown_to_qq_plain(text);
    if scope == "users" {
        let mut tmp = QqStreamState::new();
        qq_stream_on_output(http, token, target_id, msg_id, &mut tmp, &plain, true).await;
        state.seq_high = state.seq_high.max(tmp.seq_high);
        return;
    }
    let start = state.seq_high + 1;
    let sent = qq_send_plain_chunks(http, token, scope, target_id, msg_id, &plain, start).await;
    if sent > 0 {
        state.seq_high = start + sent - 1;
    }
}

pub(super) async fn qq_group_on_output(
    http: &reqwest::Client,
    token: &str,
    scope: &str,
    target_id: &str,
    msg_id: &str,
    state: &mut QqStreamState,
    out: &str,
    is_final: bool,
) {
    if !is_final {
        return;
    }
    let plain = markdown_to_qq_plain(out);
    let start = state.seq_high + 1;
    let sent = qq_send_plain_chunks(http, token, scope, target_id, msg_id, &plain, start).await;
    if sent > 0 {
        state.seq_high = start + sent - 1;
    }
}

#[cfg(test)]
mod qq_media_tests {
    use super::*;

    #[test]
    fn parses_attachments_and_kinds() {
        let d = json!({
            "content": "",
            "attachments": [
                { "url": "https://x/a.png", "filename": "a.png", "content_type": "image/png", "size": 12 },
                { "url": "https://x/v.silk", "filename": "v.silk", "content_type": "voice", "voice_wav_url": "https://x/v.wav", "asr_refer_text": "你好世界" }
            ],
            "msg_elements": [
                { "content": "引用文字", "attachments": [
                    { "url": "https://x/f.pdf", "filename": "f.pdf", "content_type": "file" }
                ]}
            ]
        });
        let atts = qq_parse_attachments(&d);
        assert_eq!(atts.len(), 3);
        assert_eq!(qq_attachment_kind(&atts[0]), "image");
        assert_eq!(qq_attachment_kind(&atts[1]), "audio");
        assert_eq!(atts[1].asr_refer_text, "你好世界");
        assert_eq!(qq_attachment_kind(&atts[2]), "file");
        assert_eq!(qq_quoted_text(&d), "引用文字");
    }

    #[test]
    fn media_file_type_mapping() {
        assert_eq!(qq_media_file_type("image", "image/png", "a.png"), 1);
        assert_eq!(qq_media_file_type("image", "image/gif", "a.gif"), 4);
        assert_eq!(qq_media_file_type("video", "video/mp4", "a.mp4"), 2);
        assert_eq!(qq_media_file_type("audio", "audio/wav", "a.wav"), 3);
        assert_eq!(qq_media_file_type("file", "", "a.pdf"), 4);
    }

    #[test]
    fn generation_and_timestamp() {
        let prefix = "im-qq-users_ABC";
        assert_eq!(super::super::gateway_generation_of(prefix, prefix), 1);
        assert_eq!(super::super::gateway_generation_of("im-qq-users_ABC-g3", prefix), 3);
        assert_eq!(qq_format_ts(0), "未知时间");
        assert_eq!(qq_format_ts(1_704_067_200_000), "2024-01-01 08:00");
    }
}
