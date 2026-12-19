//! Agent/Bot 原生机器协作通信：可读短别名花名册、链接式共享黑板（ScaleMAS）、
//! 运行时自动证据核验徽章（PCM）、血缘消费记录（Airlock）、唤醒配额与按需 Git Worktree 隔离。
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use ziagent_runtime::prelude::*;

pub const WAKE_BUDGET_PER_PAIR: u32 = 16;
const MAX_BOARD_POSTS: usize = 256;
const MAX_SUMMARY_CHARS: usize = 2400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeKind {
    #[default]
    Finding,
    Question,
    Directive,
    Critique,
    Alert,
    Handoff,
    Ack,
}

impl EnvelopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Finding => "finding",
            Self::Question => "question",
            Self::Directive => "directive",
            Self::Critique => "critique",
            Self::Alert => "alert",
            Self::Handoff => "handoff",
            Self::Ack => "ack",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofStatus {
    Verified,
    #[default]
    Unverified,
    Stale,
}

impl ProofStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Unverified => "unverified",
            Self::Stale => "stale",
        }
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct AgentRoster {
    /// 短别名（不带 @，如 "backend"、"verifier"）-> agent_id
    #[serde(default)]
    pub handle_to_id: BTreeMap<String, String>,
    /// agent_id -> 短别名
    #[serde(default)]
    pub id_to_handle: BTreeMap<String, String>,
    /// 唤醒预算计数器："{run_id}:{from}->{to}" -> 本 Run 已主动唤醒次数
    #[serde(default)]
    pub wake_counts: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardPost {
    pub id: String,
    pub from_id: String,
    pub from_handle: String,
    pub kind: EnvelopeKind,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    pub proof: ProofStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verified_refs: Vec<String>,
    #[serde(default)]
    pub cited_by: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers: Vec<String>,
    #[serde(default)]
    pub retracted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retracted_reason: Option<String>,
    pub created_at: u64,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct SharedBoard {
    #[serde(default)]
    pub next_seq: u64,
    #[serde(default)]
    pub posts: BTreeMap<String, BoardPost>,
}

pub fn install(rt: &mut Runtime) {
    rt.store.register_saved_component::<AgentRoster>(
        "ziagent_harness::agent_comms::AgentRoster",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<SharedBoard>(
        "ziagent_harness::agent_comms::SharedBoard",
        ForkRule::Copy,
    );
}

pub fn normalize_handle(raw: &str) -> String {
    raw.trim().trim_start_matches('@').to_ascii_lowercase()
}

pub fn valid_handle(raw: &str) -> bool {
    let h = normalize_handle(raw);
    !h.is_empty()
        && h.len() <= 32
        && !matches!(h.as_str(), "root" | "coordinator" | "all" | "everyone")
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn ensure_roster(rt: &mut Runtime, root: Entity) {
    if !rt.store.has::<AgentRoster>(root) {
        rt.store.insert(root, AgentRoster::default());
    }
}

pub fn ensure_board(rt: &mut Runtime, root: Entity) {
    if !rt.store.has::<SharedBoard>(root) {
        rt.store.insert(root, SharedBoard::default());
    }
}

pub fn register_handle(
    rt: &mut Runtime,
    root: Entity,
    raw_handle: &str,
    agent_id: &str,
) -> Result<String, String> {
    let handle = normalize_handle(raw_handle);
    if !valid_handle(&handle) {
        return Err("handle must be 1..32 alphanumeric/-/_ chars and not reserved (root/coordinator/all)".into());
    }
    ensure_roster(rt, root);
    let roster = rt.store.get_mut::<AgentRoster>(root).unwrap();
    if let Some(existing) = roster.handle_to_id.get(&handle)
        && existing != agent_id
    {
        return Err(format!("handle @{handle} is already used by agent {existing}"));
    }
    if let Some(prev_handle) = roster.id_to_handle.insert(agent_id.to_owned(), handle.clone())
        && prev_handle != handle
    {
        roster.handle_to_id.remove(&prev_handle);
    }
    roster.handle_to_id.insert(handle.clone(), agent_id.to_owned());
    Ok(handle)
}

pub fn rebind_handle(rt: &mut Runtime, root: Entity, raw_handle: &str, new_agent_id: &str) {
    let handle = normalize_handle(raw_handle);
    if !valid_handle(&handle) {
        return;
    }
    ensure_roster(rt, root);
    let roster = rt.store.get_mut::<AgentRoster>(root).unwrap();
    if let Some(old_id) = roster.handle_to_id.insert(handle.clone(), new_agent_id.to_owned()) {
        roster.id_to_handle.remove(&old_id);
    }
    roster.id_to_handle.insert(new_agent_id.to_owned(), handle);
}

pub fn resolve_target_id(rt: &Runtime, root: Entity, raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('@').unwrap_or(trimmed);
    let lower = stripped.to_ascii_lowercase();
    if matches!(lower.as_str(), "root" | "coordinator") {
        return rt
            .store
            .get::<AgentId>(root)
            .map(|a| a.0.clone())
            .unwrap_or_else(|| trimmed.to_owned());
    }
    if let Some(roster) = rt.store.get::<AgentRoster>(root)
        && let Some(found) = roster.handle_to_id.get(&lower)
    {
        return found.clone();
    }
    if let Some(bot_name) = lower.strip_prefix("bot:") {
        for &e in rt.live_agents() {
            if let Some(task) = rt.store.get::<crate::agents::AgentTask>(e)
                && task
                    .bot_name
                    .as_deref()
                    .is_some_and(|b| b.eq_ignore_ascii_case(bot_name))
                && let Some(aid) = rt.store.get::<AgentId>(e)
            {
                return aid.0.clone();
            }
        }
        if let Some(archived) = rt.store.get::<crate::agents::ArchivedAgents>(root) {
            for (aid, snap) in archived.0.iter().rev() {
                if snap["resume_meta"]["bot_name"]
                    .as_str()
                    .is_some_and(|b| b.eq_ignore_ascii_case(bot_name))
                {
                    return aid.clone();
                }
            }
        }
    }
    trimmed.to_owned()
}

pub fn display_handle(rt: &Runtime, root: Entity, entity: Entity) -> String {
    if entity == root {
        return "@coordinator".into();
    }
    let aid = rt
        .store
        .get::<AgentId>(entity)
        .map(|a| a.0.as_str())
        .unwrap_or_default();
    if let Some(roster) = rt.store.get::<AgentRoster>(root)
        && let Some(h) = roster.id_to_handle.get(aid)
    {
        return format!("@{h}");
    }
    if let Some(task) = rt.store.get::<crate::agents::AgentTask>(entity) {
        if let Some(h) = task.handle.as_deref().filter(|s| !s.is_empty()) {
            return format!("@{h}");
        }
        if let Some(b) = task.bot_name.as_deref().filter(|s| !s.is_empty()) {
            return format!("@bot:{b}");
        }
    }
    aid.to_owned()
}

pub fn check_and_consume_wake_budget(
    rt: &mut Runtime,
    root: Entity,
    from_id: &str,
    to_id: &str,
) -> Result<u32, String> {
    let run_id = rt
        .store
        .get::<ziagent_runtime::execution::RunState>(root)
        .map(|r| r.0.id.clone())
        .unwrap_or_else(|| "idle".into());
    ensure_roster(rt, root);
    let key = format!("{run_id}:{from_id}->{to_id}");
    let roster = rt.store.get_mut::<AgentRoster>(root).unwrap();
    // 清理旧 Run 计数，防止无限增长
    if roster.wake_counts.len() > 256 {
        let prefix = format!("{run_id}:");
        roster.wake_counts.retain(|k, _| k.starts_with(&prefix));
    }
    let count = roster.wake_counts.entry(key).or_default();
    if *count >= WAKE_BUDGET_PER_PAIR {
        return Err(format!(
            "wake budget to {to_id} exhausted for this run ({WAKE_BUDGET_PER_PAIR}x); summarize findings instead of ping-ponging"
        ));
    }
    *count += 1;
    Ok(*count)
}

/// 由 Rust Runtime 客观核验消息附带的引用指针（模型不可伪造）。
pub fn verify_refs(
    rt: &Runtime,
    root: Entity,
    caller: Entity,
    refs: &[String],
) -> (ProofStatus, Vec<String>) {
    let cleaned: Vec<String> = refs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if cleaned.is_empty() {
        return (ProofStatus::Unverified, Vec::new());
    }

    let mut known_ops: BTreeSet<String> = BTreeSet::new();
    let mut stale_refs: BTreeSet<String> = BTreeSet::new();
    let mut known_artifacts: BTreeSet<String> = BTreeSet::new();

    if let Some(s) = rt.store.get::<crate::strategies::StrategyState>(root) {
        for (_, op_ref) in &s.observations {
            known_ops.insert(op_ref.clone());
        }
        if let Some(g) = &s.goal {
            for ev in &g.evidence {
                if ev.stale {
                    stale_refs.insert(ev.reference.clone());
                } else {
                    known_ops.insert(ev.reference.clone());
                }
            }
        }
    }
    for entity in [caller, root] {
        if let Some(conv) = rt.store.get::<Conversation>(entity) {
            let aid = rt
                .store
                .get::<AgentId>(entity)
                .map(|a| a.0.as_str())
                .unwrap_or_default();
            for item in crate::evidence::artifact_sources(conv.entries().rev(), aid) {
                known_artifacts.insert(item.reference.uri.clone());
                known_artifacts.insert(item.reference.hash.0.clone());
            }
        }
        if let Some(comp) = rt.store.get::<crate::compaction::CompactionState>(entity) {
            for t in &comp.tracked {
                if t.name == "artifacts" {
                    for v in &t.values {
                        known_artifacts.insert(v.clone());
                    }
                }
            }
        }
    }
    if let Some(archived) = rt.store.get::<crate::agents::ArchivedAgents>(root) {
        for snap in archived.0.values() {
            if let Ok(list) = serde_json::from_value::<Vec<crate::evidence::ArtifactSource>>(
                snap["artifacts"].clone(),
            ) {
                for item in list {
                    known_artifacts.insert(item.reference.uri);
                    known_artifacts.insert(item.reference.hash.0);
                }
            }
        }
    }
    let board = rt.store.get::<SharedBoard>(root);
    let tasks = rt.store.get::<crate::agents::TaskBoard>(root);
    let runtime_prefix = format!(
        "operation:{}:",
        rt.store
            .resource::<ziagent_runtime::effects::RuntimeInstance>()
            .0
    );

    let mut verified = Vec::new();
    let mut any_stale = false;
    let mut all_verified = true;

    for r in &cleaned {
        if stale_refs.contains(r) {
            any_stale = true;
            all_verified = false;
            continue;
        }
        if let Some(post) = board.and_then(|b| b.posts.get(r)) {
            if post.retracted || post.proof == ProofStatus::Stale {
                any_stale = true;
                all_verified = false;
            } else {
                verified.push(r.clone());
            }
            continue;
        }
        let task_key = r.strip_prefix("task:").unwrap_or(r);
        if tasks.is_some_and(|t| t.0.contains_key(task_key)) {
            verified.push(r.clone());
            continue;
        }
        let normalized_blob = if !r.starts_with("blob:") && r.len() == 64 {
            Some(format!("blob:{r}.artifact"))
        } else if r.starts_with("blob:") && !r.ends_with(".artifact") {
            Some(format!("{r}.artifact"))
        } else {
            None
        };
        if known_artifacts.contains(r)
            || normalized_blob
                .as_deref()
                .is_some_and(|nb| known_artifacts.contains(nb))
        {
            verified.push(r.clone());
            continue;
        }
        if known_ops.contains(r) || (r.starts_with(&runtime_prefix) && r.len() > runtime_prefix.len())
        {
            verified.push(r.clone());
            continue;
        }
        all_verified = false;
    }

    let status = if any_stale {
        ProofStatus::Stale
    } else if all_verified && !verified.is_empty() {
        ProofStatus::Verified
    } else {
        ProofStatus::Unverified
    };
    (status, verified)
}

pub fn format_peer_envelope(
    msg_id: &str,
    from_handle: &str,
    kind: EnvelopeKind,
    priority: &str,
    proof: ProofStatus,
    refs: &[String],
    body: &str,
) -> String {
    let refs_attr = if refs.is_empty() {
        String::new()
    } else {
        format!(" refs=\"{}\"", refs.join(","))
    };
    let clean_body: String = body.trim().chars().take(MAX_SUMMARY_CHARS).collect();
    format!(
        "<peer_msg id=\"{msg_id}\" from=\"{from_handle}\" kind=\"{}\" priority=\"{priority}\" proof=\"{}\"{refs_attr}>\n{clean_body}\n</peer_msg>",
        kind.as_str(),
        proof.as_str()
    )
}

#[allow(clippy::too_many_arguments)]
pub fn post_to_board(
    rt: &mut Runtime,
    root: Entity,
    caller: Entity,
    kind: EnvelopeKind,
    summary: &str,
    refs: Vec<String>,
    mentions: Vec<String>,
    retract_id: Option<&str>,
    now_secs: u64,
) -> Result<(BoardPost, Vec<String>), String> {
    let clean = summary.trim();
    if clean.is_empty() {
        return Err("board_post requires non-empty text".into());
    }
    let from_id = rt
        .store
        .get::<AgentId>(caller)
        .map(|a| a.0.clone())
        .unwrap_or_default();
    let from_handle = display_handle(rt, root, caller);
    let (proof, verified_refs) = verify_refs(rt, root, caller, &refs);

    ensure_board(rt, root);
    let mut affected_consumers = Vec::new();
    let board = rt.store.get_mut::<SharedBoard>(root).unwrap();

    // Collect downstream consumers of retracted post (Airlock lineage alert)
    if let Some(old_id) = retract_id.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(old_post) = board.posts.get_mut(old_id) else {
            return Err(format!("board post {old_id} not found for retraction"));
        };
        if old_post.from_id != from_id && caller != root {
            return Err("only the post author or coordinator can retract a post".into());
        }
        old_post.retracted = true;
        old_post.retracted_reason = Some(clean.chars().take(240).collect());
        for c in &old_post.consumers {
            if c != &from_id && !affected_consumers.contains(c) {
                affected_consumers.push(c.clone());
            }
        }
    }

    // 递增被引用的前置黑板帖子 cited_by 权重（ScaleMAS 质量代理）
    for r in &refs {
        if let Some(cited) = board.posts.get_mut(r.trim()) {
            cited.cited_by = cited.cited_by.saturating_add(1);
        }
    }

    board.next_seq = board.next_seq.saturating_add(1);
    let post_id = format!("b-{}", board.next_seq);
    let normalized_mentions: Vec<String> = mentions
        .into_iter()
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty())
        .collect();
    let post = BoardPost {
        id: post_id.clone(),
        from_id,
        from_handle,
        kind,
        summary: clean.chars().take(MAX_SUMMARY_CHARS).collect(),
        refs,
        mentions: normalized_mentions,
        proof,
        verified_refs,
        cited_by: 0,
        consumers: Vec::new(),
        retracted: false,
        retracted_reason: None,
        created_at: now_secs,
    };
    board.posts.insert(post_id, post.clone());
    while board.posts.len() > MAX_BOARD_POSTS {
        board.posts.pop_first();
    }
    Ok((post, affected_consumers))
}

pub fn search_board(rt: &Runtime, root: Entity, query: Option<&str>, limit: usize) -> Value {
    let limit = limit.clamp(1, 16);
    let Some(board) = rt.store.get::<SharedBoard>(root) else {
        return json!({ "total": 0, "posts": [] });
    };
    let terms: Vec<String> = query
        .unwrap_or_default()
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let mut scored: Vec<(i64, &BoardPost)> = board
        .posts
        .values()
        .filter(|p| !p.retracted || !terms.is_empty())
        .filter_map(|p| {
            if terms.is_empty() {
                let score = (p.cited_by as i64) * 10
                    + if p.proof == ProofStatus::Verified { 5 } else { 0 };
                return Some((score, p));
            }
            let hay = format!(
                "{} {} {} {} {}",
                p.id,
                p.from_handle,
                p.kind.as_str(),
                p.summary,
                p.refs.join(" ")
            )
            .to_lowercase();
            let hits = terms.iter().filter(|t| hay.contains(t.as_str())).count() as i64;
            if hits == 0 {
                return None;
            }
            let score = hits * 30
                + (p.cited_by as i64) * 8
                + if p.proof == ProofStatus::Verified { 6 } else { 0 }
                - if p.retracted { 50 } else { 0 };
            Some((score, p))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.created_at.cmp(&a.1.created_at)));
    let items: Vec<Value> = scored
        .into_iter()
        .take(limit)
        .map(|(_, p)| {
            json!({
                "id": p.id,
                "from": p.from_handle,
                "kind": p.kind,
                "proof": p.proof,
                "cited_by": p.cited_by,
                "retracted": p.retracted,
                "refs": p.refs,
                "preview": p.summary.chars().take(240).collect::<String>(),
                "created_at": p.created_at,
            })
        })
        .collect();
    json!({
        "total": board.posts.len(),
        "returned": items.len(),
        "posts": items,
    })
}

pub fn visit_board_post(
    rt: &mut Runtime,
    root: Entity,
    caller: Entity,
    post_id: &str,
) -> Result<BoardPost, String> {
    let caller_id = rt
        .store
        .get::<AgentId>(caller)
        .map(|a| a.0.clone())
        .unwrap_or_default();
    let board = rt
        .store
        .get_mut::<SharedBoard>(root)
        .ok_or("shared board is empty in this session")?;
    let post = board
        .posts
        .get_mut(post_id.trim())
        .ok_or_else(|| format!("board post {post_id} not found"))?;
    if caller_id != post.from_id {
        post.cited_by = post.cited_by.saturating_add(1);
        if !caller_id.is_empty() && !post.consumers.contains(&caller_id) {
            post.consumers.push(caller_id);
        }
    }
    Ok(post.clone())
}

pub fn create_temp_worktree(workspace: &Path, label: &str) -> Result<PathBuf, String> {
    let git_root = workspace
        .ancestors()
        .find(|p| p.join(".git").exists())
        .ok_or("workspace is not a git repository; cannot create worktree")?;
    let safe: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .take(24)
        .collect();
    let wt_root = git_root.join(".ziagent/worktrees");
    std::fs::create_dir_all(&wt_root).map_err(|e| format!("failed to create worktree dir: {e}"))?;
    let wt_dir = wt_root.join(format!("{safe}-{}", ziagent_core::now_ms()));
    let output = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .args(["worktree", "add", "--detach"])
        .arg(&wt_dir)
        .output()
        .map_err(|e| format!("failed to run git worktree: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git worktree failed: {}", err.trim()));
    }
    Ok(wt_dir)
}

/// 若临时 worktree 没有未提交改动则自动清理；有改动则保留并在返回值标注路径防丢失。
pub fn cleanup_worktree_if_clean(workspace: &Path, wt_dir: &Path) -> Option<String> {
    if !wt_dir.exists() {
        return None;
    }
    let status = Command::new("git")
        .arg("-C")
        .arg(wt_dir)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    let dirty = !String::from_utf8_lossy(&status.stdout).trim().is_empty();
    if dirty {
        return Some(format!(
            "worktree kept due to uncommitted changes: {}",
            wt_dir.display()
        ));
    }
    let git_root = Command::new("git")
        .arg("-C")
        .arg(wt_dir)
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let raw = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            if raw.is_empty() {
                return None;
            }
            let p = Path::new(&raw);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                wt_dir.join(p)
            };
            abs.canonicalize()
                .ok()
                .and_then(|c| c.parent().map(Path::to_path_buf))
        })
        .or_else(|| {
            wt_dir
                .ancestors()
                .find(|p| p.join(".git").exists() && !p.join(".git").is_file())
                .map(Path::to_path_buf)
        })
        .or_else(|| {
            workspace
                .ancestors()
                .find(|p| p.join(".git").exists())
                .map(Path::to_path_buf)
        });
    if let Some(git_root) = git_root {
        let _ = Command::new("git")
            .arg("-C")
            .arg(git_root)
            .args(["worktree", "remove", "--force"])
            .arg(wt_dir)
            .output();
    }
    None
}
