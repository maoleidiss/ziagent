//! 子进程管道执行、Windows WarmShell 复用与 ConPTY 进程组生命周期管理。
use super::*;

struct ActiveBashJobGuard;

impl ActiveBashJobGuard {
    fn acquire() -> (Self, usize) {
        let active = ACTIVE_BASH_JOBS.fetch_add(1, Ordering::Relaxed) + 1;
        (Self, active)
    }
}

impl Drop for ActiveBashJobGuard {
    fn drop(&mut self) {
        ACTIVE_BASH_JOBS.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn concurrent_cargo_build_jobs(
    active_jobs: usize,
    env_delta: &BTreeMap<String, Option<String>>,
) -> Option<usize> {
    if active_jobs <= 1 {
        return None;
    }
    if std::env::var_os("CARGO_BUILD_JOBS").is_some()
        || env_delta
            .keys()
            .any(|k| k.eq_ignore_ascii_case("CARGO_BUILD_JOBS"))
    {
        return None;
    }
    if let Ok(raw) = std::env::var("ZIAGENT_CHILD_BUILD_JOBS")
        && let Ok(parsed) = raw.trim().parse::<usize>()
        && parsed >= 1
    {
        return Some(parsed);
    }
    let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    Some((cpus / active_jobs).max(2))
}

#[cfg(windows)]
impl WarmShell {
    fn spawn(
        shell: &crate::shell::ShellSpec,
        launcher: &Launcher,
        owner_hub_id: u64,
    ) -> Result<Self, ToolExecutionError> {
        let (prog, argv) = shell.build_warm_loop();
        let mut process = launcher
            .spawn_holding(&prog, &argv, Spawn::default(), true)
            .map_err(err)?;
        let stdin = process
            .take_stdin()
            .ok_or_else(|| err("warm shell missing stdin"))?;
        Ok(Self {
            owner_hub_id,
            kind: shell.kind,
            program: shell.program.clone(),
            unset_env: launcher.unset_env.clone(),
            process,
            stdin,
            last_used: Instant::now(),
        })
    }
}
#[cfg(windows)]
fn consume_warm_chunk(
    buf: &mut Vec<u8>,
    chunk: &[u8],
    marker: &[u8],
    job: &Job,
    stream: &str,
) -> Result<Option<String>, ToolExecutionError> {
    buf.extend_from_slice(chunk);
    if let Some(pos) = memchr::memmem::find(buf, marker) {
        let after = pos + marker.len();
        if let Some(nl) = buf[after..].iter().position(|&b| b == b'\n') {
            append(job, stream, &buf[..pos])?;
            let tail = String::from_utf8_lossy(&buf[after..after + nl])
                .trim()
                .to_owned();
            buf.drain(..after + nl + 1);
            return Ok(Some(tail));
        }
        return Ok(None);
    }
    if buf.len() > 128 {
        let keep = 64;
        let flush_len = buf.len() - keep;
        append(job, stream, &buf[..flush_len])?;
        buf.drain(..flush_len);
    }
    Ok(None)
}
#[cfg(windows)]
struct WarmParser {
    out_buf: Vec<u8>,
    err_buf: Vec<u8>,
    out_marker: Vec<u8>,
    err_marker: Vec<u8>,
    out_rc: Option<i64>,
    err_done: bool,
    job: Arc<Job>,
}
#[cfg(windows)]
impl WarmParser {
    fn feed(&mut self, line: &crate::process::OutputLine) -> Result<(), ToolExecutionError> {
        match line {
            crate::process::OutputLine::Out(b) => {
                if let Some(rc) = consume_warm_chunk(&mut self.out_buf, b, &self.out_marker, &self.job, "stdout")? {
                    self.out_rc = Some(rc.parse::<i64>().unwrap_or(1));
                }
            }
            crate::process::OutputLine::Err(b) => {
                if consume_warm_chunk(&mut self.err_buf, b, &self.err_marker, &self.job, "stderr")?.is_some() {
                    self.err_done = true;
                }
            }
        }
        Ok(())
    }
    fn flush_remaining(&self) {
        let _ = append(&self.job, "stdout", &self.out_buf);
        let _ = append(&self.job, "stderr", &self.err_buf);
    }
}
#[cfg(windows)]
enum WarmStepOutcome {
    Finished(Result<String, ToolExecutionError>),
    Yielded(Box<(WarmShell, WarmParser)>),
    AutoBackgrounded(Box<(WarmShell, WarmParser)>),
}
#[cfg(windows)]
fn run_warm_loop(
    hub: &TerminalHub,
    mut warm: WarmShell,
    mut parser: WarmParser,
    start: Instant,
    deadline: Instant,
    wait_deadline: Option<Instant>,
    yield_signal: Option<&YieldSignal>,
) -> Result<WarmStepOutcome, ToolExecutionError> {
    let job = parser.job.clone();
    loop {
        if yield_signal.is_some_and(YieldSignal::is_requested) {
            return Ok(WarmStepOutcome::Yielded(Box::new((warm, parser))));
        }
        if wait_deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Ok(WarmStepOutcome::AutoBackgrounded(Box::new((warm, parser))));
        }
        let cancelled = job.stop.load(Ordering::SeqCst)
            || crate::process::Scope::current().is_some_and(|s| s.is_stopping());
        if cancelled || Instant::now() >= deadline {
            if cancelled {
                job.stop.store(true, Ordering::SeqCst);
            }
            let failure = stop_attempts(|| warm.process.kill().map(|_| ())).err();
            if failure.is_none() {
                parser.flush_remaining();
            }
            finish(&job, if cancelled { "cancelled" } else { "timed_out" }, None, failure, start);
            return Ok(WarmStepOutcome::Finished(finished_page(&job)));
        }
        while let Ok(line) = warm.process.lines().try_recv() {
            parser.feed(&line)?;
        }
        if let (Some(rc), true) = (parser.out_rc, parser.err_done) {
            if !hub.0.shutting_down.load(Ordering::SeqCst) {
                warm.last_used = Instant::now();
                warm.owner_hub_id = hub.0.id;
                let mut g = global_warm_shells()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                g.retain(|w| w.last_used.elapsed() < WARM_SHELL_IDLE_TTL);
                while g.len() >= MAX_GLOBAL_WARM_SHELLS {
                    g.pop_front();
                }
                // v16: 归还池前排空已入队残留行(marker之后的尾随输出/提示符)，防止串入下一个 job 的输出。
                let mut drained = 0usize;
                while drained < 200 && warm.process.lines().try_recv().is_ok() {
                    drained += 1;
                }
                g.push_back(warm);
            }
            finish(&job, if rc == 0 { "completed" } else { "failed" }, Some(rc), None, start);
            return Ok(WarmStepOutcome::Finished(finished_page(&job)));
        }
        if let Ok(Some(status)) = warm.process.try_wait() {
            let drain_until = deadline.min(Instant::now() + Duration::from_millis(500));
            let _ = warm.process.run(Some(drain_until), |line| {
                let _ = parser.feed(&line);
                true
            });
            parser.flush_remaining();
            let code = parser.out_rc.or_else(|| status.code().map(i64::from));
            finish(&job, if code == Some(0) { "completed" } else { "failed" }, code, None, start);
            return Ok(WarmStepOutcome::Finished(finished_page(&job)));
        }
        let poll_wait = wait_deadline
            .map(|dl| dl.saturating_duration_since(Instant::now()).min(Duration::from_millis(20)))
            .unwrap_or(Duration::from_millis(20));
        match warm.process.lines().recv_timeout(poll_wait) {
            Ok(line) => parser.feed(&line)?,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(1)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_warm_powershell(
    hub: &TerminalHub,
    shell: &crate::shell::ShellSpec,
    launcher: Launcher,
    cwd: &Path,
    script: &str,
    job: Arc<Job>,
    timeout_secs: Option<u64>,
    wait_ms: Option<u64>,
    yield_signal: Option<YieldSignal>,
) -> Result<String, ToolExecutionError> {
    use base64::Engine as _;
    let (active_guard, _) = ActiveBashJobGuard::acquire();
    let taken = {
        let mut g = global_warm_shells()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.retain(|w| w.last_used.elapsed() < WARM_SHELL_IDLE_TTL);
        let mut picked = None;
        let mut idx = 0;
        while idx < g.len() {
            let matches = g[idx].kind == shell.kind
                && g[idx].program == shell.program
                && g[idx].unset_env == launcher.unset_env;
            if matches {
                let mut cand = g.remove(idx).unwrap();
                if matches!(cand.process.try_wait(), Ok(None)) {
                    cand.owner_hub_id = hub.0.id;
                    picked = Some(cand);
                    break;
                }
                continue;
            }
            idx += 1;
        }
        picked
    };
    let reused = taken.is_some();
    let mut warm = match taken {
        Some(w) => w,
        None => WarmShell::spawn(shell, &launcher, hub.0.id)?,
    };
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let cwd_b64 = base64::engine::general_purpose::STANDARD.encode(cwd.to_string_lossy().as_bytes());
    let cmd_b64 = base64::engine::general_purpose::STANDARD.encode(script.as_bytes());
    let payload = format!("{nonce}|{cwd_b64}|{cmd_b64}\n");
    if warm
        .stdin
        .write_all(payload.as_bytes())
        .and_then(|_| warm.stdin.flush())
        .is_err()
    {
        if reused {
            warm = WarmShell::spawn(shell, &launcher, hub.0.id)?;
            warm.stdin
                .write_all(payload.as_bytes())
                .and_then(|_| warm.stdin.flush())
                .map_err(err)?;
        } else {
            return Err(err("warm shell write failed"));
        }
    }
    job.view().pid = Some(warm.process.id());
    if let Err(error) = persist(&job) {
        job.problem(format!("Start status persist failed: {error}"));
        return Err(error);
    }
    let hub = hub.clone();
    let timeout = Duration::from_secs(timeout_secs.unwrap_or(300));
    let mut guard = Foreground(Some(job.clone()));
    let result = blocking(move || {
        let _active_guard = active_guard;
        let start = Instant::now();
        let deadline = start + timeout;
        let wait_deadline = wait_ms.map(|ms| start + Duration::from_millis(ms));
        let parser = WarmParser {
            out_buf: Vec::new(),
            err_buf: Vec::new(),
            out_marker: format!("__ZI_O_{nonce}__:").into_bytes(),
            err_marker: format!("__ZI_E_{nonce}__").into_bytes(),
            out_rc: None,
            err_done: false,
            job: job.clone(),
        };
        match run_warm_loop(
            &hub,
            warm,
            parser,
            start,
            deadline,
            wait_deadline,
            yield_signal.as_ref(),
        )? {
            WarmStepOutcome::Finished(res) => res,
            WarmStepOutcome::Yielded(boxed) | WarmStepOutcome::AutoBackgrounded(boxed) => {
                let is_yield = yield_signal.as_ref().is_some_and(YieldSignal::is_requested);
                let (warm, parser) = *boxed;
                let bg_hub = hub.clone();
                let bg_job = job.clone();
                if let Err(spawn_err) = std::thread::Builder::new()
                    .name("ziagent-warm-bg".into())
                    .spawn(move || {
                        let _bg_active_guard = _active_guard;
                        supervise(bg_job.clone(), move || {
                            if let Err(e) =
                                run_warm_loop(&bg_hub, warm, parser, start, deadline, None, None)
                            {
                                finish(&bg_job, "failed", None, Some(e.to_string()), start);
                            }
                        });
                    })
                {
                    finish(&job, "failed", None, Some(spawn_err.to_string()), start);
                    return Err(err(spawn_err));
                }
                if is_yield {
                    yield_to_background(&job)
                } else {
                    {
                        let mut v = job.view();
                        v.kind = "background".into();
                    }
                    persist(&job)?;
                    let mut paged = page(&job, 0)?;
                    if let Some(obj) = paged.as_object_mut() {
                        obj.insert("auto_backgrounded".into(), json!(true));
                    }
                    Ok(paged.to_string())
                }
            }
        }
    })
    .await;
    guard.0 = None;
    result
}
pub(super) fn command(
    args: &TerminalArgs,
    pty: bool,
) -> Result<(String, Vec<String>, &'static [(&'static str, &'static str)]), ToolExecutionError> {
    if args.program.is_some() && args.command.is_some() {
        return Err(ToolExecutionError::invalid_args(
            "program and command are mutually exclusive",
        ));
    }
    if let Some(p) = &args.program {
        if p.trim().is_empty() {
            return Err(ToolExecutionError::invalid_args("program cannot be empty"));
        }
        return Ok((p.clone(), args.args.clone(), &[]));
    }
    if !args.args.is_empty() {
        return Err(ToolExecutionError::invalid_args("args requires program"));
    }
    if let Some(c) = &args.command {
        let shell = crate::shell::resolve_shell(args.shell.as_deref())?;
        let (prog, argv) = shell.build_command(c);
        return Ok((prog, argv, shell.env_defaults()));
    }
    if pty {
        let shell = crate::shell::resolve_shell(args.shell.as_deref())?;
        let (prog, argv) = shell.build_interactive();
        return Ok((prog, argv, shell.env_defaults()));
    }
    Err(ToolExecutionError::invalid_args(
        "exec requires program or command",
    ))
}
// Retry bounded stop up to 3 times; always report failures.
pub(super) fn stop_attempts(mut stop: impl FnMut() -> std::io::Result<()>) -> Result<(), String> {
    let mut failures = Vec::new();
    for attempt in 0..3 {
        match stop() {
            Ok(()) => return Ok(()),
            Err(error) => failures.push(error.to_string()),
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Err(format!(
        "failed to stop process (3 attempts); stop unconfirmed: {}",
        failures.join("; ")
    ))
}
fn stop_and_fail(process: &mut crate::process::Process, job: &Job, initial: String, start: Instant) {
    let mut failure = Some(initial);
    if let Err(error) = stop_attempts(|| process.kill().map(|_| ())) {
        add_error(&mut failure, error);
    }
    finish(job, "failed", None, failure, start);
}

fn supervise(job: Arc<Job>, run: impl FnOnce()) {
    let start = Instant::now();
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err() {
        finish(
            &job,
            "failed",
            None,
            Some("Job worker thread panicked".into()),
            start,
        );
    }
}
fn drain(
    process: &mut crate::process::Process,
    job: &Job,
    deadline: Instant,
) -> Result<(), String> {
    let mut failure = None;
    let bounded = deadline.min(Instant::now() + Duration::from_millis(500));
    let result = process.run(Some(bounded), |line| {
        if let Err(error) = append(
            job,
            if matches!(&line, crate::process::OutputLine::Err(_)) {
                "stderr"
            } else {
                "stdout"
            },
            line.bytes(),
        ) {
            failure = Some(error.to_string());
            false
        } else {
            true
        }
    });
    match result {
        Err(error) => add_error(&mut failure, format!("process/pipe drain failed: {error}")),
        Ok(crate::process::Ended::Exited(_)) => {}
        Ok(other) => add_error(&mut failure, format!("pipe did not drain cleanly: {other:?}")),
    }
    failure.map_or(Ok(()), Err)
}
pub(super) fn start_pipe(
    job: Arc<Job>,
    mut launcher: Launcher,
    program: String,
    args: Vec<String>,
    spec: &TerminalArgs,
) -> Result<(), ToolExecutionError> {
    let (active_guard, active_jobs) = ActiveBashJobGuard::acquire();
    if let Some(build_jobs) = concurrent_cargo_build_jobs(active_jobs, &spec.env_delta) {
        launcher
            .env
            .push(("CARGO_BUILD_JOBS".into(), build_jobs.to_string().into()));
    }
    let mut process = launcher
        .spawn(
            &program,
            &args,
            Spawn {
                stdin: spec.stdin.as_ref().map(|s| s.as_bytes().to_vec()),
                ..Spawn::default()
            },
        )
        .map_err(|e| err(format!("could not start {program:?}: {e}; check executable and working directory")))?;
    job.view().pid = Some(process.id());
    let timeout = Duration::from_secs(spec.timeout_secs.unwrap_or(300));
    let supervised = job.clone();
    std::thread::Builder::new()
        .name("ziagent-job".into())
        .spawn(move || {
            let _active_guard = active_guard;
            supervise(supervised, || {
                let start = Instant::now();
                let deadline = start + timeout;
                loop {
                    let cancelled = job.stop.load(Ordering::SeqCst);
                    let timed = Instant::now() >= deadline;
                    if cancelled || timed {
                        if cancelled {
                            job.stop.store(true, Ordering::SeqCst);
                        }
                        let mut failure = stop_attempts(|| process.kill().map(|_| ())).err();
                        if failure.is_none() {
                            if let Err(error) = drain(&mut process, &job, deadline) {
                                add_error(&mut failure, error);
                            }
                        }
                        finish(
                            &job,
                            if cancelled { "cancelled" } else { "timed_out" },
                            None,
                            failure,
                            start,
                        );
                        break;
                    }
                    match process.try_wait() {
                        Ok(Some(status)) => {
                            let failure = drain(&mut process, &job, deadline).err();
                            finish(
                                &job,
                                if status.success() {
                                    "completed"
                                } else {
                                    "failed"
                                },
                                status.code().map(i64::from),
                                failure,
                                start,
                            );
                            break;
                        }
                        Err(error) => {
                            stop_and_fail(&mut process, &job, error.to_string(), start);
                            break;
                        }
                        _ => {}
                    }
                    match process.lines().recv_timeout(Duration::from_millis(20)) {
                        Ok(line) => {
                            if let Err(error) = append(
                                &job,
                                if matches!(&line, crate::process::OutputLine::Err(_)) {
                                    "stderr"
                                } else {
                                    "stdout"
                                },
                                line.bytes(),
                            ) {
                                stop_and_fail(&mut process, &job, error.to_string(), start);
                                break;
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            std::thread::sleep(Duration::from_millis(1))
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            })
        })
        .map_err(err)?;
    Ok(())
}
pub(super) fn reader_result(thread: std::thread::JoinHandle<Result<(), String>>) -> Result<(), String> {
    thread
        .join()
        .map_err(|_| "PTY reader thread panicked".to_owned())?
}
pub(super) fn close_pty(job: &Job) {
    job.close(&job.writer, "PTY stdin");
    job.close(&job.master, "PTY master");
}
struct PtyChild {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    #[cfg(windows)]
    job_object: Option<crate::process::windows::ProcessJob>,
    job: Arc<Job>,
}
impl PtyChild {
    fn kill_tree(&mut self) -> std::io::Result<()> {
        let res = self.child.kill();
        #[cfg(windows)]
        if let Some(jo) = &self.job_object {
            let _ = jo.terminate();
        }
        res
    }
}
impl Drop for PtyChild {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            if let Err(error) = stop_attempts(|| self.kill_tree()) {
                self.job.problem(error);
            }
        }
        #[cfg(windows)]
        if let Some(jo) = &self.job_object {
            let _ = jo.terminate();
        }
    }
}
pub(super) fn start_pty(
    job: Arc<Job>,
    launcher: Launcher,
    program: String,
    args: Vec<String>,
    spec: &TerminalArgs,
) -> Result<(), ToolExecutionError> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: spec.rows.unwrap_or(24),
            cols: spec.cols.unwrap_or(100),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(err)?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    if let Some(cwd) = launcher.cwd {
        command.cwd(cwd);
    }
    for key in launcher.unset_env {
        command.env_remove(key);
    }
    for (key, value) in launcher.env {
        command.env(key, value);
    }
    // 先准备 IO；启动后所有退出路径由 guard 负责回收。
    let mut reader = pair.master.try_clone_reader().map_err(err)?;
    let mut writer = pair.master.take_writer().map_err(err)?;
    let spawned = pair.slave.spawn_command(command).map_err(err)?;
    let pid = spawned.process_id();
    #[cfg(windows)]
    let job_object = pid.and_then(|id| crate::process::windows::ProcessJob::attach_pid(id).ok());
    let mut child = PtyChild {
        child: spawned,
        #[cfg(windows)]
        job_object,
        job: job.clone(),
    };
    drop(pair.slave);
    job.view().pid = pid;
    if let Some(text) = &spec.stdin {
        writer
            .write_all(text.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(err)?;
    }
    *job.lock(&job.writer, "PTY stdin")? = Some(writer);
    *job.lock(&job.master, "PTY master")? = Some(pair.master);
    *job.lock(&job.screen, "PTY screen")? = Some(vt100::Parser::new_with_callbacks(
        spec.rows.unwrap_or(24),
        spec.cols.unwrap_or(100),
        0,
        PtyCallbacks(Arc::downgrade(&job)),
    ));
    let output = job.clone();
    let reader_thread = std::thread::Builder::new()
        .name("ziagent-pty-output".into())
        .spawn(move || {
            let read = || -> Result<(), String> {
                let mut bytes = [0; 4096];
                loop {
                    match reader.read(&mut bytes) {
                        Ok(0) => return Ok(()),
                        Ok(n) => {
                            if let Some(parser) = output
                                .lock(&output.screen, "PTY screen")
                                .map_err(|e| e.to_string())?
                                .as_mut()
                            {
                                parser.process(&bytes[..n]);
                            }
                            append(&output, "pty", &bytes[..n]).map_err(|e| e.to_string())?;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(format!("PTY output read failed: {error}")),
                    }
                }
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
                .unwrap_or_else(|_| Err("PTY reader 线程发生 panic".into()));
            if let Err(error) = &result {
                output.problem(error.clone());
            }
            result
        })
        .map_err(err)?;
    let timeout = spec.timeout_secs.map(Duration::from_secs);
    let idle_limit = timeout.is_none().then_some(Duration::from_secs(DEFAULT_PTY_IDLE_SECS));
    #[cfg(windows)]
    let ready_job = job.clone();
    let supervised = job.clone();
    std::thread::Builder::new()
        .name("ziagent-pty".into())
        .spawn(move || {
            supervise(supervised, || {
                let start = Instant::now();
                let mut stopped = None;
                let mut stop_deadline = None;
                let (exit, mut failure) = loop {
                    if stopped.is_none()
                        && (job.stop.load(Ordering::SeqCst)
                            || timeout.is_some_and(|t| start.elapsed() >= t)
                            || idle_limit.is_some_and(|idle| job.idle_for(idle)))
                    {
                        stopped = Some(if job.stop.load(Ordering::SeqCst) {
                            "cancelled"
                        } else {
                            "timed_out"
                        });
                        if let Err(error) = stop_attempts(|| child.kill_tree()) {
                            break (None, Some(error));
                        }
                        stop_deadline = Some(Instant::now() + crate::process::STOP_GRACE);
                    }
                    match child.child.try_wait() {
                        Ok(Some(status)) => break (Some(status), None),
                        Err(error) => break (None, Some(error.to_string())),
                        _ if stop_deadline.is_some_and(|t| Instant::now() >= t) => {
                            break (None, Some("PTY 停止已请求，但退出尚未确认".into()));
                        }
                        _ => std::thread::sleep(Duration::from_millis(20)),
                    }
                };
                close_pty(&job);
                let end = Instant::now() + crate::process::STOP_GRACE;
                while !reader_thread.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if reader_thread.is_finished() {
                    if let Err(error) = reader_result(reader_thread) {
                        add_error(&mut failure, error);
                    }
                } else {
                    add_error(
                        &mut failure,
                        "PTY reader 未在收尾期限内退出，输出完整性未确认".into(),
                    );
                }
                // Drop 的最后一次有界回收也必须早于最终状态保存。
                drop(child);
                let status = stopped.unwrap_or(if exit.as_ref().is_some_and(|s| s.success()) {
                    "completed"
                } else {
                    "failed"
                });
                finish(
                    &job,
                    status,
                    exit.map(|s| s.exit_code().into()),
                    failure,
                    start,
                );
            })
        })
        .map_err(err)?;
    #[cfg(windows)]
    {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut view = ready_job.view();
        while !ready_job.ready.load(Ordering::SeqCst)
            && !ready_job.finished.load(Ordering::SeqCst)
            && Instant::now() < deadline
        {
            view = wait_changed(&ready_job, view, Duration::from_millis(20));
        }
    }
    Ok(())
}
