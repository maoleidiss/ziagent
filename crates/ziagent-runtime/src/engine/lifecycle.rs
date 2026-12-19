//! Agent 生命周期（启动恢复、派生/分叉、模型切换、入队/停止、SideCall 与 ProgrammaticCall）。
use super::*;

impl Runtime {
    /// 首次启动：从已打开的 `ziagent-session/4` 恢复状态并运行所有 `on_reconcile` 钩子。
    pub fn finish_startup(&mut self) -> Result<(), SessionError> {
        if self.reconciled {
            return Ok(());
        }
        self.reconciled = true;
        let notices = session_log::restore_session(&mut self.store);
        self.notices.extend(notices);

        let agents: Vec<Entity> = self.live_agents().to_vec();
        for agent in &agents {
            let mut inbox = AgentInbox::default();
            if let Some(conv) = self.store.get::<Conversation>(*agent) {
                for (_, aside) in conv.0.asides() {
                    if matches!(aside.kind.as_str(), "delivery" | "ziagent.delivery_receipt")
                        && let Some(id) = aside.value.get("id").and_then(|v| v.as_str())
                    {
                        inbox.seen_deliveries.insert(id.to_owned());
                    }
                }
                for entry in conv.0.entries() {
                    if let Some(req) = entry.author.and_then(|a| a.request.as_ref()) {
                        inbox.seen_deliveries.insert(req.0.clone());
                    }
                }
            }
            self.store.insert_clean(*agent, inbox);
            if let Some(choice) = self.store.get::<ModelChoice>(*agent).cloned() {
                match self.store.resource::<Models>().connect(&choice.0) {
                    Ok(c) => {
                        self.store.insert_clean(*agent, c);
                    }
                    Err(why) => {
                        self.store.insert_clean(*agent, ModelRefused(why));
                    }
                }
            }
        }

        execution::recover(self);

        // 恢复崩溃时未完成的工具调用（通过 CallMark::Started / Settled 区分已落盘结果、幂等只读调用与副作用调用，受 restart_limit=5 熔断保护）
        const RESTART_LIMIT: u8 = 5;
        for agent in agents {
            let pending = self
                .store
                .get_mut_untracked::<Conversation>(agent)
                .map(|c| inspect_interrupted(&mut c.0))
                .unwrap_or_default();
            let has_open_turn = self
                .store
                .get::<Conversation>(agent)
                .and_then(|c| c.0.turns().next_back())
                .is_some_and(|(_, t)| t.end.is_none());
            if !pending.is_empty() {
                let restarts = self
                    .store
                    .get::<RestartCount>(agent)
                    .map_or(0, |r| r.0)
                    .saturating_add(1);
                self.store.insert(agent, RestartCount(restarts));
                let mut msg_results = Vec::with_capacity(pending.len());
                let mut facts_pairs = Vec::new();
                for (_at, call, interrupted) in pending {
                    let is_readonly = self.tools.get(call.function.name.as_str()).is_some_and(|t| {
                        t.def.annotations.read_only_hint == Some(true)
                            || matches!(
                                t.compute_footprint(&serde_json::Value::Object(call.function.arguments.clone())),
                                Touches::Independent | Touches::Reads(_)
                            )
                            || is_readonly_shell_call(
                                &t.name,
                                &serde_json::Value::Object(call.function.arguments.clone()),
                            )
                    });
                    let (result, facts) = match interrupted {
                        Some(Interrupted::Settled(res, kept)) => (res, kept),
                        _ => {
                            let detail = if restarts >= RESTART_LIMIT {
                                format!(
                                    "会话在上一次运行期间中断（{}，连续崩溃恢复已达上限 {restarts}/{RESTART_LIMIT}），该工具调用未确认完成，已安全终止且不再自动重试。",
                                    StopCause::Restarted
                                )
                            } else if is_readonly {
                                format!(
                                    "会话在上一次运行期间中断（{}），该幂等只读工具调用未确认完成，已安全终止（恢复后可安全重跑）。",
                                    StopCause::Restarted
                                )
                            } else {
                                format!(
                                    "会话在上一次运行期间中断（{}），该副作用工具调用未确认完成，已安全终止且未静默重放。",
                                    StopCause::Restarted
                                )
                            };
                            let res = ToolResult::failed(ToolExecutionError::new(
                                ToolErrorKind::Cancelled,
                                detail,
                            ));
                            (res, ToolResultContext::default())
                        }
                    };
                    if !facts.is_empty() {
                        facts_pairs.push((call.id.clone(), facts));
                    }
                    msg_results.push(to_message_tool_result(&call, &result));
                }
                if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                    commit_tool_results_with_facts(&mut conv.0, msg_results, facts_pairs);
                    conv.0.halt(Halt::Kept);
                    conv.0.keep_halted();
                    let at = conv.0.entries().next_back().map(|e| e.id);
                    conv.0.end_turn(TurnEnd::Stopped {
                        by: Some(StopCause::Restarted),
                        at,
                        calls: Vec::new(),
                    });
                }
            } else if has_open_turn {
                let restarts = self
                    .store
                    .get::<RestartCount>(agent)
                    .map_or(0, |r| r.0)
                    .saturating_add(1);
                self.store.insert(agent, RestartCount(restarts));
                if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                    conv.0.halt(Halt::Kept);
                    conv.0.keep_halted();
                    let at = conv.0.entries().next_back().map(|e| e.id);
                    conv.0.end_turn(TurnEnd::Stopped {
                        by: Some(StopCause::Restarted),
                        at,
                        calls: Vec::new(),
                    });
                }
            } else {
                // 兼容历史旧版本落盘：非用户主动取消的失败/重启/退出态不再残留 Halt::Stopped，避免后续发送「.」或「继续」误注入用户手动终止标记。
                if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                    let non_user_halt = conv.0.halted() == Some(Halt::Stopped)
                        && conv.0.turns().next_back().is_some_and(|(_, last_turn)| {
                            matches!(
                                last_turn.end,
                                Some(TurnEnd::Failed { .. })
                                    | Some(TurnEnd::Stopped {
                                        by: Some(
                                            StopCause::Restarted
                                                | StopCause::Exit(_)
                                                | StopCause::Plugin { .. }
                                        ),
                                        ..
                                    })
                            )
                        });
                    if non_user_halt {
                        conv.0.keep_halted();
                    }
                }
                if self.store.get::<RestartCount>(agent).is_some_and(|r| r.0 > 0) {
                    self.store.insert(agent, RestartCount(0));
                }
            }
        }

        let hooks = std::mem::take(&mut self.hooks.on_reconcile);
        for hook in &hooks {
            hook(self);
        }
        self.hooks.on_reconcile = hooks;

        flush_session(&mut self.store)?;
        Ok(())
    }

    /// 派生新 Agent（Root / ChildOf / Like）。
    pub fn spawn_agent(
        &mut self,
        origin: Origin,
        spec: AgentSpec,
    ) -> Result<Entity, SpawnRefused> {
        let (from, parent) = match origin {
            Origin::Root => (None, None),
            Origin::ChildOf(agent) => (Some(agent), Some(agent)),
            Origin::Like(agent) => (
                Some(agent),
                self.store.get::<SpawnedBy>(agent).map(SpawnedBy::parent),
            ),
        };
        if let Some(from) = from
            && !self.store.has::<Agent>(from)
        {
            return Err(SpawnRefused::NotAnAgent);
        }
        let id = spec.id.unwrap_or_default();
        validate_new_agent_id(&self.store, &id)?;

        let parent_model = from.and_then(|e| self.store.get::<ModelChoice>(e).cloned());
        let parent_effort = from
            .and_then(|e| self.store.get::<ReasoningSetting>(e).copied())
            .unwrap_or_default();
        let (choice, effort) = ModelChoice::inherit(
            &self.store.resource::<Models>().0,
            (parent_model.as_ref(), parent_effort),
            spec.model.as_deref(),
            spec.effort.as_deref(),
        )
        .map_err(SpawnRefused::Model)?;

        let prompt = spec
            .system_prompt
            .map(SystemPrompt)
            .or_else(|| from.and_then(|e| self.store.get::<SystemPrompt>(e).cloned()))
            .unwrap_or_default();

        let same_model = choice.is_some() && choice == parent_model;
        let connection = if same_model {
            from.and_then(|e| self.store.get::<Connection>(e).cloned())
        } else {
            None
        }
        .or_else(|| {
            choice
                .as_ref()
                .and_then(|c| self.store.resource::<Models>().connect(&c.0).ok())
        });

        let max_output = spec
            .max_output_tokens
            .map(|n| MaxOutputTokens(Some(n)))
            .or_else(|| from.and_then(|e| self.store.get::<MaxOutputTokens>(e).copied()));
        let cache = from.and_then(|e| {
            let from_id = self.store.get::<AgentId>(e)?;
            let from_cache = self.store.get::<CacheKey>(e);
            Some(CacheKey(CacheKey::of(from_cache, from_id).to_owned()))
        });
        let under = spec
            .under
            .or_else(|| from.and_then(|e| self.store.get::<EffectParent>(e).map(|p| p.0)));

        let entity = self.store.spawn();
        self.store.insert(entity, Agent);
        self.store.insert(entity, id.clone());
        self.store.insert(entity, Conversation::default());
        self.store.insert(entity, effort);
        self.store.insert(entity, prompt);
        self.store.insert(entity, LastUsage::default());
        self.store.insert(entity, AgentInbox::default());
        if let Some(choice) = choice {
            self.store.insert(entity, choice);
        }
        if let Some(conn) = connection {
            self.store.insert(entity, conn);
        }
        if let Some(limit) = max_output
            && limit.0.is_some()
        {
            self.store.insert(entity, limit);
        }
        if let Some(cache) = cache {
            self.store.insert(entity, cache);
        }
        if let Some(under) = under {
            self.store.insert(entity, EffectParent(under));
        }
        if let Some(parent_entity) = parent {
            self.store.insert(entity, SpawnedBy::new(parent_entity));
            if let Some(children) = self.store.get_mut_untracked::<Spawned>(parent_entity) {
                children.0.push(entity);
            } else {
                self.store.insert(parent_entity, Spawned(vec![entity]));
            }
            if let (Some(log), Some(parent_id)) = (
                self.store.get_resource::<SessionLog>(),
                self.store.get::<AgentId>(parent_entity),
            ) {
                log.writer().open_log(&id.0, Some(&parent_id.0));
            }
        }
        self.store.resource_mut::<LiveAgents>().0.push(entity);
        Ok(entity)
    }

    /// 分叉已有 Agent（完整或截断到指定 `MessageId`），继承所有已注册的 `ForkRule::Copy` 组件。
    pub fn fork_agent(
        &mut self,
        from: Entity,
        through: Option<MessageId>,
    ) -> Result<Entity, ForkError> {
        let id = self
            .store
            .get::<AgentId>(from)
            .cloned()
            .ok_or(ForkError::NoAgent)?;
        let log = self
            .store
            .get_resource::<SessionLog>()
            .filter(|l| l.writer().is_live())
            .cloned()
            .ok_or(ForkError::NoLog)?;
        crate::cold_offload::hydrate_live_in_place(&mut self.store, from);
        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(from) {
            let _ = save_conversation(&log, from, &id, conv);
        }
        let to_id = AgentId::default();
        let copy = log
            .writer()
            .fork_log(&id.0, &to_id.0, through)
            .map_err(ForkError::Session)?;

        let whole = self.store.get::<Conversation>(from).is_some_and(|conv| {
            conv.entries().len() == copy.conversation.entries().len()
                && conv
                    .entries()
                    .zip(copy.conversation.entries())
                    .all(|(a, b)| a.id == b.id && a.made == b.made && a.message == b.message)
        });
        let measured = if whole {
            self.store.get::<LastUsage>(from).copied()
        } else {
            None
        };
        let cache_key = CacheKey(
            CacheKey::of(self.store.get::<CacheKey>(from), &id).to_owned(),
        );
        let connection = self.store.get::<Connection>(from).cloned();
        let source = Ancestor {
            agent: id.0.clone(),
            since: copy.conversation.next_id(),
        };
        let older = self
            .store
            .get::<ForkedFrom>(from)
            .map(|f| f.0.clone())
            .unwrap_or_default();
        let lineage = ForkedFrom(std::iter::once(source).chain(older).collect());

        let entity = self.store.spawn();
        self.store.insert(entity, Agent);
        self.store.insert(entity, to_id);
        let empty = copy.conversation.messages().is_empty();
        self.store.insert(entity, Conversation(copy.conversation));
        self.store.insert(entity, AgentInbox::default());

        let apply_fns: Vec<fn(&mut EntityStore, Entity, Entity)> = self
            .store
            .all_codecs()
            .iter()
            .filter(|c| !c.is_resource)
            .map(|c| c.fork_apply)
            .collect();
        for f in apply_fns {
            f(&mut self.store, from, entity);
        }

        self.store.insert(entity, cache_key);
        self.store.insert(entity, lineage);
        if let Some(conn) = connection {
            self.store.insert(entity, conn);
        }
        if let Some(usage) = measured {
            self.store.insert(entity, usage);
        } else if !empty {
            self.store.insert(entity, ContextStale::default());
        }
        self.store.mark_all_saved_dirty(entity);
        self.store.resource_mut::<LiveAgents>().0.push(entity);
        Ok(entity)
    }

    /// 切换 Agent 模型（运行中拒绝）。
    pub fn set_model(
        &mut self,
        agent: Entity,
        model_ref: &str,
        _kind: ChoiceKind,
    ) -> Result<(), String> {
        if !self.store.has::<Agent>(agent) {
            return Err("Agent 不存在".into());
        }
        if self.turns.contains_key(&agent) {
            self.notices.push(Notice::turn_running(agent));
            return Err("当前轮次正在运行，请先停止".into());
        }
        let models = self.store.resource::<Models>().clone();
        let found = models
            .0
            .catalog()
            .resolve(model_ref)
            .map_err(|e| e.to_string())?;
        let choice = ModelChoice(found.spec.reference());
        let connection = models.connect(&choice.0)?;
        let prev_conn = self.store.get::<Connection>(agent).cloned();
        if let Some(old) = prev_conn
            && old.spec.reference() != choice.0
        {
            let effort = self
                .store
                .get::<ReasoningSetting>(agent)
                .copied()
                .unwrap_or_default();
            let carried = carried_reasoning(&old.spec, effort, &connection.spec);
            self.store.insert(agent, carried);
        }
        self.store.insert(agent, choice);
        self.store.insert(agent, connection);
        self.store.remove::<ModelRefused>(agent);
        Ok(())
    }

    /// 设置 Agent 思考档位（运行中拒绝；`None` 表示省略 effort 参数）。
    pub fn set_reasoning(
        &mut self,
        agent: Entity,
        effort: ReasoningSetting,
        _kind: ChoiceKind,
    ) -> Result<(), String> {
        if !self.store.has::<Agent>(agent) {
            return Err("Agent 不存在".into());
        }
        if self.turns.contains_key(&agent) {
            self.notices.push(Notice::turn_running(agent));
            return Err("当前轮次正在运行，请先停止".into());
        }
        self.store.insert(agent, effort);
        Ok(())
    }

    /// 向指定 Agent 投递消息（支持 `Steer` / `Queue` / `Inform` 与 `delivery_id` 幂等去重）。
    /// 不在投递点重入启动轮次，由 `step()` 按 `live_agents` 顺序稳定调度，避免父子工具结算竞态。
    pub fn deliver(&mut self, agent: Entity, message: Incoming) -> Result<(), String> {
        if !self.store.has::<Agent>(agent) {
            return Err("Agent 不存在".into());
        }
        if message.is_empty() {
            return Err("消息不能为空".into());
        }
        if !self.store.has::<AgentInbox>(agent) {
            self.store.insert(agent, AgentInbox::default());
        }
        let is_steer = message.mode == DeliveryMode::Steer;
        let accepted = self
            .store
            .get_mut_untracked::<AgentInbox>(agent)
            .unwrap()
            .push(message);
        if accepted && is_steer {
            self.on_steer_delivered(agent);
        }
        self.needs_maintenance = true;
        self.wake.notify();
        Ok(())
    }

    /// 抽回排队中（`Queue`）但尚未开始执行的输入。
    pub fn recall_queued(&mut self, agent: Entity) -> Vec<Incoming> {
        self.store
            .get_mut_untracked::<AgentInbox>(agent)
            .map(AgentInbox::recall_queued)
            .unwrap_or_default()
    }

    /// 停止指定 Agent（以及当 `below = true` 时其全部子 Agent）。
    pub fn stop_agent(&mut self, agent: Entity, cause: StopCause, below: bool) {
        let mut targets = vec![agent];
        if below {
            let mut idx = 0;
            while idx < targets.len() {
                let cur = targets[idx];
                idx += 1;
                if let Some(children) = self.store.get::<Spawned>(cur) {
                    targets.extend(children.iter());
                }
            }
        }
        for target in targets {
            self.stop_single_agent(target, cause.clone(), !below);
        }
        self.needs_maintenance = true;
        let _ = flush_session(&mut self.store);
        self.wake.notify();
    }

    pub(super) fn stop_single_agent(&mut self, agent: Entity, cause: StopCause, alone: bool) {
        let hooks = std::mem::take(&mut self.hooks.on_stop);
        for hook in &hooks {
            hook(self, agent);
        }
        self.hooks.on_stop = hooks;

        let side_ids: Vec<EffectId> = self
            .side_calls
            .iter()
            .filter(|(_, s)| s.agent == agent && !s.settled && !s.non_blocking)
            .map(|(&id, _)| id)
            .collect();
        for id in side_ids {
            if let Some(mut slot) = self.side_calls.remove(&id)
                && let Some(a) = slot.abort.take()
            {
                a.abort();
            }
        }

        let prog_ids: Vec<EffectId> = self
            .programmatic
            .iter()
            .filter(|(_, s)| s.agent == agent)
            .map(|(&id, _)| id)
            .collect();
        for id in prog_ids {
            if let Some(mut slot) = self.programmatic.remove(&id)
                && let Some(a) = slot.abort.take()
            {
                a.abort();
            }
            self.programmatic_sub_counts.remove(&id);
        }

        let Some(mut turn) = self.turns.remove(&agent) else {
            self.pending_hook_overlays.remove(&agent);
            if matches!(cause, StopCause::User)
                && let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent)
            {
                conv.0.halt(Halt::Stopped);
            }
            self.last_outcomes
                .insert(agent, TurnOutcome::Stopped(Stop { cause: cause.clone(), alone }));
            if !self.exiting && matches!(cause, StopCause::User) {
                self.notices.push(Notice::info(agent, "Stopped."));
            }
            self.try_finish_root_run(agent);
            return;
        };
        turn.cancel_tasks();

        let why = cause.to_string();
        let mut cut = Vec::new();
        if !turn.tool_slots.is_empty() {
            let mut msg_results = Vec::with_capacity(turn.tool_slots.len());
            let mut facts_pairs = Vec::new();
            for slot in &turn.tool_slots {
                let result = match &slot.outcome {
                    Some(Ok(Answered::ToolResult { result })) => result.clone(),
                    Some(Err(err)) => ToolResult::failed(ToolExecutionError::new(
                        ToolErrorKind::Cancelled,
                        err.to_string(),
                    )),
                    _ => {
                        cut.push(slot.call_ref);
                        ToolResult::failed(ToolExecutionError::new(
                            ToolErrorKind::Cancelled,
                            format!("已停止：{why}"),
                        ))
                    }
                };
                if let Some(facts) = &slot.facts
                    && !facts.is_empty()
                {
                    facts_pairs.push((slot.call.id.clone(), facts.clone()));
                }
                msg_results.push(to_message_tool_result(&slot.call, &result));
            }
            if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
                commit_tool_results_with_facts(&mut conv.0, msg_results, facts_pairs);
            }
        } else {
            let content = turn.partial.stopped();
            if !content.is_empty()
                && let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent)
            {
                let aborted =
                    AssistantMessage::aborted(None, content, format!("stopped: {why}"));
                let reply = conv.0.push(Message::Assistant(aborted.clone()));
                cut.extend(CallRef::calls(reply, &aborted).map(|(at, _)| at));
            }
        }

        if let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent) {
            conv.0.halt(match cause {
                StopCause::User => Halt::Stopped,
                StopCause::Restarted | StopCause::Exit(_) | StopCause::Plugin { .. } => Halt::Kept,
            });
            let at = conv
                .0
                .entries()
                .next_back()
                .filter(|e| e.id >= turn.start)
                .map(|e| e.id);
            conv.0.end_turn(TurnEnd::Stopped {
                by: Some(cause.clone()),
                at,
                calls: cut,
            });
        }

        self.last_outcomes
            .insert(agent, TurnOutcome::Stopped(Stop { cause: cause.clone(), alone }));
        if !self.exiting && matches!(cause, StopCause::User) {
            self.notices.push(Notice::info(agent, "Stopped."));
        }
        self.try_finish_root_run(agent);
    }

    /// 触发 SideCall（用于上下文压缩摘要、会话标题生成等辅助模型调用）。
    pub fn start_side_call(
        &mut self,
        agent: Entity,
        purpose: impl Into<String>,
        model_request: ModelRequest,
    ) -> Result<EffectId, ErrorReport> {
        self.start_side_call_with_run(agent, purpose, model_request, true, false)
    }

    /// 触发后台维护 SideCall：仅在当前存在活动 Run 时记入其账本，不覆盖已结束的用户 RunState。
    pub fn start_background_side_call(
        &mut self,
        agent: Entity,
        purpose: impl Into<String>,
        model_request: ModelRequest,
    ) -> Result<EffectId, ErrorReport> {
        self.start_side_call_with_run(agent, purpose, model_request, false, false)
    }

    /// 触发非阻塞后台 SideCall（如投机预压缩 / 标题生成）：不将 Agent 标为 busy，不阻断新用户提交。
    pub fn start_non_blocking_side_call(
        &mut self,
        agent: Entity,
        purpose: impl Into<String>,
        model_request: ModelRequest,
    ) -> Result<EffectId, ErrorReport> {
        self.start_side_call_with_run(agent, purpose, model_request, false, true)
    }

    pub(super) fn start_side_call_with_run(
        &mut self,
        agent: Entity,
        purpose: impl Into<String>,
        mut model_request: ModelRequest,
        attach_or_resume_run: bool,
        explicit_non_blocking: bool,
    ) -> Result<EffectId, ErrorReport> {
        let connection = model_request
            .connection
            .clone()
            .or_else(|| self.store.get::<Connection>(agent).cloned())
            .ok_or_else(|| ErrorReport::new(ErrorKind::Request, NO_MODEL))?;
        let purpose_str = purpose.into();
        let non_blocking = explicit_non_blocking || purpose_str == "ziagent.session_title";
        let effect_id = self.effects.next_id();
        let execution = execution::build_execution_ref(
            &self.store,
            agent,
            effect_id,
            None,
            self.current_turn_index(agent),
            None,
            true,
            None,
        );
        if !non_blocking && (attach_or_resume_run || execution::owner(&self.store, agent).is_some())
        {
            execution::admit_operation(self, agent, effect_id, execution.as_ref(), true, None)?;
        }
        let _ = model_request.finalize(&connection);
        let request = model_request.request.clone();
        let kind = EffectKind::Completion {
            request,
            stream: true,
        };
        let origin = DispatchContext {
            scope: self
                .store
                .get::<AgentId>(agent)
                .map(|id| Arc::<str>::from(id.0.as_str())),
            purpose: Some(purpose_str.clone().into()),
            parent: None,
            execution: execution.clone(),
        };
        let fut = self.effects.run(
            effect_id,
            origin,
            connection.handler.0.clone(),
            kind,
            |reply| async move { collect_reply_simple(reply).await },
        );
        let tx = self.async_tx.clone();
        let wake = self.wake.clone();
        let handle = self.tokio_handle().spawn(async move {
            let (outcome, facts) = fut.await;
            let _ = tx.send(AsyncEvent::SideCallFinished {
                effect_id,
                outcome,
                facts,
                answered_at: Instant::now(),
            });
            wake.notify_host();
        });
        self.side_calls.insert(
            effect_id,
            SideCallSlot {
                agent,
                effect_id,
                purpose: purpose_str,
                non_blocking,
                connection,
                execution,
                created_at: Instant::now(),
                started_ms: now_ms(),
                abort: Some(handle.abort_handle()),
                outcome: None,
                settled: false,
            },
        );
        Ok(effect_id)
    }

    pub fn abort_side_call(&mut self, effect_id: EffectId) {
        if let Some(mut slot) = self.side_calls.remove(&effect_id)
            && let Some(a) = slot.abort.take()
        {
            a.abort();
        }
    }

    pub fn take_side_call_outcome(
        &mut self,
        effect_id: EffectId,
    ) -> Option<Result<Answered, ErrorReport>> {
        let ready = self.side_calls.get(&effect_id).is_some_and(|s| s.settled);
        if ready {
            self.side_calls.remove(&effect_id).and_then(|s| s.outcome)
        } else {
            None
        }
    }

    /// 程序化子调用（供 `ptc` / `run_code` 直接经同一工具注册表、权限、预算与并发门派发）。
    pub fn submit_programmatic_call(
        &mut self,
        agent: Entity,
        parent_effect: Option<EffectId>,
        inherited: Option<ExecutionRef>,
        mut call: ToolCall,
    ) -> Result<EffectId, ErrorReport> {
        let effect_id = self.effects.next_id();
        let execution = execution::build_execution_ref(
            &self.store,
            agent,
            effect_id,
            parent_effect,
            self.current_turn_index(agent),
            None,
            false,
            inherited.as_ref(),
        );
        let registered = self.prepare_tool_call(agent, &mut call, false)?;
        let turn_id = self.turns.get(&agent).map(|t| t.turn_id).unwrap_or(0);
        let pre_notes = self.run_pre_tool_transform_hooks(agent, turn_id, effect_id, true, &mut call);
        for note in pre_notes {
            self.push_hook_overlay(agent, "ziagent.hook_note", note);
        }

        let raw_args = serde_json::Value::Object(call.function.arguments.clone());
        let footprint = registered.compute_footprint(&raw_args);
        self.emit_tool_started(agent, turn_id, &call.id, effect_id, &registered, &raw_args);

        let verdict = self.gate_tool_call(agent, effect_id, &call, &footprint, true);
        match verdict {
            GateVerdict::Refuse(why) | GateVerdict::Hold(why) => {
                let err = ErrorReport::new(ErrorKind::Denied, why).refused();
                let cid = call.id.to_string();
                self.emit_tool_terminal_event(
                    agent,
                    turn_id,
                    &cid,
                    effect_id,
                    call.function.name.as_str(),
                    &Err(err.clone()),
                    0.0,
                );
                return Err(err);
            }
            GateVerdict::Allow => {}
        }

        execution::admit_operation(
            self,
            agent,
            effect_id,
            execution.as_ref(),
            false,
            Some(&registered.name),
        )?;

        let created_at = Instant::now();
        let started_ms = now_ms();
        let mut slot = ProgrammaticSlot {
            agent,
            parent_effect,
            effect_id,
            call: call.clone(),
            footprint,
            execution: execution.clone(),
            created_at,
            started_at: created_at,
            started_ms,
            abort: None,
            outcome: None,
            facts: None,
            settled: false,
        };
        match registered.handler {
            ToolHandler::Async(handler) => {
                let kind = EffectKind::ToolCall {
                    name: registered.def.name.to_string(),
                    args: raw_args.to_string(),
                };
                let origin = self.dispatch_context(agent, "ptc_call", parent_effect, execution);
                let emitter = self.make_tool_event_emitter(
                    agent,
                    turn_id,
                    call.id.to_string(),
                    effect_id,
                    registered.name.as_str(),
                );
                let extra_scopes: Vec<Arc<dyn std::any::Any + Send + Sync>> = vec![Arc::new(emitter)];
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
                let handle = self.tokio_handle().spawn(async move {
                    let started_at = Instant::now();
                    let (outcome, facts) = fut.await;
                    let _ = tx.send(AsyncEvent::ProgrammaticFinished {
                        effect_id,
                        outcome,
                        facts,
                        started_at,
                        answered_at: Instant::now(),
                    });
                    wake.notify_host();
                });
                slot.abort = Some(handle.abort_handle());
                self.programmatic.insert(effect_id, slot);
            }
            ToolHandler::Stateful(func) => {
                let agent_id = self
                    .store
                    .get::<AgentId>(agent)
                    .cloned()
                    .unwrap_or_default();
                let stateful_call = StatefulCall {
                    agent,
                    agent_id,
                    effect_id,
                    parent: parent_effect,
                    tool_call: call,
                    in_reply: None,
                    execution_ref: execution,
                };
                self.programmatic.insert(effect_id, slot);
                if let Some((outcome, facts)) =
                    super::tools_settle::stateful_reply_to_outcome(func(self, stateful_call))
                {
                    self.complete_pending_call(effect_id, outcome, facts);
                }
            }
        }
        Ok(effect_id)
    }

    pub fn take_programmatic_outcome(
        &mut self,
        effect_id: EffectId,
    ) -> Option<(Result<Answered, ErrorReport>, Option<ToolResultContext>)> {
        let ready = self.programmatic.get(&effect_id).is_some_and(|p| p.settled);
        if ready {
            self.programmatic
                .remove(&effect_id)
                .map(|p| (p.outcome.unwrap(), p.facts))
        } else {
            None
        }
    }

    pub fn cancel_programmatic_call(&mut self, effect_id: EffectId) {
        if let Some(mut slot) = self.programmatic.remove(&effect_id)
            && let Some(a) = slot.abort.take()
        {
            a.abort();
        }
    }

    /// 供挂起的状态工具（如 `ask_user_question`、`tool_search`、`ptc`）回写最终结果。
    pub fn complete_pending_call(
        &mut self,
        effect_id: EffectId,
        outcome: Result<Answered, ErrorReport>,
        facts: Option<ToolResultContext>,
    ) {
        self.needs_maintenance = true;
        let now = Instant::now();
        if self.programmatic.contains_key(&effect_id) {
            self.settle_programmatic(effect_id, outcome, facts, now, now);
            self.wake.notify();
            return;
        }
        let found = self.turns.iter().find_map(|(&agent, turn)| {
            turn.tool_slots
                .iter()
                .find(|s| s.effect_id == effect_id && !s.settled)
                .map(|s| (agent, turn.turn_id, s.call.id.clone(), s.started_at.unwrap_or(now)))
        });
        if let Some((agent, turn_id, call_id, started_at)) = found {
            self.settle_tool_slot(
                agent,
                turn_id,
                call_id,
                effect_id,
                outcome,
                facts,
                started_at,
                now,
            );
            self.wake.notify();
        }
    }

    /// 解除挂起的模型请求（例如上下文压缩 SideCall 完成后调用）。
    pub fn resume_held_model_request(&mut self, agent: Entity) {
        if let Some(turn) = self.turns.get_mut(&agent) {
            let turn_id = turn.turn_id;
            turn.held_reason = None;
            if let Some(mut req) = turn.held_model_request.take() {
                self.drain_steer_for_held_turn(agent, &mut req);
                self.dispatch_model_request(agent, turn_id, req);
            } else {
                self.launch_model_step(agent, turn_id);
            }
        }
    }

    /// 在上下文溢出时标记当前轮次挂起，交由压缩扩展完成恢复后调用 `resume_held_model_request`。
    pub fn hold_turn(&mut self, agent: Entity, reason: impl Into<String>) {
        if let Some(turn) = self.turns.get_mut(&agent) {
            turn.held_reason = Some(reason.into());
        }
    }

}
