//! 个人智能后台自动记忆提炼、语义去重合并与原地更新引擎（无需手动开关）。
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ziagent_harness::personal_companion::{
    CompanionTurnSnapshot, PersonalMemoryDistillOp, distill_personal_memories,
};
use ziagent_harness::usage::now_ms;

use crate::daemon::SessionManager;

use super::storage::append_jsonl;
use super::{LifeMemoryRecord, PersonalSpace, new_id};

const MAX_CONTEXT_DIGEST_RECORDS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryUpsertOutcome {
    Added,
    Updated,
    Unchanged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryDistillSummary {
    pub added: usize,
    pub updated: usize,
    pub forgotten: usize,
}

impl PersonalSpace {
    /// 按 ID 原地更新已有个人记忆（保留原 ID，刷新正文、分类、来源与时间戳并追加 JSONL 覆写记录）。
    pub fn update_memory(
        &self,
        memory_id: &str,
        category: Option<&str>,
        fact: &str,
        source: &str,
    ) -> Result<LifeMemoryRecord, String> {
        let clean = fact.trim();
        if clean.is_empty() {
            return Err("更新后的记忆内容不能为空".into());
        }
        let ts = now_ms();
        let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = st.memories.get_mut(memory_id).filter(|m| !m.deleted) else {
            return Err(format!("未找到可更新的记忆：{memory_id}"));
        };
        let next_cat = category
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| rec.category.clone());
        if rec.fact == clean && rec.category == next_cat {
            return Ok(rec.clone());
        }
        rec.fact = clean.to_owned();
        rec.category = next_cat;
        rec.source = source.to_owned();
        rec.updated_at_ms = ts;
        let updated = rec.clone();
        append_jsonl(&self.root.join("life_memory.jsonl"), &updated);
        Ok(updated)
    }

    /// 智能写入个人记忆：自动识别完全重复与高重合旧记忆并就地更新，避免同主题反复堆积碎片。
    pub fn upsert_memory_smart(
        &self,
        category: &str,
        fact: &str,
        source: &str,
    ) -> Result<(LifeMemoryRecord, MemoryUpsertOutcome), String> {
        let clean = fact.trim();
        if clean.is_empty() {
            return Err("记忆内容不能为空".into());
        }
        let cat = if category.trim().is_empty() {
            "life".to_owned()
        } else {
            category.trim().to_ascii_lowercase()
        };
        let ts = now_ms();
        let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());

        // 1. 精确命中（忽略大小写与空白标点差异）
        let norm_new = normalize_fact_text(clean);
        if let Some(existing_id) = st
            .memories
            .values()
            .find(|m| {
                !m.deleted
                    && (m.fact.eq_ignore_ascii_case(clean)
                        || (!norm_new.is_empty() && normalize_fact_text(&m.fact) == norm_new))
            })
            .map(|m| m.id.clone())
        {
            let rec = st.memories.get_mut(&existing_id).unwrap();
            if rec.category == "context_digest" && cat != "context_digest" {
                rec.category = cat;
                rec.source = source.to_owned();
                rec.updated_at_ms = ts;
                let snap = rec.clone();
                append_jsonl(&self.root.join("life_memory.jsonl"), &snap);
                return Ok((snap, MemoryUpsertOutcome::Updated));
            }
            return Ok((rec.clone(), MemoryUpsertOutcome::Unchanged));
        }

        // 2. 高重合语义近邻（同主题修正/细化）：就地覆写更新而非新增重复条（压缩摘要按时间窗保留独立快照）
        if cat != "context_digest" {
            let new_tokens = fact_tokens(clean);
            let mut best_match: Option<(String, f64)> = None;
            for m in st.memories.values().filter(|m| !m.deleted) {
                if m.category == "context_digest" {
                    continue;
                }
                let cat_compatible = m.category == cat || m.category == "life" || cat == "life";
                if !cat_compatible {
                    continue;
                }
                let score = fact_similarity(&norm_new, &new_tokens, &m.fact);
                if score > 0.0 && best_match.as_ref().is_none_or(|(_, prev)| score > *prev) {
                    best_match = Some((m.id.clone(), score));
                }
            }
            if let Some((match_id, _)) = best_match {
                let rec = st.memories.get_mut(&match_id).unwrap();
                rec.fact = clean.to_owned();
                if rec.category == "life" && cat != "life" {
                    rec.category = cat;
                }
                rec.source = source.to_owned();
                rec.updated_at_ms = ts;
                let snap = rec.clone();
                append_jsonl(&self.root.join("life_memory.jsonl"), &snap);
                return Ok((snap, MemoryUpsertOutcome::Updated));
            }
        }

        // 3. 新增记忆；若为压缩摘要类目则自动淘汰最旧的冗余摘要，避免挤占长期生活记忆
        let rec = LifeMemoryRecord {
            id: new_id("mem"),
            category: cat.clone(),
            fact: clean.to_owned(),
            source: source.to_owned(),
            created_at_ms: ts,
            updated_at_ms: ts,
            deleted: false,
        };
        st.memories.insert(rec.id.clone(), rec.clone());
        append_jsonl(&self.root.join("life_memory.jsonl"), &rec);

        if cat == "context_digest" {
            let mut digests: Vec<(String, u64)> = st
                .memories
                .values()
                .filter(|m| !m.deleted && m.category == "context_digest")
                .map(|m| (m.id.clone(), m.updated_at_ms))
                .collect();
            if digests.len() > MAX_CONTEXT_DIGEST_RECORDS {
                digests.sort_by_key(|(_, updated)| *updated);
                let excess = digests.len() - MAX_CONTEXT_DIGEST_RECORDS;
                for (old_id, _) in digests.into_iter().take(excess) {
                    if let Some(old) = st.memories.get_mut(&old_id) {
                        old.deleted = true;
                        old.updated_at_ms = ts;
                        append_jsonl(&self.root.join("life_memory.jsonl"), old);
                    }
                }
            }
        }
        Ok((rec, MemoryUpsertOutcome::Added))
    }

    /// 批量应用后台自动提炼出的增/改/忘操作。
    pub fn apply_distilled_memory_ops(
        &self,
        ops: Vec<PersonalMemoryDistillOp>,
        source: &str,
    ) -> MemoryDistillSummary {
        let mut summary = MemoryDistillSummary::default();
        for op in ops {
            match op {
                PersonalMemoryDistillOp::Add { category, fact } => {
                    if let Ok((_, outcome)) = self.upsert_memory_smart(&category, &fact, source) {
                        match outcome {
                            MemoryUpsertOutcome::Added => summary.added += 1,
                            MemoryUpsertOutcome::Updated => summary.updated += 1,
                            MemoryUpsertOutcome::Unchanged => {}
                        }
                    }
                }
                PersonalMemoryDistillOp::Update {
                    memory_id,
                    category,
                    fact,
                } => {
                    if self
                        .update_memory(&memory_id, category.as_deref(), &fact, source)
                        .is_ok()
                    {
                        summary.updated += 1;
                    } else if let Ok((_, outcome)) = self.upsert_memory_smart(
                        category.as_deref().unwrap_or("life"),
                        &fact,
                        source,
                    ) {
                        match outcome {
                            MemoryUpsertOutcome::Added => summary.added += 1,
                            MemoryUpsertOutcome::Updated => summary.updated += 1,
                            MemoryUpsertOutcome::Unchanged => {}
                        }
                    }
                }
                PersonalMemoryDistillOp::Forget { memory_id } => {
                    if self.forget_memory(&memory_id) {
                        summary.forgotten += 1;
                    }
                }
            }
        }
        summary
    }

    /// 按优先级召回注入上下文的个人记忆：长期事实优先（最多 `durable_limit` 条），辅以最新 `digest_limit` 条摘要。
    pub fn recall_prompt_memories(
        &self,
        durable_limit: usize,
        digest_limit: usize,
    ) -> Vec<LifeMemoryRecord> {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let mut durable: Vec<LifeMemoryRecord> = st
            .memories
            .values()
            .filter(|m| !m.deleted && m.category != "context_digest")
            .cloned()
            .collect();
        durable.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        durable.truncate(durable_limit);

        let mut digests: Vec<LifeMemoryRecord> = st
            .memories
            .values()
            .filter(|m| !m.deleted && m.category == "context_digest")
            .cloned()
            .collect();
        digests.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        digests.truncate(digest_limit);

        durable.extend(digests);
        durable
    }
}

/// 伴侣对话回合完成后，非阻塞后台自动提炼/更新个人长期记忆。
pub fn schedule_turn_memory_distill(
    space: Arc<PersonalSpace>,
    manager: Weak<SessionManager>,
    snapshot: CompanionTurnSnapshot,
) {
    if snapshot.used_personal_memory_tool || is_trivial_text(&snapshot.user_text) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(mgr) = manager.upgrade() else {
        return;
    };
    let config = mgr.current_default_config();
    if config.is_unconfigured() {
        return;
    }
    handle.spawn(async move {
        let existing: Vec<(String, String, String)> = space
            .recall_prompt_memories(20, 0)
            .into_iter()
            .map(|m| (m.id, m.category, m.fact))
            .collect();
        if let Ok(ops) = distill_personal_memories(
            config,
            "companion_chat",
            &existing,
            &snapshot.user_text,
            Some(&snapshot.assistant_text),
        )
        .await
            && !ops.is_empty()
        {
            space.apply_distilled_memory_ops(ops, "auto_chat");
        }
    });
}

/// 动态或笔记创建/更新后，非阻塞后台自动提取并更新相关个人记忆（带幂等去重键，避免 REST 与事件流重复提炼）。
pub fn schedule_entry_memory_distill(
    space: Arc<PersonalSpace>,
    manager: Weak<SessionManager>,
    source_label: &'static str,
    text: String,
) {
    schedule_entry_memory_distill_with_key(space, manager, source_label, None, text);
}

pub fn schedule_entry_memory_distill_with_key(
    space: Arc<PersonalSpace>,
    manager: Weak<SessionManager>,
    source_label: &'static str,
    dedup_key: Option<String>,
    text: String,
) {
    if is_trivial_text(&text) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let Some(mgr) = manager.upgrade() else {
        return;
    };
    let config = mgr.current_default_config();
    if config.is_unconfigured() {
        return;
    }
    if let Some(key) = dedup_key && !mark_entry_distill_seen(key) {
        return;
    }
    handle.spawn(async move {
        let existing: Vec<(String, String, String)> = space
            .recall_prompt_memories(20, 0)
            .into_iter()
            .map(|m| (m.id, m.category, m.fact))
            .collect();
        if let Ok(ops) =
            distill_personal_memories(config, source_label, &existing, &text, None).await
            && !ops.is_empty()
        {
            space.apply_distilled_memory_ops(ops, source_label);
        }
    });
}

fn mark_entry_distill_seen(key: String) -> bool {
    static SEEN: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    let ring = SEEN.get_or_init(|| Mutex::new(VecDeque::with_capacity(128)));
    let mut guard = ring.lock().unwrap_or_else(|e| e.into_inner());
    if guard.iter().any(|existing| existing == &key) {
        return false;
    }
    if guard.len() >= 128 {
        guard.pop_front();
    }
    guard.push_back(key);
    true
}

fn is_trivial_text(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.chars().count() < 4
}

fn normalize_fact_text(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace() && !is_punct(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_punct(c: char) -> bool {
    matches!(
        c,
        ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '"' | '\'' | '-' | '_'
            | '，' | '。' | '、' | '；' | '：' | '！' | '？' | '（' | '）' | '【' | '】'
            | '「' | '」' | '“' | '”' | '‘' | '’' | '·'
    )
}

fn fact_tokens(raw: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();
    let flush_ascii = |buf: &mut String, dst: &mut HashSet<String>| {
        if buf.len() >= 2 {
            dst.insert(buf.to_ascii_lowercase());
        }
        buf.clear();
    };
    let flush_cjk = |run: &mut Vec<char>, dst: &mut HashSet<String>| {
        if run.len() == 1 {
            dst.insert(run[0].to_string());
        } else {
            for w in run.windows(2) {
                dst.insert(format!("{}{}", w[0], w[1]));
            }
        }
        run.clear();
    };
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk_run, &mut out);
            ascii_buf.push(ch);
        } else if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            flush_ascii(&mut ascii_buf, &mut out);
            cjk_run.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut out);
            flush_cjk(&mut cjk_run, &mut out);
        }
    }
    flush_ascii(&mut ascii_buf, &mut out);
    flush_cjk(&mut cjk_run, &mut out);
    out
}

fn fact_similarity(norm_new: &str, new_tokens: &HashSet<String>, old_raw: &str) -> f64 {
    let norm_old = normalize_fact_text(old_raw);
    if norm_new.is_empty() || norm_old.is_empty() {
        return 0.0;
    }
    let min_chars = norm_new.chars().count().min(norm_old.chars().count());
    if min_chars >= 6 && (norm_new.contains(&norm_old) || norm_old.contains(norm_new)) {
        return 0.92;
    }
    let old_tokens = fact_tokens(old_raw);
    let min_len = new_tokens.len().min(old_tokens.len());
    if min_len < 4 {
        return 0.0;
    }
    let inter = new_tokens.intersection(&old_tokens).count();
    if inter == 0 {
        return 0.0;
    }
    let union = new_tokens.len() + old_tokens.len() - inter;
    let jaccard = inter as f64 / union as f64;
    let overlap = inter as f64 / min_len as f64;
    if jaccard >= 0.58 || (overlap >= 0.78 && jaccard >= 0.42) {
        jaccard
    } else {
        0.0
    }
}
