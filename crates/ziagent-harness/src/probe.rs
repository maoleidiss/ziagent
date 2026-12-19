//! 模型侧只读状态探针（`probe`，延迟能力）：纯 `rt.store` 读取拼装
//! 当前会话的模式/子代理/Bot/事件尾，补上命令面只对用户可见的缺口。
//! 不触发任何命令、不修改状态；LiveSession 本体不可达是结构事实，故只读 store 可达字段。
use crate::extensions::RuntimePaths;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use ziagent_core::tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProbeArgs {
    /// Section: `all` (default), `mode`, `agents`, `bots`, `self`, or `events`.
    section: Option<String>,
    /// For `events`: exclusive cursor (previous `next_after`) to page from.
    after: Option<u64>,
    /// Max events returned for `events` (default 8, cap 64).
    limit: Option<usize>,
}

pub fn install(rt: &mut Runtime) {
    rt.tools.register_stateful(
        "probe",
        "Read-only self-state probe for the current session: current mode combination, subagent views, persistent bot lists, preview-pane acks and RSI state (`self`), and recent session events. Triggering commands (mode switches, compaction, budgets) stays user-side; this only reports state.",
        ToolOptions {
            dynamic: true,
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "capability:probe".into(),
                version: "1".into(),
                side_effect_scope: "read".into(),
                read_only: true,
                concurrency_safe: true,
                ..Default::default()
            }),
            deferred: Some(DeferredTool {
                capability: "probe".into(),
                version: "1".into(),
                load_hint: None,
            }),
            ..Default::default()
        },
        |rt, event, args: ProbeArgs| match probe_handle(rt, &event, args) {
            Ok(val) => Ok(StatefulReply::Immediate(ToolResult::success(
                ToolOutput::json(val),
            ))),
            Err(err) => Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::other(err),
            ))),
        },
    );
}

fn compact_view(v: &Value, keys: &[&str]) -> Value {
    match v.as_object() {
        Some(obj) => {
            let mut out = serde_json::Map::new();
            for k in keys {
                if let Some(val) = obj.get(*k) {
                    out.insert((*k).to_string(), val.clone());
                }
            }
            Value::Object(out)
        }
        None => v.clone(),
    }
}

fn probe_handle(rt: &Runtime, event: &StatefulCall, args: ProbeArgs) -> Result<Value, String> {
    let agent = event.agent;
    let section = args
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    let ctx = crate::bot_evolve::build_runtime_context(rt, agent);
    let mut out = serde_json::Map::new();
    let want = |name: &str| section == "all" || section == name;
    if want("mode") {
        out.insert(
            "mode".into(),
            json!({
                "mode": ctx.get("mode").cloned(),
                "strategy_modes": ctx.get("strategy_modes").cloned(),
                "effort": ctx.get("effort").cloned(),
                "model": ctx.get("model").cloned(),
                "active_goal": ctx.get("active_goal").cloned(),
            }),
        );
    }
    if want("agents") {
        // v185: 只回身份/状态白名单字段——完整 view（含任务契约等）是数 KB 的倾倒，
        // 模型决策只需「谁、什么状态、标题」；细节走 agent(status) 按 id 查。
        let agents: Vec<Value> = crate::agents::views(rt)
            .iter()
            .map(|v| {
                compact_view(
                    v,
                    &["agent_id", "status", "title", "handle", "busy", "parent"],
                )
            })
            .collect();
        out.insert("agents".into(), json!(agents));
    }
    if want("bots") {
        // v185: agents::list_bots 返回的已是紧凑键名清单（scope:name），
        // 直接回字符串数组；累计 token 等账面字段不经此通道给模型。
        out.insert(
            "bots".into(),
            json!({
                "project": crate::agents::list_bots(rt, "project").unwrap_or_default(),
                "global": crate::agents::list_bots(rt, "global").unwrap_or_default(),
            }),
        );
    }
    if want("self") {
        // v19.3 回执面：把「模型看不见的状态」收成一段只读快照——预览 ack（ack 不回时模型
        // 根本不知道客户端是否受理）、RSI（生效技能与最近摩擦），并明列工具上下文真的拿不到的项。
        let preview = rt
            .store
            .get_resource::<crate::desktop_preview::PreviewHost>()
            .map(|host| {
                let last_ack = host.recent_acks.back();
                json!({
                    "pending_directives": host.directives.len(),
                    "open_tabs": host.open_tabs.len(),
                    "latest_seq": host.seq(),
                    "recent_ack_count": host.recent_acks.len(),
                    "last_ack_ok": last_ack.map(|a| a.ok),
                    "last_ack_seq": last_ack.map(|a| a.seq),
                    "last_ack_error": last_ack.and_then(|a| a.error.clone()),
                })
            });
        let rsi = rt
            .store
            .get_resource::<RuntimePaths>()
            .map(|paths| {
                let skills: Vec<Value> = crate::evolution::active_skills_index(&paths.workspace, None, 8)
                    .into_iter()
                    .map(|(n, k, _d)| json!({"name": n, "kind": k}))
                    .collect();
                let status = crate::evolution::list_status(&paths.workspace);
                let friction: Vec<Value> = status
                    .get("recent_friction")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().take(5).cloned().collect())
                    .unwrap_or_default();
                json!({"active_skills": skills, "recent_friction": friction})
            });
        out.insert(
            "self".into(),
            json!({
                "preview": preview,
                "rsi": rsi,
                "not_reachable_from_tool_context": [
                    "compaction_state",
                    "cost_or_token_usage",
                    "remote_delivery_receipts",
                    "bot_or_group_transcripts"
                ]
            }),
        );
    }
    if want("events") {
        let limit = args.limit.unwrap_or(8).min(64);
        let page = match rt
            .store
            .get_resource::<ziagent_runtime::session_log::SessionLog>()
        {
            Some(log) => {
                let sid = rt
                    .store
                    .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
                    .map(|s| s.id.clone())
                    .unwrap_or_else(|| event.agent_id.0.clone());
                match log.read_events(&sid, args.after, limit) {
                    Ok(page) => serde_json::to_value(page)
                        .unwrap_or_else(|e| json!({"error": e.to_string()})),
                    Err(e) => json!({"error": e.to_string()}),
                }
            }
            None => json!({"error": "session log unavailable"}),
        };
        out.insert("events".into(), page);
    }
    if out.is_empty() {
        return Err(format!(
            "unknown probe section `{section}` (all|mode|agents|bots|self|events)"
        ));
    }
    out.insert("unavailable_from_tool_context".into(), json!(["model_catalog", "configured_providers", "session_view_projection"]));
    Ok(Value::Object(out))
}
