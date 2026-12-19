//! AutoDream 三重门禁后台空闲记忆整合（Time Gate + Session Gate + File Lock Gate）。
//! 受 Claude Code AutoDream 启发的轻量跨会话记忆梳理器：
//! 1. Time Gate：距离上次整合至少经过 `min_interval_ms`（默认 24 小时，可用 `ZIAGENT_AUTODREAM_INTERVAL_MS` 覆盖）；
//! 2. Session Gate：自上次整合后至少积累 `min_sessions`（默认 5 个）非空会话目录变更；
//! 3. Lock Gate：通过 `<workspace>/.ziagent/dream.lock` 原子文件锁互斥（含 >30m 陈旧锁清理），防止多会话并发写穿。
//!
//! 整合行为遵循 ZiAgent 红线：零额外模型计费风暴、幂等写入 `<workspace>/.ziagent/memory/autodream_digest.json`
//! 与 `<workspace>/.ziagent/dream_state.json`，绝不擅自改写用户项目说明文件或注入主提示词前缀。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_DREAM_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
pub const DEFAULT_MIN_SESSIONS: usize = 5;
const STALE_LOCK_MS: u64 = 30 * 60 * 1000;

#[derive(Clone, Debug)]
pub struct AutoDreamPolicy {
    pub min_interval_ms: u64,
    pub min_sessions: usize,
}

impl Default for AutoDreamPolicy {
    fn default() -> Self {
        let min_interval_ms = std::env::var("ZIAGENT_AUTODREAM_INTERVAL_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_DREAM_INTERVAL_MS);
        let min_sessions = std::env::var("ZIAGENT_AUTODREAM_MIN_SESSIONS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MIN_SESSIONS);
        Self {
            min_interval_ms,
            min_sessions,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamState {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub last_consolidated_ms: u64,
    #[serde(default)]
    pub last_session_count: usize,
    #[serde(default)]
    pub seen_session_ids: BTreeSet<String>,
    #[serde(default)]
    pub total_runs: u64,
    #[serde(default)]
    pub last_digest_items: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamGateSkipReason {
    TimeGate { elapsed_ms: u64, required_ms: u64 },
    SessionGate { new_sessions: usize, required: usize },
    LockHeld,
    Failed { stage: String, kind: String },
}

// 解析错误可能含有台账原文；只向调用方和守护日志暴露阶段与错误类型。
fn failed(stage: &str, error: io::Error) -> DreamGateSkipReason {
    DreamGateSkipReason::Failed {
        stage: stage.to_owned(),
        kind: format!("{:?}", error.kind()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoDreamOutcome {
    pub ran: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<DreamGateSkipReason>,
    pub new_sessions_merged: usize,
    pub project_records_scanned: usize,
    pub experience_patterns_found: usize,
    pub consolidated_at_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn state_path(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent").join("dream_state.json")
}

fn lock_path(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent").join("dream.lock")
}

fn digest_path(workspace: &Path) -> PathBuf {
    workspace
        .join(".ziagent")
        .join("memory")
        .join("autodream_digest.json")
}

fn load_state(workspace: &Path) -> io::Result<DreamState> {
    match std::fs::read(state_path(workspace)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DreamState {
            schema_version: 1,
            ..Default::default()
        }),
        Err(e) => Err(e),
    }
}

// 仅在持锁时调用。同目录替换，旧的临时文件视为中断残留，不跟随其链接写入。
fn publish_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::remove_file(&tmp)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e);
    }
    let mut file = std::fs::File::create_new(&tmp)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

struct DreamFileLock(PathBuf);

impl Drop for DreamFileLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn try_acquire_lock(workspace: &Path, now: u64) -> Option<DreamFileLock> {
    let path = lock_path(workspace);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    for attempt in 0..2 {
        match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{{\"pid\":{},\"ts\":{now}}}", std::process::id());
                return Some(DreamFileLock(path));
            }
            Err(_) if attempt == 0 => {
                // 检查是否为超过 30 分钟的陈旧遗留锁
                let stale = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|mt| mt.duration_since(UNIX_EPOCH).ok())
                    .is_some_and(|d| now.saturating_sub(d.as_millis() as u64) > STALE_LOCK_MS);
                if stale {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

fn collect_session_ids(workspace: &Path) -> io::Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    let sessions_dir = workspace.join(".ziagent").join("sessions");
    let entries = match std::fs::read_dir(sessions_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ids),
        Err(e) => return Err(e),
    };
    for ent in entries {
        let path = ent?.path();
        let log = path.join("logs").join("session.jsonl");
        let meta = match log.metadata() {
            Ok(meta) => meta,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                continue;
            }
            Err(e) => return Err(e),
        };
        if meta.is_file()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            ids.insert(name.to_owned());
        }
    }
    Ok(ids)
}

fn scan_experience_patterns(workspace: &Path) -> io::Result<Vec<Value>> {
    // 仅信任 record_experience 的台账；旧扫描位置没有生产写方，不合并来源不明的副本。
    let entries = ziagent_harness::evolution::read_experiences_checked(workspace)?;
    let mut out = Vec::new();
    let mut seen_keys = BTreeSet::new();
    // 窗口先于去重，保留各模式最后追加的一条，不按可能回拨的时间戳排序。
    for entry in entries.iter().rev().take(200) {
        if seen_keys.insert(&entry.pattern_key) {
            let value = serde_json::to_value(entry)?;
            let (safe, _) = ziagent_harness::user_hooks::redact_sensitive_json(&value);
            out.push(safe);
        }
    }
    Ok(out)
}

/// 在严格三重门禁（时间 + 增量会话量 + 原子文件锁）保护下运行一次工作区 AutoDream 记忆整合。
pub fn check_and_run_autodream(workspace: &Path, policy: &AutoDreamPolicy) -> AutoDreamOutcome {
    let outcome = check_and_run_autodream_at(workspace, policy, now_ms());
    if let Some(DreamGateSkipReason::Failed { stage, kind }) = &outcome.skipped {
        crate::daemon_log::write("WARN", &format!("AutoDream {stage} failed: {kind}"));
    }
    outcome
}

pub fn check_and_run_autodream_at(
    workspace: &Path,
    policy: &AutoDreamPolicy,
    now: u64,
) -> AutoDreamOutcome {
    // 预检避免每次空闲轮询都写锁；只在锁内使用最终状态。
    let result = check_gates(workspace, policy, now)
        .and_then(|_| consolidate_after_preflight(workspace, policy, now));
    result.unwrap_or_else(|reason| AutoDreamOutcome {
        ran: false,
        skipped: Some(reason),
        new_sessions_merged: 0,
        project_records_scanned: 0,
        experience_patterns_found: 0,
        consolidated_at_ms: now,
    })
}

fn check_gates(
    workspace: &Path,
    policy: &AutoDreamPolicy,
    now: u64,
) -> Result<(DreamState, BTreeSet<String>, Vec<String>), DreamGateSkipReason> {
    let state = load_state(workspace).map_err(|e| failed("read_state", e))?;
    let elapsed = now.saturating_sub(state.last_consolidated_ms);
    if state.last_consolidated_ms > 0 && elapsed < policy.min_interval_ms {
        return Err(DreamGateSkipReason::TimeGate {
            elapsed_ms: elapsed,
            required_ms: policy.min_interval_ms,
        });
    }
    let all_sessions = collect_session_ids(workspace).map_err(|e| failed("read_sessions", e))?;
    let new_sessions: Vec<String> = all_sessions
        .difference(&state.seen_session_ids)
        .cloned()
        .collect();
    if new_sessions.len() < policy.min_sessions {
        return Err(DreamGateSkipReason::SessionGate {
            new_sessions: new_sessions.len(),
            required: policy.min_sessions,
        });
    }
    Ok((state, all_sessions, new_sessions))
}

fn consolidate_after_preflight(
    workspace: &Path,
    policy: &AutoDreamPolicy,
    now: u64,
) -> Result<AutoDreamOutcome, DreamGateSkipReason> {
    // 另一个进程可能在预检和获得锁之间提交，持锁后重新检查时间和会话门禁。
    let _lock = try_acquire_lock(workspace, now).ok_or(DreamGateSkipReason::LockHeld)?;
    let (state, all_sessions, new_sessions) = check_gates(workspace, policy, now)?;

    // 经验读取失败应在生成任何草案之前退出。
    let patterns = scan_experience_patterns(workspace).map_err(|e| failed("read_experiences", e))?;
    let now_secs = now / 1000;
    let active_records: Vec<Value> = ziagent_harness::list_active_project_memory(workspace, now_secs)
        .into_iter()
        .map(|mut item| {
            if let Some(val_str) = item.get("value").and_then(Value::as_str) {
                let (safe_val, _) = ziagent_harness::user_hooks::redact_sensitive_text(val_str);
                item["value"] = Value::String(safe_val);
            }
            item
        })
        .collect();

    // 聚类重复摩擦记录（同一 category:tool 出现 >=2 次且未被 tombstone），自动产出结构化进化草案形成 RSI 闭环
    let mut proposed_drafts: Vec<String> = Vec::new();
    let frictions = ziagent_harness::evolution::read_friction_records(workspace, 64);
    let mut friction_clusters: std::collections::BTreeMap<String, Vec<&ziagent_harness::evolution::FrictionRecord>> =
        std::collections::BTreeMap::new();
    for rec in &frictions {
        let tool_part = rec
            .tool_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("general");
        let cluster_key = format!("{}:{}", rec.category.trim().to_ascii_lowercase(), tool_part.to_ascii_lowercase());
        friction_clusters.entry(cluster_key).or_default().push(rec);
    }
    for (cluster_key, recs) in friction_clusters {
        if recs.len() < 2 {
            continue;
        }
        let slug: String = cluster_key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let draft_id = format!("autodream-{slug}");
        let pattern_key = format!("autodream:friction:{cluster_key}");
        if ziagent_harness::evolution::is_tombstoned(workspace, &draft_id, &pattern_key) {
            continue;
        }
        let bullets: String = recs
            .iter()
            .take(5)
            .map(|r| {
                let (safe_sum, _) = ziagent_harness::user_hooks::redact_sensitive_text(&r.summary);
                match r.repro_hint.as_deref().filter(|h| !h.trim().is_empty()) {
                    Some(h) => format!("- {safe_sum} (hint: `{}`)", h.chars().take(120).collect::<String>()),
                    None => format!("- {safe_sum}"),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!(
            "# AutoDream Friction Playbook ({cluster_key})\n\nObserved {} recurring friction reports:\n{bullets}\n\n## Guidance\n- Check for this known friction before repeating failed calls.\n- Prefer deterministic verification and concise diagnostics.\n",
            recs.len()
        );
        if let Ok((_, report)) = ziagent_harness::evolution::propose_typed_draft(
            workspace,
            &draft_id,
            ziagent_harness::evolution::EvolutionArtifactKind::HarnessAdapter,
            &format!("AutoDream playbook for recurring {cluster_key} friction"),
            &pattern_key,
            &body,
        ) && report.passed
        {
            proposed_drafts.push(draft_id);
        }
    }

    // 先发布完整摘要，再提交进度；中途失败允许下次覆盖相同路径重试。
    let digest = json!({
        "schema_version": 2,
        "consolidated_at_ms": now,
        "sessions_total": all_sessions.len(),
        "new_sessions_merged": new_sessions,
        "active_project_memory_count": active_records.len(),
        "active_project_memories": active_records,
        "experience_patterns": patterns,
        "proposed_drafts": proposed_drafts,
    });
    publish_json(&digest_path(workspace), &digest).map_err(|e| failed("publish_digest", e))?;

    let next_state = DreamState {
        schema_version: 1,
        last_consolidated_ms: now,
        last_session_count: all_sessions.len(),
        seen_session_ids: all_sessions,
        total_runs: state.total_runs.saturating_add(1),
        last_digest_items: active_records.len() + patterns.len(),
    };
    publish_json(&state_path(workspace), &next_state).map_err(|e| failed("publish_state", e))?;

    let outcome = AutoDreamOutcome {
        ran: true,
        skipped: None,
        new_sessions_merged: new_sessions.len(),
        project_records_scanned: active_records.len(),
        experience_patterns_found: patterns.len(),
        consolidated_at_ms: now,
    };

    ziagent_harness::user_hooks::fire_workspace_daemon_event(
        workspace,
        ziagent_harness::user_hooks::config::HookEventKind::AutoDreamConsolidated,
        json!({
            "outcome": outcome,
        }),
    );

    Ok(outcome)
}

#[cfg(test)]
#[path = "autodream_tests.rs"]
mod tests;
