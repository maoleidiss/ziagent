//! 个人智能 6 专属工具桥接：直连现有 `SessionManager` / `BotStore` / `GroupOrchestrator` / `ScheduleHub` / `AgentBus` / `PersonalSpace`。
use std::sync::{Arc, Weak};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use ziagent_harness::agents::BotUpsertRequest;
use ziagent_harness::personal_companion::{
    CompanionTurnSnapshot, DelegateTaskAction, DelegateTaskArgs, InspectSessionsAction,
    InspectSessionsArgs, ManageSchedulesAction, ManageSchedulesArgs, PersonalCompanionHandler,
    PersonalMemoryAction, PersonalMemoryArgs, PersonalMomentsAction, PersonalMomentsArgs,
    PersonalNotesAction, PersonalNotesArgs, ScheduleToolHandler,
};
use ziagent_harness::usage::{local_parts_from_ms, now_ms};

use crate::daemon::SessionManager;
use crate::protocol::{
    ClientKind, Command, CommandRequest, DisplayItem, EntrypointKind, EntrypointProfile, InputMode,
};
use crate::scheduler::{ScheduleTarget, ScheduleTrigger, ScheduleUpsertRequest};

use super::{DelegationRecord, PersonalSpace, new_id};

enum ScheduleTargetRef {
    Hub(Weak<crate::scheduler::ScheduleHub>),
    LazyManager(Weak<SessionManager>),
}

pub struct ScheduleToolBridgeImpl {
    target: ScheduleTargetRef,
}

impl ScheduleToolBridgeImpl {
    pub fn new(hub: Weak<crate::scheduler::ScheduleHub>) -> Arc<Self> {
        Arc::new(Self {
            target: ScheduleTargetRef::Hub(hub),
        })
    }

    pub fn new_lazy(manager: Weak<SessionManager>) -> Arc<Self> {
        Arc::new(Self {
            target: ScheduleTargetRef::LazyManager(manager),
        })
    }
}

impl ScheduleToolHandler for ScheduleToolBridgeImpl {
    fn manage_schedules(
        &self,
        args: ManageSchedulesArgs,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let hub_opt = match &self.target {
            ScheduleTargetRef::Hub(h) => h.upgrade(),
            ScheduleTargetRef::LazyManager(m) => m.upgrade().map(|mgr| mgr.schedules().clone()),
        };
        Box::pin(async move {
            let hub = hub_opt.ok_or_else(|| "定时任务调度器尚未启动或已关闭".to_owned())?;
            run_manage_schedules(hub, args).await
        })
    }
}

pub struct PersonalCompanionBridgeImpl {
    manager: Weak<SessionManager>,
    space: Arc<PersonalSpace>,
    companion_session_id: std::sync::RwLock<Option<String>>,
}

impl PersonalCompanionBridgeImpl {
    pub fn new(manager: Weak<SessionManager>, space: Arc<PersonalSpace>) -> Arc<Self> {
        Arc::new(Self {
            manager,
            space,
            companion_session_id: std::sync::RwLock::new(None),
        })
    }

    pub fn set_companion_session_id(&self, sid: String) {
        *self
            .companion_session_id
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(sid);
    }

    fn companion_sid(&self) -> Option<String> {
        self.companion_session_id
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl PersonalCompanionHandler for PersonalCompanionBridgeImpl {
    fn delegate_task(&self, args: DelegateTaskArgs) -> BoxFuture<'static, Result<Value, String>> {
        let mgr_weak = self.manager.clone();
        let space = self.space.clone();
        let companion_sid = self.companion_sid();
        Box::pin(async move {
            let mgr = mgr_weak
                .upgrade()
                .ok_or_else(|| "后端 SessionManager 已关闭".to_owned())?;
            match args.action {
                DelegateTaskAction::ListBots => {
                    let bots = mgr.list_bots(None)?;
                    let delegations = space.list_delegations(false);
                    Ok(json!({
                        "bots": bots,
                        "delegations": delegations,
                    }))
                }
                DelegateTaskAction::Status => {
                    if let Some(id) = args.delegation_id.as_deref() {
                        let rec = space
                            .get_delegation(id)
                            .ok_or_else(|| format!("未找到委派任务：{id}"))?;
                        Ok(json!({ "delegation": rec }))
                    } else {
                        Ok(json!({ "delegations": space.list_delegations(false) }))
                    }
                }
                DelegateTaskAction::Steer => {
                    let id = args
                        .delegation_id
                        .as_deref()
                        .ok_or("steer 需要提供 delegation_id")?;
                    let msg = args
                        .message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("steer 需要提供 message")?;
                    let rec = space
                        .get_delegation(id)
                        .ok_or_else(|| format!("未找到委派任务：{id}"))?;
                    let sid = rec
                        .bot_session_id
                        .as_deref()
                        .ok_or("该委派任务暂无活动 Bot 会话")?;
                    dispatch_text_submit(
                        &mgr,
                        sid,
                        EntrypointKind::MobileMuse,
                        new_id("steer"),
                        msg.to_owned(),
                        InputMode::Steer,
                    )
                    .await?;
                    Ok(json!({ "steered": true, "delegation_id": id }))
                }
                DelegateTaskAction::Cancel => {
                    let id = args
                        .delegation_id
                        .as_deref()
                        .ok_or("cancel 需要提供 delegation_id")?;
                    let mut rec = space
                        .get_delegation(id)
                        .ok_or_else(|| format!("未找到委派任务：{id}"))?;
                    if let Some(sid) = rec.bot_session_id.as_deref() {
                        let _ = mgr
                            .dispatch(
                                sid,
                                CommandRequest {
                                    request_id: None,
                                    command: Command::Cancel,
                                },
                            )
                            .await;
                    }
                    rec.status = "cancelled".to_owned();
                    rec.summary = args.message.or_else(|| Some("用户取消了委派任务".into()));
                    rec.updated_at_ms = now_ms();
                    rec.completed_at_ms = Some(rec.updated_at_ms);
                    space.upsert_delegation(rec.clone());
                    Ok(json!({ "cancelled": true, "delegation": rec }))
                }
                DelegateTaskAction::CreateAndDispatch => {
                    let spec = args
                        .create_bot
                        .ok_or("create_and_dispatch 必须提供 create_bot 参数")?;
                    let slug = sanitize_bot_slug(&spec.name);
                    if slug.is_empty() {
                        return Err("create_bot.name 不能为空".into());
                    }
                    let req = BotUpsertRequest {
                        scope: "global".to_owned(),
                        name: slug.clone(),
                        display_name: spec.display_name.clone(),
                        tagline: spec.description.clone(),
                        role_prompt: Some(
                            spec.instructions
                                .clone()
                                .unwrap_or_else(|| {
                                    "高效完成委派任务，结束后清晰简洁地总结交付物与核验结果。".into()
                                }),
                        ),
                        skills: if spec.skills.is_empty() {
                            None
                        } else {
                            Some(spec.skills)
                        },
                        model: spec.model,
                        effort: spec.effort,
                        default_workspace: spec.workspace,
                        ..Default::default()
                    };
                    let created = mgr.upsert_bot(req)?;
                    dispatch_to_persistent_bot(
                        mgr,
                        space,
                        companion_sid,
                        created.scope,
                        created.name,
                        created
                            .display_name
                            .unwrap_or_else(|| slug),
                        args.title,
                        args.instructions,
                        true,
                    )
                    .await
                }
                DelegateTaskAction::Dispatch => {
                    if let Some(group_id) = args.group_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        let prompt = args
                            .instructions
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or("dispatch 需要提供 instructions")?;
                        let view = mgr
                            .groups()
                            .send_group_message(group_id, prompt.to_owned(), Vec::new(), None)
                            .await?;
                        let ts = now_ms();
                        let rec = DelegationRecord {
                            id: new_id("del"),
                            bot_scope: "group".to_owned(),
                            bot_name: group_id.to_owned(),
                            bot_display_name: view.group.name.clone(),
                            group_id: Some(group_id.to_owned()),
                            bot_session_id: None,
                            title: args.title.unwrap_or_else(|| format!("群聊协作 · {}", view.group.name)),
                            instructions: prompt.to_owned(),
                            status: "running".to_owned(),
                            summary: None,
                            created_at_ms: ts,
                            updated_at_ms: ts,
                            completed_at_ms: None,
                        };
                        space.upsert_delegation(rec.clone());
                        return Ok(json!({ "queued": true, "delegation": rec }));
                    }
                    let target = args
                        .bot
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("dispatch 需要指定 bot 或 group_id")?;
                    let bots = mgr.list_bots(None)?;
                    let matched = bots
                        .into_iter()
                        .find(|b| {
                            format!("{}:{}", b.scope, b.name).eq_ignore_ascii_case(target)
                                || b.name.eq_ignore_ascii_case(target)
                                || b.display_name
                                    .as_deref()
                                    .is_some_and(|d| d.eq_ignore_ascii_case(target))
                        })
                        .ok_or_else(|| {
                            format!(
                                "未找到名为 `{target}` 的 Bot；可先调用 list_bots，或用 create_and_dispatch 自动新建一个专项 Bot"
                            )
                        })?;
                    let display = matched
                        .display_name
                        .clone()
                        .unwrap_or_else(|| matched.name.clone());
                    dispatch_to_persistent_bot(
                        mgr,
                        space,
                        companion_sid,
                        matched.scope,
                        matched.name,
                        display,
                        args.title,
                        args.instructions,
                        false,
                    )
                    .await
                }
            }
        })
    }

    fn inspect_sessions(
        &self,
        args: InspectSessionsArgs,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let mgr_weak = self.manager.clone();
        Box::pin(async move {
            let mgr = mgr_weak
                .upgrade()
                .ok_or_else(|| "后端 SessionManager 已关闭".to_owned())?;
            let limit = args.limit.unwrap_or(10).clamp(1, 30);
            match args.action {
                InspectSessionsAction::List => {
                    let catalog = mgr.catalog(None).await?;
                    let open: Vec<Value> = catalog
                        .open
                        .into_iter()
                        .take(limit)
                        .map(|s| {
                            json!({
                                "session_id": s.session_id,
                                "title": s.title,
                                "name": s.name,
                                "workspace": s.workspace,
                                "busy": s.busy,
                                "model": s.model,
                                "todo_done": s.todo_done,
                                "todo_total": s.todo_total,
                                "active_agents": s.active_agents,
                            })
                        })
                        .collect();
                    Ok(json!({ "open_sessions": open }))
                }
                InspectSessionsAction::PeekSummary => {
                    let sid = args
                        .session_id
                        .as_deref()
                        .ok_or("peek_summary 需要提供 session_id")?;
                    let rx = mgr.subscribe(sid).await?;
                    let view = rx.borrow().clone();
                    let recent: Vec<Value> = view
                        .session
                        .items
                        .iter()
                        .rev()
                        .take(limit.min(8))
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|item| match item {
                            DisplayItem::User { text, .. } => {
                                json!({"role": "user", "preview": clip(text, 240)})
                            }
                            DisplayItem::Assistant { text, .. } => {
                                json!({"role": "assistant", "preview": clip(text, 320)})
                            }
                            DisplayItem::Tool { name, is_error, result, .. } => json!({
                                "role": "tool",
                                "name": name,
                                "is_error": is_error,
                                "preview": result.as_deref().map(|r| clip(r, 160)),
                            }),
                            DisplayItem::ReasoningSummary { text, .. } => {
                                json!({"role": "reasoning", "preview": clip(text, 160)})
                            }
                        })
                        .collect();
                    Ok(json!({
                        "session_id": sid,
                        "title": view.session.session_title,
                        "busy": view.session.busy,
                        "activity": view.session.activity,
                        "recent_items": recent,
                    }))
                }
                InspectSessionsAction::Steer => {
                    let sid = args.session_id.as_deref().ok_or("steer 需要提供 session_id")?;
                    let msg = args
                        .message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("steer 需要提供 message")?;
                    dispatch_text_submit(
                        &mgr,
                        sid,
                        EntrypointKind::MobileMuse,
                        new_id("psteer"),
                        msg.to_owned(),
                        InputMode::Steer,
                    )
                    .await?;
                    Ok(json!({ "steered": true, "session_id": sid }))
                }
                InspectSessionsAction::Stop => {
                    let sid = args.session_id.as_deref().ok_or("stop 需要提供 session_id")?;
                    let _ = mgr
                        .dispatch(
                            sid,
                            CommandRequest {
                                request_id: None,
                                command: Command::Cancel,
                            },
                        )
                        .await?;
                    Ok(json!({ "stopped": true, "session_id": sid }))
                }
            }
        })
    }

    fn personal_moments(
        &self,
        args: PersonalMomentsArgs,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let space = self.space.clone();
        Box::pin(async move {
            let limit = args.limit.unwrap_or(10).clamp(1, 30);
            match args.action {
                PersonalMomentsAction::Recent => {
                    let posts = space.list_moments(None, args.tag.as_deref(), limit);
                    Ok(json!({ "posts": posts }))
                }
                PersonalMomentsAction::Search => {
                    let posts = space.list_moments(args.query.as_deref(), args.tag.as_deref(), limit);
                    Ok(json!({ "posts": posts }))
                }
                PersonalMomentsAction::Get => {
                    let id = args.post_id.as_deref().ok_or("get 需要提供 post_id")?;
                    let post = space
                        .get_moment(id)
                        .ok_or_else(|| format!("未找到动态：{id}"))?;
                    Ok(json!({ "post": post }))
                }
                PersonalMomentsAction::AddTags => {
                    let id = args.post_id.as_deref().ok_or("add_tags 需要提供 post_id")?;
                    let post = space.add_moment_tags(id, &args.tags, "pc_companion")?;
                    Ok(json!({ "post": post }))
                }
                PersonalMomentsAction::Comment => {
                    let id = args.post_id.as_deref().ok_or("comment 需要提供 post_id")?;
                    let text = args.text.ok_or("comment 需要提供 text")?;
                    let reply = space.append_moment_reply(
                        id,
                        "ai",
                        "ZiAgent",
                        text,
                        None,
                        "pc_companion",
                        None,
                    )?;
                    Ok(json!({ "reply": reply }))
                }
            }
        })
    }

    fn personal_notes(&self, args: PersonalNotesArgs) -> BoxFuture<'static, Result<Value, String>> {
        let space = self.space.clone();
        Box::pin(async move {
            let limit = args.limit.unwrap_or(15).clamp(1, 50);
            match args.action {
                PersonalNotesAction::List => {
                    let tag = args.tags.first().map(String::as_str);
                    let notes = space.list_notes(None, tag, args.category.as_deref(), limit);
                    Ok(json!({ "notes": notes }))
                }
                PersonalNotesAction::Search => {
                    let tag = args.tags.first().map(String::as_str);
                    let notes =
                        space.list_notes(args.query.as_deref(), tag, args.category.as_deref(), limit);
                    Ok(json!({ "notes": notes }))
                }
                PersonalNotesAction::Get => {
                    let id = args.note_id.as_deref().ok_or("get 需要提供 note_id")?;
                    let note = space
                        .get_note(id)
                        .ok_or_else(|| format!("未找到笔记：{id}"))?;
                    Ok(json!({ "note": note }))
                }
                PersonalNotesAction::Create => {
                    let body = args.body.unwrap_or_default();
                    let note = space.upsert_note(
                        None,
                        args.title,
                        body,
                        args.category,
                        args.tags,
                        Vec::new(),
                        args.pinned,
                        "pc_companion",
                    )?;
                    Ok(json!({ "note": note }))
                }
                PersonalNotesAction::Append => {
                    let id = args.note_id.as_deref().ok_or("append 需要提供 note_id")?;
                    let body = args.body.as_deref().ok_or("append 需要提供 body")?;
                    let note = space.append_note_body(id, body, "pc_companion")?;
                    Ok(json!({ "note": note }))
                }
                PersonalNotesAction::UpdateTags => {
                    let id = args.note_id.as_deref().ok_or("update_tags 需要提供 note_id")?;
                    let existing = space
                        .get_note(id)
                        .ok_or_else(|| format!("未找到笔记：{id}"))?;
                    let note = space.upsert_note(
                        Some(existing.id),
                        Some(existing.title),
                        existing.body,
                        args.category.or(Some(existing.category)),
                        if args.tags.is_empty() { existing.tags } else { args.tags },
                        existing.media,
                        Some(existing.pinned),
                        "pc_companion",
                    )?;
                    Ok(json!({ "note": note }))
                }
                PersonalNotesAction::TogglePin => {
                    let id = args.note_id.as_deref().ok_or("toggle_pin 需要提供 note_id")?;
                    let existing = space
                        .get_note(id)
                        .ok_or_else(|| format!("未找到笔记：{id}"))?;
                    let next_pin = args.pinned.unwrap_or(!existing.pinned);
                    let note = space.upsert_note(
                        Some(existing.id),
                        Some(existing.title),
                        existing.body,
                        Some(existing.category),
                        existing.tags,
                        existing.media,
                        Some(next_pin),
                        "pc_companion",
                    )?;
                    Ok(json!({ "note": note }))
                }
            }
        })
    }

    fn manage_schedules(
        &self,
        args: ManageSchedulesArgs,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let mgr_weak = self.manager.clone();
        Box::pin(async move {
            let mgr = mgr_weak
                .upgrade()
                .ok_or_else(|| "后端 SessionManager 已关闭".to_owned())?;
            let hub = mgr.schedules().clone();
            run_manage_schedules(hub, args).await
        })
    }

    fn personal_memory(
        &self,
        args: PersonalMemoryArgs,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let space = self.space.clone();
        Box::pin(async move {
            let limit = args.limit.unwrap_or(12).clamp(1, 50);
            match args.action {
                PersonalMemoryAction::Recall => {
                    let life = space.recall_memories(args.query.as_deref(), limit);
                    let user_mem = ziagent_harness::list_global_user_memory(
                        args.query.as_deref().unwrap_or(""),
                        limit,
                    )
                    .unwrap_or_default();
                    Ok(json!({ "life_memories": life, "user_memories": user_mem }))
                }
                PersonalMemoryAction::Save => {
                    let fact = args.fact.as_deref().ok_or("save 需要提供 fact")?;
                    let cat = args.category.as_deref().unwrap_or("life");
                    let (rec, outcome) = space.upsert_memory_smart(cat, fact, "companion_chat")?;
                    let outcome_str = match outcome {
                        super::MemoryUpsertOutcome::Added => "added",
                        super::MemoryUpsertOutcome::Updated => "updated",
                        super::MemoryUpsertOutcome::Unchanged => "unchanged",
                    };
                    Ok(json!({ "memory": rec, "outcome": outcome_str }))
                }
                PersonalMemoryAction::Update => {
                    let id = args.memory_id.as_deref().ok_or("update 需要提供 memory_id")?;
                    let fact = args.fact.as_deref().ok_or("update 需要提供 fact")?;
                    let rec = space.update_memory(
                        id,
                        args.category.as_deref(),
                        fact,
                        "companion_chat",
                    )?;
                    Ok(json!({ "memory": rec, "outcome": "updated" }))
                }
                PersonalMemoryAction::Forget => {
                    let id = args.memory_id.as_deref().ok_or("forget 需要提供 memory_id")?;
                    let removed = space.forget_memory(id);
                    Ok(json!({ "forgotten": removed, "memory_id": id }))
                }
            }
        })
    }

    fn dynamic_context_snapshot(&self) -> Option<String> {
        let now = now_ms();
        let parts = local_parts_from_ms(now);
        let period = match parts.hour {
            0..=4 => "深夜",
            5..=8 => "清晨",
            9..=11 => "上午",
            12..=13 => "中午",
            14..=17 => "下午",
            18..=21 => "晚上",
            _ => "夜里",
        };
        let weekday = match parts.weekday_mon0 {
            0 => "周一",
            1 => "周二",
            2 => "周三",
            3 => "周四",
            4 => "周五",
            5 => "周六",
            _ => "周日",
        };
        // 量化至 15 分钟时间窗，消除每分钟动态尾注文本抖动（保 KV Cache 稳定同时保留完整时段感知）。
        let bucket_min = (parts.minute / 15) * 15;
        let mut lines = vec![format!(
            "[Live Personal Context] Local time: {:04}-{:02}-{:02} ~{:02}:{:02} ({weekday} · {period})",
            parts.year, parts.month, parts.day, parts.hour, bucket_min
        )];
        let prof = self.space.profile();
        let cname = self.space.effective_companion_name();
        let style_desc = match prof.companion_style.as_str() {
            "calm_chief" => "沉稳冷静的贴心大管家：克制笃定、条理分明、温和可靠、少废话",
            "lively_muse" => "元气敏锐的创意搭子：轻快灵动、接梗快、有好奇心、不油腻",
            "custom" => "完全遵循下方自定义 Soul 设定",
            _ => "贴心损友 / 毒舌搭子：熟人局松弛感、偶尔嘴欠吐槽、关键时刻极度靠谱",
        };
        let mut id_parts = vec![format!("name={cname}"), format!("style={style_desc}")];
        if !prof.companion_soul.trim().is_empty() {
            id_parts.push(format!("soul={}", clip(&prof.companion_soul, 360)));
        }
        if !prof.nickname.trim().is_empty() && prof.nickname.trim() != "我" {
            id_parts.push(format!("user_nickname={}", clip(&prof.nickname, 32)));
        }
        if !prof.bio.trim().is_empty() {
            id_parts.push(format!("user_bio={}", clip(&prof.bio, 120)));
        }
        lines.push(format!("[Companion Identity] {}", id_parts.join(" | ")));
        let last = self.space.last_chat_at_ms();
        if last > 0 && now > last {
            let mins = (now - last) / 60_000;
            if mins >= 60 {
                lines.push(format!("Idle since last turn: ~{}h", mins / 60));
            } else if mins >= 10 {
                lines.push(format!("Idle since last turn: ~{}m", (mins / 10) * 10));
            }
        }
        self.space.touch_chat_activity();

        let active_del = self.space.list_delegations(true);
        if !active_del.is_empty() {
            let summary = active_del
                .iter()
                .take(4)
                .map(|d| format!("{}→{}({})", d.id, d.bot_display_name, d.title))
                .collect::<Vec<_>>()
                .join("; ");
            lines.push(format!("Active delegated Bot tasks: {summary}"));
        }

        let recent_moments = self.space.list_moments(None, None, 3);
        if !recent_moments.is_empty() {
            let summary = recent_moments
                .iter()
                .map(|p| format!("[{}] {}", p.id, clip(&p.text, 48)))
                .collect::<Vec<_>>()
                .join(" | ");
            lines.push(format!("Recent Moments: {summary}"));
        }

        let recent_notes = self.space.list_notes(None, None, None, 3);
        if !recent_notes.is_empty() {
            let summary = recent_notes
                .iter()
                .map(|n| format!("[{}] {}", n.id, clip(&n.title, 32)))
                .collect::<Vec<_>>()
                .join(" | ");
            lines.push(format!("Recent Notes: {summary}"));
        }

        let memories = self.space.recall_prompt_memories(12, 2);
        if !memories.is_empty() {
            let summary = memories
                .iter()
                .map(|m| format!("[{}|{}] {}", m.id, m.category, clip(&m.fact, 68)))
                .collect::<Vec<_>>()
                .join("; ");
            lines.push(format!("Life memories: {summary}"));
        }

        if let Ok(Value::Object(map)) = ziagent_harness::list_global_user_memory("", 4)
            && let Some(items) = map.get("records").and_then(|v| v.as_array())
            && !items.is_empty()
        {
            let global_summary: Vec<String> = items
                .iter()
                .filter_map(|r| {
                    let k = r.get("key")?.as_str()?;
                    let v = r.get("value")?.as_str()?;
                    Some(format!("[{k}] {}", clip(v, 56)))
                })
                .collect();
            if !global_summary.is_empty() {
                lines.push(format!("Global user preferences: {}", global_summary.join("; ")));
            }
        }

        lines.push("Voice anchor: honor [Companion Identity], match user energy, zero客服腔/舞台括号.".to_owned());
        Some(lines.join("\n"))
    }

    fn on_compaction_snapshot(&self, summary: &str) {
        let trimmed = summary.trim();
        if trimmed.is_empty() {
            return;
        }
        let digest = clip(trimmed, 240);
        let _ = self
            .space
            .save_memory("context_digest", &digest, "compaction_distill");
    }

    fn on_turn_settled(&self, snapshot: CompanionTurnSnapshot) {
        super::memory_auto::schedule_turn_memory_distill(
            self.space.clone(),
            self.manager.clone(),
            snapshot,
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_to_persistent_bot(
    mgr: Arc<SessionManager>,
    space: Arc<PersonalSpace>,
    companion_sid: Option<String>,
    scope: String,
    name: String,
    display_name: String,
    title: Option<String>,
    instructions: Option<String>,
    auto_created: bool,
) -> Result<Value, String> {
    let prompt = instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("委派任务必须提供 instructions")?
        .to_owned();
    let task_title = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| clip(&prompt, 36));
    let (summary, _bot) = mgr
        .open_bot_session(&scope, &name, false, ClientKind::MobileBotAdmin)
        .await?;
    let bot_sid = summary.session_id.clone();
    let delegation_id = new_id("del");
    let ts = now_ms();
    let rec = DelegationRecord {
        id: delegation_id.clone(),
        bot_scope: scope.clone(),
        bot_name: name.clone(),
        bot_display_name: display_name.clone(),
        group_id: None,
        bot_session_id: Some(bot_sid.clone()),
        title: task_title.clone(),
        instructions: prompt.clone(),
        status: "running".to_owned(),
        summary: None,
        created_at_ms: ts,
        updated_at_ms: ts,
        completed_at_ms: None,
    };
    space.upsert_delegation(rec.clone());
    space.set_status(
        "delegating",
        &format!("委托 {display_name} · {}", clip(&task_title, 24)),
        "focused",
    );

    let _ = mgr
        .send_bus_envelope(crate::agent_bus::BusEnvelope {
            id: String::new(),
            from_session: companion_sid.clone().unwrap_or_else(|| "personal_companion".into()),
            from_handle: "personal_companion".into(),
            target: crate::agent_bus::BusTarget::Bot {
                name: name.clone(),
                scope: scope.clone(),
            },
            kind: ziagent_harness::agent_comms::EnvelopeKind::Directive,
            urgent: false,
            summary: prompt.clone(),
            refs: vec![delegation_id.clone()],
            proof: ziagent_harness::agent_comms::ProofStatus::Unverified,
            created_at_ms: ts,
        })
        .await;

    let before_items = mgr
        .subscribe(&bot_sid)
        .await
        .map(|rx| rx.borrow().session.items.len())
        .unwrap_or(0);
    dispatch_text_submit(
        &mgr,
        &bot_sid,
        EntrypointKind::MobileBotAdmin,
        format!("del_{delegation_id}"),
        prompt,
        InputMode::Queue,
    )
    .await?;

    // 异步监听 Bot 完工并通过 AgentBus + <delegation_report> 回调唤醒个人智能
    if let Ok(mut rx) = mgr.subscribe(&bot_sid).await {
        let mgr_bg = mgr.clone();
        let space_bg = space.clone();
        let mut rec_bg = rec.clone();
        tokio::spawn(async move {
            let mut saw_busy = rx.borrow().session.busy;
            loop {
                let (busy, closed, err, last_reply) = {
                    let v = rx.borrow_and_update();
                    let reply = v
                        .session
                        .items
                        .iter()
                        .skip(before_items)
                        .rev()
                        .find_map(|i| match i {
                            DisplayItem::Assistant { text, .. } if !text.trim().is_empty() => {
                                Some(text.clone())
                            }
                            _ => None,
                        });
                    (v.session.busy, v.closed, v.error.clone(), reply)
                };
                if busy {
                    saw_busy = true;
                }
                if closed || (!busy && (saw_busy || last_reply.is_some() || err.is_some())) {
                    let finished_ms = now_ms();
                    rec_bg.status = if err.is_some() { "failed" } else { "done" }.to_owned();
                    rec_bg.summary = Some(
                        err.clone()
                            .or(last_reply)
                            .unwrap_or_else(|| "Bot 已完成该任务".into()),
                    );
                    rec_bg.updated_at_ms = finished_ms;
                    rec_bg.completed_at_ms = Some(finished_ms);
                    space_bg.upsert_delegation(rec_bg.clone());
                    let remaining = space_bg.list_delegations(true).len();
                    if remaining == 0 {
                        let idle_label = space_bg.idle_status_label();
                        space_bg.set_status("idle", &idle_label, "neutral");
                    }
                    if let Some(csid) = companion_sid.as_deref() {
                        let report = format!(
                            "<delegation_report id=\"{}\" bot=\"{}\" status=\"{}\" title=\"{}\">\n{}\n</delegation_report>\n请用自然活人的语气向用户清晰转述这次委派的结果，让用户一眼明白干了什么、成了没成。",
                            rec_bg.id,
                            rec_bg.bot_display_name,
                            rec_bg.status,
                            rec_bg.title,
                            clip(rec_bg.summary.as_deref().unwrap_or(""), 1800)
                        );
                        let _ = dispatch_text_submit(
                            &mgr_bg,
                            csid,
                            EntrypointKind::MobileMuse,
                            format!("delrep_{}", rec_bg.id),
                            report,
                            InputMode::Queue,
                        )
                        .await;
                    }
                    break;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    Ok(json!({
        "queued": true,
        "auto_created_bot": auto_created,
        "delegation": rec,
    }))
}

async fn dispatch_text_submit(
    mgr: &SessionManager,
    sid: &str,
    kind: EntrypointKind,
    request_id: String,
    text: String,
    mode: InputMode,
) -> Result<(), String> {
    let _ = mgr
        .dispatch_from(
            sid,
            Some(EntrypointProfile::remote(kind)),
            CommandRequest {
                request_id: Some(request_id),
                command: Command::Submit {
                    text,
                    images: Vec::new(),
                    attachments: Vec::new(),
                    effort: None,
                    mode,
                },
            },
        )
        .await?;
    Ok(())
}

fn sanitize_bot_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').chars().take(36).collect()
}

fn clip(s: &str, max_chars: usize) -> String {
    let clean = s.trim();
    if clean.chars().count() <= max_chars {
        clean.to_owned()
    } else {
        let mut head: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        head.push('…');
        head
    }
}

async fn run_manage_schedules(
    hub: Arc<crate::scheduler::ScheduleHub>,
    args: ManageSchedulesArgs,
) -> Result<Value, String> {
    match args.action {
        ManageSchedulesAction::List => Ok(json!({ "jobs": hub.list_jobs().await })),
        ManageSchedulesAction::Create | ManageSchedulesAction::Update => {
            let is_update = args.action == ManageSchedulesAction::Update;
            let existing = if let Some(id) = args.job_id.as_deref() {
                hub.list_jobs().await.into_iter().find(|j| j.id == id)
            } else {
                None
            };
            if is_update && existing.is_none() {
                return Err("update 需要提供有效的 job_id".into());
            }
            let trigger: ScheduleTrigger = match args.trigger {
                Some(v) => serde_json::from_value(v)
                    .map_err(|e| format!("trigger 参数格式无效：{e}"))?,
                None => existing
                    .as_ref()
                    .map(|j| j.trigger.clone())
                    .ok_or("create 需要提供 trigger")?,
            };
            let target: ScheduleTarget = match args.target {
                Some(v) => serde_json::from_value(v)
                    .map_err(|e| format!("target 参数格式无效：{e}"))?,
                None => existing
                    .as_ref()
                    .map(|j| j.target.clone())
                    .unwrap_or_default(),
            };
            let req = ScheduleUpsertRequest {
                id: args.job_id.or_else(|| existing.as_ref().map(|j| j.id.clone())),
                name: args
                    .name
                    .or_else(|| existing.as_ref().map(|j| j.name.clone()))
                    .unwrap_or_else(|| "定时任务".into()),
                project: existing.as_ref().map(|j| j.project.clone()),
                workspace: args
                    .workspace
                    .or_else(|| existing.as_ref().map(|j| j.workspace.clone())),
                enabled: Some(args.enabled.unwrap_or(true)),
                color: Some(
                    existing
                        .as_ref()
                        .map(|j| j.color.clone())
                        .unwrap_or_else(|| "green".into()),
                ),
                trigger,
                prompt: args
                    .prompt
                    .or_else(|| existing.as_ref().map(|j| j.prompt.clone()))
                    .ok_or("需要提供 prompt")?,
                target,
                model: existing.as_ref().and_then(|j| j.model.clone()),
                effort: existing.as_ref().and_then(|j| j.effort.clone()),
                run_budget: existing.as_ref().and_then(|j| j.run_budget.clone()),
                light: args.light.or_else(|| existing.as_ref().map(|j| j.light)),
                misfire_policy: Some(
                    existing
                        .as_ref()
                        .map(|j| j.misfire_policy)
                        .unwrap_or_default(),
                ),
            };
            Ok(json!({ "job": hub.create_or_update(req).await? }))
        }
        ManageSchedulesAction::Toggle => {
            let id = args.job_id.as_deref().ok_or("toggle 需要提供 job_id")?;
            let enabled = args.enabled.ok_or("toggle 需要提供 enabled")?;
            Ok(json!({ "job": hub.toggle_job(id, enabled).await? }))
        }
        ManageSchedulesAction::Delete => {
            let id = args.job_id.as_deref().ok_or("delete 需要提供 job_id")?;
            Ok(json!({ "deleted": hub.delete_job(id).await?, "job_id": id }))
        }
        ManageSchedulesAction::RunNow => {
            let id = args.job_id.as_deref().ok_or("run_now 需要提供 job_id")?;
            Ok(json!({ "run": hub.run_now(id).await? }))
        }
        ManageSchedulesAction::History => {
            let id = args.job_id.as_deref().ok_or("history 需要提供 job_id")?;
            Ok(json!({ "runs": hub.get_runs(id, args.limit.unwrap_or(10)).await }))
        }
    }
}
