//! 从原会话日志读取已落盘事件；游标是严格递增但可以有空隙的原日志 n。
use crate::{SESSION, SessionError, Stamp, Store};
use serde::Deserialize;
use serde_json::Value;
use std::{borrow::Cow, collections::{HashMap, VecDeque}, io, ops::ControlFlow};
use ziagent_core::execution::{EventEnvelope, EventPage};

pub(crate) fn validate(event: &EventEnvelope, stamp: Stamp) -> Result<(), String> {
    if event.schema_version != 1
        || event.session_id.is_empty()
        || event.kind.is_empty()
        || event.correlation_id.is_empty()
        || event.sequence != stamp.n
        || event.timestamp_ms != stamp.t
        || event.event_id != format!("{}:{}", event.session_id, stamp.n)
        || event.execution.as_ref().is_some_and(|execution| {
            execution.session_id != event.session_id
                || execution.run_id != event.run_id
                || execution.agent_id != event.agent_id
        })
    {
        return Err("事件版本、身份或顺序无效".into());
    }
    Ok(())
}

#[derive(Deserialize)]
struct EventLine<'a> {
    seq: u64,
    n: u64,
    t: u64,
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(default)]
    event: Option<EventEnvelope>,
}

fn scan_events_from(
    store: &dyn Store,
    start_offset: u64,
    max_len: u64,
    mut each: impl FnMut(u64, EventEnvelope) -> Result<ControlFlow<()>, String>,
) -> Result<u64, SessionError> {
    let mut reader = match store.open_log_at(SESSION, start_offset) {
        Ok(reader) => reader,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(start_offset),
        Err(e) => return Err(e.into()),
    };
    let finder = memchr::memmem::Finder::new(b"\"event\"");
    let mut buf = Vec::new();
    let mut pos = start_offset;
    let mut at = 0usize;
    let mut header_seen = start_offset > 0;
    while pos < max_len {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 || buf.pop() != Some(b'\n') {
            break;
        }
        let line_start = pos;
        let next_pos = pos.saturating_add(n as u64);
        if next_pos > max_len {
            break;
        }
        pos = next_pos;
        at += 1;
        if buf.is_empty() {
            continue;
        }
        if !header_seen {
            crate::session::read_header(SESSION, &buf)?;
            header_seen = true;
            continue;
        }
        if finder.find(&buf).is_none() {
            continue;
        }
        let parsed: EventLine<'_> = match serde_json::from_slice(&buf) {
            Ok(line) => line,
            Err(_)
                if reader.fill_buf()?.is_empty()
                    && serde_json::from_slice::<serde::de::IgnoredAny>(&buf).is_err() =>
            {
                break;
            }
            Err(why) => return Err(SessionError::record(SESSION, at, why.to_string())),
        };
        if parsed.kind != "event" {
            continue;
        }
        let event = parsed
            .event
            .ok_or_else(|| SessionError::record(SESSION, at, "missing event".into()))?;
        let stamp = Stamp {
            n: parsed.n,
            seq: parsed.seq,
            t: parsed.t,
        };
        validate(&event, stamp).map_err(|why| SessionError::record(SESSION, at, why))?;
        if each(line_start, event)
            .map_err(|why| SessionError::record(SESSION, at, why))?
            .is_break()
        {
            break;
        }
    }
    Ok(pos)
}

const MAX_INDEXED_RECEIPTS: usize = 4096;
const MAX_INDEXED_OFFSETS: usize = 262_144;
const MAX_RECEIPT_BYTES: usize = 16 * 1024 * 1024;
const MAX_RECEIPT_FINGERPRINTS: usize = 65536;

#[derive(Default)]
pub(crate) struct EventIndex {
    session_id: String,
    scanned_len: u64,
    last_seq: Option<u64>,
    offsets: VecDeque<(u64, u64)>,
    base_seq: Option<u64>,
    offsets_evicted: bool,
    receipts: HashMap<String, (Value, bool)>,
    receipt_order: VecDeque<String>,
    done_receipts: usize,
    receipt_bytes: usize,
    receipt_fingerprints: HashMap<String, String>,
    receipt_fp_order: VecDeque<String>,
}

/// 便宜的回执 payload 字节估算：按 `Value` 变体递归累加字符串/键的字节长与每节点
/// 固定开销，不做序列化分配；内容变大时估算单调不减。仅用于 16MiB 硬顶的累计，
/// 不要求与序列化字节数相等。
fn receipt_payload_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 4,
        Value::Bool(_) => 5,
        Value::Number(number) => number.to_string().len(),
        Value::String(text) => text.len() + 2,
        Value::Array(items) => {
            2 + items.iter().map(receipt_payload_bytes).sum::<usize>()
                + items.len().saturating_sub(1)
        }
        Value::Object(entries) => {
            2 + entries
                .iter()
                .map(|(key, entry)| key.len() + 2 + receipt_payload_bytes(entry) + 1)
                .sum::<usize>()
        }
    }
}

fn insert_receipt_fingerprint(
    fingerprints: &mut HashMap<String, String>,
    fingerprint_order: &mut VecDeque<String>,
    request_id: String,
    fingerprint: String,
) {
    if fingerprints.contains_key(&request_id) {
        return;
    }
    fingerprints.insert(request_id.clone(), fingerprint);
    fingerprint_order.push_back(request_id);
    while fingerprint_order.len() > MAX_RECEIPT_FINGERPRINTS {
        if let Some(old) = fingerprint_order.pop_front() {
            fingerprints.remove(&old);
        } else {
            break;
        }
    }
}

fn remove_receipt_at(
    receipts: &mut HashMap<String, (Value, bool)>,
    receipt_order: &mut VecDeque<String>,
    done_receipts: &mut usize,
    receipt_bytes: &mut usize,
    fingerprints: &mut HashMap<String, String>,
    fingerprint_order: &mut VecDeque<String>,
    pos: usize,
) {
    let Some(old_key) = receipt_order.remove(pos) else {
        return;
    };
    let Some((payload, was_done)) = receipts.remove(&old_key) else {
        return;
    };
    *receipt_bytes = receipt_bytes.saturating_sub(receipt_payload_bytes(&payload));
    if was_done {
        *done_receipts = done_receipts.saturating_sub(1);
    }
    // 被淘汰回执保留指纹墓碑：`command_receipt` 据此合成既有的
    // `{request_id, fingerprint, __receipt_evicted: true}` 回退（形状不变）。
    if let Some(fingerprint) = payload["fingerprint"].as_str().map(str::to_owned)
        && !fingerprints.contains_key(&old_key)
    {
        insert_receipt_fingerprint(fingerprints, fingerprint_order, old_key, fingerprint);
    }
}

/// 回执两道顶：先既有条数软顶（只淘汰已完成），仍超限时按 payload 字节估算硬顶
/// 淘汰——先最旧已完成回执，只剩未完成回执时淘汰最旧未完成回执（墓碑保留）。
fn enforce_receipt_caps(
    receipts: &mut HashMap<String, (Value, bool)>,
    receipt_order: &mut VecDeque<String>,
    done_receipts: &mut usize,
    receipt_bytes: &mut usize,
    fingerprints: &mut HashMap<String, String>,
    fingerprint_order: &mut VecDeque<String>,
) {
    while receipt_order.len() > MAX_INDEXED_RECEIPTS && *done_receipts > 0 {
        // 未完成回执绝不因条数软顶淘汰：越过队头未完成项，淘汰最旧的已完成项；
        // 没有任何已完成项时保持原行为（条目数可超过上限，再由字节硬顶兜底）。
        let Some(pos) = receipt_order
            .iter()
            .position(|old_key| receipts.get(old_key).is_some_and(|(_, done)| *done))
        else {
            break;
        };
        remove_receipt_at(
            receipts,
            receipt_order,
            done_receipts,
            receipt_bytes,
            fingerprints,
            fingerprint_order,
            pos,
        );
    }
    while *receipt_bytes > MAX_RECEIPT_BYTES && !receipt_order.is_empty() {
        let pos = if *done_receipts > 0 {
            receipt_order
                .iter()
                .position(|old_key| receipts.get(old_key).is_some_and(|(_, done)| *done))
                .unwrap_or(0)
        } else {
            0
        };
        remove_receipt_at(
            receipts,
            receipt_order,
            done_receipts,
            receipt_bytes,
            fingerprints,
            fingerprint_order,
            pos,
        );
    }
}

fn push_offset(
    offsets: &mut VecDeque<(u64, u64)>,
    base_seq: &mut Option<u64>,
    offsets_evicted: &mut bool,
    seq: u64,
    offset: u64,
) {
    offsets.push_back((seq, offset));
    while offsets.len() > MAX_INDEXED_OFFSETS {
        offsets.pop_front();
        *offsets_evicted = true;
    }
    *base_seq = offsets.front().map(|(seq, _)| *seq);
}

/// offsets 按 seq 严格递增（sync 已校验），二分找第一个 seq > after 的下标。
fn offset_index_after(offsets: &VecDeque<(u64, u64)>, after: u64) -> usize {
    let mut lo = 0;
    let mut hi = offsets.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match offsets.get(mid) {
            Some((seq, _)) if *seq <= after => lo = mid + 1,
            _ => hi = mid,
        }
    }
    lo
}

/// 窗口已淘汰旧条目且游标落在窗口之前（after=None 表示从头读）时，
/// 窗口内定位会静默跳过未索引事件，改走文件头扫描回退以保持语义。
fn offset_needs_fallback(
    after: Option<u64>,
    base_seq: Option<u64>,
    offsets_evicted: bool,
) -> bool {
    offsets_evicted
        && match (after, base_seq) {
            (None, _) => true,
            (Some(after), Some(base)) => after < base.saturating_sub(1),
            (Some(_), None) => false,
        }
}

impl EventIndex {
    fn clear(&mut self) {
        self.scanned_len = 0;
        self.last_seq = None;
        self.offsets.clear();
        self.base_seq = None;
        self.offsets_evicted = false;
        self.receipts.clear();
        self.receipt_order.clear();
        self.done_receipts = 0;
        self.receipt_bytes = 0;
        self.receipt_fingerprints.clear();
        self.receipt_fp_order.clear();
    }

    fn sync(
        &mut self,
        store: &dyn Store,
        session_id: &str,
        max_len: u64,
    ) -> Result<(), SessionError> {
        if max_len == 0 {
            self.clear();
            return Ok(());
        }
        if self.session_id != session_id || max_len < self.scanned_len {
            self.clear();
            self.session_id = session_id.to_owned();
        }
        if self.scanned_len >= max_len {
            return Ok(());
        }
        let mut last_seq = self.last_seq;
        let offsets = &mut self.offsets;
        let base_seq = &mut self.base_seq;
        let offsets_evicted = &mut self.offsets_evicted;
        let receipts = &mut self.receipts;
        let receipt_order = &mut self.receipt_order;
        let done_receipts = &mut self.done_receipts;
        let receipt_bytes = &mut self.receipt_bytes;
        let receipt_fps = &mut self.receipt_fingerprints;
        let receipt_fp_order = &mut self.receipt_fp_order;
        let new_pos = scan_events_from(store, self.scanned_len, max_len, |offset, event| {
            if event.session_id != session_id || last_seq.is_some_and(|n| n >= event.sequence) {
                return Err("事件版本、身份或顺序无效".into());
            }
            last_seq = Some(event.sequence);
            push_offset(offsets, base_seq, offsets_evicted, event.sequence, offset);
            if matches!(
                event.kind.as_str(),
                "command.admitted" | "command.completed"
            ) && let Some(req_id) = event.payload["request_id"].as_str()
            {
                let done = event.kind == "command.completed";
                let fp = event.payload["fingerprint"].as_str().map(str::to_owned);
                let req_key = req_id.to_owned();
                match receipts.get_mut(req_id) {
                    Some((prev, is_done)) if !*is_done => {
                        *receipt_bytes = receipt_bytes
                            .saturating_sub(receipt_payload_bytes(prev))
                            .saturating_add(receipt_payload_bytes(&event.payload));
                        *prev = event.payload;
                        *is_done = done;
                        if done {
                            *done_receipts += 1;
                        }
                    }
                    None => {
                        let key = req_id.to_owned();
                        *receipt_bytes = receipt_bytes
                            .saturating_add(receipt_payload_bytes(&event.payload));
                        receipts.insert(key.clone(), (event.payload, done));
                        if done {
                            *done_receipts += 1;
                        }
                        receipt_order.push_back(key);
                    }
                    _ => {}
                }
                enforce_receipt_caps(
                    receipts,
                    receipt_order,
                    done_receipts,
                    receipt_bytes,
                    receipt_fps,
                    receipt_fp_order,
                );
                if done && let Some(fpv) = fp {
                    insert_receipt_fingerprint(receipt_fps, receipt_fp_order, req_key, fpv);
                }
            }
            Ok(ControlFlow::Continue(()))
        })?;
        self.last_seq = last_seq;
        self.scanned_len = new_pos;
        Ok(())
    }

    pub(crate) fn read_events(
        &mut self,
        store: &dyn Store,
        session_id: &str,
        flushed_len: u64,
        after: Option<u64>,
        limit: usize,
    ) -> Result<EventPage, SessionError> {
        check_limit(limit)?;
        self.sync(store, session_id, flushed_len)?;
        if offset_needs_fallback(after, self.base_seq, self.offsets_evicted) {
            // 游标早于偏移窗口：窗口内定位会漏掉被淘汰区间，改从日志头按文件扫描
            // （与自由函数 `read_events` 同一验证路径）；Store 由调用方传入，无需路径。
            return collect_page(store, 0, flushed_len, session_id, after, limit, true);
        }
        let pos = match after {
            None => 0,
            Some(a) => offset_index_after(&self.offsets, a),
        };
        let Some(&(_, start_off)) = self.offsets.get(pos) else {
            return Ok(EventPage {
                events: Vec::new(),
                next_sequence: after,
                has_more: false,
            });
        };
        collect_page(store, start_off, flushed_len, session_id, after, limit, false)
    }

    pub(crate) fn command_receipt(
        &mut self,
        store: &dyn Store,
        session_id: &str,
        flushed_len: u64,
        request_id: &str,
    ) -> Result<Option<Value>, SessionError> {
        self.sync(store, session_id, flushed_len)?;
        if let Some((v, _)) = self.receipts.get(request_id) {
            return Ok(Some(v.clone()));
        }
        Ok(self
            .receipt_fingerprints
            .get(request_id)
            .map(|fp| {
                serde_json::json!({
                    "request_id": request_id,
                    "fingerprint": fp,
                    "__receipt_evicted": true,
                })
            }))
    }
}

fn check_limit(limit: usize) -> Result<(), SessionError> {
    if !(1..=1000).contains(&limit) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "事件页大小必须为 1–1000").into());
    }
    Ok(())
}

fn collect_page(
    store: &dyn Store,
    start_off: u64,
    max_len: u64,
    session_id: &str,
    after: Option<u64>,
    limit: usize,
    verify_seq: bool,
) -> Result<EventPage, SessionError> {
    check_limit(limit)?;
    let mut events = Vec::new();
    let mut previous = None;
    scan_events_from(store, start_off, max_len, |_, event| {
        if verify_seq
            && (event.session_id != session_id || previous.is_some_and(|n| n >= event.sequence))
        {
            return Err("事件版本、身份或顺序无效".into());
        }
        previous = Some(event.sequence);
        if after.is_none_or(|n| event.sequence > n) {
            events.push(event);
        }
        Ok(if events.len() > limit {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    })?;
    let has_more = events.len() > limit;
    events.truncate(limit);
    let next_sequence = events.last().map(|event| event.sequence).or(after);
    Ok(EventPage {
        events,
        next_sequence,
        has_more,
    })
}

pub fn read_events(
    store: &dyn Store,
    session_id: &str,
    after: Option<u64>,
    limit: usize,
) -> Result<EventPage, SessionError> {
    collect_page(store, 0, u64::MAX, session_id, after, limit, true)
}

pub fn command_receipt(
    store: &dyn Store,
    session_id: &str,
    request_id: &str,
) -> Result<Option<Value>, SessionError> {
    let mut receipt = None;
    scan_events_from(store, 0, u64::MAX, |_, event| {
        if event.session_id == session_id
            && matches!(
                event.kind.as_str(),
                "command.admitted" | "command.completed"
            )
            && event.payload["request_id"].as_str() == Some(request_id)
        {
            let done = event.kind == "command.completed";
            receipt = Some(event.payload);
            if done {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStore;
    use crate::format::{Header, Meta, write_meta};

    fn event_line(out: &mut Vec<u8>, n: u64, seq: u64, kind: &str, payload: Value) {
        let t = 1000 + n;
        let event = EventEnvelope {
            schema_version: 1,
            event_id: format!("s:{n}"),
            sequence: n,
            timestamp_ms: t,
            session_id: "s".to_owned(),
            correlation_id: "c".to_owned(),
            kind: kind.to_owned(),
            execution: None,
            run_id: None,
            agent_id: None,
            payload,
        };
        write_meta(
            out,
            Stamp { n, seq, t },
            &Meta::Event {
                event: Box::new(event),
            },
        )
        .unwrap();
    }

    fn store_with_events(events: &[(u64, &str, Value)]) -> (MemoryStore, u64) {
        let mut bytes = Vec::new();
        write_meta(
            &mut bytes,
            Stamp {
                n: 1,
                seq: 0,
                t: 1000,
            },
            &Meta::Header(Header::new(SESSION, None)),
        )
        .unwrap();
        let mut seq = 1;
        for (n, kind, payload) in events {
            event_line(&mut bytes, *n, seq, kind, payload.clone());
            seq += 1;
        }
        let store = MemoryStore::default();
        store.append_log(SESSION, 0, &bytes).unwrap();
        let len = bytes.len() as u64;
        (store, len)
    }

    #[test]
    fn offsets_window_evicts_oldest_and_advances_base() {
        let mut offsets: VecDeque<(u64, u64)> = VecDeque::new();
        let mut base_seq = None;
        let mut evicted = false;
        for i in 0..(MAX_INDEXED_OFFSETS as u64 + 7) {
            let seq = 1000 + i;
            push_offset(&mut offsets, &mut base_seq, &mut evicted, seq, seq * 10);
        }
        assert_eq!(offsets.len(), MAX_INDEXED_OFFSETS);
        assert_eq!(base_seq, Some(1007));
        assert!(evicted);
        assert_eq!(offset_index_after(&offsets, 1006), 0);
        assert_eq!(offsets[offset_index_after(&offsets, 1006)].0, 1007);
        assert_eq!(offset_index_after(&offsets, 1007), 1);
        let last = 1000 + MAX_INDEXED_OFFSETS as u64 + 6;
        assert_eq!(offset_index_after(&offsets, last), offsets.len());
        assert!(offset_needs_fallback(Some(1005), base_seq, evicted));
        assert!(offset_needs_fallback(None, base_seq, evicted));
        assert!(!offset_needs_fallback(Some(1006), base_seq, evicted));
        assert!(!offset_needs_fallback(Some(1007), base_seq, evicted));
        assert!(!offset_needs_fallback(None, base_seq, false));
    }

    #[test]
    fn read_events_falls_back_to_file_scan_before_window() {
        let events = [
            (
                2,
                "command.admitted",
                serde_json::json!({"request_id":"r1","fingerprint":"fp1"}),
            ),
            (
                3,
                "command.admitted",
                serde_json::json!({"request_id":"r2","fingerprint":"fp2"}),
            ),
            (
                4,
                "command.completed",
                serde_json::json!({"request_id":"r2","fingerprint":"fp2","result":1}),
            ),
        ];
        let (store, len) = store_with_events(&events);
        let mut index = EventIndex::default();
        let page = index.read_events(&store, "s", len, Some(2), 10).unwrap();
        assert_eq!(
            page.events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [3, 4]
        );
        // 模拟窗口已淘汰旧条目、base 推进到游标之前：必须走文件扫描回退，
        // 不能在窗口内定位后静默漏读或返回空页。
        index.offsets_evicted = true;
        index.base_seq = Some(999);
        let page = index.read_events(&store, "s", len, Some(2), 10).unwrap();
        assert_eq!(
            page.events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [3, 4]
        );
        let page = index.read_events(&store, "s", len, None, 2).unwrap();
        assert_eq!(
            page.events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(page.has_more);
    }

    fn insert_receipt(
        receipts: &mut HashMap<String, (Value, bool)>,
        order: &mut VecDeque<String>,
        done: &mut usize,
        bytes: &mut usize,
        id: &str,
        is_done: bool,
        blob_len: usize,
    ) {
        let payload = serde_json::json!({
            "request_id": id,
            "fingerprint": format!("fp-{id}"),
            "blob": "x".repeat(blob_len),
        });
        *bytes += receipt_payload_bytes(&payload);
        if is_done {
            *done += 1;
        }
        receipts.insert(id.to_owned(), (payload, is_done));
        order.push_back(id.to_owned());
    }

    #[test]
    fn receipt_byte_cap_evicts_done_first_then_oldest_pending() {
        let mut receipts: HashMap<String, (Value, bool)> = HashMap::new();
        let mut order: VecDeque<String> = VecDeque::new();
        let mut fps: HashMap<String, String> = HashMap::new();
        let mut fp_order: VecDeque<String> = VecDeque::new();
        let mut done = 0;
        let mut bytes = 0;
        let blob = 6 * 1024 * 1024;
        insert_receipt(&mut receipts, &mut order, &mut done, &mut bytes, "a", false, blob);
        insert_receipt(&mut receipts, &mut order, &mut done, &mut bytes, "b", true, blob);
        insert_receipt(&mut receipts, &mut order, &mut done, &mut bytes, "c", false, blob);
        assert!(bytes > MAX_RECEIPT_BYTES);
        enforce_receipt_caps(
            &mut receipts,
            &mut order,
            &mut done,
            &mut bytes,
            &mut fps,
            &mut fp_order,
        );
        // 先淘汰已完成 b（尽管 a 更旧、仍是未完成），a/c 留存，字节顶住。
        assert!(receipts.contains_key("a"));
        assert!(!receipts.contains_key("b"));
        assert!(receipts.contains_key("c"));
        assert_eq!(fps.get("b").map(String::as_str), Some("fp-b"));
        assert!(bytes <= MAX_RECEIPT_BYTES);
        // 只剩未完成时淘汰最旧未完成 a，并保留其指纹墓碑。
        insert_receipt(&mut receipts, &mut order, &mut done, &mut bytes, "d", false, blob);
        assert!(bytes > MAX_RECEIPT_BYTES);
        enforce_receipt_caps(
            &mut receipts,
            &mut order,
            &mut done,
            &mut bytes,
            &mut fps,
            &mut fp_order,
        );
        assert!(!receipts.contains_key("a"));
        assert!(receipts.contains_key("c"));
        assert!(receipts.contains_key("d"));
        assert_eq!(fps.get("a").map(String::as_str), Some("fp-a"));
        assert!(bytes <= MAX_RECEIPT_BYTES);
    }

    #[test]
    fn sync_enforces_receipt_byte_cap_over_many_pending() {
        let blob = "x".repeat(4200);
        let mut events: Vec<(u64, &str, Value)> = Vec::new();
        for i in 0..4105u64 {
            events.push((
                2 + i,
                "command.admitted",
                serde_json::json!({
                    "request_id": format!("req-{i}"),
                    "fingerprint": format!("fp-{i}"),
                    "blob": blob.clone(),
                }),
            ));
        }
        let (store, len) = store_with_events(&events);
        let mut index = EventIndex::default();
        index.sync(&store, "s", len).unwrap();
        assert!(
            index.receipts.len() < 4105,
            "pending receipts should be byte-capped, kept {}",
            index.receipts.len()
        );
        assert!(index.receipt_bytes <= MAX_RECEIPT_BYTES);
        assert_eq!(index.done_receipts, 0);
        // 最旧未完成回执已被淘汰：走既有墓碑回退形状。
        let evicted = index
            .command_receipt(&store, "s", len, "req-0")
            .unwrap()
            .unwrap();
        assert_eq!(
            evicted,
            serde_json::json!({"request_id":"req-0","fingerprint":"fp-0","__receipt_evicted":true})
        );
        // 最新未完成回执仍可查且非墓碑。
        let kept = index
            .command_receipt(&store, "s", len, "req-4104")
            .unwrap()
            .unwrap();
        assert_eq!(kept["fingerprint"], "fp-4104");
        assert!(kept.get("__receipt_evicted").is_none());
        assert!(index.receipts.contains_key("req-4104"));
    }
}
