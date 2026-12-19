//! 纯 Serde 会话日志持久化、旧 `ziagent-session/4` 兼容恢复与崩溃 CallMark 标记。

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tracing::{error, info};
use ziagent_core::conversation::pairing::placed;
use ziagent_core::conversation::{Aside, AsideId, Author, CallRef, ChangeRecord, Entry};
use ziagent_core::message::{CallId, ToolCall};
use ziagent_core::tool::{ToolResult, ToolResultContext};
use ziagent_memory::{Repair, SESSION, Session, SessionError, Store, Writer};

use crate::agent::{
    Agent, AgentId, Conversation, LiveAgents, Notice, ReasoningSetting, Spawned, SpawnedBy,
    SystemPrompt,
};
use crate::store::{Entity, EntityStore};

pub const IDENTITY_KEY: &str = "ziagent.session_identity";
pub const CALL_MARK: &str = "ziagent.call";

/// 持久会话身份。目录移动/重开不改 ID。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionIdentity {
    pub schema_version: u32,
    pub id: String,
}

impl Default for SessionIdentity {
    fn default() -> Self {
        Self {
            schema_version: 1,
            id: uuid::Uuid::new_v4().to_string(),
        }
    }
}

impl SessionIdentity {
    pub fn read(session: &Session) -> Result<Self, SessionError> {
        Self::read_or_with(session, None)
    }

    pub fn read_or_with(session: &Session, preferred_id: Option<&str>) -> Result<Self, SessionError> {
        let Some(value) = session
            .saved
            .get(IDENTITY_KEY)
            .or_else(|| session.saved.get("ziagent_runtime::session_log::SessionIdentity"))
        else {
            let id = preferred_id
                .map(str::trim)
                .filter(|s| uuid::Uuid::parse_str(s).is_ok())
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            return Ok(Self { schema_version: 1, id });
        };
        let identity: Self =
            serde_json::from_value(value.clone()).map_err(|error| SessionError::Record {
                log: SESSION.into(),
                line: 0,
                why: format!("会话身份无效：{error}"),
            })?;
        if identity.schema_version != 1 || uuid::Uuid::parse_str(&identity.id).is_err() {
            return Err(SessionError::Record {
                log: SESSION.into(),
                line: 0,
                why: "会话身份版本或 ID 无效；拒绝生成新身份覆盖旧会话".into(),
            });
        }
        Ok(identity)
    }
}

#[derive(Clone)]
pub struct SessionStore(pub Arc<dyn Store>);

impl SessionStore {
    pub fn new(store: impl Store) -> Self {
        Self(Arc::new(store))
    }
}

#[derive(Clone, Default)]
pub struct SessionLog(pub(crate) Writer);

impl SessionLog {
    pub fn event_revision(&self) -> u64 {
        self.0.event_revision()
    }

    pub fn read_events(
        &self,
        session_id: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ziagent_core::execution::EventPage, SessionError> {
        self.0.read_events(session_id, after, limit)
    }

    pub fn command_receipt(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> Result<Option<serde_json::Value>, SessionError> {
        self.0.command_receipt(session_id, request_id)
    }

    pub fn export_agent(&self, store: Arc<dyn Store>, name: &str) -> Result<(), SessionError> {
        self.0.export_log(store, name)
    }

    pub fn import_agent(
        &self,
        store: &dyn Store,
        name: &str,
        parent: &str,
    ) -> Result<ziagent_memory::SavedAgent, SessionError> {
        self.0.import_log(store, name, name, Some(parent))
    }

    pub fn save_agent(
        &self,
        name: &str,
        conversation: &mut ziagent_core::conversation::Conversation,
    ) -> Result<(), SessionError> {
        self.0.save(name, conversation);
        self.0.flush()
    }

    pub fn flush(&self) -> Result<(), SessionError> {
        self.0.flush()
    }

    pub fn has_written(&self) -> bool {
        self.0.has_written()
    }

    pub fn fail(&self, why: impl Into<String>) {
        self.0.fail(why);
    }

    pub fn failure(&self) -> Option<String> {
        self.0.failure()
    }

    pub fn writer(&self) -> &Writer {
        &self.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct SessionRestored {
    pub repairs: Vec<Repair>,
}

pub(crate) struct OpenedSession(pub(crate) Session);

#[derive(Clone, Debug)]
pub struct ConversationChanged {
    pub agent: Entity,
    pub change: ChangeRecord,
}

#[derive(Clone, Debug)]
pub enum Interrupted {
    Started,
    Settled(ToolResult, ToolResultContext),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum CallMark {
    Started {
        call: CallId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<CallRef>,
    },
    Settled {
        call: CallId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<CallRef>,
        result: ToolResult,
        #[serde(default, skip_serializing_if = "ToolResultContext::is_empty")]
        facts: ToolResultContext,
    },
}

impl CallMark {
    fn call(&self) -> &CallId {
        match self {
            Self::Started { call, .. } | Self::Settled { call, .. } => call,
        }
    }

    fn at(&self) -> Option<CallRef> {
        match self {
            Self::Started { at, .. } | Self::Settled { at, .. } => *at,
        }
    }
}

fn marks(conversation: &ziagent_core::conversation::Conversation) -> Vec<(AsideId, CallMark)> {
    conversation
        .asides()
        .filter_map(|(id, aside)| Some((id, aside.read(CALL_MARK)?)))
        .collect()
}

fn marked<'m>(
    calls: &[(CallRef, ToolCall)],
    marks: &'m [(AsideId, CallMark)],
) -> Vec<Option<&'m (AsideId, CallMark)>> {
    let calls: Vec<_> = calls.iter().map(|(at, call)| (*at, &call.id)).collect();
    let marks: Vec<_> = marks
        .iter()
        .map(|mark| (mark.1.call(), mark.1.at(), mark))
        .collect();
    placed(&calls, &marks)
}

pub fn mark_started(
    conversation: &mut ziagent_core::conversation::Conversation,
    (call, at): (&CallId, CallRef),
) {
    let after = conversation.entries().next_back().map(|entry| entry.id);
    let mark = CallMark::Started {
        call: call.clone(),
        at: Some(at),
    };
    let value = serde_json::to_value(mark).unwrap_or_default();
    let aside = Aside::new(CALL_MARK, Author::ziagent(), value).after(after);
    let had = marks(conversation)
        .into_iter()
        .find(|(_, mark)| mark.at() == Some(at));
    if let Some((id, _)) = had {
        conversation.replace_aside(id, aside);
    } else {
        conversation.add_aside(aside);
    }
}

pub fn mark_settled(
    conversation: &mut ziagent_core::conversation::Conversation,
    (call, at): (&CallId, CallRef),
    result: &ToolResult,
    facts: impl FnOnce() -> ToolResultContext,
) {
    let had = marks(conversation)
        .into_iter()
        .find(|(_, mark)| mark.at() == Some(at));
    if matches!(had, Some((_, CallMark::Settled { .. }))) {
        return;
    }
    let mark = CallMark::Settled {
        call: call.clone(),
        at: Some(at),
        result: result.clone(),
        facts: facts(),
    };
    let value = serde_json::to_value(mark).unwrap_or_default();
    match had {
        Some((id, _)) => {
            if let Some(aside) = conversation.aside(id).cloned() {
                conversation.replace_aside(id, Aside { value, ..aside });
            }
        }
        None => {
            let after = conversation.entries().next_back().map(|entry| entry.id);
            conversation.add_aside(Aside::new(CALL_MARK, Author::ziagent(), value).after(after));
        }
    }
}

pub fn commit_results(
    conversation: &mut ziagent_core::conversation::Conversation,
    results: impl Into<Entry>,
) {
    conversation.push(results.into());
    let pending = conversation.pending_calls();
    let marks = marks(conversation);
    let owed = marked(&pending, &marks);
    let owed: Vec<AsideId> = owed.into_iter().flatten().map(|(id, _)| *id).collect();
    for (id, _) in marks {
        if !owed.contains(&id) {
            conversation.remove_aside(id);
        }
    }
}

/// 恢复检查挂起的工具调用及其持久化中断状态。
pub fn inspect_interrupted(
    conversation: &mut ziagent_core::conversation::Conversation,
) -> Vec<(CallRef, ToolCall, Option<Interrupted>)> {
    let pending = conversation.pending_calls();
    let marks = marks(conversation);
    let owed = marked(&pending, &marks);
    for (id, _) in &marks {
        if !owed.iter().flatten().any(|(owed, _)| owed == id) {
            conversation.remove_aside(*id);
        }
    }
    pending
        .into_iter()
        .zip(owed)
        .map(|((at, call), mark)| {
            let interrupted = mark.map(|(_, m)| match m {
                CallMark::Started { .. } => Interrupted::Started,
                CallMark::Settled { result, facts, .. } => {
                    Interrupted::Settled(result.clone(), facts.clone())
                }
            });
            (at, call, interrupted)
        })
        .collect()
}

/// 打开会话存储并预读（尚不启动写入，直到 `restore_session` 完成所有注册类型恢复）。
pub fn open_session(store: &mut EntityStore, backing: Arc<dyn Store>) -> Result<(), SessionError> {
    open_session_with_id(store, backing, None)
}

/// 打开会话存储并在全新会话缺失身份时优先采用传入的规范 UUID（对齐目录名与 KV Cache 键）。
pub fn open_session_with_id(
    store: &mut EntityStore,
    backing: Arc<dyn Store>,
    preferred_id: Option<&str>,
) -> Result<(), SessionError> {
    let (writer, session) = Writer::open(backing.clone())?;
    store.insert_resource_clean(SessionIdentity::read_or_with(&session, preferred_id)?);
    store.insert_resource(SessionStore(backing));
    store.insert_resource(SessionLog(writer));
    store.insert_resource(OpenedSession(session));
    Ok(())
}

/// 从已打开的 `ziagent-session/4` 恢复所有会话级资源与 Agent，返回恢复提示列表。
pub fn restore_session(store: &mut EntityStore) -> Vec<Notice> {
    let Some(OpenedSession(session)) = store.remove_resource::<OpenedSession>() else {
        return Vec::new();
    };
    let Some(log) = store.get_resource::<SessionLog>().cloned() else {
        return Vec::new();
    };
    let Session {
        agents,
        saved: state,
        repairs,
        ..
    } = session;
    let mut notices: Vec<Notice> = repairs
        .iter()
        .map(|r| Notice::warn(None, format!("While resuming the session: {r}.")))
        .collect();

    // 恢复会话级持久化资源
    for (key, value) in &state {
        if key == IDENTITY_KEY || key == "ziagent_runtime::session_log::SessionIdentity" {
            continue;
        }
        if let Some(codec) = store.codec_for_key(key) {
            let des = codec.deserialize_resource;
            if let Err(err) = des(store, value) {
                let why = format!("无法恢复 resource `{key}`：{err}；已停止，保留原状态");
                log.fail(why.clone());
                notices.push(Notice::error(None, why));
            }
        } else {
            info!("kept saved resource `{key}` unread: no plugin saves it in this build");
            store.unknown_session_saved.insert(key.clone(), value.clone());
        }
    }

    // 恢复所有 Agent 及组件
    let mut id_to_entity: HashMap<String, Entity> = HashMap::new();
    let mut links: Vec<(Entity, Option<String>)> = Vec::new();
    for saved_agent in agents {
        let entity = store.spawn();
        store.newly_spawned.remove(&entity);
        let id = AgentId(saved_agent.id);
        store.insert_clean(entity, Agent);
        store.insert_clean(entity, id.clone());
        store.insert_clean(entity, Conversation(saved_agent.conversation));
        store.insert_clean(entity, ReasoningSetting::default());
        store.insert_clean(entity, SystemPrompt::default());

        for (key, value) in &saved_agent.saved {
            if let Some(codec) = store.codec_for_key(key) {
                let des = codec.deserialize_entity;
                if let Err(err) = des(store, entity, value) {
                    let why = format!("无法恢复 component `{key}`：{err}；已停止，保留原状态");
                    log.fail(why.clone());
                    notices.push(Notice::error(None, why));
                }
            } else {
                info!("kept saved component `{key}` unread: no plugin saves it in this build");
                store
                    .unknown_entity_saved
                    .entry(entity)
                    .or_default()
                    .insert(key.clone(), value.clone());
            }
        }

        store.resource_mut::<LiveAgents>().0.push(entity);
        id_to_entity.insert(id.0, entity);
        links.push((entity, saved_agent.parent));
    }

    for (child, parent) in links {
        if let Some(parent_entity) = parent.as_deref().and_then(|p| id_to_entity.get(p).copied()) {
            store.insert_clean(child, SpawnedBy::new(parent_entity));
            if let Some(spawned) = store.get_mut_untracked::<Spawned>(parent_entity) {
                spawned.0.push(child);
            } else {
                store.insert_clean(parent_entity, Spawned(vec![child]));
            }
        }
    }

    log.0.start();
    if let Some(identity) = store.get_resource::<SessionIdentity>() {
        match serde_json::to_value(identity) {
            Ok(value) => log.0.save_value(SESSION, IDENTITY_KEY, Some(value), true),
            Err(err) => log.fail(format!("无法保存会话身份：{err}")),
        }
    }
    store.insert_resource(SessionRestored { repairs });
    notices
}

/// 将单条对话的未保存变更刷入 `SessionLog`。
pub fn save_conversation(
    log: &SessionLog,
    agent: Entity,
    id: &AgentId,
    conversation: &mut Conversation,
) -> Vec<ConversationChanged> {
    let saved = log.0.save(&id.0, conversation);
    saved
        .into_iter()
        .map(|change| ConversationChanged { agent, change })
        .collect()
}

/// 立刻将特定 Agent 的指定已注册组件保存进 JSONL（用于派发前持久化所有权）。
pub fn save_component<T: 'static>(store: &EntityStore, entity: Entity) {
    let (Some(id), Some(log), Some(codec)) = (
        store.get::<AgentId>(entity),
        store.get_resource::<SessionLog>(),
        store.codec_for_type(std::any::TypeId::of::<T>()),
    ) else {
        return;
    };
    if !log.0.is_live() {
        return;
    }
    let name = store.saved_key_name(codec);
    if let Some(res) = (codec.serialize_entity)(store, entity) {
        match res {
            Ok(val) => log.0.save_value(&id.0, name, Some(val), true),
            Err(err) => log.fail(format!("无法保存 {name}：{err}")),
        }
    }
}

/// 将所有脏对话、脏组件、已移除组件和脏会话资源刷盘到 `ziagent-session/4` JSONL。
pub fn flush_session(store: &mut EntityStore) -> Result<Vec<ConversationChanged>, SessionError> {
    let Some(log) = store.get_resource::<SessionLog>().cloned() else {
        return Ok(Vec::new());
    };
    if !log.0.is_live() {
        return Ok(Vec::new());
    }

    let mut committed = Vec::new();
    let agents: Vec<Entity> = store.resource::<LiveAgents>().0.clone();
    for agent in agents {
        let Some(id) = store.get::<AgentId>(agent).cloned() else {
            continue;
        };
        if let Some(conv) = store.get_mut_untracked::<Conversation>(agent)
            && !conv.unsaved().is_empty()
        {
            committed.extend(save_conversation(&log, agent, &id, conv));
        }
    }

    let dirty_comps: Vec<(Entity, std::any::TypeId)> =
        std::mem::take(&mut store.dirty_components).into_iter().collect();
    for (entity, tid) in dirty_comps {
        let Some(id) = store.get::<AgentId>(entity).cloned() else {
            continue;
        };
        let Some(codec) = store.codec_for_type(tid) else {
            continue;
        };
        let starts = !store.newly_spawned.contains(&entity);
        let key = store.saved_key_name(codec).to_owned();
        if let Some(res) = (codec.serialize_entity)(store, entity) {
            match res {
                Ok(val) => log.0.save_value(&id.0, &key, Some(val), starts),
                Err(err) => {
                    let why = format!("无法保存 {key}：{err}");
                    error!("{why}");
                    log.fail(why);
                }
            }
        }
    }

    let removed_comps: Vec<(Entity, std::any::TypeId)> =
        std::mem::take(&mut store.removed_components).into_iter().collect();
    for (entity, tid) in removed_comps {
        let Some(id) = store.get::<AgentId>(entity).cloned() else {
            continue;
        };
        let Some(codec) = store.codec_for_type(tid) else {
            continue;
        };
        let starts = !store.newly_spawned.contains(&entity);
        let key = store.saved_key_name(codec).to_owned();
        log.0.save_value(&id.0, &key, None, starts);
    }

    let dirty_res: Vec<std::any::TypeId> =
        std::mem::take(&mut store.dirty_resources).into_iter().collect();
    for tid in dirty_res {
        let Some(codec) = store.codec_for_type(tid) else {
            continue;
        };
        let key = store.saved_key_name(codec).to_owned();
        if let Some(res) = (codec.serialize_resource)(store) {
            match res {
                Ok(val) => log.0.save_value(SESSION, &key, Some(val), false),
                Err(err) => {
                    let why = format!("无法保存 {key}：{err}");
                    error!("{why}");
                    log.fail(why);
                }
            }
        }
    }

    store.newly_spawned.clear();
    log.flush()?;
    Ok(committed)
}

/// 归档并销毁指定 Agent（保存最终对话后在日志中标记 retired）。
pub fn retire_agent(store: &mut EntityStore, agent: Entity) {
    let Some(id) = store.get::<AgentId>(agent).cloned() else {
        return;
    };
    if let Some(log) = store.get_resource::<SessionLog>().cloned() {
        if let Some(conv) = store.get_mut_untracked::<Conversation>(agent) {
            let _ = save_conversation(&log, agent, &id, conv);
        }
        log.0.retire(&id.0);
        let _ = log.flush();
    }
    if let Some(parent) = store.get::<SpawnedBy>(agent).map(SpawnedBy::parent)
        && let Some(children) = store.get_mut_untracked::<Spawned>(parent)
    {
        children.0.retain(|&c| c != agent);
    }
    store.resource_mut::<LiveAgents>().0.retain(|&e| e != agent);
    crate::cold_offload::prune_agent(store, agent);
    store.despawn(agent);
}
