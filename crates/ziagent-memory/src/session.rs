use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::ops::ControlFlow;

use serde_json::Value;
use ziagent_core::conversation::{Change, ChangeRecord, Conversation, Lineage};

use crate::blobs::{BLOBS, load_images_with, messages_mut, named_blobs, put_blob, read_blob, store_images_with};
use crate::format::{Body, Header, LogLines, Meta, SESSION, parse, stamp_of};
use crate::store::now;
use crate::writer::Book;
use crate::{FORMAT, LogRewrite, Repair, SessionError, Stamp, Store, check_log_name};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub agents: Vec<SavedAgent>,

    pub saved: BTreeMap<String, Value>,

    pub repairs: Vec<Repair>,

    pub(crate) ends: BTreeMap<String, End>,
}

pub(crate) type End = (Lineage, u64);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedAgent {
    pub id: String,

    pub parent: Option<String>,

    pub started_ms: u64,

    pub conversation: Conversation,

    pub saved: BTreeMap<String, Value>,

    pub retired: bool,

    pub rewrites: Vec<LogRewrite>,
}

#[derive(Debug)]
pub struct Unreadable {
    pub log: String,

    pub error: SessionError,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogRecord {
    Change(ChangeRecord),

    Saved { key: String, value: Option<Value> },

    Retired,
    Event(ziagent_core::execution::EventEnvelope),
}

#[derive(Default)]
pub(crate) struct Folded {
    pub name: String,
    pub header: Header,
    pub started_ms: u64,
    pub conversation: Conversation,
    pub state: BTreeMap<String, Value>,
    pub retired: bool,

    pub next_seq: u64,

    pub next_n: u64,

    pub event_revision: u64,

    pub len: u64,

    pub torn: Option<(u64, u64)>,

    pub lost: Vec<io::Error>,
}

struct Read {
    header: Header,
    started: Stamp,
    last: Stamp,
}

struct StreamSummary {
    len: u64,
    tail: u64,
}

fn stream_log_lines(
    store: &dyn Store,
    name: &str,
    mut each: impl FnMut(usize, &[u8]) -> Result<ControlFlow<()>, SessionError>,
) -> Result<Option<StreamSummary>, SessionError> {
    let mut reader = match store.open_log(name) {
        Ok(reader) => reader,
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(failure) => return Err(failure.into()),
    };
    let mut buf = Vec::new();
    let mut total_bytes = 0u64;
    let mut line_no = 0usize;
    let mut ends_count = 0usize;
    let mut last_end = 0u64;
    let mut pending: Option<(usize, u64, Vec<u8>)> = None;
    let mut stopped = false;

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        total_bytes += n as u64;
        if buf.last() != Some(&b'\n') {
            break;
        }
        line_no += 1;
        ends_count += 1;
        let this_end = total_bytes;
        buf.pop();

        if ends_count == 1 {
            last_end = this_end;
            if !buf.is_empty() && each(line_no, &buf)?.is_break() {
                stopped = true;
                break;
            }
            if buf.capacity() > 256 * 1024 {
                buf = Vec::new();
            }
            continue;
        }

        if let Some((p_no, p_end, p_bytes)) = pending.take() {
            last_end = p_end;
            if !p_bytes.is_empty() && each(p_no, &p_bytes)?.is_break() {
                stopped = true;
                break;
            }
        }
        let mut owned = std::mem::take(&mut buf);
        if owned.capacity() > 256 * 1024 && owned.len() < 64 * 1024 {
            owned.shrink_to_fit();
        }
        pending = Some((line_no, this_end, owned));
    }

    if !stopped
        && let Some((p_no, p_end, p_bytes)) = pending.take()
    {
        let drop_as_torn = !p_bytes.is_empty()
            && serde_json::from_slice::<serde::de::IgnoredAny>(&p_bytes).is_err();
        if !drop_as_torn {
            last_end = p_end;
            if !p_bytes.is_empty() {
                let _ = each(p_no, &p_bytes)?;
            }
        }
    }

    Ok(Some(StreamSummary {
        len: last_end,
        tail: total_bytes.saturating_sub(last_end),
    }))
}

pub(crate) fn log_lines(store: &dyn Store, name: &str) -> Result<Option<LogLines>, SessionError> {
    match store.read_log(name) {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => Ok(None),
        bytes => Ok(Some(LogLines::parse(bytes?))),
    }
}

pub(crate) fn read_logs(store: &dyn Store) -> Result<Vec<(String, LogLines)>, SessionError> {
    let mut logs = Vec::new();
    for name in store.logs()? {
        logs.extend(log_lines(store, &name)?.map(|lines| (name, lines)));
    }
    Ok(logs)
}

fn read(
    store: &dyn Store,
    name: &str,
    mut each: impl FnMut(Stamp, Body) -> Result<ControlFlow<()>, String>,
) -> Result<Option<Read>, SessionError> {
    let mut state: Option<(Stamp, Header, Stamp)> = None;
    let refuse = |line, why| SessionError::record(name, line, why);
    let summary = stream_log_lines(store, name, |line, bytes| {
        if state.is_none() {
            let (started, header) = read_header(name, bytes)?;
            state = Some((started, header, started));
            return Ok(ControlFlow::Continue(()));
        }
        let (stamp, body) = parse(bytes).map_err(|why| refuse(line, why))?;
        if matches!(body, Body::Meta(Meta::Header(_))) {
            return Err(refuse(line, "a second header".to_owned()));
        }
        if each(stamp, body)
            .map_err(|why| refuse(line, why))?
            .is_break()
        {
            return Ok(ControlFlow::Break(()));
        }
        if let Some((_, _, last)) = &mut state {
            *last = stamp;
        }
        Ok(ControlFlow::Continue(()))
    })?;
    let _ = summary;
    Ok(state.map(|(started, header, last)| Read {
        header,
        started,
        last,
    }))
}

fn read_lines(
    name: &str,
    lines: &LogLines,
    mut each: impl FnMut(Stamp, Body) -> Result<ControlFlow<()>, String>,
) -> Result<Option<Read>, SessionError> {
    let Some((_, _, first)) = lines.iter().next() else {
        return Ok(None);
    };
    let refuse = |line, why| SessionError::record(name, line, why);
    let (started, header) = read_header(name, first)?;
    let mut last = started;
    for (line, _, bytes) in lines.iter().skip(1) {
        let (stamp, body) = parse(bytes).map_err(|why| refuse(line, why))?;
        if matches!(body, Body::Meta(Meta::Header(_))) {
            return Err(refuse(line, "a second header".to_owned()));
        }
        if each(stamp, body)
            .map_err(|why| refuse(line, why))?
            .is_break()
        {
            break;
        }
        last = stamp;
    }
    Ok(Some(Read {
        header,
        started,
        last,
    }))
}

pub(crate) fn read_header(name: &str, first: &[u8]) -> Result<(Stamp, Header), SessionError> {
    let (started, mut header) = match parse(first) {
        Ok((stamp, Body::Meta(Meta::Header(header)))) => (stamp, header),
        _ => {
            let found = serde_json::from_slice::<Header>(first)
                .ok()
                .and_then(|header| header.format);
            return Err(SessionError::Format {
                log: name.to_owned(),
                found,
            });
        }
    };
    if !matches!(
        header.format.as_deref(),
        Some(FORMAT | crate::format::LEGACY_FORMAT)
    ) {
        let found = header.format;
        let log = name.to_owned();
        return Err(SessionError::Format { log, found });
    }
    header.format = Some(FORMAT.to_owned());
    if !header.lineage.is_log() {
        let why = "a header without the log's lineage".to_owned();
        return Err(SessionError::record(name, 1, why));
    }
    Ok((started, header))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Fold {
    pub until: Option<u64>,

    pub images: bool,
}

impl Fold {
    pub const WHOLE: Self = Self {
        until: None,
        images: true,
    };
}

/// 冷打开快路径：日志旁路快照（`snapshots/<log>.snap`）。快照覆盖前缀行数 + 前缀哈希 +
/// 折叠后的完整视图（会话/状态表/修订号）；命中时只重放快照之后的尾部行，
/// 前缀仅做哈希校验（不解析、不应用、不读图）。快照只是可重建的派生数据：
/// 版本不符、哈希不符或写失败一律回落全量折叠，绝不影响正确性。
const SNAPSHOT_V: u32 = 1;
const SNAPSHOT_MIN_LINES: u64 = 512;
const SNAPSHOT_REFRESH_GAP: u64 = 256;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    v: u32,
    lines: u64,
    prefix_hash: u64,
    last_n: u64,
    last_seq: u64,
    started_ms: u64,
    header: Header,
    state: BTreeMap<String, Value>,
    retired: bool,
    event_revision: u64,
    lost: Vec<String>,
    conversation: Conversation,
}

fn snapshot_name(log: &str) -> String {
    format!("snapshots/{log}.snap")
}

fn fnv1a(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn load_snapshot(store: &dyn Store, name: &str) -> Option<Snapshot> {
    let bytes = store.read_file(&snapshot_name(name)).ok()?;
    let snap: Snapshot = serde_json::from_slice(&bytes).ok()?;
    (snap.v == SNAPSHOT_V).then_some(snap)
}

fn snapshot_covered_lines(store: &dyn Store, name: &str) -> u64 {
    // `lines` 是序列化后的第二个字段，只看文件头部即可，避免整份解析。
    let Ok(bytes) = store.read_file(&snapshot_name(name)) else {
        return 0;
    };
    let head = &bytes[..bytes.len().min(4096)];
    let Some(at) = memchr::memmem::find(head, b"\"lines\":") else {
        return 0;
    };
    let digits: String = head[at + 8..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .map(|byte| *byte as char)
        .collect();
    digits.parse().unwrap_or(0)
}

/// 折叠成功后落一份快照（仅长日志且快照过期时）。图片以 blob 引用形态存储，
/// 与日志行内形态一致；任何失败都静默放弃（下次打开全量折叠即可）。
pub(crate) fn write_snapshot(store: &dyn Store, folded: &Folded) {
    if folded.len < SNAPSHOT_MIN_LINES {
        return;
    }
    let covered = snapshot_covered_lines(store, &folded.name);
    if covered > 0 && covered + SNAPSHOT_REFRESH_GAP >= folded.len {
        return;
    }
    let mut hash = FNV_OFFSET;
    let streamed = stream_log_lines(store, &folded.name, |line, bytes| {
        if (line as u64) <= folded.len {
            fnv1a(&mut hash, bytes);
            fnv1a(&mut hash, b"\n");
        }
        Ok(ControlFlow::Continue(()))
    });
    if streamed.is_err() {
        return;
    }
    let mut change = Change::Reset {
        state: Box::new(folded.conversation.view()),
    };
    let mut put = |name: String, bytes: Vec<u8>| put_blob(store, &name, &bytes);
    if messages_mut(&mut change, &mut |message| {
        if let std::borrow::Cow::Owned(stored) = store_images_with(message, &mut put)? {
            *message = stored;
        }
        Ok(())
    })
    .is_err()
    {
        return;
    }
    let Change::Reset { state } = change else {
        return;
    };
    let snap = Snapshot {
        v: SNAPSHOT_V,
        lines: folded.len,
        prefix_hash: hash,
        last_n: folded.next_n.saturating_sub(1),
        last_seq: folded.next_seq.saturating_sub(1),
        started_ms: folded.started_ms,
        header: folded.header.clone(),
        state: folded.state.clone(),
        retired: folded.retired,
        event_revision: folded.event_revision,
        lost: folded.lost.iter().map(|error| error.to_string()).collect(),
        conversation: *state,
    };
    if let Ok(bytes) = serde_json::to_vec(&snap) {
        let _ = store.write_file(&snapshot_name(&folded.name), &bytes);
    }
}

enum SeedFail {
    Stale,
    Error(SessionError),
}

/// 快照种子折叠：校验前缀哈希与末行印章后，只应用尾部行。
/// 前缀字节与快照写入时完全一致，因此跳过解析/应用/读图与全量折叠等价。
fn fold_stream_seeded(
    store: &dyn Store,
    name: &str,
    how: Fold,
    snap: Snapshot,
    each: &mut dyn FnMut(&Conversation, &ChangeRecord),
) -> Result<Option<Folded>, SeedFail> {
    let Snapshot {
        lines: covered,
        prefix_hash,
        last_n,
        last_seq,
        started_ms,
        header,
        mut state,
        mut retired,
        mut event_revision,
        lost: lost_text,
        mut conversation,
        ..
    } = snap;
    let mut lost: Vec<io::Error> = lost_text
        .iter()
        .map(|text| io::Error::new(io::ErrorKind::InvalidData, text.clone()))
        .collect();
    if how.images {
        let mut change = Change::Reset {
            state: Box::new(std::mem::replace(&mut conversation, Conversation::new())),
        };
        let _ = messages_mut(&mut change, &mut |message| {
            if let Err(failure) = load_images_with(message, &|b| read_blob(store, b)) {
                lost.push(failure);
            }
            Ok(())
        });
        if let Change::Reset { state } = change {
            conversation = *state;
        }
    }
    let mut header_state: Option<(Stamp, Header, Stamp)> = Some((
        Stamp {
            n: 0,
            seq: 0,
            t: started_ms,
        },
        header,
        Stamp {
            n: last_n,
            seq: last_seq,
            t: 0,
        },
    ));
    let mut hash = FNV_OFFSET;
    let mut verified = false;
    let mut stale = false;
    let refuse = |line, why| SessionError::record(name, line, why);
    let summary = stream_log_lines(store, name, |line, bytes| {
        if (line as u64) <= covered {
            fnv1a(&mut hash, bytes);
            fnv1a(&mut hash, b"\n");
            if (line as u64) == covered {
                match stamp_of(bytes) {
                    Ok((stamp, _))
                        if hash == prefix_hash && stamp.n == last_n && stamp.seq == last_seq => {
                        verified = true;
                    }
                    _ => {
                        stale = true;
                        return Ok(ControlFlow::Break(()));
                    }
                }
            }
            return Ok(ControlFlow::Continue(()));
        }
        let (stamp, body) = parse(bytes).map_err(|why| refuse(line, why))?;
        if matches!(body, Body::Meta(Meta::Header(_))) {
            return Err(refuse(line, "a second header".to_owned()));
        }
        match body {
            Body::Meta(meta) => {
                if let Meta::Event { event } = &meta {
                    event_revision = event_revision.max(event.sequence);
                }
                note_meta(meta, &mut state, &mut retired);
            }
            Body::Change(mut recorded) => {
                if how.images {
                    let _ = messages_mut(&mut recorded.change, &mut |message| {
                        if let Err(failure) = load_images_with(message, &|b| read_blob(store, b)) {
                            lost.push(failure);
                        }
                        Ok(())
                    });
                }
                each(&conversation, &recorded);
                conversation
                    .apply(&recorded)
                    .map_err(|error| refuse(line, error.to_string()))?;
            }
        }
        if let Some((_, _, last)) = &mut header_state {
            *last = stamp;
        }
        Ok(ControlFlow::Continue(()))
    })
    .map_err(SeedFail::Error)?;
    if stale || !verified {
        return Err(SeedFail::Stale);
    }
    let Some(summary) = summary else {
        return Err(SeedFail::Stale);
    };
    let Some((started, header, last)) = header_state else {
        return Err(SeedFail::Stale);
    };
    let changes = conversation.revision();
    conversation.continue_log(header.lineage, changes);
    Ok(Some(Folded {
        name: name.to_owned(),
        started_ms: started.t,
        header,
        conversation,
        state,
        retired,
        next_seq: last.seq.saturating_add(1),
        next_n: last.n.saturating_add(1),
        event_revision,
        len: summary.len,
        torn: (summary.tail > 0).then(|| (summary.len, summary.tail)),
        lost,
    }))
}

pub(crate) fn fold(
    store: &dyn Store,
    name: &str,
    how: Fold,
) -> Result<Option<Folded>, SessionError> {
    fold_stream_with(store, name, how, true, &mut |_, _| {})
}

fn head_has(bytes: &[u8], needle: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(256)];
    memchr::memmem::find(head, needle).is_some()
}

fn is_reset_line(bytes: &[u8]) -> bool {
    head_has(bytes, b"\"type\":\"reset\"")
        && matches!(parse(bytes), Ok((_, Body::Change(recorded))) if matches!(recorded.change, Change::Reset { .. }))
}

fn is_meta_head(bytes: &[u8]) -> bool {
    head_has(bytes, b"\"type\":\"state\"")
        || head_has(bytes, b"\"type\":\"event\"")
        || head_has(bytes, b"\"type\":\"retired\"")
}

/// 低成本预扫最后一个重置行行号（仅看行首标记并抽查解析确认）：
/// 重置行之前的变更对最终视图无影响（重置整表替换），可整段跳过应用与读图；
/// 元信息（状态表/退休/事件修订）仍逐行处理，修订号按跳过条数补齐。
fn scan_last_reset(store: &dyn Store, name: &str) -> u64 {
    let mut last = 0u64;
    let _ = stream_log_lines(store, name, |line, bytes| {
        if is_reset_line(bytes) {
            last = line as u64;
        }
        Ok(ControlFlow::Continue(()))
    });
    last
}

fn fold_stream_with(
    store: &dyn Store,
    name: &str,
    how: Fold,
    tail: bool,
    each: &mut dyn FnMut(&Conversation, &ChangeRecord),
) -> Result<Option<Folded>, SessionError> {
    if tail && how.until.is_none() {
        if let Some(snap) = load_snapshot(store, name) {
            match fold_stream_seeded(store, name, how, snap, each) {
                Ok(out) => return Ok(out),
                Err(SeedFail::Stale) => {}
                Err(SeedFail::Error(error)) => return Err(error),
            }
        }
    }
    fold_stream_scan(store, name, how, tail, each)
}

fn fold_stream_scan(
    store: &dyn Store,
    name: &str,
    how: Fold,
    tail: bool,
    each: &mut dyn FnMut(&Conversation, &ChangeRecord),
) -> Result<Option<Folded>, SessionError> {
    let last_reset = if tail && how.until.is_none() {
        scan_last_reset(store, name)
    } else {
        0
    };
    let mut skipped: u64 = 0;
    let mut conversation = Conversation::new();
    let mut state = BTreeMap::new();
    let mut retired = false;
    let mut event_revision = 0u64;
    let mut lost = Vec::new();
    let mut header_state: Option<(Stamp, Header, Stamp)> = None;
    let refuse = |line, why| SessionError::record(name, line, why);
    let Some(summary) = stream_log_lines(store, name, |line, bytes| {
        if header_state.is_none() {
            let (started, header) = read_header(name, bytes)?;
            header_state = Some((started, header, started));
            return Ok(ControlFlow::Continue(()));
        }
        // 重置行之前的变更行：元信息照常入账，变更只计数不应用（最终视图由重置行决定）。
        // 行首标记判断避免整段解析；误判为元信息的变更行在解析后仍按变更计数，路径等价。
        if last_reset > 0 && (line as u64) < last_reset && !is_meta_head(bytes) {
            let (stamp, _) = stamp_of(bytes).map_err(|why| refuse(line, why))?;
            skipped += 1;
            if let Some((_, _, last)) = &mut header_state {
                *last = stamp;
            }
            return Ok(ControlFlow::Continue(()));
        }
        let (stamp, body) = parse(bytes).map_err(|why| refuse(line, why))?;
        if matches!(body, Body::Meta(Meta::Header(_))) {
            return Err(refuse(line, "a second header".to_owned()));
        }
        if how.until.is_some_and(|until| stamp.n >= until) {
            return Ok(ControlFlow::Break(()));
        }
        if last_reset > 0 && (line as u64) < last_reset {
            match body {
                Body::Meta(meta) => {
                    if let Meta::Event { event } = &meta {
                        event_revision = event_revision.max(event.sequence);
                    }
                    note_meta(meta, &mut state, &mut retired);
                }
                Body::Change(_) => skipped += 1,
            }
            if let Some((_, _, last)) = &mut header_state {
                *last = stamp;
            }
            return Ok(ControlFlow::Continue(()));
        }
        match body {
            Body::Meta(meta) => {
                if let Meta::Event { event } = &meta {
                    event_revision = event_revision.max(event.sequence);
                }
                note_meta(meta, &mut state, &mut retired);
            }
            Body::Change(mut recorded) => {
                if how.images {
                    let _ = messages_mut(&mut recorded.change, &mut |message| {
                        if let Err(failure) = load_images_with(message, &|b| read_blob(store, b)) {
                            lost.push(failure);
                        }
                        Ok(())
                    });
                }
                each(&conversation, &recorded);
                conversation
                    .apply(&recorded)
                    .map_err(|error| refuse(line, error.to_string()))?;
            }
        }
        if let Some((_, _, last)) = &mut header_state {
            *last = stamp;
        }
        Ok(ControlFlow::Continue(()))
    })?
    else {
        return Ok(None);
    };
    let Some((started, header, last)) = header_state else {
        return Ok(None);
    };
    let changes = conversation.revision().saturating_add(skipped);
    conversation.continue_log(header.lineage, changes);
    Ok(Some(Folded {
        name: name.to_owned(),
        started_ms: started.t,
        header,
        conversation,
        state,
        retired,
        next_seq: last.seq.saturating_add(1),
        next_n: last.n.saturating_add(1),
        event_revision,
        len: summary.len,
        torn: (summary.tail > 0).then(|| (summary.len, summary.tail)),
        lost,
    }))
}

pub(crate) fn fold_all_streaming(store: &dyn Store) -> Result<Vec<Folded>, SessionError> {
    let mut folded = Vec::new();
    for name in store.logs()? {
        folded.extend(fold(store, &name, Fold::WHOLE)?);
    }
    Ok(folded)
}

pub(crate) fn fold_lines(
    name: &str,
    lines: &LogLines,
    how: Fold,
    blob: &dyn Fn(&str) -> io::Result<Vec<u8>>,
) -> Result<Option<Folded>, SessionError> {
    fold_lines_with(name, lines, (how, blob), true, &mut |_, _| {})
}

fn fold_lines_with(
    name: &str,
    lines: &LogLines,
    (how, blob): (Fold, &dyn Fn(&str) -> io::Result<Vec<u8>>),
    tail: bool,
    each: &mut dyn FnMut(&Conversation, &ChangeRecord),
) -> Result<Option<Folded>, SessionError> {
    // 与流式版相同的重置快进（行版已在内存，只跳过应用与读图）。
    let last_reset = if tail && how.until.is_none() {
        lines
            .iter()
            .enumerate()
            .filter(|(_, (_, _, bytes))| is_reset_line(bytes))
            .last()
            .map_or(0, |(index, _)| index as u64 + 1)
    } else {
        0
    };
    let mut line_no: u64 = 1;
    let mut skipped: u64 = 0;
    let mut conversation = Conversation::new();
    let mut state = BTreeMap::new();
    let mut retired = false;
    let mut event_revision = 0u64;
    let mut lost = Vec::new();
    let read = read_lines(name, lines, |stamp, body| {
        line_no += 1;
        if how.until.is_some_and(|until| stamp.n >= until) {
            return Ok(ControlFlow::Break(()));
        }
        if last_reset > 0 && line_no < last_reset {
            match body {
                Body::Meta(meta) => {
                    if let Meta::Event { event } = &meta {
                        event_revision = event_revision.max(event.sequence);
                    }
                    note_meta(meta, &mut state, &mut retired);
                }
                Body::Change(_) => skipped += 1,
            }
            return Ok(ControlFlow::Continue(()));
        }
        match body {
            Body::Meta(meta) => {
                if let Meta::Event { event } = &meta {
                    event_revision = event_revision.max(event.sequence);
                }
                note_meta(meta, &mut state, &mut retired);
            }
            Body::Change(mut recorded) => {
                if how.images {
                    let _ = messages_mut(&mut recorded.change, &mut |message| {
                        if let Err(failure) = load_images_with(message, blob) {
                            lost.push(failure);
                        }
                        Ok(())
                    });
                }
                each(&conversation, &recorded);
                conversation
                    .apply(&recorded)
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    let Some(read) = read else {
        return Ok(None);
    };
    let changes = conversation.revision().saturating_add(skipped);
    conversation.continue_log(read.header.lineage, changes);
    let tail = lines.tail().len() as u64;
    Ok(Some(Folded {
        name: name.to_owned(),
        started_ms: read.started.t,
        header: read.header,
        conversation,
        state,
        retired,
        next_seq: read.last.seq.saturating_add(1),
        next_n: read.last.n.saturating_add(1),
        event_revision,
        len: lines.len(),
        torn: (tail > 0).then(|| (lines.len(), tail)),
        lost,
    }))
}

pub(crate) fn note_meta(meta: Meta, state: &mut BTreeMap<String, Value>, retired: &mut bool) {
    match meta {
        Meta::State { key, value } => {
            match value.filter(|value| !value.is_null()) {
                Some(value) => state.insert(key, value),
                None => state.remove(&key),
            };
        }
        Meta::Retired => *retired = true,
        Meta::Header(_) | Meta::Event { .. } => {}
    }
}

fn tally(name: &str, lines: &LogLines) -> Result<Option<Folded>, SessionError> {
    let Some((_, _, first)) = lines.iter().next() else {
        return Ok(None);
    };
    let (started, header) = read_header(name, first)?;
    let (mut last, mut changes) = (started, 0);
    let (mut state, mut retired, mut event_revision) = (BTreeMap::new(), false, 0u64);
    for (line, _, bytes) in lines.iter().skip(1) {
        let refuse = |why| SessionError::record(name, line, why);
        let (stamp, change) = stamp_of(bytes).map_err(refuse)?;
        if !change && let (_, Body::Meta(meta)) = parse(bytes).map_err(refuse)? {
            if let Meta::Event { event } = &meta {
                event_revision = event_revision.max(event.sequence);
            }
            note_meta(meta, &mut state, &mut retired);
        }
        last = stamp;
        changes += u64::from(change);
    }
    let mut conversation = Conversation::new();
    conversation.continue_log(header.lineage, changes);
    let tail = lines.tail().len() as u64;
    Ok(Some(Folded {
        name: name.to_owned(),
        started_ms: started.t,
        header,
        conversation,
        state,
        retired,
        next_seq: last.seq.saturating_add(1),
        next_n: last.n.saturating_add(1),
        event_revision,
        len: lines.len(),
        torn: (tail > 0).then(|| (lines.len(), tail)),
        ..Folded::default()
    }))
}

pub(crate) fn repairs(store: &dyn Store, folded: &[Folded]) -> Result<Vec<Repair>, SessionError> {
    let torn = torn_tails(store, folded)?.into_iter();
    let mut repairs: Vec<Repair> = torn
        .map(|(log, kept, cut)| Repair::TornTail {
            log,
            kept,
            cut,
            set_aside: None,
        })
        .collect();
    for log in folded {
        repairs.extend(log.lost.iter().map(|why| Repair::LostImage {
            log: log.name.clone(),
            why: why.to_string(),
        }));
    }
    Ok(repairs)
}

pub(crate) fn torn_tails(
    store: &dyn Store,
    folded: &[Folded],
) -> Result<Vec<(String, u64, u64)>, SessionError> {
    let mut torn = Vec::new();
    for log in store.logs()? {
        match folded.iter().find(|folded| folded.name == log) {
            Some(folded) => torn.extend(folded.torn.map(|(kept, cut)| (log, kept, cut))),
            None => torn.extend(torn_whole(store, &log).map(|cut| (log, 0, cut))),
        }
    }
    Ok(torn)
}

fn tally_stream(store: &dyn Store, name: &str) -> Result<Option<Folded>, SessionError> {
    let mut header_state: Option<(Stamp, Header, Stamp)> = None;
    let mut changes = 0u64;
    let (mut state, mut retired, mut event_revision) = (BTreeMap::new(), false, 0u64);
    let Some(summary) = stream_log_lines(store, name, |line, bytes| {
        if header_state.is_none() {
            let (started, header) = read_header(name, bytes)?;
            header_state = Some((started, header, started));
            return Ok(ControlFlow::Continue(()));
        }
        let refuse = |why| SessionError::record(name, line, why);
        let (stamp, change) = stamp_of(bytes).map_err(refuse)?;
        if !change && let (_, Body::Meta(meta)) = parse(bytes).map_err(refuse)? {
            if let Meta::Event { event } = &meta {
                event_revision = event_revision.max(event.sequence);
            }
            note_meta(meta, &mut state, &mut retired);
        }
        if let Some((_, _, last)) = &mut header_state {
            *last = stamp;
        }
        changes += u64::from(change);
        Ok(ControlFlow::Continue(()))
    })?
    else {
        return Ok(None);
    };
    let Some((started, header, last)) = header_state else {
        return Ok(None);
    };
    let mut conversation = Conversation::new();
    conversation.continue_log(header.lineage, changes);
    Ok(Some(Folded {
        name: name.to_owned(),
        started_ms: started.t,
        header,
        conversation,
        state,
        retired,
        next_seq: last.seq.saturating_add(1),
        next_n: last.n.saturating_add(1),
        event_revision,
        len: summary.len,
        torn: (summary.tail > 0).then(|| (summary.len, summary.tail)),
        ..Folded::default()
    }))
}

fn torn_whole(store: &dyn Store, log: &str) -> Option<u64> {
    let summary = stream_log_lines(store, log, |_, _| Ok(ControlFlow::Continue(())))
        .ok()
        .flatten()?;
    (summary.len == 0 && summary.tail > 0).then_some(summary.tail)
}

pub(crate) fn retired(logs: &[Folded]) -> HashSet<String> {
    let logs = logs.iter().map(|log| {
        let parent = log.header.parent.as_deref();
        (log.name.as_str(), parent, log.retired)
    });
    skipped(logs).into_iter().map(str::to_owned).collect()
}

pub(crate) fn skipped<'a>(
    logs: impl Iterator<Item = (&'a str, Option<&'a str>, bool)>,
) -> HashSet<&'a str> {
    let logs: Vec<_> = logs.collect();
    let parents: HashMap<&str, Option<&str>> = logs
        .iter()
        .map(|&(name, parent, _)| (name, parent))
        .collect();
    let gone: HashSet<&str> = logs
        .iter()
        .filter(|&&(_, _, retired)| retired)
        .map(|&(name, ..)| name)
        .collect();
    let mut skipped = HashSet::new();
    for &(name, ..) in &logs {
        let up = std::iter::successors(Some(name), |id| parents.get(id).copied().flatten());
        if up.take(logs.len() + 1).any(|id| gone.contains(id)) {
            skipped.insert(name);
        }
    }
    skipped
}

pub(crate) fn ends(folded: &[Folded]) -> BTreeMap<String, End> {
    let end = |log: &Folded| (log.name.clone(), (log.header.lineage, log.next_seq));
    folded.iter().map(end).collect()
}

pub(crate) fn session_of(folded: Vec<Folded>, repairs: Vec<Repair>) -> Session {
    let mut session = Session {
        repairs,
        ends: ends(&folded),
        ..Session::default()
    };
    for log in folded {
        if log.name == SESSION {
            session.saved = log.state;
            continue;
        }
        session.agents.push(SavedAgent {
            id: log.name,
            parent: log.header.parent,
            started_ms: log.started_ms,
            conversation: log.conversation,
            saved: log.state,
            retired: log.retired,
            rewrites: log.header.rewrites,
        });
    }
    session
        .agents
        .sort_by(|a, b| (a.started_ms, &a.id).cmp(&(b.started_ms, &b.id)));
    session
}

impl Session {
    pub fn read(store: &dyn Store) -> Result<Self, SessionError> {
        let folded = fold_all_streaming(store)?;
        let repairs = repairs(store, &folded)?;
        Ok(session_of(folded, repairs))
    }

    pub fn read_lenient(store: &dyn Store) -> Result<(Self, Vec<Unreadable>), SessionError> {
        let mut folded = Vec::new();
        let mut unreadable = Vec::new();
        for log in store.logs()? {
            match fold(store, &log, Fold::WHOLE) {
                Ok(read) => folded.extend(read),
                Err(error) => unreadable.push(Unreadable { log, error }),
            }
        }
        let repairs = repairs(store, &folded)?;
        Ok((session_of(folded, repairs), unreadable))
    }

    pub fn agent(&self, id: &str) -> Option<&SavedAgent> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    pub fn agent_mut(&mut self, id: &str) -> Option<&mut SavedAgent> {
        self.agents.iter_mut().find(|agent| agent.id == id)
    }

    pub fn save(&mut self, store: &dyn Store) -> Result<(), SessionError> {
        let mut folded = Vec::new();
        for name in store.logs()? {
            folded.extend(tally_stream(store, &name)?);
        }
        let now = ends(&folded);
        if !now.is_empty() && now != self.ends {
            // 同一会话可跨进程同时打开：其他写者追加使日志变长时采纳新尾巴基线继续保存
            // （下方 self.ends 即以 now 为准）；仅任一日志变短/消失（截断或重写）才按冲突拒绝。
            let grew_only = self.ends.iter().all(|(log, (lineage, end))| {
                now.get(log).is_some_and(|(n_lineage, n)| n_lineage == lineage && n >= end)
            });
            if !grew_only {
                let mut logs = now.keys().chain(self.ends.keys());
                let log = logs.find(|log| now.get(*log) != self.ends.get(*log));
                let log = log.cloned().unwrap_or_default();
                return Err(SessionError::Changed { log });
            }
        }
        let had = |id: &str| folded.iter().find(|log| log.name == id);
        for agent in &self.agents {
            if agent.id == SESSION {
                let why = format!("{SESSION:?} is the session's own log, not an agent's");
                return Err(io::Error::new(io::ErrorKind::InvalidInput, why).into());
            }
            check_continues(had(&agent.id), &agent.id, &agent.conversation)?;
        }
        let mut book = Book::after(&folded);
        let torn = torn_tails(store, &folded)?.into_iter();
        book.set_aside(torn.map(|(log, _, cut)| (log, cut)));
        book.start();
        let mut staged: Vec<_> = self.agents.iter().map(|a| a.conversation.clone()).collect();
        for (agent, conversation) in self.agents.iter().zip(&mut staged) {
            let _ = book.opened(&agent.id, agent.parent.as_deref());
            let put = &mut |name: String, bytes: Vec<u8>| put_blob(store, &name, &bytes);
            book.save(put, &agent.id, conversation);
            let known = had(&agent.id).map(|log| &log.state);
            book.states(&agent.id, known, &agent.saved);
            if agent.retired && !had(&agent.id).is_some_and(|log| log.retired) {
                book.retire(&agent.id);
            }
        }
        let known = had(SESSION).map(|log| &log.state);
        book.states(SESSION, known, &self.saved);
        let flushed = book.flush(store);
        self.ends = now.clone();
        self.ends.extend(book.written());
        for (agent, conversation) in self.agents.iter_mut().zip(staged) {
            if flushed.is_ok() || self.ends.get(&agent.id) != now.get(&agent.id) {
                agent.conversation = conversation;
            }
        }
        flushed
    }
}

fn check_continues(
    log: Option<&Folded>,
    name: &str,
    conversation: &Conversation,
) -> Result<(), SessionError> {
    let Some(log) = log else {
        return Ok(());
    };
    let changes = log.conversation.revision();
    if changes > 0 && !conversation.continues(log.header.lineage, changes) {
        return Err(SessionError::Changed {
            log: name.to_owned(),
        });
    }
    Ok(())
}

pub fn load(store: &dyn Store, log: &str) -> Result<Conversation, SessionError> {
    check_log_name(log)?;
    conversation_of(fold(store, log, Fold::WHOLE)?)
}

pub(crate) fn conversation_of(folded: Option<Folded>) -> Result<Conversation, SessionError> {
    let Some(folded) = folded else {
        return Ok(Conversation::new());
    };
    let mut lost = folded.lost.into_iter();
    match lost.find(|failure| failure.kind() != io::ErrorKind::NotFound) {
        Some(failure) => Err(failure.into()),
        None => Ok(folded.conversation),
    }
}

pub fn save(
    store: &dyn Store,
    log: &str,
    conversation: &mut Conversation,
) -> Result<(), SessionError> {
    now(save_async(store, log, conversation))
}

pub async fn load_async<S: crate::AsyncStore + ?Sized>(
    store: &S,
    log: &str,
) -> Result<Conversation, SessionError> {
    check_log_name(log)?;
    let bytes = match store.read_log_async(log).await {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => {
            return Ok(Conversation::new());
        }
        bytes => bytes?,
    };
    let mut named = std::collections::BTreeSet::new();
    named_blobs(&bytes, &mut named);
    let mut blobs = BTreeMap::new();
    for name in named {
        let read = store.read_file_async(&format!("{BLOBS}{name}")).await;
        blobs.insert(name, read);
    }
    let blob = |name: &str| match blobs.get(name) {
        Some(Ok(bytes)) => Ok(bytes.clone()),
        Some(Err(failure)) => Err(io::Error::new(failure.kind(), failure.to_string())),
        None => Err(io::ErrorKind::NotFound.into()),
    };
    conversation_of(fold_lines(
        log,
        &LogLines::parse(bytes),
        Fold::WHOLE,
        &blob,
    )?)
}

pub async fn save_async<S: crate::AsyncStore + ?Sized>(
    store: &S,
    log: &str,
    conversation: &mut Conversation,
) -> Result<(), SessionError> {
    let lines = match store.read_log_async(log).await {
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => LogLines::parse(Vec::new()),
        bytes => LogLines::parse(bytes?),
    };
    let folded = tally(log, &lines)?;
    check_continues(folded.as_ref(), log, conversation)?;
    let mut book = Book::after(folded.as_slice());

    let cut = lines.tail().len() as u64;
    book.set_aside((cut > 0).then(|| (log.to_owned(), cut)));
    let mut staged = conversation.clone();
    book.start();
    let _ = book.opened(log, None);
    let mut blobs = Vec::new();
    let put = &mut |name, bytes| {
        blobs.push((name, bytes));
        Ok(())
    };
    book.save(put, log, &mut staged);
    for (name, bytes) in blobs {
        store
            .write_file_async(&format!("{BLOBS}{name}"), &bytes)
            .await?;
    }
    book.flush_async(store).await?;
    *conversation = staged;
    Ok(())
}

pub fn history(store: &dyn Store, log: &str) -> Result<Vec<(Stamp, LogRecord)>, SessionError> {
    let mut records = Vec::new();
    read(store, log, |stamp, body| {
        let record = match body {
            Body::Change(mut recorded) => {
                let _ = messages_mut(&mut recorded.change, &mut |message| {
                    let _ = load_images_with(message, &|name| read_blob(store, name));
                    Ok(())
                });
                LogRecord::Change(recorded)
            }
            Body::Meta(Meta::State { key, value }) => LogRecord::Saved {
                key,
                value: value.filter(|value| !value.is_null()),
            },
            Body::Meta(Meta::Retired) => LogRecord::Retired,
            Body::Meta(Meta::Event { event }) => LogRecord::Event(*event),
            Body::Meta(Meta::Header(_)) => return Ok(ControlFlow::Continue(())),
        };
        records.push((stamp, record));
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(records)
}

pub(crate) fn replay(
    store: &dyn Store,
    log: &str,
    mut each: impl FnMut(&Conversation, &ChangeRecord),
) -> Result<(), SessionError> {
    fold_stream_with(store, log, Fold::WHOLE, false, &mut each)?;
    Ok(())
}

pub fn as_of(store: &dyn Store, log: &str, n: u64) -> Result<Conversation, SessionError> {
    let how = Fold {
        until: Some(n),
        ..Fold::WHOLE
    };
    conversation_of(fold(store, log, how)?)
}
