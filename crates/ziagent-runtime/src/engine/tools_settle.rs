//! 流式只读工具预派发、工具批次调度/结算、SideCall/Programmatic 结算与失败收尾。
use super::*;

pub(super) fn stateful_reply_to_outcome(
    reply: Result<StatefulReply, ErrorReport>,
) -> Option<(Result<Answered, ErrorReport>, Option<ToolResultContext>)> {
    match reply {
        Ok(StatefulReply::Immediate(res)) => Some((Ok(Answered::ToolResult { result: res }), None)),
        Ok(StatefulReply::ImmediateWithFacts(res, facts)) => {
            Some((Ok(Answered::ToolResult { result: res }), Some(facts)))
        }
        Ok(StatefulReply::Pending) => None,
        Err(err) => Some((Err(err), None)),
    }
}

fn append_post_tool_notes(
    rt: &mut Runtime,
    agent: Entity,
    outcome: &mut Result<Answered, ErrorReport>,
    notes: Vec<String>,
) {
    let cleaned: Vec<String> = notes
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        return;
    }
    let note_block = format!("<hook_note>\n{}\n</hook_note>", cleaned.join("\n"));
    if let Ok(Answered::ToolResult { result }) = outcome {
        if let Some(text) = result.output().as_text() {
            let merged = if text.is_empty() {
                note_block
            } else {
                format!("{text}\n\n{note_block}")
            };
            *result = result
                .clone()
                .with_output(ziagent_core::tool::ToolOutput::text(merged));
            return;
        }
        let mut parts = result.output().as_content().to_vec();
        parts.push(ziagent_core::message::ToolResultContent::text(note_block.clone()));
        if let Ok(output) = ziagent_core::tool::ToolOutput::content(parts) {
            *result = result.clone().with_output(output);
            return;
        }
    }
    rt.push_hook_overlay(agent, "ziagent.hook_note", note_block);
}

impl Runtime {
    pub(super) fn try_pre_dispatch_tool(&mut self, agent: Entity, turn_id: u64, mut call: ToolCall) {
        if call.function.invalid_arguments.is_some() {
            return;
        }
        let Some(registered) = self.tools.get(call.function.name.as_str()).cloned() else {
            return;
        };
        if registered.deferred.is_some()
            && !self
                .store
                .get::<LoadedTools>(agent)
                .is_some_and(|l| l.0.contains(&registered.name))
        {
            return;
        }
        ziagent_core::tool::normalize_tool_args_in_place(
            &registered.def.parameters,
            &mut call.function.arguments,
        );
        // 缺有效说明时不预派发：交回常规路径由 prepare_tool_call 明确拒绝，
        // 否则预派发会绕过必填校验直接执行。
        if ziagent_core::tool::intent_summary_of(&call.function.arguments).is_none() {
            return;
        }
        let raw_args = serde_json::Value::Object(call.function.arguments.clone());
        let allow_pre = registered.can_pre_dispatch()
            || (matches!(registered.handler, ToolHandler::Async(_))
                && is_readonly_shell_call(&registered.name, &raw_args));
        if !allow_pre {
            return;
        }
        let pending_pre = self
            .turns
            .get(&agent)
            .map(|t| t.pre_dispatched.len() as u64)
            .unwrap_or(0);
        if !execution::precheck_tool_budget(self, agent, pending_pre) {
            return;
        }
        let ToolHandler::Async(handler) = registered.handler.clone() else {
            return;
        };
        let effect_id = self.effects.next_id();
        let pre_notes = self.run_pre_tool_transform_hooks(agent, turn_id, effect_id, false, &mut call);
        for note in pre_notes {
            self.push_hook_overlay(agent, "ziagent.hook_note", note);
        }
        let raw_args = serde_json::Value::Object(call.function.arguments.clone());
        let footprint = registered.compute_footprint(&raw_args);
        let verdict = self.gate_tool_call(agent, effect_id, &call, &footprint, false);
        if verdict != GateVerdict::Allow {
            return;
        }
        self.emit_tool_started(agent, turn_id, &call.id, effect_id, &registered, &raw_args);
        let created_at = Instant::now();
        let model_effect = self.turns.get(&agent).and_then(|t| t.model_effect);
        let turn_index = self.turns.get(&agent).map(|t| t.index);
        let execution = execution::build_execution_ref(
            &self.store,
            agent,
            effect_id,
            model_effect,
            turn_index,
            None,
            false,
            None,
        );
        let handle = self.spawn_async_tool_effect(
            agent,
            turn_id,
            model_effect,
            "pre_dispatch",
            call.id.clone(),
            effect_id,
            &registered,
            &raw_args,
            execution,
            handler,
            None,
        );

        if let Some(turn) = self.turns.get_mut(&agent)
            && turn.turn_id == turn_id
        {
            turn.pre_dispatched.insert(
                call.id,
                PreDispatchedTool {
                    effect_id,
                    created_at,
                    started_at: created_at,
                    abort: handle.abort_handle(),
                    settled: None,
                },
            );
        }
    }

    pub(super) fn prepare_tool_call(
        &self,
        agent: Entity,
        call: &mut ToolCall,
        validate_args: bool,
    ) -> Result<crate::tools::RegisteredTool, ErrorReport> {
        let tool_name = call.function.name.as_str();
        let Some(registered) = self.tools.get(tool_name).cloned() else {
            let names = self.tools.names();
            return Err(ErrorReport::new(
                ErrorKind::Tool(ToolErrorKind::NotFound),
                feedback::unknown_tool_feedback(tool_name, names.iter().map(String::as_str)),
            ));
        };
        if let Some(deferred) = &registered.deferred
            && !self
                .store
                .get::<LoadedTools>(agent)
                .is_some_and(|l| l.0.contains(&registered.name))
        {
            let msg = deferred.load_hint.clone().unwrap_or_else(|| {
                format!(
                    "Tool {} is not loaded yet; call tool_search(action=\"load\", name=\"{}\") first",
                    registered.name, deferred.capability
                )
            });
            return Err(ErrorReport::new(
                ErrorKind::Tool(ToolErrorKind::NotFound),
                msg,
            ));
        }
        if call.function.invalid_arguments.is_none() {
            ziagent_core::tool::normalize_tool_args_in_place(
                &registered.def.parameters,
                &mut call.function.arguments,
            );
        }
        if validate_args {
            // 顶层模型直达调用必须带本条说明（程序化 ptc 子调用 validate_args=false 豁免，
            // 其外层 ptc 调用已带说明）。先于 schema 通用校验给出可执行的修正指引。
            if ziagent_core::tool::intent_summary_of(&call.function.arguments).is_none() {
                return Err(ErrorReport::new(
                    ErrorKind::Tool(ToolErrorKind::InvalidArgs),
                    format!(
                        "`{tool_name}` requires `intent_summary`: include one complete short purpose sentence for THIS call (aim 22-30 Chinese characters / 11-15 English words; name what is acted on and why, not a terse verb-object label, no trailing period; in the user's language; purpose only \u{2014} no commands, paths, code, or parameters), then call it again. Shown verbatim on the activity row."
                    ),
                ));
            }
            if let Some(bad_msg) = feedback::arguments_refusal(&registered.def.parameters, call) {
                return Err(ErrorReport::new(
                    ErrorKind::Tool(ToolErrorKind::InvalidArgs),
                    bad_msg,
                ));
            }
        }
        Ok(registered)
    }

    pub(super) fn emit_tool_started(
        &self,
        agent: Entity,
        turn_id: u64,
        call_id: &CallId,
        effect_id: EffectId,
        registered: &crate::tools::RegisteredTool,
        raw_args: &serde_json::Value,
    ) {
        let session_id = self
            .store
            .get::<AgentId>(agent)
            .map(|a| a.0.clone())
            .unwrap_or_default();
        let assessment = crate::concurrency::assess_tool_effects(
            &registered.name,
            raw_args,
            registered.metadata.read_only,
        );
        self.tool_events.emit(
            session_id,
            turn_id,
            call_id.to_string(),
            effect_id.as_u64().to_string(),
            1,
            registered.name.as_str(),
            ziagent_core::streaming::ToolEvent::Started {
                args_hash: ziagent_core::tool::content_hash(raw_args.to_string().as_bytes())
                    .0
                    .chars()
                    .take(16)
                    .collect(),
                effects: assessment.effect_labels(),
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_async_tool_effect(
        &mut self,
        agent: Entity,
        turn_id: u64,
        model_effect: Option<EffectId>,
        origin_kind: &'static str,
        call_id: CallId,
        effect_id: EffectId,
        registered: &crate::tools::RegisteredTool,
        raw_args: &serde_json::Value,
        execution: Option<ExecutionRef>,
        handler: ziagent_core::serve::ErasedHandler,
        wait_and_signal: Option<(DepWait, SignalOnDrop)>,
    ) -> tokio::task::JoinHandle<()> {
        let kind = EffectKind::ToolCall {
            name: registered.def.name.to_string(),
            args: raw_args.to_string(),
        };
        let origin = self.dispatch_context(agent, origin_kind, model_effect, execution);
        let mut extra_scopes: Vec<Arc<dyn std::any::Any + Send + Sync>> = self
            .turns
            .get(&agent)
            .map(|t| vec![Arc::new(t.yield_signal.clone()) as Arc<dyn std::any::Any + Send + Sync>])
            .unwrap_or_default();
        let emitter = self.make_tool_event_emitter(
            agent,
            turn_id,
            call_id.to_string(),
            effect_id,
            registered.name.as_str(),
        );
        extra_scopes.push(Arc::new(emitter));
        let fut = self.effects.run_with_scopes(
            effect_id,
            origin,
            extra_scopes,
            handler,
            kind,
            |reply| async move { collect_reply_simple(reply).await },
        );
        let tx = self.async_tx.clone();
        let wake = self.wake.clone();
        self.tokio_handle().spawn(async move {
            let mut signal = match wait_and_signal {
                Some((dep_wait, sig)) => {
                    if !dep_wait.is_empty() {
                        dep_wait.wait().await;
                    }
                    Some(sig)
                }
                None => None,
            };
            let started_at = Instant::now();
            let (outcome, facts) = fut.await;
            if let Some(ref mut sig) = signal {
                sig.fire();
            }
            let _ = tx.send(AsyncEvent::ToolFinished {
                agent,
                turn_id,
                call_id,
                effect_id,
                outcome,
                facts,
                started_at,
                answered_at: Instant::now(),
            });
            wake.notify_host();
        })
    }


    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_turn_tool(
        &mut self,
        agent: Entity,
        turn_id: u64,
        model_effect_id: EffectId,
        reply_id: MessageId,
        call_ref: CallRef,
        mut call: ToolCall,
        effect_id: EffectId,
        dep_wait: DepWait,
        dep_effects: Vec<EffectId>,
        mut done_signal: SignalOnDrop,
    ) {
        let created_at = Instant::now();
        let turn_index = self.turns.get(&agent).map(|t| t.index);
        let execution = execution::build_execution_ref(
            &self.store,
            agent,
            effect_id,
            Some(model_effect_id),
            turn_index,
            Some(reply_id),
            false,
            None,
        );

        let registered = match self.prepare_tool_call(agent, &mut call, true) {
            Ok(registered) => registered,
            Err(err) => {
                done_signal.fire();
                self.push_rejected_tool_slot(
                    agent,
                    turn_id,
                    call_ref,
                    call,
                    effect_id,
                    Touches::Independent,
                    created_at,
                    execution,
                    err,
                );
                return;
            }
        };

        let pre_notes = self.run_pre_tool_transform_hooks(agent, turn_id, effect_id, false, &mut call);
        for note in pre_notes {
            self.push_hook_overlay(agent, "ziagent.hook_note", note);
        }
        let raw_args = serde_json::Value::Object(call.function.arguments.clone());
        let footprint = registered.compute_footprint(&raw_args);
        self.emit_tool_started(agent, turn_id, &call.id, effect_id, &registered, &raw_args);

        let verdict = self.gate_tool_call(agent, effect_id, &call, &footprint, false);
        if let GateVerdict::Refuse(why) = verdict {
            done_signal.fire();
            self.push_rejected_tool_slot(
                agent,
                turn_id,
                call_ref,
                call,
                effect_id,
                footprint,
                created_at,
                execution,
                ErrorReport::new(ErrorKind::Denied, why).refused(),
            );
            return;
        }

        if let Err(err) = execution::admit_operation(
            self,
            agent,
            effect_id,
            execution.as_ref(),
            false,
            Some(&registered.name),
        ) {
            done_signal.fire();
            self.push_rejected_tool_slot(
                agent,
                turn_id,
                call_ref,
                call,
                effect_id,
                footprint,
                created_at,
                execution,
                err,
            );
            return;
        }

        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
            mark_started(&mut conv.0, (&call.id, call_ref));
        }

        let started_ms = now_ms();
        match registered.handler.clone() {
            ToolHandler::Async(handler) => {
                let handle = self.spawn_async_tool_effect(
                    agent,
                    turn_id,
                    Some(model_effect_id),
                    "tool_call",
                    call.id.clone(),
                    effect_id,
                    &registered,
                    &raw_args,
                    execution.clone(),
                    handler,
                    Some((dep_wait, done_signal)),
                );
                let slot = ActiveToolSlot::new(
                    call_ref,
                    call,
                    effect_id,
                    footprint,
                    created_at,
                    created_at,
                    started_ms,
                    Some(handle.abort_handle()),
                    execution,
                );
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.tool_slots.push(slot);
                }
            }
            ToolHandler::Stateful(func) => {
                let slot = ActiveToolSlot::new(
                    call_ref,
                    call.clone(),
                    effect_id,
                    footprint,
                    created_at,
                    created_at,
                    started_ms,
                    None,
                    execution.clone(),
                );
                let unsettled_deps: Vec<EffectId> = self
                    .turns
                    .get(&agent)
                    .map(|turn| {
                        dep_effects
                            .into_iter()
                            .filter(|dep| {
                                turn.tool_slots
                                    .iter()
                                    .any(|s| s.effect_id == *dep && !s.settled)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.tool_slots.push(slot);
                    if !unsettled_deps.is_empty() {
                        turn.deferred_stateful.push(DeferredStatefulCall {
                            call,
                            effect_id,
                            model_effect_id,
                            call_ref,
                            created_at,
                            execution,
                            pending_deps: unsettled_deps,
                            func,
                            done_signal: Some(done_signal),
                        });
                        return;
                    }
                }
                self.invoke_stateful_slot(
                    agent,
                    turn_id,
                    model_effect_id,
                    call_ref,
                    call,
                    effect_id,
                    created_at,
                    execution,
                    func,
                    done_signal,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn invoke_stateful_slot(
        &mut self,
        agent: Entity,
        turn_id: u64,
        model_effect_id: EffectId,
        call_ref: CallRef,
        call: ToolCall,
        effect_id: EffectId,
        created_at: Instant,
        execution: Option<ExecutionRef>,
        func: crate::tools::StatefulToolFn,
        mut done_signal: SignalOnDrop,
    ) {
        let agent_id = self
            .store
            .get::<AgentId>(agent)
            .cloned()
            .unwrap_or_default();
        let stateful_call = StatefulCall {
            agent,
            agent_id,
            effect_id,
            parent: Some(model_effect_id),
            tool_call: call.clone(),
            in_reply: Some(call_ref),
            execution_ref: execution,
        };
        if let Some((outcome, facts)) = stateful_reply_to_outcome(func(self, stateful_call)) {
            done_signal.fire();
            self.settle_tool_slot(
                agent,
                turn_id,
                call.id,
                effect_id,
                outcome,
                facts,
                created_at,
                Instant::now(),
            );
        } else if let Some(turn) = self.turns.get_mut(&agent)
            && let Some(slot) = turn
                .tool_slots
                .iter_mut()
                .find(|s| s.effect_id == effect_id && !s.settled)
        {
            slot.done_signal = Some(done_signal);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_rejected_tool_slot(
        &mut self,
        agent: Entity,
        turn_id: u64,
        call_ref: CallRef,
        call: ToolCall,
        effect_id: EffectId,
        footprint: Touches,
        created_at: Instant,
        execution: Option<ExecutionRef>,
        err: ErrorReport,
    ) {
        let slot = ActiveToolSlot::new(
            call_ref,
            call.clone(),
            effect_id,
            footprint,
            created_at,
            created_at,
            now_ms(),
            None,
            execution,
        );
        if let Some(turn) = self.turns.get_mut(&agent) {
            turn.tool_slots.push(slot);
        }
        self.settle_tool_slot(
            agent,
            turn_id,
            call.id,
            effect_id,
            Err(err),
            None,
            created_at,
            Instant::now(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn settle_tool_slot(
        &mut self,
        agent: Entity,
        turn_id: u64,
        call_id: CallId,
        effect_id: EffectId,
        mut outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        started_at: Instant,
        answered_at: Instant,
    ) {
        if let Some(filter) = self.store.get_resource::<ResultFilter>().cloned()
            && let Some(replaced) = (filter.0)(&outcome)
        {
            outcome = replaced;
        }
        if let Some(slot_call) = self
            .turns
            .get(&agent)
            .filter(|t| t.turn_id == turn_id)
            .and_then(|t| t.tool_slots.iter().find(|s| s.effect_id == effect_id && !s.settled))
            .map(|s| s.call.clone())
        {
            let post_notes = self.run_post_tool_transform_hooks(
                agent,
                turn_id,
                effect_id,
                false,
                &slot_call,
                &mut outcome,
            );
            append_post_tool_notes(self, agent, &mut outcome, post_notes);
        }
        let settled_subcalls = self.programmatic_sub_counts.remove(&effect_id).unwrap_or(0);
        let mut facts = facts.unwrap_or_default();
        let (call_ref, call_clone, created_at, started_ms, execution) = {
            let Some(turn) = self.turns.get_mut(&agent) else {
                return;
            };
            if turn.turn_id != turn_id {
                return;
            }
            let Some(slot) = turn
                .tool_slots
                .iter_mut()
                .find(|s| s.effect_id == effect_id && !s.settled)
            else {
                return;
            };
            if let Ok(Answered::ToolResult { result }) = outcome {
                let tool_name = slot.call.function.name.as_str();
                let spilled = if let Some(custom_limit) = self
                    .tools
                    .get_any(tool_name)
                    .and_then(|t| t.inline_threshold)
                {
                    let base = self
                        .store
                        .get_resource::<execution::ResultStorage>()
                        .map(|s| s.inline_threshold)
                        .unwrap_or(16 * 1024);
                    execution::spill_if_large_with_threshold(
                        &self.store,
                        tool_name,
                        result,
                        &mut facts,
                        base.max(custom_limit),
                        false,
                    )
                } else {
                    execution::spill_if_large(
                        &self.store,
                        tool_name,
                        result,
                        &mut facts,
                        false,
                    )
                };
                outcome = Ok(Answered::ToolResult { result: spilled });
            }
            if let Some(exec) = &slot.execution {
                let _ = facts.insert(exec.clone());
            }
            slot.abort = None;
            slot.started_at = Some(started_at);
            slot.outcome = Some(outcome.clone());
            slot.facts = (!facts.is_empty()).then_some(facts.clone());
            slot.settled = true;
            slot.done_signal = None;
            (
                slot.call_ref,
                slot.call.clone(),
                slot.created_at,
                slot.started_ms,
                slot.execution.clone(),
            )
        };

        let result_for_mark = match &outcome {
            Ok(Answered::ToolResult { result }) => result.clone(),
            Err(err) => ToolResult::failed(ToolExecutionError::from(err.clone())),
            _ => ToolResult::failed(ToolExecutionError::new(
                ToolErrorKind::Other,
                "工具返回了非预期结果类型",
            )),
        };
        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
            mark_settled(&mut conv.0, (&call_id, call_ref), &result_for_mark, || {
                facts.clone()
            });
        }

        if call_clone.function.name.as_str() == "ptc" && settled_subcalls > 0 {
            self.record_ptc_subcalls(agent, settled_subcalls);
        }
        let cid = call_id.to_string();
        self.finalize_settled_tool(
            agent,
            turn_id,
            &cid,
            effect_id,
            &call_clone,
            &outcome,
            &facts,
            execution,
            created_at,
            started_at,
            answered_at,
            started_ms,
            false,
        );

        self.release_deferred_stateful(agent, turn_id, effect_id);
        self.check_tool_batch_complete(agent, turn_id);
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_settled_tool(
        &mut self,
        agent: Entity,
        turn_id: u64,
        call_id: &str,
        effect_id: EffectId,
        call: &ToolCall,
        outcome: &Result<Answered, ErrorReport>,
        facts: &ToolResultContext,
        execution: Option<ExecutionRef>,
        created_at: Instant,
        started_at: Instant,
        answered_at: Instant,
        started_ms: Option<u64>,
        is_programmatic: bool,
    ) {
        let settled_now = Instant::now();
        let round_ms = |d: Duration| (d.as_secs_f64() * 1_000_000.0).round() / 1000.0;
        let timing = ToolTiming {
            dispatch_ms: round_ms(started_at.saturating_duration_since(created_at)),
            execution_ms: round_ms(answered_at.saturating_duration_since(started_at)),
            settle_ms: round_ms(settled_now.saturating_duration_since(answered_at)),
        };
        let facts_ref = (!facts.is_empty()).then_some(facts);
        self.emit_tool_terminal_event(
            agent,
            turn_id,
            call_id,
            effect_id,
            call.function.name.as_str(),
            outcome,
            timing.execution_ms,
        );
        let settled_ctx = SettledEffect {
            agent,
            effect_id,
            is_model_call: false,
            is_turn_call: false,
            is_side_call: false,
            is_programmatic,
            tool_call: Some(call),
            connection: None,
            kind: None,
            outcome,
            facts: facts_ref,
            retry_verdict: None,
            stream_timing: None,
            execution_duration: Some(answered_at.saturating_duration_since(started_at)),
            timing: Some(timing),
            created_at,
        };
        self.run_review_hooks(&settled_ctx);
        execution::record_settled(
            &self.store,
            execution,
            "tool_call",
            Some(call.function.name.as_str()),
            Disposition::Ran,
            outcome,
            facts_ref,
            started_ms,
            now_ms(),
            None,
            Some(&timing),
            false,
        );
    }

    fn release_deferred_stateful(&mut self, agent: Entity, turn_id: u64, settled_effect: EffectId) {
        let ready: Vec<DeferredStatefulCall> = {
            let Some(turn) = self.turns.get_mut(&agent) else {
                return;
            };
            if turn.turn_id != turn_id || turn.deferred_stateful.is_empty() {
                return;
            }
            let mut ready = Vec::new();
            let mut still = Vec::new();
            for mut item in std::mem::take(&mut turn.deferred_stateful) {
                item.pending_deps.retain(|&dep| dep != settled_effect);
                if item.pending_deps.is_empty() {
                    ready.push(item);
                } else {
                    still.push(item);
                }
            }
            turn.deferred_stateful = still;
            ready
        };
        for mut item in ready {
            let sig = item.done_signal.take().unwrap_or_else(|| SignalOnDrop::pair().0);
            self.invoke_stateful_slot(
                agent,
                turn_id,
                item.model_effect_id,
                item.call_ref,
                item.call,
                item.effect_id,
                item.created_at,
                item.execution,
                item.func,
                sig,
            );
        }
    }

    pub(super) fn check_tool_batch_complete(&mut self, agent: Entity, turn_id: u64) {
        let all_settled = self.turns.get(&agent).is_some_and(|t| {
            t.turn_id == turn_id
                && !t.dispatching_tool_batch
                && t.deferred_stateful.is_empty()
                && !t.tool_slots.is_empty()
                && t.tool_slots.iter().all(|s| s.settled)
        });
        if !all_settled {
            return;
        }
        let slots = self
            .turns
            .get_mut(&agent)
            .map(|t| std::mem::take(&mut t.tool_slots))
            .unwrap_or_default();
        let tool_count = slots.len();
        let mut failed_count = 0usize;
        let mut tool_names = Vec::with_capacity(tool_count);
        let mut msg_results = Vec::with_capacity(slots.len());
        let mut facts_pairs = Vec::new();
        for slot in slots {
            tool_names.push(slot.call.function.name.to_string());
            let res = match slot.outcome {
                Some(Ok(Answered::ToolResult { result })) => result,
                Some(Err(err)) => ToolResult::failed(ToolExecutionError::from(err)),
                _ => ToolResult::failed(ToolExecutionError::new(
                    ToolErrorKind::Other,
                    "工具结果缺失",
                )),
            };
            if res.is_error() || res.is_refused() {
                failed_count += 1;
            }
            if let Some(f) = slot.facts
                && !f.is_empty()
            {
                facts_pairs.push((slot.call.id.clone(), f));
            }
            msg_results.push(to_message_tool_result(&slot.call, &res));
        }
        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
            commit_tool_results_with_facts(&mut conv.0, msg_results, facts_pairs);
        }
        let batch_ctx = PostToolBatchContext {
            agent,
            turn_id,
            tool_count,
            failed_count,
            tool_names: &tool_names,
        };
        self.run_post_tool_batch_hooks(&batch_ctx);
        self.launch_model_step(agent, turn_id);
    }

    pub(super) fn settle_side_call(
        &mut self,
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        answered_at: Instant,
    ) {
        let Some((agent, connection, execution, created_at, started_ms)) =
            self.side_calls.get_mut(&effect_id).map(|s| {
                s.abort = None;
                s.outcome = Some(outcome.clone());
                s.settled = true;
                (
                    s.agent,
                    s.connection.clone(),
                    s.execution.clone(),
                    s.created_at,
                    s.started_ms,
                )
            })
        else {
            return;
        };
        if let Ok(Answered::Completion(resp)) = &outcome {
            execution::update_usage(self, effect_id, resp.usage);
        }
        let settled_ctx = SettledEffect {
            agent,
            effect_id,
            is_model_call: true,
            is_turn_call: false,
            is_side_call: true,
            is_programmatic: false,
            tool_call: None,
            connection: Some(&connection),
            kind: None,
            outcome: &outcome,
            facts: facts.as_ref(),
            retry_verdict: None,
            stream_timing: None,
            execution_duration: Some(answered_at.saturating_duration_since(created_at)),
            timing: None,
            created_at,
        };
        self.run_review_hooks(&settled_ctx);
        execution::record_settled_with_model(
            &self.store,
            execution,
            "completion",
            None,
            Disposition::Ran,
            &outcome,
            facts.as_ref(),
            Some(started_ms),
            now_ms(),
            None,
            None,
            false,
            Some(&connection),
            true,
        );
    }

    pub(super) fn settle_programmatic(
        &mut self,
        effect_id: EffectId,
        mut outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        started_at: Instant,
        answered_at: Instant,
    ) {
        let mut facts = facts.unwrap_or_default();
        if let Some((prog_agent, prog_call)) = self
            .programmatic
            .get(&effect_id)
            .map(|p| (p.agent, p.call.clone()))
        {
            let turn_id = self.turns.get(&prog_agent).map(|t| t.turn_id).unwrap_or(0);
            let post_notes = self.run_post_tool_transform_hooks(
                prog_agent,
                turn_id,
                effect_id,
                true,
                &prog_call,
                &mut outcome,
            );
            append_post_tool_notes(self, prog_agent, &mut outcome, post_notes);
        }
        let parent_for_count = self
            .programmatic
            .get(&effect_id)
            .and_then(|p| p.parent_effect);
        let archive_small = match parent_for_count {
            Some(parent_id) => {
                let cnt = self.programmatic_sub_counts.entry(parent_id).or_insert(0);
                *cnt = cnt.saturating_add(1);
                *cnt <= 16
            }
            None => true,
        };
        const PTC_INLINE_THRESHOLD: usize = 256 * 1024;
        let Some((agent, call_clone, execution, created_at, started_ms)) =
            self.programmatic.get_mut(&effect_id).map(|p| {
                if let Ok(Answered::ToolResult { result }) = outcome.clone() {
                    let spilled = execution::spill_if_large_with_threshold(
                        &self.store,
                        p.call.function.name.as_str(),
                        result,
                        &mut facts,
                        PTC_INLINE_THRESHOLD,
                        archive_small,
                    );
                    outcome = Ok(Answered::ToolResult { result: spilled });
                }
                if let Some(exec) = &p.execution {
                    let _ = facts.insert(exec.clone());
                }
                p.abort = None;
                p.started_at = started_at;
                p.outcome = Some(outcome.clone());
                p.facts = (!facts.is_empty()).then_some(facts.clone());
                p.settled = true;
                (
                    p.agent,
                    p.call.clone(),
                    p.execution.clone(),
                    p.created_at,
                    p.started_ms,
                )
            })
        else {
            return;
        };
        let turn_id = self.turns.get(&agent).map(|t| t.turn_id).unwrap_or(0);
        let cid = call_clone.id.to_string();
        self.finalize_settled_tool(
            agent,
            turn_id,
            &cid,
            effect_id,
            &call_clone,
            &outcome,
            &facts,
            execution,
            created_at,
            started_at,
            answered_at,
            Some(started_ms),
            true,
        );
    }

    pub(super) fn fail_turn(&mut self, agent: Entity, turn_id: u64, why: String) {
        if let Some(mut turn) = self.turns.remove(&agent) {
            if turn.turn_id != turn_id {
                self.turns.insert(agent, turn);
                return;
            }
            turn.cancel_tasks();
        }
        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
            conv.0.halt(Halt::Kept);
            conv.0.keep_halted();
            conv.0.end_turn(TurnEnd::Failed { why: why.clone() });
        }
        self.last_outcomes
            .insert(agent, TurnOutcome::Failed(why.clone()));
        self.notices.push(Notice::error(agent, why));
        self.try_finish_root_run(agent);
    }

    pub(super) fn try_finish_root_run(&mut self, agent: Entity) {
        if let Some(root) = execution::owner(&self.store, agent) {
            let probe = self.work_probe.0.clone();
            if !probe(self, root) {
                execution::finish(self, root);
            }
        }
    }

    pub(super) fn make_tool_event_emitter(
        &self,
        agent: Entity,
        turn_id: u64,
        call_id: String,
        effect_id: EffectId,
        tool_name: &str,
    ) -> ziagent_core::tool::ToolEventEmitter {
        let bus = self.tool_events.clone();
        let session_id = self
            .store
            .get::<AgentId>(agent)
            .map(|a| a.0.clone())
            .unwrap_or_default();
        let exec_id = effect_id.as_u64().to_string();
        let tool = tool_name.to_owned();
        ziagent_core::tool::ToolEventEmitter::new(move |ev| {
            // 仅转发中间进度/分片/产物事件，终态由结算路径唯一发射，确保状态机不变量。
            if !ev.is_terminal() && !matches!(ev, ziagent_core::streaming::ToolEvent::Started { .. })
            {
                bus.emit(&session_id, turn_id, &call_id, &exec_id, 1, &tool, ev);
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_tool_terminal_event(
        &self,
        agent: Entity,
        turn_id: u64,
        call_id: &str,
        effect_id: EffectId,
        tool_name: &str,
        outcome: &Result<Answered, ErrorReport>,
        execution_ms: f64,
    ) {
        let session_id = self
            .store
            .get::<AgentId>(agent)
            .map(|a| a.0.clone())
            .unwrap_or_default();
        let terminal_event = match outcome {
            Ok(Answered::ToolResult { result }) if result.is_success() || result.is_skipped() => {
                ziagent_core::streaming::ToolEvent::Settled {
                    status: result.status_name().to_owned(),
                    elapsed_ms: execution_ms,
                    summary: None,
                }
            }
            Ok(Answered::ToolResult { result }) => {
                let err = result.error().or_else(|| result.refusal());
                let kind = err.map(|e| e.kind()).unwrap_or(ToolErrorKind::Other);
                let retryable = err.and_then(|e| e.retryable()).unwrap_or(false);
                let model_can_repair =
                    matches!(kind, ToolErrorKind::InvalidArgs | ToolErrorKind::NotFound);
                ziagent_core::streaming::ToolEvent::Error {
                    kind: kind.as_str().to_owned(),
                    code: err.and_then(|e| e.code().map(str::to_owned)),
                    message: err
                        .map(|e| e.message().to_owned())
                        .unwrap_or_else(|| "tool failed".to_owned()),
                    retryable,
                    model_can_repair,
                }
            }
            Err(err) if err.kind == ErrorKind::Cancelled => {
                ziagent_core::streaming::ToolEvent::Cancelled {
                    reason: err.message.clone(),
                }
            }
            Err(err) => {
                let model_can_repair = matches!(
                    err.kind,
                    ErrorKind::Tool(ToolErrorKind::InvalidArgs | ToolErrorKind::NotFound)
                );
                ziagent_core::streaming::ToolEvent::Error {
                    kind: format!("{:?}", err.kind).to_ascii_lowercase(),
                    code: err.code.clone(),
                    message: err.message.clone(),
                    retryable: err.retryable,
                    model_can_repair,
                }
            }
            Ok(_) => ziagent_core::streaming::ToolEvent::Settled {
                status: "settled".into(),
                elapsed_ms: execution_ms,
                summary: None,
            },
        };
        self.tool_events.emit(
            session_id,
            turn_id,
            call_id,
            effect_id.as_u64().to_string(),
            1,
            tool_name,
            terminal_event,
        );
    }
}
