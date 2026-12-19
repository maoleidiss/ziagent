use std::borrow::Cow;
use std::io;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ziagent_core::completion::Message;
use ziagent_core::conversation::{Author, Change, ChangeRecord};
use ziagent_core::message::DocumentSourceKind::{Base64, Raw, Unknown, Url};
use ziagent_core::message::{
    AudioMediaType, DocumentData, DocumentMediaType, DocumentSourceKind, Image, ImageMediaType,
    UserContent, VideoMediaType,
};
use ziagent_core::tool::content_hash;

use crate::Files;

const BLOB: &str = "blob:";

pub const BLOBS: &str = "blobs/";

pub(crate) fn put_blob(files: &(impl Files + ?Sized), name: &str, bytes: &[u8]) -> io::Result<()> {
    files.write_file(&format!("{BLOBS}{name}"), bytes)
}

pub(crate) fn read_blob(files: &(impl Files + ?Sized), name: &str) -> io::Result<Vec<u8>> {
    files.read_file(&format!("{BLOBS}{name}"))
}

pub(crate) fn blob_names(files: &(impl Files + ?Sized)) -> io::Result<Vec<String>> {
    let names = files.files()?.into_iter();
    Ok(names
        .filter_map(|name| Some(name.strip_prefix(BLOBS)?.to_owned()))
        .collect())
}

fn inline_src(src: &DocumentSourceKind) -> bool {
    matches!(src, Base64(_) | Raw(_))
}

fn inline(image: &Image) -> bool {
    inline_src(&image.data)
}

fn has_inline_media(message: &Message) -> bool {
    if message.images().any(inline) {
        return true;
    }
    matches!(message, Message::User { content } if content.iter().any(|p| match p {
        UserContent::Audio(a) => inline_src(&a.data),
        UserContent::Video(v) => inline_src(&v.data),
        UserContent::Document(d) => matches!(&d.data, DocumentData::File(src) if inline_src(src)),
        _ => false,
    }))
}

fn store_src(
    src: &mut DocumentSourceKind,
    extension: &str,
    put: &mut PutBlob<'_>,
) -> io::Result<()> {
    let bytes = match src {
        Base64(data) => STANDARD.decode(data).ok(),
        Raw(bytes) => Some(bytes.clone()),
        _ => None,
    };
    if let Some(bytes) = bytes {
        let name = format!("{}.{extension}", content_hash(&bytes).0);
        *src = Url(format!("{BLOB}{name}"));
        put(name, bytes)?;
    }
    Ok(())
}

fn load_src(
    src: &mut DocumentSourceKind,
    blob: &dyn Fn(&str) -> io::Result<Vec<u8>>,
    gone: &mut Option<io::Error>,
) {
    if let Url(url) = src
        && let Some(name) = url.strip_prefix(BLOB)
    {
        *src = match blob(name) {
            Ok(bytes) => Base64(STANDARD.encode(bytes)),
            Err(failure) => {
                let missing = |failure: &io::Error| failure.kind() == io::ErrorKind::NotFound;
                match gone {
                    Some(first) if !missing(first) || missing(&failure) => {}
                    _ => *gone = Some(failure),
                }
                Unknown
            }
        };
    }
}

pub(crate) type PutBlob<'a> = dyn FnMut(String, Vec<u8>) -> io::Result<()> + 'a;

pub(crate) fn store_images_with<'m>(
    message: &'m Message,
    put: &mut PutBlob<'_>,
) -> io::Result<Cow<'m, Message>> {
    if !has_inline_media(message) {
        return Ok(Cow::Borrowed(message));
    }
    let mut message = message.clone();
    for image in message.images_mut() {
        let ext = image.media_type.as_ref().map_or("bin", ImageMediaType::extension);
        store_src(&mut image.data, ext, put)?;
    }
    if let Message::User { content } = &mut message {
        for part in content {
            match part {
                UserContent::Audio(a) => {
                    let ext = a.media_type.as_ref().map_or("bin", AudioMediaType::extension);
                    store_src(&mut a.data, ext, put)?;
                }
                UserContent::Video(v) => {
                    let ext = v.media_type.as_ref().map_or("bin", VideoMediaType::extension);
                    store_src(&mut v.data, ext, put)?;
                }
                UserContent::Document(d) => {
                    let ext = d.media_type.as_ref().map_or("bin", DocumentMediaType::extension);
                    if let DocumentData::File(src) = &mut d.data {
                        store_src(src, ext, put)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(Cow::Owned(message))
}

pub(crate) fn load_images_with(
    message: &mut Message,
    blob: &dyn Fn(&str) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    let mut gone = None;
    for image in message.images_mut() {
        load_src(&mut image.data, blob, &mut gone);
    }
    if let Message::User { content } = message {
        for part in content {
            match part {
                UserContent::Audio(a) => load_src(&mut a.data, blob, &mut gone),
                UserContent::Video(v) => load_src(&mut v.data, blob, &mut gone),
                UserContent::Document(d) => {
                    if let DocumentData::File(src) = &mut d.data {
                        load_src(src, blob, &mut gone);
                    }
                }
                _ => {}
            }
        }
    }
    gone.map_or(Ok(()), Err)
}

pub(crate) fn named_blobs(bytes: &[u8], named: &mut std::collections::BTreeSet<String>) {
    let name_byte = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');
    let mut rest = bytes;
    while let Some(at) = memchr::memmem::find(rest, BLOB.as_bytes()) {
        let after = rest.get(at + BLOB.len()..).unwrap_or_default();
        let len = after.iter().take_while(|byte| name_byte(byte)).count();
        if let Some(name) = after
            .get(..len)
            .and_then(|name| std::str::from_utf8(name).ok())
            && !name.is_empty()
        {
            named.insert(name.to_owned());
        }
        rest = after.get(len..).unwrap_or_default();
    }
}

pub(crate) fn messages_mut(
    change: &mut Change,
    f: &mut dyn FnMut(&mut Message) -> io::Result<()>,
) -> io::Result<()> {
    match change {
        Change::Push { entries } | Change::Splice { with: entries, .. } => entries
            .iter_mut()
            .try_for_each(|entry| f(Arc::make_mut(&mut entry.message))),
        Change::Reset { state } => {
            let (mut done, halted) = (Ok(()), state.halted());
            state.edit_each(Author::ziagent(), |entry| {
                done.as_ref().ok()?;
                let mut message = entry.message.clone();
                done = f(&mut message);
                (done.is_ok() && message != *entry.message).then_some(message)
            });

            let halt = ChangeRecord {
                change: Change::Halt { halt: halted },
                by: None,
                at: None,
            };
            let put_back = state.apply(&halt).map_err(io::Error::other);

            **state = state.view();
            done.and(put_back)
        }
        _ => Ok(()),
    }
}

pub(crate) fn store_change(change: &Change, put: &mut PutBlob<'_>) -> io::Result<Option<Change>> {
    let has_inline = match change {
        Change::Push { entries } | Change::Splice { with: entries, .. } => {
            entries.iter().any(|entry| has_inline_media(&entry.message))
        }
        _ => false,
    };
    if !has_inline {
        return Ok(None);
    }
    let mut change = change.clone();
    messages_mut(&mut change, &mut |message| {
        if let Cow::Owned(stored) = store_images_with(message, put)? {
            *message = stored;
        }
        Ok(())
    })?;
    Ok(Some(change))
}
