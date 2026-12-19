//! 群聊多 Bot 协作编排器：
//! - 负责用户 @路由/回复路由、异步 `assign_task` / `ask_bot` / `finish_task` / `post_update` / `relay_group`；
//! - 每个成员使用独立持久化 `Worker`/`LiveSession`，仅投递 `last_seen_seq` 后的增量群消息以稳固 KV Cache；
//! - 严格执行自呼/环路/重复任务/自动回合上限/暂停主权，并推送实时多 Bot 流式状态至前端与 `AgentBus`。
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, RwLock, broadcast};

use crate::agent_bus::{BusEnvelope, BusTarget};
use crate::daemon::SessionManager;
use crate::group_store::{
    self, BotRef, GroupCreateRequest, GroupCycleState, GroupMessage, GroupRecord, GroupSummary,
    GroupUpdateRequest, GroupView, MemberLiveState,
};
use crate::protocol::{BotGroupArgs, BotGroupHandler, BotSummary, GroupCollabArgs, GroupCollabHandler};

mod runtime;
mod tools;

use runtime::{display_name_of, preview_snippet};

const MAX_COLLAB_DEPTH: usize = 16;
const MAX_RELAY_DEPTH: u8 = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GroupPushEvent {
    GroupsListChanged {
        groups: Vec<GroupSummary>,
    },
    GroupSnapshot {
        group_id: String,
        view: GroupView,
    },
    GroupCreated {
        view: GroupView,
        by_bot: bool,
    },
    MemberStream {
        group_id: String,
        member: MemberLiveState,
    },
}

#[derive(Clone, Debug)]
struct QueuedTurn {
    cycle_id: u64,
    trigger_summary: String,
    automatic: bool,
    ancestry: Vec<String>,
    reply_to_bot: Option<BotRef>,
    task_id: Option<String>,
    relay_depth: u8,
    multi_mention_siblings: Vec<String>,
}

#[derive(Clone, Debug)]
struct PostTurnWake {
    target: BotRef,
    reason: String,
    task_id: Option<String>,
    ancestry: Vec<String>,
    relay_depth: u8,
}

struct ActiveTurnContext {
    cycle_id: u64,
    ancestry: Vec<String>,
    relay_depth: u8,
    multi_mention_siblings: Vec<String>,
    pending_wakes: Vec<PostTurnWake>,
}

struct MemberQueueState {
    running: bool,
    pending: VecDeque<QueuedTurn>,
    cancel_generation: u64,
    stop_notify: Arc<Notify>,
    live: MemberLiveState,
}

impl MemberQueueState {
    fn new(bot_key: String) -> Self {
        Self {
            running: false,
            pending: VecDeque::new(),
            cancel_generation: 0,
            stop_notify: Arc::new(Notify::new()),
            live: MemberLiveState {
                bot_key,
                ..Default::default()
            },
        }
    }

    fn reset_live_buffers(&mut self, running: bool, queued: usize) {
        self.live.running = running;
        self.live.queued = queued;
        self.live.partial_text.clear();
        self.live.partial_reasoning.clear();
        self.live.active_tools.clear();
    }

    fn cancel_and_reset(&mut self) -> MemberLiveState {
        self.cancel_generation = self.cancel_generation.saturating_add(1);
        self.pending.clear();
        self.reset_live_buffers(false, 0);
        self.stop_notify.notify_waiters();
        self.live.clone()
    }
}

fn reset_cycle_round(cycle: &mut GroupCycleState, bump_cycle: bool, limit_id: String) {
    if bump_cycle {
        cycle.cycle_id = cycle.cycle_id.saturating_add(1);
    }
    cycle.auto_rounds_used = 0;
    cycle.limited = false;
    cycle.round_limit_id = limit_id;
}

struct GroupCollabBridge {
    orch: Arc<GroupOrchestrator>,
    group_id: String,
    bot_key: String,
}

impl GroupCollabHandler for GroupCollabBridge {
    fn invoke(&self, args: GroupCollabArgs) -> BoxFuture<'static, Result<Value, String>> {
        let orch = self.orch.clone();
        let gid = self.group_id.clone();
        let bk = self.bot_key.clone();
        Box::pin(async move { orch.handle_collab_tool(&gid, &bk, args).await })
    }
}

struct BotGroupBridge {
    orch: Arc<GroupOrchestrator>,
    caller_bot: Option<BotRef>,
}

impl BotGroupHandler for BotGroupBridge {
    fn invoke(&self, args: BotGroupArgs) -> BoxFuture<'static, Result<Value, String>> {
        let orch = self.orch.clone();
        let caller = self.caller_bot.clone();
        Box::pin(async move { orch.handle_bot_group_tool(caller.as_ref(), args).await })
    }
}

pub struct GroupOrchestrator {
    groups_root: PathBuf,
    default_workspace: PathBuf,
    manager: OnceLock<Weak<SessionManager>>,
    group_locks: RwLock<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    member_sessions: Mutex<HashMap<(String, String), String>>,
    member_queues: Mutex<HashMap<(String, String), MemberQueueState>>,
    active_turns: Mutex<HashMap<(String, String), ActiveTurnContext>>,
    events_tx: broadcast::Sender<GroupPushEvent>,
}

fn non_empty<'a>(raw: Option<&'a str>, msg: &str) -> Result<&'a str, String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| msg.into())
}

fn normalize_bot_ref(mut r: BotRef) -> BotRef {
    r.scope = if r.scope.trim() == "project" { "project" } else { "global" }.into();
    r.name = r.name.trim().to_owned();
    r
}

impl GroupOrchestrator {
    pub fn new(groups_root: PathBuf, default_workspace: PathBuf) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        Self {
            groups_root,
            default_workspace,
            manager: OnceLock::new(),
            group_locks: RwLock::new(HashMap::new()),
            member_sessions: Mutex::new(HashMap::new()),
            member_queues: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            events_tx,
        }
    }

    pub fn bind_manager(&self, mgr: Weak<SessionManager>) {
        let _ = self.manager.set(mgr);
    }

    fn require_manager(&self) -> Result<Arc<SessionManager>, String> {
        self.manager
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "守护进程尚未初始化".to_owned())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GroupPushEvent> {
        self.events_tx.subscribe()
    }

    pub fn bot_group_handler(
        self: &Arc<Self>,
        caller_bot: Option<BotRef>,
    ) -> Arc<dyn BotGroupHandler> {
        Arc::new(BotGroupBridge {
            orch: self.clone(),
            caller_bot,
        })
    }

    fn group_mutation_json(&self, g: &GroupRecord, flag: &str, extra: Option<(&str, Value)>) -> Value {
        let mut obj = serde_json::Map::from_iter([
            (flag.into(), json!(true)),
            ("group_id".into(), json!(g.id)),
            ("name".into(), json!(g.name)),
            ("coordinator".into(), json!(self.bot_display_label(&g.coordinator))),
            ("members".into(), json!(g.members.iter().map(|m| self.bot_display_label(m)).collect::<Vec<_>>())),
            ("auto_round_limit".into(), json!(g.auto_round_limit)),
        ]);
        if let Some((k, v)) = extra {
            obj.insert(k.into(), v);
        }
        Value::Object(obj)
    }

    async fn group_lock(&self, group_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        if let Some(lock) = self.group_locks.read().await.get(group_id).cloned() {
            return lock;
        }
        let mut guard = self.group_locks.write().await;
        guard
            .entry(group_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn lookup_bot(&self, r: &BotRef) -> Result<BotSummary, String> {
        let found = ziagent_harness::agents::get_bot_on_disk(
            &self.default_workspace,
            &r.scope,
            &r.name,
        )?;
        found
            .map(|(b, _)| b)
            .ok_or_else(|| format!("Bot「{}:{}」尚未在设置中注册", r.scope, r.name))
    }

    fn bot_display_label(&self, r: &BotRef) -> String {
        if let Ok(Some((b, _))) =
            ziagent_harness::agents::get_bot_on_disk(&self.default_workspace, &r.scope, &r.name)
        {
            return display_name_of(&b);
        }
        r.name.clone()
    }

    fn active_members_for(&self, group_id: &str) -> Vec<MemberLiveState> {
        let guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<MemberLiveState> = guard
            .iter()
            .filter(|((gid, _), st)| gid == group_id && (st.running || st.queued_count() > 0))
            .map(|(_, st)| st.live.clone())
            .collect();
        out.sort_by(|a, b| a.bot_key.cmp(&b.bot_key));
        out
    }

    pub fn list_group_summaries(&self) -> Result<Vec<GroupSummary>, String> {
        let records = group_store::list_groups(&self.groups_root)?;
        let queue_guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(records.len());
        for group in records {
            let cycle = group_store::load_cycle(&self.groups_root, &group.id).unwrap_or_default();
            let tasks = group_store::load_tasks(&self.groups_root, &group.id).unwrap_or_default();
            let open_tasks = tasks.iter().filter(|t| t.status == "open").count();
            let active_count = queue_guard
                .iter()
                .filter(|((gid, _), st)| gid == &group.id && (st.running || st.queued_count() > 0))
                .count();
            out.push(GroupSummary {
                auto_rounds_used: cycle.auto_rounds_used,
                limited: cycle.limited,
                active_count,
                open_tasks,
                group,
            });
        }
        Ok(out)
    }

    pub fn get_group_view(&self, group_id: &str) -> Result<GroupView, String> {
        let group = group_store::load_group(&self.groups_root, group_id)?;
        let messages = group_store::load_messages(&self.groups_root, group_id)?;
        let tasks = group_store::load_tasks(&self.groups_root, group_id)?;
        let cycle = group_store::load_cycle(&self.groups_root, group_id)?;
        let active_members = self.active_members_for(group_id);
        Ok(GroupView {
            group,
            messages,
            tasks,
            cycle,
            active_members,
        })
    }

    fn emit_list_changed(&self) {
        if let Ok(groups) = self.list_group_summaries() {
            let _ = self
                .events_tx
                .send(GroupPushEvent::GroupsListChanged { groups });
        }
    }

    fn emit_snapshot(&self, group_id: &str) {
        if let Ok(view) = self.get_group_view(group_id) {
            let _ = self.events_tx.send(GroupPushEvent::GroupSnapshot {
                group_id: group_id.to_owned(),
                view,
            });
        }
        self.emit_list_changed();
    }

    fn emit_member_stream(&self, group_id: &str, member: MemberLiveState) {
        let _ = self.events_tx.send(GroupPushEvent::MemberStream {
            group_id: group_id.to_owned(),
            member,
        });
    }

    pub fn evict_member_session_by_sid(&self, sid: &str) {
        let mut guard = self.member_sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| v != sid);
    }

    pub async fn create_group(&self, req: GroupCreateRequest) -> Result<GroupView, String> {
        let name = req.name.trim().to_owned();
        if name.is_empty() {
            return Err("群聊名称不能为空".into());
        }
        let members = group_store::normalize_unique_members(req.members)?;
        for m in &members {
            self.lookup_bot(m)?;
        }
        let coordinator = normalize_bot_ref(req.coordinator);
        if !members.iter().any(|m| m.key() == coordinator.key()) {
            return Err("统筹 Bot 必须是群成员之一".into());
        }
        let default_limit = ziagent_harness::agents::get_bot_settings()
            .map(|s| s.default_group_round_limit)
            .unwrap_or(8);
        let auto_round_limit = req.auto_round_limit.unwrap_or(default_limit).clamp(2, 999);
        let now = group_store::now_ms();
        let short_id = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("grp_{}", &short_id[..12]);
        let workspace = req
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(ref ws) = workspace {
            let p = PathBuf::from(ws);
            if !p.is_absolute() {
                return Err("群聊共享工作区路径必须是绝对路径".into());
            }
            std::fs::create_dir_all(&p)
                .map_err(|e| format!("无法初始化群聊工作区 {}：{e}", p.display()))?;
        }
        let mut record = GroupRecord {
            id: id.clone(),
            name,
            members,
            coordinator: coordinator.clone(),
            auto_round_limit,
            paused: false,
            created_at_ms: now,
            updated_at_ms: now,
            topic_epoch: 1,
            last_message_preview: None,
            last_sender_name: None,
            waiting_for_user: false,
            workspace,
        };
        let coord_label = self.bot_display_label(&coordinator);
        group_store::save_group(&self.groups_root, &record)?;
        group_store::save_tasks(&self.groups_root, &id, &[])?;
        group_store::save_cycle(&self.groups_root, &id, &GroupCycleState::default())?;
        self.append_system_notice(
            &mut record,
            format!("已建立群聊，由「{coord_label}」担任统筹，可直接提问或 @ 任意成员协同工作。"),
            0,
            now,
        )?;
        self.emit_snapshot(&id);
        self.get_group_view(&id)
    }

    pub async fn update_group(
        &self,
        group_id: &str,
        patch: GroupUpdateRequest,
    ) -> Result<GroupView, String> {
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let prev_members: HashSet<String> = group.members.iter().map(BotRef::key).collect();

        if let Some(name) = patch.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err("群聊名称不能为空".into());
            }
            group.name = trimmed.to_owned();
        }
        if let Some(raw_members) = patch.members {
            let members = group_store::normalize_unique_members(raw_members)?;
            for m in &members {
                self.lookup_bot(m)?;
            }
            group.members = members;
        }
        if let Some(coord) = patch.coordinator {
            let coord = normalize_bot_ref(coord);
            if !group.members.iter().any(|m| m.key() == coord.key()) {
                return Err("统筹 Bot 必须在当前群成员列表中".into());
            }
            group.coordinator = coord;
        } else if !group.members.iter().any(|m| m.key() == group.coordinator.key()) {
            group.coordinator = group.members[0].clone();
        }
        if let Some(limit) = patch.auto_round_limit {
            group.auto_round_limit = limit.clamp(2, 999);
        }
        if let Some(ws_raw) = patch.workspace {
            let trimmed = ws_raw.trim();
            if trimmed.is_empty() {
                group.workspace = None;
            } else {
                let p = PathBuf::from(trimmed);
                if !p.is_absolute() {
                    return Err("群聊共享工作区路径必须是绝对路径".into());
                }
                std::fs::create_dir_all(&p)
                    .map_err(|e| format!("无法初始化群聊工作区 {}：{e}", p.display()))?;
                group.workspace = Some(trimmed.to_owned());
            }
        }
        group.updated_at_ms = group_store::now_ms();
        group_store::save_group(&self.groups_root, &group)?;

        // 成员变动时重开已有成员会话，确保系统静态前缀中的群成员列表准确同步
        let next_members: HashSet<String> = group.members.iter().map(BotRef::key).collect();
        if prev_members != next_members {
            self.close_group_member_sessions(group_id).await;
        }
        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    pub async fn delete_group(&self, group_id: &str) -> Result<bool, String> {
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        self.cancel_all_group_queues(group_id).await;
        self.close_group_member_sessions(group_id).await;
        let deleted = group_store::delete_group_dir(&self.groups_root, group_id)?;
        if deleted {
            self.emit_list_changed();
        }
        Ok(deleted)
    }

    pub async fn send_group_message(
        self: &Arc<Self>,
        group_id: &str,
        text: String,
        explicit_mentions: Vec<BotRef>,
        reply_to_id: Option<String>,
    ) -> Result<GroupView, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("消息内容不能为空".into());
        }

        // 支持直接用文字「暂停」「继续」控制群暂停开关
        let lowered = trimmed.to_ascii_lowercase();
        let is_resume_cmd = matches!(trimmed, "继续" | "/resume" | "resume")
            || trimmed.starts_with("继续")
            || lowered.starts_with("/resume")
            || lowered.starts_with("resume");
        if explicit_mentions.is_empty() && reply_to_id.is_none() {
            if matches!(trimmed, "暂停" | "/pause" | "pause") {
                return self.set_group_paused(group_id, true).await;
            }
            if matches!(trimmed, "继续" | "/resume" | "resume") {
                return self.set_group_paused(group_id, false).await;
            }
        }
        // v16: 带提及或附加内容的「继续…」也要先清暂停旗——旧逻辑只认精确匹配，
        // 带 @ 的继续以普通消息发出却不清 paused，群永远卡在暂停态。
        if is_resume_cmd {
            let _ = self.set_group_paused(group_id, false).await;
        }

        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let messages = group_store::load_messages(&self.groups_root, group_id)?;
        let mut cycle = group_store::load_cycle(&self.groups_root, group_id)?;

        // 解析 @提及 与引用目标
        let resolved_mentions = self.resolve_mentions(&group, trimmed, explicit_mentions);
        let reply_bot = reply_to_id.as_deref().and_then(|rid| {
            messages
                .iter()
                .find(|m| m.id == rid)
                .and_then(|m| m.sender_bot.clone())
                .filter(|b| group.members.iter().any(|m| m.key() == b.key()))
        });

        let targets: Vec<BotRef> = if !resolved_mentions.is_empty() {
            resolved_mentions.clone()
        } else if let Some(rb) = reply_bot {
            vec![rb]
        } else {
            vec![group.coordinator.clone()]
        };

        // 开启新用户周期并清零自动来回计数器
        let next_cid = cycle.cycle_id.saturating_add(1);
        reset_cycle_round(&mut cycle, true, format!("rl_{next_cid}"));
        group.waiting_for_user = false;
        group.updated_at_ms = group_store::now_ms();
        group.last_sender_name = Some("你".into());
        group.last_message_preview = Some(preview_snippet(trimmed));

        let mut msg = GroupMessage {
            mentions: resolved_mentions,
            reply_to_id,
            ..GroupMessage::build("user", None, "你", "chat", trimmed, cycle.cycle_id, group.updated_at_ms)
        };
        group_store::append_message(&self.groups_root, group_id, &mut msg)?;
        group_store::save_cycle(&self.groups_root, group_id, &cycle)?;
        group_store::save_group(&self.groups_root, &group)?;

        let multi_siblings: Vec<String> = if targets.len() > 1 {
            targets.iter().map(BotRef::key).collect()
        } else {
            Vec::new()
        };
        for target in targets {
            let reason = if multi_siblings.is_empty() {
                if target.key() == group.coordinator.key() && msg.mentions.is_empty() {
                    "用户在群内发送了新消息，请由你统筹处理：简单问题直接回答，需分工则用 group_collab(assign_task) 派发任务。".to_owned()
                } else {
                    "用户在群内 @ 或回复了你，请直接回答你的部分。".to_owned()
                }
            } else {
                "用户同时 @ 了多位成员，请仅回答与你职责相关的内容，切勿重复分派或催促其他已被 @ 的成员。".to_owned()
            };
            self.enqueue_member_turn(
                group_id,
                target,
                QueuedTurn {
                    cycle_id: cycle.cycle_id,
                    trigger_summary: reason,
                    automatic: false,
                    ancestry: Vec::new(),
                    reply_to_bot: None,
                    task_id: None,
                    relay_depth: 0,
                    multi_mention_siblings: multi_siblings.clone(),
                },
            );
        }

        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    pub async fn set_group_paused(&self, group_id: &str, paused: bool) -> Result<GroupView, String> {
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let cycle = group_store::load_cycle(&self.groups_root, group_id)?;
        if group.paused != paused {
            let now = group_store::now_ms();
            group.paused = paused;
            group.waiting_for_user = paused;
            group.updated_at_ms = now;
            let notice_text = if paused {
                "已暂停群聊自动协作（各 Bot 不会继续自动来回，等待你的指令）。"
            } else {
                "已恢复群聊自动协作。"
            };
            self.append_system_notice(&mut group, notice_text, cycle.cycle_id, now)?;
        }
        if paused {
            self.cancel_all_group_queues(group_id).await;
        }
        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    pub async fn continue_group_rounds(
        self: &Arc<Self>,
        group_id: &str,
        new_limit: Option<u32>,
    ) -> Result<GroupView, String> {
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let mut cycle = group_store::load_cycle(&self.groups_root, group_id)?;
        if let Some(lim) = new_limit {
            group.auto_round_limit = lim.clamp(2, 999);
        }
        let now = group_store::now_ms();
        group.paused = false;
        group.waiting_for_user = false;
        group.updated_at_ms = now;
        let rid = format!("rl_{}_{}", cycle.cycle_id, now);
        reset_cycle_round(&mut cycle, false, rid);

        let notice_text = format!("已继续自动协作（上限 {} 次来回）。", group.auto_round_limit);
        group_store::save_cycle(&self.groups_root, group_id, &cycle)?;
        self.append_system_notice(&mut group, notice_text, cycle.cycle_id, now)?;

        // 唤醒统筹继续未完成任务
        let tasks = group_store::load_tasks(&self.groups_root, group_id)?;
        if tasks.iter().any(|t| t.status == "open") {
            let coord = group.coordinator.clone();
            self.enqueue_auto_turn(
                group_id, coord, cycle.cycle_id,
                "用户已批准继续自动回合，请根据当前未结项任务继续推进或汇总。".into(),
                Vec::new(), None, None, 0,
            );
        }

        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    pub async fn stop_group_member(&self, group_id: &str, bot_key: &str) -> Result<GroupView, String> {
        let stop_info = {
            let mut guard = self.member_queues.lock().unwrap_or_else(|e| e.into_inner());
            guard.get_mut(&(group_id.to_owned(), bot_key.to_owned())).map(MemberQueueState::cancel_and_reset)
        };
        if let Some(live) = stop_info {
            self.emit_member_stream(group_id, live);
        }
        let sid = {
            let guard = self.member_sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.get(&(group_id.to_owned(), bot_key.to_owned())).cloned()
        };
        if let Some(sid) = sid {
            self.cancel_member_sessions([sid]).await;
        }
        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    pub async fn clear_group_history(&self, group_id: &str) -> Result<GroupView, String> {
        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        self.cancel_all_group_queues(group_id).await;
        self.close_group_member_sessions(group_id).await;

        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let now = group_store::now_ms();
        group.topic_epoch = group.topic_epoch.saturating_add(1);
        group.paused = false;
        group.waiting_for_user = false;
        group.updated_at_ms = now;
        group_store::clear_messages_file(&self.groups_root, group_id)?;
        group_store::save_tasks(&self.groups_root, group_id, &[])?;
        group_store::save_cycle(&self.groups_root, group_id, &GroupCycleState::default())?;
        self.append_system_notice(&mut group, "已开启新话题，历史消息与任务板已清空。", 0, now)?;
        self.emit_snapshot(group_id);
        self.get_group_view(group_id)
    }

    /// 显式跨群消息转发 / 协作触发（由用户转发或 Bot `relay_group` 工具调用）。
    pub async fn relay_between_groups(
        self: &Arc<Self>,
        from_group_id: &str,
        to_group_target: &str,
        text: String,
        from_label: Option<String>,
        relay_depth: u8,
    ) -> Result<Value, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("跨群交互内容不能为空".into());
        }
        if relay_depth >= MAX_RELAY_DEPTH {
            return Err(format!("跨群协作深度已达上限（{MAX_RELAY_DEPTH} 层），已阻止循环转发"));
        }
        let source_group = group_store::load_group(&self.groups_root, from_group_id)?;
        let target_group = self.resolve_group_target(to_group_target)?;
        if target_group.id == source_group.id {
            return Err("不能向当前同一个群聊发起跨群转发".into());
        }

        // 先在目标群加锁落盘与入队
        let lock = self.group_lock(&target_group.id).await;
        let _guard = lock.lock().await;
        let mut target = group_store::load_group(&self.groups_root, &target_group.id)?;
        let mut cycle = group_store::load_cycle(&self.groups_root, &target.id)?;
        let next_cid = cycle.cycle_id.saturating_add(1);
        reset_cycle_round(&mut cycle, true, format!("rl_relay_{next_cid}"));

        let now = group_store::now_ms();
        let label = from_label.unwrap_or_else(|| format!("来自群「{}」", source_group.name));
        let mut msg = GroupMessage {
            source_group_id: Some(source_group.id.clone()),
            source_group_name: Some(source_group.name.clone()),
            ..GroupMessage::build("group", None, label.clone(), "cross_group", trimmed, cycle.cycle_id, now)
        };
        target.updated_at_ms = now;
        target.last_sender_name = Some(label.clone());
        target.last_message_preview = Some(preview_snippet(trimmed));
        group_store::append_message(&self.groups_root, &target.id, &mut msg)?;
        group_store::save_cycle(&self.groups_root, &target.id, &cycle)?;
        group_store::save_group(&self.groups_root, &target)?;

        // 同步向 AgentBus 发布跨群审计事件
        if let Ok(mgr) = self.require_manager() {
            let _ = mgr
                .send_bus_envelope(BusEnvelope {
                    id: String::new(),
                    from_session: format!("group:{}", source_group.id),
                    from_handle: source_group.name.clone(),
                    target: BusTarget::Topic {
                        topic: format!("group:{}", target.id),
                    },
                    kind: ziagent_harness::agent_comms::EnvelopeKind::Handoff,
                    urgent: false,
                    summary: trimmed.to_owned(),
                    refs: Vec::new(),
                    proof: ziagent_harness::agent_comms::ProofStatus::Unverified,
                    created_at_ms: now,
                })
                .await;
        }

        let woke = !target.paused;
        if woke {
            let coord = target.coordinator.clone();
            self.enqueue_auto_turn(
                &target.id, coord, cycle.cycle_id,
                format!(
                    "收到来自群聊「{}」(ID: {}) 的跨群协作消息，请统筹响应；如需向原群回复结果，可调用 group_collab(action=\"relay_group\", group=\"{}\", summary=...)。",
                    source_group.name, source_group.id, source_group.id
                ),
                Vec::new(), None, None, relay_depth.saturating_add(1),
            );
        }
        drop(_guard);
        self.emit_snapshot(&target.id);

        Ok(json!({
            "relayed": true,
            "target_group_id": target.id,
            "target_group_name": target.name,
            "woke_coordinator": woke,
            "message_seq": msg.seq,
        }))
    }

}

impl MemberQueueState {
    fn queued_count(&self) -> usize {
        self.pending.len()
    }
}

