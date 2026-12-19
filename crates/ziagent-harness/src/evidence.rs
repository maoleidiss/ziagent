//! 取回可追溯产物，按已声明条件验证实际执行证据。
use crate::{
    extensions::{RuntimePaths, TerminalService},
    native_tools::options,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{self, Read as _},
    path::Path,
};
use ziagent_core::{
    completion::AssistantContent,
    conversation::{AuthorKind, Change, Entry, EntryRef, MessageId},
    execution::ArtifactRef,
    message::{Message as ChatMessage, ToolResultContent, UserContent},
    tool::{
        ContentHash, ContextValue, Scope, ToolContext, ToolExecutionError, ToolOutput, ToolResult,
        Touches,
    },
};
use ziagent_runtime::{
    prelude::*,
    session_log::{SessionLog, SessionStore},
};

const MAX_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;
const HANDOFF_TEXT: &str = "子任务 Handoff：";

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ArtifactArgs {
    /// Action: read/list (default), or `recall` to search pre-compaction session history (modes: `summary` [default], `timeline`, or `raw`).
    #[serde(default)]
    action: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    /// Case-insensitive substring, bilingual BM25, or regex query when `action="recall"` (pass `"*"` with `mode="timeline"` to browse recent tool summaries).
    #[serde(default)]
    query: Option<String>,
    /// Recall mode when `action="recall"`: `"summary"` (default: per-tool-call micro-summaries + BM25 ranked, low token cost), `"timeline"` (reverse chronological tool summaries), or `"raw"` (full lossless log slices).
    #[serde(default)]
    mode: Option<String>,
    /// Treat `query` as a regular expression when `action="recall"` (GrepMem lossless log search).
    #[serde(default)]
    regex: Option<bool>,
    /// Number of surrounding context lines to include around regex recall hits (0-10, default 2).
    #[serde(default)]
    #[schemars(range(min = 0, max = 10))]
    context_lines: Option<usize>,
    /// Optional case-insensitive substring/regex line filter when reading a `ref` artifact.
    #[serde(default)]
    filter: Option<String>,
    cursor: Option<usize>,
    #[schemars(range(min = 1, max = 128000))]
    limit: Option<usize>,
    /// Recall only: search these session IDs instead of the current session (cross-session recall). Each match is tagged with `session_id`, and the searched IDs are returned as `sessions_searched`.
    #[serde(default)]
    session_ids: Option<Vec<String>>,
    /// Recall only: also search recent sessions under the sessions root (most recent first, capped at 32) instead of only the current session.
    #[serde(default)]
    all_sessions: Option<bool>,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct VerifyArgs {
    #[schemars(length(min = 1, max = 16))]
    checks: Vec<RawCheck>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum CheckKind {
    JobExit,
    FileHash,
}

impl CheckKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::JobExit => "job_exit",
            Self::FileHash => "file_hash",
        }
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    kind: CheckKind,
    #[serde(default)]
    job_id: Option<String>,
    #[serde(default)]
    expected_code: Option<i64>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    expected_hash: Option<String>,
    #[serde(default)]
    evidence_ref: Option<String>,
}

enum Check {
    JobExit {
        job_id: String,
        expected_code: i64,
    },
    FileHash {
        path: String,
        expected_hash: Option<String>,
        evidence_ref: Option<String>,
    },
}

impl TryFrom<RawCheck> for Check {
    type Error = String;

    fn try_from(raw: RawCheck) -> Result<Self, Self::Error> {
        match raw.kind {
            CheckKind::JobExit => Ok(Self::JobExit {
                job_id: raw
                    .job_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("job_exit requires non-empty job_id")?,
                expected_code: raw
                    .expected_code
                    .ok_or("job_exit requires integer expected_code")?,
            }),
            CheckKind::FileHash => Ok(Self::FileHash {
                path: raw
                    .path
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("file_hash requires non-empty path")?,
                expected_hash: raw
                    .expected_hash
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty()),
                evidence_ref: raw.evidence_ref,
            }),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ArtifactSource {
    pub reference: ArtifactRef,
    pub agent_id: String,
    pub source: String,
}

#[derive(Deserialize, Serialize)]
struct Verification {
    evidence_ref: String,
    passed_files: Vec<(std::path::PathBuf, ContentHash)>,
}
impl ContextValue for Verification {
    const KEY: &'static str = "ziagent.verification";
}

pub(crate) fn install(rt: &mut Runtime) {
    let verify_options = ToolOptions {
        footprint_fn: Some(|args| {
            let has_checks = args["checks"]
                .as_array()
                .is_some_and(|checks| !checks.is_empty());
            Touches::Reads(if has_checks {
                Scope::Anything
            } else {
                Scope::Paths(vec![])
            })
        }),
        ..options("verify", Touches::Reads(Scope::Anything))
    };
    rt.tools.register_stateful(
        "artifact",
        "Fetch an authorized tool artifact or handoff report by `blob:` ref (omit `ref` to list 16 recent refs under `artifacts`), or set `action=\"recall\"` with `query` to search pre-compaction session history (default `mode=\"summary\"` returns compact per-tool-call summaries + BM25 ranking + artifact refs; `mode=\"timeline\"` browses recent tool summaries; `mode=\"raw\"` or `regex=true` searches lossless raw logs). Supports `filter`, `cursor`, and `limit` (up to 128000); for large JSON blobs prefer filtering in `ptc` via `tools.readArtifact(ref)`. `ctx_lines` only applies in `raw`/regex recall; it has no effect in `summary` mode, whose default page is the top 3 matches (pass `limit`/`cursor` to page further). Use `read` for workspace files.",
        ToolOptions {
            inline_threshold: Some(128 * 1024),
            ..options("artifact", Touches::Reads(Scope::Paths(vec![])))
        },
        |rt, call_ctx, args: ArtifactArgs| {
            let result = artifact(rt, &call_ctx, &args).unwrap_or_else(ToolResult::failed);
            Ok(StatefulReply::Immediate(result))
        },
    );
    rt.tools.register_stateful(
        "verify",
        "Verify job exit codes (`job_exit`: job_id + expected_code) or file SHA-256 (`file_hash`: path + optional expected_hash, 8-64 hex prefix or full digest). Omit `expected_hash` to compute & return `observed_hash`. Returns per-check pass/observed/fail/stale/invalid/unavailable.",
        verify_options,
        |rt, call_ctx, args: VerifyArgs| match verify(rt, &call_ctx, &args) {
            Ok((val, facts)) => Ok(StatefulReply::ImmediateWithFacts(
                ToolResult::success(ToolOutput::json(val)),
                facts,
            )),
            Err(e) => Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::other(e),
            ))),
        },
    );
}

pub(crate) fn artifact_sources<'a>(
    entries: impl Iterator<Item = EntryRef<'a>>,
    agent_id: &str,
) -> impl Iterator<Item = ArtifactSource> {
    entries.flat_map(move |entry| {
        entry.facts.iter().filter_map(move |(call, facts)| {
            Some(ArtifactSource {
                reference: facts.get::<ArtifactRef>().ok()??,
                agent_id: agent_id.to_owned(),
                source: format!("tool_call:{}", call.wire()),
            })
        })
    })
}

fn extract_xml_attr<'a>(head_line: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=\"");
    let start = head_line.find(&prefix)? + prefix.len();
    let end = head_line[start..].find('"')? + start;
    Some(&head_line[start..end])
}

pub(crate) fn handoff_sources(entry: EntryRef<'_>) -> Option<Vec<ArtifactSource>> {
    let author = entry.author?;
    let request = author.request.as_ref()?.0.as_str();
    let sender = author.from.as_deref()?;
    let is_single = request.starts_with("ziagent.handoff:");
    let is_batch = request.starts_with("ziagent.handoff.batch:");
    if author.kind != AuthorKind::Agent || (!is_single && !is_batch) {
        return None;
    }
    let ChatMessage::User { content } = entry.message else {
        return None;
    };
    let header = author.header();
    let body_text = content.iter().find_map(|part| match part {
        UserContent::Text(text) => {
            let body = text
                .text
                .split_once('\n')
                .filter(|(line, _)| Some(*line) == header.as_deref())
                .map_or(text.text.as_str(), |(_, body)| body);
            Some(body)
        }
        _ => None,
    })?;
    if is_single && let Some(json_str) = body_text.strip_prefix(HANDOFF_TEXT) {
        let mut payload: Value = serde_json::from_str(json_str).ok()?;
        if payload["delivery_id"] != request || payload["agent_id"] != sender {
            return None;
        }
        let list: Vec<ArtifactSource> = serde_json::from_value(payload["artifacts"].take()).ok()?;
        return Some(
            list.into_iter()
                .filter(|item| item.agent_id == sender)
                .collect(),
        );
    }
    if body_text.starts_with("<agent_msg ") {
        let mut out = Vec::new();
        let mut cursor = body_text;
        while let Some(msg_start) = cursor.find("<agent_msg ") {
            let rest = &cursor[msg_start..];
            let block_end = rest
                .find("</agent_msg>")
                .map(|i| i + "</agent_msg>".len())
                .unwrap_or(rest.len());
            let block = &rest[..block_end];
            cursor = &rest[block_end..];
            let Some(head_line) = block.lines().next() else {
                continue;
            };
            let Some(msg_sender) = extract_xml_attr(head_line, "from") else {
                continue;
            };
            let Some(msg_delivery_id) = extract_xml_attr(head_line, "delivery_id") else {
                continue;
            };
            if is_single && (msg_sender != sender || msg_delivery_id != request) {
                return None;
            }
            if !msg_delivery_id.starts_with("ziagent.handoff:") {
                continue;
            }
            if let Some(a_start) = block.find("<artifacts>") {
                let after = &block[a_start + "<artifacts>".len()..];
                if let Some(a_end) = after.find("</artifacts>")
                    && let Ok(list) = serde_json::from_str::<Vec<ArtifactSource>>(&after[..a_end])
                {
                    out.extend(list.into_iter().filter(|item| item.agent_id == msg_sender));
                }
            }
        }
        return (!out.is_empty()).then_some(out);
    }
    None
}

fn recall_snippet(text: &str, needle: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_owned();
    }
    let lower_chars: Vec<char> = chars.iter().flat_map(|c| c.to_lowercase()).collect();
    let needle_chars: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    let hit_pos = if needle_chars.is_empty() {
        0
    } else {
        lower_chars
            .windows(needle_chars.len())
            .position(|w| w == needle_chars.as_slice())
            .unwrap_or(0)
    };
    let half = max_chars / 2;
    let start = hit_pos.saturating_sub(half).min(chars.len().saturating_sub(max_chars));
    let end = (start + max_chars).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(chars[start..end].iter());
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn recall_regex_snippet(text: &str, match_byte: usize, ctx_lines: usize, max_chars: usize) -> String {
    let mut line_spans: Vec<(usize, &str)> = Vec::new();
    let mut cursor = 0usize;
    for chunk in text.split_inclusive('\n') {
        let stripped = chunk.trim_end_matches(['\r', '\n']);
        line_spans.push((cursor, stripped));
        cursor += chunk.len();
    }
    if line_spans.is_empty() && !text.is_empty() {
        line_spans.push((0, text));
    }
    if line_spans.is_empty() {
        return String::new();
    }
    let clamped_match = match_byte.min(text.len());
    let mut line_idx = line_spans.len() - 1;
    for (idx, (start_b, _)) in line_spans.iter().enumerate() {
        let next_start = line_spans
            .get(idx + 1)
            .map(|(b, _)| *b)
            .unwrap_or(text.len() + 1);
        if clamped_match >= *start_b && clamped_match < next_start {
            line_idx = idx;
            break;
        }
    }
    let start = line_idx.saturating_sub(ctx_lines);
    let end = (line_idx + ctx_lines + 1).min(line_spans.len());
    let mut out = String::new();
    if start > 0 {
        out.push_str("…\n");
    }
    let mut hit_char_pos = 0usize;
    for (i, (line_start_b, line)) in line_spans[start..end].iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if start + i == line_idx {
            let rel_bytes = clamped_match.saturating_sub(*line_start_b).min(line.len());
            let mut safe_rel = rel_bytes;
            while safe_rel > 0 && !line.is_char_boundary(safe_rel) {
                safe_rel -= 1;
            }
            hit_char_pos = out.chars().count() + line[..safe_rel].chars().count();
        }
        out.push_str(line);
    }
    if end < line_spans.len() {
        out.push_str("\n…");
    }
    let total_chars: Vec<char> = out.chars().collect();
    if total_chars.len() > max_chars {
        // Center the window around the actual regex match so huge preceding JSON lines never truncate away the hit.
        let half = max_chars / 2;
        let win_start = hit_char_pos
            .saturating_sub(half)
            .min(total_chars.len().saturating_sub(max_chars));
        let win_end = (win_start + max_chars).min(total_chars.len());
        let mut sliced = String::new();
        if win_start > 0 {
            sliced.push('…');
        }
        sliced.extend(total_chars[win_start..win_end].iter());
        if win_end < total_chars.len() {
            sliced.push('…');
        }
        sliced
    } else {
        out
    }
}

fn entry_recall_parts(
    entry: &Entry,
    call_map: &std::collections::HashMap<ziagent_core::message::CallId, ziagent_core::message::ToolCall>,
) -> Option<(String, Vec<String>, String)> {
    match entry.message.as_ref() {
        ChatMessage::System { .. } => None,
        ChatMessage::User { content } => {
            let mut has_result = false;
            let mut text_parts = Vec::new();
            let mut tool_summaries = Vec::new();
            let mut skipped_all_results = true;
            for item in content {
                match item {
                    UserContent::Text(t) if !t.text.trim().is_empty() => {
                        skipped_all_results = false;
                        text_parts.push(t.text.clone());
                    }
                    UserContent::ToolResult(r) => {
                        has_result = true;
                        let paired = call_map.get(&r.call);
                        if paired.is_some_and(ziagent_memory::is_recall_self_call) {
                            continue;
                        }
                        skipped_all_results = false;
                        tool_summaries.push(ziagent_memory::summarize_tool_call(paired, r));
                        let body = r
                            .content
                            .iter()
                            .map(|c| c.to_text("[media]"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        text_parts.push(format!("{}: {body}", r.name.as_str()));
                    }
                    _ => {}
                }
            }
            if has_result && skipped_all_results {
                return None;
            }
            let raw = text_parts.join("\n");
            if raw.trim().is_empty() && tool_summaries.is_empty() {
                return None;
            }
            Some((
                if has_result { "tool_result" } else { "user" }.into(),
                tool_summaries,
                raw,
            ))
        }
        ChatMessage::Assistant(a) => {
            let mut text_parts = Vec::new();
            for item in &a.content {
                match item {
                    AssistantContent::Text(t) if !t.text.trim().is_empty() => {
                        text_parts.push(t.text.clone());
                    }
                    AssistantContent::ToolCall(tc) => {
                        if ziagent_memory::is_recall_self_call(tc) {
                            continue;
                        }
                        text_parts.push(format!(
                            "call:{}({})",
                            tc.function.name.as_str(),
                            tc.function.arguments_value()
                        ));
                    }
                    _ => {}
                }
            }
            let raw = text_parts.join("\n");
            if raw.trim().is_empty() {
                return None;
            }
            Some(("assistant".into(), Vec::new(), raw))
        }
    }
}

pub(crate) fn recall_session_for_memory(
    rt: &Runtime,
    event: &StatefulCall,
    query: &str,
    limit: usize,
) -> Result<Value, String> {
    let conversation = rt
        .store
        .get::<Conversation>(event.agent)
        .ok_or_else(|| "missing conversation".to_owned())?;
    let q = query.trim();
    let args = ArtifactArgs {
        action: Some("recall".into()),
        reference: None,
        query: Some(if q.is_empty() { "*".into() } else { q.to_owned() }),
        mode: Some(if q.is_empty() { "timeline".into() } else { "summary".into() }),
        regex: Some(false),
        context_lines: None,
        filter: None,
        cursor: None,
        limit: Some((limit * 2048).clamp(2048, 32768)),
        session_ids: None,
        all_sessions: None,
    };
    let result = recall_session_log(rt, event, conversation, &args).map_err(|e| e.to_string())?;
    if let Some(value) = result.output().as_json() {
        return Ok(value.clone());
    }
    let text = result.output().as_text().unwrap_or("");
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text })))
}

/// List recent session IDs under the sessions root (most recently modified first).
fn recent_session_logs(rt: &Runtime, cap: usize) -> Vec<String> {
    let Some(paths) = rt.store.get_resource::<crate::extensions::RuntimePaths>() else {
        return Vec::new();
    };
    let Some(root) = paths.session_dir.parent() else {
        return Vec::new();
    };
    let mut dirs: Vec<(std::time::SystemTime, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    let mtime = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    dirs.push((mtime, name.to_owned()));
                }
            }
        }
    }
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    dirs.into_iter().take(cap).map(|(_, n)| n).collect()
}

fn recall_session_log(
    rt: &Runtime,
    event: &StatefulCall,
    conversation: &Conversation,
    args: &ArtifactArgs,
) -> Result<ToolResult, ToolExecutionError> {
    let mode = args
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| {
            if args.regex == Some(true) {
                "raw".into()
            } else {
                "summary".into()
            }
        });
    if !matches!(mode.as_str(), "summary" | "raw" | "timeline") {
        return Err(ToolExecutionError::invalid_args(
            "recall mode must be \"summary\", \"timeline\", or \"raw\"",
        ));
    }
    let query_opt = args
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let query = match (mode.as_str(), query_opt) {
        ("timeline", Some(q)) => q,
        ("timeline", None) => "*",
        (_, Some(q)) => q,
        (_, None) => {
            return Err(ToolExecutionError::invalid_args(
                "recall requires a non-empty query (or set mode=\"timeline\")",
            ));
        }
    };
    if let Some(log) = rt.store.get_resource::<SessionLog>() {
        let _ = log.flush();
    }
    let store = rt.store.resource::<SessionStore>();
    // Cross-session recall: default stays current-session only; explicit
    // session_ids / all_sessions widen the search and tag each match.
    let cross_session = args.session_ids.as_ref().is_some_and(|v| !v.is_empty())
        || args.all_sessions == Some(true);
    let target_logs: Vec<String> = if let Some(ids) =
        args.session_ids.as_ref().filter(|v| !v.is_empty())
    {
        let cleaned: Vec<String> = ids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned
            .iter()
            .any(|s| s.contains('/') || s.contains('\\') || s.contains(".."))
        {
            return Err(ToolExecutionError::invalid_args(format!(
                "invalid session_ids {cleaned:?}: give plain session IDs without path separators"
            )));
        }
        cleaned
    } else if args.all_sessions == Some(true) {
        recent_session_logs(rt, 32)
    } else {
        vec![event.agent_id.0.clone()]
    };
    if cross_session && target_logs.is_empty() {
        return Err(ToolExecutionError::invalid_args(
            "no sessions found to search: give session_ids or check the sessions root",
        ));
    }
    let mut raw_entries: Vec<(Entry, String)> = Vec::new();
    let mut seen_ids: BTreeSet<(String, MessageId)> = BTreeSet::new();
    for log_id in &target_logs {
      if let Ok(records) = ziagent_memory::history(store.0.as_ref(), log_id) {
        for (_, rec) in records {
            if let ziagent_memory::LogRecord::Change(recorded) = rec {
                match recorded.change {
                    Change::Push { entries } => {
                        for entry in entries {
                            if entry.id.is_none_or(|id| seen_ids.insert((log_id.clone(), id))) {
                                raw_entries.push((entry, log_id.clone()));
                            }
                        }
                    }
                    Change::Reset { state } if raw_entries.is_empty() => {
                        for entry in state.entries() {
                            if seen_ids.insert((log_id.clone(), entry.id)) {
                                raw_entries.push((Entry {
                                    message: std::sync::Arc::new(entry.message.clone()),
                                    author: entry.author.cloned(),
                                    id: Some(entry.id),
                                    made: Some(entry.made),
                                    facts: entry.facts.clone(),
                                }, log_id.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    }
    let include_current = target_logs.iter().any(|t| t == &event.agent_id.0);
    for entry in conversation.entries() {
        if include_current && seen_ids.insert((event.agent_id.0.clone(), entry.id)) {
            raw_entries.push((Entry {
                message: std::sync::Arc::new(entry.message.clone()),
                author: entry.author.cloned(),
                id: Some(entry.id),
                made: Some(entry.made),
                facts: entry.facts.clone(),
            }, event.agent_id.0.clone()));
        }
    }

    // v16: 显式 session_ids 却读不到任何日志时明确报错并列出 id，禁止以空匹配冒充成功
    // (曾出现拿当前会话工件清单冒充跨会话结果的误读)。
    if args.session_ids.as_ref().is_some_and(|v| !v.is_empty()) && raw_entries.is_empty() {
        return Err(ToolExecutionError::invalid_args(format!(
            "no readable session log for session_ids {:?}: not found under the sessions root (bot/group sessions may live in a different store; try all_sessions=true to enumerate)",
            args.session_ids
        )));
    }
    let mut call_map = std::collections::HashMap::new();
    for (entry, _) in &raw_entries {
        if let ChatMessage::Assistant(a) = entry.message.as_ref() {
            for item in &a.content {
                if let AssistantContent::ToolCall(tc) = item {
                    call_map.insert(tc.id.clone(), tc.clone());
                }
            }
        }
    }

    let compiled_re = if args.regex == Some(true) {
        Some(
            regex::RegexBuilder::new(query)
                .case_insensitive(true)
                .size_limit(1024 * 1024)
                .build()
                .map_err(|e| ToolExecutionError::invalid_args(format!("invalid recall regex: {e}")))?,
        )
    } else {
        None
    };
    let ctx_lines = args.context_lines.unwrap_or(2).min(10);
    let sum_author = ziagent_memory::summary_author();
    let lower_query = query.to_lowercase();
    let terms: Vec<&str> = lower_query.split_whitespace().collect();
    let is_wildcard = mode == "timeline" && (query == "*" || query.eq_ignore_ascii_case("recent"));

    struct Candidate<'a> {
        entry: &'a Entry,
        session_id: &'a str,
        role: String,
        tool_summaries: Vec<String>,
        summary_blob: String,
        raw_text: String,
        artifacts: Vec<String>,
        order_idx: usize,
    }
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    let mut self_recall_skipped = false;
    for (order_idx, (entry, session_id)) in raw_entries.iter().rev().enumerate() {
        if entry.author.as_ref() == Some(&sum_author)
            || entry.author.as_ref().is_some_and(|a| {
                matches!(&a.kind, AuthorKind::Plugin(name) if name == "system_reminder")
            })
        {
            continue;
        }
        let Some((role, tool_summaries, raw_text)) = entry_recall_parts(entry, &call_map) else {
            continue;
        };
        // Drop the in-flight recall call itself: the newest assistant entry whose
        // tool summaries mention a recall and whose raw text contains the query
        // is this very call, which would otherwise always rank first.
        if !self_recall_skipped
            && mode != "timeline"
            && role == "assistant"
            && tool_summaries.iter().any(|s| s.to_lowercase().contains("recall"))
            && raw_text.to_lowercase().contains(&lower_query)
        {
            self_recall_skipped = true;
            continue;
        }
        if mode == "timeline" && tool_summaries.is_empty() && role != "user" {
            continue;
        }
        let summary_blob = if !tool_summaries.is_empty() {
            tool_summaries.join("\n")
        } else {
            recall_snippet(&raw_text, "", 240)
        };
        let mut artifacts: Vec<String> = entry
            .facts
            .iter()
            .filter_map(|(_, facts)| facts.get::<ArtifactRef>().ok().flatten().map(|a| a.uri))
            .collect();
        artifacts.sort();
        artifacts.dedup();
        candidates.push(Candidate {
            entry,
            session_id,
            role,
            tool_summaries,
            summary_blob,
            raw_text,
            artifacts,
            order_idx,
        });
    }

    let mut matches: Vec<(f64, usize, Value)> = Vec::new();
    if is_wildcard {
        for c in &candidates {
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(c.entry.id.map(|i| i.to_string()).unwrap_or_default()));
            obj.insert("role".into(), json!(c.role));
            if cross_session {
                obj.insert("session_id".into(), json!(c.session_id));
            }
            obj.insert("made".into(), json!(c.entry.made));
            if !c.tool_summaries.is_empty() {
                obj.insert("tool_summaries".into(), json!(c.tool_summaries));
            } else {
                obj.insert("snippet".into(), json!(c.summary_blob));
            }
            obj.insert("artifacts".into(), json!(c.artifacts));
            matches.push((1.0, c.order_idx, Value::Object(obj)));
        }
    } else if mode == "raw" || compiled_re.is_some() {
        for c in &candidates {
            let snippet = if let Some(re) = &compiled_re {
                let Some(m) = re.find(&c.raw_text) else {
                    continue;
                };
                recall_regex_snippet(&c.raw_text, m.start(), ctx_lines, 900)
            } else {
                let lower_text = c.raw_text.to_lowercase();
                let matched = lower_text.contains(&lower_query)
                    || (terms.len() > 1 && terms.iter().all(|t| lower_text.contains(t)));
                if !matched {
                    continue;
                }
                let first_needle = if lower_text.contains(&lower_query) {
                    query
                } else {
                    terms.first().copied().unwrap_or(query)
                };
                recall_snippet(&c.raw_text, first_needle, 600)
            };
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(c.entry.id.map(|i| i.to_string()).unwrap_or_default()));
            obj.insert("role".into(), json!(c.role));
            if cross_session {
                obj.insert("session_id".into(), json!(c.session_id));
            }
            obj.insert("made".into(), json!(c.entry.made));
            if !c.tool_summaries.is_empty() {
                obj.insert("tool_summaries".into(), json!(c.tool_summaries));
            }
            obj.insert("snippet".into(), json!(snippet));
            obj.insert("artifacts".into(), json!(c.artifacts));
            matches.push((1.0, c.order_idx, Value::Object(obj)));
        }
    } else {
        // Two-stage retrieval (summary-first + bilingual BM25 across summary & raw body)
        let q_tokens = ziagent_memory::tokenize_bilingual(query);
        let summary_docs: Vec<String> = candidates.iter().map(|c| c.summary_blob.clone()).collect();
        let raw_docs: Vec<String> = candidates
            .iter()
            .map(|c| c.raw_text.chars().take(4000).collect())
            .collect();
        let sum_scores = ziagent_memory::bm25_rank(&summary_docs, &q_tokens);
        let raw_scores = ziagent_memory::bm25_rank(&raw_docs, &q_tokens);

        for (idx, c) in candidates.iter().enumerate() {
            let lower_sum = c.summary_blob.to_lowercase();
            let lower_raw = c.raw_text.to_lowercase();
            let sum_exact = lower_sum.contains(&lower_query)
                || (terms.len() > 1 && terms.iter().all(|t| lower_sum.contains(t)));
            let raw_exact = lower_raw.contains(&lower_query)
                || (terms.len() > 1 && terms.iter().all(|t| lower_raw.contains(t)));
            let bm25 = sum_scores.get(idx).copied().unwrap_or(0.0) * 1.5
                + raw_scores.get(idx).copied().unwrap_or(0.0) * 0.7;
            let boost = if sum_exact {
                2.0
            } else if raw_exact {
                1.0
            } else {
                0.0
            };
            let score = bm25 + boost;
            if score <= 0.05 && !sum_exact && !raw_exact {
                continue;
            }
            let first_needle = if lower_raw.contains(&lower_query) {
                query
            } else {
                terms.first().copied().unwrap_or(query)
            };
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(c.entry.id.map(|i| i.to_string()).unwrap_or_default()));
            obj.insert("role".into(), json!(c.role));
            if cross_session {
                obj.insert("session_id".into(), json!(c.session_id));
            }
            obj.insert("made".into(), json!(c.entry.made));
            obj.insert("score".into(), json!((score * 1000.0).round() / 1000.0));
            if !c.tool_summaries.is_empty() {
                obj.insert("tool_summaries".into(), json!(c.tool_summaries));
                // Include a tight raw snippet only when the hit came from raw output beyond the summary
                if !sum_exact && raw_exact {
                    obj.insert("snippet".into(), json!(recall_snippet(&c.raw_text, first_needle, 240)));
                }
            } else {
                obj.insert("snippet".into(), json!(recall_snippet(&c.raw_text, first_needle, 280)));
            }
            obj.insert("artifacts".into(), json!(c.artifacts));
            matches.push((score, c.order_idx, Value::Object(obj)));
        }
        matches.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
    }

    let total = matches.len();
    let cursor = args.cursor.unwrap_or(0);
    if cursor > total {
        return Err(ToolExecutionError::other("cursor is past end of recall matches"));
    }
    let limit = args
        .limit
        .unwrap_or(if mode == "summary" { 3 } else { 10 })
        .clamp(1, 32);
    let page: Vec<Value> = matches
        .into_iter()
        .skip(cursor)
        .take(limit)
        .map(|(_, _, v)| v)
        .collect();
    let next_cursor = (cursor + page.len() < total).then_some(cursor + page.len());
    let mut out = json!({
        "query": query,
        "mode": mode,
        "total_matches": total,
        "cursor": cursor,
        "next_cursor": next_cursor,
        "matches": page,
    });
    if cross_session {
        out.as_object_mut()
            .expect("recall result object")
            .insert("sessions_searched".into(), json!(target_logs));
    }
    // v16: summary 模式下 context_lines 不生效，静默忽略会让调用方误判召回质量——明示回执。
    if mode == "summary" && args.context_lines.is_some() {
        out.as_object_mut()
            .expect("recall result object")
            .insert(
                "note".into(),
                json!("context_lines only applies in raw/regex mode; summary mode ignores it (use mode=\"raw\" for surrounding lines)"),
            );
    }
    Ok(ToolResult::success(ToolOutput::json(out)))
}

fn artifact(
    rt: &Runtime,
    event: &StatefulCall,
    args: &ArtifactArgs,
) -> Result<ToolResult, ToolExecutionError> {
    let conversation = rt
        .store
        .get::<Conversation>(event.agent)
        .ok_or_else(|| ToolExecutionError::not_found("conversation unavailable"))?;
    match args.action.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("read" | "list") => {}
        Some("recall") => return recall_session_log(rt, event, conversation, args),
        Some(_) => {
            return Err(ToolExecutionError::invalid_args(
                "action must be read/list or recall",
            ));
        }
    }
    fn collect_scripts<'a>(
        iter: impl Iterator<Item = &'a crate::scripts::ScriptRecord>,
        agent_id: &'a str,
    ) -> Vec<ArtifactSource> {
        let mut items = Vec::new();
        for script in iter {
            if let Some(reference) = script.result.clone() {
                items.push(ArtifactSource {
                    reference,
                    agent_id: agent_id.to_owned(),
                    source: format!("script:{}", script.id),
                });
            }
            for reference in &script.sub_artifacts {
                items.push(ArtifactSource {
                    reference: reference.clone(),
                    agent_id: agent_id.to_owned(),
                    source: format!("script_call:{}", script.id),
                });
            }
        }
        items
    }
    let live_list = rt
        .store
        .get_resource::<crate::scripts::ScriptRuns>()
        .map(|runs| runs.live_records_for(event.agent))
        .unwrap_or_default();
    let live_scripts = collect_scripts(live_list.iter(), &event.agent_id.0);
    let scripts = rt
        .store
        .get::<crate::scripts::ScriptLedger>(event.agent)
        .map(|ledger| collect_scripts(ledger.0.values().rev(), &event.agent_id.0))
        .unwrap_or_default();
    let mut child_sources: Vec<ArtifactSource> = Vec::new();
    for &e in rt.live_agents() {
        if let Some(task) = rt.store.get::<crate::agents::AgentTask>(e)
            && task.parent == event.agent_id.0
        {
            let cid = rt
                .store
                .get::<AgentId>(e)
                .map(|a| a.0.clone())
                .unwrap_or_default();
            for h in task.handoffs.values().rev() {
                if let Ok(list) =
                    serde_json::from_value::<Vec<ArtifactSource>>(h.payload["artifacts"].clone())
                {
                    child_sources.extend(list);
                }
            }
            if let Some(conv) = rt.store.get::<Conversation>(e) {
                child_sources.extend(artifact_sources(conv.entries().rev(), &cid));
            }
        }
    }
    if let Some(archived) = rt.store.get::<crate::agents::ArchivedAgents>(event.agent) {
        for snap in archived.0.values().rev() {
            if let Ok(list) =
                serde_json::from_value::<Vec<ArtifactSource>>(snap["artifacts"].clone())
            {
                child_sources.extend(list);
            }
        }
    }
    let compaction_sources = conversation.asides().rev().flat_map(|(_, aside)| {
        let mut items = Vec::new();
        if aside.kind == "ziagent.compaction.clear"
            && let Some(arr) = aside.value.as_array()
        {
            for rec in arr {
                if let Ok(reference) = serde_json::from_value::<ArtifactRef>(rec["artifact"].clone())
                {
                    items.push(ArtifactSource {
                        reference,
                        agent_id: event.agent_id.0.clone(),
                        source: "compaction:clear".into(),
                    });
                }
            }
        } else if matches!(
            aside.kind.as_str(),
            "ziagent.compaction.rewind" | "ziagent.compaction.fold" | "ziagent.compaction.handover"
        ) && let Ok(reference) =
            serde_json::from_value::<ArtifactRef>(aside.value["artifact"].clone())
        {
            items.push(ArtifactSource {
                reference,
                agent_id: event.agent_id.0.clone(),
                source: aside.kind.clone(),
            });
        }
        items
    });
    let folded_explore_sources: Vec<ArtifactSource> = rt
        .store
        .get::<crate::strategies::StrategyState>(event.agent)
        .into_iter()
        .flat_map(|s| s.problem.folded_branches.values())
        .filter_map(|b| {
            Some(ArtifactSource {
                reference: b.artifact.clone()?,
                agent_id: event.agent_id.0.clone(),
                source: format!("explore_fold:{}", b.branch_id),
            })
        })
        .collect();
    let mut sources = conversation
        .entries()
        .rev()
        .flat_map(|entry| {
            artifact_sources(std::iter::once(entry), &event.agent_id.0)
                .chain(handoff_sources(entry).into_iter().flatten())
        })
        .chain(child_sources)
        .chain(live_scripts)
        .chain(scripts)
        .chain(compaction_sources)
        .chain(folded_explore_sources);
    let Some(raw_uri) = args.reference.as_deref() else {
        let mut seen = std::collections::BTreeSet::new();
        let all: Vec<_> = sources
            .filter(|item| seen.insert(item.reference.uri.clone()))
            .collect();
        let total_artifacts = all.len();
        let items = all
            .into_iter()
            .take(16)
            .map(|item| {
                json!({
                    "uri": item.reference.uri,
                    "hash": item.reference.hash.0,
                    "media_type": item.reference.media_type,
                    "bytes": item.reference.bytes,
                    "source": item.source,
                })
            })
            .collect::<Vec<_>>();
        let returned = items.len();
        return Ok(ToolResult::success(ToolOutput::json(
            json!({"artifacts": items, "total": total_artifacts, "truncated": total_artifacts > returned}),
        )));
    };
    let uri = raw_uri.trim();
    let uri_with_ext = (!uri.starts_with("blob:") && !uri.contains(':'))
        .then(|| format!("blob:{uri}.artifact"));
    let uri_blob = uri
        .starts_with("blob:")
        .then(|| {
            if uri.ends_with(".artifact") {
                uri.to_owned()
            } else {
                format!("{uri}.artifact")
            }
        });
    let source = sources
        .find(|item| {
            item.reference.uri == uri
                || item.reference.hash.0 == uri
                || uri_with_ext
                    .as_deref()
                    .is_some_and(|u| item.reference.uri == u)
                || uri_blob
                    .as_deref()
                    .is_some_and(|u| item.reference.uri == u)
        })
        .ok_or_else(|| ToolExecutionError::not_found("artifact not published or handed off to this agent; call artifact(action=\"list\") to see available refs and copy an exact `blob:` uri"))?;
    let reference = &source.reference;
    if reference.bytes > MAX_ARTIFACT_BYTES {
        return Ok(ToolResult::success(ToolOutput::json(
            json!({"artifact":source,"preview_status":"too_large"}),
        )));
    }
    let store = rt.store.resource::<SessionStore>();
    let bytes = ziagent_memory::read_artifact(store.0.as_ref(), reference)
        .map_err(|error| ToolExecutionError::other(format!("failed to read artifact: {error}")))?;
    let is_tool_result = reference.media_type == "application/vnd.ziagent.tool-result+json";
    let decoded_tool_result = if is_tool_result || reference.media_type == "application/json" {
        serde_json::from_slice::<ToolResult>(&bytes).ok()
    } else {
        None
    };
    let (text, attachments, image) = if let Some(original) = decoded_tool_result {
        let blocks = original.output().as_content();
        let (text, attachments) = crate::rich_results::project(blocks);
        let image = if bytes.len() <= 256 * 1024 && args.cursor.unwrap_or(0) == 0 {
            blocks
                .iter()
                .find(|part| matches!(part, ToolResultContent::Image(_)))
                .cloned()
        } else {
            None
        };
        (text, attachments, image)
    } else if is_tool_result {
        let err = serde_json::from_slice::<ToolResult>(&bytes)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown format error".into());
        return Err(ToolExecutionError::other(format!("invalid tool-result artifact format: {err}")));
    } else {
        let is_textual = reference.media_type.starts_with("text/")
            || reference.media_type == "application/json"
            || reference.media_type.ends_with("+json");
        let text = if is_textual {
            String::from_utf8(bytes)
                .map_err(|_| ToolExecutionError::other("text artifact is not valid UTF-8"))?
        } else {
            String::new()
        };
        (text, vec![], None)
    };
    let text = if let Some(raw_filter) = args.filter.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let lower = raw_filter.to_ascii_lowercase();
        let re = regex::RegexBuilder::new(raw_filter).case_insensitive(true).build().ok();
        if !text.contains('\n') {
            // 紧凑单行 JSON / 日志：按匹配偏移抽取局部窗口，避免整行回灌导致截断错过匹配
            let mut out = Vec::new();
            if let Some(r) = &re {
                for m in r.find_iter(&text).take(24) {
                    let s = text.floor_char_boundary(m.start().saturating_sub(240));
                    let e = text.ceil_char_boundary((m.end() + 360).min(text.len()));
                    out.push(&text[s..e]);
                }
            } else {
                let haystack = text.to_ascii_lowercase();
                let mut pos = 0usize;
                while let Some(rel) = haystack[pos..].find(&lower) {
                    let abs = pos + rel;
                    let s = text.floor_char_boundary(abs.saturating_sub(240));
                    let e = text.ceil_char_boundary((abs + lower.len() + 360).min(text.len()));
                    out.push(&text[s..e]);
                    pos = e;
                    if out.len() >= 24 || pos >= text.len() {
                        break;
                    }
                }
            }
            out.join("\n...\n")
        } else {
            text.lines()
                .filter(|line| {
                    re.as_ref().map_or_else(
                        || line.to_ascii_lowercase().contains(&lower),
                        |r| r.is_match(line),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    } else {
        text
    };
    let cursor = args.cursor.unwrap_or(0);
    let limit = args.limit.unwrap_or(16000).clamp(1, 128000);
    if cursor > text.chars().count() {
        return Err(ToolExecutionError::other("cursor is past end of artifact text"));
    }
    let mut remaining = text.chars().skip(cursor);
    let preview: String = remaining.by_ref().take(limit).collect();
    let next_cursor = remaining.next().map(|_| cursor + preview.chars().count());
    let mut output = vec![ToolResultContent::json(
        json!({"artifact":source,"preview":preview,"attachments":attachments,"next_cursor":next_cursor}),
    )];
    output.extend(image);
    Ok(ToolResult::success(ToolOutput::content(output)?))
}

fn verify(
    rt: &mut Runtime,
    event: &StatefulCall,
    args: &VerifyArgs,
) -> Result<(Value, ziagent_core::tool::ToolResultContext), String> {
    if !(1..=16).contains(&args.checks.len()) {
        return Err("verify requires 1..=16 checks".into());
    }
    let runtime = &rt
        .store
        .resource::<ziagent_runtime::effects::RuntimeInstance>()
        .0;
    let evidence_ref = format!("verify:{runtime}:{}", event.effect_id.as_u64());
    let workspace = crate::agents::real(&rt.store.resource::<RuntimePaths>().workspace);
    let jobs = rt.store.resource::<TerminalService>().0.views();
    let mut facts = Verification {
        evidence_ref: evidence_ref.clone(),
        passed_files: vec![],
    };
    let mut results = Vec::new();
    for raw_check in &args.checks {
        let check = match Check::try_from(raw_check.clone()) {
            Ok(parsed) => parsed,
            Err(reason) => {
                results.push(json!({
                    "kind": raw_check.kind.as_str(),
                    "status": "invalid",
                    "reason": reason,
                }));
                continue;
            }
        };
        let result = match check {
            Check::JobExit {
                job_id,
                expected_code,
            } => {
                let job = jobs
                    .iter()
                    .find(|job| job.id == job_id && job.owner == event.agent_id.0);
                let actual = job
                    .filter(|job| {
                        matches!(job.status.as_str(), "completed" | "failed")
                            && job.error.is_none()
                            && job.persistence_error.is_none()
                    })
                    .and_then(|job| job.exit_code);
                json!({"kind":"job_exit","job_id":job_id,"status":compare_exit(actual, expected_code),"expected_code":expected_code,"exit_code":actual,"source":job.map(|job| ziagent_tools::clean_path_str(&job.output_ref).to_owned()),"job_status":job.map(|job| &job.status)})
            }
            Check::FileHash {
                path,
                expected_hash,
                evidence_ref,
            } => {
                if let Some(expected_hash) = expected_hash {
                    if !(8..=64).contains(&expected_hash.len())
                        || !expected_hash.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        json!({"kind":"file_hash","path":path,"status":"invalid","expected_hash":expected_hash,"reason":"expected_hash must be an 8-to-64-char SHA-256 hex prefix or full digest"})
                    } else {
                        let path = crate::agents::real(&workspace.join(&path));
                        let hash_matches = |full: &str, expected: &str| {
                            full.len() >= expected.len()
                                && full[..expected.len()].eq_ignore_ascii_case(expected)
                        };
                        let prior = evidence_ref.as_ref().and_then(|reference| {
                            rt.store
                                .get::<Conversation>(event.agent)?
                                .entries()
                                .rev()
                                .flat_map(|entry| entry.facts.iter())
                                .filter_map(|(_, facts)| facts.get::<Verification>().ok().flatten())
                                .find(|v| {
                                    v.evidence_ref == *reference
                                        && v.passed_files.iter().any(|(p, h)| {
                                            p == &path && hash_matches(&h.0, &expected_hash)
                                        })
                                })
                        });
                        let actual = hash_file(&path, Some(32 * 1024 * 1024));
                        let status = match &actual {
                            Ok(hash)
                                if hash_matches(&hash.0, &expected_hash)
                                    && (evidence_ref.is_none() || prior.is_some()) =>
                            {
                                facts.passed_files.push((path.clone(), hash.clone()));
                                "pass"
                            }
                            Ok(_) if prior.is_some() => "stale",
                            Err(error) if prior.is_some() && error.kind() == io::ErrorKind::NotFound => {
                                "stale"
                            }
                            _ if evidence_ref.is_some() && prior.is_none() => "unavailable",
                            Ok(_) => "fail",
                            Err(_) => "unavailable",
                        };
                        let clean_path = ziagent_tools::clean_path_str(&path.to_string_lossy()).to_owned();
                        let suggestion = if actual.is_err() {
                            Some("check the path exists; paths resolve relative to the session workspace - pass an absolute path if unsure")
                        } else {
                            None
                        };
                        json!({"kind":"file_hash","path":clean_path,"status":status,"expected_hash":expected_hash,"observed_hash":actual.as_ref().ok(),"source":evidence_ref,"reason":actual.err().map(|e| e.to_string()).or_else(|| (evidence_ref.is_some() && prior.is_none()).then(|| "no prior passed verification for this agent".into())),"suggestion":suggestion})
                    }
                } else {
                    let path = crate::agents::real(&workspace.join(&path));
                    let clean_path = ziagent_tools::clean_path_str(&path.to_string_lossy()).to_owned();
                    match hash_file(&path, Some(32 * 1024 * 1024)) {
                        Ok(hash) => {
                            facts.passed_files.push((path.clone(), hash.clone()));
                            json!({"kind":"file_hash","path":clean_path,"status":"observed","observed_hash":hash})
                        }
                        Err(e) => {
                            json!({"kind":"file_hash","path":clean_path,"status":"unavailable","reason":e.to_string(),"suggestion":"check the path exists; paths resolve relative to the session workspace - pass an absolute path if unsure"})
                        }
                    }
                }
            }
        };
        results.push(result);
    }
    let mut ctx = ToolContext::new();
    ctx.insert_result(facts).map_err(|e| e.to_string())?;
    Ok((
        json!({"evidence_ref":evidence_ref,"checks":results}),
        ctx.into_result_context(),
    ))
}

pub(crate) fn compare_exit(actual: Option<i64>, expected: i64) -> &'static str {
    match actual {
        Some(code) if code == expected => "pass",
        Some(_) => "fail",
        None => "unavailable",
    }
}

pub(crate) fn hash_file(path: &Path, limit: Option<u64>) -> io::Result<ContentHash> {
    use sha2::Digest as _;
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    let mut reader = file.take(limit.map_or(u64::MAX, |n| n.saturating_add(1)));
    let mut hash = sha2::Sha256::new();
    let mut buf = [0u8; 32768];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if limit.is_some() && reader.limit() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds verification size limit",
        ));
    }
    Ok(ContentHash(
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}
