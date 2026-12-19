use std::fs;
use std::path::Path;

use crate::personal_space::PersonalSpace;
use crate::protocol::Command;

fn safe_upload_name(label: &str, media_type: Option<&str>) -> String {
    let raw_leaf = Path::new(label).file_name().and_then(|s| s.to_str()).unwrap_or("attachment").trim();
    let mut clean: String = raw_leaf.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    if clean.is_empty() || clean == "." || clean == ".." { clean = "attachment".to_owned(); }
    if !clean.contains('.')
        && let Some(ext) = media_type.and_then(|m| match m.trim().to_ascii_lowercase().as_str() {
            "image/jpeg" | "image/jpg" => Some("jpg"), "image/png" => Some("png"), "image/webp" => Some("webp"),
            "image/gif" => Some("gif"), "application/pdf" => Some("pdf"), "application/json" => Some("json"),
            "text/plain" => Some("txt"), "audio/mpeg" | "audio/mp3" => Some("mp3"), "audio/wav" => Some("wav"),
            "video/mp4" => Some("mp4"), _ => None,
        })
    {
        clean.push('.');
        clean.push_str(ext);
    }
    clean
}

pub(crate) fn materialize_command_attachments(personal: &PersonalSpace, cmd: &mut Command) {
    let attachments = match cmd {
        Command::Submit { attachments, .. } | Command::Slash { attachments, .. } => attachments,
        _ => return,
    };
    for att in attachments {
        if att.path.as_deref().is_some_and(|p| !p.trim().is_empty()) { continue; }
        let Some(sha) = att.blob_sha256.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) else { continue; };
        let src = personal.blob_path(&sha, false);
        if !src.is_file() { continue; }
        let dest_dir = personal.root().join("materialized").join(&sha[..16]);
        let dest = dest_dir.join(safe_upload_name(&att.label, att.media_type.as_deref()));
        if !dest.exists() && (fs::create_dir_all(&dest_dir).is_err() || (fs::hard_link(&src, &dest).is_err() && fs::copy(&src, &dest).is_err())) {
            continue;
        }
        att.path = Some(dest.to_string_lossy().into_owned());
        if att.size_bytes.is_none() { att.size_bytes = fs::metadata(&dest).ok().map(|m| m.len()); }
    }
}
