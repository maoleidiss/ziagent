//! Goal 目标声明、状态提示词叠加、工具门禁与证据观察。
use super::*;

#[cfg(test)]
#[path = "verification_tests.rs"]
mod verification_tests;

pub fn declare_goal(
    rt: &mut Runtime,
    agent: Entity,
    condition: String,
    mut criteria: Vec<GoalCriterion>,
    max_continuations: u32,
) -> Result<(), String> {
    if condition.trim().is_empty() || max_continuations == 0 {
        return Err("Goal 条件与推进预算不能为空".into());
    }
    if rt.turns.contains_key(&agent) {
        return Err("请在安全轮次声明 Goal".into());
    }
    if criteria.is_empty() {
        criteria.push(
            if let Some(command) = condition.trim().strip_prefix("command:") {
                GoalCriterion::Exit {
                    command: command.trim().into(),
                    code: 0,
                }
            } else if let Some(command) = condition
                .trim()
                .strip_suffix("通过")
                .map(str::trim)
                .filter(|v| v.starts_with("cargo test"))
            {
                GoalCriterion::Exit {
                    command: command.into(),
                    code: 0,
                }
            } else {
                GoalCriterion::Semantic {
                    condition: condition.clone(),
                }
            },
        );
    }
    for c in &criteria {
        match c {
            GoalCriterion::Exit { command, .. } if command.trim().is_empty() => {
                return Err("命令验收不能为空".into());
            }
            GoalCriterion::File { path, hash }
                if path.trim().is_empty()
                    || hash.len() != 64
                    || !hash.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                return Err("文件验收需路径与 SHA256".into());
            }
            GoalCriterion::Semantic { condition } if condition.trim().is_empty() => {
                return Err("语义验收不能为空".into());
            }
            _ => {}
        }
    }
    ensure(rt, agent);
    if !rt.store.has::<LoadedTools>(agent) {
        rt.store.insert(agent, LoadedTools::default());
    }
    if let Some(loaded) = rt.store.get_mut::<LoadedTools>(agent) {
        loaded.0.insert("research_update".into());
    }
    let last_turn = rt
        .store
        .get::<Conversation>(agent)
        .and_then(|c| c.turns().next_back().map(|(_, t)| t.index));
    let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
    if let Some(mut previous) = s.goal.take() {
        previous.status = GoalStatus::Replaced;
        for evidence in &mut previous.evidence {
            evidence.value = Value::Null;
            evidence.files.clear();
        }
        s.previous_goals.push(previous);
    }
    if s.previous_goals.len() > 16 {
        s.previous_goals.remove(0);
    }
    s.goal = Some(Goal {
        id: format!("goal-{}", ziagent_core::now_ms()),
        condition,
        criteria,
        status: GoalStatus::Active,
        evidence: vec![],
        reason: None,
        last_turn,
        continuations: 0,
        max_continuations,
        eval_retries: 0,
        consecutive_turn_failures: 0,
        next_retry_ms: 0,
        last_failure_reason: None,
        same_failure_streak: 0,
        run: None,
    });
    s.revision += 1;
    refresh(rt);
    Ok(())
}

pub fn clear_goal(rt: &mut Runtime, agent: Entity) {
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent) {
        if let Some(mut g) = s.goal.take() {
            g.status = GoalStatus::Cancelled;
            g.reason = Some("用户清除后续目标推进；已有工作保留".into());
            s.previous_goals.push(g);
            if s.previous_goals.len() > 16 {
                s.previous_goals.remove(0);
            }
        }
        s.revision += 1;
    }
    cancel_evaluation(rt, agent);
}

pub fn cancel(rt: &mut Runtime, agent: Entity) {
    clear_goal(rt, agent);
    let mut plan_cleared = false;
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent) {
        if s.plan_one_shot {
            s.plan = false;
            s.plan_one_shot = false;
            s.plan_anchor_turn = None;
            // 计划自动开启的代理随一次性计划一并关闭（用户显式开启的保留）。
            release_swarm_with_plan(s);
            plan_cleared = true;
        }
    }
    if plan_cleared {
        crate::plan::on_plan_cleared(rt, agent);
    }
    refresh(rt);
}

pub(super) fn root(rt: &Runtime, mut agent: Entity) -> Entity {
    while let Some(p) = rt.store.get::<SpawnedBy>(agent) {
        agent = p.parent();
    }
    agent
}

pub fn evaluation_busy(rt: &Runtime, agent: Option<Entity>) -> bool {
    let Some(pending) = rt.store.get_resource::<PendingEvaluations>() else {
        return false;
    };
    let pending = &pending.0;
    match agent {
        Some(root) => LiveAgents::subtree_any(&rt.store, root, |a| pending.contains_key(&a)),
        None => !pending.is_empty(),
    }
}

pub fn keeps_run_open(rt: &Runtime, agent: Entity) -> bool {
    let verifier_pending = rt.store.get::<StrategyState>(agent).is_some_and(|s| {
        (s.verify_gate_enabled || s.has_verifier_rules)
            && s.goal.is_none()
            && s.mutated_source_in_turn
            && s.pre_stop_verify_turns_used == 0
            && rt
                .store
                .get::<Conversation>(agent)
                .and_then(|c| c.turns().next_back())
                .is_some_and(|(_, t)| {
                    s.last_verified_turn != Some(t.index)
                        && matches!(t.end, Some(TurnEnd::Answered { .. }))
                })
    });
    evaluation_busy(rt, Some(agent))
        || verifier_pending
        || rt.store.get::<StrategyState>(agent).is_some_and(|s| {
            s.goal.as_ref().is_some_and(|g| {
                matches!(
                    g.status,
                    GoalStatus::Active | GoalStatus::Evaluating | GoalStatus::Waiting
                )
            })
        })
}

pub fn set_verify_gate(rt: &mut Runtime, agent: Entity, enabled: bool) {
    ensure(rt, agent);
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent) {
        s.verify_gate_enabled = enabled;
    }
}

pub fn work_probe(rt: &Runtime, agent: Entity) -> bool {
    crate::agents::busy_for(rt, agent) || keeps_run_open(rt, agent)
}

/// 在 LiveSession 完成四层解析之后应用一次任务修饰，显式 unset/none 也不会被覆盖。
pub fn begin_task(rt: &mut Runtime, agent: Entity) {
    validate_evidence(rt, agent);
    let continue_run = ziagent_runtime::execution::owner(&rt.store, agent).is_some();
    let has_rules = rt
        .store
        .get_resource::<crate::extensions::RuntimePaths>()
        .is_some_and(|p| !crate::evolution::active_verifier_rules(&p.workspace).is_empty());
    if has_rules {
        ensure(rt, agent);
    }
    if let Some(state) = rt.store.get_mut::<StrategyState>(agent) {
        state.failures.clear();
        state.queries.clear();
        state.tool_fail_streak.clear();
        state.struggle_hint = None;
        state.has_verifier_rules = has_rules;
        if !continue_run {
            state.mutated_source_in_turn = false;
            state.pre_stop_verify_turns_used = 0;
            state.reframe_required = false;
        }
    }
    if !continue_run {
        let to_clear: Vec<Entity> = rt
            .store
            .resource::<AttemptGuard>()
            .0
            .keys()
            .copied()
            .filter(|&e| !rt.store.has::<Agent>(e) || root(rt, e) == agent)
            .collect();
        let guard = rt.store.resource_mut::<AttemptGuard>();
        for entity in to_clear {
            guard.0.remove(&entity);
        }
    }
    let resume = rt
        .store
        .get::<StrategyState>(agent)
        .and_then(|s| s.goal.as_ref())
        .filter(|g| {
            matches!(
                g.status,
                GoalStatus::Active
                    | GoalStatus::Waiting
                    | GoalStatus::Blocked
                    | GoalStatus::Evaluating
            )
        })
        .and_then(|g| g.run.clone());
    if let Some(mut run) = resume {
        if let Some(current) = rt
            .store
            .get::<ziagent_runtime::execution::RunState>(agent)
            .filter(|r| r.0.id == run.id)
        {
            run = current.0.clone();
        }
        if ziagent_runtime::execution::owner(&rt.store, agent).is_none() {
            run.status = ziagent_core::execution::RunStatus::Interrupted;
            rt.store
                .insert(agent, ziagent_runtime::execution::RunState(run));
            let _ = ziagent_runtime::execution::resume(rt, agent);
        }
        if let Some(s) = rt.store.get_mut::<StrategyState>(agent)
            && let Some(g) = s.goal.as_mut()
        {
            g.status = GoalStatus::Active;
        }
    }
}

/// effort=ultra 时的动态说明区段（dynamic overlay，不进 Tier-0 常驻前缀）。
/// 线缆档位已由 provider 闸门收敛到模型已声明最高档；是否派子代理仍由模型按任务形状动态决定，不强制。
pub(crate) fn effort_ultra_overlay_text() -> String {
    format!(
        "Ultra effort selected by the user (the wire effort is clamped to the highest level this model declares). Reorganize your reasoning budget for this task: decide by shape before spawning - bulk/enumerable work goes in one `ptc` batch script, small/sequential/dense-context work is done by searching and working directly on the root, and only truly independent subtasks are delegated via `agent` batch_tasks for parallel exploration and verification; then synthesize and close out on the root. Reserve the deepest reasoning for integration decisions and hard trade-offs. {}",
        crate::prompts::DELEGATION_DOCTRINE
    )
}

pub(crate) fn refresh_effort_overlay(rt: &mut Runtime, agent: Entity) {
    let ultra = matches!(
        rt.store.get::<ReasoningSetting>(agent).and_then(|r| r.0),
        Some(Reasoning::Effort(Effort::Ultra))
    );
    if ultra {
        rt.set_prompt_section(
            PromptSection::new("ziagent.effort_ultra", effort_ultra_overlay_text())
                .dynamic()
                .for_agent(agent),
        );
    } else {
        rt.remove_prompt_section("ziagent.effort_ultra", Some(agent));
    }
}

pub(super) fn refresh(rt: &mut Runtime) {
    let agents: Vec<Entity> = rt.store.entities_with::<StrategyState>();
    for agent in agents {
        if !rt.store.has::<EvidenceValidated>(agent) {
            validate_evidence(rt, agent);
            rt.store.insert(agent, EvidenceValidated);
        }
        let text = rt
            .store
            .get::<StrategyState>(agent)
            .map(|s| overlay_text(s, rt.store.get::<crate::plan::PlanSession>(agent)))
            .unwrap_or_default();
        if text.is_empty() {
            rt.remove_prompt_section("ziagent.strategy", Some(agent));
        } else {
            rt.set_prompt_section(
                PromptSection::new("ziagent.strategy", text)
                    .dynamic()
                    .for_agent(agent),
            );
        }
        let recovered = rt
            .store
            .get::<StrategyState>(agent)
            .and_then(|s| s.goal.as_ref())
            .is_some_and(|g| matches!(g.status, GoalStatus::Active | GoalStatus::Evaluating))
            && rt
                .store
                .get::<ziagent_runtime::execution::RunState>(agent)
                .is_some_and(|r| r.0.status == ziagent_runtime::execution::RunStatus::Interrupted)
            && !evaluation_busy(rt, Some(root(rt, agent)));
        if recovered {
            let was_active = rt
                .store
                .get::<StrategyState>(agent)
                .and_then(|s| s.goal.as_ref())
                .is_some_and(|g| g.status == GoalStatus::Active);
            let auto_resume = std::env::var("ZIAGENT_GOAL_AUTO_RESUME")
                .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off"))
                .unwrap_or(true);
            if was_active && auto_resume && ziagent_runtime::execution::resume(rt, agent).is_ok() {
                let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
                let g = s.goal.as_mut().unwrap();
                for e in &mut g.evidence {
                    e.stale = true;
                }
                g.next_retry_ms = ziagent_core::now_ms().saturating_add(2_000);
                g.reason = Some("进程重启后已自动恢复，2s 后重新核验旧证据并继续推进".into());
                let _ = rt.schedule_wake(std::time::Duration::from_secs(2));
            } else {
                let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
                let g = s.goal.as_mut().unwrap();
                g.status = GoalStatus::Waiting;
                g.reason = Some("评估中断；等待用户继续，旧证据需重新核对".into());
            }
        }
    }
}
pub(super) fn overlay_text(s: &StrategyState, plan: Option<&crate::plan::PlanSession>) -> String {
    let mut lines = Vec::new();
    if s.plan {
        lines.push(crate::plan::phase_overlay_text(plan));
    }
    {
        let conflicts = find_conflict_pairs(&s.problem);
        let untested = s
            .problem
            .hypotheses
            .iter()
            .filter(|h| {
                matches!(h, HypothesisItem::Structured(x) if x.status != "folded" && x.status != "refuted")
                    && !s.problem.evidence.iter().any(|e| {
                        matches!(h, HypothesisItem::Structured(x) if e.target.as_deref() == Some(x.id.as_str()))
                    })
            })
            .count();
        if !conflicts.is_empty() {
            lines.push(format!(
                "Exploration ledger: {} unresolved conflict(s) (same target has both supporting and refuting evidence) - inspect discriminating evidence or query `research_update(action=\"query\", query_view=\"conflicts\")`.",
                conflicts.len()
            ));
        }
        if s.reframe_required {
            lines.push(
                "Exploration ledger: repeated negative results - step back, question implicit assumptions, or test an alternative angle before more of the same."
                    .into(),
            );
        } else if untested > 0 && (s.plan || s.goal.is_some()) {
            lines.push(format!(
                "Exploration ledger: {untested} untested hypothesis(es) - run discriminating checks before concluding (research_update query_view=\"frontier\")."
            ));
        }
    }
    if s.swarm {
        lines.push(format!("Swarm mode available (dynamic, not mandatory): decide by shape before spawning - (1) enumerable/bulk work: one `ptc` batch script first, or native parallel calls; (2) small, sequential, single-file, or dense-context work: search and complete it yourself on the root; (3) only when subtasks are truly independent (parallel exploration/writing, context isolation, or overflow risk): spawn via `agent` batch_tasks (up to {} active subagents, disjoint write_scope for parallel writers) and synthesize results on the root. Coordinate peers via board_post/board_search and task_update linked by task_id or artifact_ref. {}", s.max_agents, crate::prompts::DELEGATION_DOCTRINE));
    }
    if let Some(g) = s.goal.as_ref().filter(|g| goal_active(g)) {
        lines.push(format!("Goal {}. Only real tool outcomes/artifacts prove completion. {}", g.id, json!({
            "condition":g.condition, "criteria":g.criteria, "status":g.status,
            "reason":g.reason, "continuations":g.continuations, "max_continuations":g.max_continuations,
            "evidence_refs":g.evidence.iter().filter(|e| !e.stale).map(|e| &e.reference).collect::<Vec<_>>()
        })));
    }
    lines.join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swarm_overlay_dynamic_by_shape() {
        let s = StrategyState { swarm: true, max_agents: 16, ..Default::default() };
        let text = overlay_text(&s, None);
        assert!(text.contains("Swarm mode available"), "{text}");
        assert!(text.contains("decide by shape"), "{text}");
        assert!(text.contains("batch_tasks"), "{text}");
        assert!(!text.contains("you are expected to work as a team"), "{text}");
        // Unified dynamic-agency doctrine: enumerable work stays in ptc, writers are contract-first.
        assert!(text.contains("ptc"), "{text}");
        assert!(text.contains("write_scope"), "{text}");
        assert!(text.contains("persistent Bot"), "{text}");
    }

    #[test]
    fn effort_ultra_overlay_text_dynamic_by_shape() {
        let text = effort_ultra_overlay_text();
        assert!(text.contains("Ultra effort"), "{text}");
        assert!(text.contains("decide by shape"), "{text}");
        assert!(text.contains("batch_tasks"), "{text}");
        assert!(!text.contains("instead of solo deep-diving"), "{text}");
        assert!(text.contains("write_scope"), "{text}");
    }
}

pub(super) fn goal_active(g: &Goal) -> bool {
    matches!(
        g.status,
        GoalStatus::Active | GoalStatus::Waiting | GoalStatus::Evaluating
    )
}
pub(super) fn fingerprint_call(call: &ziagent_core::message::ToolCall) -> Option<String> {
    Some(
        content_hash(
            &serde_json::to_vec(&(call.function.name.as_str(), &call.function.arguments)).ok()?,
        )
        .0,
    )
}

pub(super) fn gate(rt: &mut Runtime, ctx: &GateContext<'_>) -> GateVerdict {
    let GateTarget::ToolCall { call, .. } = ctx.target else {
        return GateVerdict::Allow;
    };
    let r = root(rt, ctx.agent);
    let current_run = rt
        .store
        .get::<ziagent_runtime::execution::RunState>(r)
        .map(|s| s.0.id.clone());
    let fp = fingerprint_call(call).unwrap_or_default();
    let mut refusal = None;
    if let Some((run_id, counts)) = rt.store.resource::<AttemptGuard>().0.get(&ctx.agent)
        && *run_id == current_run
        && counts.get(&fp).copied().unwrap_or(0) >= 3
    {
        refusal = Some("same operation failed 3 times consecutively; change approach or gather new evidence".into());
    }
    if let Some(s) = rt.store.get::<StrategyState>(r) {
        if refusal.is_none() && s.failures.get(&fp).copied().unwrap_or(0) >= 3 {
            refusal = Some("same operation failed 3 times consecutively; change approach or gather new evidence".into());
        }
        let args = &call.function.arguments;
        let query = args.get("action").and_then(Value::as_str) == Some("search")
            || ["query", "pattern", "keywords"]
                .iter()
                .any(|name| args.get(*name).is_some_and(Value::is_string));
        if refusal.is_none() && query {
            if s.queries.get(&fp).copied().unwrap_or(0) >= 3 {
                refusal = Some(
                    "same search query repeated 3 times in this task without edits; vary parameters or inspect target files directly"
                        .into(),
                );
                let state = rt.store.get_mut::<StrategyState>(r).unwrap();
                state.reframe_required = true;
            } else {
                let state = rt.store.get_mut::<StrategyState>(r).unwrap();
                *state.queries.entry(fp.clone()).or_default() += 1;
                if state.queries.len() > 256 {
                    state.queries.pop_first();
                }
            }
        }
    }
    match refusal {
        Some(why) => GateVerdict::Refuse(why),
        None => GateVerdict::Allow,
    }
}

// 只有最后一次写入结算之后启动的作业能核验当前版本；值表示命令本身是否是检查。
pub(super) struct VerificationWindow {
    since: std::time::Instant,
    pub(super) jobs: BTreeMap<String, bool>,
}

fn check_command(args: &serde_json::Map<String, Value>) -> bool {
    let cmd = args.get("command").and_then(Value::as_str).unwrap_or_default();
    if (!cmd.is_empty() && (args.contains_key("program") || args.contains_key("args")))
        || cmd.contains([';', '|', '&', '\n', '\r', '`', '$', '>', '<', '#'])
    {
        return false;
    }
    let mut words = cmd.split_whitespace()
        .chain(args.get("program").and_then(Value::as_str))
        .chain(args.get("args").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str));
    let Some(bin) = words.next().and_then(|w| w.rsplit(['/', '\\']).next()) else { return false };
    let bin = bin.strip_suffix(".exe").unwrap_or(bin);
    if words.clone().any(|w| matches!(w, "--help" | "-h" | "--version" | "--list" | "--dry-run" | "--collect-only")) {
        return false;
    }
    let mut sub = words.next().unwrap_or_default();
    if matches!(bin, "npm" | "pnpm" | "yarn" | "bun") && sub == "run" {
        sub = words.next().unwrap_or_default();
    }
    matches!((bin, sub),
        ("cargo", "test" | "check" | "clippy" | "build")
        | ("dart" | "flutter", "analyze" | "test" | "build")
        | ("go", "test" | "vet" | "build")
        | ("npm" | "yarn" | "pnpm" | "bun", "test" | "lint" | "check" | "build" | "typecheck")
        | ("make" | "dotnet", "test" | "check" | "build")
        | ("pytest" | "vitest" | "tsc" | "eslint", _)
        | ("npx", "vitest" | "tsc" | "eslint" | "jest"))
        || (bin == "cargo" && sub == "fmt" && words.any(|w| w == "--check"))
        || (matches!(bin, "python" | "python3") && sub == "-m" && matches!(words.next(), Some("pytest" | "unittest")))
}

fn verify_passed(checks: &Value, window: &VerificationWindow, state: &StrategyState) -> bool {
    let Some(checks) = checks.as_array().filter(|c| !c.is_empty()) else { return false };
    let mut job_passed = false;
    for check in checks {
        if check["status"] != "pass" { return false; }
        match check["kind"].as_str() {
            Some("job_exit") if check["exit_code"] == 0 && check["expected_code"] == 0
                && check["job_status"] == "completed"
                && check["job_id"].as_str().and_then(|id| window.jobs.get(id)) == Some(&true) => job_passed = true,
            Some("file_hash") if check["path"].is_string()
                && check["observed_hash"].as_str().zip(check["expected_hash"].as_str()).is_some_and(|(hash, prefix)| {
                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                        && (8..=64).contains(&prefix.len()) && hash[..prefix.len()].eq_ignore_ascii_case(prefix)
                }) => (),
            _ => return false,
        }
    }
    job_passed || (!state.dirty_files.is_empty() && state.dirty_files.iter().all(|(path, hash)| {
        checks.iter().any(|c| c["path"] == ziagent_tools::clean_path_str(&path.to_string_lossy())
            && (hash.is_empty() || c["observed_hash"] == *hash))
    }))
}

pub(super) fn observe(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    let Some(call) = settled.tool_call else {
        return;
    };
    let refused = match settled.outcome {
        Ok(Answered::ToolResult { result }) => result.is_refused(),
        Err(report) => report.refusal,
        _ => true,
    };
    if refused {
        return;
    }
    let skipped = matches!(
        settled.outcome,
        Ok(Answered::ToolResult { result }) if result.is_skipped()
    );
    let success = matches!(
        settled.outcome,
        Ok(Answered::ToolResult { result }) if result.is_success()
    );
    let fp = fingerprint_call(call).unwrap_or_default();
    let agent = root(rt, settled.agent);
    let current_run = rt
        .store
        .get::<ziagent_runtime::execution::RunState>(agent)
        .map(|s| s.0.id.clone());

    if !skipped {
        let stale_entities: Vec<Entity> = rt
            .store
            .resource::<AttemptGuard>()
            .0
            .keys()
            .copied()
            .filter(|&e| !rt.store.has::<Agent>(e))
            .collect();
        let guard = rt.store.resource_mut::<AttemptGuard>();
        for stale in stale_entities {
            guard.0.remove(&stale);
        }
        let entry = guard
            .0
            .entry(settled.agent)
            .or_insert_with(|| (current_run.clone(), BTreeMap::new()));
        if entry.0 != current_run {
            entry.0 = current_run;
            entry.1.clear();
        }
        if success {
            let mutates_env = matches!(
                call.function.name.as_str(),
                "write" | "edit" | "bash" | "ptc"
            );
            if mutates_env {
                // 一旦成功修改了文件或执行了有效命令，重置同 Run 的历史失败计数，防止长程调试中永久封杀 `cargo test` 等重复验证命令。
                entry.1.clear();
                if rt
                    .store
                    .get::<StrategyState>(agent)
                    .is_some_and(|s| !s.failures.is_empty() || !s.queries.is_empty())
                    && let Some(s) = rt.store.get_mut::<StrategyState>(agent)
                {
                    s.failures.clear();
                    s.queries.clear();
                }
            } else {
                entry.1.remove(&fp);
            }
        } else {
            let count = entry.1.entry(fp.clone()).or_default();
            *count = count.saturating_add(1);
            if entry.1.len() > 256 {
                entry.1.pop_first();
            }
        }
    }

    let Ok(Answered::ToolResult { result }) = settled.outcome else {
        return;
    };
    let tool = call.function.name.as_str();
    // PTC 与 tool_search 的真实内层调用也逐条经过此钩子，不采信脚本源码、计数或自报结果。
    if !skipped && settled.agent == agent && (tool == "bash" || success && matches!(tool, "write" | "edit" | "verify")) {
        let args = &call.function.arguments;
        let is_source_path = |p: &str| {
            let lower = p.to_ascii_lowercase();
            [
                ".rs", ".dart", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".toml", ".yaml",
                ".yml", ".json", ".c", ".cpp", ".h", ".hpp", ".java", ".kt", ".cs", ".sh", ".ps1",
            ]
            .iter()
            .any(|ext| lower.ends_with(ext))
        };
        if matches!(tool, "write" | "edit") {
            let mut touched = BTreeMap::new();
            if let Some(facts) = settled.facts
                && let Ok(Some(FilesChanged(writes))) = facts.get::<FilesChanged>()
            {
                for ch in writes.into_iter().filter(|ch| is_source_path(&ch.path)) {
                    let hash = ch.after.and_then(|st| st.hash).map(|h| h.0).unwrap_or_default();
                    touched.insert(std::path::PathBuf::from(ch.path), hash);
                }
            } else if let Some(path) = args.get("path").and_then(Value::as_str).filter(|p| is_source_path(p)) {
                touched.insert(path.into(), String::new());
            }
            if !touched.is_empty() {
                ensure(rt, agent);
                let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
                s.mutated_source_in_turn = true;
                s.dirty_files.extend(touched);
                if let Some(g) = s.goal.as_mut().filter(|g| goal_active(g)) {
                    g.evidence.retain(|e| !e.reference.starts_with("job:"));
                }
                rt.store.insert(agent, VerificationWindow { since: std::time::Instant::now(), jobs: BTreeMap::new() });
            }
        } else if let Some(window) = rt.store.get::<VerificationWindow>(agent)
            && settled.created_at > window.since
            && let Some(s) = rt.store.get::<StrategyState>(agent)
            && (!s.dirty_files.is_empty() || s.goal.as_ref().is_some_and(goal_active))
        {
            let output = result.output();
            let parsed = output.as_text().and_then(|t| serde_json::from_str::<Value>(t).ok());
            let page = output.as_json().or(parsed.as_ref()).unwrap_or(&Value::Null);
            let passed = if tool == "verify" {
                verify_passed(&page["checks"], window, s)
            } else if args.get("action").is_none_or(|a| a == "exec")
                && let Some(id) = page["job"]["id"].as_str()
            {
                let check = success && check_command(args);
                // 显式 Goal 允许预期非零退出；普通核验只能由成功检查或其后续 verify 通过。
                if check || s.goal.as_ref().is_some_and(goal_active) {
                    let jobs = &mut rt.store.get_mut::<VerificationWindow>(agent).unwrap().jobs;
                    if jobs.len() >= 256 {
                        jobs.pop_first();
                    }
                    jobs.insert(id.into(), check);
                }
                check && args.get("background") != Some(&Value::Bool(true))
                    && page["auto_backgrounded"] != true
                    && page["job"]["status"] == "completed"
                    && page["job"]["exit_code"] == 0
                    && page["job"]["error"].is_null() && page["job"]["persistence_error"].is_null()
            } else {
                false
            };
            if passed && let Some(s) = rt.store.get_mut::<StrategyState>(agent) && !s.dirty_files.is_empty() {
                s.mutated_source_in_turn = false;
                s.dirty_files.clear();
                crate::quality::record_verification_result(rt, agent, true, false);
            }
        }
    }
    // REM 挣扎按需单次召回：顺畅零注入；仅当同一工具连续失败 2 次时提供 1 条个人恢复线索，成功后立即驱逐。
    if !skipped {
        let workspace = rt
            .store
            .get_resource::<crate::extensions::RuntimePaths>()
            .map(|p| p.workspace.clone());
        if success {
            if rt
                .store
                .get::<StrategyState>(agent)
                .is_some_and(|s| s.tool_fail_streak.contains_key(tool) || s.struggle_hint.is_some())
                && let Some(s) = rt.store.get_mut::<StrategyState>(agent)
            {
                s.tool_fail_streak.remove(tool);
                s.struggle_hint = None;
            }
        } else {
            ensure(rt, agent);
            let streak = {
                let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
                let c = s.tool_fail_streak.entry(tool.to_owned()).or_default();
                *c = c.saturating_add(1);
                *c
            };
            if (streak == 2 || streak == 4)
                && let Some(ws) = workspace
                && let Some(hint) = crate::evolution::recall_recovery_hint(&ws, tool)
                && let Some(s) = rt.store.get_mut::<StrategyState>(agent)
            {
                s.struggle_hint = Some(hint);
            }
        }
    }
    let Some(state) = rt.store.get::<StrategyState>(agent) else {
        return;
    };
    let goal = state.goal.as_ref().is_some_and(goal_active);
    let attempts = goal;
    if !attempts && state.explore.is_none() {
        return;
    }
    let observed = success
        && state.explore.is_some()
        && !matches!(tool, "agent" | "tool_search" | "ask_user_question");
    let operation = settled.effect_id.as_u64();
    let runtime_id = &rt.store.resource::<RuntimeInstance>().0;
    let operation_ref = format!("operation:{runtime_id}:{operation}");
    let observation = observed.then(|| (tool.to_owned(), operation_ref.clone()));
    let evidence = (success && goal).then(|| {
        let mut files = BTreeMap::new();
        let mut artifact = None;
        if let Some(facts) = settled.facts {
            if let Ok(Some(FilesRead(read))) = facts.get::<FilesRead>() {
                files.extend(read.into_iter().map(|f| (f.path, f.hash)));
            }
            if let Ok(Some(FilesChanged(writes))) = facts.get::<FilesChanged>() {
                files.extend(
                    writes
                        .into_iter()
                        .filter_map(|f| Some((f.path, f.after?.hash?))),
                );
            }
            artifact = facts
                .get::<ziagent_core::execution::ArtifactRef>()
                .ok()
                .flatten();
        }
        let (excerpt, attachments) = crate::rich_results::project(result.output().as_content());
        let mut file_meta = BTreeMap::new();
        for path in files.keys() {
            if let Some(meta) = file_stat(std::path::Path::new(path)) {
                file_meta.insert(path.clone(), meta);
            }
        }
        Evidence {
            reference: operation_ref,
            operation: Some(operation),
            value: json!({
                "excerpt": excerpt.chars().take(1600).collect::<String>(),
                "attachments": attachments.len(),
                "artifact": artifact
            }),
            files,
            file_meta,
            stale: false,
        }
    });
    let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
    if let Some(observation) = observation {
        s.observations.push_back(observation);
        if s.observations.len() > 32 {
            s.observations.pop_front();
        }
    }
    if attempts {
        if success {
            s.failures.remove(&fp);
        } else if !skipped {
            let count = s.failures.entry(fp).or_default();
            *count = count.saturating_add(1);
            if s.failures.len() > 256 {
                s.failures.pop_first();
            }
        }
    }
    if let Some(evidence) = evidence {
        let g = s.goal.as_mut().unwrap();
        g.evidence.push(evidence);
        if g.evidence.len() > 48 {
            g.evidence.remove(0);
        }
    }
    refresh(rt);
}
