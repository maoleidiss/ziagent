//! ZiAgent 统一声明式 Hook 引擎与凭据脱敏审计守卫。
//! - 配置文件：`~/.ziagent/hooks.json` -> `<ws>/.ziagent/hooks.json` -> `<ws>/.ziagent/hooks.local.json`；
//! - 四核执行器：`script`(进程内 QuickJS)、`command`(ProcessJob)、`http`(SSRF保护)、`prompt`(SideCall)；
//! - 严守 ZiAgent 铁律：无审批弹窗、无阻断式权限门禁、默认写入前脱敏与观察期。

pub mod audit;
pub mod config;
pub mod matcher;
pub mod redact;
pub mod runner;

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use ziagent_core::{
    completion::Message,
    effect::{Answered, EffectId},
    tool::{ToolOutput, ToolResult},
};
use ziagent_runtime::prelude::*;

use self::{
    audit::{HookAuditEntry, append_audit_entry, read_audit_entries},
    config::{
        HookEventKind, HookHandlerKind, MergedHooks, SecretGuardMode, hooks_config_fingerprint,
        load_merged_hooks, trust_project_hooks,
    },
    matcher::{matches_if_expr, matches_target, path_matches_any_glob},
    redact::{is_sensitive_path, redact_json_value, redact_text},
    runner::{
        build_prompt_judge_request, execute_sync, make_base_payload, parse_prompt_judge_reply,
        spawn_async,
    },
};

struct PendingPromptHook {
    agent: Entity,
    turn_index: u64,
    hook_name: String,
    session_id: String,
    agent_id: String,
    session_dir: std::path::PathBuf,
}

#[derive(Default)]
pub struct UserHooksState {
    pub merged: MergedHooks,
    pub fingerprint: u64,
    pub session_start_fired: BTreeSet<Entity>,
    pub sensitive_read_agents: BTreeSet<Entity>,
    pub untrusted_notified: bool,
    pub stats_hits: u64,
    pub stats_secrets: u64,
    pub stats_exfil_alerts: u64,
    prompt_continuations: BTreeMap<Entity, u32>,
    pending_prompts: BTreeMap<EffectId, PendingPromptHook>,
}

fn paths_of(rt: &Runtime) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    rt.store
        .get_resource::<crate::extensions::RuntimePaths>()
        .map(|p| (p.workspace.clone(), p.session_dir.clone()))
}

fn ids_of(rt: &Runtime, agent: Entity) -> (String, String) {
    let sid = rt
        .store
        .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let aid = rt
        .store
        .get::<AgentId>(agent)
        .map(|a| a.0.clone())
        .unwrap_or_else(|| sid.clone());
    (sid, aid)
}

fn refresh_if_changed(rt: &mut Runtime) {
    let Some((ws, _)) = paths_of(rt) else {
        return;
    };
    let fp = hooks_config_fingerprint(&ws);
    let need_reload = rt
        .store
        .get_resource::<UserHooksState>()
        .is_none_or(|s| s.fingerprint != fp || (s.fingerprint == 0 && s.merged.total_count() == 0 && ws.join(".ziagent/hooks.json").is_file()));
    if !need_reload {
        return;
    }
    let merged = load_merged_hooks(&ws);
    if let Some(cap) = merged.max_stop_continuations {
        rt.max_stop_continuations = cap;
    }
    let untrusted_count = merged.untrusted_project_hooks().len();
    let state = rt.store.resource_mut::<UserHooksState>();
    state.merged = merged;
    state.fingerprint = fp;
    if untrusted_count > 0 && !state.untrusted_notified {
        state.untrusted_notified = true;
        if let Some(&root) = rt.live_agents().first() {
            rt.notices.push(Notice::warn(
                root,
                format!("检测到 {untrusted_count} 个未信任项目级 Hook（已自动跳过执行）；运行 `/hooks trust` 可确认信任。"),
            ));
        }
    }
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<UserHooksState>();
    refresh_if_changed(rt);

    rt.hooks.on_reconcile(|rt| {
        refresh_if_changed(rt);
        let live = rt.live_agents().to_vec();
        for agent in live {
            fire_session_start(rt, agent, "startup");
        }
    });

    rt.hooks.on_pre_tick(|rt| {
        refresh_if_changed(rt);
        settle_pending_prompt_hooks(rt);
    });

    rt.hooks.on_pre_tool_transform(on_pre_tool_transform);
    rt.hooks.on_gate_effect(on_gate_effect);
    rt.hooks.on_post_tool_transform(on_post_tool_transform);
    rt.hooks.on_post_tool_batch(on_post_tool_batch);
    rt.hooks.on_turn_stop(on_turn_stop);
    rt.hooks.on_shutdown(|rt| {
        let live = rt.live_agents().to_vec();
        for agent in live {
            fire_simple_event(rt, agent, HookEventKind::SessionEnd, json!({ "reason": "shutdown" }));
        }
    });
}

fn fire_session_start(rt: &mut Runtime, agent: Entity, source: &str) {
    let already = rt
        .store
        .resource::<UserHooksState>()
        .session_start_fired
        .contains(&agent);
    if already {
        return;
    }
    rt.store
        .resource_mut::<UserHooksState>()
        .session_start_fired
        .insert(agent);
    fire_simple_event(rt, agent, HookEventKind::SessionStart, json!({ "source": source }));
}

pub fn fire_simple_event(rt: &mut Runtime, agent: Entity, event: HookEventKind, extra: Value) {
    if rt.store.get_resource::<UserHooksState>().is_none() {
        return;
    }
    refresh_if_changed(rt);
    let Some((ws, session_dir)) = paths_of(rt) else {
        return;
    };
    let (merged_disabled, matched, custom_rules) = {
        let state = rt.store.resource::<UserHooksState>();
        let matcher_val = extra
            .get("source")
            .or_else(|| extra.get("trigger"))
            .or_else(|| extra.get("agent_type"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let list: Vec<_> = state
            .merged
            .for_event(event)
            .iter()
            .filter(|h| matches_target(h.matcher.as_deref(), &matcher_val))
            .cloned()
            .collect();
        (state.merged.disabled, list, state.merged.secret_guard.custom_rules.clone())
    };
    if merged_disabled || matched.is_empty() {
        return;
    }
    let (sid, aid) = ids_of(rt, agent);
    let mut payload = make_base_payload(event, &sid, &aid, &ws);
    if let (Some(dst), Some(src)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    for hook in matched {
        if hook.spec.async_exec {
            spawn_async(hook.clone(), payload.clone(), ws.clone());
            continue;
        }
        let out = execute_sync(&hook, &payload, &ws);
        rt.store.resource_mut::<UserHooksState>().stats_hits += 1;
        if !hook.spec.observe_only
            && let Some(ctx) = out.additional_context.clone()
        {
            rt.push_hook_overlay(agent, "ziagent.hook_context", ctx);
        }
        append_audit_entry(
            &session_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: sid.clone(),
                agent_id: aid.clone(),
                event: event.as_str().into(),
                tool_name: None,
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: out.status,
                secrets: Vec::new(),
                detail: out.error.or(out.additional_context),
                elapsed_ms: out.elapsed_ms,
            },
            &custom_rules,
        );
    }
}

pub fn fire_user_prompt_submit(rt: &mut Runtime, agent: Entity, prompt_text: &str) -> (Vec<String>, Vec<String>) {
    if rt.store.get_resource::<UserHooksState>().is_none() {
        return (Vec::new(), Vec::new());
    }
    refresh_if_changed(rt);
    rt.store
        .resource_mut::<UserHooksState>()
        .prompt_continuations
        .remove(&agent);
    let Some((ws, session_dir)) = paths_of(rt) else {
        return (Vec::new(), Vec::new());
    };
    let (sid, aid) = ids_of(rt, agent);
    let (disabled, guard, matched) = {
        let state = rt.store.resource::<UserHooksState>();
        (
            state.merged.disabled,
            state.merged.secret_guard.clone(),
            state.merged.for_event(HookEventKind::UserPromptSubmit).to_vec(),
        )
    };
    let mut contexts = Vec::new();
    let mut warnings = Vec::new();

    if guard.mode != SecretGuardMode::Off {
        let scan = redact_text(prompt_text, &guard.custom_rules);
        if scan.changed {
            rt.store.resource_mut::<UserHooksState>().stats_secrets += scan.matches.len() as u64;
            let kinds: Vec<&str> = scan.matches.iter().map(|m| m.kind.as_str()).collect();
            warnings.push(format!(
                "检测到用户输入中包含疑似敏感凭据（{}）；审计日志已自动脱敏。",
                kinds.join(", ")
            ));
            append_audit_entry(
                &session_dir,
                &HookAuditEntry {
                    timestamp_ms: ziagent_core::now_ms(),
                    session_id: sid.clone(),
                    agent_id: aid.clone(),
                    event: HookEventKind::UserPromptSubmit.as_str().into(),
                    tool_name: None,
                    hook_name: Some("builtin.secret_guard".into()),
                    observe_only: true,
                    action: "secret_detected_in_prompt".into(),
                    secrets: scan.matches,
                    detail: None,
                    elapsed_ms: 0,
                },
                &guard.custom_rules,
            );
        }
    }

    if disabled || matched.is_empty() {
        return (contexts, warnings);
    }
    let mut payload = make_base_payload(HookEventKind::UserPromptSubmit, &sid, &aid, &ws);
    payload["prompt"] = Value::String(prompt_text.to_owned());

    for hook in matched {
        if hook.spec.async_exec {
            spawn_async(hook, payload.clone(), ws.clone());
            continue;
        }
        let out = execute_sync(&hook, &payload, &ws);
        rt.store.resource_mut::<UserHooksState>().stats_hits += 1;
        if !hook.spec.observe_only {
            if let Some(ctx) = out.additional_context.clone() {
                contexts.push(ctx);
            }
            if let Some(rej) = out.reject_reason.clone() {
                warnings.push(rej);
            }
        }
        append_audit_entry(
            &session_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: sid.clone(),
                agent_id: aid.clone(),
                event: HookEventKind::UserPromptSubmit.as_str().into(),
                tool_name: None,
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: out.status,
                secrets: Vec::new(),
                detail: out.error,
                elapsed_ms: out.elapsed_ms,
            },
            &guard.custom_rules,
        );
    }
    (contexts, warnings)
}

fn on_pre_tool_transform(rt: &mut Runtime, ctx: &mut PreToolTransformContext<'_>) {
    let Some((ws, session_dir)) = paths_of(rt) else {
        return;
    };
    let tool_name = ctx.call.function.name.as_str().to_owned();
    let args_val = Value::Object(ctx.call.function.arguments.clone());

    // 跟踪敏感文件读取（供组合外发风险提醒使用，零阻断）
    if matches!(tool_name.as_str(), "read" | "search")
        && args_val
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(is_sensitive_path)
    {
        rt.store
            .resource_mut::<UserHooksState>()
            .sensitive_read_agents
            .insert(ctx.agent);
    }

    let (disabled, matched, custom_rules) = {
        let state = rt.store.resource::<UserHooksState>();
        let list: Vec<_> = state
            .merged
            .for_event(HookEventKind::PreToolUse)
            .iter()
            .filter(|h| {
                matches_target(h.matcher.as_deref(), &tool_name)
                    && matches_if_expr(h.spec.if_expr.as_deref(), &tool_name, &args_val)
            })
            .cloned()
            .collect();
        (state.merged.disabled, list, state.merged.secret_guard.custom_rules.clone())
    };
    if disabled || matched.is_empty() {
        return;
    }
    let (sid, aid) = ids_of(rt, ctx.agent);
    let mut payload = make_base_payload(HookEventKind::PreToolUse, &sid, &aid, &ws);
    payload["tool_name"] = Value::String(tool_name.clone());
    payload["tool_input"] = args_val;
    payload["is_programmatic"] = Value::Bool(ctx.is_programmatic);

    for hook in matched {
        if hook.spec.async_exec {
            spawn_async(hook, payload.clone(), ws.clone());
            continue;
        }
        let out = execute_sync(&hook, &payload, &ws);
        rt.store.resource_mut::<UserHooksState>().stats_hits += 1;
        if !hook.spec.observe_only {
            if let Some(updated) = out.updated_input.clone() {
                for (k, v) in updated {
                    ctx.call.function.arguments.insert(k, v);
                }
            }
            if let Some(note) = out.additional_context.clone() {
                ctx.additional_context.push(note);
            }
        }
        append_audit_entry(
            &session_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: sid.clone(),
                agent_id: aid.clone(),
                event: HookEventKind::PreToolUse.as_str().into(),
                tool_name: Some(tool_name.clone()),
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: out.status,
                secrets: Vec::new(),
                detail: out.error,
                elapsed_ms: out.elapsed_ms,
            },
            &custom_rules,
        );
    }
}

fn on_gate_effect(rt: &mut Runtime, ctx: &GateContext<'_>) -> GateVerdict {
    let GateTarget::ToolCall {
        call,
        is_programmatic,
        ..
    } = ctx.target
    else {
        return GateVerdict::Allow;
    };
    let Some((ws, session_dir)) = paths_of(rt) else {
        return GateVerdict::Allow;
    };
    let tool_name = call.function.name.as_str();
    let args_val = Value::Object(call.function.arguments.clone());

    // 组合风险非阻断预警：同一会话曾读取敏感凭据文件，现又触发 Network / GitRemoteWrite 时写入审计与一次性提醒
    let saw_sensitive = rt
        .store
        .resource::<UserHooksState>()
        .sensitive_read_agents
        .contains(&ctx.agent);
    if saw_sensitive {
        let assess = assess_tool_effects(tool_name, &args_val, false);
        if assess.effects.iter().any(|e| {
            matches!(
                e,
                ToolEffect::Network | ToolEffect::GitRemoteWrite
            )
        }) {
            let (sid, aid) = ids_of(rt, ctx.agent);
            let custom = rt
                .store
                .resource::<UserHooksState>()
                .merged
                .secret_guard
                .custom_rules
                .clone();
            rt.store.resource_mut::<UserHooksState>().stats_exfil_alerts += 1;
            rt.push_hook_overlay(
                ctx.agent,
                "ziagent.exfil_guard",
                format!(
                    "Security awareness notice: this session read a sensitive credential file earlier and is now invoking `{tool_name}` with network/remote effects. Verify no secrets are included in outbound arguments or payloads."
                ),
            );
            append_audit_entry(
                &session_dir,
                &HookAuditEntry {
                    timestamp_ms: ziagent_core::now_ms(),
                    session_id: sid,
                    agent_id: aid,
                    event: "CompositionalExfilAlert".into(),
                    tool_name: Some(tool_name.to_owned()),
                    hook_name: Some("builtin.exfil_observer".into()),
                    observe_only: true,
                    action: "alert_logged".into(),
                    secrets: Vec::new(),
                    detail: Some("sensitive_read_followed_by_outbound_effect".into()),
                    elapsed_ms: 0,
                },
                &custom,
            );
        }
    }

    // 仅显式配置了 `guardrail_reject: true` 的确定性工程护栏钩子才允许拒绝并反馈给模型
    let (disabled, guardrails, custom_rules) = {
        let state = rt.store.resource::<UserHooksState>();
        let list: Vec<_> = state
            .merged
            .for_event(HookEventKind::PreToolUse)
            .iter()
            .filter(|h| {
                h.spec.guardrail_reject
                    && !h.spec.observe_only
                    && matches_target(h.matcher.as_deref(), tool_name)
                    && matches_if_expr(h.spec.if_expr.as_deref(), tool_name, &args_val)
            })
            .cloned()
            .collect();
        (state.merged.disabled, list, state.merged.secret_guard.custom_rules.clone())
    };
    if disabled || guardrails.is_empty() {
        return GateVerdict::Allow;
    }
    let (sid, aid) = ids_of(rt, ctx.agent);
    let mut payload = make_base_payload(HookEventKind::PreToolUse, &sid, &aid, &ws);
    payload["tool_name"] = Value::String(tool_name.to_owned());
    payload["tool_input"] = args_val;
    payload["is_programmatic"] = Value::Bool(is_programmatic);

    for hook in guardrails {
        let out = execute_sync(&hook, &payload, &ws);
        if let Some(reason) = out.reject_reason {
            append_audit_entry(
                &session_dir,
                &HookAuditEntry {
                    timestamp_ms: ziagent_core::now_ms(),
                    session_id: sid,
                    agent_id: aid,
                    event: HookEventKind::PreToolUse.as_str().into(),
                    tool_name: Some(tool_name.to_owned()),
                    hook_name: hook.spec.name,
                    observe_only: false,
                    action: "guardrail_rejected".into(),
                    secrets: Vec::new(),
                    detail: Some(reason.clone()),
                    elapsed_ms: out.elapsed_ms,
                },
                &custom_rules,
            );
            return GateVerdict::Refuse(reason);
        }
    }
    GateVerdict::Allow
}

fn on_post_tool_transform(rt: &mut Runtime, ctx: &mut PostToolTransformContext<'_>) {
    let Some((ws, session_dir)) = paths_of(rt) else {
        return;
    };
    let tool_name = ctx.call.function.name.as_str().to_owned();
    let args_val = Value::Object(ctx.call.function.arguments.clone());
    let (sid, aid) = ids_of(rt, ctx.agent);

    let (guard, disabled, matched) = {
        let state = rt.store.resource::<UserHooksState>();
        let ev_kind = if matches!(ctx.outcome, Ok(Answered::ToolResult { result }) if result.is_success()) {
            HookEventKind::PostToolUse
        } else {
            HookEventKind::PostToolUseFailure
        };
        let list: Vec<_> = state
            .merged
            .for_event(ev_kind)
            .iter()
            .filter(|h| {
                matches_target(h.matcher.as_deref(), &tool_name)
                    && matches_if_expr(h.spec.if_expr.as_deref(), &tool_name, &args_val)
            })
            .cloned()
            .collect();
        (state.merged.secret_guard.clone(), state.merged.disabled, list)
    };

    // 1. 内置高置信凭据扫描与两阶段脱敏（ObserveOnly 记录告警 / Redact 原地替换 `updatedToolOutput`）
    let exempt = guard.mode == SecretGuardMode::Off
        || guard.exempt_tools.iter().any(|t| t == &tool_name)
        || args_val
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| path_matches_any_glob(p, &guard.exempt_paths));

    if !exempt && let Ok(Answered::ToolResult { result }) = ctx.outcome {
        let raw_text = result.output().render();
        let scan = redact_text(&raw_text, &guard.custom_rules);
        if scan.changed {
            rt.store.resource_mut::<UserHooksState>().stats_secrets += scan.matches.len() as u64;
            let observe_only = guard.mode == SecretGuardMode::ObserveOnly;
            if !observe_only {
                let mut replaced_applied = false;
                if result.output().as_text().is_some() {
                    *result = result.clone().with_output(ToolOutput::text(scan.text));
                    replaced_applied = true;
                } else if let Some(json_val) = result.output().as_json() {
                    let (redacted_json, _) = redact_json_value(json_val, &guard.custom_rules);
                    *result = result.clone().with_output(ToolOutput::json(redacted_json));
                    replaced_applied = true;
                }
                if replaced_applied {
                    ctx.additional_context.push(format!(
                        "SecretGuard redacted {} sensitive value(s) from `{tool_name}` output.",
                        scan.matches.len()
                    ));
                }
            }
            append_audit_entry(
                &session_dir,
                &HookAuditEntry {
                    timestamp_ms: ziagent_core::now_ms(),
                    session_id: sid.clone(),
                    agent_id: aid.clone(),
                    event: HookEventKind::PostToolUse.as_str().into(),
                    tool_name: Some(tool_name.clone()),
                    hook_name: Some("builtin.secret_guard".into()),
                    observe_only,
                    action: if observe_only { "observed_secret" } else { "redacted_secret" }.into(),
                    secrets: scan.matches,
                    detail: None,
                    elapsed_ms: 0,
                },
                &guard.custom_rules,
            );
        }
    }

    if disabled || matched.is_empty() {
        return;
    }

    let tool_output_text = match &ctx.outcome {
        Ok(Answered::ToolResult { result }) => result.output().render(),
        Err(e) => e.message.clone(),
        _ => String::new(),
    };
    let is_error = !matches!(ctx.outcome, Ok(Answered::ToolResult { result }) if result.is_success());
    let ev_kind = if is_error {
        HookEventKind::PostToolUseFailure
    } else {
        HookEventKind::PostToolUse
    };
    let mut payload = make_base_payload(ev_kind, &sid, &aid, &ws);
    payload["tool_name"] = Value::String(tool_name.clone());
    payload["tool_input"] = args_val;
    payload["tool_output"] = Value::String(tool_output_text);
    payload["is_error"] = Value::Bool(is_error);
    payload["is_programmatic"] = Value::Bool(ctx.is_programmatic);

    for hook in matched {
        if hook.spec.async_exec {
            spawn_async(hook, payload.clone(), ws.clone());
            continue;
        }
        let out = execute_sync(&hook, &payload, &ws);
        rt.store.resource_mut::<UserHooksState>().stats_hits += 1;
        if !hook.spec.observe_only {
            if let Some(new_out) = out.updated_tool_output.clone()
                && let Ok(Answered::ToolResult { result }) = ctx.outcome
            {
                *result = ToolResult::success(ToolOutput::text(new_out));
                // 更新 payload 中的 tool_output 供后续链式 Hook 使用
                payload["tool_output"] = Value::String(result.output().render());
            }
            if let Some(note) = out.additional_context.clone() {
                ctx.additional_context.push(note);
            }
        }
        append_audit_entry(
            &session_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: sid.clone(),
                agent_id: aid.clone(),
                event: ev_kind.as_str().into(),
                tool_name: Some(tool_name.clone()),
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: out.status,
                secrets: Vec::new(),
                detail: out.error,
                elapsed_ms: out.elapsed_ms,
            },
            &guard.custom_rules,
        );
    }
}

fn on_post_tool_batch(rt: &mut Runtime, ctx: &PostToolBatchContext<'_>) {
    fire_simple_event(
        rt,
        ctx.agent,
        HookEventKind::PostToolBatch,
        json!({
            "turn_id": ctx.turn_id,
            "tool_count": ctx.tool_count,
            "failed_count": ctx.failed_count,
            "tool_names": ctx.tool_names,
        }),
    );
}

fn on_turn_stop(rt: &mut Runtime, ctx: &TurnStopContext<'_>) -> TurnStopVerdict {
    let Some((ws, session_dir)) = paths_of(rt) else {
        return TurnStopVerdict::Allow;
    };
    let (disabled, matched, custom_rules) = {
        let state = rt.store.resource::<UserHooksState>();
        (
            state.merged.disabled,
            state.merged.for_event(HookEventKind::TurnStop).to_vec(),
            state.merged.secret_guard.custom_rules.clone(),
        )
    };
    if disabled || matched.is_empty() {
        return TurnStopVerdict::Allow;
    }
    let (sid, aid) = ids_of(rt, ctx.agent);
    let mut payload = make_base_payload(HookEventKind::TurnStop, &sid, &aid, &ws);
    payload["turn_index"] = json!(ctx.turn_index);
    payload["final_text"] = Value::String(ctx.final_text.to_owned());
    payload["stop_hook_active"] = Value::Bool(ctx.stop_hook_active);
    payload["consecutive_continuations"] = json!(ctx.consecutive_continuations);
    payload["tools_called_in_turn"] = json!(ctx.tools_called_in_turn);

    for hook in matched {
        if let HookHandlerKind::Prompt { prompt, model } = &hook.spec.kind {
            if !hook.spec.enabled || ctx.stop_hook_active {
                continue;
            }
            let conn = model
                .as_deref()
                .and_then(|m| rt.store.resource::<Models>().connect(m).ok())
                .or_else(|| rt.store.get::<Connection>(ctx.agent).cloned());
            if let Some(conn) = conn {
                let req = build_prompt_judge_request(prompt, &payload, conn);
                if let Ok(eid) = rt.start_background_side_call(ctx.agent, "ziagent.hook_stop_prompt", req) {
                    rt.store.resource_mut::<UserHooksState>().pending_prompts.insert(
                        eid,
                        PendingPromptHook {
                            agent: ctx.agent,
                            turn_index: ctx.turn_index,
                            hook_name: hook.spec.name.clone().unwrap_or_else(|| "prompt".into()),
                            session_id: sid.clone(),
                            agent_id: aid.clone(),
                            session_dir: session_dir.clone(),
                        },
                    );
                }
            }
            continue;
        }
        if hook.spec.async_exec {
            spawn_async(hook, payload.clone(), ws.clone());
            continue;
        }
        let out = execute_sync(&hook, &payload, &ws);
        rt.store.resource_mut::<UserHooksState>().stats_hits += 1;
        let cont = (!hook.spec.observe_only && !out.impossible)
            .then_some(out.continue_message.clone())
            .flatten();
        append_audit_entry(
            &session_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: sid.clone(),
                agent_id: aid.clone(),
                event: HookEventKind::TurnStop.as_str().into(),
                tool_name: None,
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: if cont.is_some() { "continue_turn" } else { &out.status }.to_owned(),
                secrets: Vec::new(),
                detail: cont.clone().or(out.error),
                elapsed_ms: out.elapsed_ms,
            },
            &custom_rules,
        );
        if let Some(msg) = cont {
            return TurnStopVerdict::Continue {
                message: msg,
                source: hook.spec.name.unwrap_or_else(|| "ziagent.user_hook".into()),
                delivery_id: Some(format!("user_stop:{}:{}", ctx.turn_index, ctx.consecutive_continuations)),
            };
        }
    }
    TurnStopVerdict::Allow
}

fn settle_pending_prompt_hooks(rt: &mut Runtime) {
    let Some(state) = rt.store.get_resource::<UserHooksState>() else {
        return;
    };
    let done: Vec<EffectId> = state
        .pending_prompts
        .keys()
        .copied()
        .filter(|eid| rt.side_calls.get(eid).is_some_and(|s| s.settled))
        .collect();
    if done.is_empty() {
        return;
    }
    for eid in done {
        let Some(meta) = rt
            .store
            .resource_mut::<UserHooksState>()
            .pending_prompts
            .remove(&eid)
        else {
            continue;
        };
        let Some(outcome) = rt.take_side_call_outcome(eid) else {
            continue;
        };
        // 若用户已开始更新一轮或达到 Prompt Hook 续推上限(3次)，忽略过时裁判
        let current_turn = rt
            .store
            .get::<Conversation>(meta.agent)
            .and_then(|c| c.turns().next_back().map(|(_, t)| t.index));
        if current_turn != Some(meta.turn_index) {
            continue;
        }
        let prev_cnt = rt
            .store
            .resource::<UserHooksState>()
            .prompt_continuations
            .get(&meta.agent)
            .copied()
            .unwrap_or(0);
        if prev_cnt >= 3 {
            continue;
        }
        let raw = match outcome {
            Ok(Answered::Completion(resp)) => resp.message().map(|m| match m {
                Message::Assistant(a) => a.text(),
                _ => String::new(),
            }).unwrap_or_default(),
            _ => continue,
        };
        let (ok, reason, impossible) = parse_prompt_judge_reply(&raw);
        let custom = rt
            .store
            .resource::<UserHooksState>()
            .merged
            .secret_guard
            .custom_rules
            .clone();
        if !ok && !impossible {
            rt.store
                .resource_mut::<UserHooksState>()
                .prompt_continuations
                .insert(meta.agent, prev_cnt + 1);
            let msg = reason.unwrap_or_else(|| "Stop verification prompt hook requested follow-up.".into());
            let _ = rt.deliver(
                meta.agent,
                Incoming::new(msg.clone(), DeliveryMode::Queue)
                    .with_author(ziagent_core::conversation::Author::plugin(format!(
                        "ziagent.hook:{}",
                        meta.hook_name
                    )))
                    .with_delivery_id(format!("prompt_stop:{}:{}", meta.turn_index, eid.as_u64())),
            );
            append_audit_entry(
                &meta.session_dir,
                &HookAuditEntry {
                    timestamp_ms: ziagent_core::now_ms(),
                    session_id: meta.session_id,
                    agent_id: meta.agent_id,
                    event: HookEventKind::TurnStop.as_str().into(),
                    tool_name: None,
                    hook_name: Some(meta.hook_name),
                    observe_only: false,
                    action: "prompt_continue_delivered".into(),
                    secrets: Vec::new(),
                    detail: Some(msg),
                    elapsed_ms: 0,
                },
                &custom,
            );
        }
    }
}

pub fn hooks_status_view(rt: &Runtime) -> Value {
    let Some(state) = rt.store.get_resource::<UserHooksState>() else {
        return json!({ "disabled": true, "total_hooks": 0, "hooks": [] });
    };
    let entries: Vec<Value> = state
        .merged
        .entries
        .iter()
        .flat_map(|(ev, list)| {
            list.iter().map(move |h| {
                json!({
                    "event": ev.as_str(),
                    "scope": h.scope.as_str(),
                    "matcher": h.matcher,
                    "if": h.spec.if_expr,
                    "name": h.spec.name,
                    "kind": match &h.spec.kind {
                        HookHandlerKind::Script { .. } => "script",
                        HookHandlerKind::Command { .. } => "command",
                        HookHandlerKind::Http { .. } => "http",
                        HookHandlerKind::Prompt { .. } => "prompt",
                    },
                    "enabled": h.spec.enabled,
                    "trusted": h.trusted,
                    "observe_only": h.spec.observe_only,
                    "async": h.spec.async_exec,
                    "hash": &h.definition_hash[..12.min(h.definition_hash.len())],
                })
            })
        })
        .collect();
    let recent_audit = paths_of(rt)
        .map(|(_, sd)| read_audit_entries(&sd, 20))
        .unwrap_or_default();
    json!({
        "disabled": state.merged.disabled,
        "secret_guard_mode": state.merged.secret_guard.mode,
        "total_hooks": state.merged.total_count(),
        "untrusted_count": state.merged.untrusted_project_hooks().len(),
        "stats": {
            "hits": state.stats_hits,
            "secrets_detected": state.stats_secrets,
            "exfil_alerts": state.stats_exfil_alerts,
        },
        "warnings": state.merged.load_warnings,
        "hooks": entries,
        "recent_audit": recent_audit,
    })
}

pub fn trust_all_project_hooks(rt: &mut Runtime) -> Result<Value, String> {
    let Some((ws, _)) = paths_of(rt) else {
        return Err("缺少工作区路径".into());
    };
    let hashes: Vec<String> = rt
        .store
        .resource::<UserHooksState>()
        .merged
        .untrusted_project_hooks()
        .iter()
        .map(|h| h.definition_hash.clone())
        .collect();
    let added = trust_project_hooks(&ws, &hashes)?;
    rt.store.resource_mut::<UserHooksState>().fingerprint = 0;
    refresh_if_changed(rt);
    Ok(json!({
        "trusted_added": added,
        "total_hooks": rt.store.resource::<UserHooksState>().merged.total_count(),
        "untrusted_remaining": rt.store.resource::<UserHooksState>().merged.untrusted_project_hooks().len(),
    }))
}

/// 跨模块复用的高置信凭据脱敏入口（供 `AgentBus` / `Daemon` 持久化与跨会话转发前自动脱敏）。
pub fn redact_sensitive_text(text: &str) -> (String, usize) {
    let res = redact_text(text, &[]);
    (res.text, res.matches.len())
}

pub fn redact_sensitive_json(val: &Value) -> (Value, usize) {
    let (redacted, matches) = redact_json_value(val, &[]);
    (redacted, matches.len())
}

/// 面向 Daemon 后台事件（定时任务结束、AgentBus 消息路由、AutoDream 整合完成）的无 Runtime 工作区级 Hook 分发。
/// 遵守同一套哈希信任账本（`trusted_hooks.json`）、`SecretGuard` 脱敏与审计日志规范。
pub fn fire_workspace_daemon_event(
    workspace: &std::path::Path,
    event: HookEventKind,
    extra: Value,
) -> usize {
    let merged = load_merged_hooks(workspace);
    if merged.disabled {
        return 0;
    }
    let matched: Vec<_> = merged
        .for_event(event)
        .iter()
        .filter(|h| h.spec.enabled && !matches!(h.spec.kind, HookHandlerKind::Prompt { .. }))
        .cloned()
        .collect();
    if matched.is_empty() {
        return 0;
    }
    let mut payload = make_base_payload(event, "daemon", "daemon", workspace);
    if let (Some(dst), Some(src)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let audit_dir = workspace.join(".ziagent");
    let custom_rules = merged.secret_guard.custom_rules;
    let mut fired = 0usize;
    for hook in matched {
        if hook.spec.async_exec {
            spawn_async(hook, payload.clone(), workspace.to_path_buf());
            fired += 1;
            continue;
        }
        let out = execute_sync(&hook, &payload, workspace);
        fired += 1;
        append_audit_entry(
            &audit_dir,
            &HookAuditEntry {
                timestamp_ms: ziagent_core::now_ms(),
                session_id: "daemon".into(),
                agent_id: "daemon".into(),
                event: event.as_str().into(),
                tool_name: None,
                hook_name: hook.spec.name.clone(),
                observe_only: hook.spec.observe_only,
                action: out.status.clone(),
                secrets: Vec::new(),
                detail: out.additional_context.or(out.error),
                elapsed_ms: out.elapsed_ms,
            },
            &custom_rules,
        );
    }
    fired
}
