//! Run 所有权、共享根预算、计量、事件账本与大产物溢出。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ziagent_core::completion::Usage;
use ziagent_core::conversation::TurnEnd;
use ziagent_core::effect::{Answered, Disposition, EffectId, ExecutionRef, ToolTiming};
use ziagent_core::error::{ErrorKind, ErrorReport};
use ziagent_core::execution::{ArtifactRef, EventEnvelope, Failure, FailureCode};
pub use ziagent_core::execution::{RunBudget, RunSnapshot, RunStatus};
use ziagent_core::message::ToolResultContent;
use ziagent_core::now_ms;
use ziagent_core::tool::{ToolResult, ToolResultContext};

use crate::agent::{AgentId, Conversation, LiveAgents, SpawnedBy};
use crate::effects::RuntimeInstance;
use crate::engine::Runtime;
use crate::session_log::{SessionIdentity, SessionLog, SessionStore, save_component};
use crate::store::{Entity, EntityStore};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunState(pub RunSnapshot);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunPolicy(pub RunBudget);

/// 宿主的临时默认值。显式会话预算优先，默认值随宿主退出丢弃。
#[derive(Clone, Debug)]
pub struct DefaultRunPolicy(pub RunBudget);

#[derive(Clone, Debug)]
pub struct OperationContext(pub ExecutionRef);

#[derive(Clone, Debug)]
pub struct ResultStorage {
    pub inline_threshold: usize,
}

impl Default for ResultStorage {
    fn default() -> Self {
        Self {
            inline_threshold: 32 * 1024,
        }
    }
}

#[derive(Clone)]
struct Account {
    owner: Entity,
    run_id: String,
    model: bool,
    tool: bool,
    usage: Option<Usage>,
}

type Counts = (u64, u64, u64, bool, bool);

#[derive(Default)]
pub(crate) struct Accounting {
    ops: BTreeMap<EffectId, Account>,
    baselines: BTreeMap<Entity, Counts>,
}

/// 扩展补充尚未完成的报告/交接工作；普通脱离前台的 Job 不阻止 Run 结束。
pub struct RunWorkProbe(pub Arc<dyn Fn(&Runtime, Entity) -> bool + Send + Sync>);

impl Default for RunWorkProbe {
    fn default() -> Self {
        Self(Arc::new(busy))
    }
}

pub fn busy(rt: &Runtime, root: Entity) -> bool {
    LiveAgents::subtree_any(&rt.store, root, |agent| rt.is_agent_busy(agent))
}

pub fn owner(store: &EntityStore, mut agent: Entity) -> Option<Entity> {
    let mut found = None;
    loop {
        if store
            .get::<RunState>(agent)
            .is_some_and(|r| r.0.status == RunStatus::Running)
        {
            found = Some(agent);
        }
        match store.get::<SpawnedBy>(agent) {
            Some(parent) => agent = parent.parent(),
            None => return found,
        }
    }
}

pub fn root_of(store: &EntityStore, mut agent: Entity) -> Entity {
    while let Some(parent) = store.get::<SpawnedBy>(agent) {
        agent = parent.parent();
    }
    agent
}

pub fn begin(rt: &mut Runtime, agent: Entity, title: &str) -> Result<String, ErrorReport> {
    if rt
        .store
        .get::<RunState>(agent)
        .is_some_and(|r| r.0.status == RunStatus::Running)
    {
        return Err(ErrorReport::new(ErrorKind::Denied, "上一 Run 尚未结束").with_code("run_busy"));
    }
    let budget = rt
        .store
        .get::<RunPolicy>(agent)
        .map(|p| &p.0)
        .or_else(|| rt.store.get::<DefaultRunPolicy>(agent).map(|p| &p.0))
        .cloned()
        .unwrap_or_default();
    budget.validate()?;
    let agent_id = rt
        .store
        .get::<AgentId>(agent)
        .ok_or_else(|| ErrorReport::new(ErrorKind::Request, "Agent 不存在"))?
        .0
        .clone();
    let snapshot = RunSnapshot {
        schema_version: 1,
        id: uuid::Uuid::new_v4().to_string(),
        runtime_id: rt.store.resource::<RuntimeInstance>().0.clone(),
        owner_agent_id: agent_id.clone(),
        title: title
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(42)
            .collect(),
        status: RunStatus::Running,
        budget,
        started_ms: now_ms(),
        ended_ms: None,
        model_calls: 0,
        tool_calls: 0,
        tokens: None,
        usage_incomplete: false,
        failure: None,
    };
    rt.accounting.ops.retain(|_, a| a.owner != agent);
    rt.accounting.baselines.remove(&agent);
    let id = snapshot.id.clone();
    emit(
        &rt.store,
        "run.started",
        None,
        Some(id.clone()),
        Some(agent_id),
        json!(&snapshot),
    );
    rt.store.insert(agent, RunState(snapshot));
    save_component::<RunState>(&rt.store, agent);
    Ok(id)
}

pub fn resume(rt: &mut Runtime, root: Entity) -> Result<(), ErrorReport> {
    let Some(mut snapshot) = rt.store.get::<RunState>(root).map(|r| r.0.clone()) else {
        return Ok(());
    };
    if snapshot.status != RunStatus::Interrupted {
        begin(rt, root, "处理已保存的交接任务")?;
        return Ok(());
    }
    rt.accounting.baselines.insert(
        root,
        (
            snapshot.model_calls,
            snapshot.tool_calls,
            snapshot.tokens.unwrap_or(0),
            snapshot.usage_incomplete,
            snapshot.tokens.is_some(),
        ),
    );
    // 扣除离线中断期间的墙钟停机时间，防止进程重启后 `timeout_secs` 立刻误超时。
    if let Some(ended) = snapshot.ended_ms {
        let offline = now_ms().saturating_sub(ended);
        snapshot.started_ms = snapshot.started_ms.saturating_add(offline);
    }
    snapshot.status = RunStatus::Running;
    snapshot.runtime_id = rt.store.resource::<RuntimeInstance>().0.clone();
    snapshot.ended_ms = None;
    emit(
        &rt.store,
        "run.resumed",
        None,
        Some(snapshot.id.clone()),
        Some(snapshot.owner_agent_id.clone()),
        json!(&snapshot),
    );
    rt.store.insert(root, RunState(snapshot));
    save_component::<RunState>(&rt.store, root);
    Ok(())
}

pub fn recover(rt: &mut Runtime) {
    let invalid = rt
        .store
        .entities_with::<RunState>()
        .into_iter()
        .filter_map(|e| rt.store.get::<RunState>(e))
        .any(|run| {
            run.0.schema_version != 1
                || uuid::Uuid::parse_str(&run.0.id).is_err()
                || uuid::Uuid::parse_str(&run.0.runtime_id).is_err()
                || run.0.budget.validate().is_err()
        })
        || rt
            .store
            .entities_with::<RunPolicy>()
            .into_iter()
            .filter_map(|e| rt.store.get::<RunPolicy>(e))
            .any(|policy| policy.0.validate().is_err());
    if invalid {
        if let Some(log) = rt.store.get_resource::<SessionLog>() {
            log.fail("Run 版本、身份或预算无效；保留原始保存值");
        }
        return;
    }
    let roots: Vec<Entity> = rt
        .store
        .entities_with::<RunState>()
        .into_iter()
        .filter(|&e| {
            rt.store
                .get::<RunState>(e)
                .is_some_and(|r| r.0.status == RunStatus::Running)
        })
        .collect();
    for root in roots {
        let snapshot = {
            let run = rt.store.get_mut::<RunState>(root).unwrap();
            run.0.status = RunStatus::Interrupted;
            run.0.ended_ms = Some(now_ms());
            run.0.clone()
        };
        emit(
            &rt.store,
            "run.interrupted",
            None,
            Some(snapshot.id.clone()),
            Some(snapshot.owner_agent_id.clone()),
            json!(snapshot),
        );
        save_component::<RunState>(&rt.store, root);
    }
}

pub fn build_execution_ref(
    store: &EntityStore,
    agent: Entity,
    operation_id: EffectId,
    parent_operation_id: Option<EffectId>,
    turn_index: Option<u64>,
    batch_reply: Option<ziagent_core::conversation::MessageId>,
    is_model: bool,
    inherited: Option<&ExecutionRef>,
) -> Option<ExecutionRef> {
    let identity = store.get_resource::<SessionIdentity>()?;
    let agent_id = store.get::<AgentId>(agent).map(|id| id.0.clone());
    let run_id = owner(store, agent)
        .and_then(|o| store.get::<RunState>(o))
        .map(|r| r.0.id.clone());
    let runtime_id = store.resource::<RuntimeInstance>().0.clone();
    let batch_id = inherited.and_then(|p| p.batch_id.clone()).or_else(|| {
        batch_reply.map(|reply| {
            format!(
                "batch:{}:{}:{}",
                identity.id,
                agent_id.as_deref().unwrap_or_default(),
                reply
            )
        })
    });
    let model_turn_id = inherited.and_then(|p| p.model_turn_id.clone()).or_else(|| {
        let id = if is_model {
            Some(operation_id)
        } else {
            parent_operation_id
        };
        id.map(|id| format!("turn:{runtime_id}:{}", id.as_u64()))
    });
    Some(ExecutionRef {
        session_id: identity.id.clone(),
        runtime_id,
        run_id,
        batch_id,
        model_turn_id,
        agent_id,
        turn_index: turn_index.or_else(|| inherited.and_then(|p| p.turn_index)),
        operation_id,
        parent_operation_id,
    })
}

/// 轻量级预检：流式预派发只读工具前检查是否会越过根 Run 预算上限（不修改状态，不记账）。
pub fn precheck_tool_budget(rt: &Runtime, agent: Entity, extra_pending: u64) -> bool {
    let Some(root) = owner(&rt.store, agent) else {
        return true;
    };
    let Some(run) = rt.store.get::<RunState>(root).map(|r| &r.0) else {
        return true;
    };
    if run.failure.as_ref().is_some_and(|e| {
        matches!(
            e.code,
            FailureCode::BudgetExhausted | FailureCode::UsageUnknown
        )
    }) {
        return false;
    }
    if run.budget.timeout_secs.is_some_and(|seconds| {
        now_ms().saturating_sub(run.started_ms) >= seconds.saturating_mul(1000)
    }) {
        return false;
    }
    if run
        .budget
        .max_tool_calls
        .is_some_and(|n| run.tool_calls.saturating_add(extra_pending) >= n)
    {
        return false;
    }
    true
}

/// 准入并校核共享根 Run 预算；若超限直接记录 Failure 并返回拒绝错误。
pub fn admit_operation(
    rt: &mut Runtime,
    agent: Entity,
    operation_id: EffectId,
    execution: Option<&ExecutionRef>,
    is_model: bool,
    tool_name: Option<&str>,
) -> Result<(), ErrorReport> {
    if owner(&rt.store, agent).is_none() {
        let root = root_of(&rt.store, agent);
        if rt.store.get::<RunState>(root).is_some() {
            resume(rt, root)?;
        }
    }
    let Some(root) = owner(&rt.store, agent) else {
        return Ok(());
    };
    meter(rt);
    let refusal = {
        let run = &rt.store.get::<RunState>(root).unwrap().0;
        if run.failure.as_ref().is_some_and(|e| {
            matches!(
                e.code,
                FailureCode::BudgetExhausted | FailureCode::UsageUnknown
            )
        }) {
            Some(("budget_exhausted", "Run 预算已停止后续调用"))
        } else if run.budget.timeout_secs.is_some_and(|seconds| {
            now_ms().saturating_sub(run.started_ms) >= seconds.saturating_mul(1000)
        }) {
            Some(("budget_exhausted", "Run 时限已到"))
        } else if is_model
            && run
                .budget
                .max_model_calls
                .is_some_and(|n| run.model_calls >= n)
            || tool_name.is_some()
                && run
                    .budget
                    .max_tool_calls
                    .is_some_and(|n| run.tool_calls >= n)
        {
            Some(("budget_exhausted", "Run 调用预算已用完"))
        } else if is_model
            && run
                .budget
                .max_tokens
                .is_some_and(|n| run.tokens.is_some_and(|t| t >= n))
        {
            Some(("budget_exhausted", "Run Token 预算已用完"))
        } else if is_model
            && run.budget.max_tokens.is_some()
            && run.model_calls > 0
            && run.usage_incomplete
        {
            Some(("usage_unknown", "已设置 Token 上限，但现有请求用量无法核验"))
        } else {
            None
        }
    };
    if let Some((code, message)) = refusal {
        let report = ErrorReport::new(ErrorKind::Denied, message)
            .with_code(code)
            .refused();
        let failure = Failure::from_report(&report, execution.cloned());
        if let Some(run) = rt.store.get_mut::<RunState>(root)
            && run.0.failure.is_none()
        {
            run.0.failure = Some(failure);
        }
        return Err(report);
    }

    emit(
        &rt.store,
        "operation.admitted",
        execution.cloned(),
        None,
        None,
        json!({"family": if is_model { "completion" } else { "tool_call" }, "tool": tool_name}),
    );
    let run_id = rt.store.get::<RunState>(root).unwrap().0.id.clone();
    let first = !rt.accounting.ops.contains_key(&operation_id);
    rt.accounting.ops.insert(
        operation_id,
        Account {
            owner: root,
            run_id,
            model: is_model,
            tool: tool_name.is_some(),
            usage: None,
        },
    );
    if first {
        emit(
            &rt.store,
            "operation.started",
            execution.cloned(),
            None,
            None,
            json!({"family": if is_model { "completion" } else { "tool_call" }}),
        );
    }
    meter(rt);
    Ok(())
}

pub fn update_usage(rt: &mut Runtime, operation_id: EffectId, usage: Usage) {
    if let Some(acct) = rt.accounting.ops.get_mut(&operation_id) {
        acct.usage = Some(usage);
    }
    meter(rt);
}

pub fn meter(rt: &mut Runtime) {
    let mut totals = rt.accounting.baselines.clone();
    for account in rt.accounting.ops.values() {
        let Some(run) = rt.store.get::<RunState>(account.owner) else {
            continue;
        };
        if account.run_id != run.0.id {
            continue;
        }
        let total = totals.entry(account.owner).or_default();
        total.0 += u64::from(account.model);
        total.1 += u64::from(account.tool);
        if account.model {
            match account.usage.and_then(|u| {
                u.total_tokens
                    .or_else(|| Some(u.input_tokens?.saturating_add(u.output_tokens?)))
            }) {
                Some(tokens) => {
                    total.2 = total.2.saturating_add(tokens);
                    total.4 = true;
                }
                None => total.3 = true,
            }
            total.3 |= account.usage.is_none_or(|u| !u.tokens_complete());
        }
    }
    for (root, (models, tools, tokens, incomplete, known)) in totals {
        if let Some(run) = rt.store.get_mut::<RunState>(root) {
            let tokens = known.then_some(tokens);
            if (
                run.0.model_calls,
                run.0.tool_calls,
                run.0.tokens,
                run.0.usage_incomplete,
            ) != (models, tools, tokens, incomplete)
            {
                run.0.model_calls = models;
                run.0.tool_calls = tools;
                run.0.tokens = tokens;
                run.0.usage_incomplete = incomplete;
            }
        }
    }
}

pub fn check_timeouts(rt: &mut Runtime) -> Vec<Entity> {
    let due: Vec<Entity> = rt
        .store
        .entities_with::<RunState>()
        .into_iter()
        .filter(|&e| {
            rt.store.get::<RunState>(e).is_some_and(|r| {
                r.0.status == RunStatus::Running
                    && r.0
                        .failure
                        .as_ref()
                        .is_none_or(|f| f.native_code.as_deref() != Some("run_timeout"))
                    && r.0.budget.timeout_secs.is_some_and(|s| {
                        now_ms().saturating_sub(r.0.started_ms) >= s.saturating_mul(1000)
                    })
            })
        })
        .collect();
    for &root in &due {
        let report = ErrorReport::new(ErrorKind::Timeout, "Run 时限已到").with_code("run_timeout");
        if let Some(run) = rt.store.get_mut::<RunState>(root) {
            run.0.failure = Some(Failure::from_report(&report, None));
        }
    }
    due
}

pub fn finish(rt: &mut Runtime, root: Entity) {
    meter(rt);
    let Some(run) = rt.store.get::<RunState>(root) else {
        return;
    };
    if run.0.status != RunStatus::Running {
        return;
    }
    let budget_ended = run.0.failure.as_ref().is_some_and(|e| {
        matches!(
            e.code,
            FailureCode::BudgetExhausted | FailureCode::UsageUnknown
        )
    });
    let end = rt
        .store
        .get::<Conversation>(root)
        .and_then(|c| c.turns().next_back())
        .and_then(|(_, t)| t.end.clone());
    let Some(end) = end else {
        return;
    };
    let status = if budget_ended {
        RunStatus::BudgetExhausted
    } else {
        match &end {
            TurnEnd::Answered { .. } => RunStatus::Completed,
            TurnEnd::Failed { .. } => RunStatus::Failed,
            TurnEnd::Stopped { .. } => RunStatus::Cancelled,
        }
    };
    let failure = match end {
        TurnEnd::Failed { why } => Some(Failure::from_report(
            &ErrorReport::new(ErrorKind::Other, why),
            None,
        )),
        TurnEnd::Stopped { .. } => Some(Failure::from_report(
            &ErrorReport::new(ErrorKind::Cancelled, "用户或宿主停止任务"),
            None,
        )),
        _ => None,
    };
    settle_run(rt, root, status, failure);
}

pub fn finish_auxiliary(rt: &mut Runtime, root: Entity, result: Result<(), ErrorReport>) {
    meter(rt);
    let status = match &result {
        Ok(()) => RunStatus::Completed,
        Err(e) if e.kind == ErrorKind::Cancelled => RunStatus::Cancelled,
        Err(_) => RunStatus::Failed,
    };
    let failure = result.err().map(|e| Failure::from_report(&e, None));
    settle_run(rt, root, status, failure);
}

fn settle_run(rt: &mut Runtime, root: Entity, status: RunStatus, failure: Option<Failure>) {
    let Some(run) = rt.store.get::<RunState>(root) else {
        return;
    };
    if run.0.status != RunStatus::Running {
        return;
    }
    let budget_ended = run.0.failure.as_ref().is_some_and(|f| {
        matches!(
            f.code,
            FailureCode::BudgetExhausted | FailureCode::UsageUnknown
        )
    });
    let snapshot = {
        let run = rt.store.get_mut::<RunState>(root).unwrap();
        run.0.status = if budget_ended {
            RunStatus::BudgetExhausted
        } else {
            status
        };
        run.0.ended_ms = Some(now_ms());
        if run.0.failure.is_none() {
            run.0.failure = failure;
        }
        run.0.clone()
    };
    emit(
        &rt.store,
        "run.settled",
        None,
        Some(snapshot.id.clone()),
        Some(snapshot.owner_agent_id.clone()),
        json!(snapshot),
    );
    rt.accounting.ops.retain(|_, a| a.owner != root);
    rt.accounting.baselines.remove(&root);
}

#[allow(clippy::too_many_arguments)]
pub fn record_settled(
    store: &EntityStore,
    execution: Option<ExecutionRef>,
    family: &str,
    call: Option<&str>,
    disposition: Disposition,
    outcome: &Result<Answered, ErrorReport>,
    facts: Option<&ToolResultContext>,
    started_ms: Option<u64>,
    finished_ms: u64,
    first_item_ms: Option<u64>,
    timing: Option<&ToolTiming>,
    reconciled: bool,
) {
    record_settled_with_model(
        store,
        execution,
        family,
        call,
        disposition,
        outcome,
        facts,
        started_ms,
        finished_ms,
        first_item_ms,
        timing,
        reconciled,
        None,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn record_settled_with_model(
    store: &EntityStore,
    execution: Option<ExecutionRef>,
    family: &str,
    call: Option<&str>,
    disposition: Disposition,
    outcome: &Result<Answered, ErrorReport>,
    facts: Option<&ToolResultContext>,
    started_ms: Option<u64>,
    finished_ms: u64,
    first_item_ms: Option<u64>,
    timing: Option<&ToolTiming>,
    reconciled: bool,
    connection: Option<&crate::agent::Connection>,
    side_call: bool,
) {
    let failure = match outcome {
        Err(report) => Some(Failure::from_report(report, execution.clone())),
        Ok(Answered::ToolResult { result }) => result
            .error()
            .or_else(|| result.refusal())
            .map(|error| Failure::from_report(&ErrorReport::from(error), execution.clone())),
        _ => None,
    };
    let status = if disposition == Disposition::Cancelled {
        "cancelled"
    } else if failure.is_some() {
        "failed"
    } else {
        "succeeded"
    };
    let (usage, model_name, catalog_id, protocol) = match outcome {
        Ok(Answered::Completion(resp)) => (
            serde_json::to_value(resp.usage).ok(),
            Some(
                resp.origin
                    .response_model
                    .as_deref()
                    .unwrap_or(&resp.origin.model)
                    .to_owned(),
            )
            .or_else(|| connection.map(|c| c.spec.display_name.clone())),
            connection
                .map(|c| c.spec.id.clone())
                .or_else(|| (!resp.origin.provider.is_empty()).then(|| resp.origin.provider.clone())),
            Some(resp.origin.api.as_str().to_owned()),
        ),
        _ => (
            None,
            connection.map(|c| c.spec.display_name.clone()),
            connection.map(|c| c.spec.id.clone()),
            None,
        ),
    };
    let mut payload = json!({
        "family": family,
        "status": status,
        "failure": failure,
        "call": call,
        "started_ms": started_ms,
        "finished_ms": finished_ms,
        "first_item_ms": first_item_ms,
        "timing": timing,
        "usage": usage,
        "artifact": facts.and_then(|f| f.get::<ArtifactRef>().ok().flatten()),
    });
    if family == "completion" {
        if let Some(m) = model_name.filter(|s| !s.is_empty()) {
            payload["model"] = Value::String(m);
        }
        if let Some(cid) = catalog_id.filter(|s| !s.is_empty()) {
            payload["catalog_id"] = Value::String(cid);
        }
        if let Some(p) = protocol.filter(|s| !s.is_empty()) {
            payload["protocol"] = Value::String(p);
        }
        if side_call {
            payload["side_call"] = Value::Bool(true);
        }
    }
    emit(
        store,
        if reconciled {
            "operation.reconciled"
        } else {
            "operation.settled"
        },
        execution,
        None,
        None,
        payload,
    );
}

/// 若工具输出超过 `ResultStorage.inline_threshold`、包含多媒体/资源块或强制归档（程序化子调用），
/// 将完整原件落盘为 Artifact 并写入 `ArtifactRef` 到 `facts`。
pub fn spill_if_large(
    store: &EntityStore,
    tool_name: &str,
    result: ToolResult,
    facts: &mut ToolResultContext,
    archive_always: bool,
) -> ToolResult {
    let threshold = store
        .get_resource::<ResultStorage>()
        .map(|s| s.inline_threshold)
        .unwrap_or(48 * 1024);
    spill_if_large_with_threshold(store, tool_name, result, facts, threshold, archive_always)
}

/// 按显式阈值截断溢写（供 PTC 子调用按 256 KiB 直传 JS，避免 16 KiB 截断破坏 JSON）。
pub fn spill_if_large_with_threshold(
    store: &EntityStore,
    _tool_name: &str,
    result: ToolResult,
    facts: &mut ToolResultContext,
    threshold: usize,
    archive_always: bool,
) -> ToolResult {
    let Some(backing) = store.get_resource::<SessionStore>() else {
        return result;
    };
    let blocks = result.output().as_content();
    let has_media = blocks
        .iter()
        .any(|item| matches!(item, ToolResultContent::Image(_)));
    let has_json = blocks
        .iter()
        .any(|item| matches!(item, ToolResultContent::Json { .. }));
    let full_text: String = blocks
        .iter()
        .filter_map(|item| match item {
            ToolResultContent::Text(t) => Some(t.text.clone()),
            ToolResultContent::Json { value } => serde_json::to_string(value).ok(),
            ToolResultContent::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if full_text.len() <= threshold {
        if has_media || archive_always {
            if let Ok(bytes) = serde_json::to_vec(&result)
                && let Ok(artifact) = ziagent_memory::put_artifact(
                    &*backing.0,
                    &bytes,
                    "application/vnd.ziagent.tool-result+json",
                )
            {
                let _ = facts.insert(artifact);
            }
        }
        return result;
    }
    let artifact_res = if has_json || has_media {
        serde_json::to_vec(&result).ok().and_then(|bytes| {
            ziagent_memory::put_artifact(
                &*backing.0,
                &bytes,
                "application/vnd.ziagent.tool-result+json",
            )
            .ok()
        })
    } else {
        ziagent_memory::put_artifact(
            &*backing.0,
            full_text.as_bytes(),
            "text/plain; charset=utf-8",
        )
        .ok()
    };
    let Some(artifact) = artifact_res else {
        return result;
    };
    let uri = artifact.uri.clone();
    let _ = facts.insert(artifact);
    let mut end = threshold.min(full_text.len());
    while end > 0 && !full_text.is_char_boundary(end) {
        end -= 1;
    }
    // Snap back to a clean line boundary within the last 512 B so output is never sliced mid-line.
    // 搜索窗口起点同样必须落在 UTF-8 字符边界上,否则中文/框线字符会被切在字符中间而 panic。
    if end < full_text.len() {
        let mut search_floor = end.saturating_sub(512);
        while search_floor < end && !full_text.is_char_boundary(search_floor) {
            search_floor += 1;
        }
        if let Some(nl_rel) = full_text[search_floor..end].rfind('\n') {
            end = search_floor + nl_rel;
        }
    }
    let tail_footer = full_text
        .lines()
        .rev()
        .take(3)
        .find(|line| line.starts_with('[') && line.contains("read on with offset"))
        .map(|line| format!("\n{line}"))
        .unwrap_or_default();
    let preview = format!(
        "{}{}\n\n[输出过长，本次工具返回全文（{} 字节）已保存至 {}，如需查看余下内容请调用 artifact 工具读取或缩小查询范围]",
        &full_text[..end],
        tail_footer,
        full_text.len(),
        uri
    );
    let mut new_content: Vec<ToolResultContent> = vec![ToolResultContent::text(preview)];
    for item in blocks {
        if matches!(item, ToolResultContent::Image(_)) {
            new_content.push(item.clone());
        }
    }
    if let Ok(output) = ziagent_core::tool::ToolOutput::content(new_content) {
        result.with_output(output)
    } else {
        result
    }
}

pub fn record_control_event(
    store: &EntityStore,
    agent: Entity,
    kind: &str,
    payload: Value,
) -> Result<(), ziagent_memory::SessionError> {
    record_control_event_inner(store, agent, kind, payload, true)
}

/// 高频控制遥测（如 `harnessmm.ccs`）仅刷新日志缓冲，不做 `fsync`，消除 5–40ms 磁盘停顿。
pub fn record_control_event_buffered(
    store: &EntityStore,
    agent: Entity,
    kind: &str,
    payload: Value,
) -> Result<(), ziagent_memory::SessionError> {
    record_control_event_inner(store, agent, kind, payload, false)
}

fn record_control_event_inner(
    store: &EntityStore,
    agent: Entity,
    kind: &str,
    payload: Value,
    sync: bool,
) -> Result<(), ziagent_memory::SessionError> {
    let run_id = store.get::<RunState>(agent).map(|r| r.0.id.clone());
    let agent_id = store.get::<AgentId>(agent).map(|id| id.0.clone());
    emit(store, kind, None, run_id, agent_id, payload);
    store.resource::<SessionLog>().flush()?;
    if sync {
        store
            .resource::<SessionStore>()
            .0
            .sync_log(ziagent_memory::SESSION)?;
    }
    Ok(())
}

pub(crate) fn emit(
    store: &EntityStore,
    kind: &str,
    execution: Option<ExecutionRef>,
    run_id: Option<String>,
    agent_id: Option<String>,
    payload: Value,
) {
    let (Some(identity), Some(log)) = (
        store.get_resource::<SessionIdentity>(),
        store.get_resource::<SessionLog>(),
    ) else {
        return;
    };
    let run_id = run_id.or_else(|| execution.as_ref().and_then(|r| r.run_id.clone()));
    let agent_id = agent_id.or_else(|| execution.as_ref().and_then(|r| r.agent_id.clone()));
    let correlation_id = execution
        .as_ref()
        .map(|r| format!("{}:{}", r.runtime_id, r.operation_id.as_u64()))
        .or_else(|| run_id.clone())
        .unwrap_or_else(|| identity.id.clone());
    let event = EventEnvelope {
        schema_version: 1,
        event_id: String::new(),
        sequence: 0,
        timestamp_ms: 0,
        session_id: identity.id.clone(),
        correlation_id,
        kind: kind.into(),
        execution,
        run_id,
        agent_id,
        payload,
    };
    if let Err(error) = log.writer().record_event(event) {
        log.fail(format!("事件保存失败：{error}"));
    }
}
