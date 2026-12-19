//! 个人智能空间（第 3 页个人智能状态/委派 + 第 4 页动态与笔记双端本地同步、增量游标日志、sha256 分片媒体与逐帖 1 分钟回应队列）。
//! 遵循无数据库铁律（`~/.ziagent/personal/` JSONL + 内容寻址 `media/<sha256>` + `thumbs/`）。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};
use ziagent_harness::usage::now_ms;

pub mod companion_bridge;
pub mod memory_auto;
pub mod reactions;
mod storage;

pub use companion_bridge::{PersonalCompanionBridgeImpl, ScheduleToolBridgeImpl};
pub use memory_auto::MemoryUpsertOutcome;
pub use reactions::{PendingReaction, ReactionKind, ReactionWorker};
pub use storage::{classify_category, extract_auto_tags, new_id};
use storage::*;

pub const DEFAULT_SYNC_PAGE_LIMIT: usize = 50;
pub const MAX_SYNC_BATCH_BYTES: usize = 64 * 1024;
pub const MEDIA_CHUNK_MAX_BYTES: usize = 256 * 1024;
pub const MAX_SINGLE_BLOB_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentMedia {
    pub sha256: String,
    /// `image` | `gif` | `video` | `live_photo`
    #[serde(default = "default_media_kind")]
    pub kind: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_sha256: Option<String>,
    #[serde(default)]
    pub has_full_blob: bool,
}

fn default_media_kind() -> String {
    "image".to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentReply {
    pub id: String,
    /// `"user"` | `"ai"`
    pub author_kind: String,
    pub author_name: String,
    pub text: String,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentPost {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub media: Vec<MomentMedia>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub auto_tags: Vec<String>,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub liked: bool,
    #[serde(default)]
    pub replies: Vec<MomentReply>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub rev: u64,
}

fn default_category() -> String {
    "life".to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalNote {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub body: String,
    #[serde(default = "default_note_category")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub auto_tags: Vec<String>,
    #[serde(default)]
    pub media: Vec<MomentMedia>,
    #[serde(default)]
    pub pinned: bool,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub rev: u64,
}

fn default_note_category() -> String {
    "idea".to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifeMemoryRecord {
    pub id: String,
    #[serde(default = "default_category")]
    pub category: String,
    pub fact: String,
    #[serde(default)]
    pub source: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonalProfile {
    #[serde(default = "default_nickname")]
    pub nickname: String,
    #[serde(default)]
    pub bio: String,
    #[serde(default = "default_companion_name")]
    pub companion_name: String,
    #[serde(default = "default_companion_style")]
    pub companion_style: String,
    #[serde(default)]
    pub companion_soul: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_sha256: Option<String>,
    #[serde(default = "default_avatar_scale")]
    pub avatar_scale: f32,
    #[serde(default)]
    pub interest_tags: BTreeMap<String, u32>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

fn default_nickname() -> String {
    "我".to_owned()
}

fn default_companion_name() -> String {
    "ZiAgent".to_owned()
}

fn default_companion_style() -> String {
    "warm_pal".to_owned()
}

fn default_avatar_scale() -> f32 {
    1.0
}

impl Default for PersonalProfile {
    fn default() -> Self {
        Self {
            nickname: default_nickname(),
            bio: String::new(),
            companion_name: default_companion_name(),
            companion_style: default_companion_style(),
            companion_soul: String::new(),
            avatar_sha256: None,
            avatar_scale: default_avatar_scale(),
            interest_tags: BTreeMap::new(),
            updated_at_ms: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegationRecord {
    pub id: String,
    #[serde(default)]
    pub bot_scope: String,
    #[serde(default)]
    pub bot_name: String,
    #[serde(default)]
    pub bot_display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_session_id: Option<String>,
    pub title: String,
    pub instructions: String,
    /// `"running"` | `"done"` | `"failed"` | `"cancelled"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionStatus {
    /// `"idle"` | `"thinking"` | `"delegating"` | `"reading_moment"` | `"replying"`
    pub state: String,
    pub label: String,
    /// `"neutral"` | `"happy"` | `"teasing"` | `"focused"` | `"caring"`
    pub mood: String,
    #[serde(default)]
    pub active_delegations: usize,
    pub updated_at_ms: u64,
}

impl Default for CompanionStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_owned(),
            label: "ziagent".to_owned(),
            mood: "neutral".to_owned(),
            active_delegations: 0,
            updated_at_ms: now_ms(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncOpKind {
    UpsertPost { post: MomentPost },
    DeletePost { post_id: String },
    AppendReply { post_id: String, reply: MomentReply },
    TogglePostLike { post_id: String, liked: bool },
    UpsertPostTags { post_id: String, tags: Vec<String> },
    UpsertNote { note: PersonalNote },
    DeleteNote { note_id: String },
    UpdateProfile { profile: PersonalProfile },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncOp {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub origin_node_id: String,
    #[serde(default)]
    pub origin_seq: u64,
    pub op_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(flatten)]
    pub kind: SyncOpKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncPullResponse {
    pub ops: Vec<SyncOp>,
    pub next_seq: u64,
    pub has_more: bool,
    pub latest_seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncVectorPullResponse {
    pub ops: Vec<SyncOp>,
    pub cursors: BTreeMap<String, u64>,
    pub has_more: bool,
    pub node_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncVectorExchangeResponse {
    pub applied: usize,
    pub deduped: usize,
    pub ops: Vec<SyncOp>,
    pub cursors: BTreeMap<String, u64>,
    pub has_more: bool,
    pub node_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncPushResponse {
    pub applied: usize,
    pub deduped: usize,
    pub latest_seq: u64,
    pub assigned_seqs: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlobPartialOffset {
    pub sha256: String,
    pub received_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlobCheckResult {
    pub present: Vec<String>,
    pub missing: Vec<String>,
    pub partial: Vec<BlobPartialOffset>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlobChunkResult {
    pub sha256: String,
    pub received_bytes: u64,
    pub completed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersonalPushEvent {
    MomentUpserted { post: MomentPost, seq: u64 },
    MomentReplied { post_id: String, reply: MomentReply, seq: u64 },
    NoteUpserted { note: PersonalNote, seq: u64 },
    ProfileUpdated { profile: PersonalProfile, seq: u64 },
    DelegationUpdated { delegation: DelegationRecord },
    CompanionStatusChanged { status: CompanionStatus },
    SyncOpsAvailable { latest_seq: u64 },
}

#[derive(Default)]
struct SpaceState {
    node_id: String,
    posts: HashMap<String, MomentPost>,
    notes: HashMap<String, PersonalNote>,
    memories: HashMap<String, LifeMemoryRecord>,
    delegations: HashMap<String, DelegationRecord>,
    profile: PersonalProfile,
    status: CompanionStatus,
    ops: Vec<SyncOp>,
    seen_op_ids: HashSet<String>,
    origin_cursors: BTreeMap<String, u64>,
    next_seq: u64,
    last_chat_at_ms: u64,
}

pub struct PersonalSpace {
    root: PathBuf,
    state: RwLock<SpaceState>,
    pending_reactions: RwLock<Vec<PendingReaction>>,
    reaction_notify: Arc<Notify>,
    events_tx: broadcast::Sender<PersonalPushEvent>,
}

impl PersonalSpace {
    pub fn open(root: PathBuf) -> Arc<Self> {
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(root.join("media"));
        let _ = fs::create_dir_all(root.join("thumbs"));
        let _ = fs::create_dir_all(root.join("uploads"));
        let mut st = SpaceState::default();
        load_space_state(&root, &mut st);
        let pending = load_pending_reactions(&root);
        let (events_tx, _) = broadcast::channel(128);
        Arc::new(Self {
            root,
            state: RwLock::new(st),
            pending_reactions: RwLock::new(pending),
            reaction_notify: Arc::new(Notify::new()),
            events_tx,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn node_id(&self) -> String {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .node_id
            .clone()
    }

    pub fn origin_cursors(&self) -> BTreeMap<String, u64> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .origin_cursors
            .clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PersonalPushEvent> {
        self.events_tx.subscribe()
    }

    pub fn reaction_notify(&self) -> Arc<Notify> {
        self.reaction_notify.clone()
    }

    pub fn touch_chat_activity(&self) {
        let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
        st.last_chat_at_ms = now_ms();
    }

    pub fn last_chat_at_ms(&self) -> u64 {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .last_chat_at_ms
    }

    pub fn status(&self) -> CompanionStatus {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    pub fn set_status(&self, state_name: &str, label: &str, mood: &str) {
        let next = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            let active = st
                .delegations
                .values()
                .filter(|d| d.status == "running")
                .count();
            st.status = CompanionStatus {
                state: state_name.to_owned(),
                label: label.to_owned(),
                mood: mood.to_owned(),
                active_delegations: active,
                updated_at_ms: now_ms(),
            };
            st.status.clone()
        };
        let _ = self
            .events_tx
            .send(PersonalPushEvent::CompanionStatusChanged { status: next });
    }

    pub fn profile(&self) -> PersonalProfile {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .profile
            .clone()
    }

    pub fn effective_companion_name(&self) -> String {
        let name = self.profile().companion_name;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            "ZiAgent".to_owned()
        } else {
            trimmed.chars().take(24).collect()
        }
    }

    pub fn idle_status_label(&self) -> String {
        let name = self.effective_companion_name();
        if name == "ZiAgent" {
            "ziagent".to_owned()
        } else {
            name
        }
    }

    pub fn update_profile(&self, mut profile: PersonalProfile, device_id: &str) -> PersonalProfile {
        let ts = now_ms();
        profile.updated_at_ms = ts;
        if profile.nickname.trim().is_empty() {
            profile.nickname = default_nickname();
        }
        if profile.companion_name.trim().is_empty() {
            profile.companion_name = default_companion_name();
        } else {
            profile.companion_name = profile.companion_name.trim().chars().take(24).collect();
        }
        if profile.companion_style.trim().is_empty() {
            profile.companion_style = default_companion_style();
        }
        profile.companion_soul = profile.companion_soul.trim().chars().take(600).collect();
        let seq = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            if profile.interest_tags.is_empty() && !st.profile.interest_tags.is_empty() {
                profile.interest_tags = st.profile.interest_tags.clone();
            }
            st.profile = profile.clone();
            persist_profile(&self.root, &st.profile);
            append_op_locked(
                &self.root,
                &mut st,
                new_id("op"),
                device_id.to_owned(),
                ts,
                SyncOpKind::UpdateProfile {
                    profile: profile.clone(),
                },
            )
        };
        let _ = self.events_tx.send(PersonalPushEvent::ProfileUpdated {
            profile: profile.clone(),
            seq,
        });
        profile
    }

    /// 创建或更新动态（绝不修改已有正文；新建动态自动排入独立的 ~1 分钟 AI 回应队列，绝不合并）。
    pub fn create_moment(
        &self,
        id: Option<String>,
        text: String,
        media: Vec<MomentMedia>,
        tags: Vec<String>,
        category: Option<String>,
        device_id: &str,
        reaction_delay_ms: Option<u64>,
    ) -> Result<MomentPost, String> {
        if text.trim().is_empty() && media.is_empty() {
            return Err("动态文字与媒体不能同时为空".into());
        }
        let ts = now_ms();
        let post_id = id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| new_id("mom"));
        let auto_tags = extract_auto_tags(&text);
        let merged_tags = normalize_tags(&tags);
        let cat = category
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty() && c != "auto")
            .unwrap_or_else(|| classify_category(&text, &merged_tags, &auto_tags));
        let (post, seq) = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            let post = MomentPost {
                id: post_id.clone(),
                text,
                media,
                tags: merged_tags,
                auto_tags,
                category: cat,
                liked: false,
                replies: Vec::new(),
                created_at_ms: ts,
                updated_at_ms: ts,
                deleted: false,
                rev: 1,
            };
            record_interest_tags(&mut st.profile, &post.tags, &post.auto_tags);
            persist_profile(&self.root, &st.profile);
            st.posts.insert(post.id.clone(), post.clone());
            append_moment_shard(&self.root, &post);
            let seq = append_op_locked(
                &self.root,
                &mut st,
                new_id("op"),
                device_id.to_owned(),
                ts,
                SyncOpKind::UpsertPost { post: post.clone() },
            );
            (post, seq)
        };
        let delay = reaction_delay_ms.unwrap_or_else(jittered_post_reaction_delay_ms);
        self.enqueue_reaction(&post.id, ts.saturating_add(delay), ReactionKind::PostCreated);
        let _ = self.events_tx.send(PersonalPushEvent::MomentUpserted {
            post: post.clone(),
            seq,
        });
        Ok(post)
    }

    pub fn add_moment_tags(
        &self,
        post_id: &str,
        tags: &[String],
        device_id: &str,
    ) -> Result<MomentPost, String> {
        let ts = now_ms();
        let (post, seq) = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            let mut post = st
                .posts
                .get(post_id)
                .filter(|p| !p.deleted)
                .cloned()
                .ok_or_else(|| format!("未找到动态：{post_id}"))?;
            let mut merged = post.tags.clone();
            merged.extend(normalize_tags(tags));
            post.tags = normalize_tags(&merged);
            post.updated_at_ms = ts;
            post.rev += 1;
            record_interest_tags(&mut st.profile, &post.tags, &[]);
            persist_profile(&self.root, &st.profile);
            st.posts.insert(post.id.clone(), post.clone());
            append_moment_shard(&self.root, &post);
            let seq = append_op_locked(
                &self.root,
                &mut st,
                new_id("op"),
                device_id.to_owned(),
                ts,
                SyncOpKind::UpsertPostTags {
                    post_id: post.id.clone(),
                    tags: post.tags.clone(),
                },
            );
            (post, seq)
        };
        let _ = self.events_tx.send(PersonalPushEvent::MomentUpserted {
            post: post.clone(),
            seq,
        });
        Ok(post)
    }

    pub fn append_moment_reply(
        &self,
        post_id: &str,
        author_kind: &str,
        author_name: &str,
        text: String,
        reply_to_id: Option<String>,
        device_id: &str,
        followup_delay_ms: Option<u64>,
    ) -> Result<MomentReply, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("评论内容不能为空".into());
        }
        let ts = now_ms();
        let reply = MomentReply {
            id: new_id("rep"),
            author_kind: author_kind.to_owned(),
            author_name: author_name.to_owned(),
            text: trimmed.to_owned(),
            created_at_ms: ts,
            reply_to_id,
        };
        let seq = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            let post = st
                .posts
                .get_mut(post_id)
                .filter(|p| !p.deleted)
                .ok_or_else(|| format!("未找到动态：{post_id}"))?;
            post.replies.push(reply.clone());
            post.updated_at_ms = ts;
            post.rev += 1;
            let snap = post.clone();
            append_moment_shard(&self.root, &snap);
            append_op_locked(
                &self.root,
                &mut st,
                new_id("op"),
                device_id.to_owned(),
                ts,
                SyncOpKind::AppendReply {
                    post_id: post_id.to_owned(),
                    reply: reply.clone(),
                },
            )
        };
        if author_kind == "user" {
            let delay = followup_delay_ms.unwrap_or_else(jittered_reply_followup_delay_ms);
            self.enqueue_reaction(
                post_id,
                ts.saturating_add(delay),
                ReactionKind::UserReplied {
                    reply_id: reply.id.clone(),
                },
            );
        }
        let _ = self.events_tx.send(PersonalPushEvent::MomentReplied {
            post_id: post_id.to_owned(),
            reply: reply.clone(),
            seq,
        });
        Ok(reply)
    }

    pub fn list_moments(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Vec<MomentPost> {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let q = query.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let t = tag.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let mut list: Vec<MomentPost> = st
            .posts
            .values()
            .filter(|p| !p.deleted)
            .filter(|p| {
                t.as_deref().is_none_or(|want| {
                    p.tags.iter().chain(&p.auto_tags).any(|x| x.to_ascii_lowercase() == want)
                        || p.category.to_ascii_lowercase() == want
                })
            })
            .filter(|p| {
                q.as_deref().is_none_or(|needle| {
                    p.text.to_ascii_lowercase().contains(needle)
                        || p.tags.iter().chain(&p.auto_tags).any(|x| x.to_ascii_lowercase().contains(needle))
                        || p.replies.iter().any(|r| r.text.to_ascii_lowercase().contains(needle))
                })
            })
            .cloned()
            .collect();
        list.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        list.truncate(limit.clamp(1, 200));
        list
    }

    pub fn get_moment(&self, post_id: &str) -> Option<MomentPost> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .posts
            .get(post_id)
            .filter(|p| !p.deleted)
            .cloned()
    }

    /// 立即触发或加速某条动态的 AI 回应（如用户主动点击「邀 TA 来看」）。
    pub fn trigger_reaction_now(&self, post_id: &str) -> Result<bool, String> {
        let Some(post) = self.get_moment(post_id) else {
            return Err(format!("未找到动态：{post_id}"));
        };
        let has_initial_ai = post.replies.iter().any(|r| r.author_kind == "ai");
        let target_kind = if !has_initial_ai {
            ReactionKind::PostCreated
        } else if let Some(last_user) = post
            .replies
            .iter()
            .rev()
            .find(|r| r.author_kind == "user")
            .filter(|u| {
                !post
                    .replies
                    .iter()
                    .any(|r| r.author_kind == "ai" && r.reply_to_id.as_deref() == Some(&u.id))
            })
        {
            ReactionKind::UserReplied {
                reply_id: last_user.id.clone(),
            }
        } else {
            return Ok(false);
        };
        let now = now_ms();
        {
            let mut q = self
                .pending_reactions
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let mut updated = false;
            for item in q.iter_mut() {
                if item.post_id == post_id && item.kind == target_kind {
                    item.trigger_at_ms = now;
                    updated = true;
                }
            }
            if !updated {
                q.push(PendingReaction {
                    id: new_id("rxn"),
                    post_id: post_id.to_owned(),
                    trigger_at_ms: now,
                    kind: target_kind,
                    attempts: 0,
                });
            }
            q.sort_by_key(|r| r.trigger_at_ms);
            persist_pending_reactions(&self.root, &q);
        }
        self.reaction_notify.notify_one();
        Ok(true)
    }

    /// 创建或更新笔记（默认静默自动打标，不触发 AI 评论，除非用户点「深聊」）。
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_note(
        &self,
        id: Option<String>,
        title: Option<String>,
        body: String,
        category: Option<String>,
        tags: Vec<String>,
        media: Vec<MomentMedia>,
        pinned: Option<bool>,
        device_id: &str,
    ) -> Result<PersonalNote, String> {
        if body.trim().is_empty() && title.as_deref().unwrap_or("").trim().is_empty() {
            return Err("笔记标题与正文不能同时为空".into());
        }
        let ts = now_ms();
        let note_id = id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| new_id("note"));
        let combined = format!("{} {}", title.as_deref().unwrap_or(""), body);
        let auto_tags = extract_auto_tags(&combined);
        let manual_tags = normalize_tags(&tags);
        let (note, seq) = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            let prev = st.notes.get(&note_id).cloned();
            let final_title = title
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| prev.as_ref().map(|n| n.title.clone()).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| derive_note_title(&body));
            let final_cat = category
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty() && c != "auto")
                .or_else(|| prev.as_ref().map(|n| n.category.clone()))
                .unwrap_or_else(|| classify_category(&combined, &manual_tags, &auto_tags));
            let note = PersonalNote {
                id: note_id.clone(),
                title: final_title,
                body,
                category: final_cat,
                tags: if manual_tags.is_empty() {
                    prev.as_ref().map(|n| n.tags.clone()).unwrap_or_default()
                } else {
                    manual_tags
                },
                auto_tags,
                media: if media.is_empty() {
                    prev.as_ref().map(|n| n.media.clone()).unwrap_or_default()
                } else {
                    media
                },
                pinned: pinned.unwrap_or_else(|| prev.as_ref().is_some_and(|n| n.pinned)),
                created_at_ms: prev.as_ref().map_or(ts, |n| n.created_at_ms),
                updated_at_ms: ts,
                deleted: false,
                rev: prev.as_ref().map_or(1, |n| n.rev + 1),
            };
            record_interest_tags(&mut st.profile, &note.tags, &note.auto_tags);
            persist_profile(&self.root, &st.profile);
            st.notes.insert(note.id.clone(), note.clone());
            append_jsonl(&self.root.join("notes.jsonl"), &note);
            let seq = append_op_locked(
                &self.root,
                &mut st,
                new_id("op"),
                device_id.to_owned(),
                ts,
                SyncOpKind::UpsertNote { note: note.clone() },
            );
            (note, seq)
        };
        let _ = self.events_tx.send(PersonalPushEvent::NoteUpserted {
            note: note.clone(),
            seq,
        });
        Ok(note)
    }

    pub fn append_note_body(
        &self,
        note_id: &str,
        extra: &str,
        device_id: &str,
    ) -> Result<PersonalNote, String> {
        let existing = self
            .get_note(note_id)
            .ok_or_else(|| format!("未找到笔记：{note_id}"))?;
        let next_body = if existing.body.trim().is_empty() {
            extra.trim().to_owned()
        } else {
            format!("{}\n\n{}", existing.body.trim_end(), extra.trim())
        };
        self.upsert_note(
            Some(existing.id),
            Some(existing.title),
            next_body,
            Some(existing.category),
            existing.tags,
            existing.media,
            Some(existing.pinned),
            device_id,
        )
    }

    pub fn list_notes(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        category: Option<&str>,
        limit: usize,
    ) -> Vec<PersonalNote> {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let q = query.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let t = tag.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let c = category.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let mut list: Vec<PersonalNote> = st
            .notes
            .values()
            .filter(|n| !n.deleted)
            .filter(|n| c.as_deref().is_none_or(|want| n.category.to_ascii_lowercase() == want))
            .filter(|n| {
                t.as_deref().is_none_or(|want| {
                    n.tags.iter().chain(&n.auto_tags).any(|x| x.to_ascii_lowercase() == want)
                })
            })
            .filter(|n| {
                q.as_deref().is_none_or(|needle| {
                    n.title.to_ascii_lowercase().contains(needle)
                        || n.body.to_ascii_lowercase().contains(needle)
                        || n.tags.iter().chain(&n.auto_tags).any(|x| x.to_ascii_lowercase().contains(needle))
                })
            })
            .cloned()
            .collect();
        list.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms)));
        list.truncate(limit.clamp(1, 200));
        list
    }

    pub fn get_note(&self, note_id: &str) -> Option<PersonalNote> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .notes
            .get(note_id)
            .filter(|n| !n.deleted)
            .cloned()
    }

    pub fn save_memory(&self, category: &str, fact: &str, source: &str) -> Result<LifeMemoryRecord, String> {
        self.upsert_memory_smart(category, fact, source)
            .map(|(rec, _)| rec)
    }

    pub fn recall_memories(&self, query: Option<&str>, limit: usize) -> Vec<LifeMemoryRecord> {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let q = query.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let mut list: Vec<LifeMemoryRecord> = st
            .memories
            .values()
            .filter(|m| !m.deleted)
            .filter(|m| {
                q.as_deref().is_none_or(|needle| {
                    m.fact.to_ascii_lowercase().contains(needle)
                        || m.category.to_ascii_lowercase().contains(needle)
                })
            })
            .cloned()
            .collect();
        list.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        list.truncate(limit.clamp(1, 50));
        list
    }

    pub fn forget_memory(&self, memory_id: &str) -> bool {
        let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = st.memories.get_mut(memory_id) else {
            return false;
        };
        if rec.deleted {
            return false;
        }
        rec.deleted = true;
        rec.updated_at_ms = now_ms();
        append_jsonl(&self.root.join("life_memory.jsonl"), rec);
        true
    }

    pub fn upsert_delegation(&self, rec: DelegationRecord) {
        {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            st.delegations.insert(rec.id.clone(), rec.clone());
            persist_delegations(&self.root, &st.delegations);
        }
        let _ = self.events_tx.send(PersonalPushEvent::DelegationUpdated { delegation: rec });
    }

    pub fn list_delegations(&self, active_only: bool) -> Vec<DelegationRecord> {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<DelegationRecord> = st
            .delegations
            .values()
            .filter(|d| !active_only || d.status == "running")
            .cloned()
            .collect();
        list.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        list.truncate(50);
        list
    }

    pub fn get_delegation(&self, id: &str) -> Option<DelegationRecord> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .delegations
            .get(id)
            .cloned()
    }

    pub fn latest_seq(&self) -> u64 {
        self.state.read().unwrap_or_else(|e| e.into_inner()).next_seq
    }

    /// 单调游标增量拉取（严控单批 ≤ 64 KiB 与上限条目，永不全量打包）。
    pub fn pull_ops(&self, since_seq: u64, limit: usize) -> SyncPullResponse {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let max_items = limit.clamp(1, DEFAULT_SYNC_PAGE_LIMIT);
        let mut ops = Vec::new();
        let mut bytes_used = 0usize;
        let mut next_seq = since_seq;
        let mut has_more = false;
        for op in st.ops.iter().filter(|o| o.seq > since_seq) {
            if !try_pack_sync_op(&mut ops, &mut bytes_used, max_items, op) {
                has_more = true;
                break;
            }
            next_seq = op.seq;
        }
        SyncPullResponse { ops, next_seq, has_more, latest_seq: st.next_seq }
    }

    /// 多源向量游标增量拉取：按 `(origin_node_id, origin_seq)` 计算与对端节点之间的增量差集（兼容 Win/Mac/Linux 多 PC 汇合同步）。
    pub fn pull_ops_vector(
        &self,
        peer_cursors: &BTreeMap<String, u64>,
        limit: usize,
    ) -> SyncVectorPullResponse {
        let st = self.state.read().unwrap_or_else(|e| e.into_inner());
        let max_items = limit.clamp(1, DEFAULT_SYNC_PAGE_LIMIT);
        let mut ops = Vec::new();
        let mut bytes_used = 0usize;
        let mut has_more = false;
        let mut next_cursors = peer_cursors.clone();

        for op in &st.ops {
            let origin = if op.origin_node_id.is_empty() { &st.node_id } else { &op.origin_node_id };
            let oseq = if op.origin_seq > 0 { op.origin_seq } else { op.seq };
            if oseq <= peer_cursors.get(origin).copied().unwrap_or(0) {
                continue;
            }
            if !try_pack_sync_op(&mut ops, &mut bytes_used, max_items, op) {
                has_more = true;
                break;
            }
            let entry = next_cursors.entry(origin.clone()).or_insert(0);
            *entry = (*entry).max(oseq);
        }

        SyncVectorPullResponse { ops, cursors: next_cursors, has_more, node_id: st.node_id.clone() }
    }

    /// 幂等增量推送（离线 Outbox 批量对齐、防重、回复并集合并、新动态自动逐帖排入 1 分钟回应队列）。
    pub fn push_ops(
        &self,
        incoming: Vec<SyncOp>,
        reaction_delay_override_ms: Option<u64>,
    ) -> Result<SyncPushResponse, String> {
        if incoming.len() > DEFAULT_SYNC_PAGE_LIMIT {
            return Err(format!("单次增量同步操作数不得超过 {DEFAULT_SYNC_PAGE_LIMIT}"));
        }
        let mut applied = 0usize;
        let mut deduped = 0usize;
        let mut assigned_seqs = Vec::new();
        let mut new_reactions: Vec<(String, u64, ReactionKind)> = Vec::new();
        let mut cancel_reactions: Vec<(String, Option<String>)> = Vec::new();
        let mut emit_events: Vec<PersonalPushEvent> = Vec::new();
        let (latest_seq, skip_post_created) = {
            let mut st = self.state.write().unwrap_or_else(|e| e.into_inner());
            for mut op in incoming {
                if op.op_id.trim().is_empty() {
                    op.op_id = new_id("op");
                }
                if st.seen_op_ids.contains(&op.op_id) {
                    deduped += 1;
                    continue;
                }
                let origin_node = (!op.origin_node_id.trim().is_empty()).then(|| op.origin_node_id.clone());
                let origin_seq = (op.origin_seq > 0).then_some(op.origin_seq);
                let from_peer_pc = op.device_id.starts_with("peer_");
                let ts = if op.ts_ms == 0 { now_ms() } else { op.ts_ms };
                op.ts_ms = ts;
                let op_id = op.op_id.clone();
                let device_id = op.device_id.clone();
                let mut record_op = |st: &mut SpaceState, kind: SyncOpKind| -> u64 {
                    let seq = append_op_with_origin_locked(
                        &self.root,
                        st,
                        op_id.clone(),
                        device_id.clone(),
                        ts,
                        kind,
                        origin_node.as_deref(),
                        origin_seq,
                    );
                    assigned_seqs.push((op_id.clone(), seq));
                    applied += 1;
                    seq
                };
                match op.kind {
                    SyncOpKind::UpsertPost { mut post } => {
                        let is_new = !st.posts.contains_key(&post.id);
                        if post.auto_tags.is_empty() {
                            post.auto_tags = extract_auto_tags(&post.text);
                        }
                        if post.category.trim().is_empty() || post.category == "auto" {
                            post.category = classify_category(&post.text, &post.tags, &post.auto_tags);
                        }
                        if let Some(prev) = st.posts.get(&post.id) {
                            post.text = prev.text.clone();
                            post.replies = merge_replies(&prev.replies, &post.replies);
                            post.rev = prev.rev.max(post.rev) + 1;
                        }
                        record_interest_tags(&mut st.profile, &post.tags, &post.auto_tags);
                        persist_profile(&self.root, &st.profile);
                        st.posts.insert(post.id.clone(), post.clone());
                        append_moment_shard(&self.root, &post);
                        let seq = record_op(&mut st, SyncOpKind::UpsertPost { post: post.clone() });
                        emit_events.push(PersonalPushEvent::MomentUpserted { post: post.clone(), seq });
                        if post.replies.iter().any(|r| r.author_kind == "ai") {
                            cancel_reactions.push((post.id.clone(), None));
                        } else if is_new && !post.deleted {
                            let base_delay = reaction_delay_override_ms.unwrap_or_else(jittered_post_reaction_delay_ms);
                            let delay = if from_peer_pc { base_delay.max(95_000) } else { base_delay };
                            new_reactions.push((post.id, now_ms().saturating_add(delay), ReactionKind::PostCreated));
                        }
                    }
                    SyncOpKind::DeletePost { post_id } => {
                        if let Some(p) = st.posts.get_mut(&post_id) {
                            p.deleted = true;
                            p.updated_at_ms = ts;
                            p.rev += 1;
                            append_moment_shard(&self.root, &p.clone());
                        }
                        record_op(&mut st, SyncOpKind::DeletePost { post_id });
                    }
                    SyncOpKind::AppendReply { post_id, reply } => {
                        if let Some(p) = st.posts.get_mut(&post_id) {
                            if !p.replies.iter().any(|r| r.id == reply.id) {
                                p.replies.push(reply.clone());
                                p.updated_at_ms = ts;
                                p.rev += 1;
                                append_moment_shard(&self.root, &p.clone());
                            }
                            let seq = record_op(&mut st, SyncOpKind::AppendReply { post_id: post_id.clone(), reply: reply.clone() });
                            emit_events.push(PersonalPushEvent::MomentReplied { post_id: post_id.clone(), reply: reply.clone(), seq });
                            if reply.author_kind == "ai" {
                                cancel_reactions.push((post_id, reply.reply_to_id));
                            } else if reply.author_kind == "user" && !from_peer_pc {
                                let delay = reaction_delay_override_ms.unwrap_or_else(jittered_reply_followup_delay_ms);
                                new_reactions.push((post_id, now_ms().saturating_add(delay), ReactionKind::UserReplied { reply_id: reply.id }));
                            }
                        }
                    }
                    SyncOpKind::TogglePostLike { post_id, liked } => {
                        if let Some(p) = st.posts.get_mut(&post_id) {
                            p.liked = liked;
                            p.updated_at_ms = ts;
                            p.rev += 1;
                            let snap = p.clone();
                            append_moment_shard(&self.root, &snap);
                            let seq = record_op(&mut st, SyncOpKind::TogglePostLike { post_id, liked });
                            emit_events.push(PersonalPushEvent::MomentUpserted { post: snap, seq });
                        }
                    }
                    SyncOpKind::UpsertPostTags { post_id, tags } => {
                        if let Some(p) = st.posts.get_mut(&post_id) {
                            p.tags = normalize_tags(&tags);
                            p.updated_at_ms = ts;
                            p.rev += 1;
                            let snap = p.clone();
                            append_moment_shard(&self.root, &snap);
                            let seq = record_op(&mut st, SyncOpKind::UpsertPostTags { post_id, tags: snap.tags.clone() });
                            emit_events.push(PersonalPushEvent::MomentUpserted { post: snap, seq });
                        }
                    }
                    SyncOpKind::UpsertNote { mut note } => {
                        if note.auto_tags.is_empty() {
                            note.auto_tags = extract_auto_tags(&format!("{} {}", note.title, note.body));
                        }
                        if note.category.trim().is_empty() || note.category == "auto" {
                            note.category = classify_category(&note.body, &note.tags, &note.auto_tags);
                        }
                        if st.notes.get(&note.id).is_some_and(|prev| prev.updated_at_ms > note.updated_at_ms) {
                            deduped += 1;
                            continue;
                        }
                        record_interest_tags(&mut st.profile, &note.tags, &note.auto_tags);
                        persist_profile(&self.root, &st.profile);
                        st.notes.insert(note.id.clone(), note.clone());
                        append_jsonl(&self.root.join("notes.jsonl"), &note);
                        let seq = record_op(&mut st, SyncOpKind::UpsertNote { note: note.clone() });
                        emit_events.push(PersonalPushEvent::NoteUpserted { note, seq });
                    }
                    SyncOpKind::DeleteNote { note_id } => {
                        if let Some(n) = st.notes.get_mut(&note_id) {
                            n.deleted = true;
                            n.updated_at_ms = ts;
                            n.rev += 1;
                            append_jsonl(&self.root.join("notes.jsonl"), n);
                        }
                        record_op(&mut st, SyncOpKind::DeleteNote { note_id });
                    }
                    SyncOpKind::UpdateProfile { mut profile } => {
                        if profile.updated_at_ms >= st.profile.updated_at_ms {
                            if profile.interest_tags.is_empty() && !st.profile.interest_tags.is_empty() {
                                profile.interest_tags = st.profile.interest_tags.clone();
                            }
                            if profile.companion_name.trim().is_empty() {
                                profile.companion_name = default_companion_name();
                            }
                            if profile.companion_style.trim().is_empty() {
                                profile.companion_style = default_companion_style();
                            }
                            st.profile = profile.clone();
                            persist_profile(&self.root, &st.profile);
                            let seq = record_op(&mut st, SyncOpKind::UpdateProfile { profile: profile.clone() });
                            emit_events.push(PersonalPushEvent::ProfileUpdated { profile, seq });
                        } else {
                            deduped += 1;
                        }
                    }
                }
            }
            let skip: HashSet<String> = st
                .posts
                .iter()
                .filter(|(_, p)| p.replies.iter().any(|r| r.author_kind == "ai"))
                .map(|(pid, _)| pid.clone())
                .collect();
            (st.next_seq, skip)
        };
        for (pid, due_ms, kind) in new_reactions {
            let should_skip = matches!(&kind, ReactionKind::PostCreated) && skip_post_created.contains(&pid);
            if !should_skip {
                self.enqueue_reaction(&pid, due_ms, kind);
            }
        }
        for (pid, reply_to) in cancel_reactions {
            self.cancel_reactions_for_post(&pid, reply_to.as_deref());
        }
        for ev in emit_events {
            let _ = self.events_tx.send(ev);
        }
        if applied > 0 {
            let _ = self.events_tx.send(PersonalPushEvent::SyncOpsAvailable { latest_seq });
        }
        Ok(SyncPushResponse { applied, deduped, latest_seq, assigned_seqs })
    }
}

fn try_pack_sync_op(ops: &mut Vec<SyncOp>, bytes_used: &mut usize, max_items: usize, op: &SyncOp) -> bool {
    let est = serde_json::to_vec(op).map_or(256, |v| v.len());
    if !ops.is_empty() && (ops.len() >= max_items || *bytes_used + est > MAX_SYNC_BATCH_BYTES) {
        return false;
    }
    *bytes_used += est;
    ops.push(op.clone());
    true
}
