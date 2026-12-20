//! 上下文自动/手动/投机压缩状态机、摘要解析与生命周期清理。
use super::*;

pub(crate) const FAILURE_COOLDOWN_MS: u64 = 60_000;

pub(crate) fn in_failure_cooldown(rt: &Runtime, agent: Entity, options: &CompactionOptions) -> bool {
    let Some(s) = rt.store.get::<CompactionState>(agent) else {
        return false;
    };
    if s.failures < options.max_failures {
        return false;
    }
    s.last_failure_ms
        .is_none_or(|ts| ziagent_core::now_ms().saturating_sub(ts) < FAILURE_COOLDOWN_MS)
}

pub(crate) fn maybe_reset_cooldown(rt: &mut Runtime, agent: Entity, options: &CompactionOptions) {
    let should_reset = rt.store.get::<CompactionState>(agent).is_some_and(|s| {
        s.failures >= options.max_failures
            && s.last_failure_ms
                .is_some_and(|ts| ziagent_core::now_ms().saturating_sub(ts) >= FAILURE_COOLDOWN_MS)
    });
    if should_reset && let Some(s) = rt.store.get_mut::<CompactionState>(agent) {
        s.failures = 0;
    }
}

fn in_hysteresis_cooldown(
    rt: &Runtime,
    agent: Entity,
    used: usize,
    window: usize,
    summary_pct: usize,
) -> bool {
    let Some(cd) = rt.store.get::<CompactionCooldown>(agent) else {
        return false;
    };
    let tail_now = rt
        .store
        .get::<Conversation>(agent)
        .and_then(|c| c.entries().next_back().map(|e| e.id));
    if tail_now == cd.compacted_tail {
        return true;
    }
    let emergency_pct = if summary_pct < 95 {
        95
    } else if summary_pct < 100 {
        99
    } else {
        summary_pct.saturating_add(5)
    };
    if used.saturating_mul(100) >= window.saturating_mul(emergency_pct) {
        return false;
    }
    used < cd.after_used.saturating_add(hysteresis_band(window))
}

fn is_cache_warm(rt: &Runtime, agent: Entity) -> bool {
    const IMPLICIT_CACHE_WARM_MS: u64 = 240_000;
    let last_entry_at = rt.store.get::<Conversation>(agent).and_then(|conv| {
        conv.entries()
            .rev()
            .find(|e| matches!(e.message, ziagent_core::completion::Message::Assistant(_)))
            .map(|e| e.made)
    });
    let now = ziagent_core::now_ms();
    match last_entry_at {
        Some(ts) if ts >= 1_000_000_000_000 && now >= ts => {
            now.saturating_sub(ts) < IMPLICIT_CACHE_WARM_MS
        }
        _ => true,
    }
}

// One-shot workers still use prepare/on_settled while running; after handoff there's no next turn.
fn reusable(rt: &Runtime, agent: Entity) -> bool {
    !rt.store.has::<SpawnedBy>(agent)
        || rt.store.get::<crate::agents::AgentTask>(agent).is_some_and(|t| t.reusable())
}

pub(super) fn maybe_compact_after_completion(rt: &mut Runtime) {
    let candidates: Vec<(Entity, MessageId, usize)> = rt
        .live_agents()
        .iter()
        .copied()
        .filter_map(|agent| {
            let options = effective_options(rt, agent);
            if !options.auto_compact {
                return None;
            }
            if !reusable(rt, agent)
                || rt.turns.contains_key(&agent)
                || crate::agents::busy_for(rt, agent)
                || crate::strategies::work_probe(rt, agent)
                || rt
                    .store
                    .get::<AgentInbox>(agent)
                    .is_some_and(AgentInbox::has_pending)
                || in_failure_cooldown(rt, agent, &options)
            {
                return None;
            }
            let conv = rt.store.get::<Conversation>(agent)?;
            let (_, last_turn) = conv.turns().next_back()?;
            if !matches!(
                last_turn.end,
                Some(ziagent_core::conversation::TurnEnd::Answered { .. })
            ) {
                return None;
            }
            let tail = conv.entries().next_back()?.id;
            let window = effective_input_limit(rt, agent).filter(|&w| w > 0)?;
            let attempted = PostCompletionAttempted {
                tail,
                window,
                summary_percent: options.summary_percent,
                keep_percent: options.keep_percent,
            };
            if rt
                .store
                .get::<PostCompletionAttempted>(agent)
                .is_some_and(|prev| *prev == attempted)
            {
                return None;
            }
            Some((agent, tail, window))
        })
        .collect();

    for (agent, tail, window) in candidates {
        let options = effective_options(rt, agent);
        maybe_reset_cooldown(rt, agent, &options);
        let summary_pct = options.summary_percent as usize;
        rt.store.insert(
            agent,
            PostCompletionAttempted {
                tail,
                window,
                summary_percent: options.summary_percent,
                keep_percent: options.keep_percent,
            },
        );
        let overhead = idle_request_overhead(rt, agent);
        let used = estimate_used_tokens(rt, agent, overhead);
        if used.saturating_mul(100) >= window.saturating_mul(summary_pct)
            && !in_hysteresis_cooldown(rt, agent, used, window, summary_pct)
        {
            if let Some(pre) = rt.store.remove::<PrecomputedSummary>(agent)
                && apply_precomputed(rt, agent, &pre).is_ok()
            {
                continue;
            }
            if let Some(pending) = rt
                .store
                .resource_mut::<PendingCompactions>()
                .0
                .get_mut(&agent)
                && pending.speculative
            {
                pending.speculative = false;
                let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
                s.status = "running".into();
                continue;
            }
            if !is_cache_warm(rt, agent) {
                let conv_tokens = rt
                    .store
                    .get::<Conversation>(agent)
                    .map(|c| memory::estimate_tokens(c.messages()) as usize)
                    .unwrap_or(used);
                let l1_keep =
                    effective_keep_tokens_for(Some(window), conv_tokens, options.keep_percent);
                if let Ok(cleared) = clear_with_opts(rt, agent, l1_keep, false, 600)
                    && cleared > 0
                {
                    let after_used = estimate_used_tokens(rt, agent, overhead);
                    if after_used.saturating_mul(100) < window.saturating_mul(summary_pct * 85 / 100)
                    {
                        let compacted_tail = rt
                            .store
                            .get::<Conversation>(agent)
                            .and_then(|c| c.entries().next_back().map(|e| e.id));
                        rt.store.insert(
                            agent,
                            CompactionCooldown {
                                compacted_tail,
                                after_used,
                            },
                        );
                        continue;
                    }
                }
            }
            let _ = begin_with_mode(rt, agent, CompactReason::Threshold, false, false, true);
        }
    }
}

pub(super) fn maybe_speculate(rt: &mut Runtime) {
    let candidates: Vec<(Entity, MessageId)> = rt
        .live_agents()
        .iter()
        .copied()
        .filter_map(|agent| {
            let options = effective_options(rt, agent);
            if !options.auto_compact {
                return None;
            }
            if !reusable(rt, agent)
                || crate::agents::is_target_active(rt, agent)
                || busy_for(rt, Some(agent))
                || in_failure_cooldown(rt, agent, &options)
                || rt.store.has::<PrecomputedSummary>(agent)
                || rt.store.has::<ContextStale>(agent)
            {
                return None;
            }
            let last_usage = rt.store.get::<LastUsage>(agent).and_then(|u| u.0.as_ref())?;
            last_usage.usage.context_tokens().filter(|&n| n > 0)?;
            let window = effective_input_limit(rt, agent).filter(|&w| w >= 32_000)?;
            let tail_id = rt
                .store
                .get::<Conversation>(agent)?
                .entries()
                .next_back()?
                .id;
            if rt
                .store
                .get::<SpeculativeAttempted>(agent)
                .is_some_and(|tried| tried.0 == tail_id)
            {
                return None;
            }
            let used = estimate_used_tokens(rt, agent, idle_request_overhead(rt, agent));
            if in_hysteresis_cooldown(rt, agent, used, window, options.summary_percent as usize) {
                return None;
            }
            let spec_tokens = speculative_threshold(window, options.summary_percent);
            if used >= spec_tokens
                && used.saturating_mul(100) < window.saturating_mul(options.summary_percent as usize)
            {
                Some((agent, tail_id))
            } else {
                None
            }
        })
        .collect();
    for (agent, tail_id) in candidates {
        rt.store.insert(agent, SpeculativeAttempted(tail_id));
        let _ = begin(rt, agent, CompactReason::Threshold, false, true);
    }
}

pub(super) fn on_settled(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    if settled.is_turn_call {
        ensure_state(rt, settled.agent);
        if settled.outcome.is_ok() {
            rt.store
                .get_mut::<CompactionState>(settled.agent)
                .unwrap()
                .overflow_attempts = 0;
            return;
        }
        if !matches!(settled.retry_verdict, Some(Verdict::Overflow)) {
            return;
        }
        let attempts = rt
            .store
            .get::<CompactionState>(settled.agent)
            .unwrap()
            .overflow_attempts;
        if attempts >= 3 {
            record_error(
                rt,
                settled.agent,
                "上下文溢出连续自愈3次仍失败，已停止重试".into(),
            );
            return;
        }
        rt.store
            .get_mut::<CompactionState>(settled.agent)
            .unwrap()
            .overflow_attempts += 1;
        // 4 级渐进式溢出自愈：
        // L1 保留最新轮次未读工具输出并裁剪更早输出/旧图片；
        // L2 激进裁剪至 200 tokens（含最新一轮之外的所有较大结果）；
        let conv_tokens = rt
            .store
            .get::<Conversation>(settled.agent)
            .map(|c| memory::estimate_tokens(c.messages()) as usize)
            .unwrap_or(0);
        let l1_keep = effective_input_limit(rt, settled.agent)
            .map(|w| {
                effective_keep_tokens_for(
                    Some(w),
                    conv_tokens,
                    effective_options(rt, settled.agent).keep_percent,
                )
            })
            .unwrap_or(4_000);
        if attempts == 0
            && let Ok(count) = clear_with_opts(rt, settled.agent, l1_keep, false, 500)
            && count > 0
        {
            rt.hold_turn(settled.agent, "context overflow level-1 cleared");
            rt.resume_held_model_request(settled.agent);
            return;
        }
        if let Ok(count) = clear_with_opts(rt, settled.agent, 0, true, 200)
            && count > 0
        {
            rt.hold_turn(settled.agent, "context overflow level-2 cleared");
            rt.resume_held_model_request(settled.agent);
            return;
        }
        // L3 启动隔离 SideCall 摘要；若自身因输入过多失败则 L4 紧急截断保底恢复。
        match begin(rt, settled.agent, CompactReason::Overflow, true, false) {
            Ok(()) => rt.hold_turn(settled.agent, "context overflow summary"),
            Err(error) => {
                if emergency_compact(rt, settled.agent).is_ok() {
                    rt.hold_turn(settled.agent, "context overflow emergency");
                    rt.resume_held_model_request(settled.agent);
                } else {
                    record_error(rt, settled.agent, error);
                }
            }
        }
        return;
    }

    // 追踪已结算工具调用的路径/产物/任务引用
    let Some(tc) = settled.tool_call else {
        return;
    };
    let Ok(Answered::ToolResult { result }) = settled.outcome else {
        return;
    };
    if !result.is_success() {
        return;
    }
    let mut refs = SummaryState::default();
    let mut from_facts = false;
    if let Some(facts) = settled.facts {
        if let Ok(Some(ziagent_core::tool::FilesRead(files))) =
            facts.get::<ziagent_core::tool::FilesRead>()
        {
            for f in files {
                add_tracked(&mut refs, "read_paths", f.path);
            }
            from_facts = true;
        }
        if let Ok(Some(ziagent_core::tool::FilesChanged(files))) =
            facts.get::<ziagent_core::tool::FilesChanged>()
        {
            for f in files {
                add_tracked(&mut refs, "written_paths", f.path);
            }
            from_facts = true;
        }
    }
    if !from_facts
        && matches!(tc.function.name.as_str(), "read" | "write" | "edit")
        && let Some(reg) = rt.tools.get(tc.function.name.as_str())
    {
        let raw_args = Value::Object(tc.function.arguments.clone());
        let touches = reg.compute_footprint(&raw_args);
        let (name, scope) = match touches {
            ziagent_core::tool::Touches::Reads(s) => ("read_paths", s),
            ziagent_core::tool::Touches::Writes(s) => ("written_paths", s),
            _ => ("", ziagent_core::tool::Scope::Paths(Vec::new())),
        };
        if let ziagent_core::tool::Scope::Paths(paths) = scope {
            for path in paths {
                add_tracked(&mut refs, name, path.display().to_string());
            }
        }
    }
    collect_refs_from_tool_content(result.output().as_content(), &mut refs);
    if refs.tracked.is_empty() {
        return;
    }
    if !rt.store.has::<TrackedCache>(settled.agent) {
        rt.store.insert(settled.agent, TrackedCache::default());
    }
    let cache = rt.store.get_mut_untracked::<TrackedCache>(settled.agent).unwrap();
    merge_tracked_sets(&mut cache.0, &refs.tracked);
}

/// L1 archives first; no view edit is published if any archive write fails.
pub fn clear(rt: &mut Runtime, agent: Entity, keep: usize) -> Result<usize, String> {
    clear_with_opts(rt, agent, keep, false, 500)
}

pub(super) fn clear_with_opts(
    rt: &mut Runtime,
    agent: Entity,
    keep: usize,
    latest: bool,
    keep_under: usize,
) -> Result<usize, String> {
    let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
    let clearing = memory::ClearToolOutputs::new(keep).with_keep_under(keep_under);
    let plan = if latest {
        clearing.plan_including_latest(conv)
    } else {
        clearing.plan(conv)
    };
    if plan.cleared.results == 0 {
        return Ok(0);
    }
    let store = rt.store.resource::<SessionStore>().0.clone();
    let mut references = BTreeMap::new();
    let mut archived = Vec::new();
    for (id, _) in plan.entries() {
        let entry = conv
            .index_of(id)
            .and_then(|at| conv.entry(at))
            .ok_or("压缩前缀发生变化")?;
        let bytes = serde_json::to_vec(&entry).map_err(|e| e.to_string())?;
        let artifact = memory::put_artifact(store.as_ref(), &bytes, "application/json")
            .map_err(|e| e.to_string())?;
        references.insert(
            id,
            store
                .local_path(&format!(
                    "{}{}",
                    memory::BLOBS,
                    artifact.uri.trim_start_matches("blob:")
                ))
                .map(|p| ziagent_core::paths::clean_path_str(&p.to_string_lossy()).to_owned())
                .unwrap_or_else(|| artifact.uri.clone()),
        );
        archived.push(Archived {
            id,
            artifact,
            after: ContentHash(String::new()),
        });
    }
    let count = plan.cleared.results;
    let cleared_tokens = plan.cleared.tokens as u64;
    {
        let conv = rt.store.get_mut::<Conversation>(agent).ok_or("Agent不存在")?;
        if !plan.holds(conv) {
            return Err("归档期间前缀变化，未修改视图".into());
        }
        plan.apply_archived(conv, &references, memory::summary_author());
        for item in &mut archived {
            let message = &conv.messages()[conv.index_of(item.id).ok_or("归档目标已移除")?];
            item.after = content_hash(&serde_json::to_vec(message).map_err(|e| e.to_string())?);
        }
        conv.add_aside(Aside::new(
            CLEAR_RECORD,
            memory::summary_author(),
            json!(archived),
        ));
    }
    flush_tracked_cache(rt, agent);
    invalidate_seen_views(rt, agent);
    ensure_state(rt, agent);
    {
        let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
        s.cleared_outputs += count as u64;
        s.last_freed_tokens = Some(cleared_tokens);
    }
    mark_stale(rt, agent);
    Ok(count)
}

pub fn request(rt: &mut Runtime, agent: Entity, focus: &str) -> Result<(), String> {
    if crate::agents::busy_for(rt, agent) {
        return Err("请在当前任务完成后手动压缩".into());
    }
    rt.store.remove::<CompactionCooldown>(agent);
    ensure_state(rt, agent);
    {
        let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
        s.failures = 0;
        s.last_failure_ms = None;
        s.overflow_attempts = 0;
        s.error = None;
    }
    begin(
        rt,
        agent,
        CompactReason::Asked {
            focus: focus.into(),
        },
        false,
        false,
    )
}

pub(super) fn begin(
    rt: &mut Runtime,
    agent: Entity,
    reason: CompactReason,
    holds_turn: bool,
    speculative: bool,
) -> Result<(), String> {
    begin_with_mode(rt, agent, reason, holds_turn, speculative, false)
}

fn pinned_constraints_prompt(constraints: &[String]) -> Option<String> {
    let mut out = None;
    for constraint in constraints.iter().map(|constraint| constraint.trim()) {
        if constraint.is_empty() {
            continue;
        }
        let text = out.get_or_insert_with(String::new);
        if text.is_empty() {
            text.push_str(
                "Immutable user constraints; preserve them exactly and never weaken, reinterpret, or omit them:\n<pinned-constraints>\n",
            );
        }
        text.push_str("- ");
        text.push_str(constraint);
        text.push('\n');
    }
    if let Some(text) = &mut out {
        text.push_str("</pinned-constraints>");
    }
    out
}

fn fork_compaction_prompt(
    keep: usize,
    reason: &CompactReason,
    previous_summary: &str,
    pinned_objective: &str,
    pinned_constraints: &[String],
) -> String {
    let prompts = &policy(keep).summarizer.prompts;
    let mut out = format!(
        "{}\n\n{}\n\nDo NOT call any tools. Summarize strictly the conversation prefix shown before this checkpoint.",
        prompts.system, prompts.initial
    );
    if !pinned_objective.trim().is_empty() {
        out.push_str("\n\nHistorical session origin (not necessarily the active task):\n<pinned-objective>\n");
        out.push_str(pinned_objective.trim());
        out.push_str("\n</pinned-objective>");
    }
    if let Some(constraints) = pinned_constraints_prompt(pinned_constraints) {
        out.push_str("\n\n");
        out.push_str(&constraints);
    }
    if !previous_summary.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(&prompts.update);
        out.push_str("\n<previous-summary>\n");
        out.push_str(previous_summary.trim());
        out.push_str("\n</previous-summary>");
    }
    if let CompactReason::Asked { focus } = reason
        && !focus.trim().is_empty()
    {
        out.push_str("\n\nUser focus: ");
        out.push_str(focus.trim());
    }
    out.push_str("\n\n");
    out.push_str(&prompts.format);
    out
}

pub(super) fn begin_with_mode(
    rt: &mut Runtime,
    agent: Entity,
    reason: CompactReason,
    holds_turn: bool,
    speculative: bool,
    background: bool,
) -> Result<(), String> {
    ensure_state(rt, agent);
    let options = effective_options(rt, agent);
    if !matches!(reason, CompactReason::Asked { .. }) {
        maybe_reset_cooldown(rt, agent, &options);
    }
    if rt.store.get::<CompactionState>(agent).unwrap().failures >= options.max_failures {
        return Err("连续摘要失败，自动压缩已熔断；请检查错误后显式/compact重试".into());
    }
    if busy_for(rt, Some(agent)) {
        return Err("该Agent正在压缩".into());
    }
    let connection = match options.model.as_deref() {
        Some(model) => rt.store.resource::<Models>().connect(model)?,
        None => rt
            .store
            .get::<Connection>(agent)
            .cloned()
            .ok_or("模型未连接")?,
    };
    flush_tracked_cache(rt, agent);
    ziagent_runtime::cold_offload::hydrate_live_in_place(&mut rt.store, agent);
    let mut plan_spec = (*connection.spec).clone();
    if let Some(effective_window) = effective_input_limit(rt, agent)
        && effective_window > 0
        && plan_spec.input_limit().map(|orig| orig as usize) != Some(effective_window)
    {
        let capped = u32::try_from(effective_window).unwrap_or(u32::MAX);
        plan_spec.context_window = Some(capped);
        plan_spec.max_input_tokens = None;
    }
    if let Some(max_out) = rt.store.get::<MaxOutputTokens>(agent).and_then(|m| m.0) {
        plan_spec.max_output_tokens = Some(max_out);
    }
    let window = effective_input_limit(rt, agent);
    crate::user_hooks::fire_simple_event(
        rt,
        agent,
        crate::user_hooks::config::HookEventKind::PreCompact,
        serde_json::json!({
            "trigger": match &reason {
                CompactReason::Asked { .. } => "manual",
                _ => "auto",
            }
        }),
    );
    let (keep, mut plan, prefix, prev_summary, is_valid_fork_prefix) = {
        let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
        let total = memory::estimate_tokens(conv.messages()) as usize;
        let tail_tokens = conv
            .messages()
            .get(memory::summarized_prefix(conv).saturating_add(1)..)
            .map_or(0, memory::estimate_tokens) as usize;
        let keep = effective_keep_tokens_for(window, if total < 16_000 { tail_tokens } else { total }, options.keep_percent);
        let p = policy(keep);
        let previous = continuation::previous(conv);
        let prev_summary = previous.summary.clone();
        let Some(plan) = p
            .plan_summary(conv, &previous, &reason, &plan_spec)
            .map_err(|e| e.to_string())?
        else {
            return Err("当前没有可压缩的完整前缀".into());
        };
        let end = plan
            .keep_from
            .and_then(|id| conv.index_of(id))
            .unwrap_or(conv.messages().len());
        let valid_fork = end > 0
            && ziagent_core::conversation::pairing::validate(&conv.messages()[..end]).is_ok();
        let prefix = continuation::Prefix::capture(conv, end);
        (keep, plan, prefix, prev_summary, valid_fork)
    };
    tracked(rt, agent, &mut plan.state);
    crate::quality::attach_pinned_constraints(rt, agent, &mut plan.state);
    attach_pinned_objective(rt, agent, &mut plan.state);
    let is_overflow = matches!(reason, CompactReason::Overflow);
    let cache_likely_warm = is_cache_warm(rt, agent);
    let use_cache_safe_fork =
        options.model.is_none() && !is_overflow && is_valid_fork_prefix && cache_likely_warm;
    if speculative && !use_cache_safe_fork && options.model.is_none() {
        return Err("投机预压缩等待安全分叉边界".into());
    }
    let req = if use_cache_safe_fork
        && let Some(fork_req) = rt.build_cache_safe_fork_request(
            agent,
            Some(prefix.len()),
            fork_compaction_prompt(
                keep,
                &reason,
                &prev_summary,
                &plan.state.pinned_objective,
                &plan.state.pinned_constraints,
            ),
        )
    {
        // Cache-Safe Fork：严格发送待压缩前缀 0..cut，与主会话共享 tools / system / 前缀 / cache_key / 缓存断点。
        fork_req.on(connection)
    } else {
        if let Some(constraints) = pinned_constraints_prompt(&plan.state.pinned_constraints) {
            let mut preamble = plan
                .request
                .system_instructions()
                .unwrap_or_default()
                .to_owned();
            if !preamble.is_empty() {
                preamble.push_str("\n\n");
            }
            preamble.push_str(&constraints);
            plan.request = plan.request.clone().preamble(preamble);
        }
        plan.request.tools.clear();
        plan.request.tool_choice = None;
        plan.request.options.cache = Some(ziagent_core::completion::CacheRetention::None);
        plan.request.options.cache_key = None;
        plan.request.cache_points.clear();
        plan.request.options.reasoning = connection
            .spec
            .reasoning
            .named("off")
            .ok()
            .or_else(|| connection.spec.reasoning.named("low").ok())
            .and_then(|c| c.reasoning)
            .or_else(|| match &connection.spec.reasoning {
                ziagent_core::catalog::ReasoningSupport::Listed {
                    budget: Some(range),
                    ..
                } => Some(Reasoning::Budget {
                    tokens: *range.start(),
                }),
                _ => None,
            });
        ModelRequest::new(plan.request.clone()).on(connection)
    };

    let owns_run = !holds_turn
        && !speculative
        && !background
        && ziagent_runtime::execution::owner(&rt.store, agent).is_none();
    if owns_run {
        ziagent_runtime::execution::begin(rt, agent, "压缩上下文").map_err(|e| e.to_string())?;
    }
    let effect_id = if speculative {
        rt.start_non_blocking_side_call(agent, "ziagent.compaction", req)
    } else if background {
        rt.start_background_side_call(agent, "ziagent.compaction", req)
    } else {
        rt.start_side_call(agent, "ziagent.compaction", req)
    }
    .map_err(|e| e.to_string())?;
    rt.store.resource_mut::<PendingCompactions>().0.insert(
        agent,
        PendingSummary {
            effect_id,
            agent,
            holds_turn,
            owns_run,
            speculative,
            is_overflow,
            plan,
            prefix,
        },
    );
    if !speculative {
        let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
        s.status = "running".into();
        s.error = None;
    }
    Ok(())
}

pub(super) fn prepare(rt: &mut Runtime, agent: Entity, model: &mut ModelRequest) -> PrepareAction {
    // Background summaries must resume a turn that arrives during the fold. A speculative
    // summary never blocks a request until the threshold check below promotes it.
    if let Some(pending) = rt.store.resource_mut::<PendingCompactions>().0.get_mut(&agent)
        && !pending.speculative
    {
        pending.holds_turn = true;
        return PrepareAction::Hold("context compaction running".into());
    }
    let options = effective_options(rt, agent);
    if !options.auto_compact {
        return PrepareAction::Continue;
    }
    let summary_pct = options.summary_percent as usize;
    let Some(window) = effective_input_limit(rt, agent).filter(|&w| w > 0) else {
        return PrepareAction::Continue;
    };
    let overhead = request_overhead(model);
    let after = estimate_used_tokens(rt, agent, overhead);
    // 严禁在 75% 窗口处原地改写旧工具结果（会击穿 100% 历史 KV 前缀缓存）；
    // 保持历史严格 append-only 直至 summary_pct 触发 Cache-Safe Fork 摘要，仅在 95%+ 无法切分或真实 Overflow 时才启用 L1 紧急归档。
    if after.saturating_mul(100) >= window.saturating_mul(summary_pct) {
        if in_hysteresis_cooldown(rt, agent, after, window, summary_pct) {
            let force_clear_pct = if summary_pct <= 96 {
                96
            } else {
                summary_pct.saturating_add(1)
            };
            if after.saturating_mul(100) >= window.saturating_mul(force_clear_pct)
                && let Ok(cleared) = clear_with_opts(rt, agent, 4_000, false, 200)
                && cleared > 0
            {
                let mut history = rt.store.get::<Conversation>(agent).unwrap().request_view();
                ziagent_runtime::cold_offload::hydrate_request_view(&rt.store, agent, &mut history);
                model.history = Some(history);
            }
            return PrepareAction::Continue;
        }
        if let Some(pre) = rt.store.remove::<PrecomputedSummary>(agent)
            && apply_precomputed(rt, agent, &pre).is_ok()
        {
            let mut history = rt.store.get::<Conversation>(agent).unwrap().request_view();
            ziagent_runtime::cold_offload::hydrate_request_view(&rt.store, agent, &mut history);
            model.history = Some(history);
            return PrepareAction::Continue;
        }
        // 若正在进行投机预压缩，将其升级为阻塞式等待（避免重复发两次请求）。
        if let Some(pending) = rt
            .store
            .resource_mut::<PendingCompactions>()
            .0
            .get_mut(&agent)
            && pending.speculative
        {
            pending.speculative = false;
            pending.holds_turn = true;
            let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
            s.status = "running".into();
            return PrepareAction::Hold("context compaction running".into());
        }
        match begin(rt, agent, CompactReason::Threshold, true, false) {
            Ok(()) => return PrepareAction::Hold("context compaction running".into()),
            Err(error) if error == "当前没有可压缩的完整前缀" => {
                if after.saturating_mul(100) >= window.saturating_mul(summary_pct.max(95))
                    && let Ok(cleared) = clear_with_opts(rt, agent, 0, false, 200)
                    && cleared > 0
                {
                    let mut history = rt.store.get::<Conversation>(agent).unwrap().request_view();
                    ziagent_runtime::cold_offload::hydrate_request_view(&rt.store, agent, &mut history);
                    model.history = Some(history);
                }
            }
            Err(error) => record_error(rt, agent, error),
        }
    }
    PrepareAction::Continue
}

pub(super) fn apply_precomputed(rt: &mut Runtime, agent: Entity, pre: &PrecomputedSummary) -> Result<(), String> {
    let (before_tokens, after_tokens, replaced, summary_id) = {
        let conv = rt.store.get_mut::<Conversation>(agent).ok_or("Agent已结束")?;
        let keep = pre.prefix.boundary(conv, pre.keep_from)?;
        let end = pre.prefix.len();
        let replaced: Vec<ziagent_core::conversation::Entry> = (0..end).filter_map(|i| conv.entry(i)).collect();
        let before = memory::estimate_tokens(conv.messages());
        let mut state = pre.state.clone();
        continuation::attach(conv, 0..end, &mut state);
        memory::apply_summary(conv, keep, &state).ok_or("摘要锚点已变化")?;
        let summary_id = conv.id(0);
        let after = memory::estimate_tokens(conv.messages());
        (before, after, replaced, summary_id)
    };
    record_compacted_ui(rt, agent, summary_id, replaced);
    flush_tracked_cache(rt, agent);
    sync_tracked_from_summary(rt, agent, &pre.state.tracked);
    complete(rt, agent, before_tokens.saturating_sub(after_tokens));
    Ok(())
}

pub(super) fn record_error(rt: &mut Runtime, agent: Entity, error: String) {
    ensure_state(rt, agent);
    let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
    s.status = "failed".into();
    s.failures = s.failures.saturating_add(1);
    s.last_failure_ms = Some(ziagent_core::now_ms());
    s.error = Some(error);
}

pub(crate) fn extract_json_object(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(start) = trimmed.find('{') else {
        return trimmed;
    };
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in trimmed[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &trimmed[start..start + offset + 1];
                }
            }
            _ => {}
        }
    }
    &trimmed[start..]
}

pub(crate) fn parse_slots(raw: &str) -> Result<Slots, String> {
    let extracted = extract_json_object(raw);
    if let Ok(slots) = serde_json::from_str::<Slots>(extracted) {
        return Ok(slots);
    }
    parse_markdown_slots(raw).ok_or_else(|| {
        format!(
            "summary does not match 8-slot contract; keeping prior view: {}",
            serde_json::from_str::<Slots>(extracted).unwrap_err()
        )
    })
}

pub(super) fn parse_markdown_slots(raw: &str) -> Option<Slots> {
    let mut section = "";
    let mut goal_lines = Vec::new();
    let mut decisions = Vec::new();
    let mut failures = Vec::new();
    let mut done = Vec::new();
    let mut in_progress = Vec::new();
    let mut blocked = Vec::new();
    let mut next = Vec::new();
    let mut critical = Vec::new();
    let mut headings = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed.strip_prefix("## ").or_else(|| trimmed.strip_prefix("### ")) {
            let lower = h.trim().to_ascii_lowercase();
            let matched = if h.contains("目标") || lower.starts_with("goal") {
                Some("goal")
            } else if h.contains("决策") || lower.contains("decision") {
                Some("decisions")
            } else if h.contains("失败") || h.contains("教训") || lower.contains("fail") {
                Some("failures")
            } else if h.contains("已完成") || lower == "done" {
                Some("done")
            } else if h.contains("进行中") || lower.contains("in progress") || lower == "in_progress" {
                Some("in_progress")
            } else if h.contains("阻塞") || lower.starts_with("block") {
                Some("blocked")
            } else if h.contains("下一步") || h.contains("未完成") || lower.starts_with("next") {
                Some("next")
            } else if h.contains("关键上下文") || h.contains("产物") || lower.contains("critical") {
                Some("critical")
            } else {
                None
            };
            if let Some(s) = matched {
                section = s;
                headings += 1;
                continue;
            }
        }
        if trimmed.is_empty() || section.is_empty() {
            continue;
        }
        let item = trimmed.strip_prefix("- ").unwrap_or(trimmed).to_owned();
        match section {
            "goal" => goal_lines.push(trimmed.to_owned()),
            "decisions" => decisions.push(item),
            "failures" => failures.push(item),
            "done" => done.push(item),
            "in_progress" => in_progress.push(item),
            "blocked" => blocked.push(item),
            "next" => next.push(item),
            "critical" => critical.push(item),
            _ => {}
        }
    }
    let goal_contract = goal_lines.join("\n");
    if headings < 2 || goal_contract.trim().is_empty() {
        return None;
    }
    Some(Slots {
        goal_contract,
        decisions,
        failures,
        done,
        in_progress,
        blocked,
        next,
        critical,
    })
}

pub(super) fn finish(rt: &mut Runtime) {
    let ready: Vec<(Entity, EffectId)> = rt
        .store
        .resource::<PendingCompactions>()
        .0
        .iter()
        .filter(|(_, p)| {
            rt.side_calls
                .get(&p.effect_id)
                .is_none_or(|s| s.settled)
        })
        .map(|(&agent, p)| (agent, p.effect_id))
        .collect();
    for (agent, effect_id) in ready {
        let Some(pending) = rt.store.resource_mut::<PendingCompactions>().0.remove(&agent) else {
            continue;
        };
        let outcome = rt.take_side_call_outcome(effect_id);
        let cancelled = outcome.as_ref().is_some_and(|o| {
            o.as_ref()
                .err()
                .is_some_and(|e| e.kind == ziagent_core::error::ErrorKind::Cancelled)
        });
        let raw_summary_err = outcome.as_ref().and_then(|o| o.as_ref().err().cloned());
        let result: Result<String, String> = outcome
            .ok_or_else(|| "compaction produced no outcome".to_owned())
            .and_then(|o| match o {
                Ok(Answered::Completion(r)) => {
                    memory::Summarizer::summary_text(&r).map_err(|e| e.to_string())
                }
                Err(e) => Err(format!("compaction request failed: {e}")),
                _ => Err("compaction returned no model text".into()),
            })
            .and_then(|text| {
                parse_slots(&text).and_then(|mut slots| {
                    if slots.goal_contract.trim().is_empty() {
                        let has_other = !slots.decisions.is_empty()
                            || !slots.failures.is_empty()
                            || !slots.done.is_empty()
                            || !slots.in_progress.is_empty()
                            || !slots.blocked.is_empty()
                            || !slots.next.is_empty()
                            || !slots.critical.is_empty();
                        if has_other {
                            slots.goal_contract = "Continue current session goals and pending obligations".into();
                        } else {
                            return Err("summary omitted goal/contract; keeping prior view".into());
                        }
                    }
                    Ok(slots.text())
                })
            });
        if pending.speculative {
            if let Ok(text) = result {
                let mut state = pending.plan.state.clone();
                state.summary = text;
                rt.store.insert(
                    pending.agent,
                    PrecomputedSummary {
                        prefix: pending.prefix,
                        keep_from: pending.plan.keep_from,
                        state,
                    },
                );
            }
            if pending.holds_turn && rt.turns.contains_key(&pending.agent) {
                rt.resume_held_model_request(pending.agent);
            }
            continue;
        }
        let mut result = result.and_then(|text| apply(rt, &pending, text));
        // Level-4 紧急恢复：若溢出摘要自身被模型长度截断、413 过载或格式解析失败，执行对齐安全边界的确定性尾部截断并保留状态账本。
        let summary_overflowed = raw_summary_err.as_ref().is_some_and(|e| {
            let m = e.message.to_ascii_lowercase();
            e.is_context_overflow()
                || e.http_status == Some(413)
                || m.contains("context")
                || m.contains("token")
                || m.contains("too long")
                || m.contains("payload too large")
                || m.contains("overflow")
                || m.contains("length")
        }) || result.as_ref().is_err_and(|msg| {
            let lower = msg.to_ascii_lowercase();
            lower.contains("output limit")
                || lower.contains("empty")
                || msg.contains("摘要")
        });
        if result.is_err()
            && pending.is_overflow
            && !cancelled
            && summary_overflowed
            && emergency_compact(rt, pending.agent).is_ok()
        {
            result = Ok(());
        }
        if pending.owns_run {
            let report = result.as_ref().map(|_| ()).map_err(|e| {
                ziagent_core::error::ErrorReport::new(
                    if cancelled {
                        ziagent_core::error::ErrorKind::Cancelled
                    } else {
                        ziagent_core::error::ErrorKind::Response
                    },
                    e.clone(),
                )
            });
            ziagent_runtime::execution::finish_auxiliary(rt, pending.agent, report);
        }
        let succeeded = result.is_ok();
        if let Err(error) = result {
            if cancelled {
                ensure_state(rt, pending.agent);
                let state = rt.store.get_mut::<CompactionState>(pending.agent).unwrap();
                state.status = "cancelled".into();
                state.error = Some("用户取消压缩；原视图保留".into());
            } else {
                record_error(rt, pending.agent, error);
            }
        }
        // 溢出自愈压缩彻底失败时，不得拿未压缩的超大原始请求盲目重撞模型，避免死循环与消耗重试次数。
        if pending.holds_turn && rt.turns.contains_key(&pending.agent) {
            if succeeded || !pending.is_overflow {
                rt.resume_held_model_request(pending.agent);
            } else if !cancelled {
                rt.stop_agent(
                    pending.agent,
                    ziagent_core::conversation::StopCause::Plugin {
                        by: "ziagent.compaction".into(),
                        why: "上下文溢出压缩失败，已中止本轮以避免重复溢出".into(),
                    },
                    false,
                );
            }
        }
    }
}


pub(super) fn apply(rt: &mut Runtime, p: &PendingSummary, text: String) -> Result<(), String> {
    if p.holds_turn && !rt.turns.contains_key(&p.agent) {
        return Err("当前任务已停止；原视图未替换".into());
    }
    let (before_tokens, after_tokens, summary_snapshot, replaced, summary_id) = {
        let conv = rt.store.get_mut::<Conversation>(p.agent).ok_or("Agent已结束")?;
        let keep = p.prefix.boundary(conv, p.plan.keep_from)?;
        let end = p.prefix.len();
        let replaced: Vec<ziagent_core::conversation::Entry> = (0..end).filter_map(|i| conv.entry(i)).collect();
        let before = memory::estimate_tokens(conv.messages());
        let mut state = p.plan.state.clone();
        state.summary = text;
        let summary_snapshot = state.summary.clone();
        continuation::attach(conv, 0..end, &mut state);
        memory::apply_summary(conv, keep, &state).ok_or("摘要锚点已变化")?;
        let summary_id = conv.id(0);
        let after = memory::estimate_tokens(conv.messages());
        (before, after, summary_snapshot, replaced, summary_id)
    };
    record_compacted_ui(rt, p.agent, summary_id, replaced);
    if let Some(bridge) = rt
        .store
        .get_resource::<crate::personal_companion::PersonalCompanionBridge>()
        .cloned()
    {
        bridge.0.on_compaction_snapshot(&summary_snapshot);
    }
    sync_tracked_from_summary(rt, p.agent, &p.plan.state.tracked);
    complete(rt, p.agent, before_tokens.saturating_sub(after_tokens));
    Ok(())
}

fn invalidate_seen_views(rt: &Runtime, agent: Entity) {
    if let (Some(shared), Some(agent_id)) = (
        rt.store.get_resource::<crate::extensions::SharedSeen>(),
        rt.store.get::<AgentId>(agent),
    ) {
        shared.0.invalidate_views_scoped(&agent_id.0);
    }
}

pub(super) fn complete(rt: &mut Runtime, agent: Entity, freed_tokens: u64) {
    mark_stale(rt, agent);
    invalidate_seen_views(rt, agent);
    ensure_state(rt, agent);
    let state = rt.store.get_mut::<CompactionState>(agent).unwrap();
    state.status = "completed".into();
    state.failures = 0;
    state.last_failure_ms = None;
    state.summaries += 1;
    state.last_freed_tokens = Some(freed_tokens);
    state.error = None;
    let compacted_tail = rt
        .store
        .get::<Conversation>(agent)
        .and_then(|c| c.entries().next_back().map(|e| e.id));
    let after_used = estimate_used_tokens(rt, agent, idle_request_overhead(rt, agent));
    rt.store.insert(
        agent,
        CompactionCooldown {
            compacted_tail,
            after_used,
        },
    );
    crate::quality::mark_compaction_resumed(rt, agent);
    crate::user_hooks::fire_simple_event(
        rt,
        agent,
        crate::user_hooks::config::HookEventKind::PostCompact,
        serde_json::json!({
            "trigger": "compact",
            "freed_tokens": freed_tokens,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_tail_budget_invalidates_speculation_and_cooldown() {
        let mut rt = Runtime::new();
        rt.store.init_resource::<CompactionOptions>();
        let agent = rt.store.spawn();
        let mut conv = Conversation::default();
        let id = conv.push(ziagent_core::completion::Message::user("latest"));
        rt.store.insert(agent, conv);
        rt.store.insert(agent, SpeculativeAttempted(id));
        rt.store.insert(agent, CompactionCooldown { compacted_tail: None, after_used: 80_000 });
        assert!(in_hysteresis_cooldown(&rt, agent, 84_999, 100_000, 78));
        assert!(!in_hysteresis_cooldown(&rt, agent, 85_000, 100_000, 78));
        for (trigger, keep) in [(60, 1), (78, 5), (90, 8), (95, 25), (100, 40)] {
            set_options(&mut rt, agent, None, Some(trigger), Some(keep)).unwrap();
            let opts = effective_options(&rt, agent);
            assert_eq!((opts.summary_percent, opts.keep_percent), (trigger, keep));
            assert_eq!(effective_keep_tokens_for(Some(500_000), 300_000, keep), 5_000 * keep as usize);
            assert_eq!(effective_keep_tokens_for(None, 10_000, keep), 100 * keep as usize);
        }
        assert_eq!(effective_keep_tokens_for(Some(100_000), 20_000, 1), 4_000);
        assert_eq!(effective_keep_tokens_for(Some(500_000), 20_000, 40), 15_000);
        for (trigger, keep) in [(59, 8), (120, 8), (95, 0), (95, 41)] {
            assert!(set_options(&mut rt, agent, None, Some(trigger), Some(keep)).is_err());
        }
        assert!(!rt.store.has::<CompactionCooldown>(agent));
        assert!(!rt.store.has::<SpeculativeAttempted>(agent));
    }

    #[test]
    fn pinned_constraints_prompt_preserves_order_and_omits_blanks() {
        let constraints = vec!["  不发布  ".into(), "".into(), "禁止 MCP".into()];
        assert_eq!(
            pinned_constraints_prompt(&constraints).as_deref(),
            Some(
                "Immutable user constraints; preserve them exactly and never weaken, reinterpret, or omit them:\n<pinned-constraints>\n- 不发布\n- 禁止 MCP\n</pinned-constraints>"
            )
        );
        assert_eq!(pinned_constraints_prompt(&[" ".into()]), None);
    }

    #[test]
    fn fork_prompt_keeps_fixed_constraints_outside_previous_summary() {
        let prompt = fork_compaction_prompt(
            1,
            &CompactReason::Threshold,
            "old summary",
            "original goal",
            &["禁止 MCP".into()],
        );
        assert!(prompt.contains("<pinned-objective>\noriginal goal\n</pinned-objective>"));
        assert!(prompt.contains("<pinned-constraints>\n- 禁止 MCP\n</pinned-constraints>"));
        assert!(prompt.find("<pinned-objective>").unwrap() < prompt.find("<pinned-constraints>").unwrap());
        assert!(prompt.contains("<previous-summary>\nold summary\n</previous-summary>"));
    }
}


pub fn cancel(rt: &mut Runtime, agent: Entity) {
    if let Some(pending) = rt.store.resource_mut::<PendingCompactions>().0.remove(&agent) {
        if let Some(mut slot) = rt.side_calls.remove(&pending.effect_id)
            && let Some(a) = slot.abort.take()
        {
            a.abort();
        }
        if pending.speculative && !pending.owns_run && !pending.holds_turn {
            return;
        }
        ensure_state(rt, agent);
        let s = rt.store.get_mut::<CompactionState>(agent).unwrap();
        s.status = "cancelled".into();
        s.error = Some("用户取消压缩；原视图保留".into());
        if pending.owns_run {
            ziagent_runtime::execution::finish_auxiliary(
                rt,
                agent,
                Err(ziagent_core::error::ErrorReport::new(
                    ziagent_core::error::ErrorKind::Cancelled,
                    "用户取消压缩",
                )),
            );
        }
    }
}

pub(super) fn cancel_on_exit(rt: &mut Runtime) {
    let agents: Vec<Entity> = rt
        .store
        .resource::<PendingCompactions>()
        .0
        .keys()
        .copied()
        .collect();
    for agent in agents {
        cancel(rt, agent);
    }
}
