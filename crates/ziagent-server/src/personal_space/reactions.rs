//! 动态（第 4 页）逐帖独立 1 分钟延迟 AI 真人回应引擎（不合并连发动态、串行有序执行、重启/离线补回、零空转轮询）。
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use ziagent_harness::usage::now_ms;

use crate::daemon::SessionManager;

use super::{MomentPost, PersonalPushEvent, PersonalSpace};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReactionKind {
    PostCreated,
    UserReplied { reply_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingReaction {
    pub id: String,
    pub post_id: String,
    pub trigger_at_ms: u64,
    pub kind: ReactionKind,
    #[serde(default)]
    pub attempts: u32,
}

/// 可选自定义生成器（供单元测试确定性注入，无需外网模型调用）。
pub type ReactionGenerator = Arc<
    dyn Fn(MomentPost, String) -> futures::future::BoxFuture<'static, Result<String, String>>
        + Send
        + Sync,
>;

pub struct ReactionWorker {
    handle: JoinHandle<()>,
}

impl ReactionWorker {
    pub fn spawn(
        space: Arc<PersonalSpace>,
        manager: Weak<SessionManager>,
        custom_generator: Option<ReactionGenerator>,
        pacing_gap_ms: u64,
    ) -> Self {
        let handle = tokio::spawn(async move {
            let notify = space.reaction_notify();
            let mut events_rx = custom_generator.is_none().then(|| space.subscribe());
            loop {
                let now = now_ms();
                if let Some(item) = space.pop_next_due_reaction(now) {
                    process_one_reaction(&space, &manager, custom_generator.as_ref(), item).await;
                    if pacing_gap_ms > 0 && space.next_reaction_due_ms().is_some_and(|t| t <= now_ms()) {
                        tokio::time::sleep(Duration::from_millis(pacing_gap_ms)).await;
                    }
                    continue;
                }
                match (space.next_reaction_due_ms(), events_rx.as_mut()) {
                    (Some(due_ms), Some(rx)) => {
                        let wait = due_ms.saturating_sub(now_ms()).max(5);
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(wait)) => {}
                            _ = notify.notified() => {}
                            ev = rx.recv() => {
                                if !handle_personal_event_distill(&space, &manager, ev) {
                                    events_rx = None;
                                }
                            }
                        }
                    }
                    (Some(due_ms), None) => {
                        let wait = due_ms.saturating_sub(now_ms()).max(5);
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(wait)) => {}
                            _ = notify.notified() => {}
                        }
                    }
                    (None, Some(rx)) => {
                        tokio::select! {
                            _ = notify.notified() => {}
                            ev = rx.recv() => {
                                if !handle_personal_event_distill(&space, &manager, ev) {
                                    events_rx = None;
                                }
                            }
                        }
                    }
                    (None, None) => {
                        notify.notified().await;
                    }
                }
            }
        });
        Self { handle }
    }

    pub fn abort(&self) {
        self.handle.abort();
    }
}

impl Drop for ReactionWorker {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn handle_personal_event_distill(
    space: &Arc<PersonalSpace>,
    manager: &Weak<SessionManager>,
    ev: Result<PersonalPushEvent, tokio::sync::broadcast::error::RecvError>,
) -> bool {
    match ev {
        Ok(PersonalPushEvent::NoteUpserted { note, .. }) => {
            if !note.deleted {
                let text = format!("{}\n{}", note.title.trim(), note.body.trim());
                super::memory_auto::schedule_entry_memory_distill_with_key(
                    space.clone(),
                    manager.clone(),
                    "note",
                    Some(format!("note:{}:{}", note.id, note.updated_at_ms)),
                    text,
                );
            }
            true
        }
        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
        Err(tokio::sync::broadcast::error::RecvError::Closed) => false,
    }
}

async fn process_one_reaction(
    space: &Arc<PersonalSpace>,
    manager: &Weak<SessionManager>,
    custom_generator: Option<&ReactionGenerator>,
    item: PendingReaction,
) {
    let Some(post) = space.get_moment(&item.post_id) else {
        return;
    };
    let already_replied = match &item.kind {
        ReactionKind::PostCreated => post.replies.iter().any(|r| r.author_kind == "ai"),
        ReactionKind::UserReplied { reply_id } => post
            .replies
            .iter()
            .any(|r| r.author_kind == "ai" && r.reply_to_id.as_deref() == Some(reply_id)),
    };
    if already_replied {
        return;
    }
    space.set_status("reading_moment", "正在看你刚发的动态", "happy");
    let context_prompt = build_reaction_user_prompt(space, &post, &item.kind);
    let media_images = load_post_reaction_images(space, &post);

    let generated = match custom_generator {
        Some(gen_fn) => gen_fn(post.clone(), context_prompt).await,
        None => invoke_model_reaction(manager, &context_prompt, &media_images).await,
    };

    match generated {
        Ok(reply_text) => {
            let clean = sanitize_reaction_text(&reply_text);
            if !clean.is_empty() {
                space.set_status("replying", "正在回复你的动态", "teasing");
                let reply_to = match &item.kind {
                    ReactionKind::UserReplied { reply_id } => Some(reply_id.clone()),
                    ReactionKind::PostCreated => None,
                };
                let companion_name = space.effective_companion_name();
                let _ = space.append_moment_reply(
                    &post.id,
                    "ai",
                    &companion_name,
                    clean,
                    reply_to,
                    "pc_companion",
                    None,
                );
            }
            let idle_label = space.idle_status_label();
            space.set_status("idle", &idle_label, "happy");
            let distill_text = match &item.kind {
                ReactionKind::PostCreated => post.text.clone(),
                ReactionKind::UserReplied { reply_id } => post
                    .replies
                    .iter()
                    .find(|r| r.id == *reply_id)
                    .map(|r| format!("{}\n用户追评：{}", post.text, r.text))
                    .unwrap_or_else(|| post.text.clone()),
            };
            super::memory_auto::schedule_entry_memory_distill(
                space.clone(),
                manager.clone(),
                "moment",
                distill_text,
            );
        }
        Err(err) => {
            crate::daemon_log::write(
                "WARN",
                &format!("personal moment reaction failed post={} attempt={} err={err}", item.post_id, item.attempts),
            );
            let idle_label = space.idle_status_label();
            space.set_status("idle", &idle_label, "neutral");
            if item.attempts < 3 {
                let backoff_ms = 30_000u64.saturating_mul(u64::from(item.attempts + 1));
                space.requeue_reaction(item, now_ms().saturating_add(backoff_ms));
            }
        }
    }
}

fn build_reaction_user_prompt(
    space: &PersonalSpace,
    target: &MomentPost,
    kind: &ReactionKind,
) -> String {
    let prof = space.profile();
    let cname = space.effective_companion_name();
    let parts = ziagent_harness::usage::local_parts_from_ms(now_ms());
    let period = match parts.hour {
        0..=4 => "深夜",
        5..=8 => "清晨",
        9..=11 => "上午",
        12..=13 => "中午",
        14..=17 => "下午",
        18..=21 => "晚上",
        _ => "夜里",
    };
    let style_hint = match prof.companion_style.as_str() {
        "calm_chief" => "沉稳温和的大管家",
        "lively_muse" => "元气轻快的创意搭子",
        "custom" => "严格遵循自定义 Soul 性格",
        _ => "熟人局贴心损友",
    };
    let mut lines = vec![format!(
        "[Companion Identity] name={cname} | style={style_hint}{}{}{} | Local time: {:02}:{:02} ({period})",
        if prof.companion_soul.trim().is_empty() {
            String::new()
        } else {
            format!(" | soul={}", prof.companion_soul.trim())
        },
        if !prof.nickname.trim().is_empty() && prof.nickname.trim() != "我" {
            format!(" | user={}", prof.nickname.trim())
        } else {
            String::new()
        },
        if !prof.bio.trim().is_empty() {
            format!(" ({})", prof.bio.trim().chars().take(60).collect::<String>())
        } else {
            String::new()
        },
        parts.hour,
        parts.minute,
    )];
    match kind {
        ReactionKind::PostCreated => {
            lines.push("The user just posted this Moment about a minute ago:".to_owned());
        }
        ReactionKind::UserReplied { reply_id } => {
            lines.push(format!(
                "The user just added a follow-up comment (id={reply_id}) under their Moment:"
            ));
        }
    }
    lines.push(format!("Post text: {}", target.text.trim()));
    if !target.media.is_empty() {
        let kinds: Vec<String> = target
            .media
            .iter()
            .map(|m| format!("{} ({}x{})", m.kind, m.width, m.height))
            .collect();
        lines.push(format!("Attached media: {}", kinds.join(", ")));
    }
    let all_tags: Vec<&str> = target
        .tags
        .iter()
        .chain(&target.auto_tags)
        .map(String::as_str)
        .collect();
    if !all_tags.is_empty() {
        lines.push(format!("Tags: {}", all_tags.join(", ")));
    }
    if !target.replies.is_empty() {
        lines.push("Existing thread under this post:".to_owned());
        for r in target.replies.iter().rev().take(6).rev() {
            lines.push(format!("- [{}] {}: {}", r.author_kind, r.author_name, r.text));
        }
    }

    let recent_posts = space.list_moments(None, None, 6);
    let siblings: Vec<&MomentPost> = recent_posts
        .iter()
        .filter(|p| p.id != target.id)
        .take(4)
        .collect();
    if !siblings.is_empty() {
        let mut openers = Vec::new();
        lines.push("\nOther recent Moments (for continuity—do NOT repeat earlier AI comments):".to_owned());
        for p in siblings {
            let preview: String = p.text.chars().take(80).collect();
            let last_ai = p
                .replies
                .iter()
                .rev()
                .find(|r| r.author_kind == "ai")
                .map(|r| {
                    let op: String = r.text.chars().take(8).collect();
                    if !op.is_empty() {
                        openers.push(format!("「{op}…」"));
                    }
                    format!(" | Your earlier reply: {}", r.text)
                })
                .unwrap_or_default();
            lines.push(format!("- {preview}{last_ai}"));
        }
        if !openers.is_empty() {
            lines.push(format!("Recent AI reply openers to avoid echoing: {}", openers.join(", ")));
        }
    }

    let memories = space.recall_memories(None, 5);
    if !memories.is_empty() {
        lines.push("\nRelevant verified life memories:".to_owned());
        for m in memories {
            lines.push(format!("- [{}] {}", m.category, m.fact));
        }
    }

    lines.join("\n")
}

pub(super) fn load_post_reaction_images(
    space: &PersonalSpace,
    post: &MomentPost,
) -> Vec<ziagent_harness::personal_companion::ReactionImage> {
    const MAX_IMAGE_BYTES: u64 = 6 * 1024 * 1024;
    let mut out = Vec::new();
    for m in &post.media {
        if out.len() >= 3 {
            break;
        }
        if m.kind != "image" && m.kind != "live_photo" {
            continue;
        }
        let full_path = space.blob_path(&m.sha256, false);
        let thumb_path = space.blob_path(&m.sha256, true);
        let candidate = if full_path.exists() {
            full_path
        } else if thumb_path.exists() {
            thumb_path
        } else {
            continue;
        };
        if let Ok(meta) = std::fs::metadata(&candidate)
            && meta.len() > 0
            && meta.len() <= MAX_IMAGE_BYTES
            && let Ok(bytes) = std::fs::read(&candidate)
        {
            out.push(ziagent_harness::personal_companion::ReactionImage {
                bytes,
                mime: m.mime.clone(),
            });
        }
    }
    out
}

async fn invoke_model_reaction(
    manager: &Weak<SessionManager>,
    user_prompt: &str,
    images: &[ziagent_harness::personal_companion::ReactionImage],
) -> Result<String, String> {
    let Some(mgr) = manager.upgrade() else {
        return Err("SessionManager 已关闭".into());
    };
    let config = mgr.current_default_config();
    ziagent_harness::personal_companion::complete_moment_reaction_with_images(
        config,
        user_prompt,
        images,
    )
    .await
}

fn sanitize_reaction_text(raw: &str) -> String {
    raw.trim()
        .trim_matches('"')
        .trim_matches('「')
        .trim_matches('」')
        .trim()
        .chars()
        .take(280)
        .collect()
}
