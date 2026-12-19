//! 沿用 Launcher/Process；仅为持久 PTY、输出账本和 Job 生命周期增加宿主。
use crate::blocking;
use crate::process::{Launcher, Spawn};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(windows)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::OnceLock;
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ziagent_core::{
    completion::ToolAnnotations,
    serve::DispatchContext,
    streaming::{OutputStreamKind, ToolEvent},
    tool::{Scope, Tool, ToolContext, ToolEventEmitter, ToolExecutionError, Touches, UiMetadata, YieldSignal},
};

#[derive(Clone)]
pub struct Terminal {
    pub launcher: Launcher,
    pub hub: TerminalHub,
}

pub type Bash = Terminal;
pub type BashArgs = TerminalArgs;

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalArgs {
    /// Action: exec (default), open, write, read, status, resize, close, or list.
    pub action: Option<String>,
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Shell script (mutually exclusive with program).
    pub command: Option<String>,
    /// Override shell (auto, bash, pwsh, powershell, cmd, or path).
    pub shell: Option<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub env_delta: BTreeMap<String, Option<String>>,
    /// Optional stdin input (on Windows ConPTY/pwsh sessions, terminate commands with `\r` instead of bare `\n` so PSReadLine executes them).
    pub stdin: Option<String>,
    #[schemars(range(min = 1))]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub background: bool,
    /// When true on a background or auto-backgrounded job, wake the idle agent once with exit metadata on completion (eliminates polling).
    #[serde(default)]
    pub wake_on_exit: bool,
    pub id: Option<String>,
    pub cursor: Option<u64>,
    #[schemars(range(max = 300000))]
    pub wait_ms: Option<u64>,
    #[schemars(range(min = 1, max = 1000))]
    pub rows: Option<u16>,
    #[schemars(range(min = 1, max = 1000))]
    pub cols: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ziagent_core::effect::ExecutionRef>,
    pub id: String,
    pub owner: String,
    pub kind: String,
    pub command: String,
    pub cwd: String,
    pub status: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i64>,
    pub created_at: u64,
    pub elapsed_ms: u64,
    pub output_ref: String,
    pub error: Option<String>,
    #[serde(default)]
    pub tail: String,
    #[serde(default)]
    pub persistence_error: Option<String>,
}

const DEFAULT_PTY_IDLE_SECS: u64 = 300;
#[cfg(windows)]
const MAX_GLOBAL_WARM_SHELLS: usize = 3;
#[cfg(windows)]
const WARM_SHELL_IDLE_TTL: Duration = Duration::from_secs(12);

static NEXT_HUB_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_HUBS: AtomicUsize = AtomicUsize::new(0);
pub(super) static ACTIVE_BASH_JOBS: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
pub(super) fn global_warm_shells() -> &'static Mutex<VecDeque<WarmShell>> {
    static POOL: OnceLock<Mutex<VecDeque<WarmShell>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

type WakeSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

struct Job {
    view: Mutex<JobView>,
    stop: AtomicBool,
    changed: Condvar,
    writer: Mutex<Option<Box<dyn std::io::Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    log: Mutex<Option<std::io::BufWriter<std::fs::File>>>,
    summary: Mutex<Option<(String, Option<ziagent_core::tool::OutputCut>)>>,
    screen: Mutex<Option<vt100::Parser<PtyCallbacks>>>,
    ready: AtomicBool,
    utf8_pending: Mutex<BTreeMap<String, Vec<u8>>>,
    finished: AtomicBool,
    wake_on_exit: AtomicBool,
    wake_emitted: AtomicBool,
    started_at: Instant,
    last_activity_ms: AtomicU64,
    last_flush_ms: AtomicU64,
    last_wake_ms: AtomicU64,
    out_offset: AtomicU64,
    emitter: Mutex<Option<ToolEventEmitter>>,
    wake: WakeSlot,
}

impl Job {
    fn touch(&self) {
        self.last_activity_ms.store(now_epoch_ms(), Ordering::Relaxed);
    }

    fn notify_wake(&self, force: bool) {
        let now = now_epoch_ms();
        if !force {
            let prev = self.last_wake_ms.load(Ordering::Relaxed);
            if now.saturating_sub(prev) < 50 {
                return;
            }
            if self
                .last_wake_ms
                .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                return;
            }
        } else {
            self.last_wake_ms.store(now, Ordering::Relaxed);
        }
        let cb = self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    fn flush_log(&self) -> std::io::Result<()> {
        if let Ok(mut guard) = self.log.lock()
            && let Some(writer) = guard.as_mut()
        {
            writer.flush()?;
        }
        Ok(())
    }

    fn idle_for(&self, limit: Duration) -> bool {
        let last = self.last_activity_ms.load(Ordering::Relaxed);
        now_epoch_ms().saturating_sub(last) >= limit.as_millis() as u64
    }
    // view 只用于状态投影和收尾。poison 后停止任务并显式失败，不能继续按正常状态执行。
    fn view(&self) -> MutexGuard<'_, JobView> {
        match self.view.lock() {
            Ok(view) => view,
            Err(poison) => {
                let mut view = poison.into_inner();
                view.status = "failed".into();
                add_error(&mut view.error, "Job state lock poisoned; stop requested".into());
                self.stop.store(true, Ordering::SeqCst);
                self.view.clear_poison();
                self.changed.notify_all();
                view
            }
        }
    }
    fn lock<'a, T>(
        &self,
        mutex: &'a Mutex<T>,
        name: &str,
    ) -> Result<MutexGuard<'a, T>, ToolExecutionError> {
        mutex.lock().map_err(|_| {
            let message = format!("Job {name} lock poisoned; stop requested");
            self.problem(message.clone());
            err(message)
        })
    }
    fn problem(&self, error: String) {
        self.stop.store(true, Ordering::SeqCst);
        add_error(&mut self.view().error, error);
        self.changed.notify_all();
    }
    fn close<T>(&self, mutex: &Mutex<Option<T>>, name: &str) {
        match mutex.lock() {
            Ok(mut value) => {
                *value = None;
            }
            Err(poison) => {
                // Destroy poisoned handle immediately; never read/write again.
                *poison.into_inner() = None;
                self.problem(format!("Job {name} lock poisoned; handle closed"));
            }
        }
    }
}
fn add_error(error: &mut Option<String>, next: String) {
    match error {
        Some(previous) if !previous.contains(&next) => {
            previous.push_str("; ");
            previous.push_str(&next);
        }
        None => *error = Some(next),
        _ => {}
    }
}
fn wait_changed<'a>(
    job: &'a Job,
    view: MutexGuard<'a, JobView>,
    wait: Duration,
) -> MutexGuard<'a, JobView> {
    match job.changed.wait_timeout(view, wait) {
        Ok((view, _)) => view,
        Err(poison) => {
            drop(poison.into_inner());
            job.view()
        }
    }
}
struct PtyCallbacks(std::sync::Weak<Job>);
impl vt100::Callbacks for PtyCallbacks {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let request = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let response = if c == 'n' && request == 6 {
            let (row, col) = screen.cursor_position();
            format!(
                "\x1b[{}{};{}R",
                if i1 == Some(b'?') { "?" } else { "" },
                row + 1,
                col + 1
            )
        } else if c == 'n' && request == 5 {
            "\x1b[0n".into()
        } else {
            return;
        };
        if let Some(job) = self.0.upgrade() {
            match job.lock(&job.writer, "PTY reply") {
                Ok(mut writer) => {
                    if let Some(writer) = writer.as_mut() {
                        match writer
                            .write_all(response.as_bytes())
                            .and_then(|_| writer.flush())
                        {
                            Ok(()) => {
                                job.ready.store(true, Ordering::SeqCst);
                                job.changed.notify_all();
                            }
                            Err(error) => job.problem(format!("PTY reply write failed: {error}")),
                        }
                    }
                }
                Err(error) => job.problem(error.to_string()),
            }
        }
    }
}
struct Hub {
    #[cfg_attr(not(windows), allow(dead_code))]
    id: u64,
    root: PathBuf,
    jobs: Mutex<HashMap<String, Arc<Job>>>,
    archived: Vec<JobView>,
    wake: WakeSlot,
    shutting_down: AtomicBool,
}
#[cfg(windows)]
pub(super) struct WarmShell {
    pub(super) owner_hub_id: u64,
    pub(super) kind: crate::shell::ShellKind,
    pub(super) program: String,
    pub(super) unset_env: Vec<std::ffi::OsString>,
    pub(super) stdin: std::process::ChildStdin,
    pub(super) process: crate::process::Process,
    pub(super) last_used: Instant,
}
impl Drop for Hub {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let _prev_active = ACTIVE_HUBS.fetch_sub(1, Ordering::SeqCst);
        #[cfg(windows)]
        {
            let mut g = global_warm_shells()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if _prev_active <= 1 {
                g.clear();
            } else {
                let id = self.id;
                g.retain(|w| w.owner_hub_id != id);
            }
        }
        // map 只保存不可变 Arc 身份；即使某次插入 panic，仍可遍历已存在项进行停止。
        for job in self
            .jobs
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
        {
            job.stop.store(true, Ordering::SeqCst);
        }
    }
}
#[derive(Clone)]
pub struct TerminalHub(Arc<Hub>);
fn err(error: impl std::fmt::Display) -> ToolExecutionError {
    ToolExecutionError::other(error.to_string())
}

impl TerminalHub {
    fn jobs(&self) -> MutexGuard<'_, HashMap<String, Arc<Job>>> {
        self.0.jobs.lock().unwrap_or_else(|poison| {
            ziagent_core::telemetry::diagnostic::event(
                "terminal.hub_poison",
                json!({"recovered":"identity_map"}),
            );
            self.0.jobs.clear_poison();
            poison.into_inner()
        })
    }
    pub fn open(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        let mut archived = Vec::new();
        for entry in std::fs::read_dir(&root)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let mut view: JobView = serde_json::from_slice(&std::fs::read(&path)?)
                    .map_err(std::io::Error::other)?;
                if view.status == "running" {
                    view.status = "interrupted".into();
                    view.error =
                        Some("Previous runtime stopped; logs recovered without replaying command or signaling old PID".into());
                    crate::fs::write_atomic(&path, &serde_json::to_vec(&view)?)?;
                }
                archived.push(view);
            }
        }
        archived.sort_by_key(|v| (v.created_at, v.id.clone()));
        // 衍生数据保留期：超过 90 天的终端作业记录连同输出文件一并删除（仅终端衍生日志，不触碰会话正文）。
        let job_cutoff_ms = now_epoch_ms().saturating_sub(90 * 24 * 60 * 60 * 1000);
        let remove_job_files = |view: &JobView| {
            let base = Path::new(&view.output_ref);
            let _ = std::fs::remove_file(base);
            let _ = std::fs::remove_file(base.with_extension("json"));
            let _ = std::fs::remove_file(base.with_extension("txt"));
        };
        if job_cutoff_ms > 0 {
            archived.retain(|view| {
                let stale = view.created_at > 0 && view.created_at < job_cutoff_ms;
                if stale {
                    remove_job_files(view);
                }
                !stale
            });
            // 清理无主的旧输出日志（对应 .json 已被先前清理删除的历史残留）。
            let kept_ids: std::collections::HashSet<String> = archived.iter().map(|v| v.id.clone()).collect();
            if let Ok(entries) = std::fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.extension().is_some_and(|ext| ext == "jsonl") {
                        continue;
                    }
                    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    if kept_ids.contains(&stem) {
                        continue;
                    }
                    let stale = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| (d.as_millis() as u64) < job_cutoff_ms).unwrap_or(false);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        let _ = std::fs::remove_file(path.with_extension("json"));
                    }
                }
            }
        }
        if archived.len() > 32 {
            let excess = archived.len() - 32;
            for view in archived.drain(..excess) {
                remove_job_files(&view);
            }
        }
        let hub_id = NEXT_HUB_ID.fetch_add(1, Ordering::Relaxed);
        ACTIVE_HUBS.fetch_add(1, Ordering::SeqCst);
        Ok(Self(Arc::new(Hub {
            id: hub_id,
            root,
            jobs: Mutex::default(),
            archived,
            wake: Arc::new(Mutex::new(None)),
            shutting_down: AtomicBool::new(false),
        })))
    }
    pub fn set_wake(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self
            .0
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(wake));
    }
    pub fn shrink_idle(&self) {
        #[cfg(windows)]
        {
            let mut guard = global_warm_shells()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.retain(|w| w.last_used.elapsed() < WARM_SHELL_IDLE_TTL);
            while guard.len() > 1 {
                guard.pop_front();
            }
        }
    }
    pub fn has_running(&self) -> bool {
        self.jobs()
            .values()
            .any(|job| !job.finished.load(Ordering::SeqCst))
    }

    /// 获取指定 `owner` 当前正在运行的最新终端作业尾部输出（最多 `max_lines` 行、`max_bytes` 字节），供子代理实时观测。
    pub fn running_tail_for(&self, owner: &str, max_lines: usize, max_bytes: usize) -> Option<String> {
        let running = self
            .jobs()
            .values()
            .filter(|job| !job.finished.load(Ordering::Acquire))
            .filter_map(|job| {
                let v = job.view();
                (v.owner == owner && v.status == "running").then(|| (v.created_at, job.clone(), v.output_ref.clone()))
            })
            .max_by_key(|(ts, _, _)| *ts)?;
        let (_, job, output_ref) = running;
        let _ = job.flush_log();
        let mut file = std::fs::File::open(&output_ref).ok()?;
        let size = file.metadata().ok()?.len();
        if size == 0 {
            return None;
        }
        let window = size.min(8192);
        let start = size.saturating_sub(window);
        let _ = file.seek(std::io::SeekFrom::Start(start));
        let mut raw = String::new();
        let _ = file.read_to_string(&mut raw);
        let slice = if start > 0 {
            raw.find('\n').map(|i| &raw[i + 1..]).unwrap_or("")
        } else {
            raw.as_str()
        };
        let mut combined = String::new();
        for line in slice.lines() {
            if let Ok(v) = serde_json::from_str::<Value>(line)
                && let Some(t) = v.get("text").and_then(Value::as_str)
            {
                combined.push_str(t);
            }
        }
        let mut lines: Vec<&str> = combined.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return None;
        }
        if lines.len() > max_lines {
            lines = lines.split_off(lines.len() - max_lines);
        }
        let mut joined = lines.join("\n");
        if joined.len() > max_bytes {
            let cut = joined.len() - max_bytes;
            let boundary = joined
                .char_indices()
                .map(|(i, _)| i)
                .find(|&i| i >= cut)
                .unwrap_or(joined.len());
            joined = format!("…{}", &joined[boundary..]);
        }
        Some(joined)
    }

    /// 精确一次（Exactly-Once）取出所有已完成且声明 `wake_on_exit=true` 的后台任务视图，供运行时主动唤醒空闲 Agent。
    pub fn drain_completed_wake_jobs(&self) -> Vec<JobView> {
        let jobs: Vec<Arc<Job>> = self.jobs().values().cloned().collect();
        let mut out = Vec::new();
        for job in jobs {
            if job.finished.load(Ordering::Acquire)
                && job.wake_on_exit.load(Ordering::Acquire)
                && job
                    .wake_emitted
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
                    .is_ok()
            {
                let view = job.view().clone();
                if view.kind == "background" || view.kind == "pty" {
                    out.push(view);
                }
            }
        }
        out
    }
    pub fn views(&self) -> Vec<JobView> {
        let mut views = self.0.archived.clone();
        views.extend(self.jobs().values().map(|job| {
            let mut v = job.view().clone();
            if !job.finished.load(Ordering::Acquire) && v.status == "running" {
                v.elapsed_ms = job.started_at.elapsed().as_millis() as u64;
            }
            v
        }));
        views.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        views
    }
    pub fn shutdown(&self) {
        self.0.shutting_down.store(true, Ordering::SeqCst);
        #[cfg(windows)]
        {
            let mut g = global_warm_shells()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if ACTIVE_HUBS.load(Ordering::SeqCst) <= 1 {
                g.clear();
            } else {
                let id = self.0.id;
                g.retain(|w| w.owner_hub_id != id);
            }
        }
        let jobs: Vec<_> = self.jobs().values().cloned().collect();
        for job in &jobs {
            job.stop.store(true, Ordering::SeqCst);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        for job in jobs {
            let mut view = job.view();
            while !job.finished.load(Ordering::SeqCst) && Instant::now() < deadline {
                view = wait_changed(&job, view, Duration::from_millis(30));
            }
        }
    }
    fn find(&self, owner: &str, id: &str) -> Result<Arc<Job>, ToolExecutionError> {
        let job = self.jobs().get(id).cloned().ok_or_else(|| {
            ToolExecutionError::not_found("Terminal/Job not found in current runtime; use `read` for saved logs")
        })?;
        if job.view().owner != owner {
            return Err(ToolExecutionError::permission_denied(
                "Terminal/Job belongs to another agent",
            ));
        }
        Ok(job)
    }
    fn create(
        &self,
        owner: &str,
        kind: &str,
        command: String,
        cwd: &Path,
        execution: Option<ziagent_core::effect::ExecutionRef>,
    ) -> Result<Arc<Job>, ToolExecutionError> {
        let id = format!("job-{}", uuid::Uuid::new_v4().simple());
        let path = self.0.root.join(format!("{id}.jsonl"));
        let log = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(err)?;
        let view = JobView {
            execution,
            id: id.clone(),
            owner: owner.into(),
            kind: kind.into(),
            command,
            cwd: crate::clean_path_str(&cwd.display().to_string()).to_owned(),
            status: "running".into(),
            pid: None,
            exit_code: None,
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            elapsed_ms: 0,
            output_ref: crate::clean_path_str(&path.display().to_string()).to_owned(),
            error: None,
            tail: String::new(),
            persistence_error: None,
        };
        let now = now_epoch_ms();
        let job = Arc::new(Job {
            view: Mutex::new(view),
            stop: AtomicBool::new(false),
            writer: Mutex::new(None),
            master: Mutex::new(None),
            summary: Mutex::new(None),
            log: Mutex::new(Some(std::io::BufWriter::with_capacity(8192, log))),
            changed: Condvar::new(),
            screen: Mutex::new(None),
            ready: AtomicBool::new(!cfg!(windows)),
            utf8_pending: Mutex::default(),
            finished: AtomicBool::new(false),
            wake_on_exit: AtomicBool::new(false),
            wake_emitted: AtomicBool::new(false),
            started_at: Instant::now(),
            last_activity_ms: AtomicU64::new(now),
            last_flush_ms: AtomicU64::new(now),
            last_wake_ms: AtomicU64::new(0),
            out_offset: AtomicU64::new(0),
            emitter: Mutex::new(None),
            wake: self.0.wake.clone(),
        });
        persist(&job)?;
        let mut jobs = self.jobs();
        let mut finished: Vec<_> = jobs
            .iter()
            .filter(|(_, j)| j.finished.load(Ordering::Acquire))
            .map(|(id, j)| (j.view().created_at, id.clone()))
            .collect();
        finished.sort();
        let remove = finished.len().saturating_sub(31);
        for (_, id) in finished.into_iter().take(remove) {
            jobs.remove(&id);
        }
        jobs.insert(id, job.clone());
        Ok(job)
    }
}
fn persist(job: &Job) -> Result<(), ToolExecutionError> {
    let view = job.view();
    persist_view(&view)
}
fn persist_view(view: &JobView) -> Result<(), ToolExecutionError> {
    crate::fs::write_atomic_fast(
        &Path::new(&view.output_ref).with_extension("json"),
        &serde_json::to_vec(view).map_err(err)?,
    )
    .map_err(err)
}
fn append(job: &Job, stream: &str, bytes: &[u8]) -> Result<(), ToolExecutionError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let mut pending = job.lock(&job.utf8_pending, "UTF-8 buffer")?;
    let buffer = pending.entry(stream.into()).or_default();
    buffer.extend_from_slice(bytes);
    let mut text = String::new();
    while !buffer.is_empty() {
        match std::str::from_utf8(buffer) {
            Ok(valid) => {
                text.push_str(valid);
                buffer.clear();
            }
            Err(e) => {
                let valid = e.valid_up_to();
                // valid_up_to guarantees prefix is valid UTF-8.
                text.push_str(&String::from_utf8_lossy(&buffer[..valid]));
                if let Some(invalid) = e.error_len() {
                    text.push('\u{fffd}');
                    buffer.drain(..valid + invalid);
                } else {
                    buffer.drain(..valid);
                    break;
                }
            }
        }
    }
    drop(pending);
    append_text(job, stream, &text)
}
fn append_text(job: &Job, stream: &str, text: &str) -> Result<(), ToolExecutionError> {
    if text.is_empty() {
        return Ok(());
    }
    let now = now_epoch_ms();
    {
        let mut log = job.lock(&job.log, "output log")?;
        let file = log.as_mut().ok_or_else(|| err("Job output log closed"))?;
        serde_json::to_writer(&mut *file, &json!({"stream":stream,"text":text})).map_err(err)?;
        file.write_all(b"\n").map_err(err)?;
        let prev_flush = job.last_flush_ms.load(Ordering::Relaxed);
        if text.len() >= 4096 || now.saturating_sub(prev_flush) >= 100 {
            file.flush().map_err(err)?;
            job.last_flush_ms.store(now, Ordering::Relaxed);
        }
    }
    job.touch();
    let mut view = job.view();
    view.tail.push_str(text);
    if view.tail.len() > 4096 {
        let mut at = view.tail.len() - 4096;
        while !view.tail.is_char_boundary(at) {
            at += 1;
        }
        view.tail.drain(..at);
    }
    drop(view);
    if !text.is_empty()
        && let Ok(guard) = job.emitter.lock()
        && let Some(em) = guard.as_ref()
    {
        let offset = job
            .out_offset
            .fetch_add(text.len() as u64, Ordering::Relaxed);
        let kind = if stream == "stderr" {
            OutputStreamKind::Stderr
        } else {
            OutputStreamKind::Stdout
        };
        let chunk = if text.len() > 2048 {
            let mut end = 2048;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            text[..end].to_owned()
        } else {
            text.to_owned()
        };
        em.emit(ToolEvent::OutputChunk {
            stream: kind,
            text: chunk,
            offset,
        });
    }
    job.changed.notify_all();
    job.notify_wake(false);
    Ok(())
}
fn finish(job: &Job, status: &str, exit: Option<i64>, error: Option<String>, start: Instant) {
    match job.lock(&job.utf8_pending, "UTF-8 buffer") {
        Ok(mut pending) => {
            let pending = std::mem::take(&mut *pending);
            for (stream, bytes) in pending {
                if let Err(error) = append_text(job, &stream, &String::from_utf8_lossy(&bytes)) {
                    job.problem(format!("Final output write failed: {error}"));
                }
            }
        }
        Err(error) => job.problem(error.to_string()),
    }
    job.close(&job.writer, "stdin");
    job.close(&job.master, "PTY master");
    if let Err(error) = job.flush_log() {
        job.problem(format!("Final output write failed: {error}"));
    }
    job.close(&job.log, "output log");
    if let Ok(mut em) = job.emitter.lock() {
        *em = None;
    }
    {
        let mut view = job.view();
        if let Some(error) = error {
            add_error(&mut view.error, error);
        }
        view.status = if view.error.is_some() {
            "failed"
        } else {
            status
        }
        .into();
        view.exit_code = exit;
        view.elapsed_ms = start.elapsed().as_millis() as u64;
        if let Err(error) = persist_view(&view) {
            let message = format!("Final status persist failed: {error}");
            view.persistence_error = Some(message.clone());
            add_error(&mut view.error, message);
            view.status = "failed".into();
        }
        ziagent_core::telemetry::diagnostic::event(
            "terminal.finished",
            json!({"id":view.id,"status":view.status,"exit_code":view.exit_code,"persisted":view.persistence_error.is_none()}),
        );
        job.finished.store(true, Ordering::SeqCst);
    }
    job.changed.notify_all();
    job.notify_wake(true);
}
fn slim_job_json(view: &JobView, include_output_ref: bool) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(view.id));
    obj.insert("status".into(), json!(view.status));
    if let Some(code) = view.exit_code {
        obj.insert("exit_code".into(), json!(code));
    }
    obj.insert("elapsed_ms".into(), json!(view.elapsed_ms));
    if view.status == "running"
        && let Some(pid) = view.pid
    {
        obj.insert("pid".into(), json!(pid));
    }
    if include_output_ref {
        obj.insert(
            "output_ref".into(),
            json!(crate::clean_path_str(&view.output_ref)),
        );
    }
    if let Some(err) = &view.error {
        obj.insert("error".into(), json!(err));
    }
    if let Some(pe) = &view.persistence_error {
        obj.insert("persistence_error".into(), json!(pe));
    }
    Value::Object(obj)
}
fn page(job: &Job, cursor: u64) -> Result<Value, ToolExecutionError> {
    job.flush_log().map_err(err)?;
    let mut view = job.view().clone();
    if !job.finished.load(Ordering::Acquire) && view.status == "running" {
        view.elapsed_ms = job.started_at.elapsed().as_millis() as u64;
    }
    let mut file = std::fs::File::open(&view.output_ref).map_err(err)?;
    let size = file.metadata().map_err(err)?.len();
    if cursor == 0 && size > crate::MAX_BYTES as u64 && view.status != "running" {
        let mut cached = job.lock(&job.summary, "output summary")?;
        if cached.is_none() {
            *cached =
                Some(crate::terminal_output::summarize(Path::new(&view.output_ref)).map_err(err)?);
        }
        let (text, cut) = cached.as_ref().expect("summary initialized");
        let mut obj = serde_json::Map::new();
        obj.insert("job".into(), slim_job_json(&view, true));
        obj.insert("output".into(), json!(text));
        if let Some(c) = cut {
            obj.insert("output_cut".into(), json!(c));
        }
        obj.insert("next_cursor".into(), json!(size));
        obj.insert("truncated".into(), json!(cut.is_some()));
        return Ok(Value::Object(obj));
    }
    if cursor > size {
        return Err(ToolExecutionError::invalid_args("cursor is past end of log"));
    }
    if cursor != 0 {
        file.seek(std::io::SeekFrom::Start(cursor - 1))
            .map_err(err)?;
        let mut b = [0];
        file.read_exact(&mut b).map_err(err)?;
        if b[0] != b'\n' {
            return Err(ToolExecutionError::invalid_args(
                "pass the previous next_cursor",
            ));
        }
    }
    file.seek(std::io::SeekFrom::Start(cursor)).map_err(err)?;
    let mut reader = std::io::BufReader::new(file);
    let mut next = cursor;
    let mut output = String::new();
    while next < size && output.len() < crate::MAX_BYTES {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(err)?;
        if n == 0 || !line.ends_with('\n') {
            break;
        }
        let v: Value = serde_json::from_str(&line).map_err(err)?;
        output.push_str(v["text"].as_str().unwrap_or_default());
        next += n as u64;
    }
    let screen = job
        .lock(&job.screen, "PTY screen")?
        .as_ref()
        .map(|p| p.screen().contents());
    let truncated = next < size;
    let include_ref =
        truncated || view.status == "running" || view.kind != "exec" || view.error.is_some();
    let mut stream_trusted = true;
    if cursor == 0 && output.starts_with("#< CLIXML") {
        stream_trusted = false;
        output = if let Some(end) = output.find("</Objs>") {
            let rest = &output[end + "</Objs>".len()..];
            rest.strip_prefix('\n').unwrap_or(rest).to_owned()
        } else {
            match output.split_once('\n') {
                Some((_, rest)) => rest.to_owned(),
                None => String::new(),
            }
        };
    }
    let mut obj = serde_json::Map::new();
    obj.insert("job".into(), slim_job_json(&view, include_ref));
    obj.insert("output".into(), json!(output));
    obj.insert("stream_trusted".into(), json!(stream_trusted));
    if let Some(scr) = screen {
        obj.insert("screen".into(), json!(scr));
    }
    if include_ref || cursor > 0 {
        obj.insert("next_cursor".into(), json!(next));
    }
    if truncated {
        obj.insert("truncated".into(), json!(true));
    }
    Ok(Value::Object(obj))
}
fn yield_to_background(job: &Job) -> Result<String, ToolExecutionError> {
    job.view().kind = "background".into();
    persist(job)?;
    let mut paged = page(job, 0)?;
    if let Some(obj) = paged.as_object_mut() {
        obj.insert("auto_backgrounded".into(), json!(true));
        obj.insert("yielded_for_steer".into(), json!(true));
    }
    Ok(paged.to_string())
}
fn bind_yield_wake(yield_signal: Option<&YieldSignal>, job: &Arc<Job>) {
    if let Some(sig) = yield_signal {
        let weak = Arc::downgrade(job);
        sig.on_trigger(move || {
            if let Some(job) = weak.upgrade() {
                job.changed.notify_all();
            }
        });
    }
}
struct Foreground(Option<Arc<Job>>);
impl Drop for Foreground {
    fn drop(&mut self) {
        if let Some(j) = &self.0 {
            j.stop.store(true, Ordering::SeqCst);
            j.changed.notify_all();
        }
    }
}


mod exec;
mod tool;

#[cfg(windows)]
use exec::run_warm_powershell;
use exec::{command, start_pipe, start_pty};
#[cfg(windows)]
use tool::finished_page;
