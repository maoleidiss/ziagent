use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use ziagent_core::conversation::{Change, ChangeRecord, Conversation, Lineage, MessageId};

use crate::blobs::{PutBlob, put_blob, read_blob, store_change};
use crate::fork::turn_cut;
use crate::format::{Header, LogLines, Meta, SESSION, write_change, write_meta};
use crate::session::{
    End, Fold, Folded, ends, fold_all_streaming, fold_lines, log_lines, read_header, repairs,
    retired, session_of, write_snapshot,
};
use crate::store::now;
use crate::{LogWriteError, Repair, SavedAgent, Session, SessionError, Stamp, Store};
use ziagent_core::now_ms;
use ziagent_core::tool::content_hash;

fn value_hash(value: &Value) -> String {
    serde_json::to_vec(value)
        .map(|bytes| content_hash(&bytes).0)
        .unwrap_or_default()
}

fn state_hashes(state: &BTreeMap<String, Value>) -> BTreeMap<String, String> {
    state
        .iter()
        .map(|(k, v)| (k.clone(), value_hash(v)))
        .collect()
}

#[derive(Default)]
pub(crate) struct Log {
    depth: usize,
    next_seq: u64,

    started: bool,
    pending: Vec<u8>,

    state: BTreeMap<String, String>,

    lineage: Lineage,

    changes: u64,

    len: u64,

    pending_event_rev: u64,
}

#[derive(Default)]
pub(crate) struct Book {
    next_n: u64,
    event_revision: u64,

    live: bool,

    failure: Option<String>,

    wrote: bool,
    logs: HashMap<String, Log>,

    torn: HashMap<String, u64>,
}

impl Book {
    pub fn after(folded: &[Folded]) -> Self {
        let parents: HashMap<&str, Option<&str>> = folded
            .iter()
            .map(|log| (log.name.as_str(), log.header.parent.as_deref()))
            .collect();
        let mut book = Self::default();
        for log in folded {
            let ancestors = std::iter::successors(log.header.parent.as_deref(), |parent| {
                parents.get(parent).copied().flatten()
            });
            let known = ancestors.take_while(|parent| parents.contains_key(parent));
            let kept = Log {
                depth: known.take(folded.len()).count(),
                next_seq: log.next_seq,
                started: true,
                state: state_hashes(&log.state),
                lineage: log.header.lineage,
                changes: log.conversation.revision(),
                len: log.len,
                ..Log::default()
            };
            book.logs.insert(log.name.clone(), kept);
            book.next_n = book.next_n.max(log.next_n);
            if log.name == SESSION {
                book.event_revision = book.event_revision.max(log.event_revision);
            }
        }
        book
    }

    pub fn written(&self) -> impl Iterator<Item = (String, End)> + '_ {
        let written = self.logs.iter();
        let written = written.filter(|(_, log)| log.len > 0 && log.pending.is_empty());
        written.map(|(name, log)| (name.clone(), (log.lineage, log.next_seq)))
    }

    pub fn set_aside(&mut self, torn: impl IntoIterator<Item = (String, u64)>) {
        self.torn.extend(torn);
    }

    pub fn start(&mut self) {
        self.live = true;
    }

    fn is_live(&self) -> bool {
        self.live && self.failure.is_none()
    }

    pub fn opened(&mut self, name: &str, parent: Option<&str>) -> Option<&mut Log> {
        if !self.is_live() {
            return None;
        }
        if !self.logs.contains_key(name) {
            let depth = |parent| self.logs.get(parent).map_or(0, |log: &Log| log.depth + 1);
            let header = Header::new(name, parent);
            let mut log = Log {
                depth: parent.map_or(0, depth),
                lineage: header.lineage,
                ..Log::default()
            };
            let header = Meta::Header(header);
            let stamp = Stamp {
                n: self.next_n,
                seq: 0,
                t: now_ms(),
            };
            if let Err(failure) = write_meta(&mut log.pending, stamp, &header) {
                self.failure = Some(failure.to_string());
                return None;
            }
            log.next_seq += 1;
            self.next_n += 1;
            self.logs.insert(name.to_owned(), log);
        }
        self.logs.get_mut(name)
    }

    fn meta(&mut self, name: &str, meta: &Meta) -> bool {
        if self.opened(name, None).is_none() {
            return false;
        }
        let n = self.next_n;
        let Some(log) = self.logs.get_mut(name) else {
            return false;
        };
        let stamp = Stamp {
            n,
            seq: log.next_seq,
            t: now_ms(),
        };
        match write_meta(&mut log.pending, stamp, meta) {
            Ok(()) => {
                log.next_seq += 1;
                self.next_n += 1;
                true
            }
            Err(failure) => {
                self.failure = Some(failure.to_string());
                false
            }
        }
    }

    pub fn save(
        &mut self,
        put: &mut PutBlob<'_>,
        name: &str,
        conversation: &mut Conversation,
    ) -> Vec<ChangeRecord> {
        let Some(log) = self.opened(name, None) else {
            return stamp_all(conversation.take_unsaved());
        };
        let (lineage, held) = (log.lineage, log.changes);
        let continues = conversation.continues(lineage, held);
        let unsaved = conversation.take_unsaved();
        let changes = if continues {
            unsaved
        } else {
            vec![ChangeRecord {
                change: Change::Reset {
                    state: Box::new(conversation.view()),
                },
                by: None,
                at: None,
            }]
        };
        if changes.is_empty() {
            conversation.continue_log(lineage, held);
            return changes;
        }
        let mut queued = Vec::with_capacity(changes.len());
        for recorded in stamp_all(changes) {
            if let Err(failure) = self.queue(put, name, &recorded) {
                self.failure = Some(failure);
                break;
            }
            queued.push(recorded);
        }
        let held = held.saturating_add(queued.len() as u64);
        if let Some(log) = self.logs.get_mut(name) {
            log.started = true;
            log.changes = held;
        }
        conversation.continue_log(lineage, held);
        queued
    }

    fn queue(
        &mut self,
        put: &mut PutBlob<'_>,
        name: &str,
        recorded: &ChangeRecord,
    ) -> Result<(), String> {
        let stored = store_change(&recorded.change, put)
            .map_err(|failure| format!("storing an image failed: {failure}"))?;
        let change = stored.as_ref().unwrap_or(&recorded.change);
        let n = self.next_n;
        let log = self.logs.get_mut(name).ok_or("no log")?;
        let stamp = Stamp {
            n,
            seq: log.next_seq,
            t: recorded.at.unwrap_or_default(),
        };
        write_change(&mut log.pending, stamp, recorded.by.as_ref(), change)
            .map_err(|failure| failure.to_string())?;
        log.next_seq += 1;
        self.next_n += 1;
        Ok(())
    }

    pub fn save_value(&mut self, name: &str, key: &str, value: Option<Value>, starts: bool) {
        let value = value.filter(|value| !value.is_null());
        let next_hash = value.as_ref().map(value_hash);
        let known = self.logs.get(name).and_then(|log| log.state.get(key));
        if known == next_hash.as_ref() {
            return;
        }
        let meta = Meta::State {
            key: key.to_owned(),
            value,
        };
        if self.meta(name, &meta)
            && let Some(log) = self.logs.get_mut(name)
        {
            log.started |= starts;
            match next_hash {
                Some(hash) => log.state.insert(key.to_owned(), hash),
                None => log.state.remove(key),
            };
        }
    }

    pub fn states(
        &mut self,
        name: &str,
        known: Option<&BTreeMap<String, Value>>,
        values: &BTreeMap<String, Value>,
    ) {
        let removed = known.into_iter().flat_map(BTreeMap::keys);
        let removed: Vec<String> = removed
            .filter(|key| !values.contains_key(*key))
            .cloned()
            .collect();
        for key in removed {
            self.save_value(name, &key, None, true);
        }
        for (key, value) in values {
            self.save_value(name, key, Some(value.clone()), true);
        }
    }

    pub fn fork(
        &mut self,
        store: &dyn Store,
        (from, to): (&str, &str),
        through: Option<MessageId>,
    ) -> Result<Folded, SessionError> {
        let lines = log_lines(store, from)?.unwrap_or_else(|| LogLines::parse(Vec::new()));
        self.copy_log(store, store, &lines, (from, to), None, through)
    }

    fn copy_log(
        &mut self,
        store: &dyn Store,
        source: &dyn Store,
        lines: &LogLines,
        (from, to): (&str, &str),
        parent: Option<&str>,
        through: Option<MessageId>,
    ) -> Result<Folded, SessionError> {
        let refuse = |why: String| SessionError::from(io::Error::other(why));
        if !self.is_live() {
            return Err(refuse("the session is not logged".to_owned()));
        }
        if self.logs.contains_key(to) || log_lines(store, to)?.is_some() {
            return Err(refuse(format!("there is a log `{to}` already")));
        }
        let mut bytes = Vec::new();
        if let Some((_, start, first)) = lines.iter().next() {
            let (stamp, _) = read_header(from, first)?;
            let cut = turn_cut(from, lines, through)?;
            let stamp = Stamp {
                t: now_ms(),
                ..stamp
            };
            let header = Meta::Header(Header::new(to, parent));
            write_meta(&mut bytes, stamp, &header).map_err(io::Error::from)?;
            let start = usize::try_from(start).unwrap_or(usize::MAX);
            bytes.extend_from_slice(lines.prefix(cut).get(start..).unwrap_or_default());
        } else if through.is_some() {
            return Err(refuse(format!("the log `{from}` holds no message")));
        }
        if bytes.is_empty() {
            let _ = self
                .opened(to, parent)
                .ok_or_else(|| refuse("logging stopped".to_owned()))?;
            let folded = Folded {
                name: to.to_owned(),
                ..Folded::default()
            };
            return Ok(folded);
        }
        let copy = LogLines::parse(bytes);
        let read = |blob: &str| read_blob(source, blob);
        let folded = fold_lines(to, &copy, Fold::WHOLE, &read)?
            .ok_or_else(|| refuse(format!("the copy of the log `{from}` is empty")))?;
        refused(to, store.append_log(to, 0, copy.prefix(u64::MAX)))?;
        let log = Log {
            depth: parent
                .and_then(|p| self.logs.get(p))
                .map_or(0, |p| p.depth + 1),
            next_seq: folded.next_seq,
            started: true,
            state: state_hashes(&folded.state),
            lineage: folded.header.lineage,
            changes: folded.conversation.revision(),
            len: copy.len(),
            ..Log::default()
        };
        self.logs.insert(to.to_owned(), log);
        self.next_n = self.next_n.max(folded.next_n);
        Ok(folded)
    }

    pub fn retire(&mut self, name: &str) {
        self.meta(name, &Meta::Retired);
    }

    fn event(
        &mut self,
        mut event: ziagent_core::execution::EventEnvelope,
    ) -> Result<Option<ziagent_core::execution::EventEnvelope>, SessionError> {
        if let Some(failure) = &self.failure {
            return Err(io::Error::other(failure.clone()).into());
        }
        if !self.is_live() {
            return Ok(None);
        }
        self.opened(SESSION, None);
        let Some(log) = self.logs.get_mut(SESSION) else {
            return Err(io::Error::other("无法打开会话事件日志").into());
        };
        let stamp = Stamp {
            n: self.next_n,
            seq: log.next_seq,
            t: now_ms(),
        };
        event.sequence = stamp.n;
        event.timestamp_ms = stamp.t;
        event.event_id = format!("{}:{}", event.session_id, stamp.n);
        crate::events::validate(&event, stamp)
            .map_err(|why| io::Error::new(io::ErrorKind::InvalidInput, why))?;
        if let Err(error) = write_meta(
            &mut log.pending,
            stamp,
            &Meta::Event {
                event: Box::new(event.clone()),
            },
        ) {
            self.failure = Some(error.to_string());
            return Err(io::Error::other(error.to_string()).into());
        }
        log.started = true;
        log.next_seq += 1;
        log.pending_event_rev = stamp.n;
        self.next_n += 1;
        Ok(Some(event))
    }

    pub fn flush(&mut self, store: &dyn Store) -> Result<(), SessionError> {
        now(self.flush_async(store))
    }

    pub async fn flush_async<S: crate::AsyncStore + ?Sized>(
        &mut self,
        store: &S,
    ) -> Result<(), SessionError> {
        if let Some(failure) = &self.failure {
            return Err(io::Error::other(failure.clone()).into());
        }
        let any = self.logs.values().any(|log| log.started);
        let mut due: Vec<(usize, String)> = self
            .logs
            .iter()
            .filter(|(name, log)| log.started || any && name.as_str() == SESSION)
            .filter(|(_, log)| !log.pending.is_empty())
            .map(|(name, log)| (log.depth, name.clone()))
            .collect();
        due.sort_by(|a, b| b.cmp(a));
        for (_, name) in due {
            let Some(log) = self.logs.get_mut(&name) else {
                continue;
            };
            let mut written = Ok(());
            if let Some(cut) = self.torn.remove(&name) {
                written = set_aside_tail_async(store, &name, log.len, cut)
                    .await
                    .map(drop);
            }
            if written.is_ok() {
                let appended = store.append_log_async(&name, log.len, &log.pending).await;
                written = refused(&name, appended);
            }
            if let Err(failure) = written {
                let why = format!("writing the log {name} failed: {failure}");
                self.failure = Some(why.clone());
                return Err(match failure {
                    SessionError::Changed { .. } => failure,
                    _ => io::Error::other(why).into(),
                });
            }
            log.len += log.pending.len() as u64;
            log.pending.clear();
            if name == SESSION && log.pending_event_rev > self.event_revision {
                self.event_revision = log.pending_event_rev;
            }
            self.wrote = true;
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Writer {
    inner: Arc<Mutex<Inner>>,
    events: Arc<Mutex<crate::events::EventIndex>>,
}

#[derive(Default)]
struct Inner {
    store: Option<Arc<dyn Store>>,
    book: Book,
}

impl Writer {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn open(store: Arc<dyn Store>) -> Result<(Self, Session), SessionError> {
        let mut folded = fold_all_streaming(&*store)?;
        let mut repairs = repairs(&*store, &folded)?;
        for repair in &mut repairs {
            if let Repair::TornTail {
                log,
                kept,
                cut,
                set_aside,
            } = repair
            {
                *set_aside = Some(set_aside_tail(&*store, log, *kept, *cut)?);
            }
        }
        // 冷打开快照：落盘可重建派生数据，下次打开同一会话可跳过前缀全量折叠。
        for log in &folded {
            write_snapshot(&*store, log);
        }
        let book = Book::after(&folded);
        let ends = ends(&folded);
        let skipped = retired(&folded);
        folded.retain(|log| !skipped.contains(&log.name));
        let writer = Self {
            inner: Arc::new(Mutex::new(Inner {
                store: Some(store),
                book,
            })),
            events: Arc::default(),
        };
        let session = Session {
            ends,
            ..session_of(folded, repairs)
        };
        Ok((writer, session))
    }

    pub fn start(&self) {
        let mut inner = self.inner();
        if inner.store.is_some() {
            inner.book.start();
        }
    }

    pub fn is_live(&self) -> bool {
        self.inner().book.is_live()
    }

    pub fn failure(&self) -> Option<String> {
        self.inner().book.failure.clone()
    }

    /// 序列化或恢复失败也必须关闭同一个写入器，不能只打印后继续执行。
    pub fn fail(&self, why: impl Into<String>) {
        self.inner().book.failure.get_or_insert_with(|| why.into());
    }

    pub fn has_written(&self) -> bool {
        self.inner().book.wrote
    }

    pub fn open_log(&self, log: &str, parent: Option<&str>) {
        let _ = self.inner().book.opened(log, parent);
    }

    pub fn save(&self, log: &str, conversation: &mut Conversation) -> Vec<ChangeRecord> {
        let mut inner = self.inner();
        let Inner { store, book } = &mut *inner;
        match store {
            Some(store) => {
                let put = &mut |name: String, bytes: Vec<u8>| put_blob(&**store, &name, &bytes);
                book.save(put, log, conversation)
            }
            None => stamp_all(conversation.take_unsaved()),
        }
    }

    pub fn save_value(&self, log: &str, key: &str, value: Option<Value>, starts: bool) {
        self.inner().book.save_value(log, key, value, starts);
    }

    pub fn record_event(
        &self,
        event: ziagent_core::execution::EventEnvelope,
    ) -> Result<Option<ziagent_core::execution::EventEnvelope>, SessionError> {
        self.inner().book.event(event)
    }

    pub fn event_revision(&self) -> u64 {
        self.inner().book.event_revision
    }

    pub fn read_events(
        &self,
        session_id: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ziagent_core::execution::EventPage, SessionError> {
        let (store, len) = {
            let inner = self.inner();
            let len = inner.book.logs.get(SESSION).map_or(0, |l| l.len);
            (inner.store.clone(), len)
        };
        let Some(store) = store else {
            return Ok(ziagent_core::execution::EventPage {
                events: Vec::new(),
                next_sequence: after,
                has_more: false,
            });
        };
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read_events(&*store, session_id, len, after, limit)
    }

    pub fn command_receipt(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> Result<Option<Value>, SessionError> {
        let (store, len) = {
            let inner = self.inner();
            let len = inner.book.logs.get(SESSION).map_or(0, |l| l.len);
            (inner.store.clone(), len)
        };
        let Some(store) = store else {
            return Ok(None);
        };
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .command_receipt(&*store, session_id, len, request_id)
    }

    pub fn fork_log(
        &self,
        from: &str,
        to: &str,
        through: Option<MessageId>,
    ) -> Result<SavedAgent, SessionError> {
        let mut inner = self.inner();
        let Inner { store, book } = &mut *inner;
        let Some(store) = store else {
            return Err(io::Error::other("the session is not stored").into());
        };
        book.flush(&**store)?;
        let folded = book.fork(&**store, (from, to), through)?;
        Ok(SavedAgent {
            id: folded.name,
            started_ms: folded.started_ms,
            conversation: folded.conversation,
            saved: folded.state,
            ..SavedAgent::default()
        })
    }

    /// Bot 迁移仍使用原日志格式与折叠器；先验证引用、复制 blob，再登记同一 Book。
    pub fn import_log(
        &self,
        source: &dyn Store,
        from: &str,
        to: &str,
        parent: Option<&str>,
    ) -> Result<SavedAgent, SessionError> {
        let mut inner = self.inner();
        let Inner { store, book } = &mut *inner;
        let store = store
            .as_ref()
            .ok_or_else(|| io::Error::other("会话未保存"))?;
        // 刚 spawn 的空日志只有尚未落盘的 Header，可由已验证的 Bot 历史初始化。
        if book
            .logs
            .get(to)
            .is_some_and(|l| l.len == 0 && l.changes == 0 && l.state.is_empty() && !l.started)
        {
            book.logs.remove(to);
        }
        book.flush(&**store)?;
        let raw = source.read_log(from)?;
        let mut names = std::collections::BTreeSet::new();
        for tail in raw
            .split(|b| *b == b'"')
            .filter_map(|v| std::str::from_utf8(v).ok())
        {
            let Some(name) = tail.strip_prefix("blob:") else {
                continue;
            };
            let Some((hash, extension)) = name.split_once('.') else {
                continue;
            };
            if hash.len() == 64
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && !extension.is_empty()
                && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                names.insert(name.to_owned());
            }
        }
        for name in names {
            // 会话正文也可以引用别的会话的产物。实际附图仍由折叠器校验。
            let bytes = match read_blob(source, &name) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            if !name.starts_with(&content_hash(&bytes).0) {
                return Err(io::Error::other("Bot 历史 blob 哈希不匹配").into());
            }
            put_blob(&**store, &name, &bytes)?;
        }
        let lines = LogLines::parse(raw);
        let folded = book.copy_log(&**store, source, &lines, (from, to), parent, None)?;
        Ok(SavedAgent {
            id: folded.name,
            started_ms: folded.started_ms,
            conversation: folded.conversation,
            saved: folded.state,
            ..Default::default()
        })
    }

    pub fn export_log(&self, destination: Arc<dyn Store>, name: &str) -> Result<(), SessionError> {
        let source = {
            let mut inner = self.inner();
            let Inner { store, book } = &mut *inner;
            let store = store
                .as_ref()
                .ok_or_else(|| io::Error::other("会话未保存"))?;
            book.flush(&**store)?;
            store.clone()
        };
        let (writer, _) = Writer::open(destination)?;
        writer.start();
        writer.import_log(&*source, name, name, None)?;
        writer.flush()
    }

    pub fn retire(&self, log: &str) {
        self.inner().book.retire(log);
    }

    pub fn flush(&self) -> Result<(), SessionError> {
        let mut inner = self.inner();
        let Inner { store, book } = &mut *inner;
        match store {
            Some(store) => book.flush(&**store),
            None => Ok(()),
        }
    }
}

pub(crate) fn set_aside_tail(
    store: &dyn Store,
    log: &str,
    kept: u64,
    cut: u64,
) -> Result<String, SessionError> {
    now(set_aside_tail_async(store, log, kept, cut))
}

async fn set_aside_tail_async<S: crate::AsyncStore + ?Sized>(
    store: &S,
    log: &str,
    kept: u64,
    cut: u64,
) -> Result<String, SessionError> {
    let bytes = store.read_log_async(log).await?;
    let split = usize::try_from(kept)
        .ok()
        .and_then(|kept| bytes.split_at_checked(kept));
    let Some((prefix, tail)) = split.filter(|(_, tail)| tail.len() as u64 == cut) else {
        let log = log.to_owned();
        return Err(SessionError::Changed { log });
    };
    let name = format!("recovered/{log}-{}.part", content_hash(tail).0);
    store.write_file_async(&name, tail).await?;
    let replaced = store.replace_log_async(log, kept + cut, prefix).await;
    refused(log, replaced)?;
    Ok(name)
}

pub(crate) fn refused(log: &str, written: Result<(), LogWriteError>) -> Result<(), SessionError> {
    written.map_err(|failure| match failure {
        LogWriteError::Changed => SessionError::Changed {
            log: log.to_owned(),
        },
        LogWriteError::Io(failure) => failure.into(),
    })
}

fn stamp_all(changes: Vec<ChangeRecord>) -> Vec<ChangeRecord> {
    let now = now_ms();
    let stamp = |recorded: ChangeRecord| ChangeRecord {
        at: Some(recorded.at.unwrap_or(now)),
        ..recorded
    };
    changes.into_iter().map(stamp).collect()
}
