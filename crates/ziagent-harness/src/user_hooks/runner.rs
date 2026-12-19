//! 四核 Hook 执行器：进程内 QuickJS（<2ms）、受管 Command（ProcessJob 零残留）、SSRF 保护 HTTP、异步非阻塞。
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use ziagent_tools::process::{Launcher, Spawn};

use super::config::{HookEventKind, HookHandlerKind, ResolvedHook};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HookOutcome {
    pub updated_input: Option<Map<String, Value>>,
    pub updated_tool_output: Option<String>,
    pub additional_context: Option<String>,
    /// 仅当 `spec.guardrail_reject == true` 时生效，向模型提供纠偏反馈（绝不弹窗审批）。
    pub reject_reason: Option<String>,
    /// 供 `TurnStop` / `UserPromptSubmit` 使用：返回续推/补充提示。
    pub continue_message: Option<String>,
    /// 供 `TurnStop` `prompt` 裁判标记条件不可满足，主动放行收口。
    pub impossible: bool,
    pub status: String,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

pub fn execute_sync(
    hook: &ResolvedHook,
    payload: &Value,
    workspace: &Path,
) -> HookOutcome {
    let started = Instant::now();
    if !hook.spec.enabled {
        return HookOutcome {
            status: "disabled".into(),
            ..Default::default()
        };
    }
    if !hook.trusted {
        return HookOutcome {
            status: "skipped_untrusted".into(),
            error: Some(format!(
                "项目级 Hook（哈希 {}）尚未经本机信任，已安全跳过；可在工作台信任或运行 `/hooks trust`。",
                &hook.definition_hash[..12.min(hook.definition_hash.len())]
            )),
            ..Default::default()
        };
    }
    let guardrail = hook.spec.guardrail_reject;
    let res = match &hook.spec.kind {
        HookHandlerKind::Script { script } => {
            let timeout_ms = hook.spec.timeout_ms.unwrap_or(500);
            match crate::script_engine::eval_hook_js(script, payload, timeout_ms) {
                Ok(val) => Ok(parse_json_decision(hook.event, &val, guardrail)),
                Err(e) => Err(e),
            }
        }
        HookHandlerKind::Command { command, args } => {
            let timeout = Duration::from_millis(hook.spec.timeout_ms.unwrap_or(10_000).clamp(50, 120_000));
            run_command_sync(hook.event, command, args, payload, workspace, timeout, guardrail)
        }
        HookHandlerKind::Http {
            url,
            headers,
            allowed_env_vars,
            allow_private,
        } => {
            let timeout = Duration::from_millis(hook.spec.timeout_ms.unwrap_or(10_000).clamp(100, 60_000));
            run_http_sync(
                hook.event,
                url,
                headers,
                allowed_env_vars,
                *allow_private,
                payload,
                timeout,
                guardrail,
            )
        }
        HookHandlerKind::Prompt { .. } => Ok(HookOutcome {
            status: "deferred_prompt".into(),
            ..Default::default()
        }),
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match res {
        Ok(mut out) => {
            if out.status.is_empty() {
                out.status = "ok".into();
            }
            out.elapsed_ms = elapsed_ms;
            out
        }
        Err(err) => HookOutcome {
            status: if err.contains("超时") || err.contains("timed out") {
                "timeout".into()
            } else {
                "error".into()
            },
            error: Some(err),
            elapsed_ms,
            ..Default::default()
        },
    }
}

pub fn spawn_async(hook: ResolvedHook, payload: Value, workspace: std::path::PathBuf) {
    if !hook.spec.enabled || !hook.trusted {
        return;
    }
    let task = move || {
        let _ = execute_sync(&hook, &payload, &workspace);
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(task);
    } else {
        std::thread::Builder::new()
            .name("ziagent-hook-async".into())
            .spawn(task)
            .ok();
    }
}

fn run_command_sync(
    event: HookEventKind,
    command: &str,
    args: &[String],
    payload: &Value,
    workspace: &Path,
    timeout: Duration,
    guardrail: bool,
) -> Result<HookOutcome, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("command hook 命令不能为空".into());
    }
    let launcher = Launcher::default()
        .in_dir(workspace)
        .without_env(ziagent_tools::process::PRIVATE_ENV)
        .with_env(
            "ZIAGENT_PROJECT_DIR",
            workspace.to_string_lossy().as_ref(),
        )
        .with_env("ZIAGENT_HOOK_EVENT", event.as_str());

    let (prog, final_args): (String, Vec<String>) = if args.is_empty()
        && trimmed.contains(|c: char| c.is_whitespace() || matches!(c, '|' | '&' | ';' | '>' | '<'))
    {
        ziagent_tools::shell::shell_environment()
            .default
            .build_command(trimmed)
    } else {
        (trimmed.to_owned(), args.to_vec())
    };
    let stdin_bytes = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let proc = launcher
        .spawn(
            &prog,
            &final_args,
            Spawn {
                stdin: Some(stdin_bytes),
                merge_stderr: false,
                grace: Some(Duration::from_millis(800)),
            },
        )
        .map_err(|e| format!("启动 Hook 命令 `{prog}` 失败：{e}"))?;
    let output = proc
        .output(Some(timeout))
        .map_err(|e| format!("Hook 命令 `{prog}` 执行异常：{e}"))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();

    if code == 2 {
        let reason = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "Hook 退出码 2 要求中止或续推".to_owned()
        };
        let mut out = HookOutcome {
            status: "exit_2".into(),
            ..Default::default()
        };
        if event == HookEventKind::TurnStop {
            out.continue_message = Some(reason);
        } else if guardrail {
            out.reject_reason = Some(reason);
        } else {
            out.additional_context = Some(reason);
        }
        return Ok(out);
    }
    if code != 0 {
        return Err(if stderr.is_empty() {
            format!("Hook 命令以退出码 {code} 结束")
        } else {
            format!("Hook 命令退出码 {code}：{stderr}")
        });
    }
    if stdout.is_empty() {
        return Ok(HookOutcome {
            status: "ok".into(),
            ..Default::default()
        });
    }
    if stdout.starts_with('{')
        && let Ok(val) = serde_json::from_str::<Value>(&stdout)
    {
        return Ok(parse_json_decision(event, &val, guardrail));
    }
    // 兼容 Claude Code 语义：SessionStart / UserPromptSubmit 的纯文本 stdout 直接注入上下文
    if matches!(
        event,
        HookEventKind::SessionStart | HookEventKind::UserPromptSubmit | HookEventKind::PostCompact
    ) {
        return Ok(HookOutcome {
            additional_context: Some(stdout),
            status: "ok".into(),
            ..Default::default()
        });
    }
    Ok(HookOutcome {
        status: "ok".into(),
        ..Default::default()
    })
}

#[allow(clippy::too_many_arguments)]
fn run_http_sync(
    event: HookEventKind,
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
    allowed_env_vars: &[String],
    allow_private: bool,
    payload: &Value,
    timeout: Duration,
    guardrail: bool,
) -> Result<HookOutcome, String> {
    let resolved_headers: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.clone(), interpolate_env(v, allowed_env_vars)))
        .collect();
    let url_owned = url.to_owned();
    let body_payload = payload.clone();
    let block_private = !allow_private;
    let join = std::thread::Builder::new()
        .name("ziagent-hook-http".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(ziagent_harness_ext::web_tools::post_hook_json(
                &url_owned,
                &resolved_headers,
                &body_payload,
                timeout,
                block_private,
            ))
        })
        .map_err(|e| format!("启动 HTTP Hook 线程失败：{e}"))?;
    let (status, resp_text) = join
        .join()
        .map_err(|_| "HTTP Hook 执行线程 panic".to_owned())??;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP Hook 返回非 2xx 状态码：{status}"));
    }
    let trimmed = resp_text.trim();
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
    {
        return Ok(parse_json_decision(event, &val, guardrail));
    }
    Ok(HookOutcome {
        status: "ok".into(),
        ..Default::default()
    })
}

fn interpolate_env(template: &str, allowlist: &[String]) -> String {
    let mut out = template.to_owned();
    for var in allowlist {
        let val = std::env::var(var).unwrap_or_default();
        out = out.replace(&format!("${{{var}}}"), &val);
        out = out.replace(&format!("${var}"), &val);
    }
    out
}

/// 统一解析 Hook JSON 决策输出：兼容 Claude Code `hookSpecificOutput` 与简洁顶层字段；
/// 严格贯彻 ZiAgent 无审批红线——直接忽略任何 `ask` 交互审批诉求。
pub fn parse_json_decision(event: HookEventKind, val: &Value, guardrail: bool) -> HookOutcome {
    if val.is_null() {
        return HookOutcome {
            status: "ok".into(),
            ..Default::default()
        };
    }
    let mut out = HookOutcome {
        status: "ok".into(),
        ..Default::default()
    };
    let specific = val.get("hookSpecificOutput").unwrap_or(val);

    if let Some(ctx) = specific
        .get("additionalContext")
        .or_else(|| val.get("additional_context"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.additional_context = Some(ctx.to_owned());
    }
    if let Some(updated_in) = specific
        .get("updatedInput")
        .or_else(|| val.get("updated_input"))
        .and_then(Value::as_object)
    {
        out.updated_input = Some(updated_in.clone());
    }
    if let Some(updated_out) = specific
        .get("updatedToolOutput")
        .or_else(|| specific.get("updatedMCPToolOutput"))
        .or_else(|| val.get("updated_tool_output"))
        .or_else(|| val.get("updatedOutput"))
    {
        if let Some(s) = updated_out.as_str() {
            out.updated_tool_output = Some(s.to_owned());
        } else if !updated_out.is_null() {
            out.updated_tool_output = Some(updated_out.to_string());
        }
    }
    out.impossible = val
        .get("impossible")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // 1. Prompt / TurnStop 判定：{ "ok": false, "reason": "..." } 或 { "decision": "block"|"continue", "reason": "..." }
    let ok_flag = val.get("ok").and_then(Value::as_bool);
    let decision = val
        .get("decision")
        .or_else(|| specific.get("permissionDecision"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let reason = val
        .get("reason")
        .or_else(|| specific.get("permissionDecisionReason"))
        .or_else(|| val.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if decision == "ask" {
        // 严守 ZiAgent 无工具审批红线：绝不弹出人工审批提示，仅降级为记录原因。
        out.error = Some("ignored_ask_decision_per_no_approval_policy".into());
        return out;
    }

    if event == HookEventKind::TurnStop {
        if ok_flag == Some(false) && !out.impossible {
            out.continue_message = reason.or_else(|| Some("Stop hook requested continuation.".into()));
        } else if matches!(decision.as_str(), "block" | "continue") && !out.impossible {
            out.continue_message = reason.or_else(|| Some("Stop hook requested continuation.".into()));
        }
    } else if matches!(decision.as_str(), "deny" | "block" | "reject") {
        if guardrail {
            out.reject_reason = reason.or_else(|| Some("Blocked by project guardrail hook.".into()));
        } else if out.additional_context.is_none()
            && let Some(r) = reason
        {
            out.additional_context = Some(r);
        }
    }
    out
}

pub fn build_prompt_judge_request(
    prompt_tpl: &str,
    payload: &Value,
    connection: ziagent_runtime::prelude::Connection,
) -> ziagent_runtime::prelude::ModelRequest {
    let payload_str = serde_json::to_string_pretty(payload).unwrap_or_else(|_| "{}".into());
    let user_text = if prompt_tpl.contains("$ARGUMENTS") {
        prompt_tpl.replace("$ARGUMENTS", &payload_str)
    } else {
        format!("{prompt_tpl}\n\n<hook_context>\n{payload_str}\n</hook_context>")
    };
    let req = ziagent_core::completion::CompletionRequest::from(vec![
        ziagent_core::completion::Message::system(
            "You are a concise TurnStop hook evaluator. Respond strictly with valid JSON only: {\"ok\": true} if the turn may stop cleanly, or {\"ok\": false, \"reason\": \"concise actionable instruction\", \"impossible\": false} if incomplete.",
        ),
        ziagent_core::completion::Message::user(user_text),
    ]);
    let mut mr = ziagent_runtime::prelude::ModelRequest::new(req).on(connection);
    mr.request_mut().options.cache = Some(ziagent_core::completion::CacheRetention::None);
    mr
}

pub fn parse_prompt_judge_reply(raw: &str) -> (bool, Option<String>, bool) {
    let trimmed = raw.trim();
    let json_slice = if let Some(start) = trimmed.find('{')
        && let Some(end) = trimmed.rfind('}')
        && end >= start
    {
        &trimmed[start..=end]
    } else {
        trimmed
    };
    if let Ok(val) = serde_json::from_str::<Value>(json_slice) {
        let ok = val.get("ok").and_then(Value::as_bool).unwrap_or(true);
        let impossible = val
            .get("impossible")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let reason = val
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        return (ok, reason, impossible);
    }
    (true, None, false)
}

pub fn make_base_payload(
    event: HookEventKind,
    session_id: &str,
    agent_id: &str,
    workspace: &Path,
) -> Value {
    json!({
        "hook_event_name": event.as_str(),
        "session_id": session_id,
        "agent_id": agent_id,
        "cwd": workspace.to_string_lossy(),
        "timestamp_ms": ziagent_core::now_ms(),
    })
}
