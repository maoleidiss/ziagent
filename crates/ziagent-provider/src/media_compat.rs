use base64::Engine as _;
use ziagent_core::completion::history::{
    AUDIO_UNSENDABLE, DOCUMENT_UNSENDABLE, IMAGE_OMITTED, IMAGE_UNSENDABLE, VIDEO_UNSENDABLE,
};
use ziagent_core::error::ErrorReport;
use ziagent_core::message::{
    Audio, AudioMediaType, DocumentContent, DocumentData, DocumentMediaType, DocumentSourceKind,
    Image, ImageMediaType, MimeType, Video, VideoMediaType,
};

use crate::chat::{self as sdk, Binary, ChatRequest, ContentPart};

#[derive(Clone, Copy, Debug)]
pub(crate) struct MediaPolicy {
    pub images: bool,
    pub audio: bool,
    pub video: bool,
    pub documents: bool,
    pub strict_images_off: bool,
}

impl MediaPolicy {
    pub const fn new(images: bool, audio: bool, video: bool, documents: bool) -> Self {
        Self { images, audio, video, documents, strict_images_off: false }
    }
    #[cfg(test)]
    pub const fn strict_legacy(images: bool) -> Self {
        Self { images, audio: true, video: true, documents: true, strict_images_off: !images }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaDowngradeKind { Images, Audio, Video, Documents }

fn to_sdk_binary(mime: &str, src: &DocumentSourceKind, name: Option<&str>) -> Option<Binary> {
    let owned_name = name.map(str::to_owned);
    match src {
        DocumentSourceKind::Base64(data) => Some(Binary::from_base64(mime, data.clone(), owned_name)),
        DocumentSourceKind::Raw(data) => Some(Binary::from_base64(mime, base64::prelude::BASE64_STANDARD.encode(data), owned_name)),
        DocumentSourceKind::Url(url) => Some(Binary::from_url(mime, url.clone(), owned_name)),
        DocumentSourceKind::FileId(_) | DocumentSourceKind::Unknown => None,
    }
}

pub(crate) fn image_part_for_api(api: &str, img: &Image, policy: MediaPolicy) -> Result<Option<ContentPart>, String> {
    if !policy.images {
        return if policy.strict_images_off { Err("当前模型配置明确禁用图片输入".to_owned()) } else { Ok(None) };
    }
    let Some(mt) = img.media_type.as_ref() else { return Ok(None); };
    let supported_mt = mt.is_universal_raster() || (api == "gemini" && matches!(mt, ImageMediaType::HEIC | ImageMediaType::HEIF));
    if !supported_mt || (api == "anthropic" && matches!(img.data, DocumentSourceKind::Url(_))) {
        return Ok(None);
    }
    Ok(to_sdk_binary(mt.to_mime_type(), &img.data, None).map(ContentPart::Binary))
}

pub(crate) fn image_fallback_text(policy: MediaPolicy, is_tool: bool) -> &'static str {
    if !policy.images {
        if is_tool { "(tool image omitted: model does not support images)" } else { IMAGE_OMITTED }
    } else {
        IMAGE_UNSENDABLE
    }
}

pub(crate) fn audio_part_for_api(api: &str, audio: &Audio, policy: MediaPolicy) -> ContentPart {
    let supported = policy.audio && match (api, audio.media_type.as_ref()) {
        ("gemini", Some(_)) => true,
        // OpenAI 官方仅 WAV/MP3，但兼容网关普遍接受更多格式；被拒后有媒体降级重试兜底。
        ("openai_chat", Some(_)) => !matches!(audio.data, DocumentSourceKind::Url(_)),
        ("openai_responses", Some(AudioMediaType::WAV | AudioMediaType::MP3)) => !matches!(audio.data, DocumentSourceKind::Url(_)),
        _ => false,
    };
    if supported && let Some(mt) = audio.media_type.as_ref() && let Some(bin) = to_sdk_binary(mt.to_mime_type(), &audio.data, None) {
        return ContentPart::Binary(bin);
    }
    ContentPart::Text(AUDIO_UNSENDABLE.to_owned())
}

pub(crate) fn media_filename(params: Option<&serde_json::Value>) -> Option<&str> {
    params
        .and_then(|v| v.get("filename"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn video_part_for_api(api: &str, video: &Video, policy: MediaPolicy) -> ContentPart {
    if policy.video && matches!(api, "gemini" | "openai_chat" | "openai_responses")
        && let Some(mt) = video.media_type.as_ref()
        && matches!(
            mt,
            VideoMediaType::AVI
                | VideoMediaType::MP4
                | VideoMediaType::MPEG
                | VideoMediaType::MOV
                | VideoMediaType::WEBM
                | VideoMediaType::FLV
                | VideoMediaType::WMV
                | VideoMediaType::ThreeGP
                | VideoMediaType::MKV
        )
        && let Some(bin) = to_sdk_binary(mt.to_mime_type(), &video.data, media_filename(video.additional_params.as_ref()))
    {
        return ContentPart::Binary(bin);
    }
    ContentPart::Text(VIDEO_UNSENDABLE.to_owned())
}

pub(crate) fn document_part_for_api(api: &str, doc: &DocumentContent, policy: MediaPolicy) -> ContentPart {
    match &doc.data {
        DocumentData::Text(text) => ContentPart::Text(text.clone()),
        DocumentData::File(src) if !matches!(doc.media_type, None | Some(DocumentMediaType::PDF)) => {
            let decoded = match src {
                DocumentSourceKind::Base64(b64) => base64::prelude::BASE64_STANDARD.decode(b64).ok().and_then(|b| String::from_utf8(b).ok()),
                DocumentSourceKind::Raw(raw) => String::from_utf8(raw.clone()).ok(),
                _ => None,
            };
            ContentPart::Text(decoded.unwrap_or_else(|| DOCUMENT_UNSENDABLE.to_owned()))
        }
        DocumentData::File(src) => {
            if policy.documents && (!matches!(src, DocumentSourceKind::Url(_)) || api != "openai_chat")
                && matches!(doc.media_type, Some(DocumentMediaType::PDF))
                && let Some(bin) = to_sdk_binary(
                    "application/pdf",
                    src,
                    Some(media_filename(doc.additional_params.as_ref()).unwrap_or("document.pdf")),
                )
            {
                return ContentPart::Binary(bin);
            }
            if !policy.documents && matches!(doc.media_type, Some(DocumentMediaType::PDF)) {
                return ContentPart::Text(
                    "(document omitted: model does not support native PDF input; if a local file path was attached, use the `read` tool to inspect it)"
                        .to_owned(),
                );
            }
            ContentPart::Text(DOCUMENT_UNSENDABLE.to_owned())
        }
    }
}

pub(crate) fn chat_media_flags(chat: &ChatRequest) -> (bool, bool, bool, bool) {
    let (mut has_img, mut has_aud, mut has_vid, mut has_doc) = (false, false, false, false);
    for msg in chat.messages.iter().filter(|m| matches!(m.role, sdk::ChatRole::User)) {
        for part in msg.content.iter() {
            if let ContentPart::Binary(bin) = part {
                has_img |= bin.is_image();
                has_aud |= bin.is_audio();
                has_vid |= bin.is_video();
                has_doc |= bin.is_pdf();
            }
        }
    }
    (has_img, has_aud, has_vid, has_doc)
}

pub(crate) fn detect_media_rejection_flags(
    err: &ErrorReport,
    (has_img, has_aud, has_vid, has_doc): (bool, bool, bool, bool),
) -> Option<MediaDowngradeKind> {
    if !matches!(err.http_status, Some(400 | 415 | 422)) || err.is_context_overflow() {
        return None;
    }
    if !(has_img || has_aud || has_vid || has_doc) { return None; }
    let m = err.message.to_ascii_lowercase();
    if has_vid && (m.contains("video") || m.contains("video_url")) { return Some(MediaDowngradeKind::Video); }
    if has_aud && (m.contains("audio") || m.contains("input_audio")) { return Some(MediaDowngradeKind::Audio); }
    if has_doc && (m.contains("document") || m.contains("input_file") || m.contains("file_data") || m.contains("pdf")) { return Some(MediaDowngradeKind::Documents); }
    if has_img && (m.contains("image") || m.contains("vision") || m.contains("image_url") || m.contains("input_image") || m.contains("multimodal")) { return Some(MediaDowngradeKind::Images); }
    let generic = m.contains("media") || m.contains("mime") || m.contains("content_type") || m.contains("content type") || m.contains("attachment") || m.contains("unsupported");
    if generic {
        if has_vid { return Some(MediaDowngradeKind::Video); }
        if has_aud { return Some(MediaDowngradeKind::Audio); }
        if has_doc { return Some(MediaDowngradeKind::Documents); }
        if has_img { return Some(MediaDowngradeKind::Images); }
    }
    None
}

#[derive(Debug)]
pub(crate) struct BridgeTarget {
    pub origin: ziagent_core::message::Origin,
    pub policy: MediaPolicy,
}

impl ziagent_core::completion::history::ReplayTarget for BridgeTarget {
    fn api(&self) -> ziagent_core::message::Api { self.origin.api.clone() }
    fn provider(&self) -> &str { &self.origin.provider }
    fn model(&self) -> &str { &self.origin.model }
    fn accepts(&self, _: &str) -> ziagent_core::completion::history::Accepts {
        let mut accepts = ziagent_core::completion::history::Accepts::ALL;
        accepts.user_images = self.policy.images;
        accepts.tool_result_images = self.policy.images;
        accepts.assistant_images = false;
        accepts
    }
    fn takes_documents(&self) -> bool { self.policy.documents }
    fn encodes(&self, _: &str, media: ziagent_core::completion::history::Media<'_>) -> bool {
        use ziagent_core::completion::history::Media;
        match media {
            Media::Image(img, _) => matches!(image_part_for_api(self.origin.api.as_str(), img, self.policy), Ok(Some(_))),
            Media::Audio(a) => matches!(audio_part_for_api(self.origin.api.as_str(), a, self.policy), ContentPart::Binary(_)),
            Media::Video(v) => matches!(video_part_for_api(self.origin.api.as_str(), v, self.policy), ContentPart::Binary(_)),
            Media::Document(d) => matches!(document_part_for_api(self.origin.api.as_str(), d, self.policy), ContentPart::Binary(_)),
        }
    }
}
