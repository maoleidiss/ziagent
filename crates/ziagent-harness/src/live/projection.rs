//! `SessionView` 状态快照投影与历史对话增量投影引擎。
use super::*;

impl LiveSession {
    /// 当前待发队列中各输入的请求编号（`command:<id>` 交付编号剥前缀），供排队来源在消费点生效。
    pub(crate) fn pending_request_ids(&self) -> Vec<String> {
        let Some(inbox) = self.harness.rt().store.get::<AgentInbox>(self.agent) else {
            return Vec::new();
        };
        inbox
            .pending_incoming()
            .filter_map(|msg| {
                msg.delivery_id
                    .as_deref()
                    .map(|d| d.strip_prefix("command:").unwrap_or(d).to_owned())
            })
            .collect()
    }

    /// 按待发输入编号查其请求编号（提升/抽回排队输入时定位随附来源）。
    pub(crate) fn pending_request_id_for(&self, pending_id: &str) -> Option<String> {
        let inbox = self.harness.rt().store.get::<AgentInbox>(self.agent)?;
        inbox.pending_incoming().find_map(|msg| {
            if msg.pending_id() == Some(pending_id) {
                msg.delivery_id
                    .as_deref()
                    .map(|d| d.strip_prefix("command:").unwrap_or(d).to_owned())
            } else {
                None
            }
        })
    }

    pub fn view(&mut self) -> SessionView {
        let rt = self.harness.rt();
        let mut view = SessionView::default();
        view.session_id = rt.store.resource::<SessionIdentity>().id.clone();
        let extensions = rt.store.resource::<crate::extensions::RuntimeExtensions>();
        view.entrypoint = crate::entrypoint::active_profile(rt);
        view.preview_directive = crate::desktop_preview::latest(rt);
        view.preview_directives = crate::desktop_preview::directives(rt);
        view.background_work = extensions.background_work(rt);
        view.registry_revision = rt.tools.revision;
        if let Some(svc) = rt
            .store
            .get_resource::<crate::extensions::TerminalService>()
        {
            view.jobs = svc.0.views();
        }
        view.agents = crate::agents::views(rt);
        if let Some(board) = rt.store.get::<crate::agents::TaskBoard>(self.agent) {
            view.tasks = board.0.values().cloned().collect();
        }
        if let Some(shared_board) = rt.store.get::<crate::agent_comms::SharedBoard>(self.agent) {
            view.board = shared_board
                .posts
                .values()
                .rev()
                .take(32)
                .cloned()
                .collect();
            view.board.reverse();
        }
        if let Some(caps) = rt.store.get_resource::<crate::capabilities::Capabilities>() {
            view.capabilities = caps.views(rt.store.get::<crate::capabilities::LoadedCapabilities>(self.agent));
        }
        view.scripts = crate::scripts::progress_views(rt, self.agent);
        view.pending_question = crate::questions::pending(rt);
        let session_store = rt
            .store
            .get_resource::<ziagent_runtime::session_log::SessionStore>();
        if let Some(inbox) = rt.store.get::<AgentInbox>(self.agent) {
            let mut active_pending_ids = std::collections::HashSet::new();
            for msg in inbox.pending_incoming() {
                let id = msg.pending_id().unwrap_or_default().to_owned();
                let fp = (msg.created_ms ^ ((msg.parts.len() as u64) << 40)).wrapping_add(1);
                let (text, attachments, image_count) = if let Some((cached_fp, c_text, c_atts, c_imgs)) =
                    self.pending_attachment_cache.get(&id)
                    && *cached_fp == fp
                {
                    (c_text.clone(), c_atts.clone(), *c_imgs)
                } else {
                    let temp_contents: Vec<(UserContent, Option<&str>)> = msg
                        .parts
                        .iter()
                        .filter_map(|p| match p {
                            MessagePart::Text(t) if !t.is_empty() => Some((UserContent::text(t.clone()), None)),
                            MessagePart::Text(_) => None,
                            MessagePart::Attachment(a) => Some((a.content.clone(), Some(a.label.as_str()))),
                        })
                        .collect();
                    let projected = super::attachments::project_user_parts(
                        temp_contents.iter().map(|(c, lbl)| (c, *lbl)),
                        session_store,
                        &self.user_image_meta,
                    );
                    if !id.is_empty() {
                        self.pending_attachment_cache.insert(
                            id.clone(),
                            (fp, projected.0.clone(), projected.1.clone(), projected.2),
                        );
                    }
                    projected
                };
                if !id.is_empty() {
                    active_pending_ids.insert(id.clone());
                }
                let trimmed = text.trim_start();
                let is_human = msg.author.kind == ziagent_core::conversation::AuthorKind::User
                    && msg.author.title.is_none()
                    && !trimmed.starts_with("<agent_msg ")
                    && !trimmed.starts_with("<peer_msg ")
                    && !trimmed.starts_with("<bash_job_done>")
                    && !trimmed.starts_with("子任务 Handoff：");
                if !is_human {
                    continue;
                }
                let request_id = msg
                    .delivery_id
                    .as_deref()
                    .map(|d| d.strip_prefix("command:").unwrap_or(d).to_owned());
                view.pending_inputs.push(PendingInputView {
                    id,
                    request_id,
                    mode: match msg.mode {
                        DeliveryMode::Queue => InputMode::Queue,
                        DeliveryMode::Steer | DeliveryMode::Inform => InputMode::Steer,
                    },
                    text,
                    image_count,
                    attachments,
                    modes: msg.author.modes.iter().filter(|m| !m.eq_ignore_ascii_case("swarm")).cloned().collect(),
                    created_ms: msg.created_ms,
                });
            }
            self.pending_attachment_cache
                .retain(|k, _| active_pending_ids.contains(k));
        } else {
            self.pending_attachment_cache.clear();
        }
        view.todo = rt
            .store
            .get::<crate::todo::TodoList>(self.agent)
            .filter(|t| !t.is_empty() || t.require_before_execute)
            .cloned();
        view.shell_env = Some(ziagent_tools::shell::shell_environment());
        view.base_prompt_version = crate::prompts::BASE_PROMPT_VERSION.to_owned();
        let override_limit = crate::compaction::context_limit_override(rt, self.agent);
        view.context_limit_override = override_limit;
        let opts = crate::compaction::effective_options(rt, self.agent);
        view.auto_compact = opts.auto_compact;
        view.compaction_summary_percent = opts.summary_percent;
        view.compaction_keep_percent = opts.keep_percent;
        if let Some(connection) = rt.store.get::<Connection>(self.agent) {
            view.model = connection.spec.display_name.clone();
            view.model_reference = Some(connection.spec.reference());
            view.context_limit =
                override_limit.or_else(|| connection.spec.input_limit().map(u64::from));
            view.tokens_per_second = rt
                .store
                .get::<GenerationRate>(self.agent)
                .filter(|r| r.model == connection.spec.id)
                .map(|r| r.rate);
        } else {
            view.context_limit = override_limit.or_else(|| {
                let selection = rt
                    .store
                    .get::<ModelChoice>(self.agent)
                    .map(|c| c.0.clone())
                    .unwrap_or_else(|| {
                        self.models
                            .as_ref()
                            .map(|m| m.model.clone())
                            .unwrap_or_default()
                    });
                self.model_config(&selection)
                    .ok()
                    .flatten()
                    .and_then(|c| c.context_window)
                    .map(u64::from)
                    .or_else(|| {
                        self.models
                            .as_ref()
                            .and_then(|m| m.context_window)
                            .map(u64::from)
                    })
            });
        }
        if let Some(strategy) = rt.store.get::<crate::strategies::StrategyState>(self.agent) {
            use crate::strategies::GoalStatus;
            view.explore_phase = strategy.explore.clone();
            // 「代理」不进入用户可见模式列表：它只由计划、ultra 动态说明与模型意图隐形触发，
            // 功能照常生效，但输入/发送区不呈现代理开关标记（内部 swarm 字段不受影响）。
            view.modes = [
                (strategy.plan, "Plan"),
                (strategy.explore.is_some(), "Explore"),
                (
                    strategy.goal.as_ref().is_some_and(|g| {
                        matches!(
                            g.status,
                            GoalStatus::Active | GoalStatus::Waiting | GoalStatus::Evaluating
                        )
                    }),
                    "Goal",
                ),
            ]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, mode)| mode.into())
            .collect();
            if let Some(g) = &strategy.goal {
                view.goal = Some(GoalView {
                    id: g.id.clone(),
                    condition: g.condition.clone(),
                    status: g.status.clone(),
                    criteria: g.criteria.clone(),
                    reason: g.reason.clone(),
                    continuations: g.continuations,
                    max_continuations: g.max_continuations,
                });
            }
            if let Some(ps) = rt.store.get::<crate::plan::PlanSession>(self.agent) {
                let artifact = ps.artifact.as_ref();
                view.plan = Some(crate::live::PlanView {
                    active: strategy.plan,
                    sticky: strategy.plan && !strategy.plan_one_shot,
                    phase: ps.phase.as_str().to_owned(),
                    revision: artifact.map(|a| a.revision),
                    plan_hash: artifact.map(|a| a.plan_hash.clone()),
                    goal: artifact.map(|a| a.goal.clone()),
                    steps: artifact.map(|a| a.steps.len()).unwrap_or(0),
                    candidates: artifact.map(|a| a.candidates.len()).unwrap_or(0),
                    open_assumptions: artifact.map(|a| a.open_assumptions()).unwrap_or(0),
                });
            }
        }
        view.model_catalog = self.catalog_view.clone();
        view.configured_providers = self.providers_view.clone();
        view.effort_source = rt
            .store
            .get::<ModelPreferences>(self.agent)
            .and_then(|p| p.effective_source.clone());
        view.context_files = self.context_files.clone();
        view.agent_id = rt
            .store
            .get::<AgentId>(self.agent)
            .map(|id| id.0.clone())
            .unwrap_or_default();
        view.busy = crate::agents::busy_for(rt, self.agent);
        view.run = rt
            .store
            .get::<ziagent_runtime::execution::RunState>(self.agent)
            .map(|run| run.0.clone());
        if let Some(run) = view.run.as_ref().filter(|run| {
            run.runtime_id
                == rt
                    .store
                    .resource::<ziagent_runtime::effects::RuntimeInstance>()
                    .0
        }) {
            view.task_title = run.title.clone();
            view.task_elapsed_secs = run
                .ended_ms
                .unwrap_or_else(ziagent_core::now_ms)
                .saturating_sub(run.started_ms)
                / 1000;
            view.task_tokens = run.tokens;
            view.task_tokens_incomplete = run.usage_incomplete;
        }
        view.compaction = crate::compaction::projected_state(rt, self.agent);
        view.session_tokens = rt
            .store
            .get::<SessionUsageTotals>(self.agent)
            .map_or(0, |u| u.total_tokens);
        view.usage = rt
            .store
            .get::<LastUsage>(self.agent)
            .and_then(|value| value.usage().copied());
        if let Some(usage) = view.usage {
            view.cached_input_tokens = usage.cached_input_tokens;
            view.cache_creation_input_tokens = usage.cache_creation_input_tokens;
            view.cache_hit_percent = usage
                .cached_input_tokens
                .zip(usage.input_tokens)
                .filter(|(_, total)| *total > 0)
                .map(|(cached, total)| 100.0 * cached as f64 / total as f64);
        }
        view.effort = rt
            .store
            .get::<ReasoningSetting>(self.agent)
            .and_then(|value| value.0)
            .map(|value| match value {
                ziagent_core::completion::Reasoning::Off => "关闭推理".to_owned(),
                ziagent_core::completion::Reasoning::Effort(effort) => effort.as_str().to_owned(),
                ziagent_core::completion::Reasoning::Budget { tokens } => format!("预算 {tokens}"),
                other => format!("{other:?}"),
            });
        if let Some(conversation) = rt.store.get::<Conversation>(self.agent) {
            let live_reported = rt
                .turns
                .get(&self.agent)
                .and_then(|t| t.reported_usage)
                .and_then(|u| u.context_tokens());
            if let Some(reported) = live_reported {
                view.context_tokens = Some(reported);
            } else if !rt.store.has::<ContextStale>(self.agent)
                && let Some(anchor) = rt
                    .store
                    .get::<LastUsage>(self.agent)
                    .and_then(|last| last.0.as_ref())
            {
                if let Some(at) = conversation.index_of(anchor.through)
                    && let Some(base) = anchor.usage.context_tokens()
                {
                    let after = conversation
                        .messages()
                        .get(at.saturating_add(1)..)
                        .unwrap_or_default();
                    let delta = ziagent_memory::estimate_tokens(after);
                    view.context_tokens = Some(base.saturating_add(delta));
                }
            } else if let Some(stale) = rt.store.get::<ContextStale>(self.agent) {
                if let Some(est) = stale.estimate {
                    view.context_tokens = Some(est.tokens);
                } else if !conversation.messages().is_empty() {
                    let overhead = crate::compaction::cached_idle_overhead(
                        rt,
                        self.agent,
                        &mut self.context_cache,
                    ) as u64;
                    let msg_tokens = crate::compaction::cached_estimate_messages(
                        conversation,
                        &mut self.context_cache,
                    );
                    view.context_tokens = Some(msg_tokens.saturating_add(overhead));
                }
            }
            view.context_breakdown = crate::compaction::cached_context_breakdown(
                rt,
                self.agent,
                conversation.revision(),
                view.context_tokens,
                &mut self.context_cache,
            );
            view.turn_index = conversation.turns().next_back().map(|(_, turn)| turn.index);
            let ui_cache = rt
                .store
                .get::<crate::compaction::CompactionUiCache>(self.agent)
                .map(|c| &c.0);
            sync_history_projection(
                &mut self.history,
                conversation,
                Some((&rt.store, self.agent)),
                session_store,
                &view.agent_id,
                ui_cache,
                &self.user_image_meta,
            );
            let history = self.history.as_ref().unwrap();
            view.items = history.items.clone();
            view.total_items = history.items.len();
            view.items_offset = 0;
            view.item_revs = Some(history.item_revs.clone());
            view.model_responses = history.model_responses;
            view.last_request_ms = history.last_user_request_ms;
            if let Some(explicit) = rt
                .store
                .get::<SessionTitle>(self.agent)
                .map(|t| t.0.trim())
                .filter(|t| !t.is_empty())
            {
                view.session_title = explicit.to_owned();
            } else if !history.title.is_empty() {
                view.session_title.clone_from(&history.title);
            } else if let Some(first_user) = history.items.iter().find_map(|item| match item {
                DisplayItem::User { text, attachments, .. } => {
                    let line = text
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .or_else(|| attachments.first().and_then(|a| a.title.as_deref()))?;
                    let mut clipped: String = line.chars().take(26).collect();
                    if line.chars().count() > 26 {
                        clipped.push('…');
                    }
                    Some(clipped)
                }
                _ => None,
            }) {
                view.session_title = first_user;
            }
            if let Some(run) = view.run.as_ref() {
                view.run_item_start =
                    match self.run_frontier.as_ref().filter(|(id, _)| id == &run.id) {
                        Some((_, None)) => 0,
                        Some((_, Some(frontier)))
                            if let Some(index) = conversation.index_of(*frontier) =>
                        {
                            history.entries.partition_point(|(at, _)| *at <= index)
                        }
                        _ => history
                            .entries
                            .iter()
                            .position(|(_, made)| *made >= run.started_ms)
                            .unwrap_or(history.items.len()),
                    };
            }
            if !view.busy {
                let restart_count = rt
                    .store
                    .get::<ziagent_runtime::prelude::RestartCount>(self.agent)
                    .map_or(0, |r| r.0);
                let integrity = rt
                    .store
                    .get::<ziagent_runtime::prelude::LastCompletionIntegrity>(self.agent)
                    .map(|v| v.0.clone());
                view.integrity = integrity.clone();
                view.outcome = conversation
                    .turns()
                    .next_back()
                    .and_then(|(_, turn)| turn.end)
                    .map(|end| match end {
                        TurnEnd::Answered { .. } if integrity.is_some() => {
                            "已中断（部分回复已保留）".to_owned()
                        }
                        TurnEnd::Answered { .. } => "已完成".to_owned(),
                        TurnEnd::Failed { why } => format!("执行失败：{why}"),
                        TurnEnd::Stopped {
                            by: Some(ziagent_core::conversation::StopCause::Restarted),
                            ..
                        } if restart_count >= 3 || self.auto_retry_count >= 2 => {
                            "执行失败：异常中断自动重试已达上限（2 次），请检查网络或配置后重试".to_owned()
                        }
                        TurnEnd::Stopped {
                            by: Some(ziagent_core::conversation::StopCause::Restarted),
                            ..
                        } => "已中断".to_owned(),
                        _ => "已停止".to_owned(),
                    });
            }
        }
        let public_summary = rt.store.get::<Connection>(self.agent).is_some_and(|connection| {
            let reference = connection.spec.reference();
            self.catalog_view.iter().any(|entry| {
                entry["reference"].as_str() == Some(reference.as_str())
                    && matches!(
                        entry["protocol"].as_str(),
                        Some("gemini" | "openai_responses" | "anthropic" | "openai_chat")
                    )
            })
        });
        if let Some(turn) = rt.turns.get(&self.agent) {
            let partial = &turn.partial;
            view.partial_text.push_str(&partial.text);
            if public_summary && !partial.reasoning.is_empty() {
                view.partial_reasoning_summary = clip_chars_prefix(&partial.reasoning, 6000);
            }
            if let (Some(started), Some(first)) = (turn.model_started_ms, turn.first_item_ms) {
                view.ttft_ms = Some(first.saturating_sub(started));
            }
            // 流式生成中实时估算 tok/s（达到 350ms 后启动，轮次结算后仍切回 Provider 真实 output_tokens）。
            if let Some(timing) = turn.stream_timing
                && let Ok(elapsed) = timing.last.duration_since(timing.first)
                && elapsed.as_millis() >= 350
            {
                let streamed_chars = partial.text.len() + partial.reasoning.len();
                if streamed_chars >= 16 {
                    let counter = ziagent_memory::HeuristicTokenCounter::default();
                    let est_tokens = counter
                        .str_to_tokens(&partial.text)
                        .saturating_add(counter.str_to_tokens(&partial.reasoning));
                    if est_tokens > 0 {
                        let live_rate = est_tokens as f64 / elapsed.as_secs_f64();
                        view.tokens_per_second = Some((live_rate * 10.0).round() / 10.0);
                    }
                }
            }
            let live_batch = Some((view.model_responses + 1) as u32);
            for partial_call in &partial.calls {
                let call = partial_call.shown();
                let item =
                    DisplayItem::pending_tool_in_batch(call.id.wire().to_string(), &call, live_batch);
                if turn.tool_slots.is_empty() && turn.is_pre_dispatched(&call.id) {
                    view.active_tools.push(item);
                } else if partial_call.streaming.is_some() || turn.tool_slots.is_empty() {
                    view.planning_tools.push(item);
                }
            }
            for slot in &turn.tool_slots {
                if slot.settled {
                    continue;
                }
                let call = &slot.call;
                let id = call.id.wire().to_string();
                if self
                    .history
                    .as_ref()
                    .is_none_or(|history| !history.calls.contains_key(&id))
                {
                    let mut item = DisplayItem::pending_tool_in_batch(id, call, live_batch);
                    attach_running_bash_tail(&mut item, &view.jobs);
                    view.active_tools.push(item);
                }
            }
        }
        // 为运行中且已落入 items 的 bash 工具补充 2-3 行实时尾流微预览
        if !view.jobs.is_empty() && view.busy {
            for item in &mut view.active_tools {
                attach_running_bash_tail(item, &view.jobs);
            }
        }
        view.output_style = crate::quality::output_style(rt, self.agent);
        view.content_style = crate::quality::content_style(rt, self.agent);
        view.pinned_constraints = crate::quality::pinned_constraints(rt, self.agent);
        view.quality =
            crate::quality::project_quality_view(rt, self.agent, &view.items, view.run_item_start);
        let waiting_for_network = rt
            .turns
            .get(&self.agent)
            .and_then(|t| t.waiting_for_network.as_deref());
        view.activity = crate::activity::project(&view, waiting_for_network);
        if let Some(run) = view.run.as_ref() {
            view.last_request_ms = view.last_request_ms.max(run.started_ms);
        }
        for pending in &view.pending_inputs {
            view.last_request_ms = view.last_request_ms.max(pending.created_ms);
        }
        view
    }
}


pub(super) fn attach_running_bash_tail(item: &mut DisplayItem, jobs: &[ziagent_tools::JobView]) {
    let DisplayItem::Tool {
        name,
        result: None,
        live_tail,
        ..
    } = item
    else {
        return;
    };
    if name != "bash" || live_tail.is_some() {
        return;
    }
    if let Some(job) = jobs.iter().rev().find(|j| {
        matches!(j.status.as_str(), "running" | "waiting_input") && !j.tail.trim().is_empty()
    }) {
        let lines: Vec<&str> = job
            .tail
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        let start = lines.len().saturating_sub(3);
        let snippet = lines[start..].join("\n");
        if !snippet.is_empty() {
            *live_tail = Some(snippet.chars().take(280).collect());
        }
    }
}

/// 供子代理实时视图复用的轻量尾部 DisplayItem 投影（只投影尾部至多 `max_items` 项，不缓存整史）。
pub(crate) fn project_tail_items(conversation: &Conversation, max_items: usize) -> Vec<DisplayItem> {
    let mut slot = None;
    sync_history_projection(&mut slot, conversation, None, None, "", None, &HashMap::new());
    let Some(proj) = slot else {
        return Vec::new();
    };
    let len = proj.items.len();
    let skip = len.saturating_sub(max_items);
    proj.items[skip..].to_vec()
}

/// 跳过子代理与运行时元数据；兼容日志名不同于会话 ID 的旧目录。
pub fn history_log(dir: &Path) -> Option<std::path::PathBuf> {
    use std::io::{BufRead, BufReader};
    let mut files = std::fs::read_dir(dir.join("logs")).ok()?.flatten().map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl") && p.file_stem().is_some_and(|s| s != "session"))
        .collect::<Vec<_>>();
    files.sort();
    files.into_iter().find(|path| {
        let Ok(file) = std::fs::File::open(path) else { return false };
        let mut line = String::new();
        BufReader::new(file).read_line(&mut line).is_ok() && serde_json::from_str::<Value>(&line)
            .is_ok_and(|h| h["type"] == "header" && h["parent"].is_null())
    })
}

/// 仅重放主对话，复用压缩展开与公开展示规则；不打开 Worker，不写日志或产物。
pub fn history_items(path: &Path) -> Result<Arc<Vec<DisplayItem>>, String> {
    let dir = path.parent().and_then(Path::parent).ok_or("invalid log")?;
    let name = path.file_stem().and_then(|s| s.to_str()).ok_or("invalid log name")?;
    let store = ziagent_memory::DirStore::open(dir).map_err(|e| e.to_string())?;
    let conv = ziagent_memory::load(&store, name).map_err(|e| e.to_string())?;
    let mut slot = None;
    project_history(&mut slot, &Conversation(conv), None, None, name, None, &HashMap::new(), true, Some(&store));
    slot.map(|p| p.items).ok_or_else(|| "missing history".into())
}

fn count_structural_asides(conversation: &Conversation) -> usize {
    conversation
        .asides()
        .filter(|(_, a)| {
            matches!(
                a.kind.as_str(),
                "ziagent.compaction"
                    | "ziagent.rewind"
                    | "ziagent.fold"
                    | "ziagent.handover"
                    | "compaction"
            )
        })
        .count()
}

/// 当对话仅在尾部追加新条目时 O(1) 增量推进缓存；发生压缩/回溯/编辑时自动全量重建。
/// 普通工具起止/回执 aside 不影响消息列表，不再击穿增量缓存。
pub(super) fn sync_history_projection(
    slot: &mut Option<HistoryProjection>,
    conversation: &Conversation,
    cold_rt: Option<(&ziagent_runtime::prelude::EntityStore, Entity)>,
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    agent_id: &str,
    compaction_cache: Option<&std::collections::BTreeMap<MessageId, Vec<ziagent_core::conversation::Entry>>>,
    image_meta: &HashMap<String, (String, Option<String>)>,
) {
    project_history(slot, conversation, cold_rt, store, agent_id, compaction_cache, image_meta, false, store.map(|s| s.0.as_ref()));
}

#[allow(clippy::too_many_arguments)]
fn project_history(
    slot: &mut Option<HistoryProjection>,
    conversation: &Conversation,
    cold_rt: Option<(&ziagent_runtime::prelude::EntityStore, Entity)>,
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    agent_id: &str,
    compaction_cache: Option<&std::collections::BTreeMap<MessageId, Vec<ziagent_core::conversation::Entry>>>,
    image_meta: &HashMap<String, (String, Option<String>)>,
    archive: bool,
    log_store: Option<&dyn ziagent_memory::Store>,
) {
    let rev = conversation.revision();
    if let Some(cached) = slot.as_mut() {
        if cached.revision == rev {
            return;
        }
        let len = conversation.entries().len();
        let structural_asides = count_structural_asides(conversation);
        let can_append = cached.entry_count > 0
            && len >= cached.entry_count
            && structural_asides == cached.aside_count
            && conversation.key(0) == cached.first_key
            && conversation.key(cached.entry_count - 1) == cached.last_key;
        if can_append {
            if len > cached.entry_count {
                let start = cached.entry_count;
                let empty_map = std::collections::BTreeMap::new();
                project_entries_into(cached, conversation, start, cold_rt, store, &empty_map, image_meta);
                let prev_healed: Vec<bool> = cached
                    .items
                    .iter()
                    .take(start)
                    .map(|item| matches!(item, DisplayItem::Tool { self_healed: true, .. }))
                    .collect();
                {
                    let items = Arc::make_mut(&mut cached.items);
                    let revs = Arc::make_mut(&mut cached.item_revs);
                    crate::quality::mark_self_healed_tools(items, 0);
                    for (i, was_healed) in prev_healed.into_iter().enumerate() {
                        let is_healed = matches!(
                            items.get(i),
                            Some(DisplayItem::Tool { self_healed: true, .. })
                        );
                        if is_healed != was_healed {
                            revs[i] = next_item_rev();
                        }
                    }
                }
                cached.entry_count = len;
                cached.last_key = conversation.key(len - 1);
            }
            cached.revision = rev;
            cached.aside_count = structural_asides;
            return;
        }
    }
    let mut replaced_map: std::collections::BTreeMap<MessageId, Vec<ziagent_core::conversation::Entry>> =
        std::collections::BTreeMap::new();
    // The cache after reopening may contain just the previous summary, not its
    // ancestors. Prefer complete embedded originals; replay legacy splices only.
    let author = ziagent_memory::summary_author();
    for (_, aside) in conversation.asides().rev() {
        if aside.kind == ziagent_memory::COMPACTED && aside.author == author
            && let Ok(id) = <MessageId as serde::Deserialize>::deserialize(&aside.value["summary"])
            && conversation.index_of(id).is_some() && !replaced_map.contains_key(&id)
            && let Some(entries) = ziagent_memory::Compacted::archived_entries(conversation, id)
        {
            replaced_map.insert(id, entries);
        }
    }
    let incomplete = conversation.entries().any(|e| e.author == Some(&author)
        && replaced_map.get(&e.id).is_none_or(|entries| entries.iter().any(|e| e.author.as_ref() == Some(&author))));
    if incomplete && !agent_id.is_empty() && let Some(source) = log_store
        && let Ok(sum) = ziagent_memory::summarized_in_log(source, agent_id)
    {
        replaced_map.extend(sum.replaced);
    }
    if let Some(cache) = compaction_cache {
        for (k, v) in cache {
            replaced_map.entry(*k).or_insert_with(|| v.clone());
        }
    }
    let len = conversation.entries().len();
    let structural_asides = count_structural_asides(conversation);
    let mut next = HistoryProjection {
        archive,
        revision: rev,
        entry_count: len,
        aside_count: structural_asides,
        first_key: conversation.key(0),
        last_key: len.checked_sub(1).and_then(|i| conversation.key(i)),
        prev_made: None,
        items: Arc::new(Vec::with_capacity(len)),
        item_revs: Arc::new(Vec::with_capacity(len)),
        entries: Vec::with_capacity(len),
        calls: HashMap::new(),
        call_refs: HashMap::new(),
        model_responses: 0,
        title: String::new(),
        last_user_request_ms: 0,
    };
    project_entries_into(&mut next, conversation, 0, cold_rt, store, &replaced_map, image_meta);
    crate::quality::mark_self_healed_tools(Arc::make_mut(&mut next.items).as_mut_slice(), 0);
    *slot = Some(next);
}

fn clip_chars_prefix(s: &str, max_chars: usize) -> String {
    if s.len() <= max_chars {
        return s.to_owned();
    }
    match s.char_indices().nth(max_chars) {
        Some((end, _)) => s[..end].to_owned(),
        None => s.to_owned(),
    }
}

pub(super) fn project_entries_into(
    proj: &mut HistoryProjection,
    conversation: &Conversation,
    skip_entries: usize,
    cold_ctx: Option<(&ziagent_runtime::prelude::EntityStore, Entity)>,
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    replaced_map: &std::collections::BTreeMap<MessageId, Vec<ziagent_core::conversation::Entry>>,
    image_meta: &HashMap<String, (String, Option<String>)>,
) {
    for entry in conversation.entries().skip(skip_entries) {
        project_entry_or_expanded(proj, entry, entry.index, cold_ctx, store, replaced_map, image_meta, None);
    }
    if !proj.archive { trim_old_projection_items(proj, store); }
}

const PROJECTION_KEEP_TAIL: usize = 120;
const PROJECTION_PUBLIC_CAP: usize = 8 * 1024;
const PROJECTION_USER_CAP: usize = 2048;
const PROJECTION_RESULT_CAP: usize = 512;

/// 仅在公开文本首次需要摘录时保存全文。摘录本身严格不超限，增量同步不会再裁剪或写盘。
fn trim_old_projection_items(proj: &mut HistoryProjection, store: Option<&ziagent_runtime::session_log::SessionStore>) {
    let cut = proj.items.len().saturating_sub(PROJECTION_KEEP_TAIL);
    if !proj.items[..cut].iter().any(|item| match item {
        DisplayItem::Assistant { text, .. } | DisplayItem::ReasoningSummary { text, .. } => text.len() > PROJECTION_PUBLIC_CAP,
        DisplayItem::User { text, .. } => text.len() > PROJECTION_USER_CAP,
        DisplayItem::Tool { result: Some(text), .. } => text.len() > PROJECTION_RESULT_CAP,
        _ => false,
    }) {
        return;
    }
    let items = Arc::make_mut(&mut proj.items);
    let revs = Arc::make_mut(&mut proj.item_revs);
    for (item, rev) in items[..cut].iter_mut().zip(revs) {
        let (text, cap, artifact) = match item {
            DisplayItem::Assistant { text, text_artifact, .. }
            | DisplayItem::ReasoningSummary { text, text_artifact, .. } => (text, PROJECTION_PUBLIC_CAP, Some(text_artifact)),
            DisplayItem::User { text, text_artifact, .. } => {
                if text.len() <= PROJECTION_USER_CAP { continue; }
                if text_artifact.is_none() {
                    *text_artifact = store.and_then(|s| {
                        ziagent_memory::put_artifact(&*s.0, text.as_bytes(), "text/plain; charset=utf-8").ok()
                    });
                }
                // Never replace the only readable copy of a user message with an excerpt.
                if text_artifact.is_none() { continue; }
                (text, PROJECTION_USER_CAP, None)
            },
            DisplayItem::Tool { result: Some(text), text_artifact, .. } => (text, PROJECTION_RESULT_CAP, Some(text_artifact)),
            _ => continue,
        };
        if text.len() <= cap {
            continue;
        }
        if let Some(reference) = artifact {
            if reference.is_none() {
                *reference = store.and_then(|s| {
                    ziagent_memory::put_artifact(&*s.0, text.as_bytes(), "text/plain; charset=utf-8").ok()
                });
            }
            let suffix = if reference.is_some() && cap == PROJECTION_PUBLIC_CAP { "" } else { "…" };
            let end = text.floor_char_boundary(cap - suffix.len());
            *text = format!("{}{suffix}", &text[..end]);
        } else {
            // 用户仍保留头尾，省略号也计入字节预算。
            let budget = cap - "\n…\n".len();
            let head = text.floor_char_boundary(budget * 2 / 3);
            let tail = text.ceil_char_boundary(text.len() - budget / 3);
            *text = format!("{}\n…\n{}", &text[..head], &text[tail..]);
        }
        *rev = next_item_rev();
    }
}

fn project_entry_or_expanded(
    proj: &mut HistoryProjection,
    entry: ziagent_core::conversation::EntryRef<'_>,
    top_index: usize,
    cold_ctx: Option<(&ziagent_runtime::prelude::EntityStore, Entity)>,
    store: Option<&ziagent_runtime::session_log::SessionStore>,
    replaced_map: &std::collections::BTreeMap<MessageId, Vec<ziagent_core::conversation::Entry>>,
    image_meta: &HashMap<String, (String, Option<String>)>,
    original: Option<&ziagent_core::conversation::Entry>,
) {
    let compacted = original.is_some();
    // 旧记录可能缺 ID，不可沿用父摘要的 ID 再次展开同一组条目。
    let id = original.map_or(Some(entry.id), |item| item.id);
    if let Some(orig) = id.and_then(|id| replaced_map.get(&id)) {
        for (sub_idx, item) in orig.iter().enumerate() {
            let er = ziagent_core::conversation::EntryRef {
                index: sub_idx,
                id: item.id.unwrap_or(entry.id),
                made: item.made.unwrap_or(entry.made),
                author: item.author.as_ref(),
                message: &item.message,
                facts: &item.facts,
            };
            project_entry_or_expanded(proj, er, top_index, None, store, replaced_map, image_meta, Some(item));
        }
        Arc::make_mut(&mut proj.items).push(DisplayItem::User {
            text: "__ZIAGENT_COMPACTED__".into(),
            text_artifact: None,
            sent_ms: None,
            message_id: None,
            client_id: None,
            attachments: Vec::new(),
            modes: Vec::new(),
        });
        proj.entries.push((top_index, entry.made));
        Arc::make_mut(&mut proj.item_revs).push(next_item_rev());
        proj.prev_made = Some(entry.made);
        return;
    }
    let previous = proj.items.len();
    let entry_elapsed_ms = proj.prev_made.map(|prev| entry.made.saturating_sub(prev));
    match entry.message {
        Message::System { .. } => {}
        Message::User { content } => {
            let (text, mut attachments, _) = super::attachments::project_user_parts(
                content.iter().map(|p| (p, None)),
                store,
                image_meta,
            );
            if let Some((rt_store, agent_entity)) = cold_ctx
                && let Some(cold_idx) = rt_store.get_resource::<ziagent_runtime::cold_offload::ColdOffloadIndex>()
            {
                let mut img_att_cursor = 0usize;
                for (part_idx, part) in content.iter().enumerate() {
                    if let UserContent::Image(img) = part {
                        while img_att_cursor < attachments.len() && attachments[img_att_cursor].kind != "image" {
                            img_att_cursor += 1;
                        }
                        if let Some(att) = attachments.get_mut(img_att_cursor)
                            && att.artifact.is_none()
                            && matches!(img.data, ziagent_core::message::DocumentSourceKind::Unknown)
                            && let Some(art) = cold_idx.user_image_artifact(agent_entity, entry.id, part_idx)
                        {
                            att.artifact = Some(art.clone());
                        }
                        img_att_cursor += 1;
                    }
                }
            }
            let is_human_user = match entry.author.map(|a| &a.kind) {
                None | Some(ziagent_core::conversation::AuthorKind::User) => {
                    let trimmed = text.trim_start();
                    !trimmed.starts_with("<agent_msg ")
                        && !trimmed.starts_with("<peer_msg ")
                        && !trimmed.starts_with("<bash_job_done>")
                        && !trimmed.starts_with("子任务 Handoff：")
                }
                Some(ziagent_core::conversation::AuthorKind::ZiAgent) => {
                    text.trim() == ziagent_core::conversation::STOPPED
                }
                Some(
                    ziagent_core::conversation::AuthorKind::Agent
                    | ziagent_core::conversation::AuthorKind::Plugin(_),
                ) => false,
            };
            if (!text.is_empty() || !attachments.is_empty()) && is_human_user {
                let is_user = entry
                    .author
                    .is_none_or(|a| a.kind != ziagent_core::conversation::AuthorKind::ZiAgent);
                let message_id = (is_user && !compacted).then(|| entry.id.to_string());
                let client_id = is_user
                    .then(|| {
                        entry.author.and_then(|a| a.request.as_ref()).map(|r| {
                            r.0.strip_prefix("command:").unwrap_or(&r.0).to_owned()
                        })
                    })
                    .flatten();
                if is_user {
                    proj.last_user_request_ms = proj.last_user_request_ms.max(entry.made);
                }
                let modes = is_user
                    .then(|| {
                        entry.author.map(|a| {
                            a.modes
                                .iter()
                                .filter(|m| !m.eq_ignore_ascii_case("swarm"))
                                .cloned()
                                .collect()
                        })
                    })
                    .flatten()
                    .unwrap_or_default();
                // 展开旧条目时，不能将用于排序的压缩时刻当作发送时间。
                let sent_ms = original.map_or(Some(entry.made), |item| item.made)
                    .filter(|&ms| ms != 0 && entry.is_users_own());
                Arc::make_mut(&mut proj.items).push(DisplayItem::User {
                    text,
                    text_artifact: None,
                    sent_ms,
                    message_id,
                    client_id,
                    attachments,
                    modes,
                });
            }
            for (part_idx, part) in content.iter().enumerate() {
                if let UserContent::ToolResult(result) = part {
                    let has_cold_text = cold_ctx.is_some()
                        && result.content.iter().any(|b| {
                            b.as_text()
                                .is_some_and(ziagent_runtime::cold_offload::is_cold_text_placeholder)
                        });
                    let hydrated_blocks: Option<Vec<ziagent_core::message::ToolResultContent>> =
                        if let (true, Some((rt_store, agent_entity))) = (has_cold_text, cold_ctx) {
                            Some(
                                result
                                    .content
                                    .iter()
                                    .enumerate()
                                    .map(|(block_idx, b)| match b {
                                        ziagent_core::message::ToolResultContent::Text(t)
                                            if ziagent_runtime::cold_offload::is_cold_text_placeholder(&t.text) =>
                                        {
                                            if let Some(preview) = ziagent_runtime::cold_offload::preview_cold_tool_text(
                                                rt_store,
                                                agent_entity,
                                                entry.id,
                                                part_idx,
                                                block_idx,
                                                16 * 1024,
                                            ) {
                                                ziagent_core::message::ToolResultContent::text(preview)
                                            } else {
                                                b.clone()
                                            }
                                        }
                                        _ => b.clone(),
                                    })
                                    .collect(),
                            )
                        } else {
                            None
                        };
                    let blocks_ref = hydrated_blocks.as_deref().unwrap_or(&result.content);
                    let (output, mut media) = crate::rich_results::project(blocks_ref);
                    let wire_id = result.call.wire();
                    let read_file_basename = proj
                        .calls
                        .get(wire_id.as_ref())
                        .and_then(|&at| proj.items.get(at))
                        .and_then(|item| match item {
                            DisplayItem::Tool { name, arguments, .. } if name == "read" => arguments
                                .get("path")
                                .and_then(Value::as_str)
                                .and_then(|p| std::path::Path::new(p).file_name())
                                .and_then(|n| n.to_str())
                                .map(ToOwned::to_owned),
                            _ => None,
                        });
                    let mut img_cursor = 0usize;
                    for (block_idx, block) in result.content.iter().enumerate() {
                        if let ziagent_core::message::ToolResultContent::Image(img) = block {
                            while img_cursor < media.len() && media[img_cursor].kind != "image" { img_cursor += 1; }
                            if let Some(att) = media.get_mut(img_cursor) {
                                if let Some((bytes, mime)) = super::attachments::decode_image_data(&img.data, img.media_type.as_ref()) {
                                    let size = bytes.len() as u64;
                                    let art = super::attachments::persist_image_artifact(store, &bytes, mime);
                                    let ext = img.media_type.as_ref().map_or("png", |m| m.extension());
                                    att.size_bytes.get_or_insert(size);
                                    if att.title.is_none() {
                                        att.title = if img_cursor == 0 {
                                            read_file_basename
                                                .clone()
                                                .or_else(|| Some(format!("generated_{}.{ext}", img_cursor + 1)))
                                        } else {
                                            Some(format!("generated_{}.{ext}", img_cursor + 1))
                                        };
                                    }
                                    if att.artifact.is_none() { att.artifact = art; }
                                } else if att.artifact.is_none()
                                    && let ziagent_core::message::DocumentSourceKind::Url(url) = &img.data
                                    && let Some(art) = super::attachments::blob_url_artifact(
                                        store,
                                        url,
                                        Some(match img.media_type.as_ref().map_or("png", |m| m.extension()) {
                                            "jpg" => "image/jpeg",
                                            "gif" => "image/gif",
                                            "webp" => "image/webp",
                                            "svg" => "image/svg+xml",
                                            _ => "image/png",
                                        }),
                                    )
                                {
                                    // 工具图片持久化为 Url(blob:<sha>.ext)(原始字节已永久落盘),
                                    // 此前投影只解 Base64/Raw,Url 形式无产物可读,内容区永久占位图。
                                    // 与用户图片投影(blob_url_artifact)同路径按 SHA 补齐带真实长度的产物引用。
                                    att.size_bytes.get_or_insert(art.bytes);
                                    att.artifact = Some(art);
                                    if att.uri.is_none() {
                                        att.uri = Some(url.clone());
                                    }
                                } else if att.artifact.is_none()
                                    && let Some((rt_store, agent_entity)) = cold_ctx
                                    && let Some(cold_idx) = rt_store.get_resource::<ziagent_runtime::cold_offload::ColdOffloadIndex>()
                                    && let Some(art) = cold_idx.tool_image_artifact(agent_entity, entry.id, part_idx, block_idx)
                                {
                                    att.artifact = Some(art.clone());
                                }
                                img_cursor += 1;
                            }
                        }
                    }
                    if let Some(&at) = proj.calls.get(wire_id.as_ref())
                        && let DisplayItem::Tool { result: shown, text_artifact, is_error, name, arguments, changes, attachments, artifact, presentation, ptc_steps, .. } = &mut Arc::make_mut(&mut proj.items)[at]
                    {
                        *is_error = result.is_error
                            || (name == "bash" && serde_json::from_str::<Value>(&output).ok().is_some_and(|v| matches!(v["job"]["status"].as_str(), Some("failed" | "cancelled" | "timed_out" | "interrupted"))))
                            || (name == "bash" && ziagent_tools::split_status(&output).1.is_some_and(|status| status != "[exit code 0]"));
                        if let Some(reference) = proj.call_refs.get(wire_id.as_ref())
                            && let Some(Some(facts)) = entry.facts.of([(*reference, &result.call)]).first()
                        {
                            let mut fc = facts.get::<ziagent_core::tool::FilesChanged>().ok().flatten().map(|f| f.0).unwrap_or_default();
                            for c in &mut fc {
                                // 展示层与前端 FileDiffView 从不使用整文件 before_text，剥离后可消除每条编辑数十 KB 的常驻堆与 IPC 冗余。
                                c.before_text = None;
                                if compacted {
                                    c.hunks.clear();
                                } else {
                                    let mut kept_lines = 0usize;
                                    c.hunks.retain_mut(|h| {
                                        if kept_lines >= 200 {
                                            return false;
                                        }
                                        let remain = 200 - kept_lines;
                                        if h.lines.len() > remain {
                                            h.lines.truncate(remain);
                                        }
                                        kept_lines += h.lines.len();
                                        !h.lines.is_empty()
                                    });
                                }
                            }
                            *changes = fc;
                            *artifact = facts.get::<ziagent_core::execution::ArtifactRef>().ok().flatten();
                        }
                        *text_artifact = None;
                        *shown = Some(output);
                        *attachments = media;
                        if name == "ptc" && !ptc_steps.is_empty() {
                            // 结算以运行时计数为准重提取：静态调用点会被循环/mapLimit 放大失真，
                            // 结果 JSON 带 tool_calls 时按真实执行次数呈现（代码被截断也能兜底），
                            // 活动行文案同步按真实计数重算。
                            *ptc_steps = crate::quality::extract_ptc_steps(arguments, shown.as_deref(), *is_error);
                            *presentation = Some(crate::activity::describe_tool(name, arguments, shown.as_deref(), *is_error, changes));
                            // PTC 内部编辑的改动文件归集到本行呈现，与「修改 N」计数同源
                            // （此前这部分数据在宿主回收时被丢弃，只在回合末尾单独出现）。
                            if changes.is_empty()
                                && let Some(parsed_changes) = shown
                                    .as_deref()
                                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                                    .and_then(|v| v.pointer("/script/file_changes").and_then(|a| a.as_array()).cloned())
                            {
                                let collected: Vec<ziagent_core::tool::FileChange> = parsed_changes
                                    .iter()
                                    .filter_map(|item| {
                                        let path = item.get("path")?.as_str()?.to_owned();
                                        let kind = match item.get("kind").and_then(Value::as_str) {
                                            Some("created") => ziagent_core::tool::ChangeKind::Created,
                                            Some("deleted") => ziagent_core::tool::ChangeKind::Deleted,
                                            _ => ziagent_core::tool::ChangeKind::Modified,
                                        };
                                        Some(ziagent_core::tool::FileChange {
                                            path,
                                            kind,
                                            added: item.get("added").and_then(Value::as_u64).unwrap_or(0) as usize,
                                            removed: item.get("removed").and_then(Value::as_u64).unwrap_or(0) as usize,
                                            hunks: Vec::new(),
                                            before_text: None,
                                            before: None,
                                            after: None,
                                        })
                                    })
                                    .collect();
                                if !collected.is_empty() {
                                    *changes = collected;
                                }
                            }
                        } else {
                            *presentation = Some(crate::activity::describe_tool(name, arguments, shown.as_deref(), *is_error, changes));
                            if name == "ptc" {
                                *ptc_steps = crate::quality::extract_ptc_steps(arguments, shown.as_deref(), *is_error);
                            }
                        }
                        // 先用未截断结果构造工具说明，再缩小压缩历史的常驻内容。
                        if !proj.archive && compacted && let Some(text) = shown && text.len() > 1536 {
                            *text_artifact = store.and_then(|s| {
                                ziagent_memory::put_artifact(&*s.0, text.as_bytes(), "text/plain; charset=utf-8").ok()
                            });
                            *text = format!("{}…", &text[..text.floor_char_boundary(1533)]);
                        }
                        let has_full_hunks = !changes.is_empty() && changes.iter().all(|c| !c.hunks.is_empty());
                        if has_full_hunks || compacted {
                            let prev_args = std::mem::replace(arguments, Value::Null);
                            *arguments = super::compact_display_arguments(name, prev_args, true);
                        }
                        Arc::make_mut(&mut proj.item_revs)[at] = next_item_rev();
                    }
                }
            }
        }
        Message::Assistant(assistant) => {
            proj.model_responses += 1;
            let batch_id = Some(proj.model_responses as u32);
            let has_tools = assistant.tool_calls().next().is_some();
            let provider_reasoning = ziagent_provider::reasoning_summary(assistant);
            let text = assistant.text();
            let trimmed_text = text.trim();
            let mut assistant_attachments = Vec::new();
            for (img_idx, block) in assistant.content.iter().enumerate() {
                if let ziagent_core::message::AssistantContent::Image(img) = block {
                    if let Some((bytes, mime)) = super::attachments::decode_image_data(&img.data, img.media_type.as_ref()) {
                        let size = bytes.len() as u64;
                        let art = super::attachments::persist_image_artifact(store, &bytes, mime);
                        let ext = img.media_type.as_ref().map_or("png", |m| m.extension());
                        assistant_attachments.push(crate::rich_results::DisplayAttachment { kind: "image".into(), media_type: Some(mime.to_owned()), uri: None, title: Some(format!("image_{}.{ext}", img_idx + 1)), size_bytes: Some(size), artifact: art });
                    } else if let ziagent_core::message::DocumentSourceKind::Url(url) = &img.data {
                        use ziagent_core::message::MimeType as _;
                        assistant_attachments.push(crate::rich_results::DisplayAttachment { kind: "image".into(), media_type: img.media_type.as_ref().map(|m| m.to_mime_type().to_owned()), uri: Some(url.clone()), title: Some(format!("image_{}.png", img_idx + 1)), size_bytes: None, artifact: None });
                    }
                }
            }
            let items = Arc::make_mut(&mut proj.items);
            if let Some(r_text) = provider_reasoning {
                items.push(DisplayItem::ReasoningSummary { text: r_text, text_artifact: None, elapsed_ms: entry_elapsed_ms });
            }
            if !trimmed_text.is_empty() || !assistant_attachments.is_empty() {
                let is_milestone = has_tools || assistant.phase == Some(ziagent_core::completion::MessagePhase::Commentary);
                items.push(DisplayItem::Assistant { text, text_artifact: None, phase: assistant.phase, is_milestone, attachments: assistant_attachments });
            }
            for (index, call) in assistant.tool_calls().enumerate() {
                let call_id = call.id.wire().into_owned();
                proj.calls.insert(call_id.clone(), items.len());
                proj.call_refs.insert(call_id.clone(), ziagent_core::conversation::CallRef { reply: entry.id, index: index as u32 });
                items.push(DisplayItem::pending_tool_in_batch(call_id, call, batch_id));
            }
        }
    }
    let now_len = proj.items.len();
    proj.entries.extend((previous..now_len).map(|_| (top_index, entry.made)));
    Arc::make_mut(&mut proj.item_revs).extend((previous..now_len).map(|_| next_item_rev()));
    proj.prev_made = Some(entry.made);
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
