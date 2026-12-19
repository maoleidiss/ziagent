//! Hook 写入前脱敏审计账本、组合外发风险追踪、历史会话回放与 `harness-audit` 诊断。
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write as _,
    path::Path,
    sync::Arc,
};
use ziagent_core::completion::Message;
use ziagent_core::message::UserContent;

use super::config::{HookEventKind, MergedHooks, SecretGuardMode, load_merged_hooks};
use super::matcher::{matches_if_expr, matches_target, path_matches_any_glob};
use super::redact::{SecretMatch, is_sensitive_path, redact_json_value, redact_text};
use super::runner::execute_sync;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HookAuditEntry {
    pub timestamp_ms: u64,
    pub session_id: String,
    pub agent_id: String,
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_name: Option<String>,
    pub observe_only: bool,
    pub action: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub elapsed_ms: u64,
}

pub fn append_audit_entry(session_dir: &Path, entry: &HookAuditEntry, custom: &[super::redact::CustomSecretRule]) {
    let path = session_dir.join("audit").join("hooks_audit.jsonl");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let val = serde_json::to_value(entry).unwrap_or(Value::Null);
    let (redacted, _) = redact_json_value(&val, custom);
    if let Ok(line) = serde_json::to_string(&redacted)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path)
    {
        let _ = writeln!(f, "{line}");
    }
}

pub fn read_audit_entries(session_dir: &Path, limit: usize) -> Vec<HookAuditEntry> {
    let Ok(raw) = std::fs::read_to_string(session_dir.join("audit").join("hooks_audit.jsonl")) else {
        return Vec::new();
    };
    let mut items: Vec<HookAuditEntry> = raw
        .lines()
        .filter_map(|l| serde_json::from_str::<HookAuditEntry>(l).ok())
        .collect();
    let cap = limit.clamp(1, 500);
    if items.len() > cap {
        items.drain(..items.len() - cap);
    }
    items
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayHit {
    pub agent_id: String,
    pub event: String,
    pub tool_name: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayReport {
    pub session_dir: String,
    pub tool_calls_scanned: usize,
    pub secret_matches: usize,
    pub hook_hits: usize,
    pub guardrail_reject_hits: usize,
    pub compositional_risk_chains: usize,
    pub samples: Vec<ReplayHit>,
}

/// 离线回放：拿历史会话 JSONL 回放候选 `hooks.json` 与凭据规则（0 模型调用），估算命中与误报影响面。
pub fn replay_hooks_on_session(workspace: &Path, session_dir: &Path) -> Result<ReplayReport, String> {
    let merged: MergedHooks = load_merged_hooks(workspace);
    let store = Arc::new(ziagent_memory::DirStore::open(session_dir).map_err(|e| e.to_string())?);
    let session = ziagent_memory::Session::read(&*store).map_err(|e| e.to_string())?;

    let mut report = ReplayReport {
        session_dir: session_dir.display().to_string(),
        tool_calls_scanned: 0,
        secret_matches: 0,
        hook_hits: 0,
        guardrail_reject_hits: 0,
        compositional_risk_chains: 0,
        samples: Vec::new(),
    };

    for agent in &session.agents {
        let mut call_map: BTreeMap<String, (String, Value)> = BTreeMap::new();
        let mut saw_sensitive_read = false;

        for entry in agent.conversation.entries() {
            match entry.message {
                Message::Assistant(a) => {
                    for tc in a.tool_calls() {
                        report.tool_calls_scanned += 1;
                        let tool_name = tc.function.name.as_str().to_owned();
                        let args = Value::Object(tc.function.arguments.clone());
                        call_map.insert(tc.id.wire().to_string(), (tool_name.clone(), args.clone()));

                        if matches!(tool_name.as_str(), "read" | "search")
                            && args
                                .get("path")
                                .and_then(Value::as_str)
                                .is_some_and(is_sensitive_path)
                        {
                            saw_sensitive_read = true;
                        }
                        let assess = ziagent_runtime::prelude::assess_tool_effects(
                            &tool_name,
                            &args,
                            false,
                        );
                        if saw_sensitive_read
                            && assess.effects.iter().any(|e| {
                                matches!(
                                    e,
                                    ziagent_runtime::prelude::ToolEffect::Network
                                        | ziagent_runtime::prelude::ToolEffect::GitRemoteWrite
                                )
                            })
                        {
                            report.compositional_risk_chains += 1;
                            if report.samples.len() < 24 {
                                report.samples.push(ReplayHit {
                                    agent_id: agent.id.clone(),
                                    event: "CompositionalExfilRisk".into(),
                                    tool_name: tool_name.clone(),
                                    detail: "先读取敏感文件后触发网络/远端 Git 调用".into(),
                                });
                            }
                        }

                        if !merged.disabled {
                            for hook in merged.for_event(HookEventKind::PreToolUse) {
                                if matches_target(hook.matcher.as_deref(), &tool_name)
                                    && matches_if_expr(hook.spec.if_expr.as_deref(), &tool_name, &args)
                                {
                                    let payload = json!({
                                        "hook_event_name": "PreToolUse",
                                        "session_id": agent.id,
                                        "agent_id": agent.id,
                                        "cwd": workspace.to_string_lossy(),
                                        "tool_name": tool_name,
                                        "tool_input": args,
                                        "replay": true,
                                    });
                                    let out = execute_sync(hook, &payload, workspace);
                                    report.hook_hits += 1;
                                    if out.reject_reason.is_some() {
                                        report.guardrail_reject_hits += 1;
                                    }
                                    if report.samples.len() < 24 {
                                        report.samples.push(ReplayHit {
                                            agent_id: agent.id.clone(),
                                            event: "PreToolUse".into(),
                                            tool_name: tool_name.clone(),
                                            detail: out
                                                .reject_reason
                                                .or(out.additional_context)
                                                .unwrap_or_else(|| out.status),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                Message::User { content } => {
                    for part in content.iter() {
                        if let UserContent::ToolResult(res) = part
                            && let Some((tool_name, args)) = call_map.get(res.call.wire().as_ref())
                        {
                            let txt = res
                                .content
                                .iter()
                                .map(|c| c.to_text(""))
                                .collect::<Vec<_>>()
                                .join("\n");
                            let exempt = merged.secret_guard.mode == SecretGuardMode::Off
                                || merged.secret_guard.exempt_tools.iter().any(|t| t == tool_name)
                                || args
                                    .get("path")
                                    .and_then(Value::as_str)
                                    .is_some_and(|p| path_matches_any_glob(p, &merged.secret_guard.exempt_paths));
                            if !exempt {
                                let scan = redact_text(&txt, &merged.secret_guard.custom_rules);
                                if scan.changed {
                                    report.secret_matches += scan.matches.len();
                                    if report.samples.len() < 24 {
                                        let kinds: Vec<&str> =
                                            scan.matches.iter().map(|m| m.kind.as_str()).collect();
                                        report.samples.push(ReplayHit {
                                            agent_id: agent.id.clone(),
                                            event: "SecretGuard".into(),
                                            tool_name: tool_name.clone(),
                                            detail: format!("命中凭据模式：{}", kinds.join(", ")),
                                        });
                                    }
                                }
                            }
                            if !merged.disabled {
                                let ev_kind = if res.is_error {
                                    HookEventKind::PostToolUseFailure
                                } else {
                                    HookEventKind::PostToolUse
                                };
                                for hook in merged.for_event(ev_kind) {
                                    if matches_target(hook.matcher.as_deref(), tool_name)
                                        && matches_if_expr(hook.spec.if_expr.as_deref(), tool_name, args)
                                    {
                                        report.hook_hits += 1;
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(report)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: String,
    pub area: String,
    pub path: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HarnessAuditReport {
    pub workspace: String,
    pub findings: Vec<AuditFinding>,
    pub summary: Value,
}

/// 离线 Harness 反模式体检（吸收 Anthropic `harness-audit` + `prompt-audit` 思想）。
pub fn audit_harness_workspace(workspace: &Path) -> HarnessAuditReport {
    let mut findings = Vec::new();
    let agents_md = workspace.join("AGENTS.md");
    let mut pressure_words = 0usize;
    let mut agents_lines = 0usize;
    if let Ok(raw) = std::fs::read_to_string(&agents_md) {
        agents_lines = raw.lines().count();
        for w in ["IMPORTANT", "MUST", "CRITICAL", "NEVER", "ALWAYS", "严禁", "必须", "绝对"] {
            pressure_words += raw.matches(w).count();
        }
        if agents_lines > 250 {
            findings.push(AuditFinding {
                severity: "warn".into(),
                area: "prompt_bloat".into(),
                path: "AGENTS.md".into(),
                message: format!("AGENTS.md 共 {agents_lines} 行，建议保持 <= 250 行以减轻模型上下文负担"),
            });
        }
        if pressure_words >= 12 {
            findings.push(AuditFinding {
                severity: "info".into(),
                area: "pressure_words".into(),
                path: "AGENTS.md".into(),
                message: format!("检测到 {pressure_words} 处加压强调词；前沿模型建议说明原因而非堆砌强硬字眼，配合 effort 参数调控"),
            });
        }
    }

    let merged = load_merged_hooks(workspace);
    for w in &merged.load_warnings {
        findings.push(AuditFinding {
            severity: "error".into(),
            area: "hooks_config".into(),
            path: ".ziagent/hooks.json".into(),
            message: w.clone(),
        });
    }
    let untrusted = merged.untrusted_project_hooks();
    if !untrusted.is_empty() {
        findings.push(AuditFinding {
            severity: "warn".into(),
            area: "untrusted_hooks".into(),
            path: ".ziagent/hooks.json".into(),
            message: format!(
                "{} 个项目级 Command/HTTP Hook 尚未经本机哈希信任（当前自动跳过），确认安全后可信任",
                untrusted.len()
            ),
        });
    }

    let frictions = ziagent_harness_ext::evolution::read_friction_records(workspace, 200);
    if !frictions.is_empty() {
        let mut by_cat: BTreeMap<String, usize> = BTreeMap::new();
        for f in &frictions {
            *by_cat.entry(f.category.clone()).or_default() += 1;
        }
        findings.push(AuditFinding {
            severity: "info".into(),
            area: "friction_ledger".into(),
            path: ".ziagent/evolution/friction.jsonl".into(),
            message: format!(
                "累计记录 {} 条运行摩擦（分布：{}），建议审阅并沉淀为 Skill 或 Hook",
                frictions.len(),
                serde_json::to_string(&by_cat).unwrap_or_default()
            ),
        });
    }

    HarnessAuditReport {
        workspace: workspace.display().to_string(),
        findings,
        summary: json!({
            "agents_md_lines": agents_lines,
            "pressure_words": pressure_words,
            "configured_hooks": merged.total_count(),
            "untrusted_hooks": untrusted.len(),
            "friction_records": frictions.len(),
            "secret_guard_mode": merged.secret_guard.mode,
        }),
    }
}
