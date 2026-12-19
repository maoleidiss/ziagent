//! 纯内存冷载荷按需换出与透明还原：
//! - 保留最近 `keep_recent_turns` 个回合原文常驻内存；
//! - 更早回合中的大工具文本（>= 1 KiB，工具参数/opaque >= 2 KiB）与大图片字节（>= 16 KiB）写入会话 `blobs/` 并替换为紧凑占位；
//! - 构造模型请求、Fork 会话前透明按 `ArtifactRef` 原位字节级还原，100% 保持 KV Cache 前缀与日志一致性。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ziagent_core::conversation::{Conversation, MessageId};
use ziagent_core::execution::ArtifactRef;
use ziagent_core::message::{
    AssistantContent, DocumentSourceKind, Image, Message, MimeType as _, ToolResultContent,
    UserContent,
};

use crate::agent::Conversation as AgentConversation;
use crate::session_log::SessionStore;
use crate::store::{Entity, EntityStore};

// 工具文本阈值 1 KiB：占位串仅约 37 字节，1 KiB 以上换出净省常驻内存为正；
// 代价是每次模型请求水合（hydrate_request_view）需为每个槽位多一次产物读盘，
// 故不低于 1 KiB——再低时读写与哈希开销将超过省下的常驻内存。图片阈值 16 KiB 不变（编解码成本主导）。
const COLD_TEXT_THRESHOLD: usize = 1024;
const COLD_ARG_THRESHOLD: usize = 2 * 1024;
const COLD_IMAGE_THRESHOLD: usize = 16 * 1024;
const COLD_LONG_TURN_MIN_MESSAGES: usize = 24;
const COLD_LONG_TURN_KEEP_TAIL: usize = 16;
pub const COLD_TEXT_PREFIX: &str = "[ziagent:cold_blob:";

#[derive(Clone, Debug)]
enum ColdKind {
    ToolText {
        part_idx: usize,
        block_idx: usize,
    },
    ToolImage {
        part_idx: usize,
        block_idx: usize,
        was_raw: bool,
    },
    UserImage {
        part_idx: usize,
        was_raw: bool,
    },
    AssistantToolArg {
        part_idx: usize,
        key: String,
    },
    AssistantToolNative {
        part_idx: usize,
    },
    AssistantOpaque {
        part_idx: usize,
    },
}

#[derive(Clone, Debug)]
struct ColdSlot {
    kind: ColdKind,
    artifact: ArtifactRef,
    orig_bytes: usize,
}

#[derive(Default)]
pub struct ColdOffloadIndex {
    entries: HashMap<(Entity, MessageId), Vec<ColdSlot>>,
}

impl ColdOffloadIndex {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_offloaded_bytes(&self) -> usize {
        self.entries
            .values()
            .flat_map(|slots| slots.iter())
            .map(|s| s.orig_bytes)
            .sum()
    }

    pub fn clear_agent(&mut self, agent: Entity) {
        self.entries.retain(|(e, _), _| *e != agent);
    }

    /// 仅保留 `live` 中的索引键（空闲收缩全量修剪原语）。
    pub fn retain_live(&mut self, live: &HashSet<(Entity, MessageId)>) {
        self.entries.retain(|key, _| live.contains(key));
    }

    pub fn tool_image_artifact(
        &self,
        agent: Entity,
        msg_id: MessageId,
        part_idx: usize,
        block_idx: usize,
    ) -> Option<&ArtifactRef> {
        self.entries.get(&(agent, msg_id))?.iter().find_map(|s| {
            matches!(
                s.kind,
                ColdKind::ToolImage {
                    part_idx: p,
                    block_idx: b,
                    ..
                } if p == part_idx && b == block_idx
            )
            .then_some(&s.artifact)
        })
    }

    pub fn user_image_artifact(
        &self,
        agent: Entity,
        msg_id: MessageId,
        part_idx: usize,
    ) -> Option<&ArtifactRef> {
        self.entries.get(&(agent, msg_id))?.iter().find_map(|s| {
            matches!(s.kind, ColdKind::UserImage { part_idx: p, .. } if p == part_idx)
                .then_some(&s.artifact)
        })
    }
}

pub fn is_cold_text_placeholder(text: &str) -> bool {
    text.starts_with(COLD_TEXT_PREFIX)
}

fn cold_placeholder(hash: &str, orig_bytes: usize) -> String {
    let short = hash.get(..12).unwrap_or(hash);
    format!("{COLD_TEXT_PREFIX}{short}:{orig_bytes}]")
}

fn offload_image_field(
    backing: &SessionStore,
    img: &mut Image,
) -> Option<(ArtifactRef, bool, usize)> {
    if img.native.is_some() {
        return None;
    }
    let mime = img.media_type.as_ref().map_or("image/png", |m| m.to_mime_type());
    match &img.data {
        DocumentSourceKind::Base64(b64) if b64.len() >= COLD_IMAGE_THRESHOLD => {
            let orig_bytes = b64.len();
            // 产物存解码后的原始图片字节(与投影层 persist_image_artifact 同哈希,可去重;
            // 桌面端按原始字节嗅探/解码渲染)。此前把 Base64 文本本身当图片字节落盘,
            // 客户端 readArtifact 拿到的是编码文本,嗅探与解码双双失败,内容区只剩占位图,
            // 且图片明明已在 blobs/ 中永久保存却无法显示。
            let trimmed = b64.trim();
            let payload = trimmed
                .strip_prefix("data:")
                .and_then(|r| r.split_once(";base64,").map(|(_, d)| d))
                .unwrap_or(trimmed);
            let Some(bytes) = STANDARD
                .decode(payload)
                .or_else(|_| STANDARD_NO_PAD.decode(payload))
                .ok()
            else {
                return None;
            };
            let artifact = ziagent_memory::put_artifact(&*backing.0, &bytes, mime).ok()?;
            img.data = DocumentSourceKind::Unknown;
            Some((artifact, false, orig_bytes))
        }
        DocumentSourceKind::Raw(raw) if raw.len() >= COLD_IMAGE_THRESHOLD => {
            let orig_bytes = raw.len();
            let artifact = ziagent_memory::put_artifact(&*backing.0, raw, mime).ok()?;
            img.data = DocumentSourceKind::Unknown;
            Some((artifact, true, orig_bytes))
        }
        _ => None,
    }
}

/// 历史冷产物是否存的是 Base64 文本本身(旧 offload_image_field 行为):纯 Base64 字母表 ASCII。
/// 新产物为原始图片字节(PNG/JPEG 等魔数首字节均不在字母表内),不会误判。
fn looks_like_legacy_base64_text(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

fn restore_image_field(
    backing: &SessionStore,
    img: &mut Image,
    artifact: &ArtifactRef,
    was_raw: bool,
) -> bool {
    let Ok(bytes) = ziagent_memory::read_artifact(&*backing.0, artifact) else {
        return false;
    };
    if was_raw {
        img.data = DocumentSourceKind::Raw(bytes);
    } else if looks_like_legacy_base64_text(&bytes) {
        // 旧版产物内容即原始 Base64 文本,原样回填保持字节级一致。
        match String::from_utf8(bytes) {
            Ok(text) => img.data = DocumentSourceKind::Base64(text),
            Err(_) => return false,
        }
    } else {
        img.data = DocumentSourceKind::Base64(STANDARD.encode(&bytes));
    }
    true
}

fn value_estimated_bytes(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::String(s) => s.len(),
        serde_json::Value::Array(items) => items.iter().map(value_estimated_bytes).sum::<usize>() + items.len() * 8,
        serde_json::Value::Object(map) => {
            map.iter().map(|(k, val)| k.len() + value_estimated_bytes(val) + 8).sum()
        }
        _ => 8,
    }
}

fn arg_should_offload(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::String(s) => s.len() >= COLD_ARG_THRESHOLD && !is_cold_text_placeholder(s),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => value_estimated_bytes(v) >= COLD_ARG_THRESHOLD,
        _ => false,
    }
}

/// 清理已因压缩/回退离开活动对话的冷换出索引条目，避免 999 轮超长任务中 `ColdOffloadIndex` 线性增长。
pub fn prune_stale_for_agent(store: &mut EntityStore, agent: Entity) {
    let live_ids: Option<std::collections::HashSet<MessageId>> = store
        .get::<AgentConversation>(agent)
        .map(|conv| {
            (0..conv.0.messages().len())
                .filter_map(|i| conv.0.id(i))
                .collect()
        });
    let Some(index) = store.get_resource_mut::<ColdOffloadIndex>() else {
        return;
    };
    match live_ids {
        Some(live) => index
            .entries
            .retain(|&(owner, msg_id), _| owner != agent || live.contains(&msg_id)),
        None => index.entries.retain(|&(owner, _), _| owner != agent),
    }
}

/// 移除已销毁 Agent 的全部冷换出索引条目。
pub fn prune_agent(store: &mut EntityStore, agent: Entity) {
    if let Some(index) = store.get_resource_mut::<ColdOffloadIndex>() {
        index.entries.retain(|&(owner, _), _| owner != agent);
    }
}

/// 空闲收缩时全量修剪：清掉已不在任何活会话历史中的索引条目，返回移除条目数。
///
/// 与按单个 agent 的 [`prune_stale_for_agent`] 区别：覆盖全部所有者——实体已销毁
/// （未走 retire_agent 而直接 despawn 的孤儿条目）或消息已因压缩/回退离开其会话
/// 历史的条目一并回收，避免多会话场景下非目标 agent 的索引在空闲期无限滞留。
/// 实体存活但当前无会话组件（未加载）时无法证明失效，保守保留，防重载后水合失败。
pub fn prune_stale_for_live_agents(store: &mut EntityStore) -> usize {
    let owners: HashSet<Entity> = match store.get_resource::<ColdOffloadIndex>() {
        Some(index) if !index.entries.is_empty() => {
            index.entries.keys().map(|&(owner, _)| owner).collect()
        }
        _ => return 0,
    };
    let mut live: HashSet<(Entity, MessageId)> = HashSet::new();
    for owner in owners {
        if !store.contains(owner) {
            continue;
        }
        match store.get::<AgentConversation>(owner) {
            Some(conv) => {
                live.extend(
                    (0..conv.0.messages().len())
                        .filter_map(|i| conv.0.id(i))
                        .map(|msg_id| (owner, msg_id)),
                );
            }
            None => {
                if let Some(index) = store.get_resource::<ColdOffloadIndex>() {
                    live.extend(
                        index
                            .entries
                            .keys()
                            .copied()
                            .filter(|&(e, _)| e == owner),
                    );
                }
            }
        }
    }
    let Some(index) = store.get_resource_mut::<ColdOffloadIndex>() else {
        return 0;
    };
    let before = index.entries.len();
    index.retain_live(&live);
    let removed = before - index.entries.len();
    if removed > 0 {
        index.entries.shrink_to_fit();
    }
    removed
}

/// 将 `agent` 较早回合的冷文本/图片/大工具调用参数换出至会话 `blobs/` 并收缩内存占用，返回本次释放的估算字节数。
pub fn offload_cold_conversation(
    store: &mut EntityStore,
    agent: Entity,
    keep_recent_turns: usize,
) -> usize {
    prune_stale_for_agent(store, agent);
    let mut freed_bytes = store
        .get_mut_untracked::<AgentConversation>(agent)
        .map_or(0, |conv| conv.0.strip_cold_before_text_in_place());

    let Some(backing) = store.get_resource::<SessionStore>().cloned() else {
        return freed_bytes;
    };
    let cut_idx = {
        let Some(conv) = store.get::<AgentConversation>(agent) else {
            return freed_bytes;
        };
        let msgs = conv.0.messages();
        if msgs.is_empty() {
            return freed_bytes;
        }
        let turn_starts: Vec<usize> = conv
            .0
            .turns()
            .map(|(_, t)| conv.0.start_of(t.start))
            .collect();
        let turn_cut = if turn_starts.len() > keep_recent_turns {
            turn_starts[turn_starts.len() - keep_recent_turns]
        } else {
            0
        };
        // 长单回合（如连续几十次工具调用）同样可能产生数十 MB 冷历史；仅保留尾部窗口热驻留。
        let msg_cut = if msgs.len() > COLD_LONG_TURN_MIN_MESSAGES {
            msgs.len().saturating_sub(COLD_LONG_TURN_KEEP_TAIL)
        } else {
            0
        };
        turn_cut.max(msg_cut)
    };
    if cut_idx == 0 {
        return freed_bytes;
    }

    let mut replacements: Vec<(usize, MessageId, Arc<Message>, Vec<ColdSlot>)> = Vec::new();
    {
        let Some(conv) = store.get::<AgentConversation>(agent) else {
            return 0;
        };
        let existing_idx = store.get_resource::<ColdOffloadIndex>();
        for idx in 0..cut_idx {
            let Some(msg) = conv.0.messages().get(idx) else {
                continue;
            };
            let Some(msg_id) = conv.0.id(idx) else {
                continue;
            };
            if existing_idx.is_some_and(|e| e.entries.contains_key(&(agent, msg_id))) {
                continue;
            }
            match msg.as_ref() {
                Message::User { content } => {
                    let needs_offload = content.iter().any(|part| match part {
                        UserContent::Image(img) => {
                            img.native.is_none()
                                && match &img.data {
                                    DocumentSourceKind::Base64(b) => b.len() >= COLD_IMAGE_THRESHOLD,
                                    DocumentSourceKind::Raw(r) => r.len() >= COLD_IMAGE_THRESHOLD,
                                    _ => false,
                                }
                        }
                        UserContent::ToolResult(tr) => tr.content.iter().any(|b| match b {
                            ToolResultContent::Text(t) => {
                                t.native.is_none()
                                    && t.text.len() >= COLD_TEXT_THRESHOLD
                                    && !is_cold_text_placeholder(&t.text)
                            }
                            ToolResultContent::Image(img) => {
                                img.native.is_none()
                                    && match &img.data {
                                        DocumentSourceKind::Base64(b) => b.len() >= COLD_IMAGE_THRESHOLD,
                                        DocumentSourceKind::Raw(r) => r.len() >= COLD_IMAGE_THRESHOLD,
                                        _ => false,
                                    }
                            }
                            ToolResultContent::Json { .. } => false,
                        }),
                        _ => false,
                    });
                    if !needs_offload {
                        continue;
                    }
                    let mut cloned = (**msg).clone();
                    let mut slots = Vec::new();
                    if let Message::User { content: ref mut parts } = cloned {
                        for (part_idx, part) in parts.iter_mut().enumerate() {
                            match part {
                                UserContent::Image(img) => {
                                    if let Some((artifact, was_raw, orig_bytes)) =
                                        offload_image_field(&backing, img)
                                    {
                                        freed_bytes = freed_bytes.saturating_add(orig_bytes);
                                        slots.push(ColdSlot {
                                            kind: ColdKind::UserImage { part_idx, was_raw },
                                            artifact,
                                            orig_bytes,
                                        });
                                    }
                                }
                                UserContent::ToolResult(tr) => {
                                    for (block_idx, block) in tr.content.iter_mut().enumerate() {
                                        match block {
                                            ToolResultContent::Text(t)
                                                if t.native.is_none()
                                                    && t.text.len() >= COLD_TEXT_THRESHOLD
                                                    && !is_cold_text_placeholder(&t.text) =>
                                            {
                                                let orig_bytes = t.text.len();
                                                if let Ok(artifact) = ziagent_memory::put_artifact(
                                                    &*backing.0,
                                                    t.text.as_bytes(),
                                                    "text/plain; charset=utf-8",
                                                ) {
                                                    t.text = cold_placeholder(&artifact.hash.0, orig_bytes);
                                                    freed_bytes = freed_bytes
                                                        .saturating_add(orig_bytes.saturating_sub(t.text.len()));
                                                    slots.push(ColdSlot {
                                                        kind: ColdKind::ToolText {
                                                            part_idx,
                                                            block_idx,
                                                        },
                                                        artifact,
                                                        orig_bytes,
                                                    });
                                                }
                                            }
                                            ToolResultContent::Image(img) => {
                                                if let Some((artifact, was_raw, orig_bytes)) =
                                                    offload_image_field(&backing, img)
                                                {
                                                    freed_bytes = freed_bytes.saturating_add(orig_bytes);
                                                    slots.push(ColdSlot {
                                                        kind: ColdKind::ToolImage {
                                                            part_idx,
                                                            block_idx,
                                                            was_raw,
                                                        },
                                                        artifact,
                                                        orig_bytes,
                                                    });
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if !slots.is_empty() {
                        replacements.push((idx, msg_id, Arc::new(cloned), slots));
                    }
                }
                Message::Assistant(assistant) => {
                    let needs_offload = assistant.content.iter().any(|part| match part {
                        AssistantContent::ToolCall(tc) => {
                            tc.function.arguments.values().any(arg_should_offload)
                                || tc
                                    .native
                                    .as_ref()
                                    .is_some_and(|n| value_estimated_bytes(&n.item) >= COLD_ARG_THRESHOLD)
                        }
                        AssistantContent::Opaque(opaque) => {
                            !opaque.item.is_null()
                                && value_estimated_bytes(&opaque.item) >= COLD_ARG_THRESHOLD
                        }
                        _ => false,
                    });
                    if !needs_offload {
                        continue;
                    }
                    let mut cloned = (**msg).clone();
                    let mut slots = Vec::new();
                    if let Message::Assistant(ref mut ast) = cloned {
                        for (part_idx, part) in ast.content.iter_mut().enumerate() {
                            match part {
                                AssistantContent::ToolCall(tc) => {
                                    let keys: Vec<String> = tc
                                        .function
                                        .arguments
                                        .iter()
                                        .filter(|(_, v)| arg_should_offload(v))
                                        .map(|(k, _)| k.clone())
                                        .collect();
                                    for key in keys {
                                        if let Some(val) = tc.function.arguments.get(&key)
                                            && let Ok(raw) = serde_json::to_vec(val)
                                            && raw.len() >= COLD_ARG_THRESHOLD
                                            && let Ok(artifact) = ziagent_memory::put_artifact(
                                                &*backing.0,
                                                &raw,
                                                "application/json",
                                            )
                                        {
                                            let orig_bytes = raw.len();
                                            let ph = cold_placeholder(&artifact.hash.0, orig_bytes);
                                            freed_bytes = freed_bytes
                                                .saturating_add(orig_bytes.saturating_sub(ph.len()));
                                            tc.function
                                                .arguments
                                                .insert(key.clone(), serde_json::Value::String(ph));
                                            slots.push(ColdSlot {
                                                kind: ColdKind::AssistantToolArg { part_idx, key },
                                                artifact,
                                                orig_bytes,
                                            });
                                        }
                                    }
                                    if let Some(ref native) = tc.native
                                        && value_estimated_bytes(&native.item) >= COLD_ARG_THRESHOLD
                                        && let Ok(raw) = serde_json::to_vec(native)
                                        && raw.len() >= COLD_ARG_THRESHOLD
                                        && let Ok(artifact) = ziagent_memory::put_artifact(
                                            &*backing.0,
                                            &raw,
                                            "application/json",
                                        )
                                    {
                                        let orig_bytes = raw.len();
                                        tc.native = None;
                                        freed_bytes = freed_bytes.saturating_add(orig_bytes);
                                        slots.push(ColdSlot {
                                            kind: ColdKind::AssistantToolNative { part_idx },
                                            artifact,
                                            orig_bytes,
                                        });
                                    }
                                }
                                AssistantContent::Opaque(opaque)
                                    if !opaque.item.is_null()
                                        && value_estimated_bytes(&opaque.item) >= COLD_ARG_THRESHOLD =>
                                {
                                    if let Ok(raw) = serde_json::to_vec(&opaque.item)
                                        && raw.len() >= COLD_ARG_THRESHOLD
                                        && let Ok(artifact) = ziagent_memory::put_artifact(
                                            &*backing.0,
                                            &raw,
                                            "application/json",
                                        )
                                    {
                                        let orig_bytes = raw.len();
                                        opaque.item = serde_json::Value::Null;
                                        freed_bytes = freed_bytes.saturating_add(orig_bytes);
                                        slots.push(ColdSlot {
                                            kind: ColdKind::AssistantOpaque { part_idx },
                                            artifact,
                                            orig_bytes,
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if !slots.is_empty() {
                        replacements.push((idx, msg_id, Arc::new(cloned), slots));
                    }
                }
                _ => {}
            }
        }
    }

    if replacements.is_empty() {
        return freed_bytes;
    }
    store.init_resource::<ColdOffloadIndex>();
    for (idx, msg_id, slim_msg, slots) in replacements {
        if let Some(conv) = store.get_mut_untracked::<AgentConversation>(agent)
            && conv.0.id(idx) == Some(msg_id)
            && conv.0.swap_cold_message_in_place(idx, slim_msg)
        {
            store
                .resource_mut::<ColdOffloadIndex>()
                .entries
                .insert((agent, msg_id), slots);
        }
    }
    freed_bytes
}

fn apply_slots_to_message(
    backing: &SessionStore,
    msg: &Message,
    slots: &[ColdSlot],
) -> Option<Message> {
    let mut cloned = msg.clone();
    let mut restored_any = false;
    match &mut cloned {
        Message::User { content: parts } => {
            for slot in slots {
                match &slot.kind {
                    ColdKind::ToolText { part_idx, block_idx } => {
                        if let Some(UserContent::ToolResult(tr)) = parts.get_mut(*part_idx)
                            && let Some(ToolResultContent::Text(t)) = tr.content.get_mut(*block_idx)
                            && let Ok(bytes) = ziagent_memory::read_artifact(&*backing.0, &slot.artifact)
                            && let Ok(text) = String::from_utf8(bytes)
                        {
                            t.text = text;
                            restored_any = true;
                        }
                    }
                    ColdKind::ToolImage {
                        part_idx,
                        block_idx,
                        was_raw,
                    } => {
                        if let Some(UserContent::ToolResult(tr)) = parts.get_mut(*part_idx)
                            && let Some(ToolResultContent::Image(img)) = tr.content.get_mut(*block_idx)
                            && restore_image_field(backing, img, &slot.artifact, *was_raw)
                        {
                            restored_any = true;
                        }
                    }
                    ColdKind::UserImage { part_idx, was_raw } => {
                        if let Some(UserContent::Image(img)) = parts.get_mut(*part_idx)
                            && restore_image_field(backing, img, &slot.artifact, *was_raw)
                        {
                            restored_any = true;
                        }
                    }
                    ColdKind::AssistantToolArg { .. }
                    | ColdKind::AssistantToolNative { .. }
                    | ColdKind::AssistantOpaque { .. } => {}
                }
            }
        }
        Message::Assistant(ast) => {
            for slot in slots {
                match &slot.kind {
                    ColdKind::AssistantToolArg { part_idx, key } => {
                        if let Some(AssistantContent::ToolCall(tc)) = ast.content.get_mut(*part_idx)
                            && let Ok(bytes) = ziagent_memory::read_artifact(&*backing.0, &slot.artifact)
                            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
                        {
                            tc.function.arguments.insert(key.clone(), val);
                            restored_any = true;
                        }
                    }
                    ColdKind::AssistantToolNative { part_idx } => {
                        if let Some(AssistantContent::ToolCall(tc)) = ast.content.get_mut(*part_idx)
                            && let Ok(bytes) = ziagent_memory::read_artifact(&*backing.0, &slot.artifact)
                            && let Ok(native) = serde_json::from_slice::<ziagent_core::message::Native>(&bytes)
                        {
                            tc.native = Some(native);
                            restored_any = true;
                        }
                    }
                    ColdKind::AssistantOpaque { part_idx } => {
                        if let Some(AssistantContent::Opaque(opaque)) = ast.content.get_mut(*part_idx)
                            && let Ok(bytes) = ziagent_memory::read_artifact(&*backing.0, &slot.artifact)
                            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
                        {
                            opaque.item = val;
                            restored_any = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => return None,
    }
    restored_any.then_some(cloned)
}

/// 仅对传给模型的一次性 `request_view` 临时还原冷换出内容（零持久化副作用、不回写常驻内存）。
pub fn hydrate_request_view(store: &EntityStore, agent: Entity, conv: &mut Conversation) {
    let Some(index) = store.get_resource::<ColdOffloadIndex>() else {
        return;
    };
    if index.entries.is_empty() {
        return;
    }
    let Some(backing) = store.get_resource::<SessionStore>() else {
        return;
    };
    for (&(owner, msg_id), slots) in &index.entries {
        if owner != agent {
            continue;
        }
        let Some(at) = conv.index_of(msg_id) else {
            continue;
        };
        let Some(msg) = conv.messages().get(at) else {
            continue;
        };
        if let Some(restored) = apply_slots_to_message(backing, msg, slots) {
            conv.swap_cold_message_in_place(at, Arc::new(restored));
        }
    }
}

/// 在 Fork 或导出等需要常驻完整消息的边界，按需将指定 `agent` 内存中的冷载荷全部原地恢复并移出卸载索引。
pub fn hydrate_live_in_place(store: &mut EntityStore, agent: Entity) {
    let Some(backing) = store.get_resource::<SessionStore>().cloned() else {
        return;
    };
    let agent_entries: Vec<(MessageId, Vec<ColdSlot>)> = {
        let Some(index) = store.get_resource_mut::<ColdOffloadIndex>() else {
            return;
        };
        let keys: Vec<(Entity, MessageId)> = index
            .entries
            .keys()
            .copied()
            .filter(|(e, _)| *e == agent)
            .collect();
        keys.into_iter()
            .filter_map(|k| index.entries.remove(&k).map(|slots| (k.1, slots)))
            .collect()
    };
    if agent_entries.is_empty() {
        return;
    }
    let Some(conv) = store.get_mut_untracked::<AgentConversation>(agent) else {
        return;
    };
    for (msg_id, slots) in agent_entries {
        let Some(at) = conv.0.index_of(msg_id) else {
            continue;
        };
        let Some(msg) = conv.0.messages().get(at) else {
            continue;
        };
        if let Some(restored) = apply_slots_to_message(&backing, msg, &slots) {
            conv.0.swap_cold_message_in_place(at, Arc::new(restored));
        }
    }
}

/// 供显示投影读取冷工具文本的安全截断预览（只读前 `max_bytes` 字节，避免全量拉回堆内存）。
pub fn preview_cold_tool_text(
    store: &EntityStore,
    agent: Entity,
    msg_id: MessageId,
    part_idx: usize,
    block_idx: usize,
    max_bytes: usize,
) -> Option<String> {
    let backing = store.get_resource::<SessionStore>()?;
    let index = store.get_resource::<ColdOffloadIndex>()?;
    let slot = index.entries.get(&(agent, msg_id))?.iter().find(|s| {
        matches!(
            s.kind,
            ColdKind::ToolText {
                part_idx: p,
                block_idx: b
            } if p == part_idx && b == block_idx
        )
    })?;
    let bytes = ziagent_memory::read_artifact(&*backing.0, &slot.artifact).ok()?;
    let limit = max_bytes.min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..limit]);
    if bytes.len() > limit {
        Some(format!("{text}\n[已省略其余 {} 字节]", bytes.len() - limit))
    } else {
        Some(text.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ziagent_core::completion::message::{AssistantMessage, Opaque};
    use ziagent_core::conversation::{Author, Conversation, Entry, TurnEnd};
    use ziagent_memory::MemoryStore;

    #[test]
    fn hydrate_request_view_restores_offloaded_assistant_opaque() {
        let backing = Arc::new(MemoryStore::default());
        let mut store = EntityStore::default();
        store.insert_resource(SessionStore(backing));

        let agent = store.spawn();
        let large_text = "x".repeat(COLD_ARG_THRESHOLD + 512);
        let big_opaque = Opaque {
            item: serde_json::json!({"Text": large_text}),
            replay: true,
        };

        let mut conv = Conversation::new();
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
        conv.push(Entry::new(Message::Assistant(AssistantMessage::new(vec![
            AssistantContent::Opaque(big_opaque),
        ]))).by(Author::agent("sub", None)));
        conv.end_turn(TurnEnd::Answered { answer: None });
        // Push recent turn so turn 1 falls outside keep_recent_turns = 1
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
        conv.push(Entry::new(Message::Assistant(AssistantMessage::new(vec![
            AssistantContent::text("ok"),
        ]))).by(Author::agent("sub", None)));
        conv.end_turn(TurnEnd::Answered { answer: None });

        store.insert(agent, AgentConversation(conv));
        let freed = offload_cold_conversation(&mut store, agent, 1);
        assert!(freed >= COLD_ARG_THRESHOLD);

        let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
        match &*view.messages()[1] {
            Message::Assistant(a) => match &a.content[0] {
                AssistantContent::Opaque(o) => assert!(o.item.is_null()),
                other => panic!("expected opaque, got {other:?}"),
            },
            other => panic!("expected assistant, got {other:?}"),
        }

        hydrate_request_view(&store, agent, &mut view);
        match &*view.messages()[1] {
            Message::Assistant(a) => match &a.content[0] {
                AssistantContent::Opaque(o) => assert_eq!(o.item["Text"].as_str().unwrap().len(), COLD_ARG_THRESHOLD + 512),
                other => panic!("expected hydrated opaque, got {other:?}"),
            },
            other => panic!("expected assistant, got {other:?}"),
        }

        // 模拟压缩/回退移除了旧消息后，prune_stale_for_agent 必须回收已失效索引，防 999 轮泄漏
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);
        store.insert(agent, AgentConversation(Conversation::new()));
        prune_stale_for_agent(&mut store, agent);
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 0);
    }

    #[test]
    fn cold_offload_then_system_reminder_splice_hydrates_opaque() {
        let dir = std::env::temp_dir().join(format!(
            "ziagent-cold-splice-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut rt = crate::Runtime::new();
        let backing: Arc<dyn ziagent_memory::Store> = Arc::new(MemoryStore::default());
        let _ = std::fs::remove_dir_all(&dir);
        rt.store.insert_resource(SessionStore(backing));

        let agent = rt.store.spawn();
        let big_sig = "sig_".repeat(COLD_ARG_THRESHOLD / 3);
        let opaque = Opaque {
            item: serde_json::json!({ "ziagent_sdk_part": { "ThoughtSignature": big_sig } }),
            replay: true,
        };
        let mut conv = Conversation::new();
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
        conv.push(
            Entry::new(Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::Opaque(opaque),
            ])))
            .by(Author::agent("main", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
        conv.push(
            Entry::new(Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::text("ok"),
            ])))
            .by(Author::agent("main", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        rt.store.insert(agent, AgentConversation(conv));

        let freed = offload_cold_conversation(&mut rt.store, agent, 1);
        assert!(freed >= COLD_ARG_THRESHOLD);

        // 模拟追加动态 system-reminder 后再通过 hydrated_request_view 构造模型请求
        {
            let conv = rt.store.get_mut::<AgentConversation>(agent).unwrap();
            conv.0.push(
                Entry::new(Message::user("<system-reminder name=\"test\">x</system-reminder>"))
                    .by(Author::plugin("system_reminder")),
            );
        }
        let view = rt.hydrated_request_view(agent).expect("hydrated view");
        match &*view.messages()[1] {
            Message::Assistant(a) => match &a.content[0] {
                AssistantContent::Opaque(o) => {
                    assert!(!o.item.is_null(), "opaque must be hydrated before dispatch");
                    assert!(o.item["ziagent_sdk_part"]["ThoughtSignature"].is_string());
                }
                other => panic!("expected opaque, got {other:?}"),
            },
            other => panic!("expected assistant, got {other:?}"),
        }
    }

    #[test]
    fn cold_offloaded_base64_image_stores_decoded_bytes_and_hydrates() {
        use base64::Engine as _;
        let backing = Arc::new(MemoryStore::default());
        let mut store = EntityStore::default();
        store.insert_resource(SessionStore(backing.clone()));
        let agent = store.spawn();

        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.resize(20 * 1024, 0xAB);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        assert!(b64.len() >= COLD_IMAGE_THRESHOLD);
        let img = Image {
            data: DocumentSourceKind::Base64(b64.clone()),
            media_type: Some(ziagent_core::message::ImageMediaType::PNG),
            detail: None,
            native: None,
        };

        let mut conv = Conversation::new();
        conv.open_turn();
        conv.push(Entry::new(Message::user("look")).by(Author::user()));
        conv.push(
            Entry::new(Message::User {
                content: vec![UserContent::ToolResult(ziagent_core::message::ToolResult {
                    call: ziagent_core::message::CallId::from_wire("call_screenshot"),
                    name: ziagent_core::message::ToolName::new("desktop_screenshot").unwrap(),
                    content: vec![ToolResultContent::Image(img)],
                    is_error: false,
                })],
            })
            .by(Author::user()),
        );
        conv.push(
            Entry::new(Message::Assistant(ziagent_core::message::AssistantMessage::new(vec![
                AssistantContent::text("ok"),
            ])))
            .by(Author::agent("main", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
        conv.end_turn(TurnEnd::Answered { answer: None });
        let msg_id = conv.id(1).unwrap();

        store.insert(agent, AgentConversation(conv));
        let freed = offload_cold_conversation(&mut store, agent, 1);
        assert!(freed >= png.len(), "freed={freed} png={} b64={}", png.len(), b64.len());

        // 产物必须存解码后的原始字节而非 Base64 文本(此前存文本导致客户端占位图)。
        let art = store
            .resource::<ColdOffloadIndex>()
            .tool_image_artifact(agent, msg_id, 0, 0)
            .expect("cold image artifact")
            .clone();
        let stored = ziagent_memory::read_artifact(&*backing, &art).expect("read cold artifact");
        assert_eq!(stored, png);
        assert!(!looks_like_legacy_base64_text(&stored));

        // 水合必须原样还原原始 Base64。
        let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
        hydrate_request_view(&store, agent, &mut view);
        match &*view.messages()[1] {
            Message::User { content } => match &content[0] {
                UserContent::ToolResult(tr) => match &tr.content[0] {
                    ToolResultContent::Image(restored) => {
                        assert_eq!(restored.data, DocumentSourceKind::Base64(b64))
                    }
                    other => panic!("expected image, got {other:?}"),
                },
                other => panic!("expected tool result, got {other:?}"),
            },
            other => panic!("expected user message, got {other:?}"),
        }
    }

    #[test]
    fn cold_restore_accepts_legacy_base64_text_artifacts() {
        use base64::Engine as _;
        let backing = Arc::new(MemoryStore::default());
        let session_backing = SessionStore(backing.clone());
        let mut payload = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        payload.resize(1024, 7);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&payload);
        // 旧版产物:内容是 Base64 文本本身。
        let art = ziagent_memory::put_artifact(&*backing, b64.as_bytes(), "image/png").unwrap();
        let mut img = Image {
            data: DocumentSourceKind::Unknown,
            media_type: Some(ziagent_core::message::ImageMediaType::PNG),
            detail: None,
            native: None,
        };
        assert!(restore_image_field(&session_backing, &mut img, &art, false));
        assert_eq!(img.data, DocumentSourceKind::Base64(b64));
    }

    #[test]
    fn prune_stale_for_live_agents_drops_dead_and_compacted_entries() {
        fn conv_with_big_opaque() -> Conversation {
            let large_text = "x".repeat(COLD_ARG_THRESHOLD + 512);
            let big_opaque = Opaque {
                item: serde_json::json!({"Text": large_text}),
                replay: true,
            };
            let mut conv = Conversation::new();
            conv.open_turn();
            conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
            conv.push(
                Entry::new(Message::Assistant(AssistantMessage::new(vec![
                    AssistantContent::Opaque(big_opaque),
                ])))
                .by(Author::agent("sub", None)),
            );
            conv.end_turn(TurnEnd::Answered { answer: None });
            conv.open_turn();
            conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
            conv.push(
                Entry::new(Message::Assistant(AssistantMessage::new(vec![
                    AssistantContent::text("ok"),
                ])))
                .by(Author::agent("sub", None)),
            );
            conv.end_turn(TurnEnd::Answered { answer: None });
            conv
        }

        let backing = Arc::new(MemoryStore::default());
        let mut store = EntityStore::default();
        store.insert_resource(SessionStore(backing));
        let a = store.spawn();
        let b = store.spawn();
        store.insert(a, AgentConversation(conv_with_big_opaque()));
        store.insert(b, AgentConversation(conv_with_big_opaque()));
        assert!(offload_cold_conversation(&mut store, a, 1) >= COLD_ARG_THRESHOLD);
        assert!(offload_cold_conversation(&mut store, b, 1) >= COLD_ARG_THRESHOLD);
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 2);

        // 两会话消息都存活：不修剪。
        assert_eq!(prune_stale_for_live_agents(&mut store), 0);
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 2);

        // b 模拟压缩后历史被整体替换：其条目回收，a 不受影响。
        store.insert(b, AgentConversation(Conversation::new()));
        assert_eq!(prune_stale_for_live_agents(&mut store), 1);
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);

        // a 实体直接销毁（未走 retire）：孤儿条目回收。
        assert!(store.despawn(a));
        assert_eq!(prune_stale_for_live_agents(&mut store), 1);
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 0);
    }

    #[test]
    fn tool_text_between_2_and_4_kib_offloads_and_hydrates() {
        let text = "y".repeat(3 * 1024);
        assert!(text.len() >= COLD_TEXT_THRESHOLD && text.len() < 4 * 1024);
        let backing = Arc::new(MemoryStore::default());
        let mut store = EntityStore::default();
        store.insert_resource(SessionStore(backing));
        let agent = store.spawn();

        let mut conv = Conversation::new();
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
        conv.push(
            Entry::new(Message::User {
                content: vec![UserContent::ToolResult(ziagent_core::message::ToolResult {
                    call: ziagent_core::message::CallId::from_wire("call_big_text"),
                    name: ziagent_core::message::ToolName::new("big_tool").unwrap(),
                    content: vec![ToolResultContent::Text(
                        ziagent_core::message::Text::new(text.clone()),
                    )],
                    is_error: false,
                })],
            })
            .by(Author::user()),
        );
        conv.push(
            Entry::new(Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::text("ok"),
            ])))
            .by(Author::agent("main", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
        conv.end_turn(TurnEnd::Answered { answer: None });
        store.insert(agent, AgentConversation(conv));

        let freed = offload_cold_conversation(&mut store, agent, 1);
        assert!(freed >= COLD_TEXT_THRESHOLD, "freed={freed}");
        assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);

        let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
        match &*view.messages()[1] {
            Message::User { content } => match &content[0] {
                UserContent::ToolResult(tr) => match &tr.content[0] {
                    ToolResultContent::Text(t) => {
                        assert!(is_cold_text_placeholder(&t.text), "got {}", t.text)
                    }
                    other => panic!("expected tool text, got {other:?}"),
                },
                other => panic!("expected tool result, got {other:?}"),
            },
            other => panic!("expected user message, got {other:?}"),
        }

        hydrate_request_view(&store, agent, &mut view);
        match &*view.messages()[1] {
            Message::User { content } => match &content[0] {
                UserContent::ToolResult(tr) => match &tr.content[0] {
                    ToolResultContent::Text(t) => assert_eq!(t.text, text),
                    other => panic!("expected tool text, got {other:?}"),
                },
                other => panic!("expected tool result, got {other:?}"),
            },
            other => panic!("expected user message, got {other:?}"),
        }
    }
}
