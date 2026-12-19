//! `LiveSession` 模型装配、参数/入口配置与打开/热重载逻辑。
use super::*;

impl LiveSession {
    pub fn configure_models(
        &mut self,
        config: ziagent_provider::ModelConfig,
    ) -> Result<(), HarnessError> {
        self.configure_models_with_views(config, None, true)
    }

    pub fn configure_models_with_views(
        &mut self,
        config: ziagent_provider::ModelConfig,
        prebuilt_views: Option<(Arc<Vec<Value>>, Arc<Vec<Value>>)>,
        run_tick: bool,
    ) -> Result<(), HarnessError> {
        let (providers_view, catalog_view) = match prebuilt_views {
            Some(views) => views,
            None => {
                let (p, c) = build_catalog_views(&config)?;
                (Arc::new(p), Arc::new(c))
            }
        };
        self.providers_view = providers_view;
        self.catalog_view = catalog_view;
        let auto_compact = true;
        let summary_percent = config.compaction_summary_percent.unwrap_or(90);
        let keep_percent = config.compaction_keep_percent.unwrap_or(5);
        let compaction_model = config.compaction_model.clone();
        let worker_model = config.worker_model.clone();
        self.models = Some(config.clone());
        let rt = self.harness.rt_mut();
        rt.store.init_resource::<crate::image_gen::ImageGenModelConfig>();
        if let Ok(mut guard) = rt
            .store
            .resource::<crate::image_gen::ImageGenModelConfig>()
            .0
            .write()
        {
            *guard = Some(config);
        }
        rt.store
            .insert_resource(crate::agents::WorkerModelAlias(worker_model));
        crate::compaction::configure_defaults(
            rt,
            self.agent,
            auto_compact,
            summary_percent,
            keep_percent,
            compaction_model,
        );
        if !rt.store.has::<ModelPreferences>(self.agent) {
            let effort = rt
                .store
                .get::<ReasoningSetting>(self.agent)
                .and_then(|s| s.0)
                .map(|v| match v {
                    ziagent_core::completion::Reasoning::Off => "none".into(),
                    ziagent_core::completion::Reasoning::Effort(v) => v.as_str().into(),
                    ziagent_core::completion::Reasoning::Budget { tokens } => {
                        format!("budget:{tokens}")
                    }
                    _ => "unset".into(),
                });
            rt.store.insert(
                self.agent,
                ModelPreferences {
                    effort,
                    effective_source: None,
                },
            );
        }
        self.resolve_request_effort(None)?;
        if run_tick {
            self.harness.tick()?;
        }
        Ok(())
    }
    pub fn sync_global_compaction_policy(
        &mut self,
        clear_limit: bool,
        clear_summary: bool,
        clear_keep: bool,
    ) {
        let default_summary = self
            .models
            .as_ref()
            .and_then(|m| m.compaction_summary_percent)
            .unwrap_or(90);
        let default_keep = self
            .models
            .as_ref()
            .and_then(|m| m.compaction_keep_percent)
            .unwrap_or(5);
        let rt = self.harness.rt_mut();
        crate::compaction::sync_global_policy(
            rt,
            self.agent,
            clear_limit,
            clear_summary,
            clear_keep,
            default_summary,
            default_keep,
        );
    }

    pub fn sync_global_effort_policy(&mut self) {
        let is_custom_bot = self
            .harness
            .rt()
            .store
            .get::<crate::agents::BotIdentity>(self.agent)
            .is_some_and(|b| {
                !(b.scope == crate::agents::DEFAULT_BOT_SCOPE
                    && b.name == crate::agents::DEFAULT_BOT_NAME)
            });
        if !is_custom_bot {
            if let Some(pref) = self
                .harness
                .rt_mut()
                .store
                .get_mut::<ModelPreferences>(self.agent)
            {
                pref.effort = None;
            }
            let _ = self.resolve_request_effort(None);
        }
    }

    pub fn reload_models(
        &mut self,
        config: ziagent_provider::ModelConfig,
    ) -> Result<(), HarnessError> {
        if config.is_unconfigured() {
            self.harness
                .rt_mut()
                .set_models(ziagent_core::catalog::Connector::new(
                    ziagent_core::catalog::Catalog::default(),
                ));
            if !crate::agents::busy(self.harness.rt()) {
                let rt = self.harness.rt_mut();
                rt.store.remove::<Connection>(self.agent);
                rt.store.remove::<ModelChoice>(self.agent);
                rt.store.remove::<ModelRefused>(self.agent);
            }
            return self.configure_models(config);
        }
        let (connector, default_ref) =
            ziagent_provider::connector(config.clone(), tokio::runtime::Handle::current())
                .map_err(|e| HarnessError::Model(e.to_string()))?;
        self.harness.rt_mut().set_models(connector);
        let is_busy = crate::agents::busy(self.harness.rt());
        let current_ref = self
            .harness
            .rt()
            .store
            .get::<ModelChoice>(self.agent)
            .map(|m| m.0.clone())
            .unwrap_or_else(|| default_ref.clone());
        let target_ref = {
            let rt = self.harness.rt();
            let cat = rt.store.resource::<Models>().0.catalog();
            if cat.resolve(&current_ref).is_ok() {
                current_ref.clone()
            } else {
                default_ref.clone()
            }
        };
        if !is_busy {
            let connection = self
                .harness
                .rt()
                .store
                .resource::<Models>()
                .connect(&target_ref)
                .map_err(HarnessError::Model)?;
            let rt = self.harness.rt_mut();
            let model_changed = rt.store.get::<Connection>(self.agent).is_some_and(|prev| {
                prev.spec.id != connection.spec.id || prev.spec.provider != connection.spec.provider
            });
            rt.store.insert(self.agent, ModelChoice(target_ref));
            rt.store.insert(self.agent, connection);
            rt.store.remove::<ModelRefused>(self.agent);
            if model_changed {
                rt.store.insert(self.agent, ContextStale::default());
            }
        } else if target_ref == current_ref {
            // 会话忙碌时同一模型仅刷新规格（上下文上限等从下一轮生效），不打断在途轮次：
            // 在途轮次已克隆旧 Connection，新规格只替换存储条目，不触碰 ModelChoice/Refused。
            if let Ok(connection) = self
                .harness
                .rt()
                .store
                .resource::<Models>()
                .connect(&target_ref)
            {
                self.harness.rt_mut().store.insert(self.agent, connection);
            }
        }
        self.configure_models(config)
    }
    pub(super) fn model_config(
        &self,
        selection: &str,
    ) -> Result<Option<ziagent_provider::ModelConfig>, HarnessError> {
        let Some(config) = &self.models else {
            return Ok(None);
        };
        config
            .resolved_models()
            .map_err(|e| HarnessError::Model(e.to_string()))?
            .remove(selection.strip_prefix("configured/").unwrap_or(selection))
            .map(Some)
            .ok_or_else(|| HarnessError::Model("模型不在当前目录中".into()))
    }
    pub(super) fn resolve_effort(
        &self,
        selection: &str,
        request: Option<&str>,
        session: Option<&str>,
    ) -> Result<ziagent_provider::params::ResolvedEffort, HarnessError> {
        let config = self
            .model_config(selection)?
            .ok_or_else(|| HarnessError::Model("此宿主没有可配置的模型目录".into()))?;
        let resolved = ziagent_provider::params::ParamResolver::resolve(
            [
                request,
                session,
                config.effort.as_deref(),
                config.global_effort.as_deref(),
            ],
            &config.reasoning,
        )
        .map_err(|e| HarnessError::Model(e.to_string()))?;
        config
            .reasoning
            .wire(config.protocol, resolved.value)
            .map_err(|e| HarnessError::Model(e.to_string()))?;
        Ok(resolved)
    }
    pub(super) fn resolve_effort_for_active_agent(
        &self,
        request: Option<&str>,
    ) -> Result<(ModelPreferences, ziagent_provider::params::ResolvedEffort), HarnessError> {
        let rt = self.harness.rt();
        let selection = rt
            .store
            .get::<ModelChoice>(self.agent)
            .ok_or(HarnessError::NoModel)?
            .0
            .clone();
        let preference = rt
            .store
            .get::<ModelPreferences>(self.agent)
            .cloned()
            .unwrap_or_default();
        let resolved = self.resolve_effort(&selection, request, preference.effort.as_deref())?;
        Ok((preference, resolved))
    }

    pub(super) fn resolve_request_effort(&mut self, request: Option<&str>) -> Result<(), HarnessError> {
        if self.models.as_ref().is_none_or(ziagent_provider::ModelConfig::is_unconfigured) {
            return Ok(());
        }
        let (preference, resolved) = self.resolve_effort_for_active_agent(request)?;
        let rt = self.harness.rt_mut();
        rt.store.insert(self.agent, ReasoningSetting(resolved.value));
        crate::strategies::refresh_effort_overlay(rt, self.agent);
        rt.store.insert(
            self.agent,
            ModelPreferences {
                effective_source: Some(resolved.source),
                ..preference
            },
        );
        Ok(())
    }
    pub fn set_model(&mut self, name: &str) -> Result<(), HarnessError> {
        // 运行中也允许切换：只换选择与连接，在途请求不受影响，新模型下一次请求生效，不打断回合。
        let rt = self.harness.rt();
        let catalog = rt.store.resource::<Models>().0.catalog();
        let key = name.trim().strip_prefix("configured/").unwrap_or(name.trim());
        let full = format!("configured/{key}");
        let resolved_id = if catalog.resolve(name).is_err() && catalog.resolve(&full).is_err() {
            self.models
                .as_ref()
                .and_then(|cfg| cfg.resolved_models().ok())
                .and_then(|map| {
                    let mut hits = map.into_iter().filter(|(_, c)| c.model == key).map(|(id, _)| id);
                    let first = hits.next()?;
                    hits.next().is_none().then_some(first)
                })
        } else {
            None
        };
        let lookup_full = resolved_id
            .as_deref()
            .map(|id| format!("configured/{id}"))
            .unwrap_or(full);
        let selection = catalog
            .resolve(name)
            .or_else(|_| catalog.resolve(&lookup_full))
            .map_err(|e| HarnessError::Model(e.to_string()))?
            .spec
            .reference();
        let preference = rt
            .store
            .get::<ModelPreferences>(self.agent)
            .cloned()
            .unwrap_or_default();
        let resolved = self.resolve_effort(&selection, None, preference.effort.as_deref())?;
        let connection = rt
            .store
            .resource::<Models>()
            .connect(&selection)
            .map_err(HarnessError::Model)?;
        let rt = self.harness.rt_mut();
        rt.store.insert(self.agent, ModelChoice(selection));
        rt.store.insert(self.agent, connection);
        rt.store.remove::<ModelRefused>(self.agent);
        rt.store.insert(self.agent, ReasoningSetting(resolved.value));
        crate::strategies::refresh_effort_overlay(rt, self.agent);
        rt.store.insert(self.agent, ContextStale::default());
        rt.store.insert(
            self.agent,
            ModelPreferences {
                effective_source: Some(resolved.source),
                ..preference
            },
        );
        self.harness.tick()
    }
    pub fn set_effort(&mut self, value: &str) -> Result<(), HarnessError> {
        // 运行中同样允许改思考强度：下一次模型请求生效，在途请求不变。
        let selection = self
            .harness
            .rt()
            .store
            .get::<ModelChoice>(self.agent)
            .ok_or(HarnessError::NoModel)?
            .0
            .clone();
        let effort =
            (!matches!(value.trim(), "inherit" | "default")).then(|| value.trim().to_owned());
        let resolved = self.resolve_effort(&selection, None, effort.as_deref())?;
        let rt = self.harness.rt_mut();
        rt.store.insert(self.agent, ReasoningSetting(resolved.value));
        crate::strategies::refresh_effort_overlay(rt, self.agent);
        rt.store.insert(
            self.agent,
            ModelPreferences {
                effort,
                effective_source: Some(resolved.source),
            },
        );
        self.harness.tick()
    }
    /// 探测前快照（快操作，留在会话内）：忙碌检查 + 选择/探测配置/展开模板三件套。
    pub(crate) fn probe_snapshot(&self) -> Result<super::ProbeSnapshot, HarnessError> {
        if crate::agents::busy(self.harness.rt()) {
            return Err(HarnessError::Busy);
        }
        let choice = self
            .harness
            .rt()
            .store
            .get::<ModelChoice>(self.agent)
            .ok_or(HarnessError::NoModel)?;
        let config = self
            .model_config(&choice.0)?
            .ok_or_else(|| HarnessError::Model("此宿主没有可探测配置".into()))?;
        let models = self
            .models
            .clone()
            .ok_or_else(|| HarnessError::Model("此宿主没有可探测配置".into()))?;
        Ok(super::ProbeSnapshot {
            choice: choice.0.clone(),
            config,
            models,
        })
    }

    /// 慢探测本体（会话外执行，不占用 Worker 循环；仅网络调用）。
    pub async fn probe_outside(
        snapshot: &super::ProbeSnapshot,
    ) -> Result<Vec<String>, HarnessError> {
        ziagent_provider::catalog::probe(&snapshot.config)
            .await
            .map_err(|e| HarnessError::Model(e.to_string()))
    }

    /// 探测回写：选择或配置模板已变则只返回 ids、不应用过期展开（迟到结果不覆盖切换后的模型）。
    pub(crate) fn apply_probe(
        &mut self,
        snapshot: &super::ProbeSnapshot,
        ids: Vec<String>,
    ) -> Result<Vec<String>, HarnessError> {
        let cur_choice = self
            .harness
            .rt()
            .store
            .get::<ModelChoice>(self.agent)
            .map(|c| c.0.clone());
        if cur_choice.as_deref() != Some(snapshot.choice.as_str()) {
            return Ok(ids);
        }
        let unchanged = match (&self.models, serde_json::to_value(&snapshot.models)) {
            (Some(cur), Ok(snap_json)) => serde_json::to_value(cur)
                .map(|v| v == snap_json)
                .unwrap_or(false),
            _ => false,
        };
        if !unchanged {
            return Ok(ids);
        }
        let mut expanded = snapshot.models.clone();
        expand_config_with_probed_ids(&mut expanded, Some(&snapshot.choice), &ids)?;
        let (connector, _) =
            ziagent_provider::connector(expanded.clone(), tokio::runtime::Handle::current())
                .map_err(|e| HarnessError::Model(e.to_string()))?;
        self.harness.rt_mut().set_models(connector);
        self.configure_models(expanded)?;
        Ok(ids)
    }

    pub async fn probe_models(&mut self) -> Result<Vec<String>, HarnessError> {
        let snapshot = self.probe_snapshot()?;
        let ids = Self::probe_outside(&snapshot).await?;
        self.apply_probe(&snapshot, ids)
    }
    pub fn set_interactive_deferred(&mut self, enabled: bool) {
        self.harness
            .rt_mut()
            .store
            .resource_mut::<crate::questions::QuestionHost>()
            .enabled = enabled;
    }

    pub fn set_interactive(&mut self, enabled: bool) -> Result<(), HarnessError> {
        self.set_interactive_deferred(enabled);
        self.harness.tick()
    }
    pub fn yield_active_tools(&mut self) -> bool {
        self.harness.rt_mut().yield_active_tools(self.agent)
    }

    pub fn set_output_style(&mut self, raw: &str) -> Result<(), HarnessError> {
        let style = crate::quality::OutputStyle::parse(raw).ok_or_else(|| {
            HarnessError::Agent(format!(
                "不支持的输出节奏：{raw}（支持 milestone / silent / explanatory）"
            ))
        })?;
        crate::quality::set_output_style(self.harness.rt_mut(), self.agent, style);
        Ok(())
    }

    pub fn set_content_style(&mut self, raw: &str) -> Result<(), HarnessError> {
        let style = crate::quality::ContentStyle::parse(raw).ok_or_else(|| {
            HarnessError::Agent(format!("不支持的输出风格：{raw}（支持 product / technical）"))
        })?;
        crate::quality::set_content_style(self.harness.rt_mut(), self.agent, style);
        Ok(())
    }

    pub fn pin_constraint(&mut self, text: &str) -> bool {
        crate::quality::pin_constraint(self.harness.rt_mut(), self.agent, text)
    }

    pub fn remove_constraint(&mut self, index: usize) -> bool {
        crate::quality::remove_constraint(self.harness.rt_mut(), self.agent, index)
    }

    pub fn set_verify_gate(&mut self, enabled: bool) {
        crate::strategies::set_verify_gate(self.harness.rt_mut(), self.agent, enabled);
    }
    pub fn set_max_output_tokens(&mut self, limit: Option<u32>) {
        let rt = self.harness.rt_mut();
        match limit.filter(|&n| n > 0) {
            Some(n) => {
                rt.store.insert(self.agent, MaxOutputTokens(Some(n)));
            }
            None => {
                rt.store.remove::<MaxOutputTokens>(self.agent);
            }
        }
    }
    /// 仅从磁盘刷新当前 Bot 的静态/动态运行时段落（`bot_persona`、`bot_skills`、`bot_memories`），
    /// 不覆盖本会话已生效的窗口/约束等会话级覆盖项（供重开会话与异常恢复调用，杜绝 `bot_memories` 被误报 `Cleared.`）。
    fn refresh_bot_runtime_sections(
        &mut self,
        bot: &crate::agents::BotSummary,
        bot_dir: &Path,
        include_persona: bool,
    ) -> Result<(), HarnessError> {
        let agent = self.agent;
        if include_persona {
            let ws = self.harness.workspace().to_path_buf();
            let has_custom = bot.role_prompt.is_some()
                || bot_dir.join("SOUL.md").is_file()
                || !bot.skills.is_empty();
            if has_custom {
                let persona = crate::agents::compose_bot_persona_prompt(&ws, bot);
                self.set_persona_prompt("ziagent.bot_persona", Some(&persona));
            }
        }
        let mut skill_excerpts: Vec<(String, String)> = Vec::new();
        let rt = self.harness.rt_mut();
        rt.store.insert(
            agent,
            crate::agents::BotIdentity {
                scope: bot.scope.clone(),
                name: bot.name.clone(),
            },
        );
        // 统一目录真相源：服务端传入的 bot_dir（创建位置）为准，回写 AgentEnvironment.bot_dir，
        // 使 bot_root/bot_evolve/统计回填都读写同一目录（此前按会话工作区派生，自定义工作区 Bot 会读到空目录并以默认配置覆盖）。
        if let Some(parent) = bot_dir.parent() {
            rt.store.resource_mut::<crate::agents::AgentEnvironment>().bot_dir = parent.to_path_buf();
        }
        if rt
            .store
            .get_resource::<crate::capabilities::Capabilities>()
            .is_some()
        {
            let (_local_caps, local_skills) = rt
                .store
                .resource_mut::<crate::capabilities::Capabilities>()
                .register_bot_dir(&bot.name, bot_dir)
                .map_err(HarnessError::Agent)?;
            let mut seen_skills: std::collections::BTreeSet<String> = local_skills
                .iter()
                .map(|(sname, _)| sname.strip_prefix("skill:").unwrap_or(sname).to_owned())
                .collect();
            skill_excerpts.extend(local_skills);
            let caps_res = rt.store.resource::<crate::capabilities::Capabilities>();
            for skill in &bot.skills {
                let short = skill.strip_prefix("skill:").unwrap_or(skill);
                if !seen_skills.contains(short)
                    && let Some(excerpt) = caps_res.read_skill_excerpt(skill)
                {
                    seen_skills.insert(short.to_owned());
                    skill_excerpts.push(excerpt);
                }
            }
        }
        let retired_ids = crate::evolution::retired_skill_ids(
            &rt.store.resource::<crate::extensions::RuntimePaths>().workspace,
        );
        let non_empty_skills: Vec<&(String, String)> = skill_excerpts
            .iter()
            .filter(|(sname, body)| {
                !body.trim().is_empty()
                    && !retired_ids.contains(&crate::evolution::normalize_skill_id(
                        sname.strip_prefix("skill:").unwrap_or(sname),
                    ))
            })
            .collect();
        if !non_empty_skills.is_empty() {
            let body = non_empty_skills
                .iter()
                .map(|(sname, body)| format!("<bot_skill name=\"{sname}\">\n{body}\n</bot_skill>"))
                .collect::<Vec<_>>()
                .join("\n");
            rt.set_prompt_section(
                PromptSection::new("ziagent.bot_skills", body)
                    .order(13)
                    .for_agent(agent),
            );
        } else {
            rt.remove_prompt_section("ziagent.bot_skills", Some(agent));
        }
        if let Some(mem_block) = crate::agents::compose_bot_dynamic_memories(bot_dir) {
            rt.set_prompt_section(
                PromptSection::new("ziagent.bot_memories", mem_block)
                    .order(17)
                    .dynamic()
                    .for_agent(agent),
            );
        } else {
            rt.remove_prompt_section("ziagent.bot_memories", Some(agent));
        }
        Ok(())
    }

    /// 按当前会话已绑定的 `BotIdentity` 幂等同步磁盘人设、私有技能与动态记忆。
    pub fn refresh_active_bot_sections(&mut self) {
        let Some(identity) = self
            .harness
            .rt()
            .store
            .get::<crate::agents::BotIdentity>(self.agent)
            .cloned()
        else {
            return;
        };
        // v19.3 修复：旧实现用 `bot_dir.parent()` 反推工作区——对 project 作用域这是
        // `<ws>/.ziagent`（bot_dir 实为 `<ws>/.ziagent/bots`），拼出的 bot 目录多一层 `.ziagent`，
        // 重开会话时读不到 Bot 人设/动态记忆（实测 bot_memories 段丢失）。
        // 正确顺序：先用会话工作区直接定位（`bot_root_for_workspace` 内部已带 `.ziagent/bots`），
        // 定位不到才用 bot_dir 父级做兼容回退（自定义工作区 Bot 的情形）。
        let env = self.harness.rt().store.resource::<crate::agents::AgentEnvironment>();
        let ws = env.workspace.clone();
        let fallback_ws = env
            .bot_dir
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| env.workspace.clone());
        if let Some((bot, bot_dir)) =
            crate::agents::try_load_bot(&ws, &identity.scope, &identity.name).or_else(|| {
                crate::agents::try_load_bot(&fallback_ws, &identity.scope, &identity.name)
            })
        {
            let _ = self.refresh_bot_runtime_sections(&bot, &bot_dir, true);
        }
    }

    /// 为持久 Bot 会话（1v1 单聊 / 群聊 / 定时 Bot）统一注入身份、私有技能目录、窗口/输出上限、风格与红线约束。
    pub fn configure_bot(
        &mut self,
        bot: &crate::agents::BotSummary,
        bot_dir: &Path,
    ) -> Result<(), HarnessError> {
        self.refresh_bot_runtime_sections(bot, bot_dir, false)?;
        if let Some(limit) = bot.context_limit {
            self.set_context_limit(Some(u64::from(limit)))?;
        }
        if bot.max_output_tokens.is_some() {
            self.set_max_output_tokens(bot.max_output_tokens);
        }
        if let Some(style) = bot.output_style.as_deref() {
            let _ = self.set_output_style(style);
        }
        for c in &bot.pinned_constraints {
            self.pin_constraint(c);
        }
        if let Some(vg) = bot.verify_gate {
            self.set_verify_gate(vg);
        }
        if bot.compaction_summary_percent.is_some() || bot.compaction_keep_percent.is_some() {
            let _ = self.set_compaction(
                None,
                bot.compaction_summary_percent,
                bot.compaction_keep_percent,
            );
        }
        Ok(())
    }
    pub fn register_evolved_skill(&mut self, id: &str, skill_md: &Path) -> Result<(), HarnessError> {
        self.harness
            .rt_mut()
            .store
            .resource_mut::<crate::capabilities::Capabilities>()
            .register_skill_dir(&format!("skill:evolved-{id}"), skill_md)
            .map_err(HarnessError::Agent)?;
        Ok(())
    }
    pub fn set_entrypoint(&mut self, profile: crate::entrypoint::EntrypointProfile) {
        let agent = self.agent;
        crate::entrypoint::install_initial_entrypoint(self.harness.rt_mut(), agent, profile);
    }
    pub fn set_active_entrypoint(&mut self, profile: crate::entrypoint::EntrypointProfile) {
        let agent = self.agent;
        crate::entrypoint::update_active_entrypoint(self.harness.rt_mut(), agent, profile);
    }
    pub fn entrypoint_profile(&self) -> crate::entrypoint::EntrypointProfile {
        crate::entrypoint::active_profile(self.harness.rt())
    }
    pub fn set_persona_prompt(&mut self, tag: &str, text: Option<&str>) {
        let agent = self.agent;
        let rt = self.harness.rt_mut();
        match text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(body) => rt.set_prompt_section(
                PromptSection::new(tag.to_owned(), body.to_owned())
                    .order(12)
                    .for_agent(agent),
            ),
            None => rt.remove_prompt_section(tag, Some(agent)),
        }
    }
    pub fn set_dynamic_prompt(&mut self, tag: &str, text: Option<&str>) {
        let agent = self.agent;
        let rt = self.harness.rt_mut();
        match text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(body) => rt.set_prompt_section(
                PromptSection::new(tag.to_owned(), body.to_owned())
                    .order(18)
                    .dynamic()
                    .for_agent(agent),
            ),
            None => rt.remove_prompt_section(tag, Some(agent)),
        }
    }
    pub fn set_tool_tier(&mut self, tier: &str) {
        if tier != "light" {
            return;
        }
        let agent = self.agent;
        let rt = self.harness.rt_mut();
        rt.store.insert(
            agent,
            ziagent_runtime::tools::ToolTierLimit(
                ["read", "search", "write", "edit", "bash", "todo", "ptc", "tool_search"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
        );
        rt.store
            .insert(agent, ziagent_runtime::tools::LoadedTools::default());
    }
    pub fn set_session_title_if_empty(&mut self, title: &str) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let has_title = self
            .harness
            .rt()
            .store
            .get::<SessionTitle>(self.agent)
            .is_some_and(|t| !t.0.trim().is_empty());
        if !has_title {
            let clipped: String = trimmed.chars().take(48).collect();
            self.harness
                .rt_mut()
                .store
                .insert(self.agent, SessionTitle(clipped));
            ziagent_runtime::session_log::save_component::<SessionTitle>(
                &self.harness.rt().store,
                self.agent,
            );
        }
    }
    pub fn set_auto_session_title(&mut self, enabled: bool) {
        self.auto_session_title = enabled;
    }
    pub fn install_group_collab(
        &mut self,
        handler: std::sync::Arc<dyn crate::group_collab::GroupCollabHandler>,
    ) {
        crate::group_collab::install_group_collab_tool(self.harness.rt_mut(), handler);
    }
    pub fn install_bot_group(
        &mut self,
        handler: std::sync::Arc<dyn crate::group_collab::BotGroupHandler>,
        deferred: bool,
    ) {
        crate::group_collab::install_bot_group_tool(self.harness.rt_mut(), handler, deferred);
    }
    pub fn install_peer_node(
        &mut self,
        handler: std::sync::Arc<dyn crate::peer_mesh_tool::PeerNodeHandler>,
    ) {
        crate::peer_mesh_tool::install_peer_node_tool(self.harness.rt_mut(), handler);
    }
    pub fn install_im_send(
        &mut self,
        handler: std::sync::Arc<dyn crate::im_tool::ImSendHandler>,
    ) {
        crate::im_tool::install_im_send_tool(self.harness.rt_mut(), handler);
    }
    pub fn install_schedules(
        &mut self,
        handler: std::sync::Arc<dyn crate::personal_companion::ScheduleToolHandler>,
        deferred: bool,
    ) {
        crate::personal_companion::install_schedule_tool(
            self.harness.rt_mut(),
            handler,
            deferred,
        );
    }
    /// 装配个人智能伴侣永续会话：
    /// - 锁定内置 300K 无感压缩（78% 触发、保留 25%），完全与用户全局/手动设置隔离；
    /// - 注入方案 A（贴心损友/毒舌搭子）静态人设前缀与动态尾部上下文刷新钩子；
    /// - 完整保留 `bash`/`read`/`write`/`edit`/`search`/`tool_search` 底座，并安装 6 个专属管家工具。
    pub fn configure_personal_companion(
        &mut self,
        handler: std::sync::Arc<dyn crate::personal_companion::PersonalCompanionHandler>,
        persona_override: Option<&str>,
    ) {
        let agent = self.agent;
        let persona = persona_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::personal_companion::PERSONAL_COMPANION_STATIC_PROMPT);
        {
            let rt = self.harness.rt_mut();
            rt.store
                .insert(agent, crate::personal_companion::PersonalCompanionSession);
            crate::compaction::lock_personal_policy(
                rt,
                agent,
                crate::compaction::PERSONAL_COMPANION_CONTEXT_LIMIT,
                crate::compaction::PERSONAL_COMPANION_SUMMARY_PERCENT,
                crate::compaction::PERSONAL_COMPANION_KEEP_PERCENT,
            );
            rt.set_prompt_section(
                PromptSection::new(
                    crate::personal_companion::PERSONAL_PERSONA_SECTION_TAG,
                    persona.to_owned(),
                )
                .order(12)
                .for_agent(agent),
            );
            crate::personal_companion::install_personal_companion_tools(rt, handler);
            crate::personal_companion::refresh_dynamic_context(rt, agent);
        }
        self.set_auto_session_title(false);
        self.set_session_title_if_empty("个人智能");
        self.set_verify_gate(false);
    }
    pub fn answer_question(
        &mut self,
        batch: &str,
        question: &str,
        text: &str,
    ) -> Result<(), HarnessError> {
        self.answer_question_with_mode(batch, question, text, false)
    }
    pub fn answer_question_with_mode(
        &mut self,
        batch: &str,
        question: &str,
        text: &str,
        custom: bool,
    ) -> Result<(), HarnessError> {
        crate::questions::respond_with_mode(
            self.harness.rt_mut(),
            batch,
            question,
            text,
            custom,
        )
        .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn refresh_context(&mut self) -> Result<(), HarnessError> {
        if crate::agents::busy(self.harness.rt()) {
            return Err(HarnessError::Agent(
                "请在当前任务结束后刷新项目上下文".into(),
            ));
        }
        let prev_hashes = self
            .harness
            .rt()
            .store
            .get::<ProjectContextSnapshot>(self.agent)
            .map(|s| s.sent_hashes.clone())
            .unwrap_or_default();
        let mut snapshot = ProjectContextSnapshot::collect(self.harness.workspace())?;
        snapshot.sent_hashes = prev_hashes;
        self.context_files = snapshot.files.clone();
        self.context = snapshot.attachments.clone();
        self.harness.rt_mut().store.insert(self.agent, snapshot);
        self.harness.tick()
    }
    pub fn skip_question(&mut self, batch: &str, reason: &str) -> Result<(), HarnessError> {
        crate::questions::skip(self.harness.rt_mut(), batch, reason)
            .map_err(HarnessError::Agent)?;
        self.harness.tick()
    }
    pub fn open(
        config: HarnessConfig,
        connector: Connector,
        model: &str,
    ) -> Result<Self, HarnessError> {
        Self::from_harness(
            crate::HarnessBuilder::new(config, connector)?
                .default_extensions()?
                .open_deferred()?,
            model,
        )
    }

    pub(crate) fn from_harness(mut harness: Harness, model: &str) -> Result<Self, HarnessError> {
        let agent = harness
            .agents()
            .first()
            .ok_or_else(|| HarnessError::Agent("没有根 Agent".into()))?
            .0;
        let prompt = system_prompt(harness.workspace());
        let snapshot = match harness.rt().store.get::<ProjectContextSnapshot>(agent) {
            Some(snapshot) => snapshot.clone(),
            None => ProjectContextSnapshot::collect(harness.workspace())?,
        };
        let context_files = snapshot.files.clone();
        let context = snapshot.attachments.clone();
        harness.rt_mut().store.insert(agent, snapshot);
        let existing_choice = harness
            .rt()
            .store
            .get::<Connection>(agent)
            .and_then(|_| harness.rt().store.get::<ModelChoice>(agent))
            .map(|m| m.0.clone());
        let selected_model = existing_choice.unwrap_or_else(|| model.into());
        harness
            .rt_mut()
            .store
            .insert(agent, SystemPrompt(prompt));
        if !selected_model.trim().is_empty() && harness.rt().store.get::<Connection>(agent).is_none()
        {
            let connection = harness
                .rt()
                .store
                .resource::<Models>()
                .connect(&selected_model)
                .map_err(HarnessError::Model)?;
            harness
                .rt_mut()
                .store
                .insert(agent, ModelChoice(selected_model.clone()));
            harness.rt_mut().store.insert(agent, connection);
            harness.rt_mut().store.remove::<ModelRefused>(agent);
        }
        harness.tick()?;
        if !selected_model.trim().is_empty() && harness.rt().store.get::<Connection>(agent).is_none()
        {
            let why = harness
                .rt()
                .store
                .get::<ModelRefused>(agent)
                .map(|v| v.0.clone())
                .unwrap_or_else(|| "连接未建立".into());
            return Err(HarnessError::Model(why));
        }
        let mut this = Self {
            harness,
            agent,
            context_files,
            context,
            models: None,
            catalog_view: Arc::new(Vec::new()),
            providers_view: Arc::new(Vec::new()),
            history: None,
            run_frontier: None,
            auto_session_title: false,
            context_cache: crate::compaction::ContextViewCache::default(),
            user_image_meta: HashMap::new(),
            pending_attachment_cache: HashMap::new(),
            auto_retry_count: 0,
        };
        // 普通会话默认视为全局通用 Bot（global:default）：新会话完整配置，重开会话也须刷新其 SOUL/技能/动态记忆，
        // 避免 `Runtime::prompt_sections` 内存重建后丢失 `ziagent.bot_memories` 而触发伪 `Cleared.`。
        let has_bot_identity = this
            .harness
            .rt()
            .store
            .get::<crate::agents::BotIdentity>(agent)
            .is_some();
        if !has_bot_identity {
            let ws = this.harness.workspace().to_path_buf();
            if let Some((default_bot, bot_dir)) = crate::agents::try_load_default_bot(&ws) {
                let has_custom = default_bot.role_prompt.is_some()
                    || bot_dir.join("SOUL.md").is_file()
                    || !default_bot.skills.is_empty();
                if has_custom {
                    let persona = crate::agents::compose_bot_persona_prompt(&ws, &default_bot);
                    this.set_persona_prompt("ziagent.bot_persona", Some(&persona));
                }
                let _ = this.configure_bot(&default_bot, &bot_dir);
            } else {
                this.harness.rt_mut().store.insert(
                    agent,
                    crate::agents::BotIdentity {
                        scope: crate::agents::DEFAULT_BOT_SCOPE.into(),
                        name: crate::agents::DEFAULT_BOT_NAME.into(),
                    },
                );
            }
        } else {
            this.refresh_active_bot_sections();
        }
        let needs_backfill = this.harness.rt().store.get::<SessionUsageTotals>(agent).is_none_or(|u| !u.backfilled);
        if needs_backfill {
            let sdir = this.harness.rt().store.resource::<crate::extensions::RuntimePaths>().session_dir.clone();
            let hist_total = ziagent_harness_ext::session_meta::scan_session_total_tokens(&sdir);
            let existing_total = this.harness.rt().store.get::<SessionUsageTotals>(agent).map_or(0, |u| u.total_tokens);
            this.harness.rt_mut().store.insert(agent, SessionUsageTotals { total_tokens: existing_total.max(hist_total), backfilled: true });
        }
        // 恢复长会话时立即将更早回合的大工具结果/图片/大工具参数换出到会话 blobs/，避免打开多会话瞬间常驻数百 MB 堆内存。
        this.harness.rt_mut().offload_cold_payloads(agent, 1);
        Ok(this)
    }

    pub fn shrink_idle_caches(&mut self) {
        let rt = self.harness.rt_mut();
        rt.offload_cold_payloads(self.agent, 1);
        ziagent_runtime::cold_offload::prune_stale_for_agent(&mut rt.store, self.agent);
        if rt.notices.len() > 64 {
            let excess = rt.notices.len() - 64;
            rt.notices.drain(..excess);
        }
        let store = &rt.store;
        if let Some(seen) = store.get_resource::<crate::extensions::SharedSeen>() {
            seen.0.shrink_texts();
        }
        if let Some(svc) = store.get_resource::<crate::extensions::TerminalService>() {
            svc.0.shrink_idle();
        }
        self.pending_attachment_cache.clear();
        self.pending_attachment_cache.shrink_to_fit();
        self.user_image_meta.clear();
        self.user_image_meta.shrink_to_fit();
        self.context_cache.clear();
        self.history = None;
    }

}
