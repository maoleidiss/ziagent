//! 群聊成员队列调度、增量消息投递、成员会话管理与流式回复抽取。
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::daemon::SessionManager;
use crate::group_store::{self, BotRef, GroupCycleState, GroupMessage, GroupRecord, MemberLiveState};
use crate::protocol::{BotSummary, ClientKind, ClientProfile, Command, CommandRequest, DisplayItem, GroupCollabHandler, InputMode};
use crate::worker::View;

use super::{ActiveTurnContext, GroupCollabBridge, GroupOrchestrator, MemberQueueState, QueuedTurn};

impl GroupOrchestrator {
    pub(super) fn append_system_notice(
        &self,
        group: &mut GroupRecord,
        text: impl Into<String>,
        cycle_id: u64,
        now: u64,
    ) -> Result<(), String> {
        let body = text.into();
        let mut msg = GroupMessage::build("system", None, "系统", "notice", body.clone(), cycle_id, now);
        group.last_sender_name = Some("系统".into());
        group.last_message_preview = Some(body);
        group_store::append_message(&self.groups_root, &group.id, &mut msg)?;
        group_store::save_group(&self.groups_root, group)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn append_bot_group_msg(
        &self,
        group: &mut GroupRecord,
        sender: &BotRef,
        sender_label: &str,
        kind: &str,
        content: String,
        cycle_id: u64,
        now: u64,
        mentions: Vec<BotRef>,
        task_id: Option<String>,
        last_sender_name: String,
        preview: String,
    ) -> Result<u64, String> {
        let mut msg = GroupMessage {
            mentions,
            task_id,
            ..GroupMessage::build("bot", Some(sender.clone()), sender_label.to_owned(), kind, content, cycle_id, now)
        };
        group.updated_at_ms = now;
        group.last_sender_name = Some(last_sender_name);
        group.last_message_preview = Some(preview);
        group_store::append_message(&self.groups_root, &group.id, &mut msg)?;
        group_store::save_group(&self.groups_root, group)?;
        Ok(msg.seq)
    }

    pub(super) fn consume_auto_round(
        &self,
        group: &mut GroupRecord,
        cycle: &mut GroupCycleState,
        _reason: &str,
    ) -> Result<(), String> {
        if cycle.limited || cycle.auto_rounds_used >= group.auto_round_limit {
            if !cycle.limited {
                cycle.limited = true;
                group.waiting_for_user = true;
                let notice_text = format!(
                    "群内自动协作已达本轮上限（{} / {} 次），等待你确认后继续。",
                    cycle.auto_rounds_used, group.auto_round_limit
                );
                let _ = group_store::save_cycle(&self.groups_root, &group.id, cycle);
                let _ = self.append_system_notice(group, notice_text, cycle.cycle_id, group_store::now_ms());
                self.emit_snapshot(&group.id);
            }
            return Err("自动来回已达上限，请等待用户点「继续」或发新消息".into());
        }
        cycle.auto_rounds_used = cycle.auto_rounds_used.saturating_add(1);
        Ok(())
    }

    pub(super) fn resolve_group_member(&self, group: &GroupRecord, query: &str) -> Result<BotRef, String> {
        let q = query.trim().trim_start_matches('@');
        if let Some(exact) = group.members.iter().find(|m| m.key() == q) {
            return Ok(exact.clone());
        }
        let mut matches = Vec::new();
        for m in &group.members {
            let label = self.bot_display_label(m);
            if m.name.eq_ignore_ascii_case(q) || label.eq_ignore_ascii_case(q) || label == q {
                matches.push(m.clone());
            }
        }
        match matches.len() {
            1 => Ok(matches.into_iter().next().unwrap()),
            0 => Err(format!("群内不存在成员「{query}」")),
            _ => Err(format!("存在重名成员「{query}」，请使用 scope:name 精确指定")),
        }
    }

    pub(super) fn resolve_mentions(
        &self,
        group: &GroupRecord,
        text: &str,
        explicit: Vec<BotRef>,
    ) -> Vec<BotRef> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for m in explicit {
            if let Some(found) = group.members.iter().find(|gm| gm.key() == m.key())
                && seen.insert(found.key())
            {
                out.push(found.clone());
            }
        }
        let mut candidates: Vec<(String, BotRef)> = Vec::new();
        for m in &group.members {
            let label = self.bot_display_label(m);
            candidates.push((label, m.clone()));
            if !m.name.eq_ignore_ascii_case(&candidates.last().unwrap().0) {
                candidates.push((m.name.clone(), m.clone()));
            }
        }
        candidates.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        for (idx, _) in text.match_indices('@') {
            let rest = &text[idx + 1..];
            for (needle, bot_ref) in &candidates {
                if rest.starts_with(needle) {
                    let after = &rest[needle.len()..];
                    let boundary = after.is_empty()
                        || after.starts_with(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '。' | ':' | '：' | ';' | '；'));
                    if boundary && seen.insert(bot_ref.key()) {
                        out.push(bot_ref.clone());
                    }
                    break;
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enqueue_auto_turn(
        self: &Arc<Self>,
        group_id: &str,
        bot: BotRef,
        cycle_id: u64,
        trigger_summary: String,
        ancestry: Vec<String>,
        reply_to_bot: Option<BotRef>,
        task_id: Option<String>,
        relay_depth: u8,
    ) {
        self.enqueue_member_turn(
            group_id,
            bot,
            QueuedTurn {
                cycle_id,
                trigger_summary,
                automatic: true,
                ancestry,
                reply_to_bot,
                task_id,
                relay_depth,
                multi_mention_siblings: Vec::new(),
            },
        );
    }

    pub(super) fn enqueue_member_turn(self: &Arc<Self>, group_id: &str, bot: BotRef, turn: QueuedTurn) {
        let key = (group_id.to_owned(), bot.key());
        let (should_spawn, live) = {
            let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
            let st = guard
                .entry(key)
                .or_insert_with(|| MemberQueueState::new(bot.key()));
            st.pending.push_back(turn);
            st.live.queued = st.pending.len();
            let spawn = if !st.running {
                st.running = true;
                st.live.running = true;
                true
            } else {
                false
            };
            (spawn, st.live.clone())
        };
        self.emit_member_stream(group_id, live);
        if should_spawn {
            let orch = self.clone();
            let gid = group_id.to_owned();
            tokio::spawn(async move {
                orch.drive_member_queue(gid, bot).await;
            });
        }
    }

    async fn drive_member_queue(self: Arc<Self>, group_id: String, bot: BotRef) {
        let bot_key = bot.key();
        let map_key = (group_id.clone(), bot_key.clone());
        loop {
            let next = {
                let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
                let Some(st) = guard.get_mut(&map_key) else {
                    return;
                };
                let Some(turn) = st.pending.pop_front() else {
                    st.running = false;
                    st.reset_live_buffers(false, 0);
                    st.live.current_task_title = None;
                    let idle_live = st.live.clone();
                    drop(guard);
                    self.emit_member_stream(&group_id, idle_live);
                    return;
                };
                st.reset_live_buffers(true, st.pending.len());
                (turn, st.cancel_generation, st.stop_notify.clone(), st.live.clone())
            };
            let (turn, cancel_gen, stop_notify, init_live) = next;
            self.emit_member_stream(&group_id, init_live);

            self.execute_member_turn(&group_id, &bot, turn, cancel_gen, stop_notify)
                .await;
        }
    }

    async fn execute_member_turn(
        self: &Arc<Self>,
        group_id: &str,
        bot: &BotRef,
        turn: QueuedTurn,
        cancel_gen: u64,
        stop_notify: Arc<Notify>,
    ) {
        let bot_key = bot.key();
        let bot_label = self.bot_display_label(bot);

        // 1. 准备增量提示文本与校验未取消
        let prep = {
            let lock = self.group_lock(group_id).await;
            let _guard = lock.lock().await;
            let Ok(group) = group_store::load_group(&self.groups_root, group_id) else {
                return;
            };
            let mut cycle = group_store::load_cycle(&self.groups_root, group_id).unwrap_or_default();
            if cycle.cycle_id != turn.cycle_id {
                return;
            }
            if turn.automatic && group.paused {
                return;
            }
            let last_seen = cycle.last_seen_seq.get(&bot_key).copied().unwrap_or(0);
            let messages = group_store::load_messages_since(&self.groups_root, group_id, last_seen)
                .unwrap_or_default();
            let tasks = group_store::load_tasks(&self.groups_root, group_id).unwrap_or_default();
            let mut latest_seq = last_seen;
            let mut delta_lines = Vec::new();
            for m in &messages {
                if m.seq > last_seen {
                    latest_seq = m.seq;
                    delta_lines.push(format!("[#{} {}]: {}", m.seq, m.sender_label, m.content));
                }
            }
            cycle.last_seen_seq.insert(bot_key.clone(), latest_seq);
            let _ = group_store::save_cycle(&self.groups_root, group_id, &cycle);

            let open_tasks_lines: Vec<String> = tasks
                .iter()
                .filter(|t| t.status == "open")
                .map(|t| {
                    let who = self.bot_display_label(&t.assignee);
                    format!("- [{}] {}（指派给 @{}）", t.id, t.title, who)
                })
                .collect();
            let cur_task_title = turn
                .task_id
                .as_deref()
                .and_then(|tid| tasks.iter().find(|t| t.id == tid))
                .map(|t| t.title.clone());

            let mut prompt_sections = Vec::new();
            prompt_sections.push(format!("【当前触发指令】{}", turn.trigger_summary));
            if !open_tasks_lines.is_empty() {
                prompt_sections.push(format!("【当前未结项任务】\n{}", open_tasks_lines.join("\n")));
            }
            if !delta_lines.is_empty() {
                prompt_sections.push(format!("【群聊新增对话】\n{}", delta_lines.join("\n")));
            }
            let prompt = prompt_sections.join("\n\n");
            Some((group, prompt, cur_task_title))
        };

        let Some((group, prompt, cur_task_title)) = prep else {
            return;
        };
        if let Some(title) = cur_task_title {
            let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(st) = guard.get_mut(&(group_id.to_owned(), bot_key.clone())) {
                st.live.current_task_title = Some(title);
            }
        }

        // 2. 登记本轮活跃上下文
        {
            let mut guard = self.active_turns.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                (group_id.to_owned(), bot_key.clone()),
                ActiveTurnContext {
                    cycle_id: turn.cycle_id,
                    ancestry: turn.ancestry.clone(),
                    relay_depth: turn.relay_depth,
                    multi_mention_siblings: turn.multi_mention_siblings.clone(),
                    pending_wakes: Vec::new(),
                },
            );
        }

        // 3. 获取或拉起该成员的持久化 Worker 会话
        let run_result: Result<(String, Option<String>, bool), String> = async {
            let mgr = self.require_manager()?;
            let bot_summary = self.lookup_bot(bot)?;
            let (sid, port, mut views) = self
                .ensure_member_session(&mgr, &group, bot, &bot_summary, turn.task_id.as_deref())
                .await?;
            let baseline_items = views.borrow_and_update().session.items.len();

            let reply = port
                .call(CommandRequest {
                    request_id: Some(format!("grp-{}", uuid::Uuid::new_v4().simple())),
                    command: Command::Submit {
                        text: prompt,
                        images: Vec::new(),
                        attachments: Vec::new(),
                        mode: InputMode::Queue,
                        effort: bot_summary.effort.clone(),
                    },
                })
                .await?;
            if let Err(f) = reply {
                return Err(f.message);
            }

            let mut saw_activity = false;
            let mut last_emit = Instant::now() - Duration::from_millis(80);
            loop {
                let current_gen = {
                    let guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .get(&(group_id.to_owned(), bot_key.clone()))
                        .map_or(cancel_gen + 1, |s| s.cancel_generation)
                };
                if current_gen != cancel_gen {
                    return Ok((String::new(), None, true));
                }

                let v = views.borrow_and_update().clone();
                if v.session.busy
                    || v.session.items.len() > baseline_items
                    || !v.session.partial_text.is_empty()
                    || !v.session.active_tools.is_empty()
                    || v.error.is_some()
                    || v.closed
                {
                    saw_activity = true;
                }

                if saw_activity && !v.session.busy {
                    let (text, trace, stopped) = extract_settled_reply(&v, baseline_items);
                    if let Some(err) = v.error.as_deref().filter(|_| text.is_empty() && !stopped) {
                        return Err(err.to_owned());
                    }
                    return Ok((text, trace, stopped));
                }

                if v.closed {
                    return Err(v.error.clone().unwrap_or_else(|| "成员会话已关闭".into()));
                }

                if last_emit.elapsed() >= Duration::from_millis(55) {
                    last_emit = Instant::now();
                    let next_tools: Vec<String> = v
                        .session
                        .active_tools
                        .iter()
                        .filter_map(|it| match it {
                            DisplayItem::Tool { name, .. } => Some(name.clone()),
                            _ => None,
                        })
                        .collect();
                    let live_opt = {
                        let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
                        guard.get_mut(&(group_id.to_owned(), bot_key.clone())).and_then(|st| {
                            let changed = st.live.partial_text != v.session.partial_text
                                || st.live.partial_reasoning != v.session.partial_reasoning_summary
                                || st.live.active_tools != next_tools;
                            if !changed {
                                return None;
                            }
                            st.live.partial_text = v.session.partial_text.clone();
                            st.live.partial_reasoning = v.session.partial_reasoning_summary.clone();
                            st.live.active_tools = next_tools;
                            Some(st.live.clone())
                        })
                    };
                    if let Some(live) = live_opt {
                        self.emit_member_stream(group_id, live);
                    }
                }

                let _ = sid; // keep sid in scope for readability
                tokio::select! {
                    changed = views.changed() => {
                        if changed.is_err() {
                            return Err("成员 Worker 通道已断开".into());
                        }
                    }
                    _ = stop_notify.notified() => {
                        return Ok((String::new(), None, true));
                    }
                }
            }
        }
        .await;

        // 4. 结算群内消息并刷新后置回调唤醒
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let ctx = {
            let mut guard = self.active_turns.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&(group_id.to_owned(), bot_key.clone()))
        };
        let Ok(mut group) = group_store::load_group(&self.groups_root, group_id) else {
            return;
        };
        let mut cycle = group_store::load_cycle(&self.groups_root, group_id).unwrap_or_default();
        let now = group_store::now_ms();

        let mut record_msg = |sender_kind: &str,
                              msg_kind: &str,
                              content: &str,
                              trace_summary: Option<String>,
                              save_group_meta: bool| -> u64 {
            let mut msg = GroupMessage {
                task_id: turn.task_id.clone(),
                trace_summary,
                ..GroupMessage::build(
                    sender_kind,
                    Some(bot.clone()),
                    bot_label.clone(),
                    msg_kind,
                    content,
                    turn.cycle_id,
                    now,
                )
            };
            let _ = group_store::append_message(&self.groups_root, group_id, &mut msg);
            if save_group_meta {
                group.updated_at_ms = now;
                group.last_sender_name = Some(bot_label.clone());
                group.last_message_preview = Some(preview_snippet(&msg.content));
                let _ = group_store::save_group(&self.groups_root, &group);
            }
            msg.seq
        };

        let mut self_seq = 0u64;
        let was_clean_ok = match run_result {
            Ok((text, trace, stopped)) => {
                let final_text = text.trim();
                if !final_text.is_empty() {
                    self_seq = record_msg("bot", "chat", final_text, trace, true);
                } else if stopped {
                    self_seq = record_msg(
                        "system",
                        "notice",
                        &format!("已停止「{bot_label}」本次运行。"),
                        None,
                        false,
                    );
                }
                !stopped
            }
            Err(err) => {
                self_seq = record_msg(
                    "system",
                    "notice",
                    &format!("「{bot_label}」执行失败：{err}"),
                    None,
                    true,
                );
                false
            }
        };
        // 同步推进自身 `last_seen_seq`，消除下轮唤醒时重复回灌自己刚发出的群消息（self-echo）。
        if self_seq > 0 {
            let cur_seen = cycle.last_seen_seq.get(&bot_key).copied().unwrap_or(0);
            if self_seq > cur_seen {
                cycle.last_seen_seq.insert(bot_key.clone(), self_seq);
                let _ = group_store::save_cycle(&self.groups_root, group_id, &cycle);
            }
        }

        if was_clean_ok && !group.paused && cycle.cycle_id == turn.cycle_id {
            if let Some(ctx) = ctx {
                let tasks_now = group_store::load_tasks(&self.groups_root, group_id).unwrap_or_default();
                let open_parallel_tasks = tasks_now
                    .iter()
                    .filter(|t| matches!(t.status.as_str(), "pending" | "in_progress"))
                    .count();
                for wake in ctx.pending_wakes {
                    // 统筹批量完工屏障（Coordinator Barrier）：若本轮仍有其他并行成员任务尚未完结，
                    // 且当前回调是普通完成通知（非失败/阻塞），延迟至最后一名成员完工时再一次性唤醒统筹汇总，避免 N 次冗余唤醒。
                    let is_coord_barrier = wake.target.key() == group.coordinator.key()
                        && open_parallel_tasks > 0
                        && !wake.reason.contains("failed")
                        && !wake.reason.contains("blocked")
                        && !wake.reason.contains("失败")
                        && !wake.reason.contains("阻塞");
                    if is_coord_barrier {
                        continue;
                    }
                    if self.consume_auto_round(&mut group, &mut cycle, "finish_task_wake").is_ok() {
                        let _ = group_store::save_cycle(&self.groups_root, group_id, &cycle);
                        self.enqueue_auto_turn(
                            group_id, wake.target, cycle.cycle_id, wake.reason,
                            wake.ancestry, None, wake.task_id, wake.relay_depth,
                        );
                    }
                }
            }
            if let Some(asker) = turn.reply_to_bot
                && self.consume_auto_round(&mut group, &mut cycle, "ask_bot_reply_wake").is_ok()
            {
                let _ = group_store::save_cycle(&self.groups_root, group_id, &cycle);
                let mut next_anc = turn.ancestry;
                next_anc.push(bot_key);
                self.enqueue_auto_turn(
                    group_id, asker, cycle.cycle_id,
                    format!("成员「{bot_label}」已回复你的提问，请结合答复继续处理。"),
                    next_anc, None, turn.task_id, turn.relay_depth,
                );
            }
        }

        self.emit_snapshot(group_id);
    }

    async fn ensure_member_session(
        self: &Arc<Self>,
        mgr: &Arc<SessionManager>,
        group: &GroupRecord,
        bot_ref: &BotRef,
        bot_summary: &BotSummary,
        _task_id: Option<&str>,
    ) -> Result<(String, crate::worker::CommandPort, tokio::sync::watch::Receiver<Arc<View>>), String>
    {
        let key = (group.id.clone(), bot_ref.key());
        let existing_sid = {
            let guard = self.member_sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.get(&key).cloned()
        };
        if let Some(sid) = existing_sid
            && let Ok(port) = mgr.get_port(&sid).await
            && let Ok(views) = mgr.subscribe(&sid).await
        {
            return Ok((sid, port, views));
        }

        // 群共享项目工作区优先：所有成员 Bot 零 Worktree、零文件锁在同一工作区协同，靠 CAS + 无重叠自动 rebase 保证安全。
        let base_ws = ziagent_harness::agents::resolve_bot_workspace(
            group
                .workspace
                .as_deref()
                .or(bot_summary.default_workspace.as_deref()),
        )?;
        let session_dir = self
            .groups_root
            .join(&group.id)
            .join("sessions")
            .join(format!("{}_{}_e{}", bot_ref.scope, bot_ref.name, group.topic_epoch));
        std::fs::create_dir_all(&session_dir).map_err(|e| e.to_string())?;

        let persona = self.compose_group_member_persona(group, bot_ref, bot_summary);
        let bridge: Arc<dyn GroupCollabHandler> = Arc::new(GroupCollabBridge {
            orch: self.clone(),
            group_id: group.id.clone(),
            bot_key: bot_ref.key(),
        });
        let bot_folder = ziagent_harness::agents::bot_folder_for_workspace(
            &self.default_workspace,
            &bot_ref.scope,
            &bot_ref.name,
        )?;
        let (sid, port, views) = mgr
            .open_managed_session(
                format!("grp-{}-{}-e{}", group.id, bot_summary.name, group.topic_epoch),
                base_ws,
                session_dir,
                ClientProfile {
                    kind: ClientKind::Web,
                    interactive: false,
                    supports_images: true,
                    sidebar_preview: false,
                    visual_components: false,
                    prompt_hint: None,
                    ..Default::default()
                },
                Some(persona),
                bot_summary.model.clone(),
                bot_summary.effort.clone(),
                Some(format!("{} · {}", group.name, display_name_of(bot_summary))),
                Some(bridge),
                Some((self.bot_group_handler(Some(bot_ref.clone())), true)),
                Some((bot_summary.clone(), bot_folder)),
            )
            .await?;
        self.member_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, sid.clone());
        Ok((sid, port, views))
    }

    fn compose_group_member_persona(
        &self,
        group: &GroupRecord,
        bot_ref: &BotRef,
        bot_summary: &BotSummary,
    ) -> String {
        let base_persona =
            ziagent_harness::agents::compose_bot_persona_prompt(&self.default_workspace, bot_summary);
        let is_coord = bot_ref.key() == group.coordinator.key();
        let role_tag = if is_coord { "统筹（Coordinator）" } else { "群成员（Member）" };
        let mut roster = Vec::new();
        for m in &group.members {
            let label = self.bot_display_label(m);
            let tag = if m.key() == group.coordinator.key() {
                " [★统筹]"
            } else {
                ""
            };
            let tagline = self
                .lookup_bot(m)
                .ok()
                .and_then(|b| b.tagline)
                .map(|t| format!(" — {t}"))
                .unwrap_or_default();
            roster.push(format!("- {label}（标识：`{}`）{tag}{tagline}", m.name));
        }
        let rules = if is_coord {
            "群协作守则（统筹）：\n\
            1. 复杂任务优先用 `group_collab(action=\"assign_task\", ...)` 分工给擅长成员，自己专注拆解、衔接与最终汇总；简单问题可直接作答。\n\
            2. `assign_task` / `ask_bot` 是异步排队，调用后立即结束本轮等待对方完成自动回调，严禁等待或轮询。\n\
            3. 如需与其他群聊联动，调用 `group_collab(action=\"relay_group\", group=\"目标群名或ID\", summary=...)`。"
        } else {
            "群协作守则（成员）：\n\
            1. 专注完成分派给你的任务或正面回答针对你的提问；遇到需他人确认的问题可用 `group_collab(action=\"ask_bot\", ...)`。\n\
            2. 若你正在执行 `assign_task` 任务，完成后务必调用 `group_collab(action=\"finish_task\", task_id=..., status=\"done\", summary=...)` 汇报结果，然后简明回复。\n\
            3. 不越权分派其他成员任务，也不替代统筹总结。"
        };
        let shared_ws_note = group
            .workspace
            .as_deref()
            .map(|w| {
                format!(
                    "\n群共享工作区：{w}（所有群成员直连同一工作区零锁并行；非重叠 `edit` 自动 rebase，修改同一文件相同片段时按冲突摘要重读合并）。"
                )
            })
            .unwrap_or_default();
        format!(
            "{base_persona}\n\n\
            当前群聊：「{}」（ID: {}）{shared_ws_note}\n\
            你的群内角色：{role_tag}\n\
            群成员花名册：\n{}\n\n{rules}",
            group.name,
            group.id,
            roster.join("\n")
        )
    }

    pub(super) async fn cancel_member_sessions(&self, sids: impl IntoIterator<Item = String>) {
        if let Ok(mgr) = self.require_manager() {
            for sid in sids {
                let _ = mgr
                    .dispatch(&sid, CommandRequest { request_id: None, command: Command::Cancel })
                    .await;
            }
        }
    }

    pub(super) async fn cancel_all_group_queues(&self, group_id: &str) {
        let mut target_keys = Vec::new();
        let live_resets: Vec<MemberLiveState> = {
            let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
            let mut resets = Vec::new();
            for ((gid, bkey), st) in guard.iter_mut() {
                if gid == group_id {
                    resets.push(st.cancel_and_reset());
                    target_keys.push((gid.clone(), bkey.clone()));
                }
            }
            resets
        };
        let sids: Vec<String> = {
            let guard = self.member_sessions.lock().unwrap_or_else(|e| e.into_inner());
            target_keys.iter().filter_map(|k| guard.get(k).cloned()).collect()
        };
        for live in live_resets {
            self.emit_member_stream(group_id, live);
        }
        self.cancel_member_sessions(sids).await;
    }

    pub(super) async fn close_group_member_sessions(&self, group_id: &str) {
        let sids: Vec<String> = {
            let mut guard = self.member_sessions.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> =
                guard.keys().filter(|(gid, _)| gid == group_id).cloned().collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        if let Ok(mgr) = self.require_manager() {
            for sid in sids {
                let _ = mgr.close_session(&sid).await;
            }
        }
    }
}


pub(super) fn display_name_of(bot: &BotSummary) -> String {
    bot.display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&bot.name)
        .to_owned()
}

pub(super) fn preview_snippet(text: &str) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut clipped: String = single.chars().take(60).collect();
    if single.chars().count() > 60 {
        clipped.push('…');
    }
    clipped
}

fn extract_settled_reply(view: &View, baseline: usize) -> (String, Option<String>, bool) {
    let slice = view.session.items.get(baseline..).unwrap_or_default();
    let mut texts = Vec::new();
    let mut thoughts = 0usize;
    let mut tools = 0usize;
    let mut stopped = view.session.outcome.as_deref() == Some("stopped");

    for item in slice {
        match item {
            DisplayItem::Assistant { text, .. } => {
                if text.trim_end().ends_with("[已中止]") {
                    stopped = true;
                }
                if !text.trim().is_empty() {
                    texts.push(text.clone());
                }
            }
            DisplayItem::ReasoningSummary { .. } => thoughts += 1,
            DisplayItem::Tool { .. } => tools += 1,
            DisplayItem::User { .. } => {}
        }
    }
    let trace = if thoughts > 0 || tools > 0 {
        let mut parts = Vec::new();
        if thoughts > 0 {
            parts.push(format!("思考 {thoughts} 次"));
        }
        if tools > 0 {
            parts.push(format!("共 {tools} 次工具"));
        }
        Some(parts.join(" · "))
    } else {
        None
    };
    (texts.join("\n\n"), trace, stopped)
}
