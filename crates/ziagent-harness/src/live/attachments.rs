use std::path::Path;

use base64::Engine as _;
use ziagent_core::message::{
    AudioMediaType, DocumentMediaType, ImageMediaType, MimeType as _, UserContent, VideoMediaType,
};
use ziagent_runtime::prelude::{Attachment, MessagePart};

use crate::HarnessError;
use crate::command_service::AttachmentInput;

const MAX_INLINE_TEXT_BYTES: u64 = 128 * 1024;
/// 一次性粘贴收纳的纯文本附件走内联 text 通道,上限独立于文件路径解码(2 MiB)。
const MAX_PASTED_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_INLINE_MEDIA_BYTES: u64 = 32 * 1024 * 1024;
const MAX_INLINE_VIDEO_BYTES: u64 = 32 * 1024 * 1024;

pub(super) fn format_size_short(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{bytes} B")
    }
}

fn decode_attachment_bytes(att: &AttachmentInput, max_bytes: u64) -> Option<Vec<u8>> {
    if let Some(b64) = att.base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let payload = b64.strip_prefix("data:").and_then(|r| r.split_once(";base64,").map(|(_, d)| d)).unwrap_or(b64);
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload) && (bytes.len() as u64) <= max_bytes {
            return Some(bytes);
        }
    }
    let p = att.path.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    let meta = std::fs::metadata(p).ok()?;
    (meta.is_file() && meta.len() > 0 && meta.len() <= max_bytes).then(|| std::fs::read(p).ok()).flatten()
}

fn infer_audio_mime(att: &AttachmentInput) -> Option<AudioMediaType> {
    if let Some(mt) = att.media_type.as_deref().and_then(|m| AudioMediaType::from_mime_type(&m.trim().to_ascii_lowercase())) {
        return Some(mt);
    }
    match Path::new(att.path.as_deref().unwrap_or(&att.label)).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)?.as_str() {
        "wav" => Some(AudioMediaType::WAV), "mp3" => Some(AudioMediaType::MP3), "aiff" | "aif" => Some(AudioMediaType::AIFF),
        "aac" => Some(AudioMediaType::AAC), "ogg" | "opus" => Some(AudioMediaType::OGG), "flac" => Some(AudioMediaType::FLAC),
        "m4a" => Some(AudioMediaType::M4A), _ => None,
    }
}

fn infer_video_mime(att: &AttachmentInput) -> Option<VideoMediaType> {
    if let Some(mt) = att.media_type.as_deref().and_then(|m| VideoMediaType::from_mime_type(&m.trim().to_ascii_lowercase())) {
        return Some(mt);
    }
    match Path::new(att.path.as_deref().unwrap_or(&att.label)).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)?.as_str() {
        "mp4" | "m4v" => Some(VideoMediaType::MP4), "mov" => Some(VideoMediaType::MOV), "webm" => Some(VideoMediaType::WEBM),
        "avi" => Some(VideoMediaType::AVI), "mpeg" | "mpg" => Some(VideoMediaType::MPEG),
        "flv" => Some(VideoMediaType::FLV), "wmv" => Some(VideoMediaType::WMV),
        "3gp" => Some(VideoMediaType::ThreeGP), "mkv" => Some(VideoMediaType::MKV), _ => None,
    }
}

fn with_filename_param(mut content: UserContent, label: &str) -> UserContent {
    let clean = label.trim();
    if clean.is_empty() {
        return content;
    }
    let meta = serde_json::json!({ "filename": clean });
    match &mut content {
        UserContent::Document(d) => d.additional_params = Some(meta),
        UserContent::Video(v) => v.additional_params = Some(meta),
        _ => {}
    }
    content
}

pub(super) fn ingest_command_attachments(existing_text: &str, attachments: &[AttachmentInput]) -> Result<(Vec<String>, Vec<Attachment>), HarnessError> {
    let mut notes = Vec::new();
    let mut parts = Vec::new();
    for att in attachments {
        let kind = att.kind.trim().to_ascii_lowercase();
        let path_str = att.path.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let display_ref = path_str.unwrap_or(att.label.as_str());
        let meta_suffix = match (att.media_type.as_deref().filter(|s| !s.is_empty()), att.size_bytes) {
            (Some(m), Some(sz)) => format!(" ({m}, {})", format_size_short(sz)),
            (None, Some(sz)) => format!(" ({})", format_size_short(sz)),
            (Some(m), None) => format!(" ({m})"),
            (None, None) => String::new(),
        };
        let push_note = |notes: &mut Vec<String>, note: String| {
            if !path_str.is_some_and(|p| existing_text.contains(p)) { notes.push(note); }
        };
        match kind.as_str() {
            "image" => {
                if let Some(bytes) = decode_attachment_bytes(att, MAX_INLINE_MEDIA_BYTES)
                    && let Ok((mt, norm)) = ziagent_tools::normalize_image_bytes(att.media_type.as_deref(), bytes)
                {
                    let label = if att.label.to_ascii_lowercase().ends_with(".bmp") && mt == ImageMediaType::PNG {
                        format!("{}.png", &att.label[..att.label.len() - 4])
                    } else { att.label.clone() };
                    parts.push(Attachment { label, content: UserContent::image_base64(base64::engine::general_purpose::STANDARD.encode(&norm), Some(mt), None) });
                } else {
                    push_note(&mut notes, format!("[附加 image: {display_ref}{meta_suffix}]"));
                }
            }
            "text" => {
                let inline = att.text.as_deref().filter(|t| !t.is_empty() && t.len() as u64 <= MAX_PASTED_TEXT_BYTES).map(str::to_owned)
                    .or_else(|| decode_attachment_bytes(att, MAX_INLINE_TEXT_BYTES).and_then(|b| ziagent_tools::decode_text_bytes(&b).map(|(_, t)| t)).filter(|t| t.len() as u64 <= MAX_INLINE_TEXT_BYTES));
                if let Some(content) = inline {
                    notes.push(format!("<attached_file name=\"{}\" path=\"{display_ref}\">\n{}\n</attached_file>", att.label, content.trim_end()));
                } else {
                    push_note(&mut notes, format!("[附加 text: {display_ref}{meta_suffix}]"));
                }
            }
            "document" => {
                let is_pdf = att.media_type.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("application/pdf")) || att.label.to_ascii_lowercase().ends_with(".pdf");
                if is_pdf {
                    if let Some(bytes) = decode_attachment_bytes(att, MAX_INLINE_MEDIA_BYTES) {
                        push_note(&mut notes, format!("[附加 document: {display_ref}{meta_suffix}]"));
                        let doc = UserContent::document_base64(base64::engine::general_purpose::STANDARD.encode(bytes), Some(DocumentMediaType::PDF));
                        parts.push(Attachment { label: att.label.clone(), content: with_filename_param(doc, &att.label) });
                    } else {
                        push_note(&mut notes, format!("[附加 document: {display_ref}{meta_suffix} — 超出内联上限 32 MB，未内联二进制]"));
                    }
                } else if let Some(p) = path_str && let Ok((ext, preview)) = ziagent_tools::extract_document_preview(Path::new(p)) && !preview.trim().is_empty() && preview.len() <= 32768 {
                    notes.push(format!("<attached_document name=\"{}\" format=\"{ext}\" path=\"{p}\">\n{}\n</attached_document>", att.label, preview.trim_end()));
                } else {
                    push_note(&mut notes, format!("[附加 document: {display_ref}{meta_suffix}]"));
                }
            }
            "audio" => {
                if let Some(mt) = infer_audio_mime(att) && let Some(bytes) = decode_attachment_bytes(att, MAX_INLINE_MEDIA_BYTES) {
                    push_note(&mut notes, format!("[附加 audio: {display_ref}{meta_suffix}]"));
                    parts.push(Attachment { label: att.label.clone(), content: UserContent::audio_base64(base64::engine::general_purpose::STANDARD.encode(bytes), Some(mt)) });
                } else {
                    push_note(&mut notes, format!("[附加 audio: {display_ref}{meta_suffix} — 未能内联（超出 32 MB 或格式不支持）]"));
                }
            }
            "video" => {
                if let Some(mt) = infer_video_mime(att) && let Some(bytes) = decode_attachment_bytes(att, MAX_INLINE_VIDEO_BYTES) {
                    push_note(&mut notes, format!("[附加 video: {display_ref}{meta_suffix}]"));
                    let vid = UserContent::video_base64(base64::engine::general_purpose::STANDARD.encode(bytes), Some(mt));
                    parts.push(Attachment { label: att.label.clone(), content: with_filename_param(vid, &att.label) });
                } else {
                    push_note(&mut notes, format!("[附加 video: {display_ref}{meta_suffix} — 未能内联（超出 32 MB 或格式不支持）]"));
                }
            }
            "folder" => push_note(&mut notes, format!("[附加 folder: {display_ref}]")),
            _ => push_note(&mut notes, format!("[附加 file: {display_ref}{meta_suffix}]")),
        }
    }
    Ok((notes, parts))
}

pub(super) fn append_attachment_parts(base_text: &str, notes: Vec<String>, media: Vec<Attachment>, out_parts: &mut Vec<MessagePart>) -> String {
    for att in media { out_parts.push(MessagePart::Attachment(att)); }
    let trimmed = base_text.trim();
    if !trimmed.is_empty() {
        out_parts.push(MessagePart::Text(base_text.into()));
    }
    for note in notes {
        if !note.trim().is_empty() {
            out_parts.push(MessagePart::Text(note.into()));
        }
    }
    trimmed.to_owned()
}

fn infer_mime_by_name(name_or_path: &str) -> Option<String> {
    let ext = Path::new(name_or_path).extension().and_then(|e| e.to_str())?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "pdf" => "application/pdf",
        "doc" | "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" | "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" | "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        "flv" => "video/x-flv",
        "wmv" => "video/x-ms-wmv",
        "3gp" => "video/3gpp",
        _ => return None,
    };
    Some(mime.to_owned())
}

fn leaf_title(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    (!leaf.is_empty()).then(|| leaf.to_owned())
}

fn parse_meta_fields(meta: Option<&str>, path: &str) -> (Option<String>, Option<u64>) {
    let mut media_type: Option<String> = None;
    let mut size_bytes: Option<u64> = None;
    if let Some(m) = meta {
        for part in m.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if part.contains('/') && media_type.is_none() {
                media_type = Some(part.to_owned());
            } else if let Some(n) = part.strip_suffix(" B").and_then(|s| s.trim().parse::<u64>().ok()) {
                size_bytes = Some(n);
            } else if let Some(n) = part.strip_suffix(" KB").and_then(|s| s.trim().parse::<u64>().ok()) {
                size_bytes = Some(n.saturating_mul(1024));
            } else if let Some(n) = part.strip_suffix(" MB").and_then(|s| s.trim().parse::<f64>().ok()) {
                size_bytes = Some((n * 1024.0 * 1024.0).round() as u64);
            } else if let Some(n) = part.strip_suffix(" GB").and_then(|s| s.trim().parse::<f64>().ok()) {
                size_bytes = Some((n * 1024.0 * 1024.0 * 1024.0).round() as u64);
            }
        }
    }
    if media_type.is_none() {
        media_type = infer_mime_by_name(path);
    }
    (media_type, size_bytes)
}

fn make_note_attachment(kind: &str, display_ref: &str, meta: Option<&str>) -> crate::rich_results::DisplayAttachment {
    let (media_type, size_bytes) = parse_meta_fields(meta, display_ref);
    let uri = (!display_ref.trim().is_empty()).then(|| display_ref.trim().to_owned());
    let title = leaf_title(display_ref).or_else(|| uri.clone());
    crate::rich_results::DisplayAttachment {
        kind: kind.to_owned(),
        media_type,
        uri,
        title,
        size_bytes,
        artifact: None,
    }
}

pub(super) fn extract_user_text_and_attachments(raw: &str) -> (String, Vec<crate::rich_results::DisplayAttachment>) {
    if let Some((name, path, body)) = ziagent_core::conversation::user_attached_file(raw) {
        let att = crate::rich_results::DisplayAttachment {
            kind: "text".into(),
            media_type: infer_mime_by_name(name).or_else(|| infer_mime_by_name(path)),
            uri: (!path.trim().is_empty()).then(|| path.trim().to_owned()),
            title: (!name.trim().is_empty()).then(|| name.trim().to_owned()).or_else(|| leaf_title(path)),
            size_bytes: (!body.is_empty()).then(|| body.len() as u64),
            artifact: None,
        };
        return (String::new(), vec![att]);
    }
    if let Some((name, format, path, _)) = ziagent_core::conversation::user_attached_document(raw) {
        let att = crate::rich_results::DisplayAttachment {
            kind: "document".into(),
            media_type: infer_mime_by_name(name).or_else(|| infer_mime_by_name(format)).or_else(|| infer_mime_by_name(path)),
            uri: (!path.trim().is_empty()).then(|| path.trim().to_owned()),
            title: (!name.trim().is_empty()).then(|| name.trim().to_owned()).or_else(|| leaf_title(path)),
            size_bytes: None,
            artifact: None,
        };
        return (String::new(), vec![att]);
    }
    let lines: Vec<&str> = raw.lines().collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut atts: Vec<crate::rich_results::DisplayAttachment> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("<attached_file name=\"")
            && let Some(end_offset) = lines[i..].iter().position(|l| l.trim_end().ends_with("</attached_file>"))
        {
            let block = lines[i..=i + end_offset].join("\n");
            if let Some((name, path, body)) = ziagent_core::conversation::user_attached_file(&block) {
                atts.push(crate::rich_results::DisplayAttachment {
                    kind: "text".into(),
                    media_type: infer_mime_by_name(name).or_else(|| infer_mime_by_name(path)),
                    uri: (!path.trim().is_empty()).then(|| path.trim().to_owned()),
                    title: (!name.trim().is_empty()).then(|| name.trim().to_owned()).or_else(|| leaf_title(path)),
                    size_bytes: (!body.is_empty()).then(|| body.len() as u64),
                    artifact: None,
                });
                i += end_offset + 1;
                continue;
            }
        }
        if trimmed.starts_with("<attached_document name=\"")
            && let Some(end_offset) = lines[i..].iter().position(|l| l.trim_end().ends_with("</attached_document>"))
        {
            let block = lines[i..=i + end_offset].join("\n");
            if let Some((name, format, path, _)) = ziagent_core::conversation::user_attached_document(&block) {
                atts.push(crate::rich_results::DisplayAttachment {
                    kind: "document".into(),
                    media_type: infer_mime_by_name(name).or_else(|| infer_mime_by_name(format)).or_else(|| infer_mime_by_name(path)),
                    uri: (!path.trim().is_empty()).then(|| path.trim().to_owned()),
                    title: (!name.trim().is_empty()).then(|| name.trim().to_owned()).or_else(|| leaf_title(path)),
                    size_bytes: None,
                    artifact: None,
                });
                i += end_offset + 1;
                continue;
            }
        }
        if let Some((kind, display_ref, meta)) = ziagent_core::conversation::user_attachment_note(trimmed) {
            atts.push(make_note_attachment(kind, display_ref, meta));
            i += 1;
            continue;
        }
        kept.push(lines[i]);
        i += 1;
    }
    let clean = kept.join("\n").trim().to_owned();
    (clean, atts)
}

pub(super) fn persist_image_artifact(
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    bytes: &[u8],
    media_type: &str,
) -> Option<ziagent_core::execution::ArtifactRef> {
    let store = store?;
    ziagent_memory::put_artifact(&*store.0, bytes, media_type).ok()
}

/// 从 `blob:<sha>.<ext>` 引用中解析 SHA-256（64 位十六进制，大小写不敏感地小写归一）。
fn blob_sha_from_url(url: &str) -> Option<&str> {
    let rest = url.trim().strip_prefix("blob:")?;
    let sha = rest.rsplit_once('.').map(|(head, _)| head).unwrap_or(rest);
    (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha)
}

/// 为 Url 形式的历史用户图片按 SHA 补齐 ArtifactRef（blob 必须已落盘，长度取真实值）。
pub(super) fn blob_url_artifact(
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    url: &str,
    mime: Option<&str>,
) -> Option<ziagent_core::execution::ArtifactRef> {
    let store = store?;
    let sha = blob_sha_from_url(url)?;
    ziagent_memory::artifact_ref_for_sha(&*store.0, sha, mime.unwrap_or("image/png")).ok().flatten()
}

pub(super) fn decode_image_data(
    data: &ziagent_core::message::DocumentSourceKind,
    media_type: Option<&ziagent_core::message::ImageMediaType>,
) -> Option<(Vec<u8>, &'static str)> {
    let mime = media_type.map_or("image/png", |m| m.to_mime_type());
    match data {
        ziagent_core::message::DocumentSourceKind::Base64(b64) => {
            let trimmed = b64.trim();
            let payload = trimmed
                .strip_prefix("data:")
                .and_then(|r| r.split_once(";base64,").map(|(_, d)| d))
                .unwrap_or(trimmed);
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
                .ok()?;
            Some((bytes, mime))
        }
        ziagent_core::message::DocumentSourceKind::Raw(bytes) if !bytes.is_empty() => {
            Some((bytes.clone(), mime))
        }
        _ => None,
    }
}

pub(super) fn decode_user_image(img: &ziagent_core::message::Image) -> Option<(Vec<u8>, &'static str)> {
    decode_image_data(&img.data, img.media_type.as_ref())
}

pub(super) fn project_user_parts<'a>(
    parts: impl IntoIterator<Item = (&'a UserContent, Option<&'a str>)>,
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    image_meta: &std::collections::HashMap<String, (String, Option<String>)>,
) -> (String, Vec<crate::rich_results::DisplayAttachment>, usize) {
    let mut text_parts: Vec<String> = Vec::new();
    let mut attachments: Vec<crate::rich_results::DisplayAttachment> = Vec::new();
    let mut image_count = 0usize;
    let mut doc_fallbacks: Vec<(Option<String>, Option<String>)> = Vec::new();
    let mut audio_fallbacks: Vec<(Option<String>, Option<String>)> = Vec::new();
    let mut video_fallbacks: Vec<(Option<String>, Option<String>)> = Vec::new();

    for (part, label) in parts {
        match part {
            UserContent::Text(v) => {
                if ziagent_core::conversation::attached_file(&v.text).is_some()
                    || ziagent_core::conversation::unattached(&v.text).is_some()
                    || ziagent_core::conversation::is_system_reminder_text(&v.text)
                {
                    continue;
                }
                let (clean, mut extracted) = extract_user_text_and_attachments(&v.text);
                if !clean.is_empty() {
                    text_parts.push(clean);
                }
                attachments.append(&mut extracted);
            }
            UserContent::Image(img) => {
                image_count += 1;
                if let Some((bytes, mime)) = decode_user_image(img) {
                    let size_bytes = Some(bytes.len() as u64);
                    let artifact = persist_image_artifact(store, &bytes, mime);
                    let meta = artifact
                        .as_ref()
                        .and_then(|a| image_meta.get(&a.hash.0).cloned());
                    let ext = match mime {
                        "image/jpeg" => "jpg",
                        "image/webp" => "webp",
                        "image/gif" => "gif",
                        _ => "png",
                    };
                    let title = label
                        .map(str::to_owned)
                        .or_else(|| meta.as_ref().map(|m| m.0.clone()))
                        .or_else(|| Some(format!("image.{ext}")));
                    let uri = meta.and_then(|m| m.1);
                    attachments.push(crate::rich_results::DisplayAttachment {
                        kind: "image".into(),
                        media_type: Some(mime.to_owned()),
                        uri,
                        title,
                        size_bytes,
                        artifact,
                    });
                } else {
                    let uri = match &img.data {
                        ziagent_core::message::DocumentSourceKind::Url(u) => Some(u.clone()),
                        _ => None,
                    };
                    let mime = img.media_type.as_ref().map(|m| m.to_mime_type().to_owned());
                    let title = label
                        .map(str::to_owned)
                        .or_else(|| uri.as_deref().and_then(leaf_title))
                        .or_else(|| Some("图片附件".into()));
                    // 历史里以 Url(blob:<sha>.png) 持久化的用户图片：按 SHA 从会话存储
                    // 补齐带真实字节长度的 ArtifactRef，否则客户端内存缓存被回收后
                    // 无从回源（read_artifact 还会校验长度与哈希，必须用真实长度）。
                    let artifact = uri.as_deref().and_then(|u| blob_url_artifact(store, u, mime.as_deref()));
                    let size_bytes = artifact.as_ref().map(|a| a.bytes).filter(|b| *b > 0);
                    attachments.push(crate::rich_results::DisplayAttachment {
                        kind: "image".into(),
                        media_type: mime,
                        uri,
                        title,
                        size_bytes,
                        artifact,
                    });
                }
            }
            UserContent::Document(doc) => {
                doc_fallbacks.push((
                    label.map(str::to_owned),
                    doc.media_type.as_ref().map(|m| m.to_mime_type().to_owned()),
                ));
            }
            UserContent::Audio(aud) => {
                audio_fallbacks.push((
                    label.map(str::to_owned),
                    aud.media_type.as_ref().map(|m| m.to_mime_type().to_owned()),
                ));
            }
            UserContent::Video(vid) => {
                video_fallbacks.push((
                    label.map(str::to_owned),
                    vid.media_type.as_ref().map(|m| m.to_mime_type().to_owned()),
                ));
            }
            _ => {}
        }
    }

    for (kind, fallbacks, fallback_title) in [
        ("document", doc_fallbacks, "文档附件"),
        ("audio", audio_fallbacks, "音频附件"),
        ("video", video_fallbacks, "视频附件"),
    ] {
        let existing = attachments.iter().filter(|a| a.kind == kind).count();
        for (lbl, mime) in fallbacks.into_iter().skip(existing) {
            attachments.push(crate::rich_results::DisplayAttachment {
                kind: kind.to_owned(),
                media_type: mime,
                uri: None,
                title: lbl.or_else(|| Some(fallback_title.to_owned())),
                size_bytes: None,
                artifact: None,
            });
        }
    }

    (text_parts.join("\n"), attachments, image_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_sha_parsed_from_url_refs() {
        let sha = "a".repeat(64);
        assert_eq!(blob_sha_from_url(&format!("blob:{sha}.png")), Some(sha.as_str()));
        assert_eq!(blob_sha_from_url(&format!("blob:{sha}.artifact")), Some(sha.as_str()));
        assert_eq!(blob_sha_from_url(&format!("blob:{sha}")), Some(sha.as_str()));
        assert_eq!(blob_sha_from_url("blob:not-a-sha.png"), None);
        assert_eq!(blob_sha_from_url("https://example.com/a.png"), None);
        assert_eq!(blob_sha_from_url(""), None);
    }
}
