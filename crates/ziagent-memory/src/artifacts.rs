//! 复用现有 Files / blobs；引用验证后读取，不接受任意相对路径。
use crate::{
    Files,
    blobs::{put_blob, read_blob},
};
use std::io;
use ziagent_core::execution::ArtifactRef;
use ziagent_core::tool::{ContentHash, content_hash};

pub fn put_artifact(
    files: &(impl Files + ?Sized),
    bytes: &[u8],
    media_type: &str,
) -> io::Result<ArtifactRef> {
    let hash = content_hash(bytes);
    let name = format!("{}.artifact", hash.0);
    match read_blob(files, &name) {
        Ok(existing) if existing == bytes => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "已有产物内容与哈希不一致",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => put_blob(files, &name, bytes)?,
        Err(error) => return Err(error),
    }
    Ok(ArtifactRef {
        schema_version: 1,
        uri: format!("blob:{name}"),
        hash,
        bytes: bytes.len() as u64,
        media_type: media_type.into(),
    })
}

/// 按已落盘 blob 的 SHA 构造合法 ArtifactRef（bytes 取实际长度，hash 小写归一）。
/// 供「历史里只存 blob: 引用、没有随附 ArtifactRef」的投影路径（如用户图片
/// 以 Url 形式持久化）补齐引用，让客户端 read_artifact 能通过长度+哈希双校验。
/// blob 不存在或 SHA 非法时返回 Ok(None)。
pub fn artifact_ref_for_sha(
    files: &(impl Files + ?Sized),
    sha: &str,
    media_type: &str,
) -> io::Result<Option<ArtifactRef>> {
    let sha = sha.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let name = format!("{sha}.artifact");
    let bytes = if let Some(path) = files.local_path(&format!("{}{name}", crate::BLOBS)) {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta.len(),
            _ => return Ok(None),
        }
    } else {
        match read_blob(files, &name) {
            Ok(blob) => blob.len() as u64,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    };
    Ok(Some(ArtifactRef {
        schema_version: 1,
        uri: format!("blob:{name}"),
        hash: ContentHash(sha),
        bytes,
        media_type: media_type.to_owned(),
    }))
}

pub fn read_artifact(
    files: &(impl Files + ?Sized),
    reference: &ArtifactRef,
) -> io::Result<Vec<u8>> {
    let hash = &reference.hash.0;
    if reference.schema_version != 1
        || hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || reference.uri != format!("blob:{hash}.artifact")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "无效的产物引用",
        ));
    }
    let name = format!("{hash}.artifact");
    let bytes = if let Some(path) = files.local_path(&format!("{}{name}", crate::BLOBS)) {
        use io::Read as _;
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(reference.bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        bytes
    } else {
        read_blob(files, &name)?
    };
    if bytes.len() as u64 != reference.bytes || content_hash(&bytes) != reference.hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "产物长度或哈希校验失败",
        ));
    }
    Ok(bytes)
}
