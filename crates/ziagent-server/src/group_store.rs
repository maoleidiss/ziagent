//! 持久多 Bot 群聊磁盘存储（`~/.ziagent/groups/<group_id>/{group.json, messages.jsonl, tasks.json, cycle.json}`）。
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn default_groups_root() -> Result<PathBuf, String> {
    ziagent_core::paths::ziagent_home_dir()
        .map(|h| h.join("groups"))
        .ok_or_else(|| "找不到用户主目录以保存群聊数据".to_owned())
}

pub(crate) fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败 {}：{e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
        f.write_all(bytes).map_err(|e| format!("写入失败：{e}"))?;
        f.sync_all().ok();
    }
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换目标文件失败 {}：{e}", path.display())
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BotRef {
    #[serde(default = "default_scope")]
    pub scope: String,
    pub name: String,
}

fn default_scope() -> String {
    "global".to_owned()
}

impl BotRef {
    pub fn key(&self) -> String {
        format!("{}:{}", self.scope, self.name)
    }

    pub fn parse_key(raw: &str) -> Option<Self> {
        let (scope, name) = raw.split_once(':')?;
        let scope = scope.trim();
        let name = name.trim();
        if (scope == "global" || scope == "project") && !name.is_empty() {
            Some(Self {
                scope: scope.to_owned(),
                name: name.to_owned(),
            })
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupRecord {
    pub id: String,
    pub name: String,
    pub members: Vec<BotRef>,
    pub coordinator: BotRef,
    #[serde(default = "default_round_limit")]
    pub auto_round_limit: u32,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub topic_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_message_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sender_name: Option<String>,
    #[serde(default)]
    pub waiting_for_user: bool,
    /// 群聊共享项目工作区绝对路径（所有群成员 Bot 在此同一目录零 Worktree、零文件锁并行协作）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

fn default_round_limit() -> u32 {
    32
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMessage {
    pub seq: u64,
    pub id: String,
    pub sender_kind: String, // user | bot | system | group
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_bot: Option<BotRef>,
    pub sender_label: String,
    pub kind: String, // chat | task_assigned | question | task_finished | notice | cross_group
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<BotRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_group_name: Option<String>,
    #[serde(default)]
    pub cycle_id: u64,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_summary: Option<String>,
}

impl GroupMessage {
    pub fn build(
        sender_kind: &str,
        sender_bot: Option<BotRef>,
        sender_label: impl Into<String>,
        kind: &str,
        content: impl Into<String>,
        cycle_id: u64,
        created_at_ms: u64,
    ) -> Self {
        Self {
            sender_kind: sender_kind.into(),
            sender_bot,
            sender_label: sender_label.into(),
            kind: kind.into(),
            content: content.into(),
            cycle_id,
            created_at_ms,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupTask {
    pub id: String,
    pub title: String,
    pub instructions: String,
    pub assignee: BotRef,
    pub created_by: BotRef,
    pub status: String, // open | done | failed | cancelled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub cycle_id: u64,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCycleState {
    #[serde(default)]
    pub cycle_id: u64,
    #[serde(default)]
    pub auto_rounds_used: u32,
    #[serde(default)]
    pub limited: bool,
    #[serde(default)]
    pub round_limit_id: String,
    #[serde(default)]
    pub last_seen_seq: HashMap<String, u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberLiveState {
    pub bot_key: String,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub queued: usize,
    #[serde(default)]
    pub partial_text: String,
    #[serde(default)]
    pub partial_reasoning: String,
    #[serde(default)]
    pub active_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_task_title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSummary {
    pub group: GroupRecord,
    pub active_count: usize,
    pub auto_rounds_used: u32,
    pub limited: bool,
    pub open_tasks: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupView {
    pub group: GroupRecord,
    pub messages: Vec<GroupMessage>,
    pub tasks: Vec<GroupTask>,
    pub cycle: GroupCycleState,
    pub active_members: Vec<MemberLiveState>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct GroupCreateRequest {
    pub name: String,
    pub members: Vec<BotRef>,
    pub coordinator: BotRef,
    #[serde(default)]
    pub auto_round_limit: Option<u32>,
    #[serde(default)]
    pub workspace: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct GroupUpdateRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub members: Option<Vec<BotRef>>,
    #[serde(default)]
    pub coordinator: Option<BotRef>,
    #[serde(default)]
    pub auto_round_limit: Option<u32>,
    #[serde(default)]
    pub workspace: Option<String>,
}

pub fn valid_group_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn group_dir(root: &Path, id: &str) -> PathBuf {
    root.join(id)
}

pub fn normalize_unique_members(members: Vec<BotRef>) -> Result<Vec<BotRef>, String> {
    let mut seen = HashSet::new();
    let mut clean = Vec::new();
    for mut m in members {
        m.scope = if m.scope.trim() == "project" {
            "project".into()
        } else {
            "global".into()
        };
        m.name = m.name.trim().to_owned();
        if m.name.is_empty() {
            continue;
        }
        if seen.insert(m.key()) {
            clean.push(m);
        }
    }
    if clean.len() < 2 {
        return Err("群聊至少需要选择 2 个不同的 Bot".into());
    }
    if clean.len() > 12 {
        return Err("单个群聊最多支持 12 个 Bot".into());
    }
    Ok(clean)
}

pub fn list_groups(root: &Path) -> Result<Vec<GroupRecord>, String> {
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("读取群聊目录失败：{e}")),
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let cfg = p.join("group.json");
        if let Ok(bytes) = fs::read(&cfg)
            && let Ok(rec) = serde_json::from_slice::<GroupRecord>(&bytes)
        {
            out.push(rec);
        }
    }
    out.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

pub fn load_group(root: &Path, id: &str) -> Result<GroupRecord, String> {
    if !valid_group_id(id) {
        return Err("群聊 ID 无效".into());
    }
    let path = group_dir(root, id).join("group.json");
    let bytes = fs::read(&path).map_err(|_| format!("未找到群聊：{id}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("群聊配置解析失败：{e}"))
}

pub fn save_group(root: &Path, record: &GroupRecord) -> Result<(), String> {
    if !valid_group_id(&record.id) {
        return Err("群聊 ID 无效".into());
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    write_atomic_file(&group_dir(root, &record.id).join("group.json"), &bytes)
}

pub fn delete_group_dir(root: &Path, id: &str) -> Result<bool, String> {
    if !valid_group_id(id) {
        return Err("群聊 ID 无效".into());
    }
    let dir = group_dir(root, id);
    if !dir.exists() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("删除群聊目录失败：{e}"))?;
    Ok(true)
}

pub fn load_messages(root: &Path, id: &str) -> Result<Vec<GroupMessage>, String> {
    load_messages_since(root, id, 0)
}

/// 增量加载 `seq > after_seq` 的群消息，跳过历史全量反序列化开销。
pub fn load_messages_since(
    root: &Path,
    id: &str,
    after_seq: u64,
) -> Result<Vec<GroupMessage>, String> {
    let path = group_dir(root, id).join("messages.jsonl");
    let file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("读取群消息失败：{e}")),
    };
    let reader = std::io::BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // 轻量前缀提取 `"seq":<num>`，避免对已读历史消息做完整 serde 反序列化。
        if after_seq > 0
            && let Some(pos) = trimmed.find("\"seq\":")
        {
            let digits: String = trimmed[pos + 6..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(seq) = digits.parse::<u64>()
                && seq <= after_seq
            {
                continue;
            }
        }
        if let Ok(msg) = serde_json::from_str::<GroupMessage>(trimmed)
            && (after_seq == 0 || msg.seq > after_seq)
        {
            out.push(msg);
        }
    }
    Ok(out)
}

fn last_message_seq(path: &Path) -> Result<u64, String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("读取群消息失败：{e}")),
    };
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if len == 0 {
        return Ok(0);
    }
    // 优先 O(1) 读取末尾 16 KiB 查找最后一条完整 JSONL；若单条超长再回退全量读取。
    let tail_len = len.min(16 * 1024);
    let start = len - tail_len;
    file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(tail_len as usize);
    file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(seq) = v.get("seq").and_then(serde_json::Value::as_u64)
        {
            return Ok(seq);
        }
        break;
    }
    if start == 0 {
        return Ok(0);
    }
    // 回退：单条消息超过 16 KiB 时回退全扫描
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let reader = std::io::BufReader::new(file);
    let mut last = 0u64;
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(seq) = v.get("seq").and_then(serde_json::Value::as_u64)
        {
            last = seq;
        }
    }
    Ok(last)
}

pub fn append_message(root: &Path, id: &str, msg: &mut GroupMessage) -> Result<(), String> {
    let dir = group_dir(root, id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("messages.jsonl");
    let next_seq = last_message_seq(&path)?.saturating_add(1);
    msg.seq = next_seq;
    if msg.id.trim().is_empty() {
        msg.id = format!("gm_{}", uuid::Uuid::new_v4().simple());
    }
    if msg.created_at_ms == 0 {
        msg.created_at_ms = now_ms();
    }
    let line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("写入群消息失败：{e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("写入群消息失败：{e}"))?;
    Ok(())
}

pub fn clear_messages_file(root: &Path, id: &str) -> Result<(), String> {
    let path = group_dir(root, id).join("messages.jsonl");
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("清空群消息失败：{e}"))?;
    }
    Ok(())
}

pub fn load_tasks(root: &Path, id: &str) -> Result<Vec<GroupTask>, String> {
    let path = group_dir(root, id).join("tasks.json");
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("读取群任务失败：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("读取群任务失败：{e}")),
    }
}

pub fn save_tasks(root: &Path, id: &str, tasks: &[GroupTask]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(tasks).map_err(|e| e.to_string())?;
    write_atomic_file(&group_dir(root, id).join("tasks.json"), &bytes)
}

pub fn load_cycle(root: &Path, id: &str) -> Result<GroupCycleState, String> {
    let path = group_dir(root, id).join("cycle.json");
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("读取群回合状态失败：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(GroupCycleState::default()),
        Err(e) => Err(format!("读取群回合状态失败：{e}")),
    }
}

pub fn save_cycle(root: &Path, id: &str, cycle: &GroupCycleState) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(cycle).map_err(|e| e.to_string())?;
    write_atomic_file(&group_dir(root, id).join("cycle.json"), &bytes)
}
