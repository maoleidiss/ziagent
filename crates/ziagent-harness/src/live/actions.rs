//! `LiveSession` 输入提交、策略/目标/待办/压缩命令与回退/取消控制。
use super::*;

impl LiveSession {
    pub fn submit(&mut self, text: &str) -> Result<(), HarnessError> {
        self.submit_with_effort(text, None)
    }
    pub fn submit_with_effort(
        &mut self,
        text: &str,
        effort: Option<&str>,
    ) -> Result<(), HarnessError> {
        self.submit_input(text, &[], effort, InputMode::Queue, None, false)
    }
    /// 用户在子代理对话里直接发话:把文本按 followup 语义投递给指定子代理(不经主代理转发)。
    /// 成功返回目标 agent_id 字符串;目标已归档/临时任务已结束时返回 Err,由桌面端回退主会话提及。
    pub fn deliver_to_agent(
        &mut self,
        agent_id: &str,
        text: &str,
        mode: InputMode,
    ) -> Result<String, HarnessError> {
        crate::agents::deliver_user_followup(self.harness.rt_mut(), self.agent, agent_id, text, mode)
            .map_err(|e| {
                HarnessError::Execution(ziagent_core::error::ErrorReport::new(
                    ziagent_core::error::ErrorKind::Request,
                    e,
                ))
            })
    }
    pub(crate) fn deliver_command_with_media(
        &mut self,
        text: &str,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        effort: Option<&str>,
        mode: InputMode,
        delivery_id: Option<String>,
    ) -> Result<(), HarnessError> {
        self.deliver_command_with_media_and_modes(
            text,
            images,
            attachments,
            effort,
            mode,
            delivery_id,
            &[],
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn deliver_command_with_media_and_modes(
        &mut self,
        text: &str,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        effort: Option<&str>,
        mode: InputMode,
        delivery_id: Option<String>,
        submit_modes: &[String],
    ) -> Result<(), HarnessError> {
        self.submit_input_with_title_seed_and_modes(
            text,
            None,
            images,
            attachments,
            effort,
            mode,
            delivery_id,
            true,
            submit_modes,
        )
    }
    fn submit_input(
        &mut self,
        text: &str,
        images: &[crate::command_service::ImageInput],
        effort: Option<&str>,
        mode: InputMode,
        delivery_id: Option<String>,
        allow_busy: bool,
    ) -> Result<(), HarnessError> {
        self.submit_input_with_title_seed_and_modes(
            text,
            None,
            images,
            &[],
            effort,
            mode,
            delivery_id,
            allow_busy,
            &[],
        )
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    fn submit_input_with_title_seed(
        &mut self,
        text: &str,
        title_seed: Option<&str>,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        effort: Option<&str>,
        mode: InputMode,
        delivery_id: Option<String>,
        allow_busy: bool,
    ) -> Result<(), HarnessError> {
        self.submit_input_with_title_seed_and_modes(
            text,
            title_seed,
            images,
            attachments,
            effort,
            mode,
            delivery_id,
            allow_busy,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_input_with_title_seed_and_modes(
        &mut self,
        text: &str,
        title_seed: Option<&str>,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        effort: Option<&str>,
        mode: InputMode,
        delivery_id: Option<String>,
        allow_busy: bool,
        submit_modes: &[String],
    ) -> Result<(), HarnessError> {
        if text.trim().is_empty() && images.is_empty() && attachments.is_empty() {
            return Err(HarnessError::EmptyMessage);
        }
        let normalized_images = normalize_command_images(images)?;
        let (att_notes, att_media) =
            super::attachments::ingest_command_attachments(text, attachments)?;
        let has_prior_user_prompt = self
            .harness
            .rt()
            .store
            .get::<Conversation>(self.agent)
            .is_some_and(|conv| {
                conv.entries().any(|e| {
                    e.is_users_own()
                        && match e.message {
                            Message::User { content } => content.iter().any(|part| match part {
                                UserContent::Text(v) => {
                                    !ziagent_core::conversation::is_attachment_text(&v.text)
                                        && !v.text.trim().is_empty()
                                }
                                _ => false,
                            }),
                            _ => false,
                        }
                })
            });
        let rt = self.harness.rt();
        let busy = crate::agents::busy_for(rt, self.agent);
        if busy && (!allow_busy || effort.is_some()) {
            return Err(HarnessError::Busy);
        }
        if !busy {
            self.auto_retry_count = 0;
            if rt.store.get::<ziagent_runtime::prelude::RestartCount>(self.agent).is_some_and(|r| r.0 > 0) {
                self.harness.rt_mut().store.insert(self.agent, ziagent_runtime::prelude::RestartCount(0));
            }
            self.resolve_request_effort(effort)?;
            crate::strategies::begin_task(self.harness.rt_mut(), self.agent);
        }
        crate::self_wake::cancel_transient_on_user_input(self.harness.rt_mut(), self.agent);
        if !busy {
            crate::quality::refresh_all_overlays(self.harness.rt_mut(), self.agent);
            crate::personal_companion::refresh_dynamic_context(self.harness.rt_mut(), self.agent);
        }
        let existing_hashes = self
            .harness
            .rt()
            .store
            .get::<ProjectContextSnapshot>(self.agent)
            .map(|s| s.sent_hashes.clone())
            .unwrap_or_default();
        let current_head = read_git_head(self.harness.workspace());
        let prev_head = self
            .harness
            .rt()
            .store
            .get::<ProjectContextSnapshot>(self.agent)
            .and_then(|s| s.last_git_head.clone());
        if current_head != prev_head {
            if let Some(branch) = &current_head {
                let agent = self.agent;
                self.harness.rt_mut().set_prompt_section(
                    PromptSection::new(
                        "ziagent.world_state",
                        format!("Workspace Git branch switched to: {branch}"),
                    )
                    .dynamic()
                    .for_agent(agent),
                );
            } else {
                self.harness
                    .rt_mut()
                    .remove_prompt_section("ziagent.world_state", Some(self.agent));
            }
            if let Some(snap) = self
                .harness
                .rt_mut()
                .store
                .get_mut::<ProjectContextSnapshot>(self.agent)
            {
                snap.last_git_head = current_head;
            }
        }
        let (frontier, mut parts, newly_sent) = {
            let conversation = self.harness.rt().store.get::<Conversation>(self.agent);
            let frontier = conversation.and_then(|c| c.entries().next_back().map(|e| e.id));
            let mut parts = Vec::new();
            let mut newly_sent = Vec::new();
            for attachment in &self.context {
                let hash = attachment_hash(attachment);
                let already_sent = existing_hashes.contains(&hash)
                    || conversation.is_some_and(|conversation| {
                        conversation
                            .messages()
                            .iter()
                            .any(|message| match message.as_ref() {
                                Message::User { content } => {
                                    content.iter().any(|item| item == &attachment.content)
                                }
                                _ => false,
                            })
                    });
                if !already_sent {
                    parts.push(MessagePart::Attachment(attachment.clone()));
                    newly_sent.push(hash);
                }
            }
            (frontier, parts, newly_sent)
        };
        if !newly_sent.is_empty()
            && let Some(snap) = self
                .harness
                .rt_mut()
                .store
                .get_mut::<ProjectContextSnapshot>(self.agent)
        {
            snap.sent_hashes.extend(newly_sent);
        }
        let store = self
            .harness
            .rt()
            .store
            .get_resource::<ziagent_runtime::session_log::SessionStore>();
        for (label, mt, encoded) in normalized_images {
            let content = UserContent::image_base64(encoded, Some(mt), None);
            if let UserContent::Image(ref img) = content
                && let Some((bytes, mime)) = super::attachments::decode_user_image(img)
                && let Some(art) = super::attachments::persist_image_artifact(store, &bytes, mime)
            {
                self.user_image_meta.insert(art.hash.0, (label.clone(), None));
            }
            parts.push(MessagePart::Attachment(Attachment { label, content }));
        }
        for att in &att_media {
            if let UserContent::Image(ref img) = att.content
                && let Some((bytes, mime)) = super::attachments::decode_user_image(img)
                && let Some(art) = super::attachments::persist_image_artifact(store, &bytes, mime)
            {
                self.user_image_meta
                    .entry(art.hash.0)
                    .or_insert_with(|| (att.label.clone(), None));
            }
        }
        let seed_text = super::attachments::append_attachment_parts(
            text,
            att_notes,
            att_media,
            &mut parts,
        );
        let mut recorded_modes = Vec::new();
        for m in submit_modes {
            let clean_m = m.trim().to_ascii_lowercase();
            if !clean_m.is_empty() && !recorded_modes.contains(&clean_m) {
                recorded_modes.push(clean_m);
            }
        }
        if let Some(st) = self
            .harness
            .rt()
            .store
            .get::<crate::strategies::StrategyState>(self.agent)
        {
            // 与 projection.view.modes 同一口径：一次性计划在本轮提交时同样记录为 plan。
            let active_modes = [
                (st.plan, "plan"),
                (st.explore.is_some(), "explore"),
                (st.swarm, "swarm"),
                (
                    st.goal.as_ref().is_some_and(|g| {
                        matches!(
                            g.status,
                            crate::strategies::GoalStatus::Active
                                | crate::strategies::GoalStatus::Waiting
                                | crate::strategies::GoalStatus::Evaluating
                        )
                    }),
                    "goal",
                ),
            ];
            for (on, name) in active_modes {
                if on && !recorded_modes.iter().any(|x| x == name) {
                    recorded_modes.push(name.to_owned());
                }
            }
        }
        if busy && matches!(mode, InputMode::Steer) && !recorded_modes.iter().any(|x| x == "steer") {
            recorded_modes.push("steer".to_owned());
        }
        let (hook_contexts, hook_warnings) =
            crate::user_hooks::fire_user_prompt_submit(self.harness.rt_mut(), self.agent, text);
        for ctx in hook_contexts {
            self.harness
                .rt_mut()
                .push_hook_overlay(self.agent, "ziagent.user_prompt_hook", ctx);
        }
        for warn in hook_warnings {
            self.harness
                .rt_mut()
                .notices
                .push(Notice::warn(self.agent, warn));
        }
        let anchor_src = if !text.trim().is_empty() {
            text
        } else {
            &seed_text
        };
        crate::strategies::anchor_explore_problem(self.harness.rt_mut(), self.agent, anchor_src);
        let previous = self.run_id();
        self.harness.deliver_parts_with_modes(
            self.agent,
            parts,
            match mode {
                InputMode::Queue => DeliveryMode::Queue,
                InputMode::Steer => DeliveryMode::Steer,
            },
            delivery_id,
            allow_busy,
            recorded_modes,
        )?;
        if let Some(run_id) = self.run_id().filter(|id| Some(id) != previous.as_ref()) {
            self.run_frontier = Some((run_id, frontier));
        }
        if !has_prior_user_prompt {
            let att_label = attachments
                .first()
                .map(|a| a.label.as_str())
                .or_else(|| images.first().map(|i| i.label.as_str()));
            let fallback_seed = if seed_text.is_empty() {
                att_label.map(|l| format!("查看附件：{l}")).unwrap_or_else(|| "请查看附件".into())
            } else {
                seed_text
            };
            self.maybe_start_session_title(title_seed.unwrap_or(&fallback_seed));
        }
        Ok(())
    }

    fn maybe_start_session_title(&mut self, prompt: &str) {
        if !self.auto_session_title { return; }
        let trimmed = prompt.trim();
        if trimmed.is_empty() || trimmed.starts_with("<agent_msg ") || trimmed.starts_with("<peer_msg ") || trimmed.starts_with("子任务 Handoff：") { return; }
        let awaiting_first_token = self
            .harness
            .rt()
            .turns
            .get(&self.agent)
            .is_some_and(|t| t.first_item_ms.is_none());
        if awaiting_first_token {
            let workspace = self.harness.workspace().to_path_buf();
            let session_dir = self.session_dir().to_path_buf();
            let rt = self.harness.rt_mut();
            if rt.store.get::<SessionTitle>(self.agent).is_some_and(|t| !t.0.trim().is_empty())
                || rt.store.get_resource::<PendingSessionTitles>().is_some_and(|p| p.0.contains_key(&self.agent))
                || rt.store.get_resource::<DeferredSessionTitles>().is_some_and(|d| d.0.contains_key(&self.agent))
            {
                return;
            }
            rt.store.init_resource::<DeferredSessionTitles>();
            rt.store.resource_mut::<DeferredSessionTitles>().0.insert(
                self.agent,
                DeferredTitleSeed {
                    prompt: trimmed.to_owned(),
                    submitted_at: std::time::Instant::now(),
                    workspace,
                    session_dir,
                },
            );
            return;
        }
        let existing_titles = ziagent_harness_ext::session_meta::workspace_session_titles(self.harness.workspace(), Some(self.session_dir()));
        let rt = self.harness.rt_mut();
        if rt.store.get::<SessionTitle>(self.agent).is_some_and(|t| !t.0.trim().is_empty())
            || rt.store.get_resource::<PendingSessionTitles>().is_some_and(|p| p.0.contains_key(&self.agent))
        {
            return;
        }
        let worker_alias = rt.store.get_resource::<crate::agents::WorkerModelAlias>().and_then(|w| w.0.as_deref()).map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned);
        let Some(connection) = worker_alias.and_then(|alias| rt.store.resource::<Models>().connect(&alias).ok()).or_else(|| rt.store.get::<Connection>(self.agent).cloned()) else { return; };
        let model_req = build_title_request(trimmed, connection, false);
        if let Ok(effect_id) = rt.start_background_side_call(self.agent, "ziagent.session_title", model_req) {
            rt.store.init_resource::<PendingSessionTitles>();
            rt.store.resource_mut::<PendingSessionTitles>().0.insert(self.agent, PendingTitleJob { effect_id, prompt: trimmed.to_owned(), existing_titles, attempt: 0 });
        }
    }
    pub fn first_token_epoch(&self) -> u64 {
        self.harness.rt().first_token_epoch()
    }
    pub fn visible_epoch(&self) -> u64 {
        self.harness.rt().visible_epoch()
    }
    pub fn tick(&mut self) -> Result<(), HarnessError> {
        self.harness.tick()
    }
    pub async fn wait_and_tick(&mut self) -> Result<(), HarnessError> {
        self.harness.wait_and_tick().await
    }
    pub fn is_busy(&self) -> bool {
        let rt = self.harness.rt();
        crate::agents::busy_for(rt, self.agent)
            || rt
                .store
                .resource::<crate::extensions::RuntimeExtensions>()
                .background_work(rt)
    }
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let wake = std::sync::Arc::new(wake);
        let term_wake = wake.clone();
        if let Some(term) = self
            .harness
            .rt()
            .store
            .get_resource::<crate::extensions::TerminalService>()
            .cloned()
        {
            term.0.set_wake(move || term_wake());
        }
        self.harness.rt_mut().set_wake(move || wake());
    }
    pub fn strategy(&self) -> crate::strategies::StrategyState {
        self.harness
            .rt()
            .store
            .get::<crate::strategies::StrategyState>(self.agent)
            .cloned()
            .unwrap_or_default()
    }
    pub fn mode(&mut self, mode: &str, enabled: bool) -> Result<(), HarnessError> {
        crate::strategies::set_mode(self.harness.rt_mut(), self.agent, mode, enabled)
            .map_err(HarnessError::Model)?;
        self.harness.tick()
    }
    pub fn plan_one_shot(&mut self) -> Result<(), HarnessError> {
        self.plan_one_shot_for_mode(InputMode::Queue)
    }
    pub fn plan_one_shot_for_mode(&mut self, mode: InputMode) -> Result<(), HarnessError> {
        crate::strategies::set_plan_one_shot_for_mode(
            self.harness.rt_mut(),
            self.agent,
            matches!(mode, InputMode::Steer),
        );
        self.harness.tick()
    }
    pub fn reset_explore(&mut self) -> Result<(), HarnessError> {
        crate::strategies::reset_explore(self.harness.rt_mut(), self.agent)
            .map_err(HarnessError::Model)?;
        self.harness.tick()
    }
    pub fn agent_concurrency(&mut self, limit: usize) -> Result<(), HarnessError> {
        crate::strategies::set_concurrency(self.harness.rt_mut(), self.agent, limit)
            .map_err(HarnessError::Model)?;
        self.harness.tick()
    }
    pub fn goal(
        &mut self,
        condition: &str,
        criteria: Vec<crate::strategies::GoalCriterion>,
        max_continuations: u32,
    ) -> Result<(), HarnessError> {
        self.goal_with_options(
            condition,
            criteria,
            max_continuations,
            None,
            None,
            &[],
            &[],
            InputMode::Queue,
            None,
            &[],
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn goal_with_options(
        &mut self,
        condition: &str,
        criteria: Vec<crate::strategies::GoalCriterion>,
        max_continuations: u32,
        prompt_override: Option<&str>,
        effort: Option<&str>,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        mode: InputMode,
        delivery_id: Option<String>,
        submit_modes: &[String],
    ) -> Result<(), HarnessError> {
        if crate::agents::busy_for(self.harness.rt(), self.agent) {
            return Err(HarnessError::Busy);
        }
        if effort.is_some() {
            self.validate_request_effort(effort)?;
        }
        crate::strategies::declare_goal(
            self.harness.rt_mut(),
            self.agent,
            condition.into(),
            criteria,
            max_continuations,
        )
        .map_err(HarnessError::Model)?;
        let text = prompt_override.unwrap_or(condition);
        let mut combined_modes = vec!["goal".to_owned()];
        for m in submit_modes {
            if !combined_modes.iter().any(|x| x == m) {
                combined_modes.push(m.clone());
            }
        }
        self.submit_input_with_title_seed_and_modes(
            text,
            None,
            images,
            attachments,
            effort,
            mode,
            delivery_id,
            true,
            &combined_modes,
        )
    }
    pub(crate) fn validate_request_effort(&self, request: Option<&str>) -> Result<(), HarnessError> {
        if self.models.is_none() || request.is_none() {
            return Ok(());
        }
        let _ = self.resolve_effort_for_active_agent(request)?;
        Ok(())
    }
    pub fn clear_goal(&mut self) -> Result<(), HarnessError> {
        crate::strategies::clear_goal(self.harness.rt_mut(), self.agent);
        if crate::agents::busy_for(self.harness.rt(), self.agent) {
            crate::compaction::cancel(self.harness.rt_mut(), self.agent);
            self.harness.cancel(self.agent)?;
        }
        self.harness.tick()
    }
    pub fn todo_state(&self) -> Option<crate::todo::TodoList> {
        self.harness
            .rt()
            .store
            .get::<crate::todo::TodoList>(self.agent)
            .cloned()
    }
    pub fn set_todo_required(&mut self, enabled: bool) -> Result<(), HarnessError> {
        crate::todo::set_require_before_execute(self.harness.rt_mut(), self.agent, enabled);
        self.harness.tick()
    }
    pub fn set_todo_collapsed(&mut self, collapsed: bool) -> Result<(), HarnessError> {
        crate::todo::set_collapsed(self.harness.rt_mut(), self.agent, collapsed);
        self.harness.tick()
    }
    pub fn clear_todo(&mut self) -> Result<(), HarnessError> {
        crate::todo::clear(self.harness.rt_mut(), self.agent);
        self.harness.tick()
    }
    pub fn todo_plan(&mut self, text: &str) -> Result<(), HarnessError> {
        self.todo_plan_with_options(text, None, &[], &[], InputMode::Queue, None, &[])
    }
    pub(crate) fn todo_plan_prompt(clean: &str) -> String {
        format!(
            "Goal: {clean}\n\n\
Plan and execute cleanly:\n\
1. Run independent read-only inspections concurrently first;\n\
2. Call `todo` (action: \"set\") to record concise stage steps (independent steps may share work or run in parallel);\n\
3. Sync progress dynamically with `todo` (action: \"update\" or \"set\")."
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn todo_plan_with_options(
        &mut self,
        text: &str,
        effort: Option<&str>,
        images: &[crate::command_service::ImageInput],
        attachments: &[crate::command_service::AttachmentInput],
        mode: InputMode,
        delivery_id: Option<String>,
        submit_modes: &[String],
    ) -> Result<(), HarnessError> {
        if crate::agents::busy_for(self.harness.rt(), self.agent) {
            return Err(HarnessError::Busy);
        }
        let clean = text.trim();
        if clean.is_empty() && images.is_empty() && attachments.is_empty() {
            return Err(HarnessError::EmptyMessage);
        }
        if effort.is_some() {
            self.validate_request_effort(effort)?;
        }
        crate::todo::set_require_before_execute(self.harness.rt_mut(), self.agent, true);
        let seed = if clean.is_empty() { "请查看附件并拆解任务" } else { clean };
        let prompt = Self::todo_plan_prompt(seed);
        let mut combined_modes = vec!["todo".to_owned()];
        for m in submit_modes {
            if !combined_modes.iter().any(|x| x == m) {
                combined_modes.push(m.clone());
            }
        }
        self.submit_input_with_title_seed_and_modes(
            &prompt,
            Some(seed),
            images,
            attachments,
            effort,
            mode,
            delivery_id,
            true,
            &combined_modes,
        )
    }
    pub(crate) fn model_summary(&self) -> Value {
        let rt = self.harness.rt();
        let current = rt
            .store
            .get::<Connection>(self.agent)
            .map(|c| c.spec.display_name.clone())
            .unwrap_or_default();
        let reference = rt
            .store
            .get::<Connection>(self.agent)
            .map(|c| c.spec.reference());
        serde_json::json!({
            "model": current,
            "model_reference": reference,
            "model_catalog": self.catalog_view,
        })
    }
    pub(crate) fn effort_summary(&self) -> Value {
        let view_rt = self.harness.rt();
        let preference = view_rt
            .store
            .get::<ModelPreferences>(self.agent)
            .cloned()
            .unwrap_or_default();
        let effective = view_rt
            .store
            .get::<ReasoningSetting>(self.agent)
            .and_then(|v| v.0)
            .map(|value| match value {
                ziagent_core::completion::Reasoning::Off => "off".to_owned(),
                ziagent_core::completion::Reasoning::Effort(e) => e.as_str().to_owned(),
                ziagent_core::completion::Reasoning::Budget { tokens } => format!("budget:{tokens}"),
                other => format!("{other:?}"),
            });
        let selection = view_rt
            .store
            .get::<ModelChoice>(self.agent)
            .map(|m| m.0.as_str())
            .unwrap_or("");
        let capability = self
            .model_config(selection)
            .ok()
            .flatten()
            .map(|c| serde_json::json!(c.reasoning))
            .unwrap_or(Value::Null);
        serde_json::json!({
            "effort": effective,
            "session_preference": preference.effort,
            "effort_source": preference.effective_source,
            "capability": capability,
        })
    }
    pub(crate) fn status_summary(&mut self) -> Value {
        let v = self.view();
        serde_json::json!({
            "status": {
                "session_id": v.session_id,
                "session_title": v.session_title,
                "model": v.model,
                "model_reference": v.model_reference,
                "modes": v.modes,
                "effort": v.effort,
                "effort_source": v.effort_source,
                "context_tokens": v.context_tokens,
                "context_limit": v.context_limit,
                "context_breakdown": v.context_breakdown,
                "cached_input_tokens": v.cached_input_tokens,
                "cache_creation_input_tokens": v.cache_creation_input_tokens,
                "cache_hit_percent": v.cache_hit_percent,
                "explore_phase": v.explore_phase,
                "goal": v.goal,
                "busy": v.busy,
                "run": v.run,
            }
        })
    }
    pub(crate) fn context_summary(&mut self) -> Value {
        let v = self.view();
        serde_json::json!({
            "context": {
                "context_tokens": v.context_tokens,
                "context_limit": v.context_limit,
                "context_limit_override": v.context_limit_override,
                "auto_compact": v.auto_compact,
                "summary_percent": v.compaction_summary_percent,
                "keep_percent": v.compaction_keep_percent,
                "compaction": v.compaction,
                "context_breakdown": v.context_breakdown,
                "session_tokens": v.session_tokens,
                "context_files": v.context_files,
            }
        })
    }
    pub(crate) fn explore_summary(&self) -> Value {
        let s = self.strategy();
        serde_json::json!({
            "explore": {
                "active": s.explore.is_some(),
                "phase": s.explore,
                "reframe_required": s.reframe_required,
                "problem": s.problem,
            }
        })
    }
    pub(crate) fn goal_summary(&self) -> Value {
        let s = self.strategy();
        serde_json::json!({
            "goal": s.goal,
            "previous_goals": s.previous_goals,
        })
    }
    pub fn hooks_summary(&self) -> Value {
        crate::user_hooks::hooks_status_view(self.harness.rt())
    }
    pub fn trust_hooks(&mut self) -> Result<Value, HarnessError> {
        crate::user_hooks::trust_all_project_hooks(self.harness.rt_mut())
            .map_err(HarnessError::Agent)
    }
    pub fn hooks_replay(&self) -> Result<Value, HarnessError> {
        let rep = crate::user_hooks::audit::replay_hooks_on_session(
            self.harness.workspace(),
            self.session_dir(),
        )
        .map_err(HarnessError::Agent)?;
        serde_json::to_value(rep).map_err(|e| HarnessError::Agent(e.to_string()))
    }
    pub fn harness_audit(&self) -> Value {
        let rep = crate::user_hooks::audit::audit_harness_workspace(self.harness.workspace());
        serde_json::to_value(rep).unwrap_or_default()
    }
    pub fn evolve_plan(&mut self, goal: Option<&str>) -> Result<(), HarnessError> {
        if crate::agents::busy(self.harness.rt()) {
            return Err(HarnessError::Busy);
        }
        crate::todo::set_require_before_execute(self.harness.rt_mut(), self.agent, true);
        let prompt = crate::evolution::build_evolve_plan_prompt(self.workspace_dir(), goal);
        self.submit(&prompt)
    }
    pub fn compact(&mut self, focus: &str) -> Result<(), HarnessError> {
        crate::compaction::request(self.harness.rt_mut(), self.agent, focus)
            .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn uncompact(&mut self) -> Result<(), HarnessError> {
        crate::compaction::undo(self.harness.rt_mut(), self.agent)
            .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn handover_epoch(
        &mut self,
        summary: &str,
        keep_refs: Vec<String>,
    ) -> Result<Value, HarnessError> {
        let out = crate::compaction::handover_epoch(
            self.harness.rt_mut(),
            self.agent,
            summary,
            keep_refs,
        )
        .map_err(HarnessError::Agent)?;
        self.harness.tick()?;
        Ok(out)
    }
    pub fn set_compaction(
        &mut self,
        auto_compact: Option<bool>,
        summary_percent: Option<u8>,
        keep_percent: Option<u8>,
    ) -> Result<(), HarnessError> {
        crate::compaction::set_options(
            self.harness.rt_mut(),
            self.agent,
            auto_compact,
            summary_percent,
            keep_percent,
        )
        .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn set_context_limit(&mut self, limit: Option<u64>) -> Result<(), HarnessError> {
        crate::compaction::set_context_limit(self.harness.rt_mut(), self.agent, limit)
            .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn context_tree(&self) -> Result<Value, HarnessError> {
        crate::compaction::context_tree(self.harness.rt(), self.agent)
            .map_err(HarnessError::Agent)
    }
    pub fn rewind_to(&mut self, message_id: &str) -> Result<Value, HarnessError> {
        self.rewind_impl(message_id, false, false)
    }
    pub fn rewind_before(&mut self, message_id: &str) -> Result<Value, HarnessError> {
        self.rewind_impl(message_id, true, false)
    }
    pub fn rewind_with_files(
        &mut self,
        message_id: &str,
        before: bool,
        restore_files: bool,
    ) -> Result<Value, HarnessError> {
        self.rewind_impl(message_id, before, restore_files)
    }
    fn rewind_impl(
        &mut self,
        message_id: &str,
        before: bool,
        restore_files: bool,
    ) -> Result<Value, HarnessError> {
        let target: ziagent_core::conversation::MessageId = message_id
            .trim()
            .parse()
            .map_err(|_| HarnessError::Agent(format!("无效的消息 ID：{message_id}")))?;
        let (removed, files) = crate::compaction::rewind_at_with_files(
            self.harness.rt_mut(),
            self.agent,
            target,
            before,
            restore_files,
        )
        .map_err(HarnessError::Agent)?;
        self.harness.tick()?;
        Ok(serde_json::json!({
            "rewound": {
                "target": target.to_string(),
                "removed": removed,
                "before": before,
                "restore_files": restore_files,
                "files": files,
            }
        }))
    }
    pub fn recent_tool_events(
        &self,
        limit: usize,
    ) -> Vec<ziagent_core::streaming::ToolEventEnvelope> {
        self.harness.rt().tool_events.recent(limit)
    }
    pub fn cancel(&mut self) -> Result<(), HarnessError> {
        self.cancel_with_draft().map(|_| ())
    }
    pub fn cancel_with_draft(&mut self) -> Result<Option<String>, HarnessError> {
        let mut rollback: Option<(MessageId, Vec<String>, Vec<String>)> = None;
        {
            let rt = self.harness.rt();
            if let Some(turn) = rt.turns.get(&self.agent) {
                let has_model_output = turn.first_item_ms.is_some()
                    || !turn.partial.text.is_empty()
                    || !turn.partial.reasoning.is_empty()
                    || !turn.partial.calls.is_empty()
                    || !turn.tool_slots.is_empty();
                let has_assistant_in_turn = rt.store.get::<Conversation>(self.agent).is_some_and(|conv| {
                    let start = conv.start_of(turn.start);
                    conv.entries()
                        .skip(start)
                        .any(|e| matches!(e.message, Message::Assistant(_)))
                });
                if !has_model_output && !has_assistant_in_turn {
                    let mut texts = Vec::new();
                    let mut hashes = Vec::new();
                    if let Some(conv) = rt.store.get::<Conversation>(self.agent) {
                        let start = conv.start_of(turn.start);
                        for entry in conv.entries().skip(start) {
                            if let Message::User { content } = entry.message {
                                for part in content {
                                    if let UserContent::Text(v) = part
                                        && ziagent_core::conversation::is_attachment_text(&v.text)
                                    {
                                        let bytes = serde_json::to_vec(part).unwrap_or_default();
                                        hashes.push(ziagent_core::tool::content_hash(&bytes).0);
                                    }
                                }
                                if entry.is_users_own() {
                                    let user_txt: Vec<String> = content
                                        .iter()
                                        .filter_map(|p| match p {
                                            UserContent::Text(v)
                                                if !ziagent_core::conversation::is_attachment_text(
                                                    &v.text,
                                                ) =>
                                            {
                                                let (clean, _) = super::attachments::extract_user_text_and_attachments(&v.text);
                                                (!clean.is_empty()).then_some(clean)
                                            }
                                            _ => None,
                                        })
                                        .collect();
                                    if !user_txt.is_empty() {
                                        texts.push(user_txt.join("\n"));
                                    }
                                }
                            }
                        }
                    }
                    if !texts.is_empty() {
                        rollback = Some((turn.start, texts, hashes));
                    }
                }
            }
        }
        crate::strategies::cancel(self.harness.rt_mut(), self.agent);
        crate::compaction::cancel(self.harness.rt_mut(), self.agent);
        let mut pending_texts = Vec::new();
        if let Some(inbox) = self.harness.rt_mut().store.get_mut_untracked::<AgentInbox>(self.agent) {
            for msg in inbox
                .drain_steer_and_inform()
                .into_iter()
                .chain(inbox.recall_queued())
            {
                if msg.author.kind == ziagent_core::conversation::AuthorKind::User
                    && msg.author.title.is_none()
                {
                    for part in msg.to_user_contents() {
                        if let UserContent::Text(v) = part
                            && !ziagent_core::conversation::is_attachment_text(&v.text)
                        {
                            pending_texts.push(v.text);
                        }
                    }
                }
            }
        }
        self.harness.cancel(self.agent)?;
        if let Some((turn_start, mut texts, hashes)) = rollback {
            let rt = self.harness.rt_mut();
            texts.extend(pending_texts);
            if !hashes.is_empty()
                && let Some(snap) = rt.store.get_mut::<ProjectContextSnapshot>(self.agent)
            {
                for h in &hashes {
                    snap.sent_hashes.remove(h);
                }
            }
            if let Some(conv) = rt.store.get_mut::<Conversation>(self.agent) {
                let cut = conv.start_of(turn_start);
                if cut < conv.messages().len() {
                    conv.0
                        .splice(cut.., [], ziagent_core::conversation::Author::ziagent());
                }
                let turn_asides: Vec<_> = conv
                    .turns()
                    .filter(|(_, rec)| rec.start >= turn_start)
                    .map(|(id, _)| id)
                    .collect();
                for aside_id in turn_asides {
                    conv.0.remove_aside(aside_id);
                }
            }
            rt.clear_emitted_overlays(self.agent);
            rt.notices.retain(|n| n.agent != Some(self.agent));
            cancel_pending_session_title(rt, self.agent);
            self.harness.tick()?;
            return Ok(Some(texts.join("\n")));
        }
        if !pending_texts.is_empty() {
            return Ok(Some(pending_texts.join("\n")));
        }
        Ok(None)
    }

    pub(crate) fn retry_interrupted(&mut self) -> Result<(), HarnessError> {
        let rt = self.harness.rt();
        if crate::agents::busy_for(rt, self.agent) {
            return Err(HarnessError::Busy);
        }
        if rt.store.get::<Connection>(self.agent).is_none() {
            return Err(HarnessError::NoModel);
        }
        let last_end = rt
            .store
            .get::<Conversation>(self.agent)
            .and_then(|c| c.turns().next_back().and_then(|(_, t)| t.end));
        if matches!(last_end, Some(TurnEnd::Answered { .. })) {
            return Ok(());
        }
        let restarts = rt
            .store
            .get::<ziagent_runtime::prelude::RestartCount>(self.agent)
            .map_or(0, |r| r.0);
        if self.auto_retry_count >= 2 || restarts >= 3 {
            return Err(HarnessError::Agent(
                "异常中断自动重试已达上限（2 次），请检查网络或配置后手动重试".into(),
            ));
        }
        self.auto_retry_count = self.auto_retry_count.saturating_add(1);
        let frontier = rt
            .store
            .get::<Conversation>(self.agent)
            .and_then(|c| c.entries().next_back().map(|e| e.id));
        self.resolve_request_effort(None)?;
        self.refresh_active_bot_sections();
        crate::strategies::begin_task(self.harness.rt_mut(), self.agent);
        crate::quality::refresh_all_overlays(self.harness.rt_mut(), self.agent);
        crate::personal_companion::refresh_dynamic_context(self.harness.rt_mut(), self.agent);
        let previous = self.run_id();
        let agent = self.agent;
        if ziagent_runtime::execution::owner(&self.harness.rt().store, agent).is_none() {
            ziagent_runtime::execution::begin(self.harness.rt_mut(), agent, "自动重试中断任务")?;
        }
        let msg = Incoming::new(
            "上一次任务因连接中断或异常关闭而中止，请检查当前上下文与已执行进度，继续完成刚才未完成的任务；若上一步尚未生效请重试执行。",
            DeliveryMode::Queue,
        )
        .with_author(ziagent_core::conversation::Author::ziagent());
        self.harness
            .rt_mut()
            .deliver(agent, msg)
            .map_err(HarnessError::Agent)?;
        self.harness.tick()?;
        if let Some(run_id) = self.run_id().filter(|id| Some(id) != previous.as_ref()) {
            self.run_frontier = Some((run_id, frontier));
        }
        Ok(())
    }

    pub(crate) fn recall_pending_input(&mut self, id: &str) -> Result<Value, HarnessError> {
        let recalled = self.harness.rt_mut().recall_pending_input(self.agent, id);
        let (text, attachments) = recalled.as_ref().map_or((None, Vec::new()), |m| {
            let store = self
                .harness
                .rt()
                .store
                .get_resource::<ziagent_runtime::session_log::SessionStore>();
            let temp: Vec<(UserContent, Option<&str>)> = m
                .parts
                .iter()
                .filter_map(|p| match p {
                    MessagePart::Text(t) if !t.is_empty() => {
                        Some((UserContent::text(t.clone()), None))
                    }
                    MessagePart::Text(_) => None,
                    MessagePart::Attachment(a) => {
                        Some((a.content.clone(), Some(a.label.as_str())))
                    }
                })
                .collect();
            let (clean, atts, _) = super::attachments::project_user_parts(
                temp.iter().map(|(c, lbl)| (c, *lbl)),
                store,
                &self.user_image_meta,
            );
            ((!clean.is_empty()).then_some(clean), atts)
        });
        Ok(serde_json::json!({ "recalled": recalled.is_some(), "text": text, "attachments": attachments }))
    }

    pub(crate) fn promote_pending_input(&mut self, id: &str) -> Result<Value, HarnessError> {
        let promoted = self.harness.rt_mut().promote_pending_input(self.agent, id);
        if promoted {
            let _ = self.harness.tick();
        }
        Ok(serde_json::json!({ "promoted": promoted }))
    }
    pub fn flush(&mut self) -> Result<(), HarnessError> {
        self.harness.flush()
    }

    pub fn shutdown(&mut self) -> Result<(), HarnessError> {
        crate::strategies::suspend(self.harness.rt_mut(), self.agent);
        crate::compaction::cancel(self.harness.rt_mut(), self.agent);
        self.harness.shutdown()
    }

    pub fn shutdown_for_restart(&mut self) -> Result<(), HarnessError> {
        crate::strategies::suspend(self.harness.rt_mut(), self.agent);
        crate::compaction::cancel(self.harness.rt_mut(), self.agent);
        self.harness.shutdown_for_restart()
    }

    pub fn set_run_budget(
        &mut self,
        budget: ziagent_core::execution::RunBudget,
    ) -> Result<(), HarnessError> {
        self.harness.set_run_budget(self.agent, budget)
    }

    pub fn events(
        &self,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ziagent_core::execution::EventPage, HarnessError> {
        self.harness.events(after, limit)
    }

    pub(crate) fn event_revision(&self) -> u64 {
        self.harness
            .rt()
            .store
            .resource::<ziagent_runtime::session_log::SessionLog>()
            .event_revision()
    }

    pub(crate) fn command_receipt(&self, id: &str) -> Result<Option<Value>, HarnessError> {
        let rt = self.harness.rt();
        Ok(rt
            .store
            .resource::<ziagent_runtime::session_log::SessionLog>()
            .command_receipt(&rt.store.resource::<SessionIdentity>().id, id)?)
    }

    pub(crate) fn record_command(&self, kind: &str, payload: Value) -> Result<(), HarnessError> {
        ziagent_runtime::execution::record_control_event(
            &self.harness.rt().store,
            self.agent,
            kind,
            payload,
        )
        .map_err(|e| HarnessError::Persistence(e.to_string()))
    }

    pub(crate) fn record_command_buffered(
        &self,
        kind: &str,
        payload: Value,
    ) -> Result<(), HarnessError> {
        ziagent_runtime::execution::record_control_event_buffered(
            &self.harness.rt().store,
            self.agent,
            kind,
            payload,
        )
        .map_err(|e| HarnessError::Persistence(e.to_string()))
    }

    pub(crate) fn run_id(&self) -> Option<String> {
        self.harness
            .rt()
            .store
            .get::<ziagent_runtime::execution::RunState>(self.agent)
            .map(|r| r.0.id.clone())
    }

    pub(crate) fn workspace_dir(&self) -> &Path {
        self.harness.workspace()
    }

    pub(crate) fn session_dir(&self) -> &Path {
        &self
            .harness
            .rt()
            .store
            .resource::<crate::extensions::RuntimePaths>()
            .session_dir
    }

    pub(crate) fn rename_session(&mut self, title: &str) -> Result<Value, HarnessError> {
        let trimmed = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() { return Err(HarnessError::Agent("会话名称不能为空".into())); }
        // Explicit titles are already disambiguated against the daemon's directory index.
        let unique = deduplicate_session_title(&trimmed, &[]);
        let rt = self.harness.rt_mut();
        cancel_pending_session_title(rt, self.agent);
        rt.store.insert(self.agent, SessionTitle(unique.clone()));
        ziagent_runtime::session_log::save_component::<SessionTitle>(&rt.store, self.agent);
        self.harness.tick()?;
        Ok(serde_json::json!({ "session_title": unique }))
    }

    pub(crate) fn active_model_config(&self) -> Option<&ziagent_provider::ModelConfig> {
        self.models.as_ref()
    }

    pub(crate) fn agent_views(&self) -> Vec<Value> {
        crate::agents::views(self.harness.rt())
    }

    pub(crate) fn project_memory(
        &self,
        command: crate::command_service::MemoryCommand,
    ) -> Result<Value, HarnessError> {
        crate::project_memory::manage(self.harness.rt(), self.agent, command)
    }

    pub(crate) fn bot_views(&self) -> Result<Value, HarnessError> {
        let rt = self.harness.rt();
        Ok(serde_json::json!({
            "project": crate::agents::list_bots(rt, "project").map_err(HarnessError::Agent)?,
            "global": crate::agents::list_bots(rt, "global").map_err(HarnessError::Agent)?,
        }))
    }

    pub fn artifact(
        &self,
        reference: &ziagent_core::execution::ArtifactRef,
    ) -> Result<Vec<u8>, HarnessError> {
        self.harness.artifact(reference)
    }
}

fn normalize_command_images(
    images: &[crate::command_service::ImageInput],
) -> Result<Vec<(String, ziagent_core::message::ImageMediaType, String)>, HarnessError> {
    use base64::Engine as _;
    let mut out = Vec::with_capacity(images.len());
    for image in images {
        let raw_b64 = image.base64.trim();
        let payload = raw_b64
            .strip_prefix("data:")
            .and_then(|rest| rest.split_once(";base64,").map(|(_, d)| d))
            .unwrap_or(raw_b64);
        let decoded = if payload.bytes().any(|b| b.is_ascii_whitespace()) {
            let compact: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            base64::engine::general_purpose::STANDARD
                .decode(&compact)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
        } else {
            base64::engine::general_purpose::STANDARD
                .decode(payload)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
        }
        .map_err(|_| {
            HarnessError::Execution(ziagent_core::error::ErrorReport::new(
                ziagent_core::error::ErrorKind::Request,
                format!("图片 Base64 数据无效：{}", image.label),
            ))
        })?;
        let orig_len = decoded.len();
        let (mt, normalized) = ziagent_tools::normalize_image_bytes(Some(&image.media_type), decoded)
            .map_err(|err| {
                HarnessError::Execution(ziagent_core::error::ErrorReport::new(
                    ziagent_core::error::ErrorKind::Request,
                    err,
                ))
            })?;
        let encoded = if normalized.len() == orig_len
            && !payload.bytes().any(|b| b.is_ascii_whitespace())
            && payload.ends_with('=') == (orig_len % 3 != 0)
        {
            payload.to_owned()
        } else {
            base64::engine::general_purpose::STANDARD.encode(&normalized)
        };
        let label = if image.label.to_ascii_lowercase().ends_with(".bmp")
            && mt == ziagent_core::message::ImageMediaType::PNG
        {
            format!("{}.png", &image.label[..image.label.len() - 4])
        } else {
            image.label.clone()
        };
        out.push((label, mt, encoded));
    }
    Ok(out)
}
