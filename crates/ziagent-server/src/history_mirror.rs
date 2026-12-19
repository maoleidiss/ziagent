//! Mirror public display items, never raw agent logs. A cold read must not wake a worker.
use super::*;
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io::Write, time::UNIX_EPOCH};
use ziagent_harness::live::{DisplayItem, history_items, history_log};

const PART: usize = 256 * 1024;
#[derive(Default)]
pub(super) struct Snapshot {
    id: String,
    stamp: String,
    pages: Vec<(usize, Vec<String>)>,
    chunks: HashMap<String, Vec<u8>>,
    // Only trust a live append after matching its tail against a complete disk projection.
    revs: Option<Arc<Vec<u64>>>,
    sealed: bool,
}

#[derive(Deserialize)]
pub(super) struct MirrorQuery {
    known: Option<String>,
    part: Option<String>,
}

fn stamp(path: &std::path::Path) -> Option<String> {
    let meta = path.metadata().ok()?;
    let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("1-{}-{time}", meta.len()))
}

fn stable(view: &crate::View) -> bool {
    view.ready && view.is_idle_stable() && view.session.items_offset == 0
}

fn version(dir: &std::path::Path, live: Option<(u64, bool)>) -> Option<(Option<PathBuf>, String)> {
    let path = history_log(dir);
    let mut tag = match &path {
        Some(p) => stamp(p)?,
        None if live?.1 => "empty".to_owned(),
        None => return None,
    };
    if let Some((rev, _)) = live { tag.push_str(&format!("-{rev}")); }
    Some((path, tag))
}

// Only compare committed stamps. Resolve IDs through the server index, never client paths.
pub(super) async fn changes(State(api): State<Arc<Api>>, Json(known): Json<HashMap<String, String>>) -> Response {
    let mut dirs = {
        let index = api.manager.session_dir_index.read().await;
        known.into_iter().map(|(id, tag)| (index.get(&id).map(|d| d.1.clone()), id, tag, None)).collect::<Vec<_>>()
    };
    {
        let sessions = api.manager.sessions.read().await;
        for (_, id, _, live) in &mut dirs {
            if let Some(m) = sessions.get(id) {
                let v = m.worker.views.borrow();
                *live = stable(&v).then(|| (v.event_revision, v.session.items.is_empty()));
            }
        }
    }
    match tokio::task::spawn_blocking(move || dirs.into_iter().filter_map(|(dir, id, known, live)| {
        let current = dir.and_then(|d| version(&d, live));
        (!current.is_some_and(|(_, tag)| tag == known)).then_some(id)
    }).collect::<Vec<_>>()).await {
        Ok(ids) => Json(json!({"changed":ids})).into_response(),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "历史比对失败"),
    }
}

impl Snapshot {
    // Stable boundaries from the beginning: appends change only the last partial page.
    fn extend(&mut self, items: &[DisplayItem]) -> std::io::Result<()> {
        let mut start = self.pages.last().map_or(0, |p| p.0);
        let mut page = vec![b'['];
        for (i, item) in items.iter().enumerate().skip(start) {
            if i > start { page.push(b','); }
            serde_json::to_writer(&mut page, item)?;
            self.sealed = i + 1 - start >= 48 || page.len() >= PART;
            if i + 1 < items.len() && !self.sealed { continue; }
            page.push(b']');
            let mut zip = GzEncoder::new(Vec::new(), Compression::fast());
            zip.write_all(&page)?;
            let mut parts = Vec::new();
            for bytes in zip.finish()?.chunks(PART) {
                let key: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
                self.chunks.entry(key.clone()).or_insert_with(|| bytes.to_vec());
                parts.push(key);
            }
            start = i + 1;
            self.pages.push((start, parts));
            page.truncate(1);
        }
        Ok(())
    }

    fn append(&mut self, view: &crate::View) -> Option<()> {
        let old = self.revs.as_ref()?;
        let new = view.session.item_revs.as_ref()?;
        let items = &view.session.items;
        if new.len() != items.len() || new.len() <= old.len() || !new.starts_with(old) { return None; }
        let start = if self.sealed { old.len() } else { self.pages.iter().rev().nth(1).map_or(0, |p| p.0) };
        // Old summaries may be abbreviated for display. Never re-encode an abbreviated prefix.
        if items.len() - start > 120 { return None; }
        if !self.sealed { self.pages.pop(); }
        self.extend(items).ok()?;
        let keep: std::collections::HashSet<_> = self.pages.iter().flat_map(|p| &p.1).collect();
        self.chunks.retain(|k, _| keep.contains(k));
        self.revs = Some(new.clone());
        Some(())
    }
}

pub(super) async fn serve(State(api): State<Arc<Api>>, Path(id): Path<String>, Query(q): Query<MirrorQuery>) -> Response {
    let Some((_, dir)) = api.manager.session_dir_index.read().await.get(&id).cloned() else {
        return error(StatusCode::NOT_FOUND, "会话不在目录中");
    };
    // Serialize expensive cold folds separately from interactive reads. Never hold a worker lock over I/O.
    let mut slots = api.history.clone().lock_owned().await;
    if let Some(part) = q.part.as_ref()
        && let Some(bytes) = slots.iter().find(|s| s.id == id).and_then(|s| s.chunks.get(part)) {
        return bytes.clone().into_response();
    }
    let live = api.manager.sessions.read().await.get(&id).map(|m| m.worker.views.borrow().clone())
        .filter(|v| stable(v));
    let cache = api.history.clone();
    let result = tokio::task::spawn_blocking(move || {
        let rev = live.as_ref().map(|v| (v.event_revision, v.session.items.is_empty()));
        let (path, tag) = version(&dir, rev)?;
        if q.part.is_none() && q.known.as_ref() == Some(&tag) {
            return Some(Json(json!({"unchanged":true})).into_response());
        }
        let mut snap = slots.iter().position(|s| s.id == id).map(|i| slots.remove(i)).unwrap_or_default();
        if snap.stamp != tag {
            if live.as_ref().and_then(|v| snap.append(v)).is_none() {
                let items = match &path { Some(p) => history_items(p).ok()?, None => Arc::default() };
                snap = Snapshot::default();
                snap.extend(&items).ok()?;
                let start = items.len().saturating_sub(48);
                if let Some(v) = &live && v.session.items.len() == items.len() && v.session.items[start..] == items[start..] {
                    snap.revs = v.session.item_revs.clone();
                }
            }
            if version(&dir, rev)?.1 != tag { return None; }
            snap.id = id.clone();
            snap.stamp = tag.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(120)).await;
                cache.lock().await.retain(|s| s.id != id || s.stamp != tag);
            });
        }
        slots.push(snap);
        while slots.len() > 1 && (slots.len() > 4 || slots.iter().flat_map(|s| s.chunks.values()).map(Vec::len).sum::<usize>() > 16 * 1024 * 1024) {
            slots.remove(0);
        }
        let snap = slots.last()?;
        if let Some(part) = q.part { return Some(snap.chunks.get(&part)?.clone().into_response()); }
        Some(Json(json!({"stamp":snap.stamp,"pages":snap.pages})).into_response())
    }).await;
    result.ok().flatten().unwrap_or_else(|| error(StatusCode::CONFLICT, "历史正在更新或暂不可读，请重试"))
}

#[test]
fn stable_pages_survive_append_and_reject_edits() {
    let mut view = crate::View::default();
    view.session.items = Arc::new((0..105).map(|i| DisplayItem::Assistant {
        text: format!("中文历史 {i}"), attachments:vec![], text_artifact:None, phase:None, is_milestone:false,
    }).collect());
    let mut snap = Snapshot::default();
    snap.extend(&view.session.items[..99]).unwrap();
    snap.revs = Some(Arc::new((0..99).collect()));
    let original = snap.pages.clone();
    view.session.item_revs = Some(Arc::new((0..105).collect()));
    snap.append(&view).unwrap();
    assert_eq!(snap.pages[..2], original[..2]);
    assert_ne!(snap.pages[2], original[2]);
    let mut full = Snapshot::default();
    full.extend(&view.session.items).unwrap();
    assert_eq!(snap.pages, full.pages);
    assert_eq!(snap.chunks, full.chunks);
    snap.revs = Some(Arc::new((1..100).collect()));
    assert!(snap.append(&view).is_none());
}
