//! 多会话并发守护管理器与增量视图差分引擎。
//! 在单一 Tokio 运行时与共享连接池下托管 N 个并发会话，并向本地/桌面前端推送极简 `Snapshot`/`Delta` 帧。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::sync::{RwLock, broadcast, watch};

pub use crate::daemon_catalog::{
    local_date_ymd, resolve_default_desktop_workspace, resolve_default_desktop_workspace_in,
    resolve_local_dir_with_instance, resolve_logs_dir_with_instance, user_home_dir,
};
use crate::daemon_catalog::{
    build_session_catalog, merge_probed_cache_into_config, now_epoch_ms, persist_probed_models,
    same_workspace, spawn_catalog_watcher, strip_win_unc, summary_from_view, write_local_pref_at,
};

use crate::protocol::{
    BoardTask, BotSummary, BotUpsertRequest, ClientKind, ClientPlatform, ClientProfile, Command,
    CommandRequest, CompactionState, ContentStyle, ContextBreakdown, DisplayItem, EntrypointKind,
    EntrypointProfile, Failure, FormFactor, GoalView, GroupCollabHandler, JobView, ModelConfig,
    OutputStyle, PendingInputView, QuestionView, Reply, RunActivity, RunBudget,
    RunSnapshot, ScriptProgressView, SessionLaunch, SessionQualityView, ShellEnvironment, TodoList,
};
use crate::session::Selection;
use crate::worker::{CommandPort, View, Worker};

fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub name: String,
    pub title: String,
    pub workspace: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub busy: bool,
    pub todo_done: usize,
    pub todo_total: usize,
    pub active_agents: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSessionEntry {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated_ms: u64,
    pub is_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workspace: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session_dir: String,
    /// 远程渠道来源（qq/wechat/feishu/telegram/discord）；仅当渠道已配置且会话有实际消息时非空，
    /// 供桌面/手机端把远程会话收纳到对应渠道目录。普通会话恒为空。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// 搜索旁路摘要（首问节选）：由会话文档表填充，供桌面侧边栏按内容检索；为空表示尚无摘要。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionCatalog {
    pub workspace: String,
    pub open: Vec<SessionSummary>,
    pub saved: Vec<SavedSessionEntry>,
}

/// 会话目录游标分页的扁平条目引用（指向 `SessionCatalog` 内原始下标，展平不复制条目）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogPageRef {
    Open(usize),
    Saved(usize),
}

/// 游标键：以 `session_id` 为准；saved 条目 `session_id` 缺失时退回目录名
/// （`name` 即会话目录名，落盘后稳定不变，可作稳定游标）。
fn catalog_page_key_saved(entry: &SavedSessionEntry) -> String {
    entry
        .session_id
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| entry.name.clone())
}

/// 纯函数：按目录既有排序（open 按最近活跃倒序在前、saved 按更新时间倒序的非 open 条目在后）
/// 展平后，取游标 `after` 之后的前 `limit` 条，返回切片目录与 `next_cursor`
/// （`next_cursor` 为本页最后一项游标键；已到底——含游标恰为末项、空目录——时为 `None`，
/// 线上序列化为 `null` ）。`after`/`limit` 皆缺省时等价旧全量行为（整目录、`next_cursor=None`）。
///
/// 语义细节（合同约定）：
/// - `after` 为空串按缺省处理（从首项开始）；`after` 不在当前排序中（条目被删/改名）时
///   从首项重启第一页——分页客户端按 `session_id` 去重合并，不会漏掉存量会话。
/// - `limit=Some(0)` 为退化空页：返回空切片，`next_cursor` 原样回显入参游标（无入参时为 `None`）。
/// - 重构切片时保留既有不变量：saved 中 `is_open` 的重复条目跟随其 open 条目是否入页。
pub fn paginate_session_catalog(
    catalog: &SessionCatalog,
    after: Option<&str>,
    limit: Option<usize>,
) -> (SessionCatalog, Option<String>) {
    let mut refs: Vec<CatalogPageRef> = Vec::with_capacity(catalog.open.len() + catalog.saved.len());
    let mut keys: Vec<String> = Vec::with_capacity(catalog.open.len() + catalog.saved.len());
    for (i, summary) in catalog.open.iter().enumerate() {
        refs.push(CatalogPageRef::Open(i));
        keys.push(summary.session_id.clone());
    }
    for (i, entry) in catalog.saved.iter().enumerate() {
        if entry.is_open {
            continue;
        }
        refs.push(CatalogPageRef::Saved(i));
        keys.push(catalog_page_key_saved(entry));
    }
    let total = refs.len();
    let start = match after {
        None => 0,
        Some(cursor) if cursor.is_empty() => 0,
        Some(cursor) => keys
            .iter()
            .position(|k| k == cursor)
            .map(|pos| pos + 1)
            .unwrap_or(0),
    };
    let remaining = total.saturating_sub(start);
    let take = limit.map(|l| l.min(remaining)).unwrap_or(remaining);
    let end = start + take;
    let page_refs = &refs[start..end];
    let next_cursor = if end < total {
        if take > 0 {
            Some(keys[end - 1].clone())
        } else {
            after.filter(|s| !s.is_empty()).map(|s| s.to_owned())
        }
    } else {
        None
    };
    let page_open_ids: HashSet<&str> = page_refs
        .iter()
        .filter_map(|r| match r {
            CatalogPageRef::Open(i) => Some(catalog.open[*i].session_id.as_str()),
            CatalogPageRef::Saved(_) => None,
        })
        .collect();
    let page_saved_idx: HashSet<usize> = page_refs
        .iter()
        .filter_map(|r| match r {
            CatalogPageRef::Saved(i) => Some(*i),
            CatalogPageRef::Open(_) => None,
        })
        .collect();
    let open_out: Vec<SessionSummary> = page_refs
        .iter()
        .filter_map(|r| match r {
            CatalogPageRef::Open(i) => Some(catalog.open[*i].clone()),
            CatalogPageRef::Saved(_) => None,
        })
        .collect();
    let saved_out: Vec<SavedSessionEntry> = catalog
        .saved
        .iter()
        .enumerate()
        .filter(|(i, entry)| {
            page_saved_idx.contains(i)
                || (entry.is_open
                    && entry
                        .session_id
                        .as_deref()
                        .is_some_and(|sid| page_open_ids.contains(sid)))
        })
        .map(|(_, entry)| entry.clone())
        .collect();
    (
        SessionCatalog {
            workspace: catalog.workspace.clone(),
            open: open_out,
            saved: saved_out,
        },
        next_cursor,
    )
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OpenSessionParams {
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub resume: Option<String>,
    #[serde(default)]
    pub session_dir: Option<PathBuf>,
    #[serde(default)]
    pub client: ClientProfile,
    #[serde(default)]
    pub run_budget: Option<RunBudget>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ForkSessionParams {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub session_dir: Option<PathBuf>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub client: ClientProfile,
}

macro_rules! define_session_delta {
    (
        plain: { $( $psrc:ident : $pfield:ident : $pty:ty ),* $(,)? }
        opt:   { $( $osrc:ident : $ofield:ident : $oty:ty ),* $(,)? }
    ) => {
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        pub struct SessionDelta {
            pub seq: u64,
            #[serde(default)]
            pub seq_min: u64,
            /// 订阅代次：推送槽位每 incarnation 唯一递增（0=旧端/本地路径未协商）；
            /// 跨代增量不得拼接到旧基线，手机端状态层据此拒绝跨代帧并触发重取快照。
            #[serde(default, skip_serializing_if = "is_zero_u64")]
            pub subscription_epoch: u64,
            /// 基线序号：本增量所基于的最后一个已发序号（快照帧为快照自身序号，增量帧为其 `seq_min - 1`）。
            #[serde(default, skip_serializing_if = "is_zero_u64")]
            pub base_seq: u64,
            pub session_id: String,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub appended_items: Vec<DisplayItem>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub updated_last_item: Option<DisplayItem>,
            /// 并行工具乱序结算时按原索引原地更新的局部补丁，避免退化为整包 Snapshot 造成 UI 闪动。
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            pub updated_items: Vec<(usize, DisplayItem)>,
            /// 长文本/长思考流式追加增量后缀，避免每 33ms 重传整段字符串造成 O(N²) 序列化与拷贝。
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub partial_text_append: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub partial_reasoning_append: Option<String>,
            $(
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub $pfield: Option<$pty>,
            )*
            $(
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "double_option"
                )]
                pub $ofield: Option<Option<$oty>>,
            )*
        }

        impl SessionDelta {
            pub fn is_empty(&self) -> bool {
                self.appended_items.is_empty()
                    && self.updated_last_item.is_none()
                    && self.updated_items.is_empty()
                    && self.partial_text_append.is_none()
                    && self.partial_reasoning_append.is_none()
                    $( && self.$pfield.is_none() )*
                    $( && self.$ofield.is_none() )*
            }

            fn fill_from(&mut self, prev: &View, next: &View) {
                $( define_session_delta!(@diff self, prev, next, $psrc, $pfield); )*
                $( define_session_delta!(@diff self, prev, next, $osrc, $ofield); )*
            }
        }
    };
    // 长流式文本/摘要跳过通用克隆：由 diff_view 先判后缀再分配（见 diff_long_text）。
    (@diff $delta:ident, $prev:ident, $next:ident, session, partial_text) => {};
    (@diff $delta:ident, $prev:ident, $next:ident, session, partial_reasoning_summary) => {};
    (@diff $delta:ident, $prev:ident, $next:ident, session, $field:ident) => {
        if $prev.session.$field != $next.session.$field {
            $delta.$field = Some($next.session.$field.clone());
        }
    };
    (@diff $delta:ident, $prev:ident, $next:ident, session_arc, $field:ident) => {
        if !Arc::ptr_eq(&$prev.session.$field, &$next.session.$field)
            && $prev.session.$field != $next.session.$field
        {
            $delta.$field = Some($next.session.$field.clone());
        }
    };
    (@diff $delta:ident, $prev:ident, $next:ident, view, $field:ident) => {
        if $prev.$field != $next.$field {
            $delta.$field = Some($next.$field.clone());
        }
    };
}

define_session_delta! {
    plain: {
        session: partial_text: String,
        session: partial_reasoning_summary: String,
        session: busy: bool,
        session: items_offset: usize,
        session: total_items: usize,
        session: run_item_start: usize,
        session: tasks: Vec<BoardTask>,
        session: board: Vec<ziagent_harness::agent_comms::BoardPost>,
        session: agents: Vec<Value>,
        session: jobs: Vec<JobView>,
        session: scripts: Vec<ScriptProgressView>,
        session: pending_inputs: Vec<PendingInputView>,
        session: capabilities: Vec<crate::protocol::CapabilityView>,
        session_arc: model_catalog: Arc<Vec<Value>>,
        session: active_tools: Vec<DisplayItem>,
        session: planning_tools: Vec<DisplayItem>,
        session: model: String,
        session_arc: configured_providers: Arc<Vec<Value>>,
        session: auto_compact: bool,
        session: compaction_summary_percent: u8,
        session: compaction_keep_percent: u8,
        session: task_elapsed_secs: u64,
        session: modes: Vec<String>,
        session: session_title: String,
        session: session_tokens: u64,
        session: last_request_ms: u64,
        session: entrypoint: EntrypointProfile,
        session: output_style: OutputStyle,
        session: content_style: ContentStyle,
        session: pinned_constraints: Vec<String>,
        session: quality: SessionQualityView,
        session: preview_directives: Vec<crate::protocol::PreviewDirective>,
        view:    event_revision: u64,
        view:    closed: bool,
    }
    opt: {
        session: activity: RunActivity,
        session: run: RunSnapshot,
        session: todo: TodoList,
        session: goal: GoalView,
        session: shell_env: ShellEnvironment,
        session: pending_question: QuestionView,
        session: model_reference: String,
        session: effort: String,
        session: effort_source: String,
        session: context_limit: u64,
        session: context_limit_override: u64,
        session: context_tokens: u64,
        session: context_breakdown: ContextBreakdown,
        session: compaction: CompactionState,
        session: task_tokens: u64,
        session: cache_hit_percent: f64,
        session: tokens_per_second: f64,
        session: ttft_ms: u64,
        session: explore_phase: ziagent_harness::strategies::ExplorePhase,
        session: outcome: String,
        session: integrity: String,
        view:    notice: String,
        view:    error: String,
        view:    failure: Failure,
        session: preview_directive: crate::protocol::PreviewDirective,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewPatch {
    Snapshot {
        seq: u64,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        subscription_epoch: u64,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        base_seq: u64,
        session_id: String,
        view: View,
    },
    Delta {
        delta: Box<SessionDelta>,
    },
}

/// 长流式文本差分：相等不发；旧串≥256B 且纯后缀增长只发后缀（写回 `append`）；其余发送完整新值。
fn diff_long_text(prev: &str, next: &str, append: &mut Option<String>) -> Option<String> {
    if prev == next {
        return None;
    }
    if prev.len() >= 256
        && let Some(suffix) = next.strip_prefix(prev)
        && !suffix.is_empty()
    {
        *append = Some(suffix.to_owned());
        return None;
    }
    Some(next.to_owned())
}

/// 比较前后两个 `View`，生成全量 `Snapshot` 或最小增量 `Delta`（无变更返回 `None`）。
pub fn diff_view(prev: Option<&View>, next: &View, seq: u64) -> Option<ViewPatch> {
    let Some(prev) = prev else {
        return Some(ViewPatch::Snapshot {
            seq,
            subscription_epoch: 0,
            base_seq: seq,
            session_id: next.session.session_id.clone(),
            view: next.clone(),
        });
    };
    let ps = &prev.session;
    let ns = &next.session;
    if ps.session_id != ns.session_id
        || ps.items_offset != ns.items_offset
        || ns.items.len() < ps.items.len()
    {
        return Some(ViewPatch::Snapshot {
            seq,
            subscription_epoch: 0,
            base_seq: seq,
            session_id: ns.session_id.clone(),
            view: next.clone(),
        });
    }
    let plen = ps.items.len();
    let mut delta = SessionDelta {
        seq,
        seq_min: seq,
        subscription_epoch: 0,
        base_seq: seq.saturating_sub(1),
        session_id: ns.session_id.clone(),
        ..Default::default()
    };
    if !Arc::ptr_eq(&ps.items, &ns.items) {
        let stable_prefix = plen.saturating_sub(1);
        let prefix_changed = match (&ps.item_revs, &ns.item_revs) {
            (Some(pr), Some(nr)) => pr[..stable_prefix] != nr[..stable_prefix],
            _ => ps.items[..stable_prefix] != ns.items[..stable_prefix],
        };
        if prefix_changed {
            // 若前缀变化全部是同一 call_id 的并行工具结果回填（且 <= 16 项），发局部 updated_items 避免退化全量 Snapshot 抖动。
            let mut patched_tools: Vec<(usize, DisplayItem)> = Vec::new();
            let mut only_parallel_tool_updates = true;
            for i in 0..stable_prefix {
                let changed = match (&ps.item_revs, &ns.item_revs) {
                    (Some(pr), Some(nr)) => pr[i] != nr[i],
                    _ => ps.items[i] != ns.items[i],
                };
                if !changed {
                    continue;
                }
                let same_tool_call = matches!(
                    (&ps.items[i], &ns.items[i]),
                    (
                        DisplayItem::Tool { call_id: a, .. },
                        DisplayItem::Tool { call_id: b, .. }
                    ) if a == b
                );
                if same_tool_call && patched_tools.len() < 16 {
                    patched_tools.push((i, ns.items[i].clone()));
                } else {
                    only_parallel_tool_updates = false;
                    break;
                }
            }
            if !only_parallel_tool_updates || patched_tools.is_empty() {
                return Some(ViewPatch::Snapshot {
                    seq,
                    subscription_epoch: 0,
                    base_seq: seq,
                    session_id: ns.session_id.clone(),
                    view: next.clone(),
                });
            }
            delta.updated_items = patched_tools;
        }
        let last_changed = plen > 0
            && match (&ps.item_revs, &ns.item_revs) {
                (Some(pr), Some(nr)) => pr[plen - 1] != nr[plen - 1],
                _ => ps.items[plen - 1] != ns.items[plen - 1],
            };
        if last_changed {
            delta.updated_last_item = Some(ns.items[plen - 1].clone());
        }
        if ns.items.len() > plen {
            delta.appended_items = ns.items[plen..].to_vec();
        }
    }
    delta.fill_from(prev, next);
    // 长流式文本与思考摘要走后缀优先差分（fill_from 已跳过通用克隆，此处先判后缀再分配整串）。
    delta.partial_text = diff_long_text(
        &ps.partial_text,
        &ns.partial_text,
        &mut delta.partial_text_append,
    );
    delta.partial_reasoning_summary = diff_long_text(
        &ps.partial_reasoning_summary,
        &ns.partial_reasoning_summary,
        &mut delta.partial_reasoning_append,
    );
    if delta.is_empty() {
        None
    } else {
        Some(ViewPatch::Delta {
            delta: Box::new(delta),
        })
    }
}

pub(crate) struct ManagedSession {
    pub(crate) session_id: String,
    pub(crate) name: String,
    pub(crate) workspace: PathBuf,
    pub(crate) session_dir: PathBuf,
    pub(crate) hidden_from_catalog: bool,
    pub(crate) last_active_ms: Arc<AtomicU64>,
    pub(crate) worker: Worker,
    catalog_watcher: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for ManagedSession {
    fn drop(&mut self) {
        if let Some(handle) = self.catalog_watcher.take() {
            handle.abort();
        }
    }
}

impl ManagedSession {
    pub(crate) fn summary(&self) -> SessionSummary {
        let view = self.worker.views.borrow().clone();
        summary_from_view(&self.name, &self.workspace, &view, Some(&self.session_id))
    }
}

impl crate::scheduler::host::ScheduleHost for SessionManager {
    async fn dispatch(
        &self,
        session_id: &str,
        request: CommandRequest,
    ) -> Result<Result<Reply, Failure>, String> {
        self.dispatch(session_id, request).await
    }

    async fn subscribe(
        &self,
        session_id: &str,
    ) -> Result<tokio::sync::watch::Receiver<Arc<View>>, String> {
        self.subscribe(session_id).await
    }

    async fn open_isolated(
        &self,
        job: &crate::scheduler::ScheduledJob,
        run_id: &str,
    ) -> Result<String, String> {
        let session_dir = self
            .schedules_root
            .join("sessions")
            .join(&job.id)
            .join(run_id);
        let ws = PathBuf::from(&job.workspace);
        let eff = job
            .effort
            .clone()
            .or_else(|| job.light.then(|| "low".to_string()));
        let (sid, _port, _views) = self
            .open_managed_session(
                format!("sched-{}-{run_id}", job.id),
                ws,
                session_dir,
                ClientProfile {
                    kind: ClientKind::Schedule,
                    interactive: false,
                    supports_images: false,
                    sidebar_preview: false,
                    visual_components: false,
                    prompt_hint: None,
                    ..Default::default()
                },
                None,
                job.model.clone(),
                eff,
                Some(format!("定时 · {}", job.name)),
                None,
                Some((
                    self.groups
                        .bot_group_handler(Some(crate::group_store::BotRef {
                            scope: "global".into(),
                            name: "default".into(),
                        })),
                    true,
                )),
                None,
            )
            .await?;
        if job.light {
            let _ = self
                .dispatch(
                    &sid,
                    CommandRequest {
                        request_id: None,
                        command: Command::SetToolTier {
                            tier: "light".into(),
                        },
                    },
                )
                .await;
        }
        Ok(sid)
    }

    async fn open_persistent(
        &self,
        scope: &str,
        name: &str,
        new_topic: bool,
    ) -> Result<String, String> {
        self.open_bot_session(scope, name, new_topic, ClientKind::Schedule)
            .await
            .map(|(summary, _)| summary.session_id)
    }

    async fn send_group(
        &self,
        job: &crate::scheduler::ScheduledJob,
        group_id: &str,
    ) -> Result<String, String> {
        self.groups
            .send_group_message(group_id, job.prompt.clone(), Vec::new(), None)
            .await
            .map(|view| format!("已向群聊「{}」投递定时任务指令", view.group.name))
    }

    async fn close_session(&self, session_id: &str) {
        let _ = self.close_session(session_id).await;
    }
}

impl SessionManager {
    /// 按会话名取本地会话目录：网关发送附件时解析 blob 产物（files/blobs/<hash>.artifact）用。
    pub async fn session_dir_by_name(&self, name: &str) -> Option<std::path::PathBuf> {
        let sessions = self.sessions.read().await;
        sessions.values().find(|m| m.name == name).map(|m| m.session_dir.clone())
    }

    pub async fn session_id_by_name(&self, name: &str) -> Option<String> {
        let sessions = self.sessions.read().await;
        sessions.values().find(|m| m.name == name).map(|m| m.session_id.clone())
    }
}

#[derive(Clone)]
struct CachedCatalog {
    epoch: u64,
    scoped_ws: Option<String>,
    default_ws: String,
    built_at: Instant,
    catalog: SessionCatalog,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BotLiveRuntime {
    pub(crate) session_id: String,
    pub(crate) busy: bool,
    pub(crate) activity: Option<String>,
    pub(crate) has_error: bool,
}

/// 入口切换锁登记表：session_id -> 锁（Arc 以便在途 dispatch 克隆持有）。
/// 会话驱逐/删除/关闭时通过 [`SwitchLocks::remove_for_session`] 清理，
/// 避免登记表随历史会话 id 只增不删；仍有外部强引用（在途 dispatch 正在用锁）时跳过。
pub(crate) struct SwitchLocks {
    map: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl SwitchLocks {
    pub(crate) fn new() -> Self {
        Self {
            map: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn lock_for(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .entry(session_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// 仅当强引用只剩登记表自身（`strong_count <= 1`）时摘除并返回 `true`；
    /// `> 1` 表示仍有在途操作持有同一把锁，跳过防止把在用锁从表中摘走造成互斥失效。
    pub(crate) fn remove_for_session(&self, session_id: &str) -> bool {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match guard.get(session_id) {
            Some(lock) if Arc::strong_count(lock) <= 1 => {
                guard.remove(session_id);
                true
            }
            _ => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn contains_for_test(&self, session_id: &str) -> bool {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(session_id)
    }
}

impl Default for SwitchLocks {
    fn default() -> Self {
        Self::new()
    }
}

/// 内存休眠登记表硬上限：超过时按插入序淘汰最旧条目（保持队列语义）。
/// 前提：唤醒路径在登记条目缺失（被淘汰）时能从磁盘目录冷加载恢复，
/// 见 `find_hibernated_on_disk_in` 与 `wake_hibernated_session` 的冷加载兜底。
pub(crate) const HIBERNATED_DIRS_MAX_ENTRIES: usize = 4096;

/// 休眠会话登记表：`session_id -> (workspace, session_dir)` + 插入序队列（淘汰最旧条目）。
pub(crate) struct HibernatedDirs {
    map: HashMap<String, (PathBuf, PathBuf)>,
    order: VecDeque<String>,
}

impl HibernatedDirs {
    pub(crate) fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// 登记/刷新一条休眠会话（重复登记同一会话时移到队尾）；超出上限时从队头淘汰最旧条目。
    pub(crate) fn insert(&mut self, session_id: String, dirs: (PathBuf, PathBuf)) {
        if self.map.contains_key(&session_id) {
            self.order.retain(|existing| existing != &session_id);
        }
        self.map.insert(session_id.clone(), dirs);
        self.order.push_back(session_id);
        while self.map.len() > HIBERNATED_DIRS_MAX_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.map.remove(&oldest);
        }
    }

    pub(crate) fn remove(&mut self, session_id: &str) -> Option<(PathBuf, PathBuf)> {
        let removed = self.map.remove(session_id);
        if removed.is_some() {
            self.order.retain(|existing| existing != session_id);
        }
        removed
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &(PathBuf, PathBuf)> {
        self.map.values()
    }
}

impl Default for HibernatedDirs {
    fn default() -> Self {
        Self::new()
    }
}

/// 在给定工作区集合的 `.ziagent/sessions/*` 磁盘目录中按 `session_id` 冷加载定位休眠会话目录。
/// 与目录扫描（`build_session_catalog`）相同的会话 id 解析口径：优先日志中的 SessionIdentity，
/// 其次目录名为 UUID 时以目录名本身为会话 id。未找到返回 `None`。
fn find_hibernated_on_disk_in(workspaces: &[PathBuf], session_id: &str) -> Option<(PathBuf, PathBuf)> {
    let mut dirs: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    for ws in workspaces {
        let root = ws.join(".ziagent").join("sessions");
        let Ok(names) = crate::session::list(&root) else {
            continue;
        };
        for name in names {
            dirs.push((ws.clone(), root.join(&name), name));
        }
    }
    // 第一遍：目录名即 session_id（多数会话目录名为 UUID 且与会话 id 一致），零读盘。
    if let Some((ws, dir, _)) = dirs.iter().find(|(_, _, name)| name == session_id) {
        return Some((ws.clone(), dir.clone()));
    }
    // 第二遍：meta.json 侧车里的 session_id（身份恒定，与侧车签名是否过期无关），
    // 只读小文件，远比全量日志扫描便宜。
    for (ws, dir, _) in &dirs {
        if probe_sidecar_session_id(dir).as_deref() == Some(session_id) {
            return Some((ws.clone(), dir.clone()));
        }
    }
    // 第三遍：只读会话主日志头部（身份记录在打开会话时写入、位于文件前部）定位。
    for (ws, dir, _) in &dirs {
        if probe_head_session_id(dir).as_deref() == Some(session_id) {
            return Some((ws.clone(), dir.clone()));
        }
    }
    // 兜底：与目录扫描相同的全量元数据口径（慢路径，仅前三遍全落空时走）。
    for (ws, dir, name) in &dirs {
        let sid = ziagent_harness::saved_session_meta(dir)
            .and_then(|meta| meta.session_id)
            .or_else(|| uuid::Uuid::parse_str(name).ok().map(|_| name.clone()));
        if sid.as_deref() == Some(session_id) {
            return Some((ws.clone(), dir.clone()));
        }
    }
    None
}

/// 读会话目录 meta.json 侧车的 session_id（不校验签名：会话身份恒定，签名过期只影响标题/时间）。
fn probe_sidecar_session_id(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("meta.json")).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    val.get("session_id")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// 只读会话主日志头部（上限 256KiB）探 SessionIdentity：身份在会话打开时写入文件前部。
fn probe_head_session_id(dir: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader, Read};
    let file = std::fs::File::open(dir.join("logs").join("session.jsonl")).ok()?;
    let mut reader = BufReader::with_capacity(32 * 1024, file.take(256 * 1024));
    let mut line: Vec<u8> = Vec::with_capacity(4096);
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        if !(text.contains("ziagent.session_identity") || text.contains("SessionIdentity")) {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(text)
            && matches!(
                val["key"].as_str(),
                Some("ziagent.session_identity" | "ziagent_runtime::session_log::SessionIdentity")
            )
            && let Some(id) = val["value"]["id"].as_str().map(str::trim).filter(|s| !s.is_empty())
        {
            return Some(id.to_owned());
        }
    }
    None
}

/// 启动时恢复上次守护进程落盘的会话元数据缓存（键为会话目录、值为修改时间/标题/会话 id）。
/// 重启/更新后目录构建若缓存未命中会逐个全量扫描会话日志（数百 MB 级），
/// 持久化后未变动过的会话直接命中、点击历史标签秒开；变动过的会话按修改时间失配自动重扫。
fn load_persisted_saved_meta_cache(
    local_root: &Path,
) -> HashMap<PathBuf, (u64, u64, String, Option<String>)> {
    std::fs::read(local_root.join("session-meta-cache.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

enum WorkspaceDefault {
    Fixed(PathBuf),
    Daily(PathBuf),
}

impl WorkspaceDefault {
    fn daily(mut today: PathBuf) -> Self {
        if today.pop() { Self::Daily(today) } else { Self::Fixed(today) }
    }

    fn path(&self) -> PathBuf {
        match self {
            Self::Fixed(p) => p.clone(),
            Self::Daily(root) => root.join(local_date_ymd()),
        }
    }
}

pub struct SessionManager {
    pub(crate) default_config: std::sync::RwLock<ModelConfig>,
    default_workspace: std::sync::RwLock<WorkspaceDefault>,
    pub(crate) sessions: RwLock<HashMap<String, ManagedSession>>,
    pub(crate) saved_meta_cache: Arc<RwLock<HashMap<PathBuf, (u64, u64, String, Option<String>)>>>,
    pub(crate) catalog_epoch: Arc<AtomicU64>,
    catalog_cache: RwLock<Option<CachedCatalog>>,
    catalog_lock: tokio::sync::Mutex<()>,
    pub(crate) events_tx: broadcast::Sender<String>,
    model_events_tx: broadcast::Sender<()>,
    pub(crate) models_epoch: Arc<AtomicU64>,
    catalog_views_cache: std::sync::RwLock<Option<(u64, (Arc<Vec<Value>>, Arc<Vec<Value>>))>>,
    pub(crate) bot_events_tx: broadcast::Sender<Value>,
    pub(crate) bot_live_states: Arc<std::sync::RwLock<HashMap<(String, String), BotLiveRuntime>>>,
    bus: Arc<crate::agent_bus::AgentBus>,
    pub(crate) groups: Arc<crate::group_orchestrator::GroupOrchestrator>,
    schedules: std::sync::OnceLock<Arc<crate::scheduler::ScheduleHub>>,
    schedule_events_tx: broadcast::Sender<crate::scheduler::SchedulePushEvent>,
    schedules_root: PathBuf,
    self_weak: std::sync::OnceLock<std::sync::Weak<SessionManager>>,
    gateway_hub: std::sync::OnceLock<Arc<crate::gateway::GatewayHub>>,
    pub(crate) local_root: PathBuf,
    pub(crate) custom_zi_home: Option<PathBuf>,
    // 懒打开（同 schedules 模式）：首次 personal() 真实使用时才 PersonalSpace::open，
    // 避免启动时建目录/生成 node_id/全量读 JSONL（见 personal()）。
    personal: std::sync::OnceLock<Arc<crate::personal_space::PersonalSpace>>,
    personal_root: PathBuf,
    personal_reactions: std::sync::OnceLock<crate::personal_space::ReactionWorker>,
    #[cfg(feature = "serve")]
    pub(crate) peer_mesh: Arc<crate::peer_mesh::PeerMeshHub>,
    session_subs: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    switch_locks: Arc<SwitchLocks>,
    /// 按会话目录串行「查无此会话→建 Worker→登记」的打开登记锁：多窗口/多分屏并发打开同一会话时
    /// 后到者等候先行者登记完成后直接挂接同一 Worker，杜绝双 Worker 抢独占文件锁的 SessionInUse。
    open_dir_locks: Arc<SwitchLocks>,
    /// 内存休眠登记表：session_id -> (workspace, session_dir)，唤醒时按此重开（超上限按插入序淘汰最旧条目，见 HibernatedDirs）。
    pub(crate) hibernated_dirs: RwLock<HibernatedDirs>,
    /// 会话目录索引：session_id -> (workspace, session_dir)，由目录构建/会话登记/唤醒成功时填充。
    /// 重启后首次目录构建（连接握手即触发）即为全部历史会话建索引，点击任意历史标签
    /// 唤醒走索引 O(1) 命中，不再逐个会话全量扫日志定位（此前是重启后点标签慢的主因）。
    pub(crate) session_dir_index: RwLock<HashMap<String, (PathBuf, PathBuf)>>,
    /// 会话目录库（SQLite，见 session_index_db）：跨重启持久目录真源的缓存层，
    /// 会话日志仍是正文真源；打开失败时为 None 并回落旧 JSON 缓存路径。
    pub(crate) session_index_db: Option<Arc<crate::session_index_db::SessionIndexDb>>,
    shutdown_notify: Arc<tokio::sync::Notify>,
}

/// 能力版本保留：每能力保留最近 2 版，其余超过 90 天未更新的旧版本目录删除（衍生环境数据，不含会话正文）。
fn prune_capability_versions(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(90 * 24 * 60 * 60))
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    let mut by_prefix: HashMap<String, Vec<(std::time::SystemTime, PathBuf)>> = HashMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let prefix = match name.rsplit_once('-') {
            Some((pre, suf)) if suf.len() >= 8 && suf.bytes().all(|b| b.is_ascii_hexdigit()) => pre.to_owned(),
            _ => name.clone(),
        };
        let mtime = entry.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        by_prefix.entry(prefix).or_default().push((mtime, path));
    }
    for (_prefix, mut versions) in by_prefix {
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        for (mtime, path) in versions.into_iter().skip(2) {
            if mtime < cutoff {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

impl SessionManager {
    pub fn new(default_config: ModelConfig, default_workspace: PathBuf) -> Self {
        let zi_home = user_home_dir().ok().map(|h| h.join(".ziagent"));
        let local_root = crate::daemon_catalog::resolve_local_dir_with_instance(None).ok();
        Self::new_inner(default_config, default_workspace, zi_home, None, local_root)
    }

    pub fn new_with_local_root(
        default_config: ModelConfig,
        default_workspace: PathBuf,
        local_root: PathBuf,
    ) -> Self {
        let zi_home = user_home_dir().ok().map(|h| h.join(".ziagent"));
        Self::new_inner(default_config, default_workspace, zi_home, None, Some(local_root))
    }

    pub fn new_with_zi_home(
        default_config: ModelConfig,
        default_workspace: PathBuf,
        zi_home: Option<PathBuf>,
    ) -> Self {
        let custom = zi_home.clone();
        Self::new_inner(default_config, default_workspace, zi_home, custom, None)
    }

    fn new_inner(
        mut default_config: ModelConfig,
        default_workspace: PathBuf,
        zi_home: Option<PathBuf>,
        custom_zi_home: Option<PathBuf>,
        local_root_override: Option<PathBuf>,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(64);
        let (model_events_tx, _) = broadcast::channel(32);
        let (bot_events_tx, _) = broadcast::channel(32);
        let (schedule_events_tx, _) = broadcast::channel(64);
        let local_root = local_root_override
            .or_else(|| zi_home.as_ref().map(|p| p.join("local")))
            .unwrap_or_else(|| default_workspace.join(".ziagent/local"));
        if let Some(ref home) = zi_home {
            merge_probed_cache_into_config(home, &mut default_config);
        }
        if let Ok(raw_model) = std::fs::read_to_string(local_root.join("default_model")) {
            let m = raw_model.trim();
            let key = m.strip_prefix("configured/").unwrap_or(m);
            // 不再调用 resolved_models()：它逐模型 models_dev::lookup 并整表克隆，
            // 启动时就触发 OnceLock 索引解析（内置/缓存 JSON）。下面谓词与其
            // contains_key(key) 结果严格等价（空 models：键即 model 本身；非空：
            // 任一模型引用缺失 provider 则整体 Err，且停用 provider 的模型不入表），
            // 索引改由首次 catalog/会话请求时经 lookup/store() 懒解析。
            let known_model = if default_config.models.is_empty() {
                !default_config.model.trim().is_empty() && default_config.model == key
            } else {
                default_config
                    .models
                    .values()
                    .all(|e| default_config.providers.contains_key(&e.provider))
                    && default_config.models.get(key).is_some_and(|e| {
                        default_config
                            .providers
                            .get(&e.provider)
                            .is_some_and(|p| p.enabled)
                    })
            };
            if !key.is_empty() && known_model {
                default_config.model = key.to_owned();
            }
        }
        let audit_path = Some(local_root.join("agent-bus.jsonl"));
        let schedules_root = zi_home
            .as_ref()
            .map(|p| p.join("schedules"))
            .unwrap_or_else(|| default_workspace.join(".ziagent/schedules"));
        let personal_root = zi_home
            .as_ref()
            .map(|p| p.join("personal"))
            .unwrap_or_else(|| default_workspace.join(".ziagent/personal"));
        #[cfg(feature = "serve")]
        let peer_mesh = Arc::new(crate::peer_mesh::PeerMeshHub::new_dormant(
            Some(local_root.join("trusted_peers.json")),
            None,
        ));
        let zi_home_for_maint = zi_home.clone();
        let groups_root = zi_home
            .map(|p| p.join("groups"))
            .unwrap_or_else(|| default_workspace.join(".ziagent/groups"));
        let groups = Arc::new(crate::group_orchestrator::GroupOrchestrator::new(
            groups_root,
            default_workspace.clone(),
        ));
        ziagent_harness::usage::record_known_workspace(&default_workspace);
        // 会话目录库（SQLite）：打开失败不挡启动（回落旧 JSON 缓存路径）；首次打开且
        // 库为空时，把旧 session-meta-cache.json 的全部行一次性迁入并核对行数，
        // 随后改名留备份（不删除），历史会话日志不受任何影响。
        let session_index_db = crate::session_index_db::SessionIndexDb::open(&local_root)
            .map(Arc::new)
            .map_err(|e| {
                crate::daemon_log::write(
                    "WARN",
                    &format!("session index db open failed, falling back to json cache: {e}"),
                );
                e
            })
            .ok();
        if let Some(ref db) = session_index_db
            && db.is_empty()
        {
            let legacy = load_persisted_saved_meta_cache(&local_root);
            if !legacy.is_empty() {
                let rows: Vec<crate::session_index_db::SessionIndexRow> = legacy
                    .iter()
                    .filter_map(|(dir, (mod_ms, req_ms, title, sid))| {
                        let sid = match sid.clone() {
                            Some(s) => s,
                            None => {
                                let leaf = dir.file_name()?.to_string_lossy().into_owned();
                                uuid::Uuid::parse_str(&leaf).ok()?;
                                leaf
                            }
                        };
                        let (ws, name) = crate::session_index_db::workspace_of_dir(dir);
                        let (log_len, log_mtime) = crate::session_index_db::stat_log(dir);
                        Some(crate::session_index_db::SessionIndexRow {
                            session_id: sid,
                            directory: dir.to_string_lossy().into_owned(),
                            workspace: ws.to_string_lossy().into_owned(),
                            name,
                            title: title.clone(),
                            updated_ms: *req_ms,
                            source: String::new(),
                            log_len,
                            log_mtime_ms: if log_mtime > 0 { log_mtime } else { *mod_ms },
                        })
                    })
                    .collect();
                let expected = rows.len();
                db.upsert_many(&rows);
                crate::daemon_log::write(
                    "INFO",
                    &format!(
                        "session index db migrated {expected} legacy rows from session-meta-cache.json (db rows={})",
                        db.count()
                    ),
                );
                let _ = std::fs::rename(
                    local_root.join("session-meta-cache.json"),
                    local_root.join("session-meta-cache.json.bak-pre-sqlite"),
                );
            }
        }
        let mut saved_meta_cache_init = load_persisted_saved_meta_cache(&local_root);
        let mut session_dir_index_init: HashMap<String, (PathBuf, PathBuf)> = HashMap::new();
        if let Some(ref db) = session_index_db {
            let from_db = db.load_meta_tuples();
            if !from_db.is_empty() {
                saved_meta_cache_init = from_db;
            }
            for row in db.load_all() {
                session_dir_index_init.insert(
                    row.session_id.clone(),
                    (PathBuf::from(&row.workspace), PathBuf::from(&row.directory)),
                );
            }
        }
        // 启动维护（后台线程，不挡启动）：会话产物同哈希去重改链 + 能力旧版本过期清理（均只动衍生数据，正文不触碰）。
        if let Some(ref db) = session_index_db {
            let dirs: Vec<PathBuf> = db.load_all().iter().map(|r| PathBuf::from(&r.directory).join("files")).collect();
            std::thread::spawn(move || {
                for root in dirs {
                    if let Some(dir) = root.parent() {
                        let _ = ziagent_harness::gc_session_dir(dir);
                    }
                    let _ = ziagent_harness::dedupe_blob_dir(&root);
                }
            });
        }
        if let Some(ref home) = zi_home_for_maint {
            let versions_root = home.join("capabilities").join("versions");
            std::thread::spawn(move || prune_capability_versions(&versions_root));
        }
        Self {
            default_config: std::sync::RwLock::new(default_config),
            default_workspace: std::sync::RwLock::new(WorkspaceDefault::Fixed(default_workspace)),
            sessions: RwLock::new(HashMap::new()),
            saved_meta_cache: Arc::new(RwLock::new(saved_meta_cache_init)),
            catalog_epoch: Arc::new(AtomicU64::new(1)),
            catalog_cache: RwLock::new(None),
            catalog_lock: tokio::sync::Mutex::new(()),
            events_tx,
            model_events_tx,
            models_epoch: Arc::new(AtomicU64::new(1)),
            catalog_views_cache: std::sync::RwLock::new(None),
            bot_events_tx,
            bot_live_states: Arc::new(std::sync::RwLock::new(HashMap::new())),
            bus: Arc::new(crate::agent_bus::AgentBus::new(audit_path)),
            groups,
            schedules: std::sync::OnceLock::new(),
            schedule_events_tx,
            schedules_root,
            self_weak: std::sync::OnceLock::new(),
            gateway_hub: std::sync::OnceLock::new(),
            local_root,
            custom_zi_home,
            personal: std::sync::OnceLock::new(),
            personal_root,
            personal_reactions: std::sync::OnceLock::new(),
            #[cfg(feature = "serve")]
            peer_mesh,
            session_subs: Arc::new(std::sync::Mutex::new(HashMap::new())),
            switch_locks: Arc::new(SwitchLocks::new()),
            open_dir_locks: Arc::new(SwitchLocks::new()),
            hibernated_dirs: RwLock::new(HibernatedDirs::new()),
            session_dir_index: RwLock::new(session_dir_index_init),
            session_index_db,
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    pub fn shutdown_notify(&self) -> Arc<tokio::sync::Notify> {
        self.shutdown_notify.clone()
    }

    pub fn request_shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }

    #[cfg(feature = "serve")]
    pub fn peer_mesh(self: &Arc<Self>) -> &Arc<crate::peer_mesh::PeerMeshHub> {
        self.peer_mesh.bind_manager(Arc::downgrade(self));
        &self.peer_mesh
    }

    pub fn has_trusted_peers(&self) -> bool {
        #[cfg(feature = "serve")]
        {
            self.peer_mesh.has_peers()
        }
        #[cfg(not(feature = "serve"))]
        {
            false
        }
    }

    pub fn personal(self: &Arc<Self>) -> &Arc<crate::personal_space::PersonalSpace> {
        // 与 schedules() 同模式：首次真实使用才 open（建目录/读盘全量状态），
        // 与下面反应线程本就同为懒启动、同一触发点，语义等价。
        let space = self.personal.get_or_init(|| {
            crate::personal_space::PersonalSpace::open(self.personal_root.clone())
        });
        let _ = self.personal_reactions.get_or_init(|| {
            crate::personal_space::ReactionWorker::spawn(
                space.clone(),
                Arc::downgrade(self),
                None,
                12_000,
            )
        });
        space
    }

    pub fn session_subs(&self) -> Arc<std::sync::Mutex<HashMap<String, usize>>> {
        self.session_subs.clone()
    }

    pub fn sub_inc(&self, sid: &str) {
        let mut map = self.session_subs.lock().unwrap_or_else(|e| e.into_inner());
        *map.entry(sid.to_owned()).or_insert(0) += 1;
    }

    pub fn sub_dec(&self, sid: &str) -> usize {
        let mut map = self.session_subs.lock().unwrap_or_else(|e| e.into_inner());
        let next = map.get(sid).copied().unwrap_or(0).saturating_sub(1);
        if next == 0 {
            map.remove(sid);
        } else {
            map.insert(sid.to_owned(), next);
        }
        next
    }

    pub fn sub_count(&self, sid: &str) -> usize {
        self.session_subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sid)
            .copied()
            .unwrap_or(0)
    }

    fn open_dir_lock_key(canon: &Path) -> String {
        let s = strip_win_unc(canon);
        #[cfg(windows)]
        {
            s.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            s
        }
    }

    fn open_dir_lock_for(&self, canon: &Path) -> Arc<tokio::sync::Mutex<()>> {
        self.open_dir_locks.lock_for(&Self::open_dir_lock_key(canon))
    }

    fn release_open_dir_lock(&self, canon: &Path) {
        self.open_dir_locks.remove_for_session(&Self::open_dir_lock_key(canon));
    }

    /// 写入会话目录索引（目录构建/登记/唤醒成功时调用；值未变则不写）。
    pub(crate) async fn index_session_dir(&self, sid: &str, workspace: PathBuf, session_dir: PathBuf) {
        if sid.trim().is_empty() || session_dir.as_os_str().is_empty() {
            return;
        }
        let entry = (workspace, session_dir);
        let mut guard = self.session_dir_index.write().await;
        if guard.get(sid) != Some(&entry) {
            guard.insert(sid.to_owned(), entry);
        }
    }

    /// 写入会话目录库一行（无库时静默跳过，旧缓存路径仍在）；单行事务增量更新。
    pub(crate) fn db_upsert_session(
        &self,
        sid: &str,
        workspace: &Path,
        dir: &Path,
        name: &str,
        title: &str,
        updated_ms: u64,
        source: &str,
    ) {
        let Some(db) = &self.session_index_db else {
            return;
        };
        let (log_len, log_mtime_ms) = crate::session_index_db::stat_log(dir);
        db.upsert(&crate::session_index_db::SessionIndexRow {
            session_id: sid.to_owned(),
            directory: dir.to_string_lossy().into_owned(),
            workspace: workspace.to_string_lossy().into_owned(),
            name: name.to_owned(),
            title: title.to_owned(),
            updated_ms,
            source: source.to_owned(),
            log_len,
            log_mtime_ms,
        });
    }

    /// 按目录删除会话目录库行（会话被删除时）；无库时静默跳过。
    pub(crate) fn db_delete_by_directory(&self, dir: &Path) {
        if let Some(db) = &self.session_index_db {
            db.delete_by_directory(dir);
        }
    }

    /// 查会话目录索引：命中且会话日志仍在才算数（目录被删后回落冷扫描重新定位）。
    async fn indexed_session_dir(&self, sid: &str) -> Option<(PathBuf, PathBuf)> {
        let hit = { self.session_dir_index.read().await.get(sid).cloned() };
        match hit {
            Some(entry) if entry.1.join("logs/session.jsonl").is_file() => Some(entry),
            _ => None,
        }
    }

    /// 目录已登记且 Worker 未关闭时返回其摘要（多窗口/分屏挂接同一会话的汇合点）。
    async fn attach_live_by_dir(&self, canon: &Path) -> Option<SessionSummary> {
        let guard = self.sessions.read().await;
        guard.values().find_map(|m| {
            let mc = std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone());
            (mc == canon && !m.worker.views.borrow().closed).then(|| m.summary())
        })
    }

    async fn live_managed_by_dir(&self, canon: &Path) -> Option<(String, CommandPort, watch::Receiver<Arc<View>>)> {
        let guard = self.sessions.read().await;
        guard.values().find_map(|m| {
            let mc = std::fs::canonicalize(&m.session_dir).unwrap_or_else(|_| m.session_dir.clone());
            (mc == canon && !m.worker.views.borrow().closed).then(|| (m.session_id.clone(), m.worker.commands.clone(), m.worker.views.clone()))
        })
    }

    pub(crate) fn current_default_config(&self) -> ModelConfig {
        self.default_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn subscribe_models(&self) -> broadcast::Receiver<()> {
        self.model_events_tx.subscribe()
    }

    pub fn subscribe_bots(&self) -> broadcast::Receiver<Value> {
        self.bot_events_tx.subscribe()
    }

    pub(crate) fn notify_models_changed(&self) {
        self.models_epoch.fetch_add(1, Ordering::Release);
        *self
            .catalog_views_cache
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let _ = self.model_events_tx.send(());
    }

    pub(crate) fn current_catalog_views(&self) -> Option<(Arc<Vec<Value>>, Arc<Vec<Value>>)> {
        let epoch = self.models_epoch.load(Ordering::Acquire);
        if let Some((cached_epoch, ref views)) = *self
            .catalog_views_cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            && cached_epoch == epoch
        {
            return Some((Arc::clone(&views.0), Arc::clone(&views.1)));
        }
        let cfg = self.current_default_config();
        let (providers, catalog) = ziagent_harness::live::build_catalog_views(&cfg).ok()?;
        let shared = (Arc::new(providers), Arc::new(catalog));
        let mut g = self
            .catalog_views_cache
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if self.models_epoch.load(Ordering::Acquire) == epoch {
            *g = Some((epoch, (Arc::clone(&shared.0), Arc::clone(&shared.1))));
        }
        Some(shared)
    }

    pub(crate) fn notify_catalog_changed(&self, reason: impl Into<String>) {
        self.catalog_epoch.fetch_add(1, Ordering::Release);
        let _ = self.events_tx.send(reason.into());
    }

    pub fn bind_self(self: &Arc<Self>) {
        let _ = self.self_weak.set(Arc::downgrade(self));
    }

    pub(crate) async fn live_session_ids(&self) -> Vec<String> {
        self.sessions.read().await.keys().cloned().collect()
    }

    /// Bind the gateway hub once and fan channel-state transitions out to every
    /// live session as a dynamic prompt section (presence delta, next turn).
    pub fn bind_gateway(self: &Arc<Self>, hub: Arc<crate::gateway::GatewayHub>) {
        if self.gateway_hub.set(hub.clone()).is_err() {
            return;
        }
        let mgr = self.clone();
        tokio::spawn(async move {
            let mut rx = hub.subscribe();
            let mut prev: std::collections::HashMap<String, String> = std::collections::HashMap::new();
            for p in hub.snapshot().await.platforms {
                prev.insert(p.id.clone(), format!("{:?}", p.state));
            }
            loop {
                let delta = match rx.recv().await {
                    Ok(d) => Some(d),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                while rx.try_recv().is_ok() {}
                let snapshot = hub.snapshot().await;
                let mut changed: Vec<String> = Vec::new();
                let mut current: Vec<String> = Vec::new();
                for p in &snapshot.platforms {
                    let state = format!("{:?}", p.state);
                    if state != "Dormant" {
                        current.push(format!("{}={state}", p.id));
                    }
                }
                match &delta {
                    Some(d) if d.platform != "*" => {
                        let st = format!("{:?}", d.state);
                        if prev.get(&d.platform).map(|s| s.as_str()) != Some(st.as_str()) {
                            changed.push(format!("{}={st}", d.platform));
                            prev.insert(d.platform.clone(), st);
                        }
                    }
                    _ => {
                        for p in &snapshot.platforms {
                            let state = format!("{:?}", p.state);
                            if prev.get(&p.id).map(|s| s.as_str()) != Some(state.as_str()) {
                                changed.push(format!("{}={state}", p.id));
                                prev.insert(p.id.clone(), state);
                            }
                        }
                    }
                }
                if changed.is_empty() {
                    continue;
                }
                let text = format!(
                    "\u{8fdc}\u{7a0b}\u{6e20}\u{9053}\u{72b6}\u{6001}\u{53d8}\u{5316}\u{ff1a}{}\u{3002}\u{5f53}\u{524d}\u{975e}\u{4f11}\u{7720}\u{6e20}\u{9053}\u{ff1a}{}\u{3002}",
                    changed.join("\u{ff0c}"),
                    if current.is_empty() {
                        "\u{65e0}".to_owned()
                    } else {
                        current.join("\u{ff0c}")
                    }
                );
                for sid in mgr.live_session_ids().await {
                    let _ = mgr
                        .dispatch_from(
                            &sid,
                            None,
                            CommandRequest {
                                request_id: None,
                                command: Command::SetDynamicPrompt {
                                    tag: "ziagent.gateway_presence".into(),
                                    text: text.clone(),
                                },
                            },
                        )
                        .await;
                }
            }
        });
    }

    pub fn has_saved_schedules(&self) -> bool {
        let jobs_file = self.schedules_root.join("jobs.json");
        let Ok(meta) = std::fs::metadata(&jobs_file) else {
            return false;
        };
        if meta.len() <= 24 {
            return false;
        }
        std::fs::read(&jobs_file)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("jobs").and_then(|j| j.as_array()).map(|a| !a.is_empty()))
            .unwrap_or(false)
    }

    pub fn schedules_if_started(&self) -> Option<&Arc<crate::scheduler::ScheduleHub>> {
        self.schedules.get()
    }

    pub fn subscribe_schedule_events(
        &self,
    ) -> broadcast::Receiver<crate::scheduler::SchedulePushEvent> {
        self.schedule_events_tx.subscribe()
    }

    pub fn groups(self: &Arc<Self>) -> &Arc<crate::group_orchestrator::GroupOrchestrator> {
        self.bind_self();
        self.groups.bind_manager(Arc::downgrade(self));
        &self.groups
    }

    pub fn schedules(self: &Arc<Self>) -> &Arc<crate::scheduler::ScheduleHub> {
        self.bind_self();
        self.schedules.get_or_init(|| {
            crate::scheduler::ScheduleHub::start_with_events(
                self.schedules_root.clone(),
                self,
                self.schedule_events_tx.clone(),
            )
        })
    }

    /// 按需对会话关联模型或默认模型端点执行低开销 TLS/TCP 预握手（零 Token 消耗）。
    pub async fn preconnect_model(
        &self,
        session_id: Option<&str>,
        model_reference: Option<&str>,
    ) {
        let mut target_cfg: Option<ModelConfig> = None;
        if let Some(sid) = session_id
            && let Ok(rx) = self.subscribe(sid).await
        {
            let cur_ref = model_reference
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| rx.borrow().session.model_reference.clone());
            if let Some(ref mref) = cur_ref {
                let short = mref.strip_prefix("configured/").unwrap_or(mref);
                let cfg = self.current_default_config();
                if let Ok(resolved) = cfg.resolved_models()
                    && let Some(found) = resolved.get(short)
                {
                    target_cfg = Some(found.clone());
                }
            }
        }
        if target_cfg.is_none() {
            let cfg = self.current_default_config();
            if let Some(mref) = model_reference.map(str::trim).filter(|s| !s.is_empty()) {
                let short = mref.strip_prefix("configured/").unwrap_or(mref);
                if let Ok(resolved) = cfg.resolved_models()
                    && let Some(found) = resolved.get(short)
                {
                    target_cfg = Some(found.clone());
                }
            }
            if target_cfg.is_none() && !cfg.is_unconfigured() {
                let active_key = cfg.model.strip_prefix("configured/").unwrap_or(&cfg.model);
                if let Ok(resolved) = cfg.resolved_models()
                    && let Some(found) = resolved.get(active_key)
                {
                    target_cfg = Some(found.clone());
                } else {
                    target_cfg = Some(cfg);
                }
            }
        }
        if let Some(cfg) = target_cfg {
            ziagent_provider::preconnect_endpoint(&cfg).await;
        }
    }

    pub fn agent_bus(&self) -> &Arc<crate::agent_bus::AgentBus> {
        &self.bus
    }

    pub async fn send_bus_envelope(
        &self,
        env: crate::agent_bus::BusEnvelope,
    ) -> Result<crate::agent_bus::BusDeliveryReport, String> {
        let (published, topic_subs) = self.bus.publish(env)?;
        let hook_ws = self.default_workspace();
        let hook_payload = serde_json::json!({
            "envelope_id": published.id.clone(),
            "from_handle": published.from_handle.clone(),
            "from_session": published.from_session.clone(),
            "kind": published.kind.as_str(),
            "urgent": published.urgent,
            "summary": published.summary.clone(),
        });
        tokio::task::spawn_blocking(move || {
            ziagent_harness::user_hooks::fire_workspace_daemon_event(
                &hook_ws,
                ziagent_harness::user_hooks::config::HookEventKind::AgentBusReceived,
                hook_payload,
            );
        });
        let mut delivered_sessions = Vec::new();
        let mut queued_bots = Vec::new();
        let mut warnings = Vec::new();
        let rendered = published.render_machine_envelope();
        let input_mode = if published.urgent {
            ziagent_harness::command_service::InputMode::Steer
        } else {
            ziagent_harness::command_service::InputMode::Queue
        };

        let mut session_targets: Vec<String> = Vec::new();
        match &published.target {
            crate::agent_bus::BusTarget::Session { session_id } => {
                session_targets.push(session_id.clone());
            }
            crate::agent_bus::BusTarget::Bot { name, scope } => {
                queued_bots.push(format!("{scope}:{name}"));
            }
            crate::agent_bus::BusTarget::Topic { .. } => {
                for sub in topic_subs {
                    if let Some(sid) = sub.session_id {
                        session_targets.push(sid);
                    } else if let Some(bot) = sub.bot_name {
                        let scope = sub.bot_scope.unwrap_or_else(|| "project".into());
                        queued_bots.push(format!("{scope}:{bot}"));
                    }
                }
            }
        }

        for sid in session_targets {
            match self.get_port(&sid).await {
                Ok(port) => {
                    let req = CommandRequest {
                        request_id: Some(published.id.clone()),
                        command: Command::Submit {
                            text: rendered.clone(),
                            images: Vec::new(),
                            attachments: Vec::new(),
                            mode: input_mode,
                            effort: None,
                        },
                    };
                    match port.call(req).await {
                        Ok(Ok(_)) => delivered_sessions.push(sid),
                        Ok(Err(f)) => warnings.push(format!("{sid}: {}", f.message)),
                        Err(e) => warnings.push(format!("{sid}: {e}")),
                    }
                }
                Err(e) => warnings.push(e),
            }
        }

        Ok(crate::agent_bus::BusDeliveryReport {
            envelope_id: published.id,
            delivered_sessions,
            queued_bots,
            warnings,
        })
    }

    /// Only the daemon's implicit default follows the date. CLI paths and custom
    /// directories (even ones named YYYY-MM-DD) remain exactly as requested.
    pub fn with_daily_workspace(mut self, daily: bool) -> Self {
        if daily {
            self.default_workspace = std::sync::RwLock::new(WorkspaceDefault::daily(self.default_workspace()));
        }
        self
    }

    pub fn default_workspace(&self) -> PathBuf {
        self.default_workspace.read().unwrap_or_else(|e| e.into_inner()).path()
    }

    pub fn set_default_workspace(&self, requested: Option<&str>) -> Result<(String, bool), String> {
        let (target, custom) = match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let p = PathBuf::from(raw);
                if !p.is_absolute() {
                    return Err("默认工作区必须是绝对路径".into());
                }
                std::fs::create_dir_all(&p)
                    .map_err(|e| format!("无法创建工作区目录 {}：{e}", p.display()))?;
                (std::fs::canonicalize(&p).unwrap_or(p), true)
            }
            // Validate before removing the override. A reset must never read a
            // different (e.g. production) instance's preference.
            None => (crate::daemon_catalog::daily_desktop_workspace()?, false),
        };
        let display = strip_win_unc(&target);
        {
            let mut ws = self.default_workspace.write().unwrap_or_else(|e| e.into_inner());
            write_local_pref_at(&self.local_root, "default_workspace", custom.then_some(display.as_str()))?;
            // Older desktop builds expect this compatibility marker.
            let _ = write_local_pref_at(&self.local_root, "default_workspace.explicit", custom.then_some("explicit\n"));
            *ws = if custom { WorkspaceDefault::Fixed(target) } else { WorkspaceDefault::daily(target) };
        }
        self.notify_catalog_changed("workspace");
        Ok((display, custom))
    }

    pub fn default_model_overview(&self) -> (String, Vec<Value>, Vec<Value>) {
        let cfg = self.current_default_config();
        let default_model = cfg
            .model
            .strip_prefix("configured/")
            .unwrap_or(&cfg.model)
            .to_owned();
        let (providers, catalog) = self
            .current_catalog_views()
            .map(|(p, c)| ((*p).clone(), (*c).clone()))
            .unwrap_or_else(|| (Vec::new(), Vec::new()));
        (default_model, catalog, providers)
    }

    pub async fn record_probed_models(&self, session_id: Option<&str>, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let anchor = if let Some(sid) = session_id
            && let Ok(rx) = self.subscribe(sid).await
        {
            Some(rx.borrow().session.model.clone())
        } else {
            None
        };
        let saved_entry = {
            let mut cfg = self.default_config.write().unwrap_or_else(|e| e.into_inner());
            ziagent_harness::live::expand_config_with_probed_ids(
                &mut cfg,
                anchor.as_deref(),
                ids,
            )
            .ok()
        };
        if let Some((provider, base_url)) = saved_entry {
            persist_probed_models(provider, base_url, ids);
            self.notify_models_changed();
        }
    }

    pub fn set_default_model(&self, model: &str) -> Result<String, String> {
        let key = model.trim().strip_prefix("configured/").unwrap_or(model.trim());
        if key.is_empty() {
            return Err("默认模型名称不能为空".into());
        }
        let mut cfg = self.default_config.write().unwrap_or_else(|e| e.into_inner());
        let resolved = cfg.resolved_models().map_err(|e| e.to_string())?;
        let matched = if resolved.contains_key(key) {
            key.to_owned()
        } else {
            let mut hits = resolved.iter().filter(|(_, c)| c.model == key).map(|(id, _)| id);
            match (hits.next(), hits.next()) {
                (Some(id), None) => id.clone(),
                (Some(_), Some(_)) => {
                    return Err(format!("多个供应商下均存在模型 {key}，请按供应商精确选择"));
                }
                _ => return Err(format!("模型不在当前目录中：{key}")),
            }
        };
        cfg.model = matched.clone();
        write_local_pref_at(&self.local_root, "default_model", Some(&matched))?;
        self.notify_models_changed();
        Ok(matched)
    }

    pub fn subscribe_catalog(&self) -> broadcast::Receiver<String> {
        self.events_tx.subscribe()
    }

    fn build_peer_node(
        &self,
    ) -> (
        Option<Box<dyn FnOnce(String) + Send>>,
        Option<Arc<dyn crate::protocol::PeerNodeHandler>>,
    ) {
        #[cfg(feature = "serve")]
        {
            let b = crate::peer_mesh::PeerNodeBridgeImpl::new(self.peer_mesh.clone(), None);
            let h: Arc<dyn crate::protocol::PeerNodeHandler> = b.clone();
            (Some(Box::new(move |sid| b.set_session_id(sid))), Some(h))
        }
        #[cfg(not(feature = "serve"))]
        {
            (None, None)
        }
    }

    fn build_im_send(&self) -> Option<Arc<dyn crate::protocol::ImSendHandler>> {
        let h: Arc<dyn crate::protocol::ImSendHandler> =
            Arc::new(crate::gateway::ImSendBridgeImpl::new(self.default_workspace()));
        Some(h)
    }

    fn build_schedule_tool(&self) -> Option<Arc<dyn crate::protocol::ScheduleToolHandler>> {
        if let Some(hub) = self.schedules.get() {
            return Some(
                crate::personal_space::ScheduleToolBridgeImpl::new(Arc::downgrade(hub))
                    as Arc<dyn crate::protocol::ScheduleToolHandler>,
            );
        }
        self.self_weak.get().map(|weak| {
            crate::personal_space::ScheduleToolBridgeImpl::new_lazy(weak.clone())
                as Arc<dyn crate::protocol::ScheduleToolHandler>
        })
    }

    pub async fn open_or_attach(&self, params: OpenSessionParams) -> Result<SessionSummary, String> {
        let workspace_raw = params
            .workspace
            .unwrap_or_else(|| self.default_workspace());
        let is_explicit_resume = params.resume.is_some() || params.session_dir.is_some();
        // 工作区目录被移动/删除时不得连带拒绝打开已存在的会话（「找不到/无法打开」）：
        // 显式恢复时从会话目录的 .ziagent/sessions 层级反推工作区，仍失败才报错。
        let derived_workspace = params.session_dir.as_deref().and_then(|d| {
            let sessions_root = d.parent()?;
            let dot_ziagent = sessions_root.parent()?;
            (d.file_name().is_some()
                && sessions_root.file_name().and_then(|s| s.to_str()) == Some("sessions")
                && dot_ziagent.file_name().and_then(|s| s.to_str()) == Some(".ziagent"))
            .then(|| dot_ziagent.parent().map(|p| p.to_path_buf()))
            .flatten()
        });
        let workspace = match std::fs::canonicalize(&workspace_raw) {
            Ok(w) => w,
            Err(e) => {
                let fallback = derived_workspace
                    .as_ref()
                    .and_then(|d| std::fs::canonicalize(d).ok())
                    .or_else(|| {
                        std::fs::create_dir_all(&workspace_raw)
                            .ok()
                            .and_then(|()| std::fs::canonicalize(&workspace_raw).ok())
                    })
                    .or_else(|| {
                        is_explicit_resume.then(|| {
                            std::fs::canonicalize(self.default_workspace())
                                .unwrap_or_else(|_| self.default_workspace())
                        })
                    });
                match fallback {
                    Some(w) => w,
                    None => return Err(format!("无法打开工作区 {}：{e}", workspace_raw.display())),
                }
            }
        };
        ziagent_harness::usage::record_known_workspace(&workspace);
        let (name, session_dir) = if let Some(explicit_dir) = params.session_dir {
            if !explicit_dir.join("logs/session.jsonl").is_file() {
                return Err(format!("未找到会话日志：{}", explicit_dir.display()));
            }
            let dir_name = explicit_dir
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("session")
                .to_owned();
            (dir_name, explicit_dir)
        } else {
            let sessions_root = workspace.join(".ziagent/sessions");
            let selection = if let Some(name) = params.resume.as_deref() {
                Selection::Resume(name.to_owned())
            } else if let Some(name) = params.name.as_deref() {
                Selection::Named(name.to_owned())
            } else {
                Selection::Fresh
            };
            selection.open(&sessions_root)?
        };
        let canonical_dir = std::fs::canonicalize(&session_dir).unwrap_or_else(|_| session_dir.clone());

        // 同一会话允许多窗口/多分屏同时打开：按目录串行打开登记，后到者直接挂接已运行的 Worker。
        let open_lock = self.open_dir_lock_for(&canonical_dir);
        let _open_guard = open_lock.lock().await;
        if let Some(existing) = self.attach_live_by_dir(&canonical_dir).await {
            drop(_open_guard); drop(open_lock);
            self.release_open_dir_lock(&canonical_dir);
            return Ok(existing);
        }

        let initial_disk_ms = if is_explicit_resume {
            ziagent_harness::saved_session_meta(&session_dir).map(|m| m.updated_ms)
        } else {
            None
        };

        let (bind_peer_sid, peer_node_opt) = self.build_peer_node();
        let im_send_opt = self.build_im_send();

        let worker = Worker::start_with(SessionLaunch {
            config: self.current_default_config(),
            catalog_views: self.current_catalog_views(),
            workspace: workspace.clone(),
            session_dir: session_dir.clone(),
            run_budget: params.run_budget,
            client: params.client,
            persona_prompt: None,
            model_override: None,
            effort_override: None,
            session_title: None,
            group_collab: None,
            bot_group: Some((
                self.groups.bot_group_handler(Some(crate::group_store::BotRef {
                    scope: "global".into(),
                    name: "default".into(),
                })),
                true,
            )),
            bot_profile: None,
            personal_companion: None,
            schedule_tool: self.build_schedule_tool(),
            peer_node: peer_node_opt,
            im_send: im_send_opt,
        });
        let summary = match self
            .register_session(name, workspace, session_dir, worker, false, initial_disk_ms)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                // 并发打开败者兜底：短暂轮询胜者登记并直接挂接，绝不把 SessionInUse 甩给用户。
                let mut attached = None;
                for _ in 0..20 {
                    if let Some(s) = self.attach_live_by_dir(&canonical_dir).await {
                        attached = Some(s);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                match attached {
                    Some(s) => {
                        drop(_open_guard); drop(open_lock);
                        self.release_open_dir_lock(&canonical_dir);
                        return Ok(s);
                    }
                    None => return Err(e),
                }
            }
        };
        crate::daemon_log::write(
            "INFO",
            &format!(
                "session cold-open sid={} explicit_resume={}",
                summary.session_id, is_explicit_resume
            ),
        );
        if let Some(bind) = bind_peer_sid {
            bind(summary.session_id.clone());
        }
        drop(_open_guard); drop(open_lock);
        self.release_open_dir_lock(&canonical_dir);
        Ok(summary)
    }

    async fn register_session(
        &self,
        name: String,
        workspace: PathBuf,
        session_dir: PathBuf,
        worker: Worker,
        hidden_from_catalog: bool,
        initial_active_ms: Option<u64>,
    ) -> Result<SessionSummary, String> {
        let session_dir = std::fs::canonicalize(&session_dir).unwrap_or(session_dir);
        let ready_view = worker.ready().await?;
        let session_id = ready_view.session.session_id.clone();
        let summary = summary_from_view(&name, &workspace, &ready_view, Some(&session_id));
        let live_req_ms = ready_view.session.last_request_ms;
        let resolved_active_ms = if live_req_ms > 0 {
            live_req_ms
        } else {
            initial_active_ms.unwrap_or_else(now_epoch_ms)
        };
        let last_active_ms = Arc::new(AtomicU64::new(resolved_active_ms));
        let catalog_watcher = (!hidden_from_catalog).then(|| {
            spawn_catalog_watcher(
                session_id.clone(),
                name.clone(),
                workspace.clone(),
                session_dir.clone(),
                self.local_root.clone(),
                worker.views.clone(),
                self.events_tx.clone(),
                self.catalog_epoch.clone(),
                last_active_ms.clone(),
                self.saved_meta_cache.clone(),
            )
        });
        self.index_session_dir(&session_id, workspace.clone(), session_dir.clone())
            .await;
        self.db_upsert_session(
            &session_id,
            &workspace,
            &session_dir,
            &name,
            summary.title.as_str(),
            resolved_active_ms,
            "",
        );
        if let Some(ref db) = self.session_index_db {
            let doc_text = ready_view
                .session
                .items
                .iter()
                .find_map(|item| match item {
                    crate::protocol::DisplayItem::User { text, .. } if !text.trim().is_empty() => Some(text.clone()),
                    _ => None,
                })
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect::<String>())
                .unwrap_or_default();
            db.upsert_doc(&session_id, summary.title.as_str(), &doc_text, resolved_active_ms);
        }
        self.sessions.write().await.insert(
            session_id.clone(),
            ManagedSession {
                session_id: session_id.clone(),
                name,
                workspace,
                session_dir,
                hidden_from_catalog,
                last_active_ms,
                worker,
                catalog_watcher,
            },
        );
        if !hidden_from_catalog {
            self.notify_catalog_changed(session_id);
        }
        Ok(summary)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_managed_session(
        &self,
        name: String,
        workspace_raw: PathBuf,
        session_dir: PathBuf,
        client: ClientProfile,
        persona_prompt: Option<String>,
        model_override: Option<String>,
        effort_override: Option<String>,
        session_title: Option<String>,
        group_collab: Option<Arc<dyn GroupCollabHandler>>,
        bot_group: Option<(Arc<dyn crate::protocol::BotGroupHandler>, bool)>,
        bot_profile: Option<(BotSummary, PathBuf)>,
    ) -> Result<(String, CommandPort, watch::Receiver<Arc<View>>), String> {
        std::fs::create_dir_all(&workspace_raw)
            .map_err(|e| format!("无法准备会话工作目录 {}：{e}", workspace_raw.display()))?;
        std::fs::create_dir_all(&session_dir)
            .map_err(|e| format!("无法准备会话目录 {}：{e}", session_dir.display()))?;
        let workspace = std::fs::canonicalize(&workspace_raw)
            .map_err(|e| format!("无法打开工作区 {}：{e}", workspace_raw.display()))?;
        ziagent_harness::usage::record_known_workspace(&workspace);
        let canonical_dir = std::fs::canonicalize(&session_dir).unwrap_or_else(|_| session_dir.clone());

        // 与 open_or_attach 共用按目录打开锁：Bot/托管会话被多窗口并发打开时同样只建一个 Worker。
        let open_lock = self.open_dir_lock_for(&canonical_dir);
        let _open_guard = open_lock.lock().await;
        if let Some(existing) = self.live_managed_by_dir(&canonical_dir).await {
            drop(_open_guard); drop(open_lock);
            self.release_open_dir_lock(&canonical_dir);
            return Ok(existing);
        }

        let (bind_peer_sid, peer_node_opt) = self.build_peer_node();
        let im_send_opt = self.build_im_send();

        let bot_meta = bot_profile.as_ref().map(|(b, _)| (b.scope.clone(), b.name.clone()));
        let worker = Worker::start_with(SessionLaunch {
            config: self.current_default_config(),
            catalog_views: self.current_catalog_views(),
            workspace: workspace.clone(),
            session_dir: session_dir.clone(),
            run_budget: None,
            client,
            persona_prompt,
            model_override,
            effort_override,
            session_title,
            group_collab,
            bot_group,
            bot_profile,
            personal_companion: None,
            schedule_tool: self.build_schedule_tool(),
            peer_node: peer_node_opt,
            im_send: im_send_opt,
        });
        let ready_view = match worker.ready().await {
            Ok(v) => v,
            Err(e) => {
                let mut attached = None;
                for _ in 0..20 {
                    if let Some(existing) = self.live_managed_by_dir(&canonical_dir).await {
                        attached = Some(existing);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                match attached {
                    Some(existing) => {
                        drop(_open_guard); drop(open_lock);
                        self.release_open_dir_lock(&canonical_dir);
                        return Ok(existing);
                    }
                    None => return Err(e),
                }
            }
        };
        let session_id = ready_view.session.session_id.clone();
        if let Some(bind) = bind_peer_sid {
            bind(session_id.clone());
        }
        let port = worker.commands.clone();
        let views = worker.views.clone();
        let bot_watcher =
            self.spawn_bot_live_watcher(bot_meta, &session_id, &ready_view, views.clone());
        {
            let mut guard = self.sessions.write().await;
            guard.insert(
                session_id.clone(),
                ManagedSession {
                    session_id: session_id.clone(),
                    name,
                    workspace,
                    session_dir,
                    hidden_from_catalog: true,
                    last_active_ms: Arc::new(AtomicU64::new(ready_view.session.last_request_ms)),
                    worker,
                    catalog_watcher: bot_watcher,
                },
            );
        }
        drop(_open_guard); drop(open_lock);
        self.release_open_dir_lock(&canonical_dir);
        Ok((session_id, port, views))
    }

    pub async fn attach_existing(
        &self,
        name: String,
        workspace: PathBuf,
        session_dir: PathBuf,
        worker: Worker,
    ) -> Result<SessionSummary, String> {
        let disk_ms = ziagent_harness::saved_session_meta(&session_dir).map(|m| m.updated_ms);
        self.register_session(name, workspace, session_dir, worker, false, disk_ms)
            .await
    }

    /// 索引快路径：作用域工作区已同步进会话目录库时，直接用库行组装 saved 目录，
    /// 免去每次目录请求都全量扫盘（多工作区 + 数百会话时单次构建达百毫秒级且被 catalog_lock 串行化）。
    /// 库行指向的目录不存在（索引过期）或库空时返回 None，由调用方回落全量构建自愈并重同步。
    async fn catalog_from_index(
        &self,
        scoped_ws: &Path,
        open: Vec<SessionSummary>,
        open_by_dir: &HashMap<PathBuf, (String, String, u64)>,
    ) -> Option<SessionCatalog> {
        let db = self.session_index_db.clone()?;
        if db.is_empty() {
            return None;
        }
        let archived = crate::daemon_catalog::archived_keys_set(&self.local_root);
        let rows = tokio::task::spawn_blocking(move || db.load_all()).await.ok()?;
        let mut open_by_key: HashMap<String, (String, String, u64)> = HashMap::with_capacity(open_by_dir.len());
        for (p, v) in open_by_dir {
            let k = strip_win_unc(p);
            #[cfg(windows)]
            let k = k.to_ascii_lowercase();
            open_by_key.insert(k, v.clone());
        }
        let mut saved: Vec<SavedSessionEntry> = Vec::new();
        for row in rows {
            let dir = PathBuf::from(&row.directory);
            if !dir.is_dir() {
                continue;
            }
            let dir_key = strip_win_unc(&dir);
            #[cfg(windows)]
            let dir_key = dir_key.to_ascii_lowercase();
            let open_entry = open_by_key.get(&dir_key);
            if open_entry.is_none()
                && (archived.contains(&dir_key)
                    || archived.contains(&crate::daemon_catalog::norm_archive_key(&format!("{}::{}", row.workspace, row.name))))
            {
                continue;
            }
            let (title, sid, updated_ms) = match open_entry {
                Some((id, open_title, live_ms)) => (
                    if open_title != &row.name { open_title.clone() } else { row.title.clone() },
                    Some(id.clone()),
                    if *live_ms > 0 { *live_ms } else if row.updated_ms > 0 { row.updated_ms } else { row.log_mtime_ms },
                ),
                None => (
                    row.title.clone(),
                    if row.session_id.trim().is_empty() { None } else { Some(row.session_id.clone()) },
                    if row.updated_ms > 0 { row.updated_ms } else { row.log_mtime_ms },
                ),
            };
            saved.push(SavedSessionEntry {
                is_open: open_entry.is_some(),
                session_id: sid,
                title,
                updated_ms,
                name: row.name.clone(),
                workspace: row.workspace.clone(),
                session_dir: row.directory.clone(),
                source: row.source.clone(),
                summary: String::new(),
            });
        }
        if saved.is_empty() {
            return None;
        }
        saved.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then_with(|| a.name.cmp(&b.name)));
        Some(SessionCatalog {
            workspace: strip_win_unc(scoped_ws).to_owned(),
            open,
            saved,
        })
    }

    pub async fn catalog(&self, workspace: Option<&Path>) -> Result<SessionCatalog, String> {
        let default_ws = self.default_workspace();
        let canon_default = std::fs::canonicalize(&default_ws).unwrap_or_else(|_| default_ws.clone());
        let scoped_ws = workspace
            .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
        let default_key = {
            let s = strip_win_unc(&canon_default);
            #[cfg(windows)]
            { s.to_ascii_lowercase() }
            #[cfg(not(windows))]
            { s }
        };
        let scoped_key = scoped_ws.as_deref().map(|p| {
            let s = strip_win_unc(p);
            #[cfg(windows)]
            { s.to_ascii_lowercase() }
            #[cfg(not(windows))]
            { s }
        });

        let epoch = self.catalog_epoch.load(Ordering::Acquire);
        {
            let cached_guard = self.catalog_cache.read().await;
            if let Some(c) = cached_guard.as_ref()
                && c.epoch == epoch
                && c.scoped_ws == scoped_key
                && c.default_ws == default_key
                && c.built_at.elapsed() < Duration::from_secs(20)
            {
                return Ok(c.catalog.clone());
            }
        }

        let _build_guard = self.catalog_lock.lock().await;
        let epoch = self.catalog_epoch.load(Ordering::Acquire);
        {
            let cached_guard = self.catalog_cache.read().await;
            if let Some(c) = cached_guard.as_ref()
                && c.epoch == epoch
                && c.scoped_ws == scoped_key
                && c.default_ws == default_key
                && c.built_at.elapsed() < Duration::from_secs(20)
            {
                return Ok(c.catalog.clone());
            }
        }

        let guard = self.sessions.read().await;
        let mut open_timed: Vec<(u64, SessionSummary)> = Vec::with_capacity(guard.len());
        let mut open_by_dir: HashMap<PathBuf, (String, String, u64)> = HashMap::new();
        let mut open_workspaces: Vec<PathBuf> = Vec::new();
        for managed in guard.values() {
            if managed.hidden_from_catalog {
                continue;
            }
            if let Some(ref filter_ws) = scoped_ws
                && !same_workspace(&managed.workspace, filter_ws)
            {
                continue;
            }
            let sum = managed.summary();
            let active_ms = managed.last_active_ms.load(Ordering::Relaxed);
            let m_canon_dir = std::fs::canonicalize(&managed.session_dir)
                .unwrap_or_else(|_| managed.session_dir.clone());
            open_by_dir.insert(
                m_canon_dir,
                (managed.session_id.clone(), sum.title.clone(), active_ms),
            );
            open_workspaces.push(managed.workspace.clone());
            open_timed.push((active_ms, sum));
        }
        drop(guard);
        open_timed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        let open: Vec<SessionSummary> = open_timed.into_iter().map(|(_, s)| s).collect();
        // 内存休眠驱逐后会话不在 open 中：其工作区仍须纳入 saved 扫描，
        // 否则唯一会话被驱逐的工作区会在目录里整体消失（历史“找都找不到”）。
        {
            let hib = self.hibernated_dirs.read().await;
            for (ws, _) in hib.values() {
                open_workspaces.push(ws.clone());
            }
        }
        let mut cat = match scoped_ws.clone() {
            Some(ref sw) if self.session_index_db.is_some() => match self.catalog_from_index(sw, open.clone(), &open_by_dir).await {
                Some(cat) => cat,
                None => build_session_catalog(scoped_ws, canon_default, self.local_root.clone(), open, open_workspaces, open_by_dir, &self.saved_meta_cache).await?,
            },
            _ => build_session_catalog(scoped_ws, canon_default, self.local_root.clone(), open, open_workspaces, open_by_dir, &self.saved_meta_cache).await?,
        };
        // 搜索摘要旁路：把文档表里的首问摘要填入目录条目（正文仍只存会话日志，本表只是摘要）。
        if let Some(ref db) = self.session_index_db {
            let docs = db.load_doc_summaries();
            if !docs.is_empty() {
                for entry in cat.saved.iter_mut() {
                    if let Some(sid) = &entry.session_id
                        && let Some(text) = docs.get(sid)
                    {
                        entry.summary = text.clone();
                    }
                }
            }
        }
        // 同步填充会话目录索引：已保存条目自带会话目录；活动条目无目录字段则按
        // 工作区/名称拼出。后续任意标签点击的唤醒都走索引，不再扫盘。
        {
            let mut idx = self.session_dir_index.write().await;
            for entry in &cat.saved {
                if let (Some(sid), false) = (&entry.session_id, entry.session_dir.is_empty()) {
                    idx.insert(
                        sid.clone(),
                        (PathBuf::from(&entry.workspace), PathBuf::from(&entry.session_dir)),
                    );
                }
            }
            for open_entry in &cat.open {
                if !open_entry.session_id.is_empty()
                    && !open_entry.workspace.is_empty()
                    && !open_entry.name.is_empty()
                {
                    let workspace = PathBuf::from(&open_entry.workspace);
                    let dir = workspace.join(".ziagent/sessions").join(&open_entry.name);
                    idx.entry(open_entry.session_id.clone()).or_insert((workspace, dir));
                }
            }
        }
        // 同步进会话目录库（后台事务写入）：重启后由库直接灌回内存索引/元数据缓存，
        // 不再依赖首次全量目录构建；库缺失时旧 JSON 缓存路径仍兜底。
        if let Some(ref db) = self.session_index_db {
            let mut rows: Vec<crate::session_index_db::SessionIndexRow> = Vec::new();
            for entry in &cat.saved {
                if let (Some(sid), false) = (&entry.session_id, entry.session_dir.is_empty()) {
                    let dir = PathBuf::from(&entry.session_dir);
                    let (log_len, log_mtime_ms) = crate::session_index_db::stat_log(&dir);
                    rows.push(crate::session_index_db::SessionIndexRow {
                        session_id: sid.clone(),
                        directory: entry.session_dir.clone(),
                        workspace: entry.workspace.clone(),
                        name: entry.name.clone(),
                        title: entry.title.clone(),
                        updated_ms: entry.updated_ms,
                        source: entry.source.clone(),
                        log_len,
                        log_mtime_ms,
                    });
                }
            }
            for open_entry in &cat.open {
                if !open_entry.session_id.is_empty() && !open_entry.workspace.is_empty() {
                    let dir = PathBuf::from(&open_entry.workspace)
                        .join(".ziagent/sessions")
                        .join(&open_entry.name);
                    let (log_len, log_mtime_ms) = crate::session_index_db::stat_log(&dir);
                    rows.push(crate::session_index_db::SessionIndexRow {
                        session_id: open_entry.session_id.clone(),
                        directory: dir.to_string_lossy().into_owned(),
                        workspace: open_entry.workspace.clone(),
                        name: open_entry.name.clone(),
                        title: open_entry.title.clone(),
                        updated_ms: 0,
                        source: String::new(),
                        log_len,
                        log_mtime_ms,
                    });
                }
            }
            if !rows.is_empty() {
                let db2 = db.clone();
                tokio::task::spawn_blocking(move || db2.upsert_many(&rows));
            }
        }
        if self.catalog_epoch.load(Ordering::Acquire) == epoch {
            *self.catalog_cache.write().await = Some(CachedCatalog {
                epoch,
                scoped_ws: scoped_key,
                default_ws: default_key,
                built_at: Instant::now(),
                catalog: cat.clone(),
            });
        }
        Ok(cat)
    }

    /// 游标分页版目录读取：复用 `catalog()` 的缓存/排序结果（不新建扫描路径），
    /// 再由 [`paginate_session_catalog`] 切片并计算 `next_cursor`。
    /// `after`/`limit` 皆缺省时等价旧全量行为（`next_cursor=None`），供 HTTP/IPC 分页参数共用；
    /// 既有 `catalog()` 签名保持不变，存量调用方不受影响。
    pub async fn catalog_page(
        &self,
        workspace: Option<&Path>,
        after: Option<&str>,
        limit: Option<usize>,
    ) -> Result<(SessionCatalog, Option<String>), String> {
        let cat = self.catalog(workspace).await?;
        Ok(paginate_session_catalog(&cat, after, limit))
    }

    /// 清空目录单槽缓存（idle deep trim 调用）：下一次 `catalog()` 请求因缓存为空自动重建。
    /// 与 `catalog()` 相同的锁序（`catalog_lock` → `catalog_cache`），避免与在途构建竞态后回填。
    pub(crate) async fn clear_catalog_cache(&self) {
        let _build_guard = self.catalog_lock.lock().await;
        *self.catalog_cache.write().await = None;
    }

    pub async fn first_session_id(&self) -> Option<String> {
        let guard = self.sessions.read().await;
        guard.keys().min().cloned()
    }

    pub async fn session_count(&self) -> usize {
        self.sessions.read().await.len()
    }

    pub async fn get_port(&self, session_id: &str) -> Result<CommandPort, String> {
        let guard = self.sessions.read().await;
        guard
            .get(session_id)
            .map(|m| m.worker.commands.clone())
            .ok_or_else(|| format!("未找到活动会话：{session_id}"))
    }

    /// 内存休眠会话的透明唤醒：按登记目录重新打开（订阅/分发直达时兜底，桌面端发送前亦会先重开）。
    /// 登记条目缺失（超上限淘汰或从未登记）时从磁盘会话目录冷加载定位后重开，定位不到才报错。
    /// 同一会话的并发唤醒在此串行去重：后到者等候首个唤醒者完成冷加载后直接复查活动表，
    /// 避免两路订阅各自全盘扫描磁盘目录并重复建 Worker（历史会话打开缓慢的来源之一）。
    pub async fn wake_hibernated_session(&self, session_id: &str) -> Result<(), String> {
        let lock_key = format!("\u{0}wake:{session_id}");
        let wake_lock = self.switch_locks.lock_for(&lock_key);
        let _guard = wake_lock.lock().await;
        {
            let guard = self.sessions.read().await;
            if guard.get(session_id).is_some_and(|m| !m.worker.views.borrow().closed) {
                return Ok(());
            }
        }
        let result = self.wake_hibernated_inner(session_id).await;
        drop(_guard);
        drop(wake_lock);
        self.switch_locks.remove_for_session(&lock_key);
        result
    }

    async fn wake_hibernated_inner(&self, session_id: &str) -> Result<(), String> {
        let entry = { self.hibernated_dirs.write().await.remove(session_id) };
        let (workspace, session_dir) = match entry {
            Some(entry) => {
                crate::daemon_log::write(
                    "INFO",
                    &format!("session wake (ram-idle) sid={session_id}"),
                );
                entry
            }
            None => {
                // 冷加载兜底：先查会话目录索引（目录构建已全量填充），命中即零扫盘重开；
                // 未命中才扫描默认工作区与已知聊天工作区下的 .ziagent/sessions
                //（spawn_blocking 避免阻塞异步运行时）。
                let indexed = self.indexed_session_dir(session_id).await;
                let found = match indexed {
                    Some(entry) => Some(entry),
                    None => {
                        let mut workspaces = vec![self.default_workspace()];
                        workspaces.extend(ziagent_harness::usage::known_chat_workspaces(&[]));
                        let mut seen = HashSet::new();
                        workspaces.retain(|ws| seen.insert(strip_win_unc(ws)));
                        let sid_owned = session_id.to_owned();
                        tokio::task::spawn_blocking(move || {
                            find_hibernated_on_disk_in(&workspaces, &sid_owned)
                        })
                        .await
                        .ok()
                        .flatten()
                    }
                };
                let Some(entry) = found else {
                    return Err(format!("未找到活动会话：{session_id}"));
                };
                self.index_session_dir(session_id, entry.0.clone(), entry.1.clone())
                    .await;
                crate::daemon_log::write(
                    "INFO",
                    &format!("session wake (cold-load) sid={session_id}"),
                );
                entry
            }
        };
        self.open_or_attach(OpenSessionParams {
            workspace: Some(workspace),
            session_dir: Some(session_dir),
            client: ClientProfile {
                kind: ClientKind::Desktop,
                interactive: true,
                supports_images: true,
                sidebar_preview: true,
                visual_components: false,
                prompt_hint: None,
                ..Default::default()
            },
            ..Default::default()
        })
        .await?;
        Ok(())
    }

    pub async fn subscribe(&self, session_id: &str) -> Result<watch::Receiver<Arc<View>>, String> {
        {
            let guard = self.sessions.read().await;
            if let Some(m) = guard.get(session_id) {
                return Ok(m.worker.views.clone());
            }
        }
        self.wake_hibernated_session(session_id).await?;
        let guard = self.sessions.read().await;
        guard
            .get(session_id)
            .map(|m| m.worker.views.clone())
            .ok_or_else(|| format!("未找到活动会话：{session_id}"))
    }

    pub async fn dispatch(
        &self,
        session_id: &str,
        request: CommandRequest,
    ) -> Result<Result<Reply, Failure>, String> {
        self.dispatch_from(session_id, None, request).await
    }

    async fn recover_closed_session(&self, session_id: &str) -> Result<(CommandPort, Arc<AtomicU64>), String> {
        let removed = {
            let mut guard = self.sessions.write().await;
            let Some(cur) = guard.get(session_id) else {
                return Err(format!("未找到活动会话：{session_id}"));
            };
            if !cur.worker.views.borrow().closed {
                return Ok((cur.worker.commands.clone(), cur.last_active_ms.clone()));
            }
            guard.remove(session_id)
        };
        let Some(prev) = removed else {
            return Err(format!("未找到活动会话：{session_id}"));
        };
        let (bind_peer_sid, peer_node_opt) = self.build_peer_node();
        let im_send_opt = self.build_im_send();
        let client = ClientProfile::from_entrypoint(&prev.worker.views.borrow().session.entrypoint);
        let worker = Worker::start_with(SessionLaunch {
            config: self.current_default_config(),
            catalog_views: self.current_catalog_views(),
            workspace: prev.workspace.clone(),
            session_dir: prev.session_dir.clone(),
            run_budget: None,
            client,
            persona_prompt: None,
            model_override: None,
            effort_override: None,
            session_title: None,
            group_collab: None,
            bot_group: Some((
                self.groups.bot_group_handler(Some(crate::group_store::BotRef {
                    scope: "global".into(),
                    name: "default".into(),
                })),
                true,
            )),
            bot_profile: None,
            personal_companion: None,
            schedule_tool: self.build_schedule_tool(),
            peer_node: peer_node_opt,
            im_send: im_send_opt,
        });
        let port = worker.commands.clone();
        let summary = self
            .register_session(
                prev.name.clone(),
                prev.workspace.clone(),
                prev.session_dir.clone(),
                worker,
                prev.hidden_from_catalog,
                Some(prev.last_active_ms.load(Ordering::Relaxed)),
            )
            .await?;
        if let Some(bind) = bind_peer_sid {
            bind(summary.session_id.clone());
        }
        let last_active_ref = self
            .sessions
            .read()
            .await
            .get(&summary.session_id)
            .map(|m| m.last_active_ms.clone())
            .unwrap_or_else(|| prev.last_active_ms.clone());
        Ok((port, last_active_ref))
    }

    /// 带服务端可信入口来源的命令投递：仅在驱动对话回合的写命令时更新动态入口尾注（零 KV Cache 击穿，只读查询绝不误切入口）。
    fn entrypoint_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.switch_locks.lock_for(session_id)
    }

    /// 会话驱逐/删除/关闭后清理其入口切换锁登记（在用锁不摘，见 `SwitchLocks::remove_for_session`）。
    pub(crate) fn remove_switch_lock_for_session(&self, session_id: &str) {
        self.switch_locks.remove_for_session(session_id);
    }

    async fn prepare_title(&self, sid: &str, title: &mut String) -> Result<bool, String> {
        if title.trim().is_empty() { return Err("会话名称不能为空".into()); }
        let Some((workspace, dir)) = self.indexed_session_dir(sid).await else { return Ok(false) };
        let canon = std::fs::canonicalize(&dir).map_err(|e| e.to_string())?;
        let lock = self.open_dir_lock_for(&canon);
        let guard = lock.lock().await;
        let mut titles = self.saved_meta_cache.read().await.iter().filter(|(d, (_, _, _, id))|
            id.as_deref() != Some(sid) && d.starts_with(&workspace)).map(|(_, v)| v.2.clone()).collect::<Vec<_>>();
        {
            let sessions = self.sessions.read().await;
            titles.extend(sessions.values().filter(|m| m.session_id != sid && same_workspace(&m.workspace, &workspace)).map(|m| m.summary().title));
        }
        *title = ziagent_harness::live::deduplicate_session_title(title, &titles);
        let cold = self.attach_live_by_dir(&canon).await.is_none();
        let result = if cold {
            let (path, text) = (dir.clone(), title.clone());
            tokio::task::spawn_blocking(move || ziagent_harness::live::save_cold_title(&path, &text, ""))
                .await.map_err(|e| e.to_string()).and_then(|r| r)
        } else { Ok(()) };
        if cold && result.is_ok() {
            self.saved_meta_cache.write().await.remove(&dir);
            if let Some(db) = &self.session_index_db && let Some(mut row) = db.get(sid) {
                row.title = title.clone();
                db.upsert(&row);
            }
            self.notify_catalog_changed(sid.to_owned());
        }
        drop(guard); drop(lock);
        self.release_open_dir_lock(&canon);
        result.map(|_| cold)
    }

    pub async fn dispatch_from(
        &self,
        session_id: &str,
        origin: Option<EntrypointProfile>,
        mut request: CommandRequest,
    ) -> Result<Result<Reply, Failure>, String> {
        if let Command::RenameSession { title } = &mut request.command && self.prepare_title(session_id, title).await? {
            return Ok(Ok(Reply::Data(serde_json::json!({"session_title":title}))));
        }
        let is_cancel = matches!(request.command, Command::Cancel);
        let is_cancel_run = matches!(request.command, Command::CancelRun { .. });
        let is_shutdown = matches!(request.command, Command::Shutdown);
        let is_probe = matches!(&request.command, Command::ProbeModels)
            || matches!(&request.command, Command::Slash { input, .. } if input.trim().eq_ignore_ascii_case("/model probe"));
        let notify_catalog = matches!(
            request.command,
            Command::RenameSession { .. } | Command::Submit { .. }
        );
        let is_user_turn_request = matches!(
            request.command,
            Command::Submit { .. } | Command::Slash { .. } | Command::Rewind { .. }
        );
        let found = {
            let guard = self.sessions.read().await;
            guard.get(session_id).map(|m| {
                (
                    m.worker.commands.clone(),
                    m.last_active_ms.clone(),
                    m.worker.views.borrow().closed,
                )
            })
        };
        let (mut port, mut last_active_ref, worker_closed) = match found {
            Some(triple) => triple,
            None => {
                self.wake_hibernated_session(session_id).await?;
                let guard = self.sessions.read().await;
                guard
                    .get(session_id)
                    .map(|m| {
                        (
                            m.worker.commands.clone(),
                            m.last_active_ms.clone(),
                            m.worker.views.borrow().closed,
                        )
                    })
                    .ok_or_else(|| format!("未找到活动会话：{session_id}"))?
            }
        };
        if worker_closed {
            if is_cancel_run {
                return Ok(Ok(Reply::Data(serde_json::json!({
                    "cancelled": false,
                    "stale_run": true,
                    "current_run_id": null,
                    "worker_closed": true
                }))));
            }
            if is_cancel {
                return Ok(Ok(Reply::Data(serde_json::json!({
                    "cancelled": true,
                    "worker_closed": true
                }))));
            }
            if is_shutdown {
                let removed = {
                    let mut guard = self.sessions.write().await;
                    guard.remove(session_id)
                };
                if let Some(m) = removed {
                    self.saved_meta_cache.write().await.remove(&m.session_dir);
                }
                self.remove_switch_lock_for_session(session_id);
                self.notify_catalog_changed(session_id.to_owned());
                return Ok(Ok(Reply::Data(serde_json::json!({ "shutdown": true }))));
            }
            (port, last_active_ref) = self.recover_closed_session(session_id).await?;
        }
        // 来源策略与回执策略分离：仅产生用户输入的命令（Steer 提交/非只读斜杠/答题）经入口锁在受理点
        // 切换入口；查询/回放/取消/只读斜杠/显式配置不再隐式切换。Queue 提交的来源随排队输入保存，
        // 由 Worker 在实际消费（自动出队/提升）时生效，提交瞬间不切换、不写动态尾注。
        let switches_entrypoint = request.command.updates_origin();
        let origin_for_call = origin.clone();
        let switch_lock: Option<Arc<tokio::sync::Mutex<()>>> =
            (switches_entrypoint && origin.is_some()).then(|| self.entrypoint_lock(session_id));
        let mut switch_guard = None;
        if let Some(lock) = &switch_lock {
            switch_guard = Some(lock.lock().await);
            if let Some(mut origin_profile) = origin {
                match self.subscribe(session_id).await {
                    Ok(rx) => {
                        let current = rx.borrow().session.entrypoint.clone();
                        if origin_profile.platform == ClientPlatform::Unknown {
                            origin_profile.platform = current.platform;
                        }
                        if origin_profile.form_factor == FormFactor::Unknown {
                            origin_profile.form_factor = current.form_factor;
                        }
                        if current.kind == EntrypointKind::MobileMuse
                            && origin_profile.kind == EntrypointKind::MobileChat
                        {
                            origin_profile.kind = current.kind;
                        }
                        if current != origin_profile {
                            match port
                                .call(CommandRequest {
                                    request_id: None,
                                    command: Command::SetEntrypoint {
                                        profile: origin_profile,
                                    },
                                })
                                .await
                            {
                                Ok(Ok(_)) => {}
                                Ok(Err(f)) => {
                                    return Err(format!("入口切换被拒绝: {}", f.message))
                                }
                                Err(e) => return Err(e),
                            }
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        if is_user_turn_request {
            let _ = last_active_ref.fetch_max(now_epoch_ms(), Ordering::Relaxed);
        }
        let res = port.call_with_origin(request, origin_for_call).await;
        drop(switch_guard);
        if let Err(ref err) = res {
            if is_cancel {
                return Ok(Ok(Reply::Data(serde_json::json!({
                    "cancelled": true,
                    "worker_closed": true,
                    "detail": err
                }))));
            }
            if is_shutdown {
                let removed = {
                    let mut guard = self.sessions.write().await;
                    guard.remove(session_id)
                };
                if let Some(m) = removed {
                    self.saved_meta_cache.write().await.remove(&m.session_dir);
                }
                self.remove_switch_lock_for_session(session_id);
                self.notify_catalog_changed(session_id.to_owned());
                return Ok(Ok(Reply::Data(serde_json::json!({ "shutdown": true }))));
            }
        }
        if is_shutdown {
            let removed = {
                let mut guard = self.sessions.write().await;
                guard.remove(session_id)
            };
            if let Some(m) = removed {
                self.saved_meta_cache.write().await.remove(&m.session_dir);
            }
            self.remove_switch_lock_for_session(session_id);
            self.notify_catalog_changed(session_id.to_owned());
        } else if is_probe
            && let Ok(Ok(Reply::Data(ref data))) = res
            && let Some(arr) = data["model_ids"].as_array()
        {
            let ids: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            self.record_probed_models(Some(session_id), &ids).await;
        } else if notify_catalog && matches!(res, Ok(Ok(_))) {
            if let Some(m) = self.sessions.read().await.get(session_id) {
                self.saved_meta_cache.write().await.remove(&m.session_dir);
            }
            self.notify_catalog_changed(session_id.to_owned());
        }
        res
    }

    /// 懒创建并打开全局唯一永续「个人智能」伴侣会话（`~/.ziagent/personal/companion`），锁定 300K 无感压缩与 6 专属管家工具。
    pub async fn open_personal_companion(
        self: &Arc<Self>,
        client_override: Option<ClientProfile>,
    ) -> Result<SessionSummary, String> {
        let space = self.personal().clone();
        let personal_ws = space.root().to_path_buf();
        let companion_dir = personal_ws.join("companion");
        std::fs::create_dir_all(&companion_dir)
            .map_err(|e| format!("无法初始化个人智能空间：{e}"))?;
        let workspace = std::fs::canonicalize(&personal_ws).unwrap_or(personal_ws);
        let canonical_dir = std::fs::canonicalize(&companion_dir).unwrap_or(companion_dir.clone());

        // 个人伴侣会话同走按目录打开锁，多窗口并发打开只建一个 Worker。
        let open_lock = self.open_dir_lock_for(&canonical_dir);
        let _open_guard = open_lock.lock().await;
        {
            let guard = self.sessions.read().await;
            for managed in guard.values() {
                let m_canon = std::fs::canonicalize(&managed.session_dir)
                    .unwrap_or_else(|_| managed.session_dir.clone());
                if m_canon == canonical_dir {
                    let view = managed.worker.views.borrow().clone();
                    let out = summary_from_view(
                        &managed.name,
                        &managed.workspace,
                        &view,
                        Some(&managed.session_id),
                    );
                    drop(_open_guard); drop(open_lock);
                    self.release_open_dir_lock(&canonical_dir);
                    return Ok(out);
                }
            }
        }

        let bridge = crate::personal_space::PersonalCompanionBridgeImpl::new(
            Arc::downgrade(self),
            space,
        );
        let mut client = client_override.unwrap_or_default();
        client.kind = ClientKind::MobileMuse;
        client.interactive = true;
        client.supports_images = true;
        client.sidebar_preview = false;
        client.visual_components = false;

        #[cfg(feature = "serve")]
        self.peer_mesh.bind_manager(Arc::downgrade(self));
        let (bind_peer_sid, peer_node_opt) = self.build_peer_node();
        let im_send_opt = self.build_im_send();

        let worker = Worker::start_with(SessionLaunch {
            config: self.current_default_config(),
            catalog_views: self.current_catalog_views(),
            workspace: workspace.clone(),
            session_dir: companion_dir.clone(),
            run_budget: None,
            client,
            persona_prompt: None,
            model_override: None,
            effort_override: None,
            session_title: Some("个人智能".to_owned()),
            group_collab: None,
            bot_group: None,
            bot_profile: None,
            personal_companion: Some(bridge.clone()),
            schedule_tool: None,
            peer_node: peer_node_opt,
            im_send: im_send_opt,
        });
        let ready_view = worker.ready().await?;
        let session_id = ready_view.session.session_id.clone();
        bridge.set_companion_session_id(session_id.clone());
        if let Some(bind) = bind_peer_sid {
            bind(session_id.clone());
        }
        let summary = summary_from_view("personal_companion", &workspace, &ready_view, Some(&session_id));
        {
            let mut guard = self.sessions.write().await;
            guard.insert(
                session_id.clone(),
                ManagedSession {
                    session_id,
                    name: "personal_companion".to_owned(),
                    workspace,
                    session_dir: companion_dir,
                    hidden_from_catalog: true,
                    last_active_ms: Arc::new(AtomicU64::new(ready_view.session.last_request_ms)),
                    worker,
                    catalog_watcher: None,
                },
            );
        }
        drop(_open_guard); drop(open_lock);
        self.release_open_dir_lock(&canonical_dir);
        Ok(summary)
    }

    /// 兼容旧名入口，直接转发至唯一永续个人智能伴侣会话。
    pub async fn open_personal_muse(
        self: &Arc<Self>,
        _resume: Option<String>,
    ) -> Result<SessionSummary, String> {
        self.open_personal_companion(None).await
    }

    pub fn list_bots(&self, scope: Option<&str>) -> Result<Vec<BotSummary>, String> {
        let mut bots = ziagent_harness::agents::list_bots_on_disk(&self.default_workspace(), scope)?;
        for b in &mut bots {
            self.overlay_bot_live(b);
        }
        Ok(bots)
    }

    pub fn get_bot(
        &self,
        scope: &str,
        name: &str,
    ) -> Result<Option<(BotSummary, Vec<Value>)>, String> {
        let mut res = ziagent_harness::agents::get_bot_on_disk(&self.default_workspace(), scope, name)?;
        if let Some((ref mut b, _)) = res {
            self.overlay_bot_live(b);
        }
        Ok(res)
    }

    pub fn upsert_bot(&self, req: BotUpsertRequest) -> Result<BotSummary, String> {
        let saved = ziagent_harness::agents::upsert_bot_on_disk(&self.default_workspace(), req)?;
        let _ = self.bot_events_tx.send(serde_json::json!({
            "kind": "bot_upserted",
            "bot": &saved,
        }));
        Ok(saved)
    }

    pub fn delete_bot(&self, scope: &str, name: &str) -> Result<bool, String> {
        let deleted = ziagent_harness::agents::delete_bot_on_disk(&self.default_workspace(), scope, name)?;
        if deleted {
            let _ = self.bot_events_tx.send(serde_json::json!({
                "kind": "bot_deleted",
                "scope": scope,
                "name": name,
            }));
        }
        Ok(deleted)
    }
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;

#[cfg(test)]
mod registry_cleanup_tests {
    use super::*;

    #[test]
    fn switch_lock_remove_for_session_skips_in_use_lock() {
        let locks = SwitchLocks::new();
        let in_use = locks.lock_for("s-in-use");
        // 外部仍持有强引用：在用锁不摘。
        assert!(!locks.remove_for_session("s-in-use"));
        assert!(locks.contains_for_test("s-in-use"));
        drop(in_use);
        // 无外部引用后可摘除。
        assert!(locks.remove_for_session("s-in-use"));
        assert!(!locks.contains_for_test("s-in-use"));
        // 不存在的会话：无操作返回 false。
        assert!(!locks.remove_for_session("s-missing"));
    }

    #[test]
    fn hibernated_dirs_cap_evicts_oldest_in_insert_order() {
        let mut dirs = HibernatedDirs::new();
        for i in 0..(HIBERNATED_DIRS_MAX_ENTRIES + 2) {
            dirs.insert(
                format!("sid-{i}"),
                (PathBuf::from(format!("/ws-{i}")), PathBuf::from(format!("/ws-{i}/s"))),
            );
        }
        assert_eq!(dirs.len(), HIBERNATED_DIRS_MAX_ENTRIES);
        // 最旧两条被淘汰。
        assert!(dirs.remove("sid-0").is_none());
        assert!(dirs.remove("sid-1").is_none());
        // 最新条目保留且 remove 正常摘除。
        assert!(dirs.remove("sid-4097").is_some());
    }

    #[test]
    fn hibernated_dirs_reinsert_refreshes_position() {
        let mut dirs = HibernatedDirs::new();
        dirs.insert("a".into(), (PathBuf::from("/a"), PathBuf::from("/a/s")));
        dirs.insert("b".into(), (PathBuf::from("/b"), PathBuf::from("/b/s")));
        // 重复登记 a：移到队尾。
        dirs.insert("a".into(), (PathBuf::from("/a2"), PathBuf::from("/a2/s")));
        for i in 0..(HIBERNATED_DIRS_MAX_ENTRIES - 1) {
            dirs.insert(format!("f-{i}"), (PathBuf::from("/f"), PathBuf::from("/f/s")));
        }
        // 去重后总登记 4097 条，淘汰最旧 1 条：队头为 b（a 已刷新），故 b 被淘汰、a 保留。
        assert_eq!(dirs.len(), HIBERNATED_DIRS_MAX_ENTRIES);
        assert!(dirs.remove("b").is_none());
        assert!(dirs.remove("a").is_some());
    }

    #[test]
    fn hibernated_cold_load_finds_session_on_disk() {
        let root = std::env::temp_dir().join(format!(
            "ziagent-hib-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let ws = root.join("ws");
        let dir = ws.join(".ziagent").join("sessions").join("cold-one");
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).expect("create fixture logs");
        std::fs::write(
            logs.join("session.jsonl"),
            "{\"key\":\"ziagent.session_identity\",\"value\":{\"id\":\"sid-cold-1\"}}\n",
        )
        .expect("write fixture session log");
        let found = find_hibernated_on_disk_in(&[ws.clone()], "sid-cold-1");
        assert_eq!(found, Some((ws.clone(), dir.clone())));
        assert_eq!(find_hibernated_on_disk_in(&[ws.clone()], "sid-missing"), None);
        // 目录名即会话 id 时应零扫描命中（无日志条目也要能定位）。
        let dir2 = ws.join(".ziagent").join("sessions").join("sid-nameonly-1");
        std::fs::create_dir_all(dir2.join("logs")).expect("create name-only fixture logs");
        std::fs::write(dir2.join("logs").join("session.jsonl"), "")
            .expect("write name-only fixture log");
        assert_eq!(
            find_hibernated_on_disk_in(&[ws.clone()], "sid-nameonly-1"),
            Some((ws.clone(), dir2.clone()))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod catalog_pagination_tests {
    use super::*;

    fn summary(session_id: &str) -> SessionSummary {
        SessionSummary {
            session_id: session_id.to_owned(),
            name: session_id.to_owned(),
            title: session_id.to_owned(),
            workspace: "/ws".to_owned(),
            model: "m".to_owned(),
            effort: None,
            busy: false,
            todo_done: 0,
            todo_total: 0,
            active_agents: 0,
            error: None,
        }
    }

    fn saved(name: &str, session_id: Option<&str>, is_open: bool) -> SavedSessionEntry {
        SavedSessionEntry {
            name: name.to_owned(),
            title: String::new(),
            updated_ms: 0,
            is_open,
            session_id: session_id.map(str::to_owned),
            workspace: "/ws".to_owned(),
            session_dir: format!("/ws/.ziagent/sessions/{name}"),
            source: String::new(),
            summary: String::new(),
        }
    }

    /// 展平键序：s1, s2, old-1(session_id), old-2(name 兜底)。
    fn fixture() -> SessionCatalog {
        SessionCatalog {
            workspace: "/ws".to_owned(),
            open: vec![summary("s1"), summary("s2")],
            saved: vec![
                saved("s1", Some("s1"), true),
                saved("s2", Some("s2"), true),
                saved("dir-old-1", Some("old-1"), false),
                saved("old-2", None, false),
            ],
        }
    }

    #[test]
    fn no_pagination_params_returns_full_catalog() {
        let (page, next) = paginate_session_catalog(&fixture(), None, None);
        assert_eq!(page.open.len(), 2);
        assert_eq!(page.saved.len(), 4);
        assert_eq!(next, None);
    }

    #[test]
    fn pages_slice_in_existing_order_and_next_cursor_points_at_last_item() {
        let cat = fixture();
        let (page, next) = paginate_session_catalog(&cat, Some("s1"), Some(1));
        assert_eq!(page.open.len(), 1);
        assert_eq!(page.open[0].session_id, "s2");
        // is_open 重复条目跟随入页：仅 s2 的重复条目保留，s1 的被裁掉。
        assert_eq!(page.saved.len(), 1);
        assert_eq!(page.saved[0].name, "s2");
        assert_eq!(next.as_deref(), Some("s2"));

        let (page, next) = paginate_session_catalog(&cat, Some("s2"), Some(1));
        assert!(page.open.is_empty());
        assert_eq!(page.saved.len(), 1);
        assert_eq!(page.saved[0].name, "dir-old-1");
        assert_eq!(next.as_deref(), Some("old-1"));
    }

    #[test]
    fn exact_end_and_past_end_return_null_next_cursor() {
        let cat = fixture();
        // 最后一页恰好取满：到底，next_cursor 为 None（线上 null）。
        let (page, next) = paginate_session_catalog(&cat, Some("old-1"), Some(1));
        assert_eq!(page.saved.len(), 1);
        assert_eq!(page.saved[0].name, "old-2");
        assert_eq!(next, None);
        // 游标即末项（name 兜底键）：空页且到底。
        let (page, next) = paginate_session_catalog(&cat, Some("old-2"), Some(10));
        assert!(page.open.is_empty() && page.saved.is_empty());
        assert_eq!(next, None);
    }

    #[test]
    fn unknown_cursor_restarts_first_page_and_zero_limit_echoes_cursor() {
        let cat = fixture();
        let (page, next) = paginate_session_catalog(&cat, Some("gone"), Some(1));
        assert_eq!(page.open[0].session_id, "s1");
        assert_eq!(next.as_deref(), Some("s1"));

        let (page, next) = paginate_session_catalog(&cat, Some("s1"), Some(0));
        assert!(page.open.is_empty() && page.saved.is_empty());
        assert_eq!(next.as_deref(), Some("s1"));
    }
}
