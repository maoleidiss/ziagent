//! 后台定时任务调度中心（闲置 0 轮询、本地时区 Cron/周期/一次性调度、错过超时自动补跑与时间轴投影）。
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, RwLock, broadcast};
use ziagent_harness::usage::{local_parts_from_ms, now_ms};

use crate::daemon::SessionManager;
use crate::group_store::write_atomic_file;
use crate::protocol::RunBudget;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleTrigger {
    Daily {
        hour: u8,
        minute: u8,
    },
    Weekly {
        /// 0 = 周一 .. 6 = 周日
        weekdays: Vec<u8>,
        hour: u8,
        minute: u8,
    },
    Interval {
        every_minutes: u64,
    },
    Cron {
        expr: String,
    },
    Once {
        at_ms: u64,
    },
}

impl Default for ScheduleTrigger {
    fn default() -> Self {
        Self::Daily { hour: 9, minute: 0 }
    }
}

impl ScheduleTrigger {
    pub fn summary_zh(&self) -> String {
        match self {
            Self::Daily { hour, minute } => format!("每天 {:02}:{:02}", hour, minute),
            Self::Weekly {
                weekdays,
                hour,
                minute,
            } => {
                const NAMES: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
                let mut sorted: Vec<u8> = weekdays.iter().copied().filter(|d| *d < 7).collect();
                sorted.sort_unstable();
                sorted.dedup();
                let days = if sorted.is_empty() {
                    "一".to_owned()
                } else {
                    sorted
                        .iter()
                        .map(|&d| format!("周{}", NAMES[d as usize]))
                        .collect::<Vec<_>>()
                        .join("·")
                };
                format!("每{days} {:02}:{:02}", hour, minute)
            }
            Self::Interval { every_minutes } => {
                if *every_minutes >= 60 && every_minutes % 60 == 0 {
                    format!("每 {} 小时", every_minutes / 60)
                } else {
                    format!("每 {} 分钟", (*every_minutes).max(1))
                }
            }
            Self::Cron { expr } => format!("Cron · {}", expr.trim()),
            Self::Once { at_ms } => {
                let p = local_parts_from_ms(*at_ms);
                let today = local_parts_from_ms(now_ms());
                if p.year == today.year && p.month == today.month && p.day == today.day {
                    format!("一次性 今天 {:02}:{:02}", p.hour, p.minute)
                } else {
                    format!(
                        "一次性 {:02}/{:02} {:02}:{:02}",
                        p.month, p.day, p.hour, p.minute
                    )
                }
            }
        }
    }

    pub fn is_once(&self) -> bool {
        matches!(self, Self::Once { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleTarget {
    IsolatedSession,
    PersistentBot {
        scope: String,
        name: String,
        #[serde(default)]
        new_topic: bool,
    },
    GroupChat {
        group_id: String,
    },
}

impl Default for ScheduleTarget {
    fn default() -> Self {
        Self::IsolatedSession
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MisfirePolicy {
    /// 启动或恢复时若检测到最近一个应执行槽位已超时且无“执行完成”标记，则标记并自动补跑一次。
    #[default]
    CatchUpOnce,
    /// 错过即跳过，等待下一个未来触发点。
    Skip,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduledJob {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_color")]
    pub color: String,
    pub trigger: ScheduleTrigger,
    #[serde(default)]
    pub target: ScheduleTarget,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_budget: Option<RunBudget>,
    /// Light tier: low effort + tight default budget for isolated sessions.
    #[serde(default, skip_serializing_if = "is_false")]
    pub light: bool,
    #[serde(default)]
    pub misfire_policy: MisfirePolicy,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub baseline_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue_missed_slot_ms: Option<u64>,
    #[serde(default)]
    pub running: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_true() -> bool {
    true
}
fn default_color() -> String {
    "blue".to_owned()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ScheduleUpsertRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub color: Option<String>,
    pub trigger: ScheduleTrigger,
    #[serde(default)]
    pub target: ScheduleTarget,
    pub prompt: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub run_budget: Option<RunBudget>,
    #[serde(default)]
    pub light: Option<bool>,
    #[serde(default)]
    pub misfire_policy: Option<MisfirePolicy>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRunStatus {
    Running,
    Succeeded,
    Failed,
    Interrupted,
    Cancelled,
    Skipped,
}

impl ScheduleRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduledRunRecord {
    pub run_id: String,
    pub job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_for_ms: Option<u64>,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub status: ScheduleRunStatus,
    #[serde(default)]
    pub catch_up: bool,
    /// v16: 手动(run_now)运行时它满足的下一个槽位；槽位到期时若已有此标记的成功运行则不重复触发。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub satisfied_slot_ms: Option<u64>,
    /// v16: scheduled|manual|catch_up；旧记录为空时 get_runs 现场派生。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_calls: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelineSlot {
    pub timestamp_ms: u64,
    pub state: String, // planned | completed | running | missed | failed | interrupted
    pub is_once: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<ScheduledRunRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleTimelineRow {
    pub job: ScheduledJob,
    pub trigger_label: String,
    pub slots: Vec<TimelineSlot>,
    pub extra_runs: Vec<ScheduledRunRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleTimelineResponse {
    pub range_start_ms: u64,
    pub range_end_ms: u64,
    pub now_ms: u64,
    pub total_count: usize,
    pub enabled_count: usize,
    pub paused_count: usize,
    pub projects: Vec<String>,
    pub rows: Vec<ScheduleTimelineRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SchedulePushEvent {
    SchedulesChanged {
        total: usize,
        enabled: usize,
    },
    JobRunUpdated {
        job_id: String,
        run: Box<ScheduledRunRecord>,
    },
}


mod cron;
pub(crate) mod host;
mod runner;

pub use cron::{latest_due_slot, next_slot_after, slots_in_range, validate_trigger};
use runner::{run_scheduler_loop, spawn_job_execution};


#[derive(Default, Serialize, Deserialize)]
pub(crate) struct JobsFile {
    pub(crate) version: u32,
    pub(crate) jobs: Vec<ScheduledJob>,
}

pub(crate) struct SchedulerState {
    root: PathBuf,
    pub(crate) jobs: Vec<ScheduledJob>,
    pub(crate) runs_by_job: HashMap<String, Vec<ScheduledRunRecord>>,
    /// 记录本进程周期内已尝试过补跑的 (job_id, slot_ms)，防止 API 异常时死循环轰炸
    attempted_catchup: HashSet<(String, u64)>,
}

impl SchedulerState {
    fn jobs_path(&self) -> PathBuf {
        self.root.join("jobs.json")
    }

    fn runs_path(&self, job_id: &str) -> PathBuf {
        self.root.join("runs").join(format!("{job_id}.jsonl"))
    }

    pub(crate) fn save_jobs(&self) -> Result<(), String> {
        let file = JobsFile {
            version: 1,
            jobs: self.jobs.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        write_atomic_file(&self.jobs_path(), &bytes)
    }

    pub(crate) fn append_run(&mut self, record: &ScheduledRunRecord) -> Result<(), String> {
        let path = self.runs_path(&record.job_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let line = serde_json::to_string(record).map_err(|e| e.to_string())?;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("写入运行日志失败：{e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("追加运行日志失败：{e}"))?;
        f.flush().ok();

        let vec = self.runs_by_job.entry(record.job_id.clone()).or_default();
        if let Some(existing) = vec.iter_mut().find(|r| r.run_id == record.run_id) {
            *existing = record.clone();
        } else {
            vec.push(record.clone());
            if vec.len() > 256 {
                let drain = vec.len() - 256;
                vec.drain(0..drain);
            }
        }
        Ok(())
    }

    pub(crate) fn load_from_disk(root: PathBuf, now: u64) -> Self {
        let mut jobs: Vec<ScheduledJob> = fs::read(root.join("jobs.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<JobsFile>(&b).ok())
            .map(|f| f.jobs)
            .unwrap_or_default();

        let mut runs_by_job: HashMap<String, Vec<ScheduledRunRecord>> = HashMap::new();
        let runs_dir = root.join("runs");
        if let Ok(entries) = fs::read_dir(&runs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Ok(file) = File::open(&p) else {
                    continue;
                };
                let mut by_id: HashMap<String, usize> = HashMap::new();
                let mut list: Vec<ScheduledRunRecord> = Vec::new();
                for line in BufReader::new(file).lines().map_while(Result::ok) {
                    if let Ok(rec) = serde_json::from_str::<ScheduledRunRecord>(&line) {
                        if let Some(&idx) = by_id.get(&rec.run_id) {
                            list[idx] = rec;
                        } else {
                            by_id.insert(rec.run_id.clone(), list.len());
                            list.push(rec);
                        }
                    }
                }
                if list.len() > 256 {
                    let drain = list.len() - 256;
                    list.drain(0..drain);
                }
                runs_by_job.insert(stem.to_owned(), list);
            }
        }

        let mut state = Self {
            root,
            jobs: Vec::new(),
            runs_by_job,
            attempted_catchup: HashSet::new(),
        };

        // 启动自愈：把上次异常退出未结算的 running 标记为 interrupted，并刷新 next_run / overdue 状态
        let mut repaired = Vec::new();
        for job in &mut jobs {
            job.running = false;
            if let Some(runs) = state.runs_by_job.get_mut(&job.id) {
                for r in runs.iter_mut() {
                    if r.status == ScheduleRunStatus::Running {
                        r.status = ScheduleRunStatus::Interrupted;
                        r.finished_at_ms = Some(now);
                        r.duration_ms = Some(now.saturating_sub(r.started_at_ms));
                        r.error = Some("守护进程中断，任务未完成".into());
                        repaired.push(r.clone());
                        if job.last_status.as_deref() == Some("running") {
                            job.last_status = Some("interrupted".into());
                        }
                    }
                }
            }
            refresh_job_computed_fields(job, &state.runs_by_job, now);
        }
        state.jobs = jobs;
        for rec in repaired {
            let _ = state.append_run(&rec);
        }
        if !state.jobs.is_empty() {
            let _ = state.save_jobs();
        }
        state
    }
}

pub(crate) fn refresh_job_computed_fields(
    job: &mut ScheduledJob,
    runs_by_job: &HashMap<String, Vec<ScheduledRunRecord>>,
    now: u64,
) {
    if !job.enabled {
        job.next_run_at_ms = None;
        job.overdue_missed_slot_ms = None;
        return;
    }
    job.next_run_at_ms = next_slot_after(&job.trigger, job.created_at_ms, now);
    let baseline = job.baseline_ms.max(job.created_at_ms);
    let due = latest_due_slot(&job.trigger, job.created_at_ms, baseline, now);
    job.overdue_missed_slot_ms = due.filter(|&slot| {
        let next_ms = next_slot_after(&job.trigger, job.created_at_ms, slot).unwrap_or(u64::MAX);
        let done = runs_by_job.get(&job.id).is_some_and(|runs| {
            runs.iter().any(|r| {
                r.status == ScheduleRunStatus::Succeeded
                    && (r.scheduled_for_ms == Some(slot)
                        || r.satisfied_slot_ms == Some(slot)
                        || (r.scheduled_for_ms.is_none()
                            && r.started_at_ms >= slot
                            && r.started_at_ms < next_ms))
            })
        });
        !done
    });
}

// ---------- 后台协程调度器 ----------

pub struct ScheduleHub {
    state: Arc<RwLock<SchedulerState>>,
    wake: Arc<Notify>,
    events_tx: broadcast::Sender<SchedulePushEvent>,
    manager: Weak<SessionManager>,
    runner: tokio::task::JoinHandle<()>,
}

impl Drop for ScheduleHub {
    fn drop(&mut self) {
        self.runner.abort();
    }
}

impl ScheduleHub {
    pub fn start(root: PathBuf, manager: &Arc<SessionManager>) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(64);
        Self::start_with_events(root, manager, events_tx)
    }

    pub fn start_with_events(
        root: PathBuf,
        manager: &Arc<SessionManager>,
        events_tx: broadcast::Sender<SchedulePushEvent>,
    ) -> Arc<Self> {
        let now = now_ms();
        let state = Arc::new(RwLock::new(SchedulerState::load_from_disk(root, now)));
        let wake = Arc::new(Notify::new());
        let mgr_weak = Arc::downgrade(manager);

        let state_bg = state.clone();
        let wake_bg = wake.clone();
        let tx_bg = events_tx.clone();
        let mgr_bg = mgr_weak.clone();
        let runner = tokio::spawn(async move {
            run_scheduler_loop(state_bg, wake_bg, tx_bg, mgr_bg).await;
        });

        Arc::new(Self {
            state,
            wake,
            events_tx,
            manager: mgr_weak,
            runner,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SchedulePushEvent> {
        self.events_tx.subscribe()
    }

    pub async fn list_jobs(&self) -> Vec<ScheduledJob> {
        let now = now_ms();
        let mut guard = self.state.write().await;
        let runs_snapshot = guard.runs_by_job.clone();
        for job in &mut guard.jobs {
            refresh_job_computed_fields(job, &runs_snapshot, now);
        }
        guard.jobs.clone()
    }

    pub async fn create_or_update(&self, req: ScheduleUpsertRequest) -> Result<ScheduledJob, String> {
        validate_trigger(&req.trigger)?;
        let name = req.name.trim().to_owned();
        if name.is_empty() {
            return Err("定时任务名称不能为空".into());
        }
        let prompt = req.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err("定时任务执行指令（Prompt）不能为空".into());
        }
        let now = now_ms();
        let mgr = self.manager.upgrade();
        let default_ws = mgr
            .as_ref()
            .map(|m| m.default_workspace())
            .unwrap_or_else(|| PathBuf::from("."));
        let ws_raw = req
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or(default_ws);
        let ws_raw_str = ws_raw.display().to_string();
        let ws_str = ziagent_core::paths::clean_path_str(&ws_raw_str).to_owned();
        let project = req
            .project
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                ws_raw
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("默认项目")
                    .to_owned()
            });

        let mut guard = self.state.write().await;
        let saved = if let Some(ref edit_id) = req.id
            && let Some(idx) = guard.jobs.iter().position(|j| &j.id == edit_id)
        {
            let was_enabled = guard.jobs[idx].enabled;
            let runs_snapshot = guard.runs_by_job.clone();
            let job = &mut guard.jobs[idx];
            job.name = name;
            job.project = project;
            job.workspace = ws_str;
            if let Some(en) = req.enabled {
                job.enabled = en;
                if en && !was_enabled {
                    job.baseline_ms = now;
                }
            }
            if let Some(col) = req.color {
                job.color = col;
            }
            job.trigger = req.trigger;
            job.target = req.target;
            job.prompt = prompt;
            job.model = req.model.filter(|s| !s.trim().is_empty());
            job.effort = req.effort.filter(|s| !s.trim().is_empty());
            job.run_budget = req.run_budget;
            if let Some(light) = req.light {
                job.light = light;
            }
            if let Some(mp) = req.misfire_policy {
                job.misfire_policy = mp;
            }
            job.updated_at_ms = now;
            refresh_job_computed_fields(job, &runs_snapshot, now);
            job.clone()
        } else {
            let color = req.color.unwrap_or_else(|| {
                let palette = ["blue", "emerald", "amber", "orange", "violet"];
                let idx = guard
                    .jobs
                    .iter()
                    .find(|j| j.project == project)
                    .map(|j| j.color.clone());
                idx.unwrap_or_else(|| {
                    let h = project.bytes().fold(0usize, |a, b| a.wrapping_add(b as usize));
                    palette[h % palette.len()].to_owned()
                })
            });
            let mut job = ScheduledJob {
                id: format!("sched_{}", uuid::Uuid::new_v4().simple()),
                name,
                project,
                workspace: ws_str,
                enabled: req.enabled.unwrap_or(true),
                color,
                trigger: req.trigger,
                target: req.target,
                prompt,
                model: req.model.filter(|s| !s.trim().is_empty()),
                effort: req.effort.filter(|s| !s.trim().is_empty()),
                run_budget: req.run_budget,
                light: req.light.unwrap_or(false),
                misfire_policy: req.misfire_policy.unwrap_or_default(),
                created_at_ms: now,
                updated_at_ms: now,
                baseline_ms: now,
                last_run_at_ms: None,
                last_duration_ms: None,
                last_status: None,
                last_session_id: None,
                last_summary: None,
                next_run_at_ms: None,
                overdue_missed_slot_ms: None,
                running: false,
            };
            refresh_job_computed_fields(&mut job, &guard.runs_by_job, now);
            guard.jobs.push(job.clone());
            job
        };

        guard.save_jobs()?;
        let total = guard.jobs.len();
        let enabled = guard.jobs.iter().filter(|j| j.enabled).count();
        drop(guard);
        let _ = self
            .events_tx
            .send(SchedulePushEvent::SchedulesChanged { total, enabled });
        self.wake.notify_one();
        Ok(saved)
    }

    pub async fn toggle_job(&self, job_id: &str, enabled: bool) -> Result<ScheduledJob, String> {
        let now = now_ms();
        let mut guard = self.state.write().await;
        let runs_snapshot = guard.runs_by_job.clone();
        let Some(job) = guard.jobs.iter_mut().find(|j| j.id == job_id) else {
            return Err(format!("未找到定时任务：{job_id}"));
        };
        if enabled && !job.enabled {
            job.baseline_ms = now;
        }
        job.enabled = enabled;
        job.updated_at_ms = now;
        refresh_job_computed_fields(job, &runs_snapshot, now);
        let updated = job.clone();
        guard.save_jobs()?;
        let total = guard.jobs.len();
        let en_cnt = guard.jobs.iter().filter(|j| j.enabled).count();
        drop(guard);
        let _ = self.events_tx.send(SchedulePushEvent::SchedulesChanged {
            total,
            enabled: en_cnt,
        });
        self.wake.notify_one();
        Ok(updated)
    }

    pub async fn delete_job(&self, job_id: &str) -> Result<bool, String> {
        let mut guard = self.state.write().await;
        let before = guard.jobs.len();
        guard.jobs.retain(|j| j.id != job_id);
        let removed = guard.jobs.len() != before;
        if removed {
            guard.runs_by_job.remove(job_id);
            let _ = fs::remove_file(guard.runs_path(job_id));
            guard.save_jobs()?;
            let total = guard.jobs.len();
            let en_cnt = guard.jobs.iter().filter(|j| j.enabled).count();
            drop(guard);
            let _ = self.events_tx.send(SchedulePushEvent::SchedulesChanged {
                total,
                enabled: en_cnt,
            });
            self.wake.notify_one();
        }
        Ok(removed)
    }

    pub async fn get_runs(&self, job_id: &str, limit: usize) -> Vec<ScheduledRunRecord> {
        let guard = self.state.read().await;
        let mut list = guard.runs_by_job.get(job_id).cloned().unwrap_or_default();
        for r in &mut list {
            if r.trigger_kind.is_empty() {
                r.trigger_kind = if r.catch_up {
                    "catch_up".into()
                } else if r.scheduled_for_ms.is_some() {
                    "scheduled".into()
                } else {
                    "manual".into()
                };
            }
        }
        list.reverse();
        list.truncate(limit.max(1));
        list
    }

    pub async fn run_now(&self, job_id: &str) -> Result<ScheduledRunRecord, String> {
        let job = {
            let guard = self.state.read().await;
            let Some(job) = guard.jobs.iter().find(|j| j.id == job_id) else {
                return Err(format!("未找到定时任务：{job_id}"));
            };
            if job.running {
                return Err("该定时任务正在执行中".into());
            }
            job.clone()
        };
        let rec = spawn_job_execution(
            self.state.clone(),
            self.wake.clone(),
            self.events_tx.clone(),
            self.manager.clone(),
            job,
            None,
            false,
        )
        .await?;
        Ok(rec)
    }

    pub async fn timeline(
        &self,
        range_start_ms: u64,
        range_end_ms: u64,
        project_filter: Option<&str>,
        status_filter: Option<&str>,
    ) -> ScheduleTimelineResponse {
        let now = now_ms();
        let mut guard = self.state.write().await;
        let runs_snapshot = guard.runs_by_job.clone();
        let mut projects_set = BTreeSet::new();
        let mut enabled_count = 0usize;
        let mut paused_count = 0usize;

        for job in &mut guard.jobs {
            refresh_job_computed_fields(job, &runs_snapshot, now);
            projects_set.insert(job.project.clone());
            if job.enabled {
                enabled_count += 1;
            } else {
                paused_count += 1;
            }
        }
        let total_count = guard.jobs.len();

        let mut rows = Vec::new();
        for job in &guard.jobs {
            if let Some(pf) = project_filter.filter(|s| !s.trim().is_empty() && *s != "all")
                && job.project != pf
            {
                continue;
            }
            match status_filter {
                Some("enabled") if !job.enabled => continue,
                Some("paused") if job.enabled => continue,
                _ => {}
            }

            let runs = guard.runs_by_job.get(&job.id).cloned().unwrap_or_default();
            let baseline = job.baseline_ms.max(job.created_at_ms);
            let planned = slots_in_range(&job.trigger, job.created_at_ms, range_start_ms, range_end_ms);

            let mut used_run_ids = HashSet::new();
            let mut slots = Vec::with_capacity(planned.len());
            for slot_ts in planned {
                let next_ts =
                    next_slot_after(&job.trigger, job.created_at_ms, slot_ts).unwrap_or(u64::MAX);
                let matched_run = runs
                    .iter()
                    .rev()
                    .find(|r| {
                        r.scheduled_for_ms == Some(slot_ts)
                            || r.satisfied_slot_ms == Some(slot_ts)
                            || (r.scheduled_for_ms.is_none()
                                && r.started_at_ms >= slot_ts
                                && r.started_at_ms < next_ts)
                    })
                    .cloned();

                let slot_state = if let Some(ref r) = matched_run {
                    used_run_ids.insert(r.run_id.clone());
                    match r.status {
                        ScheduleRunStatus::Succeeded => "completed",
                        ScheduleRunStatus::Running => "running",
                        ScheduleRunStatus::Failed => "failed",
                        ScheduleRunStatus::Interrupted => "interrupted",
                        ScheduleRunStatus::Cancelled | ScheduleRunStatus::Skipped => "missed",
                    }
                } else if job.enabled && slot_ts <= now && slot_ts >= baseline {
                    "missed"
                } else {
                    "planned"
                };

                slots.push(TimelineSlot {
                    timestamp_ms: slot_ts,
                    state: slot_state.to_owned(),
                    is_once: job.trigger.is_once(),
                    run: matched_run,
                });
            }

            let extra_runs: Vec<ScheduledRunRecord> = runs
                .into_iter()
                .filter(|r| {
                    !used_run_ids.contains(&r.run_id)
                        && r.started_at_ms >= range_start_ms
                        && r.started_at_ms <= range_end_ms
                })
                .collect();

            rows.push(ScheduleTimelineRow {
                trigger_label: job.trigger.summary_zh(),
                job: job.clone(),
                slots,
                extra_runs,
            });
        }

        ScheduleTimelineResponse {
            range_start_ms,
            range_end_ms,
            now_ms: now,
            total_count,
            enabled_count,
            paused_count,
            projects: projects_set.into_iter().collect(),
            rows,
        }
    }
}
