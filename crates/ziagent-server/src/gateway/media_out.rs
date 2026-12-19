//! 网关富媒体统一层：附件来源解析（URL / 本地文件 / data: / blob 产物）、
//! 类型分桶、附件注记提取、过程状态聚合文案、限长下载。
//! 约定：任何渠道发送附件失败都必须向用户回执（failure_note），禁止静默丢失。
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;

use crate::protocol::DisplayAttachment;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaBucket {
    Image,
    Video,
    Audio,
    File,
}

impl MediaBucket {
    pub(super) fn kind_name(&self) -> &'static str {
        match self {
            MediaBucket::Image => "image",
            MediaBucket::Video => "video",
            MediaBucket::Audio => "audio",
            MediaBucket::File => "file",
        }
    }
}

pub(super) enum MediaSource {
    Url(String),
    Bytes(Vec<u8>),
}

pub(super) struct ResolvedMedia {
    pub(super) bucket: MediaBucket,
    pub(super) filename: String,
    pub(super) media_type: String,
    pub(super) source: MediaSource,
}

#[derive(Clone, Debug, Default)]
pub(super) struct DeliveryOutcome {
    pub sent: usize,
    pub failed: Vec<String>,
}

pub(super) fn ext_of(filename: &str) -> String {
    filename.rsplit('.').next().map(|e| e.to_ascii_lowercase()).unwrap_or_default()
}

pub(super) fn media_type_for_ext(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "txt" | "md" | "log" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

pub(super) fn classify(att: &DisplayAttachment, filename: &str) -> MediaBucket {
    match att.kind.as_str() {
        "image" => return MediaBucket::Image,
        "video" => return MediaBucket::Video,
        "audio" => return MediaBucket::Audio,
        _ => {}
    }
    let mt = att.media_type.as_deref().unwrap_or("").to_ascii_lowercase();
    if mt.starts_with("image/") {
        return MediaBucket::Image;
    }
    if mt.starts_with("video/") {
        return MediaBucket::Video;
    }
    if mt.starts_with("audio/") {
        return MediaBucket::Audio;
    }
    match ext_of(filename).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" => MediaBucket::Image,
        "mp4" | "mov" | "mkv" | "webm" | "avi" => MediaBucket::Video,
        "mp3" | "wav" | "ogg" | "opus" | "flac" | "m4a" | "aac" | "silk" | "amr" => MediaBucket::Audio,
        _ => MediaBucket::File,
    }
}

pub(super) fn attachment_title(att: &DisplayAttachment) -> String {
    if let Some(t) = att.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return t.to_owned();
    }
    let uri = att.uri.as_deref().or_else(|| att.artifact.as_ref().map(|a| a.uri.as_str())).unwrap_or("");
    let base = uri.split(['?', '#']).next().unwrap_or(uri).rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.contains('.') {
        return base.to_owned();
    }
    match att.kind.as_str() {
        "image" => "图片附件".into(),
        "video" => "视频附件".into(),
        "audio" => "音频附件".into(),
        "text" | "document" | "file" => "文件附件".into(),
        _ => "附件".into(),
    }
}

fn default_filename(att: &DisplayAttachment, source_hint: &str, bucket: MediaBucket) -> String {
    if let Some(t) = att.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return t.to_owned();
    }
    let clean = source_hint.split(['?', '#']).next().unwrap_or(source_hint);
    let base = clean.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.contains('.') && !base.starts_with("blob:") {
        return base.to_owned();
    }
    match bucket {
        MediaBucket::Image => "image.png".into(),
        MediaBucket::Video => "video.mp4".into(),
        MediaBucket::Audio => "audio.wav".into(),
        MediaBucket::File => "attachment".into(),
    }
}

/// blob 产物只接受 `<64 位十六进制>.artifact` 形式（与 read_artifact 校验一致），防路径穿越。
pub(super) fn blob_path(session_dir: &Path, uri: &str) -> Option<PathBuf> {
    let name = uri.strip_prefix("blob:")?;
    let hash = name.strip_suffix(".artifact")?;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return None;
    }
    Some(session_dir.join("files").join("blobs").join(name))
}

fn read_capped(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > max_bytes {
        return Err(format!("文件过大（{} 字节，超过上限）", meta.len()));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// 把展示层附件解析成可发送的来源（远程 URL 或本地字节）。任一候选命中即返回；
/// 全部失败返回最后一个具体原因，供渠道向用户回执，禁止静默丢弃。
pub(super) fn resolve(
    att: &DisplayAttachment,
    session_dir: Option<&Path>,
    max_bytes: u64,
) -> Result<ResolvedMedia, String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(u) = &att.uri {
        candidates.push(u.clone());
    }
    if let Some(a) = &att.artifact
        && !candidates.contains(&a.uri)
    {
        candidates.push(a.uri.clone());
    }
    let mut last_err = "无法定位附件文件".to_owned();
    for cand in &candidates {
        if cand.starts_with("http://") || cand.starts_with("https://") {
            let filename = default_filename(att, cand, classify(att, cand));
            let bucket = classify(att, &filename);
            let media_type = media_type_of(att, &filename, bucket);
            return Ok(ResolvedMedia { bucket, filename, media_type, source: MediaSource::Url(cand.clone()) });
        }
        if let Some(rest) = cand.strip_prefix("data:") {
            match rest.split_once(',') {
                Some((_, b64)) => match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                    Ok(bytes) => {
                        if (bytes.len() as u64) > max_bytes {
                            last_err = "文件过大（超过上限）".into();
                            continue;
                        }
                        let filename = default_filename(att, cand, classify(att, cand));
                        let bucket = classify(att, &filename);
                        let media_type = media_type_of(att, &filename, bucket);
                        return Ok(ResolvedMedia { bucket, filename, media_type, source: MediaSource::Bytes(bytes) });
                    }
                    Err(e) => last_err = format!("附件数据损坏（{e}）"),
                },
                None => last_err = "附件 data URI 格式错误".into(),
            }
            continue;
        }
        if cand.starts_with("blob:") {
            let Some(dir) = session_dir else {
                last_err = "无法定位本地产物".into();
                continue;
            };
            match blob_path(dir, cand) {
                Some(path) => match read_capped(&path, max_bytes) {
                    Ok(bytes) => {
                        let filename = default_filename(att, cand, classify(att, cand));
                        let bucket = classify(att, &filename);
                        let media_type = media_type_of(att, &filename, bucket);
                        return Ok(ResolvedMedia { bucket, filename, media_type, source: MediaSource::Bytes(bytes) });
                    }
                    Err(e) => last_err = e,
                },
                None => last_err = "产物引用无效".into(),
            }
            continue;
        }
        let stripped = cand.strip_prefix("file://").unwrap_or(cand.as_str());
        let path_str: &str = if stripped.len() > 2 && stripped.starts_with('/') && stripped.as_bytes().get(2) == Some(&b':') {
            &stripped[1..]
        } else {
            stripped
        };
        match read_capped(Path::new(path_str), max_bytes) {
            Ok(bytes) => {
                let filename = default_filename(att, path_str, classify(att, path_str));
                let bucket = classify(att, &filename);
                let media_type = media_type_of(att, &filename, bucket);
                return Ok(ResolvedMedia { bucket, filename, media_type, source: MediaSource::Bytes(bytes) });
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn media_type_of(att: &DisplayAttachment, filename: &str, bucket: MediaBucket) -> String {
    if let Some(mt) = att.media_type.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "application/octet-stream") {
        return mt.to_owned();
    }
    let by_ext = media_type_for_ext(&ext_of(filename));
    if by_ext != "application/octet-stream" {
        return by_ext.to_owned();
    }
    match bucket {
        MediaBucket::Image => "image/png".into(),
        MediaBucket::Video => "video/mp4".into(),
        MediaBucket::Audio => "audio/wav".into(),
        MediaBucket::File => "application/octet-stream".into(),
    }
}

/// 限长下载远程附件；auth_header 为 (头名, 头值)，飞书资源下载需要 Bearer。
pub(super) async fn download_limited_auth(
    http: &reqwest::Client,
    url: &str,
    cap: u64,
    auth_header: Option<(&str, String)>,
) -> Result<Vec<u8>, String> {
    let mut req = http.get(url).timeout(Duration::from_secs(90));
    if let Some((name, value)) = auth_header {
        req = req.header(name, value);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("下载附件 HTTP {}", resp.status()));
    }
    if let Some(len) = resp.content_length()
        && len > cap
    {
        return Err("附件过大".into());
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() as u64 > cap {
        return Err("附件过大".into());
    }
    Ok(bytes.to_vec())
}

pub(super) async fn download_limited(http: &reqwest::Client, url: &str, cap: u64) -> Result<Vec<u8>, String> {
    download_limited_auth(http, url, cap, None).await
}

/// 字节超过上限时常见的渠道硬限制提示（发送前预检用）。
pub(super) fn byte_cap_note(name: &str, size: usize, cap: u64) -> String {
    format!("{name}（{size} 字节，超过渠道上限 {}MB）", cap / 1_000_000)
}

/// 统一失败回执文案：空列表返回空串。changes 只是渠道侧呈现，原因必须带上。
pub(super) fn failure_note(failures: &[(String, String)]) -> String {
    if failures.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = failures
        .iter()
        .map(|(name, reason)| {
            if reason.trim().is_empty() {
                name.clone()
            } else {
                format!("{name}（{reason}）")
            }
        })
        .collect();
    format!("以下附件发送失败：{}。", parts.join("、"))
}

/// 从最终答复文本中提取附件注记行（[附加 kind: 路径]），路径存在才成附件；
/// 提取成功的注记行从文本中移除（它们是给网关的投递指令，不该出现在聊天里）。
pub(super) fn extract_note_attachments(text: &str) -> (String, Vec<DisplayAttachment>) {
    let mut kept: Vec<&str> = Vec::new();
    let mut atts = Vec::new();
    for line in text.lines() {
        if let Some((kind, display_ref, _meta)) = ziagent_core::conversation::user_attachment_note(line)
            && kind != "folder"
        {
            let path = Path::new(display_ref.trim());
            if path.is_file() {
                let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| display_ref.trim().to_owned());
                let media_type = media_type_for_ext(&ext_of(&filename)).to_owned();
                atts.push(DisplayAttachment {
                    kind: kind.to_owned(),
                    media_type: (!media_type.is_empty() && media_type != "application/octet-stream").then_some(media_type),
                    uri: Some(display_ref.trim().to_owned()),
                    title: Some(filename),
                    size_bytes: std::fs::metadata(path).ok().map(|m| m.len()),
                    artifact: None,
                });
                continue;
            }
        }
        kept.push(line);
    }
    (kept.join("\n"), atts)
}

/// 过程状态一句话摘要（全渠道共用）：只报正在调用的工具（最多 3 个）、已完成工具数、已用时。
pub(super) fn format_process_status(done_count: usize, active: &[String], elapsed_secs: u64) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !active.is_empty() {
        let shown: Vec<&str> = active.iter().take(3).map(|s| s.as_str()).collect();
        let mut text = shown.join("、");
        if active.len() > 3 {
            text.push_str(&format!(" 等 {} 个", active.len()));
        }
        parts.push(format!("正在调用 {text}"));
    }
    if done_count > 0 {
        parts.push(format!("已完成 {done_count} 个工具"));
    }
    if elapsed_secs > 0 {
        parts.push(format!("已用时 {elapsed_secs} 秒"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("处理中 · {}", parts.join(" · "))
    }
}

#[cfg(test)]
mod media_out_tests {
    use super::*;

    fn att(kind: &str, media_type: Option<&str>, uri: Option<&str>, title: Option<&str>) -> DisplayAttachment {
        DisplayAttachment {
            kind: kind.into(),
            media_type: media_type.map(Into::into),
            uri: uri.map(Into::into),
            title: title.map(Into::into),
            size_bytes: None,
            artifact: None,
        }
    }

    #[test]
    fn classify_buckets() {
        assert_eq!(classify(&att("image", None, None, Some("x.gif")), "x.gif"), MediaBucket::Image);
        assert_eq!(classify(&att("file", Some("video/mp4"), None, Some("x.bin")), "x.bin"), MediaBucket::Video);
        assert_eq!(classify(&att("document", None, None, Some("a.mp3")), "a.mp3"), MediaBucket::Audio);
        assert_eq!(classify(&att("file", None, None, Some("page.html")), "page.html"), MediaBucket::File);
        assert_eq!(classify(&att("resource_link", None, None, Some("report.pdf")), "report.pdf"), MediaBucket::File);
    }

    #[test]
    fn blob_path_rejects_traversal() {
        let dir = Path::new("session");
        let good = "a".repeat(64);
        assert!(blob_path(dir, &format!("blob:{good}.artifact")).is_some());
        assert!(blob_path(dir, "blob:../secret.artifact").is_none());
        assert!(blob_path(dir, "blob:short.artifact").is_none());
        assert!(blob_path(dir, &format!("blob:{}.artifact", "A".repeat(64))).is_none());
    }

    #[test]
    fn note_extraction_keeps_missing_paths() {
        let dir = std::env::temp_dir().join(format!("ziagent-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.html");
        std::fs::write(&file, "<h1>hi</h1>").unwrap();
        let text = format!("正文第一行\n[附加 file: {}]\n[附加 image: Z:\\不存在\\x.png]\n结尾", file.display());
        let (clean, atts) = extract_note_attachments(&text);
        assert_eq!(atts.len(), 1);
        assert_eq!(atts[0].kind, "file");
        assert!(clean.contains("正文第一行") && clean.contains("结尾"));
        assert!(clean.contains("附加 image"), "缺失路径的注记行保留原文: {clean}");
        assert!(!clean.contains("hello.html"), "已提取行应从正文移除: {clean}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_format_caps_names() {
        assert_eq!(format_process_status(0, &[], 0), "");
        let s = format_process_status(7, &["read".into(), "bash".into(), "search".into(), "edit".into(), "write".into()], 42);
        assert!(s.contains("正在调用 read、bash、search 等 5 个"), "{s}");
        assert!(s.contains("已完成 7 个工具"), "{s}");
        assert!(s.contains("已用时 42 秒"), "{s}");
    }

    #[test]
    fn resolve_local_file_and_caps() {
        let dir = std::env::temp_dir().join(format!("ziagent-media-test-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("data.txt");
        std::fs::write(&file, "hello").unwrap();
        let a = att("file", None, Some(file.to_str().unwrap()), None);
        let r = resolve(&a, None, 1024).expect("resolve local file");
        assert_eq!(r.bucket, MediaBucket::File);
        assert_eq!(r.filename, "data.txt");
        assert!(resolve(&a, None, 2).is_err(), "超过上限必须报错");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
