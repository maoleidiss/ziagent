//! 回合启动、模型请求装配/派发、异步事件处理、流式响应汇总与完成落盘。
use super::*;
use ziagent_core::serve::Serve as _;

impl Runtime {
    pub(super) fn try_start_turn_from_inbox(&mut self, agent: Entity) {
        let incoming = {
            let Some(inbox) = self.store.get_mut_untracked::<AgentInbox>(agent) else {
                return;
            };
            if inbox.has_steer_or_inform() {
                inbox.drain_steer_and_inform()
            } else if let Some(next) = inbox.pop_follow_up() {
                vec![next]
            } else {
                return;
            }
        };
        if incoming.is_empty() {
            return;
        }
        self.commit_incoming_messages(agent, incoming);
        self.begin_new_turn(agent);
    }

    pub(crate) fn commit_incoming_messages(&mut self, agent: Entity, messages: Vec<Incoming>) {
        let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) else {
            return;
        };
        for msg in messages {
            let mut all_ids = Vec::new();
            if let Some(did) = &msg.delivery_id {
                all_ids.push(did.clone());
            }
            for did in &msg.delivery_ids {
                if !all_ids.iter().any(|seen| seen == did) {
                    all_ids.push(did.clone());
                }
            }
            let parts = msg.to_user_contents();
            if parts.is_empty() {
                continue;
            }
            let chat_msg = Message::User { content: parts };
            let entry = Entry::from(chat_msg).by(msg.author);
            let entry_id = conv.0.push(entry);
            if !all_ids.is_empty() {
                let value = if all_ids.len() == 1 {
                    serde_json::json!({ "id": all_ids[0] })
                } else {
                    serde_json::json!({ "id": all_ids[0], "ids": all_ids })
                };
                conv.0.add_aside(
                    Aside::new("ziagent.delivery_receipt", Author::ziagent(), value)
                        .after(Some(entry_id)),
                );
            }
        }
    }

    pub(super) fn begin_new_turn(&mut self, agent: Entity) {
        self.next_turn_id += 1;
        let turn_id = self.next_turn_id;
        let record = {
            let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) else {
                return;
            };
            conv.0.open_turn()
        };
        self.last_outcomes.remove(&agent);
        self.store.remove::<LastCompletionIntegrity>(agent);
        self.turns.insert(
            agent,
            ActiveTurnState::new(turn_id, record.index, record.start),
        );
        self.launch_model_step(agent, turn_id);
    }

    pub(crate) fn effective_tool_footprint(
        &self,
        name: &str,
        raw_args: &serde_json::Value,
    ) -> (Touches, bool) {
        if name == "tool_search"
            && raw_args.get("action").and_then(serde_json::Value::as_str) == Some("call")
            && let Some(inner_name) = raw_args.get("name").and_then(serde_json::Value::as_str)
            && inner_name != "tool_search"
        {
            let empty = serde_json::Value::Object(serde_json::Map::new());
            let inner_args = raw_args
                .get("arguments")
                .filter(|v| v.is_object())
                .unwrap_or(&empty);
            let fp = self
                .tools
                .get(inner_name)
                .map(|t| t.compute_footprint(inner_args))
                .unwrap_or(Touches::Writes(ziagent_core::tool::Scope::Anything));
            return (fp, false);
        }
        self.tools
            .get(name)
            .map(|t| (t.compute_footprint(raw_args), t.is_orchestrator))
            .unwrap_or((Touches::Independent, false))
    }

    pub(crate) fn hydrated_request_view(
        &self,
        agent: Entity,
    ) -> Option<ziagent_core::conversation::Conversation> {
        let mut history = self.store.get::<Conversation>(agent)?.0.request_view();
        crate::cold_offload::hydrate_request_view(&self.store, agent, &mut history);
        Some(history)
    }

    pub(crate) fn hydrated_prefix_view(
        &self,
        agent: Entity,
        end: usize,
    ) -> Option<ziagent_core::conversation::Conversation> {
        let mut history = self.store.get::<Conversation>(agent)?.0.prefix_view(end);
        crate::cold_offload::hydrate_request_view(&self.store, agent, &mut history);
        Some(history)
    }

    pub(super) fn build_model_request(&self, agent: Entity) -> Option<ModelRequest> {
        let id = self.store.get::<AgentId>(agent)?;
        let cache = self.store.get::<CacheKey>(agent);
        let connection = self.store.get::<Connection>(agent).cloned();
        let spec = connection.as_ref().map(|c| &*c.spec);
        let effort = self
            .store
            .get::<ReasoningSetting>(agent)
            .copied()
            .unwrap_or_default();
        let prompt_role = self
            .store
            .get::<SystemPrompt>(agent)
            .map(|p| p.0.clone())
            .unwrap_or_default();
        let history = self.hydrated_request_view(agent)?;

        let (offered, resident) = self.tools.offered(&self.store, agent);

        let mut sections: Vec<&PromptSection> = self
            .prompt_sections
            .iter()
            .filter(|s| s.agent.is_none_or(|a| a == agent))
            .collect();
        sections.sort_by(|a, b| (a.order, &a.tag).cmp(&(b.order, &b.tag)));
        let overlay: Vec<Section> = sections
            .iter()
            .filter(|s| s.dynamic)
            .map(|s| Section::new(&s.tag, &s.text))
            .collect();
        let system_prompt = completion::SystemPrompt {
            role: prompt_role,
            sections: sections
                .iter()
                .filter(|s| !s.dynamic)
                .map(|s| Section::new(&s.tag, &s.text))
                .collect(),
        };

        let options = spec.map_or_else(
            || {
                let options = GenerationOptions::default();
                match effort.0 {
                    Some(r) => options.reasoning(r),
                    None => options,
                }
            },
            |s| s.default_options(effort.0),
        );
        let has_tools = !offered.is_empty();
        let mut opts = options.cache_key(CacheKey::of(cache, id));
        if let Some(parent) = self
            .store
            .get::<ParentCacheKey>(agent)
            .filter(|k| !k.0.is_empty())
        {
            opts = opts.parent_cache_key(parent.0.clone());
        }
        if has_tools && opts.parallel_tool_calls.is_none() {
            opts = opts.parallel_tool_calls(true);
        }
        let mut request = CompletionRequest::from(Vec::new())
            .tools(offered.into_iter())
            .options(opts);
        if let Some(limit) = self.store.get::<MaxOutputTokens>(agent).and_then(|m| m.0) {
            request = request.max_tokens(u64::from(limit));
        }
        request.cache_points = vec![
            completion::CachePoint::ToolsThrough(resident),
            completion::CachePoint::System,
        ];
        Some(ModelRequest {
            request: Arc::new(request),
            connection,
            prompt: Some(system_prompt),
            overlay,
            history: Some(history),
        })
    }

    /// 构造与主会话共享 100% 字节一致前缀的缓存安全分叉请求（严格截取待压缩前缀 `0..prefix_len`，
    /// 避免把保留区重复压入摘要并防止未闭合工具调用触发 HTTP 400）。
    pub fn build_cache_safe_fork_request(
        &self,
        agent: Entity,
        prefix_len: Option<usize>,
        prompt: String,
    ) -> Option<ModelRequest> {
        let mut req = self.build_model_request(agent)?;
        if let Some(end) = prefix_len {
            let history = self.hydrated_prefix_view(agent, end)?;
            req.history = Some(history);
        }
        req.overlay = vec![Section::new("ziagent.compaction", prompt)];
        Some(req)
    }

    /// 将状态发生变化的动态分段以 append-only `<system-reminder>` 落盘至会话尾部，
    /// 未变化分段零重复发送，彻底消除每轮浮动尾部 overlay 的重复预填充开销。
    fn commit_overlay_deltas(&mut self, agent: Entity, model_req: &mut ModelRequest) {
        let persistent_tags: std::collections::BTreeSet<String> = self
            .prompt_sections
            .iter()
            .filter(|s| s.dynamic && s.agent.is_none_or(|a| a == agent))
            .map(|s| s.tag.clone())
            .collect();
        let prev = self
            .store
            .get::<EmittedOverlays>(agent)
            .map(|e| e.0.clone())
            .unwrap_or_default();
        let mut next = prev.clone();
        let mut reminders = Vec::new();
        for sec in std::mem::take(&mut model_req.overlay) {
            if persistent_tags.contains(&sec.tag) {
                if prev.get(&sec.tag).map(String::as_str) != Some(sec.text.as_str()) {
                    next.insert(sec.tag.clone(), sec.text.clone());
                    reminders.push(format!(
                        "<system-reminder name=\"{}\">\n{}\n</system-reminder>",
                        sec.tag, sec.text
                    ));
                }
            } else {
                reminders.push(format!(
                    "<system-reminder name=\"{}\">\n{}\n</system-reminder>",
                    sec.tag, sec.text
                ));
            }
        }
        for old_tag in prev.keys() {
            if !persistent_tags.contains(old_tag) {
                next.remove(old_tag);
                reminders.push(format!(
                    "<system-reminder name=\"{old_tag}\">Cleared.</system-reminder>"
                ));
            }
        }
        if next != prev {
            self.store.insert(agent, EmittedOverlays(next));
        }
        if !reminders.is_empty()
            && let Some(conv) = self.store.get_mut::<Conversation>(agent)
        {
            let body = reminders.join("\n");
            let author = Author::plugin("system_reminder");
            if !conv.0.append_user_text_to_tail(body.clone(), author.clone()) {
                conv.0.push(Entry::new(Message::user(body)).by(author));
            }
            if let Some(history) = self.hydrated_request_view(agent) {
                model_req.history = Some(history);
            }
        }
    }

    pub(crate) fn launch_model_step(&mut self, agent: Entity, turn_id: u64) {
        if let Some(turn) = self.turns.get_mut(&agent)
            && turn.turn_id == turn_id
        {
            turn.waiting_for_network = None;
        }
        self.drain_steer_and_reset_yield(agent);

        let Some(model_req) = self.build_model_request(agent) else {
            self.fail_turn(agent, turn_id, "Agent 缺少对话或模型上下文".into());
            return;
        };
        self.prepare_and_dispatch_model_request(agent, turn_id, model_req);
    }

    pub(super) fn retry_held_model_request(&mut self, agent: Entity) {
        let Some((turn_id, mut req)) = self
            .turns
            .get_mut(&agent)
            .and_then(|t| Some((t.turn_id, t.held_model_request.take()?)))
        else {
            return;
        };
        if let Some(t) = self.turns.get_mut(&agent) {
            t.held_reason = None;
        }
        self.drain_steer_for_held_turn(agent, &mut req);
        self.prepare_and_dispatch_model_request(agent, turn_id, req);
    }

    pub(super) fn prepare_and_dispatch_model_request(
        &mut self,
        agent: Entity,
        turn_id: u64,
        mut model_req: ModelRequest,
    ) {
        if let Some(pending) = self.pending_hook_overlays.remove(&agent) {
            model_req.overlay.extend(pending);
        }
        let hooks = std::mem::take(&mut self.hooks.prepare_request);
        let mut action = PrepareAction::Continue;
        for hook in &hooks {
            match hook(self, agent, &mut model_req) {
                PrepareAction::Continue => {}
                other => {
                    action = other;
                    break;
                }
            }
        }
        self.hooks.prepare_request = hooks;

        match action {
            PrepareAction::Continue => self.dispatch_model_request(agent, turn_id, model_req),
            PrepareAction::Hold(reason) => {
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.held_model_request = Some(model_req);
                    turn.held_reason = Some(reason);
                }
            }
            PrepareAction::Refuse(why) => {
                self.fail_turn(agent, turn_id, why);
            }
        }
    }

    pub(super) fn dispatch_model_request(
        &mut self,
        agent: Entity,
        turn_id: u64,
        mut model_req: ModelRequest,
    ) {
        let Some(connection) = model_req
            .connection
            .clone()
            .or_else(|| self.store.get::<Connection>(agent).cloned())
        else {
            self.fail_turn(agent, turn_id, NO_MODEL.into());
            return;
        };

        if self.inflight_model_calls() >= self.max_inflight_models {
            self.next_slot_order += 1;
            let order = self.next_slot_order;
            if let Some(turn) = self.turns.get_mut(&agent)
                && turn.turn_id == turn_id
            {
                turn.queued_slot_order = Some(order);
                turn.held_reason = Some("并发模型请求排队（等待可用槽位）".into());
            }
            return;
        }

        let effect_id = self.effects.next_id();
        let turn_index = self.turns.get(&agent).map(|t| t.index);
        let parent_op = self.store.get::<EffectParent>(agent).map(|p| p.0);
        let execution = execution::build_execution_ref(
            &self.store,
            agent,
            effect_id,
            parent_op,
            turn_index,
            None,
            true,
            None,
        );

        let verdict = self.run_gate_hooks(&GateContext {
            agent,
            effect_id,
            target: GateTarget::ModelCall {
                is_side_call: false,
            },
        });
        match verdict {
            GateVerdict::Refuse(why) => {
                self.fail_turn(agent, turn_id, why);
                return;
            }
            GateVerdict::Hold(reason) => {
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.held_model_request = Some(model_req);
                    turn.held_reason = Some(reason);
                }
                return;
            }
            GateVerdict::Allow => {}
        }

        if let Err(err) =
            execution::admit_operation(self, agent, effect_id, execution.as_ref(), true, None)
        {
            self.fail_turn(agent, turn_id, err.to_string());
            return;
        }

        self.commit_overlay_deltas(agent, &mut model_req);
        let _dropped = model_req.finalize(&connection);
        self.record_request_cache_telemetry(agent, &model_req.request);
        if !self.store.has::<FrozenOfferedTools>(agent) && !model_req.request.tools.is_empty() {
            let names = model_req
                .request
                .tools
                .iter()
                .map(|t| t.name.as_str().to_owned())
                .collect();
            self.store.insert(agent, FrozenOfferedTools(names));
        }
        let request = model_req.request.clone();
        let kind = EffectKind::Completion {
            request,
            stream: true,
        };
        let origin = self.dispatch_context(agent, PURPOSE, parent_op, execution.clone());

        let tx_stream = self.async_tx.clone();
        let wake_stream = self.wake.clone();
        let fut = self.effects.run(
            effect_id,
            origin,
            connection.handler.0.clone(),
            kind,
            move |reply| async move {
                stream_reply(reply, agent, turn_id, effect_id, tx_stream, wake_stream).await
            },
        );
        let tx_done = self.async_tx.clone();
        let wake_done = self.wake.clone();
        let handle = self.tokio_handle().spawn(async move {
            let (outcome, facts) = fut.await;
            let _ = tx_done.send(AsyncEvent::ModelFinished {
                agent,
                turn_id,
                effect_id,
                outcome,
                facts,
                answered_at: Instant::now(),
            });
            wake_done.notify_host();
        });

        if let Some(turn) = self.turns.get_mut(&agent)
            && turn.turn_id == turn_id
        {
            turn.partial = Partial::default();
            turn.model_effect = Some(effect_id);
            turn.model_connection = Some(connection);
            turn.model_origin = None;
            turn.model_abort = Some(handle.abort_handle());
            turn.model_created_at = Some(Instant::now());
            turn.model_started_ms = Some(now_ms());
            turn.model_execution = execution;
            turn.stream_timing = None;
            turn.first_item_ms = None;
            turn.pre_dispatched.clear();
        }
    }

    pub(super) fn handle_async_event(&mut self, event: AsyncEvent) -> bool {
        match event {
            AsyncEvent::StreamOrigin {
                agent,
                turn_id,
                effect_id,
                origin,
            } => {
                if let Some(turn) = self.turns.get_mut(&agent)
                    && turn.turn_id == turn_id
                    && turn.model_effect == Some(effect_id)
                {
                    turn.model_origin = Some(origin);
                }
                false
            }
            AsyncEvent::StreamItem {
                agent,
                turn_id,
                effect_id,
                at,
                event,
            } => {
                let Some(turn) = self.turns.get_mut(&agent) else {
                    return false;
                };
                if turn.turn_id != turn_id || turn.model_effect != Some(effect_id) {
                    return false;
                }
                let is_first_item = turn.stream_timing.is_none();
                match &mut turn.stream_timing {
                    Some(t) => {
                        t.last = at;
                        t.items += 1;
                    }
                    None => {
                        turn.stream_timing = Some(StreamTiming {
                            first: at,
                            last: at,
                            items: 1,
                        });
                        turn.first_item_ms = Some(now_ms());
                    }
                }
                if is_first_item && event.is_some() {
                    self.first_token_epoch = self.first_token_epoch.wrapping_add(1);
                }
                if let Some(ev) = event {
                    turn.partial.follow(&ev);
                    if matches!(ev, StreamEvent::Text { .. } | StreamEvent::Reasoning { .. }) {
                        self.visible_epoch = self.visible_epoch.wrapping_add(1);
                    }
                    if let StreamEvent::End {
                        content: AssistantContent::ToolCall(tc),
                        ..
                    } = ev
                        && turn.pre_dispatch_enabled
                        && !turn.pre_dispatched.contains_key(&tc.id)
                    {
                        self.try_pre_dispatch_tool(agent, turn_id, tc);
                    }
                }
                false
            }
            AsyncEvent::StreamUsage { effect_id, usage } => {
                execution::update_usage(self, effect_id, usage);
                for turn in self.turns.values_mut() {
                    if turn.model_effect == Some(effect_id) {
                        turn.reported_usage = Some(usage);
                        break;
                    }
                }
                false
            }
            AsyncEvent::ModelFinished {
                agent,
                turn_id,
                effect_id,
                outcome,
                facts,
                answered_at,
            } => {
                self.on_model_finished(agent, turn_id, effect_id, outcome, facts, answered_at);
                true
            }
            AsyncEvent::ToolFinished {
                agent,
                turn_id,
                call_id,
                effect_id,
                outcome,
                facts,
                started_at,
                answered_at,
            } => {
                if let Some(turn) = self.turns.get_mut(&agent)
                    && turn.turn_id == turn_id
                    && let Some(pre) = turn.pre_dispatched.get_mut(&call_id)
                    && pre.effect_id == effect_id
                {
                    pre.settled = Some((outcome, facts, answered_at));
                    return true;
                }
                self.settle_tool_slot(
                    agent,
                    turn_id,
                    call_id,
                    effect_id,
                    outcome,
                    facts,
                    started_at,
                    answered_at,
                );
                true
            }
            AsyncEvent::SideCallFinished {
                effect_id,
                outcome,
                facts,
                answered_at,
            } => {
                self.settle_side_call(effect_id, outcome, facts, answered_at);
                true
            }
            AsyncEvent::ProgrammaticFinished {
                effect_id,
                outcome,
                facts,
                started_at,
                answered_at,
            } => {
                self.settle_programmatic(effect_id, outcome, facts, started_at, answered_at);
                true
            }
            AsyncEvent::BackoffElapsed { agent, turn_id } => {
                let valid = self
                    .turns
                    .get(&agent)
                    .is_some_and(|t| t.turn_id == turn_id);
                if valid {
                    if let Some(t) = self.turns.get_mut(&agent) {
                        t.backoff_until = None;
                        t.backoff_abort = None;
                        t.waiting_for_network = None;
                    }
                    self.launch_model_step(agent, turn_id);
                }
                true
            }
            AsyncEvent::TimerWake => true,
        }
    }


    pub(super) fn on_model_finished(
        &mut self,
        agent: Entity,
        turn_id: u64,
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
        answered_at: Instant,
    ) {
        let Some((
            connection,
            created_at,
            started_ms,
            execution,
            stream_timing,
            first_item_ms,
            retries,
        )) = self.turns.get_mut(&agent).and_then(|t| {
            if t.turn_id != turn_id || t.model_effect != Some(effect_id) {
                return None;
            }
            t.model_abort = None;
            Some((
                t.model_connection.clone(),
                t.model_created_at.unwrap_or(answered_at),
                t.model_started_ms,
                t.model_execution.clone(),
                t.stream_timing,
                t.first_item_ms,
                t.retries,
            ))
        }) else {
            return;
        };

        let retry_verdict = match &outcome {
            Err(report) => {
                let now = UNIX_EPOCH + Duration::from_millis(now_ms());
                Some(self.retry_policy.verdict(report, retries, now))
            }
            Ok(Answered::Completion(resp)) => {
                execution::update_usage(self, effect_id, resp.usage);
                None
            }
            _ => None,
        };

        let exec_dur = answered_at.saturating_duration_since(created_at);
        let settled_ctx = SettledEffect {
            agent,
            effect_id,
            is_model_call: true,
            is_turn_call: true,
            is_side_call: false,
            is_programmatic: false,
            tool_call: None,
            connection: connection.as_ref(),
            kind: None,
            outcome: &outcome,
            facts: facts.as_ref(),
            retry_verdict: retry_verdict.as_ref(),
            stream_timing,
            execution_duration: Some(exec_dur),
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
            started_ms,
            now_ms(),
            first_item_ms,
            None,
            false,
            connection.as_ref(),
            false,
        );

        match outcome {
            Err(report) => {
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.abort_pre_dispatched();
                }
                match retry_verdict {
                    Some(Verdict::Overflow) => {
                        let recovered = self.turns.get(&agent).is_some_and(|t| {
                            t.held_model_request.is_some()
                                || t.held_reason.is_some()
                                || t.model_effect != Some(effect_id)
                        });
                        if !recovered && self.turns.contains_key(&agent) {
                            self.fail_turn(agent, turn_id, report.to_string());
                        }
                    }
                    Some(Verdict::Retry(delay)) => {
                        let rt_handle = self.tokio_handle();
                        if let Some(turn) = self.turns.get_mut(&agent) {
                            turn.retries += 1;
                            let attempt = turn.retries;
                            let max = self.retry_policy.max_retries;
                            if crate::retry::is_empty_response(&report) {
                                // 空响应时原样重发必然同样失败；注入纠偏提示再重试，
                                // 让模型直接以工具调用开始执行，不再只思考就结束。
                                let nudge = "（提醒：你上一次只进行了思考，没有输出任何文本，也没有调用任何工具，任务无法开始。请这次直接动手：第一步立即调用工具（例如先查看当前目录和任务文件），边执行边输出进展，不要再次只在思考中结束。）";
                                let author = Author::plugin("empty_response_retry");
                                if let Some(conv) = self.store.get_mut::<Conversation>(agent) {
                                    if !conv.0.append_user_text_to_tail(nudge.to_owned(), author.clone()) {
                                        conv.0.push(Entry::new(Message::user(nudge)).by(author));
                                    }
                                }
                            }
                            self.notices.push(Notice::info(
                                agent,
                                format!(
                                    "The model call failed: {report}. Retrying in {}s (retry {attempt}/{max}).",
                                    delay.as_secs().max(1)
                                ),
                            ));
                            let tx = self.async_tx.clone();
                            let wake = self.wake.clone();
                            let handle = rt_handle.spawn(async move {
                                tokio::time::sleep(delay).await;
                                let _ = tx.send(AsyncEvent::BackoffElapsed { agent, turn_id });
                                wake.notify_host();
                            });
                            turn.backoff_until = Some(Instant::now() + delay);
                            turn.backoff_abort = Some(handle.abort_handle());
                        }
                    }
                    Some(Verdict::WaitForNetwork(delay)) => {
                        let rt_handle = self.tokio_handle();
                        let target_url = connection
                            .as_ref()
                            .and_then(|c| c.handler.0.connectivity_target());
                        if let Some(turn) = self.turns.get_mut(&agent) {
                            let first_wait = turn.waiting_for_network.is_none();
                            turn.retries += 1;
                            turn.waiting_for_network = Some(format!(
                                "网络连接中断（{report}），正在等待网络恢复后自动继续"
                            ));
                            if first_wait {
                                self.notices.push(Notice::info(
                                    agent,
                                    format!(
                                        "网络连接中断（{report}），任务已挂起，恢复联网后将自动继续执行。"
                                    ),
                                ));
                            }
                            let tx = self.async_tx.clone();
                            let wake = self.wake.clone();
                            let handle = rt_handle.spawn(async move {
                                crate::network_wait::wait_until_probe_ready(
                                    target_url.as_deref(),
                                    delay,
                                )
                                .await;
                                let _ = tx.send(AsyncEvent::BackoffElapsed { agent, turn_id });
                                wake.notify_host();
                            });
                            turn.backoff_until = Some(Instant::now() + delay);
                            turn.backoff_abort = Some(handle.abort_handle());
                        }
                    }
                    Some(Verdict::GaveUp(why)) => {
                        self.fail_turn(agent, turn_id, format!("{report} ({why})"));
                    }
                    _ => {
                        self.fail_turn(agent, turn_id, report.to_string());
                    }
                }
            }
            Ok(Answered::Completion(response)) => {
                if response.integrity.is_interrupted() {
                    self.store.insert(
                        agent,
                        LastCompletionIntegrity(match response.integrity {
                            ziagent_core::completion::CompletionIntegrity::InterruptedWithCalls => {
                                "interrupted_with_calls".to_owned()
                            }
                            _ => "interrupted_partial".to_owned(),
                        }),
                    );
                    self.notices.push(Notice::info(
                        agent,
                        "模型流中断：已保留收到的部分回复（可能未完整），可继续追问让模型续完。".to_owned(),
                    ));
                } else {
                    self.store.remove::<LastCompletionIntegrity>(agent);
                }
                self.commit_completion_response(agent, turn_id, effect_id, &response);
            }
            Ok(_) => {
                self.fail_turn(agent, turn_id, "模型返回了非预期响应类型".into());
            }
        }
    }

    pub(super) fn commit_completion_response(
        &mut self,
        agent: Entity,
        turn_id: u64,
        model_effect_id: EffectId,
        response: &CompletionResponse,
    ) {
        let stop = response.stop();
        if let Some(failure) =
            turn_failure(&response.choice, Some(&stop), response.finish_reason().as_ref())
        {
            self.fail_turn(agent, turn_id, failure);
            return;
        }

        let Some(msg) = response.message() else {
            self.fail_turn(agent, turn_id, "模型返回了空消息".into());
            return;
        };
        let assistant = match &msg {
            Message::Assistant(a) => a.clone(),
            _ => {
                self.fail_turn(agent, turn_id, "模型返回了非助手消息".into());
                return;
            }
        };

        let reply_id = {
            let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) else {
                return;
            };
            conv.0.push(msg)
        };

        if response.usage.context_tokens().is_some() {
            self.store.insert(
                agent,
                LastUsage(Some(Anchor {
                    usage: response.usage,
                    through: reply_id,
                })),
            );
            self.store.remove::<ContextStale>(agent);
        }

        let calls: Vec<(CallRef, ToolCall)> = CallRef::calls(reply_id, &assistant)
            .map(|(at, tc)| (at, tc.clone()))
            .collect();

        // 🛡️ StopReason::Length 截断工具调用守卫：绝不执行被输出上限截断的工具调用！
        if stop == StopReason::Length && !calls.is_empty() {
            if let Some(turn) = self.turns.get_mut(&agent) {
                turn.abort_pre_dispatched();
            }
            let truncated_results: Vec<MessageToolResult> = calls
                .iter()
                .map(|(_, tc)| {
                    let res = ToolResult::failed(ToolExecutionError::new(
                        ToolErrorKind::InvalidArgs,
                        "模型输出因 max_tokens 被截断，工具参数可能不完整，未执行任何副作用；请缩小单次输出体积或拆分步骤后重试。",
                    ));
                    to_message_tool_result(tc, &res)
                })
                .collect();
            if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                commit_results(&mut conv.0, Message::tool_results(truncated_results));
            }
            self.notices.push(Notice::warn(
                agent,
                "模型输出达到 max_tokens 上限，已拦截截断的工具调用并安全续接。",
            ));
            self.launch_model_step(agent, turn_id);
            return;
        }

        if calls.is_empty() {
            if let Some(turn) = self.turns.get_mut(&agent) {
                turn.abort_pre_dispatched();
            }
            let has_steer = self
                .store
                .get::<AgentInbox>(agent)
                .is_some_and(AgentInbox::has_steer_or_inform);
            if has_steer {
                self.launch_model_step(agent, turn_id);
                return;
            }
            if self.handle_commentary_continuation(agent, turn_id, &assistant) {
                return;
            }
            if self.handle_turn_stop_hooks(agent, turn_id, &assistant) {
                return;
            }
            if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                conv.0.end_turn(TurnEnd::Answered {
                    answer: Some(reply_id),
                });
            }
            self.turns.remove(&agent);
            if self
                .store
                .get::<RestartCount>(agent)
                .is_some_and(|r| r.0 > 0)
            {
                self.store.insert(agent, RestartCount(0));
            }
            self.last_outcomes.insert(agent, TurnOutcome::Done);
            let has_follow_up = self
                .store
                .get::<AgentInbox>(agent)
                .is_some_and(|inbox| !inbox.follow_up.is_empty());
            if has_follow_up {
                self.needs_maintenance = true;
            } else {
                self.try_finish_root_run(agent);
            }
            return;
        }

        if let Some(turn) = self.turns.get_mut(&agent) {
            turn.reply_effect = Some(model_effect_id);
            turn.retries = 0;
            turn.commentary_continues = 0;
            turn.stop_no_tool_streak = 0;
            turn.tools_called_in_turn = turn.tools_called_in_turn.saturating_add(calls.len() as u32);
            turn.tool_slots.clear();
            turn.deferred_stateful.clear();
            turn.dispatching_tool_batch = true;
        }
        // 计算无锁批次内因果依赖 DAG（按模型发射顺序保序，独立工具 100% 真并发；穿透 tool_search(call) 推导内层工具真实 footprint）
        let prepared: Vec<(serde_json::Value, Touches, bool)> = calls
            .iter()
            .map(|(_, tc)| {
                let raw_args = serde_json::Value::Object(tc.function.arguments.clone());
                let (fp, orch) = self.effective_tool_footprint(tc.function.name.as_str(), &raw_args);
                (raw_args, fp, orch)
            })
            .collect();
        let is_orchestrator_only = calls.len() == 1 && prepared[0].2;
        self.record_tool_batch_telemetry(agent, calls.len(), is_orchestrator_only);
        let mut pre_map = self
            .turns
            .get_mut(&agent)
            .map(|t| std::mem::take(&mut t.pre_dispatched))
            .unwrap_or_default();
        let batch_items: Vec<BatchItem<'_>> = calls
            .iter()
            .zip(prepared.iter())
            .map(|((_, tc), (raw_args, fp, orch))| BatchItem {
                name: tc.function.name.as_str(),
                args: raw_args,
                footprint: fp,
                is_orchestrator: *orch,
            })
            .collect();
        let dep_plan = plan_batch_deps(&batch_items);

        let mut effect_ids = Vec::with_capacity(calls.len());
        let mut reuse_pre: Vec<Option<PreDispatchedTool>> = Vec::with_capacity(calls.len());
        for (idx, (_, tc)) in calls.iter().enumerate() {
            if let Some(pre) = pre_map.remove(&tc.id) {
                if dep_plan[idx].is_empty() {
                    effect_ids.push(pre.effect_id);
                    reuse_pre.push(Some(pre));
                } else {
                    // 该只读预派发存在前序写/副作用依赖，撤销过期投机并在依赖完成后重跑
                    pre.abort.abort();
                    effect_ids.push(self.effects.next_id());
                    reuse_pre.push(None);
                }
            } else {
                effect_ids.push(self.effects.next_id());
                reuse_pre.push(None);
            }
        }
        for (_, leftover) in pre_map {
            leftover.abort.abort();
        }

        let mut signals: Vec<Option<SignalOnDrop>> = Vec::with_capacity(calls.len());
        let mut rxs = Vec::with_capacity(calls.len());
        for _ in 0..calls.len() {
            let (sig, rx) = SignalOnDrop::pair();
            signals.push(Some(sig));
            rxs.push(rx);
        }

        let mut immediate_settlements = Vec::new();
        for (idx, ((call_ref, tc), pre_opt)) in calls.into_iter().zip(reuse_pre).enumerate() {
            let effect_id = effect_ids[idx];
            let mut signal = signals[idx].take().unwrap();
            let dep_indices = &dep_plan[idx];
            let dep_rxs: Vec<_> = dep_indices.iter().map(|&j| rxs[j].clone()).collect();
            let dep_effects: Vec<EffectId> = dep_indices.iter().map(|&j| effect_ids[j]).collect();

            if let Some(pre) = pre_opt {
                let execution = execution::build_execution_ref(
                    &self.store,
                    agent,
                    pre.effect_id,
                    Some(model_effect_id),
                    self.turns.get(&agent).map(|t| t.index),
                    Some(reply_id),
                    false,
                    None,
                );
                if let Err(err) = execution::admit_operation(
                    self,
                    agent,
                    pre.effect_id,
                    execution.as_ref(),
                    false,
                    Some(tc.function.name.as_str()),
                ) {
                    signal.fire();
                    self.push_rejected_tool_slot(
                        agent,
                        turn_id,
                        call_ref,
                        tc.clone(),
                        pre.effect_id,
                        prepared[idx].1.clone(),
                        pre.created_at,
                        execution,
                        err,
                    );
                    continue;
                }
                if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                    mark_started(&mut conv.0, (&tc.id, call_ref));
                }
                let footprint = prepared[idx].1.clone();
                let mut slot = ActiveToolSlot::new(
                    call_ref,
                    tc.clone(),
                    pre.effect_id,
                    footprint,
                    pre.created_at,
                    pre.started_at,
                    now_ms(),
                    Some(pre.abort),
                    execution,
                );
                if pre.settled.is_none() {
                    slot.done_signal = Some(signal);
                } else {
                    drop(signal);
                }
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.tool_slots.push(slot);
                }
                if let Some((outcome, facts, answered_at)) = pre.settled {
                    immediate_settlements.push((
                        tc.id,
                        pre.effect_id,
                        outcome,
                        facts,
                        pre.started_at,
                        answered_at,
                    ));
                }
                continue;
            }
            self.dispatch_turn_tool(
                agent,
                turn_id,
                model_effect_id,
                reply_id,
                call_ref,
                tc,
                effect_id,
                DepWait::new(dep_rxs),
                dep_effects,
                signal,
            );
        }
        for (call_id, eff_id, outcome, facts, started_at, answered_at) in immediate_settlements {
            self.settle_tool_slot(
                agent,
                turn_id,
                call_id,
                eff_id,
                outcome,
                facts,
                started_at,
                answered_at,
            );
        }
        if let Some(turn) = self.turns.get_mut(&agent)
            && turn.turn_id == turn_id
        {
            turn.dispatching_tool_batch = false;
        }
        self.check_tool_batch_complete(agent, turn_id);
    }

}

async fn stream_reply(
    reply: Reply,
    agent: Entity,
    turn_id: u64,
    effect_id: EffectId,
    tx: UnboundedSender<AsyncEvent>,
    wake: Wake,
) -> Result<Answered, ErrorReport> {
    let mut events = reply.into_stream();
    while let Some(item) = events.next().await {
        match item {
            Err(report) => return Err(report),
            Ok(Relayed::Origin(origin)) => {
                let _ = tx.send(AsyncEvent::StreamOrigin {
                    agent,
                    turn_id,
                    effect_id,
                    origin,
                });
                continue;
            }
            Ok(Relayed::Done(response)) => {
                let _ = tx.send(AsyncEvent::StreamItem {
                    agent,
                    turn_id,
                    effect_id,
                    at: SystemTime::now(),
                    event: None,
                });
                return Ok(Answered::Completion(response));
            }
            Ok(Relayed::Usage(usage)) => {
                let _ = tx.send(AsyncEvent::StreamUsage { effect_id, usage });
                wake.notify_host();
            }
            Ok(Relayed::Item(Item::Event(ev))) => {
                let _ = tx.send(AsyncEvent::StreamItem {
                    agent,
                    turn_id,
                    effect_id,
                    at: SystemTime::now(),
                    event: Some(ev),
                });
                wake.notify_host();
            }
            Ok(Relayed::Item(_)) => {
                let _ = tx.send(AsyncEvent::StreamItem {
                    agent,
                    turn_id,
                    effect_id,
                    at: SystemTime::now(),
                    event: None,
                });
                wake.notify_host();
            }
        }
    }
    Err(stream_truncated())
}

pub(super) async fn collect_reply_simple(reply: Reply) -> Result<Answered, ErrorReport> {
    match reply {
        Reply::Outcome(res) => res,
        other => {
            let mut events = other.into_stream();
            while let Some(item) = events.next().await {
                match item {
                    Err(report) => return Err(report),
                    Ok(Relayed::Done(response)) => return Ok(Answered::Completion(response)),
                    Ok(_) => continue,
                }
            }
            Err(stream_truncated())
        }
    }
}
