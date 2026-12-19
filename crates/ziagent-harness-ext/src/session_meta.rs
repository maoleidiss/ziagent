//! 离线会话元数据探测（标题 / 最后真实请求时间 / session_id）与 `meta.json` 侧车索引。
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedSessionMeta {
    pub has_user: bool,
    pub title: String,
    pub updated_ms: u64,
    pub session_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct MetaSidecar {
    sig: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default)]
    request_ms: Option<u64>,
}

pub fn saved_session_modified(path: &Path) -> std::io::Result<Option<std::time::SystemTime>> {
    ziagent_memory::DirStore::session_modified(path)
}

fn clip_title(raw: &str) -> String {
    let trimmed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return String::new();
    }
    let mut clipped: String = trimmed.chars().take(32).collect();
    if trimmed.chars().count() > 32 {
        clipped.push('…');
    }
    clipped
}

fn collect_logs_sig(logs_dir: &Path) -> (String, Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return (String::new(), Vec::new());
    };
    let mut items: Vec<(String, u64, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        let meta = entry.metadata().ok();
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        items.push((name, len, mtime, p));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let mut sig = String::new();
    let mut agent_logs = Vec::with_capacity(items.len());
    for (name, len, mtime, p) in items {
        use std::fmt::Write as _;
        let _ = write!(sig, "{name}:{len}:{mtime}|");
        if name != "session.jsonl" {
            agent_logs.push(p);
        }
    }
    (sig, agent_logs)
}

/// 轻量只读探测已保存会话的展示标题与最后真实请求时间（优先读 `meta.json` 侧车索引，失效时回退扫描日志并回写缓存）。
pub fn saved_session_meta(path: &Path) -> Option<SavedSessionMeta> {
    let modified = saved_session_modified(path).ok().flatten()?;
    let mod_ms = modified
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let logs_dir = path.join("logs");
    let (logs_sig, agent_logs) = collect_logs_sig(&logs_dir);
    let sidecar_path = path.join("meta.json");
    if !logs_sig.is_empty()
        && let Ok(bytes) = std::fs::read(&sidecar_path)
        && let Ok(cached) = serde_json::from_slice::<MetaSidecar>(&bytes)
        && cached.sig == logs_sig
        && let Some(req_ms) = cached.request_ms
    {
        return Some(SavedSessionMeta {
            has_user: !cached.title.is_empty(),
            title: cached.title,
            updated_ms: if req_ms > 0 { req_ms } else { mod_ms },
            session_id: cached.session_id,
        });
    }

    let mut buf = Vec::with_capacity(8192);
    let mut run_title = String::new();
    let mut session_id: Option<String> = None;
    let mut last_request_ms: u64 = 0;
    let mut header_ms: u64 = 0;
    // 有界探测（杜绝整份日志全量扫）：头部 1MiB 取身份/标题/头时间，尾部 2MiB
    // 只取最后真实请求时间（日志按时间追加，尾部第一条 run.started 即最新）。
    // 小文件两段重叠、按 max 合并，结果与过去全量扫一致。
    const HEAD_CAP: u64 = 1024 * 1024;
    const TAIL_CAP: u64 = 2 * 1024 * 1024;
    let session_log_path = logs_dir.join("session.jsonl");
    if let Ok(file) = File::open(&session_log_path) {
        let mut reader = BufReader::with_capacity(64 * 1024, file.take(HEAD_CAP));
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
                break;
            }
            let Ok(line) = std::str::from_utf8(&buf) else {
                continue;
            };
            if header_ms == 0
                && line.contains("\"header\"")
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && val["type"].as_str() == Some("header")
                && let Some(t) = val["t"].as_u64()
            {
                header_ms = t;
            } else if session_id.is_none()
                && (line.contains("\"ziagent.session_identity\"")
                    || line.contains("SessionIdentity"))
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && matches!(
                    val["key"].as_str(),
                    Some("ziagent.session_identity" | "ziagent_runtime::session_log::SessionIdentity")
                )
                && let Some(id) = val["value"]["id"].as_str().map(str::trim).filter(|s| !s.is_empty())
            {
                session_id = Some(id.to_owned());
            } else if line.contains("\"run.started\"")
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && val["event"]["kind"].as_str() == Some("run.started")
            {
                if let Some(ts) = val["event"]["timestamp_ms"]
                    .as_u64()
                    .or_else(|| val["t"].as_u64())
                {
                    last_request_ms = last_request_ms.max(ts);
                }
                if run_title.is_empty()
                    && let Some(t) = val["event"]["payload"]["title"].as_str()
                {
                    let c = clip_title(t);
                    if !c.is_empty() {
                        run_title = c;
                    }
                }
            }
        }
    }
    if let Ok(mut file) = File::open(&session_log_path)
        && let Ok(len) = file.metadata().map(|m| m.len())
        && len > HEAD_CAP
        && file.seek(SeekFrom::Start(len.saturating_sub(TAIL_CAP))).is_ok()
    {
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        // 丢弃seek落点处残缺的首行。
        buf.clear();
        let _ = reader.read_until(b'\n', &mut buf);
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
                break;
            }
            let Ok(line) = std::str::from_utf8(&buf) else {
                continue;
            };
            if line.contains("\"run.started\"")
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && val["event"]["kind"].as_str() == Some("run.started")
                && let Some(ts) = val["event"]["timestamp_ms"]
                    .as_u64()
                    .or_else(|| val["t"].as_u64())
            {
                last_request_ms = last_request_ms.max(ts);
            }
        }
    }

    let mut explicit_title = String::new();
    let mut first_user = String::new();
    let mut saw_user = false;
    for log_path in agent_logs {
        let Ok(file) = File::open(&log_path) else {
            continue;
        };
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
            continue;
        }
        let Ok(header) = serde_json::from_slice::<serde_json::Value>(&buf) else {
            continue;
        };
        if header.get("parent").is_some_and(|v| !v.is_null()) {
            continue;
        }
        if let Some(t) = header["t"].as_u64() {
            header_ms = header_ms.max(t);
        }
        // Manual renames may be far beyond the first 2048 records. Read the bounded tail last.
        let mut scanned_bytes = 0;
        for _ in 0..2048 {
            buf.clear();
            if scanned_bytes >= HEAD_CAP || reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
                break;
            }
            scanned_bytes += buf.len() as u64;
            let Ok(line) = std::str::from_utf8(&buf) else {
                continue;
            };
            if let Some(t) = explicit_session_title(line) {
                explicit_title = t;
            } else if line.contains("\"ziagent.run\"")
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && val["type"].as_str() == Some("state")
                && val["key"].as_str() == Some("ziagent.run")
            {
                if let Some(ts) = val["value"]["started_ms"]
                    .as_u64()
                    .or_else(|| val["t"].as_u64())
                {
                    last_request_ms = last_request_ms.max(ts);
                }
                if run_title.is_empty()
                    && let Some(t) = val["value"]["title"].as_str()
                {
                    let c = clip_title(t);
                    if !c.is_empty() {
                        run_title = c;
                    }
                }
            } else if line.contains("\"push\"")
                && line.contains("\"user\"")
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(line)
                && let Some(entries) = val["entries"].as_array()
            {
                let line_t = val["t"].as_u64().unwrap_or(0);
                for entry in entries {
                    let author_kind = entry["author"]["kind"].as_str();
                    let is_human_user = matches!(author_kind, None | Some("user"));
                    if is_human_user
                        && entry["message"]["role"].as_str() == Some("user")
                        && let Some(parts) = entry["message"]["content"].as_array()
                    {
                        let mut saw_human_part = false;
                        for part in parts {
                            let ptype = part["type"].as_str();
                            if ptype == Some("text")
                                && let Some(txt) = part["text"].as_str()
                            {
                                let trimmed = txt.trim_start();
                                if txt.trim() == ziagent_core::conversation::STOPPED
                                    || trimmed.starts_with("<agent_msg ")
                                    || trimmed.starts_with("<peer_msg ")
                                    || trimmed.starts_with("子任务 Handoff：")
                                {
                                    continue;
                                }
                                saw_human_part = true;
                                if first_user.is_empty()
                                    && run_title.is_empty()
                                    && !ziagent_core::conversation::is_attachment_text(txt)
                                {
                                    let c = clip_title(txt);
                                    if !c.is_empty() {
                                        first_user = c;
                                    }
                                }
                            } else if ptype.is_some() && ptype != Some("tool_result") {
                                saw_human_part = true;
                            }
                        }
                        if saw_human_part {
                            saw_user = true;
                            let ts = entry["made"].as_u64().unwrap_or(line_t);
                            last_request_ms = last_request_ms.max(ts);
                        }
                    }
                }
            }
        }
        let pos = reader.stream_position().unwrap_or(0);
        let end = reader.get_ref().metadata().map(|m| m.len()).unwrap_or(0);
        if pos < end && reader.seek(SeekFrom::Start(pos.max(end.saturating_sub(TAIL_CAP)))).is_ok() {
            while { buf.clear(); reader.read_until(b'\n', &mut buf).unwrap_or(0) > 0 } {
                if let Ok(line) = std::str::from_utf8(&buf) && let Some(t) = explicit_session_title(line) {
                    explicit_title = t;
                }
            }
        }
    }

    let title = if !explicit_title.is_empty() {
        explicit_title
    } else if !run_title.is_empty() {
        run_title
    } else {
        first_user
    };
    let effective_req_ms = if last_request_ms > 0 {
        last_request_ms
    } else {
        header_ms
    };
    let updated_ms = if effective_req_ms > 0 {
        effective_req_ms
    } else {
        mod_ms
    };
    if !logs_sig.is_empty()
        && let Ok(bytes) = serde_json::to_vec(&MetaSidecar {
            sig: logs_sig,
            title: title.clone(),
            session_id: session_id.clone(),
            request_ms: Some(effective_req_ms),
        })
    {
        let _ = std::fs::write(&sidecar_path, bytes);
    }

    Some(SavedSessionMeta {
        has_user: saw_user || !title.is_empty(),
        title,
        updated_ms,
        session_id,
    })
}

fn explicit_session_title(line: &str) -> Option<String> {
    if !line.contains("SessionTitle") { return None; }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v["type"] != "state" || !v["key"].as_str()?.ends_with("::SessionTitle") { return None; }
    let title = v["value"].as_str()?.trim();
    (!title.is_empty()).then(|| title.chars().take(64).collect())
}

pub fn workspace_session_titles(workspace: &Path, exclude_dir: Option<&Path>) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(workspace.join(".ziagent").join("sessions")) else { return Vec::new(); };
    let excl = exclude_dir.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() { continue; }
        if excl.as_ref().is_some_and(|ex| std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone()) == *ex) { continue; }
        if let Some(meta) = saved_session_meta(&dir) {
            let t = meta.title.trim();
            if !t.is_empty() { out.push(t.to_owned()); }
        }
    }
    out
}

pub fn scan_session_total_tokens(session_dir: &Path) -> u64 {
    let Ok(file) = File::open(session_dir.join("logs").join("session.jsonl")) else { return 0; };
    let finder = memchr::memmem::Finder::new(b"\"operation.settled\"");
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut line = Vec::with_capacity(4096);
    let mut sum = 0u64;
    while let Ok(n) = reader.read_until(b'\n', &mut line) {
        if n == 0 { break; }
        if finder.find(&line).is_some()
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&line)
            && val["type"].as_str() == Some("event")
            && val["event"]["kind"].as_str() == Some("operation.settled")
            && val["event"]["payload"]["family"].as_str() == Some("completion")
        {
            let u = &val["event"]["payload"]["usage"];
            let tok = u["total_tokens"].as_u64().unwrap_or_else(|| u["input_tokens"].as_u64().unwrap_or(0).saturating_add(u["output_tokens"].as_u64().unwrap_or(0)));
            sum = sum.saturating_add(tok);
        }
        line.clear();
    }
    sum
}

#[cfg(test)]
mod bounded_probe_tests {
    use super::*;

    fn fixture_dir(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "ziagent-session-meta-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(root.join("logs")).expect("fixture logs dir");
        root
    }

    /// 大日志：标题/身份在头部、最后活动在 1MiB 之外——有界探测须同时命中头部标题
    /// 与尾部最新时间，且结果与全量扫一致。
    #[test]
    fn bounded_probe_reads_head_title_and_tail_latest() {
        let dir = fixture_dir("bounded");
        let mut content = String::new();
        content.push_str("{\"type\":\"header\",\"t\":100}\n");
        content.push_str(
            "{\"type\":\"state\",\"key\":\"ziagent.session_identity\",\"value\":{\"id\":\"sid-bounded-1\"}}\n",
        );
        content.push_str(
            "{\"type\":\"event\",\"event\":{\"kind\":\"run.started\",\"timestamp_ms\":1000,\"payload\":{\"title\":\"早期标题\"}}}\n",
        );
        // 填充超过头部上限（1MiB），再在尾部放最新活动。
        let filler = format!("{}\n", "x".repeat(600));
        for _ in 0..2600 {
            content.push_str(&filler);
        }
        content.push_str(
            "{\"type\":\"event\",\"event\":{\"kind\":\"run.started\",\"timestamp_ms\":9999,\"payload\":{}}}\n",
        );
        std::fs::write(dir.join("logs").join("session.jsonl"), content)
            .expect("write fixture log");
        let meta = saved_session_meta(&dir).expect("meta");
        assert_eq!(meta.session_id.as_deref(), Some("sid-bounded-1"));
        assert_eq!(meta.title, "早期标题");
        assert_eq!(meta.updated_ms, 9999);
        // 第二次调用应命中刚回写的侧车且结果不变。
        let meta2 = saved_session_meta(&dir).expect("meta2");
        assert_eq!(meta2, meta);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
