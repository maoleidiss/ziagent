//! 个人空间无库持久化、月度 JSONL 分片、`sha256` 256 KiB 分片媒体存取与自动标签辅助。
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom, Write as _};

use sha2::{Digest as _, Sha256};
use ziagent_harness::usage::local_parts_from_ms;

use crate::group_store::write_atomic_file;

use super::*;

impl PersonalSpace {
    /// `sha256` 秒传与断点续传探测（0 字节重复上传）。
    pub fn check_blobs(&self, hashes: &[String], thumb: bool) -> BlobCheckResult {
        let mut present = Vec::new();
        let mut missing = Vec::new();
        let mut partial = Vec::new();
        for raw in hashes {
            let Ok(hash) = validate_sha256(raw) else {
                continue;
            };
            let target = self.blob_path(&hash, thumb);
            if target.exists() {
                present.push(hash);
            } else {
                let part = self.upload_part_path(&hash, thumb);
                if let Ok(meta) = fs::metadata(&part) {
                    partial.push(BlobPartialOffset {
                        sha256: hash,
                        received_bytes: meta.len(),
                    });
                } else {
                    missing.push(hash);
                }
            }
        }
        BlobCheckResult {
            present,
            missing,
            partial,
        }
    }

    /// `256 KiB` 流式分片断点续传写入 + 完成态 `sha256` 端到端校验 + 原子落盘（峰值内存 < 1 MB）。
    pub fn write_blob_chunk(
        &self,
        raw_hash: &str,
        thumb: bool,
        offset: u64,
        chunk: &[u8],
        total_bytes: u64,
        final_chunk: bool,
    ) -> Result<BlobChunkResult, String> {
        let hash = validate_sha256(raw_hash)?;
        if chunk.len() > MEDIA_CHUNK_MAX_BYTES {
            return Err(format!("单分片超过上限 {MEDIA_CHUNK_MAX_BYTES} 字节"));
        }
        if total_bytes > MAX_SINGLE_BLOB_BYTES {
            return Err("媒体文件超过单文件 512 MiB 上限".into());
        }
        let target = self.blob_path(&hash, thumb);
        if target.exists() {
            let size = fs::metadata(&target).map_or(total_bytes, |m| m.len());
            return Ok(BlobChunkResult {
                sha256: hash,
                received_bytes: size,
                completed: true,
            });
        }
        let part = self.upload_part_path(&hash, thumb);
        if let Some(parent) = part.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let existing_len = fs::metadata(&part).map_or(0, |m| m.len());
        if offset > existing_len {
            return Err(format!(
                "分片偏移不连续：期望 offset <= {existing_len}，收到 {offset}"
            ));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&part)
            .map_err(|e| format!("无法打开媒体分片临时文件：{e}"))?;
        file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        file.write_all(chunk).map_err(|e| e.to_string())?;
        let received = offset + chunk.len() as u64;
        if received < existing_len && final_chunk {
            file.set_len(received).map_err(|e| e.to_string())?;
        }
        file.flush().map_err(|e| e.to_string())?;
        drop(file);

        let should_finalize = final_chunk || (total_bytes > 0 && received >= total_bytes);
        if !should_finalize {
            return Ok(BlobChunkResult {
                sha256: hash,
                received_bytes: received,
                completed: false,
            });
        }
        let actual = hash_file_sha256(&part)?;
        if actual != hash {
            let _ = fs::remove_file(&part);
            return Err(format!("媒体文件 sha256 校验失败：期望 {hash}，实际 {actual}"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::rename(&part, &target).map_err(|e| format!("媒体原子落盘失败：{e}"))?;
        if !thumb {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            for post in st.posts.values_mut() {
                let mut changed = false;
                for m in &mut post.media {
                    if m.sha256 == hash && !m.has_full_blob {
                        m.has_full_blob = true;
                        changed = true;
                    }
                }
                if changed {
                    let snap = post.clone();
                    append_moment_shard(&self.root, &snap);
                }
            }
        }
        Ok(BlobChunkResult {
            sha256: hash,
            received_bytes: received,
            completed: true,
        })
    }

    pub fn read_blob_chunk(
        &self,
        raw_hash: &str,
        thumb: bool,
        offset: u64,
        len: usize,
    ) -> Result<(Vec<u8>, u64, bool), String> {
        let hash = validate_sha256(raw_hash)?;
        let path = self.blob_path(&hash, thumb);
        let mut file = File::open(&path).map_err(|_| format!("未找到媒体对象：{hash}"))?;
        let total = file.metadata().map_err(|e| e.to_string())?.len();
        if offset >= total {
            return Ok((Vec::new(), total, true));
        }
        file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        let to_read = len.clamp(1, MEDIA_CHUNK_MAX_BYTES).min((total - offset) as usize);
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf).map_err(|e| e.to_string())?;
        let eof = offset + buf.len() as u64 >= total;
        Ok((buf, total, eof))
    }

    pub fn blob_path(&self, hash: &str, thumb: bool) -> PathBuf {
        if thumb {
            self.root.join("thumbs").join(format!("{hash}.webp"))
        } else {
            let prefix = &hash[..2.min(hash.len())];
            self.root.join("media").join(prefix).join(format!("{hash}.bin"))
        }
    }

    fn upload_part_path(&self, hash: &str, thumb: bool) -> PathBuf {
        let kind = if thumb { "thumb" } else { "full" };
        self.root.join("uploads").join(format!("{hash}.{kind}.part"))
    }

    pub fn enqueue_reaction(&self, post_id: &str, trigger_at_ms: u64, kind: ReactionKind) {
        {
            let mut q = self.pending_reactions.write().unwrap_or_else(|e| e.into_inner());
            q.push(PendingReaction {
                id: new_id("rxn"),
                post_id: post_id.to_owned(),
                trigger_at_ms,
                kind,
                attempts: 0,
            });
            q.sort_by_key(|r| r.trigger_at_ms);
            persist_pending_reactions(&self.root, &q);
        }
        self.reaction_notify.notify_one();
    }

    pub fn pending_reactions_snapshot(&self) -> Vec<PendingReaction> {
        self.pending_reactions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn pop_next_due_reaction(&self, now: u64) -> Option<PendingReaction> {
        let mut q = self.pending_reactions.write().unwrap_or_else(|e| e.into_inner());
        q.sort_by_key(|r| r.trigger_at_ms);
        if q.first().is_some_and(|r| r.trigger_at_ms <= now) {
            let item = q.remove(0);
            persist_pending_reactions(&self.root, &q);
            Some(item)
        } else {
            None
        }
    }

    pub(crate) fn next_reaction_due_ms(&self) -> Option<u64> {
        self.pending_reactions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| r.trigger_at_ms)
            .min()
    }

    pub(crate) fn requeue_reaction(&self, mut item: PendingReaction, next_due_ms: u64) {
        item.attempts += 1;
        item.trigger_at_ms = next_due_ms;
        {
            let mut q = self.pending_reactions.write().unwrap_or_else(|e| e.into_inner());
            q.push(item);
            q.sort_by_key(|r| r.trigger_at_ms);
            persist_pending_reactions(&self.root, &q);
        }
        self.reaction_notify.notify_one();
    }

    pub(crate) fn cancel_reactions_for_post(&self, post_id: &str, reply_to_id: Option<&str>) {
        let mut q = self.pending_reactions.write().unwrap_or_else(|e| e.into_inner());
        let before = q.len();
        q.retain(|r| {
            if r.post_id != post_id {
                return true;
            }
            match (&r.kind, reply_to_id) {
                (ReactionKind::PostCreated, None) => false,
                (ReactionKind::UserReplied { reply_id }, Some(target)) => reply_id != target,
                _ => true,
            }
        });
        if q.len() != before {
            persist_pending_reactions(&self.root, &q);
        }
    }
}

pub fn new_id(prefix: &str) -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}_{}", now_ms(), &raw[..8])
}

pub(super) fn jitter_u64(span: u64) -> u64 {
    if span == 0 {
        return 0;
    }
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let sample = u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]);
    sample % span
}

pub(super) fn jittered_post_reaction_delay_ms() -> u64 {
    // 55s ~ 70s 随机微抖动，模拟真人刷到并看完动态的自然节奏
    55_000 + jitter_u64(15_001)
}

pub(super) fn jittered_reply_followup_delay_ms() -> u64 {
    // 12s ~ 20s 评论区追评续聊节奏
    12_000 + jitter_u64(8_001)
}

pub(super) fn validate_sha256(raw: &str) -> Result<String, String> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.len() != 64 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("无效的 sha256 摘要：{raw}"));
    }
    Ok(clean)
}

fn hash_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn normalize_tags(raw: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let clean = item.trim().trim_start_matches('#').trim();
        if clean.is_empty() {
            continue;
        }
        let key = clean.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clean.chars().take(24).collect());
        }
        if out.len() >= 8 {
            break;
        }
    }
    out
}

pub fn extract_auto_tags(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut tags = Vec::new();
    for token in text.split_whitespace() {
        if let Some(rest) = token.strip_prefix('#') {
            let clean = rest.trim_matches(|c: char| {
                !c.is_alphanumeric() && c != '_' && c != '-' && !('\u{4e00}'..='\u{9fff}').contains(&c)
            });
            if !clean.is_empty() {
                tags.push(clean.to_owned());
            }
        }
    }
    const RULES: &[(&[&str], &str)] = &[
        (&["rust", "flutter", "dart", "代码", "编译", "bug", "架构", "quic", "shader", "api", "git"], "技术"),
        (&["pcb", "焊", "cnc", "3d打印", "硬件", "单片机", "电路", "电机", "外壳", "传感器"], "硬件"),
        (&["咖啡", "晚饭", "午饭", "吃", "喝", "散步", "天气", "睡眠", "早睡", "熬夜", "猫", "狗"], "日常"),
        (&["电影", "书", "音乐", "游戏", "番", "看完了", "推荐", "摄影", "照片"], "影音"),
        (&["灵感", "想法", "方案", "设计", "产品", "计划", "复盘", "总结"], "灵感"),
        (&["运动", "跑步", "健身", "骑行", "旅行", "出门"], "生活"),
    ];
    for (keywords, label) in RULES {
        if keywords.iter().any(|kw| lower.contains(kw)) {
            tags.push((*label).to_owned());
        }
    }
    if tags.is_empty() {
        tags.push("随记".to_owned());
    }
    normalize_tags(&tags).into_iter().take(4).collect()
}

pub fn classify_category(text: &str, manual: &[String], auto: &[String]) -> String {
    let all = format!("{} {} {}", text.to_ascii_lowercase(), manual.join(" "), auto.join(" "));
    if all.contains("技术") || all.contains("rust") || all.contains("flutter") || all.contains("硬件") {
        "tech".to_owned()
    } else if all.contains("灵感") || all.contains("方案") || all.contains("设计") {
        "idea".to_owned()
    } else if all.contains("影音") || all.contains("书") || all.contains("电影") {
        "reading".to_owned()
    } else if all.contains("计划") || all.contains("待办") || all.contains("复盘") {
        "work".to_owned()
    } else {
        "life".to_owned()
    }
}

pub(super) fn derive_note_title(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.trim_start_matches('#').trim().chars().take(32).collect())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| "未命名笔记".to_owned())
}

pub(super) fn record_interest_tags(profile: &mut PersonalProfile, manual: &[String], auto: &[String]) {
    for tag in manual.iter().chain(auto.iter()) {
        let entry = profile.interest_tags.entry(tag.clone()).or_insert(0);
        *entry = entry.saturating_add(1);
    }
}

pub(super) fn merge_replies(a: &[MomentReply], b: &[MomentReply]) -> Vec<MomentReply> {
    let mut map: HashMap<String, MomentReply> = HashMap::new();
    for r in a.iter().chain(b.iter()) {
        map.entry(r.id.clone()).or_insert_with(|| r.clone());
    }
    let mut out: Vec<MomentReply> = map.into_values().collect();
    out.sort_by_key(|r| r.created_at_ms);
    out
}

pub(super) fn append_op_locked(
    root: &Path,
    st: &mut SpaceState,
    op_id: String,
    device_id: String,
    ts_ms: u64,
    kind: SyncOpKind,
) -> u64 {
    append_op_with_origin_locked(root, st, op_id, device_id, ts_ms, kind, None, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn append_op_with_origin_locked(
    root: &Path,
    st: &mut SpaceState,
    op_id: String,
    device_id: String,
    ts_ms: u64,
    kind: SyncOpKind,
    origin_node_id: Option<&str>,
    origin_seq: Option<u64>,
) -> u64 {
    st.next_seq += 1;
    let seq = st.next_seq;
    let eff_origin = origin_node_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&st.node_id)
        .to_owned();
    let eff_origin_seq = origin_seq.filter(|&n| n > 0).unwrap_or(seq);
    let cursor = st.origin_cursors.entry(eff_origin.clone()).or_insert(0);
    *cursor = (*cursor).max(eff_origin_seq);
    st.seen_op_ids.insert(op_id.clone());
    let op = SyncOp {
        seq,
        origin_node_id: eff_origin,
        origin_seq: eff_origin_seq,
        op_id,
        device_id,
        ts_ms,
        kind,
    };
    append_jsonl(&root.join("ops.jsonl"), &op);
    st.ops.push(op);
    seq
}

pub(super) fn append_moment_shard(root: &Path, post: &MomentPost) {
    let parts = local_parts_from_ms(post.created_at_ms);
    let path = root.join(format!("moments_{:04}-{:02}.jsonl", parts.year, parts.month));
    append_jsonl(&path, post);
}

pub(super) fn append_jsonl<T: Serialize>(path: &Path, value: &T) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
        && let Ok(line) = serde_json::to_string(value)
    {
        let _ = writeln!(file, "{line}");
    }
}

pub(super) fn persist_profile(root: &Path, profile: &PersonalProfile) {
    if let Ok(bytes) = serde_json::to_vec_pretty(profile) {
        let _ = write_atomic_file(&root.join("profile.json"), &bytes);
    }
}

pub(super) fn persist_delegations(root: &Path, delegations: &HashMap<String, DelegationRecord>) {
    let list: Vec<&DelegationRecord> = delegations.values().collect();
    if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
        let _ = write_atomic_file(&root.join("delegations.json"), &bytes);
    }
}

pub(super) fn persist_pending_reactions(root: &Path, items: &[PendingReaction]) {
    if let Ok(bytes) = serde_json::to_vec_pretty(items) {
        let _ = write_atomic_file(&root.join("pending_reactions.json"), &bytes);
    }
}

pub(super) fn load_pending_reactions(root: &Path) -> Vec<PendingReaction> {
    fs::read(root.join("pending_reactions.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<PendingReaction>>(&b).ok())
        .unwrap_or_default()
}

fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> Vec<T> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<T>(&l).ok())
        .collect()
}

pub(super) fn load_space_state(root: &Path, st: &mut SpaceState) {
    let node_id_path = root.join("node_id");
    st.node_id = fs::read_to_string(&node_id_path)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let id = new_id("node");
            let _ = write_atomic_file(&node_id_path, id.as_bytes());
            id
        });
    if let Ok(bytes) = fs::read(root.join("profile.json"))
        && let Ok(profile) = serde_json::from_slice::<PersonalProfile>(&bytes)
    {
        st.profile = profile;
    }
    if let Ok(bytes) = fs::read(root.join("delegations.json"))
        && let Ok(list) = serde_json::from_slice::<Vec<DelegationRecord>>(&bytes)
    {
        for d in list {
            st.delegations.insert(d.id.clone(), d);
        }
    }
    if let Ok(entries) = fs::read_dir(root) {
        let mut shards: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("moments_") && n.ends_with(".jsonl"))
            })
            .collect();
        shards.sort();
        for shard in shards {
            for post in read_jsonl::<MomentPost>(&shard) {
                st.posts.insert(post.id.clone(), post);
            }
        }
    }
    for note in read_jsonl::<PersonalNote>(&root.join("notes.jsonl")) {
        st.notes.insert(note.id.clone(), note);
    }
    for mem in read_jsonl::<LifeMemoryRecord>(&root.join("life_memory.jsonl")) {
        st.memories.insert(mem.id.clone(), mem);
    }
    for op in read_jsonl::<SyncOp>(&root.join("ops.jsonl")) {
        st.next_seq = st.next_seq.max(op.seq);
        let origin = if op.origin_node_id.is_empty() {
            st.node_id.clone()
        } else {
            op.origin_node_id.clone()
        };
        let oseq = if op.origin_seq > 0 { op.origin_seq } else { op.seq };
        let entry = st.origin_cursors.entry(origin).or_insert(0);
        *entry = (*entry).max(oseq);
        st.seen_op_ids.insert(op.op_id.clone());
        st.ops.push(op);
    }
}
