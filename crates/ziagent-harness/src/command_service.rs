//! 客户端命令的单一入口。所有执行仍走 LiveSession、Incoming 和原 Stage。
use crate::{
    HarnessError,
    live::{LiveSession, SessionView},
    strategies::GoalCriterion,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ziagent_core::execution::{ArtifactRef, EventPage, Failure, FailureCode, RunBudget};
mod apply;
mod slash;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    #[default]
    Steer,
    Queue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyMode {
    Normal,
    Plan,
    Explore,
    Swarm,
}

impl StrategyMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Plan => "plan",
            Self::Explore => "explore",
            Self::Swarm => "swarm",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryCommand {
    List { #[serde(default)] query: String },
    Pending,
    Approve { id: String },
    Revoke { key: String, version: u64 },
    UserList { #[serde(default)] query: String },
    UserRevoke { key: String, version: u64 },
    UserPrune,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TodoCommand {
    Show,
    Plan { text: String },
    Require { enabled: bool },
    SetCollapsed { collapsed: bool },
    Clear,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvolveCommand {
    Status,
    Plan { #[serde(default)] goal: Option<String> },
    Approve { id: String },
    Reject { id: String },
    Prune,
    Bench,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImageInput {
    pub label: String,
    pub media_type: String,
    pub base64: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AttachmentInput {
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub base64: Option<String>,
    #[serde(default)]
    pub blob_sha256: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Submit {
        text: String,
        #[serde(default)]
        images: Vec<ImageInput>,
        #[serde(default)]
        attachments: Vec<AttachmentInput>,
        #[serde(default)]
        mode: InputMode,
        effort: Option<String>,
    },
    AgentMessage {
        agent_id: String,
        text: String,
        #[serde(default)]
        mode: InputMode,
    },
    Slash {
        input: String,
        #[serde(default)]
        images: Vec<ImageInput>,
        #[serde(default)]
        attachments: Vec<AttachmentInput>,
        #[serde(default)]
        mode: InputMode,
        #[serde(default)]
        effort: Option<String>,
    },
    Cancel,
    CancelRun {
        expected_run_id: String,
    },
    RetryInterrupted,
    RecallPendingInput {
        id: String,
    },
    PromotePendingInput {
        id: String,
    },
    YieldActiveTool,
    SetOutputStyle {
        style: String,
    },
    SetContentStyle {
        style: String,
    },
    PinConstraint {
        text: String,
    },
    RemoveConstraint {
        index: usize,
    },
    Model {
        name: String,
    },
    Effort {
        value: String,
    },
    ProbeModels,
    Mode {
        mode: StrategyMode,
        enabled: bool,
    },
    AgentLimit {
        limit: usize,
    },
    Budget {
        budget: RunBudget,
    },
    ResetExplore,
    Goal {
        condition: String,
        #[serde(default)]
        criteria: Vec<GoalCriterion>,
        #[serde(default = "default_goal_steps")]
        max_continuations: u32,
    },
    ClearGoal,
    Compact {
        #[serde(default, deserialize_with = "deserialize_null_default")]
        focus: String,
    },
    Uncompact,
    SetCompaction {
        #[serde(default)]
        auto_compact: Option<bool>,
        #[serde(default)]
        clear_percent: Option<u8>,
        #[serde(default)]
        summary_percent: Option<u8>,
        #[serde(default)]
        keep_percent: Option<u8>,
    },
    SetContextLimit {
        #[serde(default)]
        limit: Option<u64>,
    },
    ContextTree,
    Rewind {
        message_id: String,
        #[serde(default)]
        before: bool,
        #[serde(default)]
        restore_files: bool,
    },
    RefreshContext,
    Answer {
        batch: String,
        question: String,
        text: String,
        #[serde(default)]
        custom: bool,
    },
    SkipQuestion {
        batch: String,
        reason: String,
    },
    Session,
    SetDynamicPrompt {
        tag: String,
        text: String,
    },
    SetToolTier {
        tier: String,
    },
    SetEntrypoint {
        profile: crate::entrypoint::EntrypointProfile,
    },
    PreviewAck {
        seq: u64,
        #[serde(default)]
        tab_id: Option<String>,
        ok: bool,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        open_tabs: Vec<crate::desktop_preview::PreviewTabSummary>,
    },
    PreviewInteraction {
        kind: String,
        #[serde(default)]
        tab_id: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        summary: Option<String>,
    },
    RenameSession { title: String },
    SetShell { shell: Option<String> },
    Agents,
    Bots,
    Trace,
    Usage,
    Todo { operation: TodoCommand },
    Evolve { operation: EvolveCommand },
    Memory { operation: MemoryCommand },
    Events {
        after: Option<u64>,
        #[serde(default = "default_page_size")]
        limit: usize,
    },
    Artifact {
        reference: ArtifactRef,
    },
    #[serde(skip)]
    Shutdown,
}

pub(crate) fn default_goal_steps() -> u32 {
    100_000
}
fn default_page_size() -> usize {
    100
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(|opt| opt.unwrap_or_default())
}

impl Command {
    pub fn submit(text: impl Into<String>) -> Self {
        Self::Submit {
            text: text.into(),
            images: Vec::new(),
            attachments: Vec::new(),
            mode: InputMode::Steer,
            effort: None,
        }
    }

    pub fn goal(condition: String) -> Self {
        Self::Goal {
            condition,
            criteria: Vec::new(),
            max_continuations: default_goal_steps(),
        }
    }

    pub fn changes_session(&self) -> bool {
        match self {
            Self::Slash {
                input,
                images,
                attachments,
                ..
            } if images.is_empty() && attachments.is_empty() => !is_readonly_slash(input),
            Self::Session
            | Self::Agents
            | Self::Bots
            | Self::Trace
            | Self::Usage
            | Self::ContextTree
            | Self::Todo {
                operation: TodoCommand::Show | TodoCommand::SetCollapsed { .. },
            }
            | Self::Evolve { operation: EvolveCommand::Status | EvolveCommand::Bench }
            | Self::Events { .. }
            | Self::Artifact { .. }
            | Self::Memory {
                operation:
                    MemoryCommand::List { .. }
                    | MemoryCommand::Pending
                    | MemoryCommand::UserList { .. },
            } => false,
            _ => true,
        }
    }

    /// 来源策略（与回执策略 `changes_session` 分离）：仅产生用户输入的命令在受理点切换会话入口。
    /// 查询/回放/冲突/取消/只读斜杠/显式配置类命令一律不隐式切换，避免跨端重放改掉当前入口与动态尾注；
    /// `Queue` 提交的来源随排队输入保存，实际被消费（自动出队/显式提升）时才生效。
    pub fn updates_origin(&self) -> bool {
        match self {
            Self::Submit { mode, .. } => *mode == InputMode::Steer,
            Self::Slash {
                input,
                images,
                attachments,
                ..
            } => !(images.is_empty() && attachments.is_empty()) || !is_readonly_slash(input),
            Self::Answer { .. } | Self::SkipQuestion { .. } => true,
            _ => false,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRequest {
    #[serde(default)]
    pub request_id: Option<String>,
    pub command: Command,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", content = "data")]
pub enum Reply {
    Accepted { run_id: Option<String> },
    Session(Box<SessionView>),
    Data(Value),
    Events(EventPage),
    Artifact(Vec<u8>),
    Closed,
}

pub struct CommandService {
    session: LiveSession,
    /// 已受理但尚未被消费的排队（Queue）输入来源，键为请求编号，FIFO 上限 64。
    pending_origins: Vec<(String, crate::entrypoint::EntrypointProfile)>,
}

impl CommandService {
    pub fn new(session: LiveSession) -> Self {
        Self {
            session,
            pending_origins: Vec::new(),
        }
    }

    /// 探测快照（留在会话内取三件套；慢探测本体由 Worker 在循环外执行）。
    pub fn probe_snapshot(&self) -> Result<crate::live::ProbeSnapshot, Failure> {
        self.session.probe_snapshot().map_err(|e| e.failure())
    }

    /// 探测完成回写：成功应用展开（选择/模板已变则只回 ids），失败按错误回 Failure。
    pub fn finish_probe(
        &mut self,
        snapshot: &crate::live::ProbeSnapshot,
        result: Result<Vec<String>, String>,
    ) -> Result<Reply, Failure> {
        match result {
            Ok(ids) => {
                let ids = self
                    .session
                    .apply_probe(snapshot, ids)
                    .map_err(|e| e.failure())?;
                Ok(Reply::Data(json!({"model_ids": ids})))
            }
            Err(message) => Err(failure(FailureCode::Timeout, message)),
        }
    }

    pub fn tick(&mut self) -> Result<(), HarnessError> {
        if self.pending_origins.is_empty() {
            return self.session.tick();
        }
        let before = self.session.pending_request_ids();
        let result = self.session.tick();
        if result.is_ok() {
            self.apply_consumed_pending_origins(before);
        }
        result
    }
    pub async fn wait_and_tick(&mut self) -> Result<(), HarnessError> {
        if self.pending_origins.is_empty() {
            return self.session.wait_and_tick().await;
        }
        let before = self.session.pending_request_ids();
        let result = self.session.wait_and_tick().await;
        if result.is_ok() {
            self.apply_consumed_pending_origins(before);
        }
        result
    }

    /// 排队输入被运行时自动消费（离开待发队列且未被显式抽回/提升处理）时，在其被接纳点生效来源。
    fn apply_consumed_pending_origins(&mut self, before: Vec<String>) {
        let after = self.session.pending_request_ids();
        let consumed: Vec<String> = self
            .pending_origins
            .iter()
            .map(|(id, _)| id.clone())
            .filter(|id| before.contains(id) && !after.contains(id))
            .collect();
        for id in consumed {
            if let Some(profile) = take_stored_origin(&mut self.pending_origins, &id) {
                let resolved =
                    resolve_origin_entrypoint(self.session.entrypoint_profile(), profile);
                self.session.set_active_entrypoint(resolved);
            }
        }
        self.pending_origins.retain(|(id, _)| after.contains(id));
    }
    pub fn is_busy(&self) -> bool {
        self.session.is_busy()
    }
    pub fn view(&mut self) -> SessionView {
        self.session.view()
    }
    pub fn event_revision(&self) -> u64 {
        self.session.event_revision()
    }
    pub fn first_token_epoch(&self) -> u64 {
        self.session.first_token_epoch()
    }
    pub fn visible_epoch(&self) -> u64 {
        self.session.visible_epoch()
    }
    pub fn shutdown(&mut self) -> Result<(), HarnessError> {
        self.session.shutdown()
    }
    pub fn shutdown_for_restart(&mut self) -> Result<(), HarnessError> {
        self.session.shutdown_for_restart()
    }
    pub fn model_config(&self) -> Option<ziagent_provider::ModelConfig> {
        self.session.active_model_config().cloned()
    }
    pub fn sync_global_compaction_policy(
        &mut self,
        clear_limit: bool,
        clear_summary: bool,
        clear_keep: bool,
    ) {
        self.session
            .sync_global_compaction_policy(clear_limit, clear_summary, clear_keep);
    }
    pub fn sync_global_effort_policy(&mut self) {
        self.session.sync_global_effort_policy();
    }
    pub fn reload_models(&mut self, config: ziagent_provider::ModelConfig) -> Result<(), HarnessError> {
        self.session.reload_models(config)
    }

    pub fn shrink_idle_caches(&mut self) {
        self.session.shrink_idle_caches();
    }

    pub fn flush(&mut self) -> Result<(), HarnessError> {
        self.session.flush()
    }

    pub async fn execute(&mut self, request: CommandRequest) -> Result<Reply, Failure> {
        self.execute_with_origin(request, None).await
    }

    /// 带来源执行的命令入口：来源只在无回执命中的新鲜执行上生效（回放/冲突在回执层先行返回，
    /// 天然不产生入口副作用）；`Queue` 提交不立即生效，来源随排队输入保存待消费时生效。
    pub async fn execute_with_origin(
        &mut self,
        request: CommandRequest,
        origin: Option<crate::entrypoint::EntrypointProfile>,
    ) -> Result<Reply, Failure> {
        let origin_policy = request.command.updates_origin();
        let queued_submit = matches!(
            &request.command,
            Command::Submit {
                mode: InputMode::Queue,
                ..
            }
        );
        let receipt = if let Some(id) = request
            .request_id
            .filter(|_| request.command.changes_session())
        {
            if id.is_empty()
                || id.len() > 96
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(failure(
                    FailureCode::InvalidRequest,
                    "request_id 需要 1–96 个 ASCII 字母、数字、点、下划线或连字符",
                ));
            }
            let bytes = serde_json::to_vec(&request.command)
                .map_err(|e| failure(FailureCode::InvalidRequest, e.to_string()))?;
            let hash = ziagent_core::tool::content_hash(&bytes).0;
            if let Some(old) = self.session.command_receipt(&id).map_err(|e| e.failure())? {
                if old["fingerprint"].as_str() != Some(hash.as_str()) {
                    return Err(failure(
                        FailureCode::Conflict,
                        "request_id 已绑定另一条命令",
                    ));
                }
                if old.get("__receipt_evicted").and_then(Value::as_bool) == Some(true) {
                    return Err(failure(
                        FailureCode::Conflict,
                        "该命令已执行且回执已淘汰，请用新的意图 ID 重新发起",
                    ));
                }
                if let Some(result) = old.get("result") {
                    return serde_json::from_value::<Result<Reply, Failure>>(result.clone())
                        .map_err(|e| failure(FailureCode::PersistenceFailed, e.to_string()))?;
                }
                return Err(failure(
                    FailureCode::Conflict,
                    "该命令已登记，终态未保存。请按事件游标核对执行结果",
                ));
            }
            self.session
                .record_command_buffered(
                    "command.admitted",
                    json!({"request_id":id,"fingerprint":hash}),
                )
                .map_err(|e| e.failure())?;
            Some((id, hash))
        } else {
            None
        };
        if let Some(origin_profile) = origin {
            if origin_policy {
                let resolved =
                    resolve_origin_entrypoint(self.session.entrypoint_profile(), origin_profile);
                self.session.set_active_entrypoint(resolved);
            } else if queued_submit {
                if let Some((id, _)) = &receipt {
                    store_pending_origin(
                        &mut self.pending_origins,
                        id.clone(),
                        resolve_origin_entrypoint(
                            self.session.entrypoint_profile(),
                            origin_profile,
                        ),
                    );
                }
            }
        }
        let delivery_id = receipt.as_ref().map(|(id, _)| format!("command:{id}"));
        let result = self
            .apply(request.command, delivery_id)
            .await
            .map_err(|e| e.failure());
        if let Some((id, hash)) = receipt {
            if let Err(e) = self.session.record_command(
                "command.completed",
                json!({
                    "request_id":id,"fingerprint":hash,"result":result,
                }),
            ) {
                ziagent_core::telemetry::diagnostic::event(
                    "command.completed_persist_failed",
                    json!({"request_id": id, "error": e.to_string()}),
                );
            }
        }
        result
    }

}

/// 会话外慢探测（仅网络调用；12 秒超时由 Worker 侧施加）。
pub async fn run_probe(
    snapshot: &crate::live::ProbeSnapshot,
) -> Result<Vec<String>, String> {
    LiveSession::probe_outside(snapshot)
        .await
        .map_err(|e| e.to_string())
}

pub(super) fn resolve_origin_entrypoint(
    current: crate::entrypoint::EntrypointProfile,
    mut origin: crate::entrypoint::EntrypointProfile,
) -> crate::entrypoint::EntrypointProfile {
    use crate::entrypoint::{ClientPlatform, EntrypointKind, FormFactor};
    if origin.platform == ClientPlatform::Unknown {
        origin.platform = current.platform;
    }
    if origin.form_factor == FormFactor::Unknown {
        origin.form_factor = current.form_factor;
    }
    if current.kind == EntrypointKind::MobileMuse && origin.kind == EntrypointKind::MobileChat {
        origin.kind = current.kind;
    }
    origin
}

pub(super) fn store_pending_origin(
    map: &mut Vec<(String, crate::entrypoint::EntrypointProfile)>,
    id: String,
    profile: crate::entrypoint::EntrypointProfile,
) {
    map.retain(|(k, _)| k != &id);
    if map.len() >= 64 {
        map.remove(0);
    }
    map.push((id, profile));
}

pub(super) fn take_stored_origin(
    map: &mut Vec<(String, crate::entrypoint::EntrypointProfile)>,
    id: &str,
) -> Option<crate::entrypoint::EntrypointProfile> {
    let pos = map.iter().position(|(k, _)| k == id)?;
    Some(map.remove(pos).1)
}

#[cfg(test)]
mod origin_policy_tests {
    use super::*;

    fn submit(mode: InputMode) -> Command {
        Command::Submit {
            text: "hi".into(),
            images: Vec::new(),
            attachments: Vec::new(),
            mode,
            effort: None,
        }
    }

    #[test]
    fn only_user_input_commands_update_origin() {
        assert!(submit(InputMode::Steer).updates_origin());
        assert!(!submit(InputMode::Queue).updates_origin());
        assert!(
            Command::Slash {
                input: "/status".into(),
                images: Vec::new(),
                attachments: Vec::new(),
                mode: InputMode::Steer,
                effort: None,
            }
            .updates_origin() == false
        );
        assert!(
            Command::Slash {
                input: "继续做".into(),
                images: Vec::new(),
                attachments: Vec::new(),
                mode: InputMode::Steer,
                effort: None,
            }
            .updates_origin()
        );
        assert!(
            Command::Answer {
                batch: "b".into(),
                question: "q".into(),
                text: "a".into(),
                custom: false,
            }
            .updates_origin()
        );
        for cmd in [
            Command::Cancel,
            Command::Session,
            Command::Usage,
            Command::ProbeModels,
            Command::SetEntrypoint {
                profile: crate::entrypoint::EntrypointProfile::default(),
            },
        ] {
            assert!(!cmd.updates_origin(), "{cmd:?} 不得隐式切换入口");
        }
    }

    #[test]
    fn stored_origin_fifo_take() {
        let mut map = Vec::new();
        let p = crate::entrypoint::EntrypointProfile::default();
        store_pending_origin(&mut map, "r1".into(), p.clone());
        store_pending_origin(&mut map, "r1".into(), p.clone());
        assert_eq!(map.len(), 1);
        assert!(take_stored_origin(&mut map, "r1").is_some());
        assert!(take_stored_origin(&mut map, "r1").is_none());
    }
}

fn split_first_word(s: &str) -> (&str, &str) {
    let trimmed = s.trim_start();
    match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    }
}

pub(super) fn parse_token_limit(raw: &str) -> Option<u64> {
    let clean = raw.trim().to_ascii_lowercase();
    if let Some(num) = clean.strip_suffix('k') {
        num.trim().parse::<u64>().ok().filter(|&v| v > 0).and_then(|v| v.checked_mul(1000))
    } else if let Some(num) = clean.strip_suffix('m') {
        num.trim()
            .parse::<u64>()
            .ok()
            .filter(|&v| v > 0)
            .and_then(|v| v.checked_mul(1_000_000))
    } else {
        clean.parse::<u64>().ok().filter(|&v| v > 0)
    }
}

pub(super) fn is_readonly_slash(input: &str) -> bool {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return false;
    }
    let (head, rest) = split_first_word(trimmed);
    let head = head.to_ascii_lowercase();
    matches!(
        (head.as_str(), rest.to_ascii_lowercase().as_str()),
        ("/help", _)
            | ("/status", "")
            | ("/goal", "" | "status")
            | ("/todo", "" | "show")
            | ("/context", "" | "tree")
            | ("/model", "")
            | ("/effort", "")
            | ("/agents", "")
            | ("/bots" | "/bot", "")
            | ("/hooks", "" | "status" | "list" | "replay" | "audit")
            | ("/usage", _)
            | ("/explore", "status")
            | ("/evolve", "" | "status" | "bench")
            | ("/memory", "" | "pending")
    ) || (head == "/memory" && (rest == "list" || rest.starts_with("list ")))
}

pub(super) fn slash_help_payload() -> Value {
    json!({
        "help": {
            "everyday": [
                { "cmd": "/compact", "desc": "压缩上下文，释放窗口空间" },
                { "cmd": "/goal <条件>", "desc": "设定完成条件，达成才算完" },
                { "cmd": "/plan", "desc": "先只读调研，输出可审阅的实施方案" },
                { "cmd": "/model", "desc": "查看或切换模型" },
                { "cmd": "/effort", "desc": "查看或调整思考深度" },
                { "cmd": "/normal", "desc": "清除模式叠加，恢复默认" },
            ],
            "combinable": [
                { "cmd": "/goal <条件|clear>", "desc": "声明 Session 级完成条件并自动跨轮核验" },
                { "cmd": "/plan [on|off]", "desc": "调研后直接在对话中流式输出实施方案（草稿文件只写临时路径）" },
                { "cmd": "/explore status", "desc": "查看探索账本摘要（探索已内化到计划模式）" },
                { "cmd": "/swarm [on|off]", "desc": "代理模式：多代理协作与共享任务板" },
                { "cmd": "/todo [目标|show|require|off|clear]", "desc": "先制定分阶段 To-Do List 再执行" },
                { "cmd": "/effort [档位|budget:N]", "desc": "查看、切换会话思考强度或单次覆盖" },
                { "cmd": "/normal", "desc": "清除策略叠加，切回普通默认模式" },
            ],
            "controls": [
                { "cmd": "/model [名称|probe]", "desc": "查看、切换模型或探测目录" },
                { "cmd": "/compact [重点|threshold ...]", "desc": "触发上下文摘要压缩或调整触发/保留阈值" },
                { "cmd": "/uncompact", "desc": "撤销最近一次上下文压缩" },
                { "cmd": "/context [refresh|tree|limit N|auto]", "desc": "查看上下文快照、对话树或设置窗口上限" },
                { "cmd": "/agents [limit N]", "desc": "查看子代理状态或调整并发上限" },
                { "cmd": "/bots", "desc": "查看项目与全局持久化 Bot" },
                { "cmd": "/hooks [status|trust|replay|audit]", "desc": "查看声明式 Hook、确认项目 Hook 哈希信任、回放与 Harness 体检" },
                { "cmd": "/usage", "desc": "查看模型供应与全局 Token/缓存/费用统计" },
                { "cmd": "/evolve [status|plan|approve|reject|bench]", "desc": "自进化经验账本与草案审批" },
                { "cmd": "/memory [list|pending|approve|revoke]", "desc": "跨会话项目知识管理" },
                { "cmd": "/rewind <消息ID> [--files]", "desc": "安全回退到指定历史消息（可选同步回滚代码改动）" },
                { "cmd": "/rename <名称>", "desc": "重命名当前会话" },
            ],
            "examples": [
                "/goal /plan /swarm 所有 ziagent-harness 测试通过",
                "/plan /swarm 对比并发锁实现并给出反例",
                "/effort high /plan 重构认证模块",
                "/normal 恢复正常直接执行",
            ],
        }
    })
}

fn consume_toggle_with_explicit<'a>(
    cmd: &str,
    rest: &'a str,
) -> Result<(bool, bool, &'a str), HarnessError> {
    let (arg, after_arg) = split_first_word(rest);
    let lower = arg.to_ascii_lowercase();
    if matches!(lower.as_str(), "on" | "off") {
        return Ok((lower == "on", true, after_arg));
    }
    if !arg.is_empty()
        && after_arg.is_empty()
        && arg.is_ascii()
        && !arg.starts_with('/')
        && arg.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(HarnessError::Agent(format!(
            "{cmd} 参数无效：{arg}；请使用 on / off 或跟具体任务说明"
        )));
    }
    Ok((true, false, rest))
}

pub(super) fn failure(code: FailureCode, message: impl Into<String>) -> Failure {
    Failure {
        schema_version: 1,
        code,
        message: message.into(),
        retryable: false,
        native_code: None,
        http_status: None,
        execution: None,
    }
}
