//! 模型自驱动延迟唤醒能力（`self_wake`）：受 KAIROS Sleep 启发的受控自主续跑闭环。
//! 特性：
//! - 注册为 `deferred` 工具，按需加载，不污染常驻工具 KV 前缀；
//! - 睡眠期不占用工作区/不标 `background_work`，会话保持平静空闲，到期通过 `rt.schedule_wake` 唤醒；
//! - 零 Token QuickJS 前置条件（`condition_script`）：条件为假时不唤醒模型（0 Token 消耗）；
//! - 用户主权优先：用户新输入或点 Stop 立即抢占取消所有临时 `SelfWake`；
//! - 双限流：单连续链 ≤ 20 次且每小时滑动窗口 ≤ 12 次，防止夜间失控烧钱；
//! - 支持 `silent_if_noop`：模型在自唤醒回合检查无事可做时可调 `action="noop"` 静默收口。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;
use tokio::task::AbortHandle;
use ziagent_core::conversation::Author;
use ziagent_core::tool::{ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

pub const MIN_WAKE_DELAY_SECS: u64 = 5;
pub const MAX_WAKE_DELAY_SECS: u64 = 1_800;
pub const CACHE_WARM_ADVISORY_SECS: u64 = 240;
pub const MAX_HOURLY_FIRES: usize = 12;
pub const MAX_CHAIN_FIRES: u32 = 20;
pub const MAX_FIRES_PER_WAKE: u32 = 10;
const HOUR_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelfWakeAction {
    #[default]
    Schedule,
    Cancel,
    Status,
    Noop,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelfWakeArgs {
    /// Action: `schedule` (default), `cancel`, `status`, or `noop` (mark current self-wake turn as silent no-op).
    #[serde(default)]
    pub action: SelfWakeAction,
    /// Delay in seconds before waking (5..=1800; for >30m or durable cron across restarts use `manage_schedules`).
    #[serde(default)]
    pub delay_secs: Option<u64>,
    /// Concise goal/check to perform when woken up.
    #[serde(default)]
    pub reason: Option<String>,
    /// Optional identifier for replacing or cancelling a wake.
    #[serde(default)]
    pub wake_id: Option<String>,
    /// Max repeated fires for this wake (1..=10, default 1).
    #[serde(default)]
    pub max_fires: Option<u32>,
    /// When true (default), prompt instructs model to call `action="noop"` silently if nothing requires action.
    #[serde(default)]
    pub silent_if_noop: Option<bool>,
    /// Optional zero-token QuickJS predicate `(event) => boolean | { wake: boolean }` evaluated before waking the model.
    #[serde(default)]
    pub condition_script: Option<String>,
    /// When false (default), any subsequent user prompt preempts and cancels this wake.
    #[serde(default)]
    pub persist_across_user_input: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSelfWake {
    pub wake_id: String,
    pub due_ms: u64,
    pub delay_secs: u64,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition_script: Option<String>,
    pub max_fires: u32,
    pub fired_count: u32,
    pub silent_if_noop: bool,
    pub persist_across_user_input: bool,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfWakeState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingSelfWake>,
    #[serde(default)]
    pub hourly_fires_ms: Vec<u64>,
    #[serde(default)]
    pub chain_fires: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_self_wake_turn: Option<u64>,
    #[serde(default)]
    pub noop_turns: BTreeSet<u64>,
    #[serde(default)]
    pub zero_token_skips: u64,
}

#[derive(Default)]
struct SelfWakeTimers(HashMap<Entity, AbortHandle>);

#[derive(Default)]
struct SelfWakeInstalled;

fn now_ms() -> u64 {
    ziagent_core::now_ms()
}

fn prune_hourly(fires: &mut Vec<u64>, now: u64) {
    fires.retain(|&ts| now.saturating_sub(ts) < HOUR_MS);
}

fn read_git_head_short(workspace: &Path) -> Option<String> {
    let head = workspace
        .ancestors()
        .find(|p| p.join(".git").exists())?
        .join(".git")
        .join("HEAD");
    let raw = std::fs::read_to_string(head).ok()?;
    let trimmed = raw.trim();
    Some(
        trimmed
            .strip_prefix("ref: refs/heads/")
            .unwrap_or(trimmed)
            .chars()
            .take(64)
            .collect(),
    )
}

fn cancel_timer_only(rt: &mut Runtime, agent: Entity) {
    if rt.store.get_resource::<SelfWakeTimers>().is_some()
        && let Some(handle) = rt.store.resource_mut::<SelfWakeTimers>().0.remove(&agent)
    {
        handle.abort();
    }
}

fn arm_timer(rt: &mut Runtime, agent: Entity, delay_secs: u64) {
    cancel_timer_only(rt, agent);
    let handle = rt.schedule_wake(Duration::from_secs(delay_secs.max(1)));
    rt.store.init_resource::<SelfWakeTimers>();
    rt.store.resource_mut::<SelfWakeTimers>().0.insert(agent, handle);
}

/// 当用户提交新输入或发送打断消息时，立即抢占取消所有临时（非持久）SelfWake，并重置连续链计数。
pub fn cancel_transient_on_user_input(rt: &mut Runtime, agent: Entity) {
    let mut cancelled = false;
    if let Some(state) = rt.store.get_mut::<SelfWakeState>(agent) {
        state.chain_fires = 0;
        if let Some(ref pending) = state.pending
            && !pending.persist_across_user_input
        {
            state.pending = None;
            cancelled = true;
        }
        ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
    }
    if cancelled {
        cancel_timer_only(rt, agent);
    }
}

pub fn is_noop_turn(rt: &Runtime, agent: Entity, turn_index: u64) -> bool {
    rt.store
        .get::<SelfWakeState>(agent)
        .is_some_and(|s| s.noop_turns.contains(&turn_index))
}

pub fn pending_summary(rt: &Runtime, agent: Entity) -> Option<String> {
    rt.store
        .get::<SelfWakeState>(agent)
        .and_then(|s| s.pending.as_ref())
        .map(|p| format!("{} ({}s: {})", p.wake_id, p.delay_secs, p.reason))
}

pub(crate) fn install(rt: &mut Runtime) {
    if rt.store.get_resource::<SelfWakeInstalled>().is_none() {
        rt.store.insert_resource(SelfWakeInstalled);
        rt.store.init_resource::<SelfWakeTimers>();
        rt.store.register_saved_component::<SelfWakeState>(
            "ziagent_harness::self_wake::SelfWakeState",
            ForkRule::Never,
        );
        rt.hooks.on_pre_tick(drive_due_self_wakes);
        rt.hooks.on_stop(|rt, agent| {
            cancel_transient_on_user_input(rt, agent);
        });
    }

    if rt
        .store
        .get_resource::<crate::capabilities::Capabilities>()
        .is_some()
    {
        rt.store
            .resource_mut::<crate::capabilities::Capabilities>()
            .register_native(
                crate::capabilities::CapabilityDescriptor {
                    name: "self_wake".into(),
                    kind: "native".into(),
                    description: "Schedule short delayed self-wake continuations (5–1800s) with optional zero-token QuickJS condition_script, automatic user preemption, 12/h rate limit, and silent_if_noop."
                        .into(),
                    source: "ziagent.builtin".into(),
                },
                "self_wake".into(),
            );
    }

    let opts = ToolOptions {
        dynamic: true,
        footprint: Some(Touches::Independent),
        metadata: Some(ToolMetadata {
            source: "capability:self_wake".into(),
            version: "1".into(),
            side_effect_scope: "runtime".into(),
            read_only: false,
            concurrency_safe: true,
            ..Default::default()
        }),
        deferred: Some(DeferredTool {
            capability: "self_wake".into(),
            version: "1".into(),
            load_hint: None,
        }),
        ..Default::default()
    };

    rt.tools.register_stateful(
        "self_wake",
        "Schedule a controlled short-term self-wake continuation (`delay_secs`: 5..=1800) so the agent can sleep cleanly without polling, optionally gate wakeups with a zero-token QuickJS `condition_script`, or call `action=\"noop\"` silently when a check finds nothing to do. Automatically yields to new user prompts and enforces a 12/hour safety cap; for >30m or durable cross-restart jobs use `manage_schedules`.",
        opts,
        |rt, call_ctx, args: SelfWakeArgs| match handle_self_wake(rt, &call_ctx, &args) {
            Ok(val) => Ok(StatefulReply::Immediate(ToolResult::success(
                ToolOutput::json(val),
            ))),
            Err(msg) => Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::invalid_args(msg),
            ))),
        },
    );
}

fn handle_self_wake(
    rt: &mut Runtime,
    call_ctx: &StatefulCall,
    args: &SelfWakeArgs,
) -> Result<Value, String> {
    let agent = call_ctx.agent;
    let now = now_ms();

    match args.action {
        SelfWakeAction::Status => {
            let mut st = rt
                .store
                .get::<SelfWakeState>(agent)
                .cloned()
                .unwrap_or_default();
            prune_hourly(&mut st.hourly_fires_ms, now);
            let remaining = MAX_HOURLY_FIRES.saturating_sub(st.hourly_fires_ms.len());
            Ok(json!({
                "ok": true,
                "pending": st.pending,
                "hourly_fires_used": st.hourly_fires_ms.len(),
                "hourly_fires_remaining": remaining,
                "chain_fires": st.chain_fires,
                "zero_token_skips": st.zero_token_skips,
                "last_self_wake_turn": st.last_self_wake_turn,
            }))
        }
        SelfWakeAction::Cancel => {
            let mut st = rt
                .store
                .get::<SelfWakeState>(agent)
                .cloned()
                .unwrap_or_default();
            let prev = st.pending.take();
            if let Some(ref req_id) = args.wake_id
                && let Some(ref p) = prev
                && p.wake_id != *req_id
            {
                st.pending = prev;
                return Ok(json!({
                    "ok": true,
                    "cancelled": false,
                    "message": format!("no pending self_wake matching id `{req_id}`")
                }));
            }
            rt.store.insert(agent, st);
            ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
            cancel_timer_only(rt, agent);
            Ok(json!({
                "ok": true,
                "cancelled": prev.is_some(),
                "previous": prev.map(|p| p.wake_id),
            }))
        }
        SelfWakeAction::Noop => {
            let cur_turn = rt
                .store
                .get::<Conversation>(agent)
                .and_then(|c| c.turns().next_back().map(|(_, t)| t.index))
                .unwrap_or(0);
            let mut st = rt
                .store
                .get::<SelfWakeState>(agent)
                .cloned()
                .unwrap_or_default();
            st.noop_turns.insert(cur_turn);
            while st.noop_turns.len() > 64 {
                if let Some(&oldest) = st.noop_turns.first() {
                    st.noop_turns.remove(&oldest);
                } else {
                    break;
                }
            }
            rt.store.insert(agent, st);
            ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
            Ok(json!({
                "ok": true,
                "noop_recorded_turn": cur_turn,
                "silent": true,
            }))
        }
        SelfWakeAction::Schedule => {
            let delay_secs = args.delay_secs.unwrap_or(60);
            if delay_secs < MIN_WAKE_DELAY_SECS {
                return Err(format!(
                    "delay_secs ({delay_secs}) must be >= {MIN_WAKE_DELAY_SECS}s"
                ));
            }
            if delay_secs > MAX_WAKE_DELAY_SECS {
                return Err(format!(
                    "delay_secs ({delay_secs}s) exceeds {MAX_WAKE_DELAY_SECS}s limit; use `manage_schedules` for durable multi-hour or cron tasks across restarts"
                ));
            }
            let reason = args
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "`reason` is required when scheduling a self_wake".to_owned())?
                .to_owned();
            if let Some(ref script) = args.condition_script {
                // 预编译校验 condition_script 语法，避免休眠后才暴露 SyntaxError
                crate::script_engine::eval_hook_js(
                    script,
                    &json!({
                        "wake_id": args.wake_id.as_deref().unwrap_or("preview"),
                        "reason": reason,
                        "fired_count": 0,
                        "delay_secs": delay_secs,
                        "dry_run": true,
                    }),
                    200,
                )
                .map_err(|e| format!("invalid `condition_script`: {e}"))?;
            }

            let mut st = rt
                .store
                .get::<SelfWakeState>(agent)
                .cloned()
                .unwrap_or_default();
            prune_hourly(&mut st.hourly_fires_ms, now);
            if st.hourly_fires_ms.len() >= MAX_HOURLY_FIRES {
                return Err(format!(
                    "hourly self_wake limit reached ({MAX_HOURLY_FIRES}/hour); wait for window reset or defer to user"
                ));
            }
            if st.chain_fires >= MAX_CHAIN_FIRES {
                return Err(format!(
                    "consecutive self_wake chain limit reached ({MAX_CHAIN_FIRES}); ask user before continuing further"
                ));
            }

            let wake_id = args
                .wake_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("wake-{}", now % 1_000_000));
            let max_fires = args.max_fires.unwrap_or(1).clamp(1, MAX_FIRES_PER_WAKE);
            let pending = PendingSelfWake {
                wake_id: wake_id.clone(),
                due_ms: now.saturating_add(delay_secs.saturating_mul(1000)),
                delay_secs,
                reason,
                condition_script: args.condition_script.clone(),
                max_fires,
                fired_count: 0,
                silent_if_noop: args.silent_if_noop.unwrap_or(true),
                persist_across_user_input: args.persist_across_user_input.unwrap_or(false),
            };
            st.pending = Some(pending.clone());
            let remaining = MAX_HOURLY_FIRES.saturating_sub(st.hourly_fires_ms.len());
            rt.store.insert(agent, st);
            ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
            arm_timer(rt, agent, delay_secs);

            let cache_advisory = (delay_secs > CACHE_WARM_ADVISORY_SECS).then_some(
                "delay exceeds ~4m; prompt cache may go cold before wakeup, which is fine if intentional",
            );
            Ok(json!({
                "ok": true,
                "scheduled": pending,
                "hourly_fires_remaining": remaining,
                "preempted_on_user_input": !pending.persist_across_user_input,
                "cache_advisory": cache_advisory,
            }))
        }
    }
}

fn evaluate_condition(rt: &Runtime, wake: &PendingSelfWake) -> Result<bool, String> {
    let Some(ref script) = wake.condition_script else {
        return Ok(true);
    };
    let ws = rt
        .store
        .get_resource::<crate::extensions::RuntimePaths>()
        .map(|p| p.workspace.clone());
    let git_head = ws.as_deref().and_then(read_git_head_short);
    let event = json!({
        "wake_id": wake.wake_id,
        "reason": wake.reason,
        "fired_count": wake.fired_count,
        "max_fires": wake.max_fires,
        "delay_secs": wake.delay_secs,
        "workspace": ws.map(|p| p.display().to_string()),
        "git_head": git_head,
        "now_ms": now_ms(),
        "dry_run": false,
    });
    let val = crate::script_engine::eval_hook_js(script, &event, 300)?;
    match val {
        Value::Bool(b) => Ok(b),
        Value::Null => Ok(false),
        Value::Object(ref obj) => Ok(obj.get("wake").and_then(Value::as_bool).unwrap_or(true)),
        _ => Ok(true),
    }
}

fn drive_due_self_wakes(rt: &mut Runtime) {
    let now = now_ms();
    let agents: Vec<Entity> = rt.store.entities_with::<SelfWakeState>();
    for agent in agents {
        if rt.turns.contains_key(&agent) || crate::agents::busy_for(rt, agent) {
            continue;
        }
        let Some(mut st) = rt.store.get::<SelfWakeState>(agent).cloned() else {
            continue;
        };
        let Some(mut pending) = st.pending.clone() else {
            continue;
        };
        if pending.due_ms > now {
            continue;
        }

        // 若因预算或系统停止导致上次停止，则不自动续睡
        if rt
            .store
            .get::<RunState>(agent)
            .is_some_and(|r| r.0.status == RunStatus::Failed)
        {
            st.pending = None;
            rt.store.insert(agent, st);
            ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
            continue;
        }

        prune_hourly(&mut st.hourly_fires_ms, now);
        if st.hourly_fires_ms.len() >= MAX_HOURLY_FIRES || st.chain_fires >= MAX_CHAIN_FIRES {
            st.pending = None;
            rt.store.insert(agent, st);
            ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
            rt.notices.push(Notice::warn(
                agent,
                format!(
                    "已拦截自唤醒 `{}`：达到每小时({MAX_HOURLY_FIRES})或连续链({MAX_CHAIN_FIRES})上限",
                    pending.wake_id
                ),
            ));
            continue;
        }

        match evaluate_condition(rt, &pending) {
            Ok(false) => {
                // 零 Token 门控拦截：不唤醒模型
                st.zero_token_skips += 1;
                pending.fired_count += 1;
                if pending.fired_count < pending.max_fires {
                    pending.due_ms = now.saturating_add(pending.delay_secs.saturating_mul(1000));
                    let delay = pending.delay_secs;
                    st.pending = Some(pending);
                    rt.store.insert(agent, st);
                    ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
                    arm_timer(rt, agent, delay);
                } else {
                    st.pending = None;
                    rt.store.insert(agent, st);
                    ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
                }
                continue;
            }
            Err(err) => {
                st.pending = None;
                rt.store.insert(agent, st);
                ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
                rt.notices.push(Notice::warn(
                    agent,
                    format!("SelfWake 条件脚本失败，已停止本次唤醒：{err}"),
                ));
                continue;
            }
            Ok(true) => {}
        }

        pending.fired_count += 1;
        st.hourly_fires_ms.push(now);
        st.chain_fires += 1;
        let next_turn_est = rt
            .store
            .get::<Conversation>(agent)
            .and_then(|c| c.turns().next_back().map(|(_, t)| t.index + 1))
            .unwrap_or(1);
        st.last_self_wake_turn = Some(next_turn_est);

        let reschedule_secs = if pending.fired_count < pending.max_fires {
            pending.due_ms = now.saturating_add(pending.delay_secs.saturating_mul(1000));
            let d = pending.delay_secs;
            st.pending = Some(pending.clone());
            Some(d)
        } else {
            st.pending = None;
            None
        };
        rt.store.insert(agent, st);
        ziagent_runtime::session_log::save_component::<SelfWakeState>(&rt.store, agent);
        if let Some(delay) = reschedule_secs {
            arm_timer(rt, agent, delay);
        } else {
            cancel_timer_only(rt, agent);
        }

        let silent_hint = if pending.silent_if_noop {
            "\n\n[If nothing requires action after checking, call `self_wake(action=\"noop\")` and respond concisely.]"
        } else {
            ""
        };
        let prompt = format!(
            "<self_wake id=\"{}\" fire=\"{}/{}\" silent_if_noop=\"{}\">\n{}\n</self_wake>{}",
            pending.wake_id,
            pending.fired_count,
            pending.max_fires,
            pending.silent_if_noop,
            pending.reason,
            silent_hint,
        );
        let msg = Incoming::new(prompt, DeliveryMode::Queue)
            .literal()
            .with_author(Author::plugin("ziagent.self_wake"))
            .with_delivery_id(format!(
                "self_wake:{}:{}",
                pending.wake_id, pending.fired_count
            ));
        if let Err(err) = rt.deliver(agent, msg) {
            rt.notices
                .push(Notice::warn(agent, format!("SelfWake 投递失败：{err}")));
        }
    }
}
