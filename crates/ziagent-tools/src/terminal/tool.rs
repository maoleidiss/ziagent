//! `bash` 工具接口实现（参数校验、动作分派、输出分页与前台/后台转场）。
use super::*;

impl Tool for Terminal {
    const NAME: &'static str = "bash";
    type Args = TerminalArgs;
    type Output = String;
    type Error = ToolExecutionError;
    fn parameters(&self) -> Value {
        ziagent_core::tool::args_schema::<TerminalArgs>()
    }
    fn description(&self) -> String {
        let env = crate::shell::shell_environment();
        format!(
            "Run commands, shell scripts, persistent PTYs, and background jobs (default {}). Prefer program+args for direct binaries; use command for pipes/scripts. Independent read-only commands execute concurrently in the same turn. Supports background, wake_on_exit (event wake on finish without polling), wait_ms (up to 300000), and open/write/read/resize/status/list/close. Example: {{command:'cargo check --offline -p core'}} returns exit code + output (in ptc use tools.bashSafe to resolve instead of throwing on non-zero). PTY sessions: terminate commands with \\r, not \\n, or the shell waits for continuation.",
            env.default.label
        )
    }
    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_title("Bash")
    }
    fn footprint(&self, args: &TerminalArgs) -> Touches {
        match args.action.as_deref().unwrap_or("exec") {
            "list" | "status" | "read" => Touches::Reads(Scope::Paths(vec![])),
            _ => Touches::Writes(Scope::Anything),
        }
    }
    async fn call(
        &self,
        context: &mut ToolContext,
        args: TerminalArgs,
    ) -> Result<String, ToolExecutionError> {
        let dispatch = context.scope::<DispatchContext>();
        let yield_signal = context.scope::<YieldSignal>().map(|s| (*s).clone());
        let event_emitter = context.scope::<ToolEventEmitter>().map(|e| (*e).clone());
        let owner = dispatch
            .as_ref()
            .and_then(|c| c.scope.clone())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "direct".into());
        let action = args.action.as_deref().unwrap_or("exec");
        if args.wait_ms.is_some_and(|n| n > 300_000)
            || args.timeout_secs == Some(0)
            || args.rows.is_some_and(|n| n == 0 || n > 1000)
            || args.cols.is_some_and(|n| n == 0 || n > 1000)
        {
            return Err(ToolExecutionError::invalid_args(
                "wait_ms must be <= 300000, timeout_secs > 0, rows/cols in 1..=1000",
            ));
        }
        if action == "list" {
            let mut jobs: Vec<_> = self
                .hub
                .views()
                .into_iter()
                .filter(|j| j.owner == owner)
                .collect();
            let total = jobs.len();
            jobs.reverse();
            let summaries: Vec<Value> = jobs
                .into_iter()
                .take(10)
                .map(|j| {
                    let cmd: String = j.command.split_whitespace().collect::<Vec<_>>().join(" ");
                    let cmd: String = if cmd.chars().count() > 80 {
                        format!("{}…", cmd.chars().take(79).collect::<String>())
                    } else {
                        cmd
                    };
                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), json!(j.id));
                    obj.insert("kind".into(), json!(j.kind));
                    obj.insert("status".into(), json!(j.status));
                    if let Some(code) = j.exit_code {
                        obj.insert("exit_code".into(), json!(code));
                    }
                    obj.insert("elapsed_ms".into(), json!(j.elapsed_ms));
                    obj.insert("cmd".into(), json!(cmd));
                    Value::Object(obj)
                })
                .collect();
            return Ok(json!({"total": total, "jobs": summaries}).to_string());
        }
        if !matches!(action, "exec" | "open") {
            let id = args
                .id
                .as_deref()
                .ok_or_else(|| ToolExecutionError::invalid_args("id is required for this action"))?;
            let job = self.hub.find(&owner, id)?;
            match action {
                "status" => return Ok(slim_job_json(&job.view(), true).to_string()),
                "read" => {
                    let cursor = args.cursor.unwrap_or(0);
                    let wait = args.wait_ms.unwrap_or(0);
                    bind_yield_wake(yield_signal.as_ref(), &job);
                    return blocking(move || {
                        let deadline = Instant::now() + Duration::from_millis(wait);
                        let mut v = job.view();
                        let mut yielded = false;
                        while !job.finished.load(Ordering::SeqCst)
                            && std::fs::metadata(&v.output_ref).map_err(err)?.len() <= cursor
                            && Instant::now() < deadline
                        {
                            if crate::process::Scope::current().is_some_and(|s| s.is_stopping())
                                || job.stop.load(Ordering::SeqCst)
                            {
                                return Err(ToolExecutionError::cancelled("bash read cancelled"));
                            }
                            if yield_signal.as_ref().is_some_and(YieldSignal::is_requested) {
                                yielded = true;
                                break;
                            }
                            v = wait_changed(
                                &job,
                                v,
                                deadline
                                    .saturating_duration_since(Instant::now())
                                    .min(Duration::from_millis(50)),
                            );
                        }
                        drop(v);
                        let mut paged = page(&job, cursor)?;
                        if yielded
                            && !job.finished.load(Ordering::SeqCst)
                            && let Some(obj) = paged.as_object_mut()
                        {
                            obj.insert("yielded_for_steer".into(), json!(true));
                        }
                        Ok(paged.to_string())
                    })
                    .await;
                }
                "write" => {
                    let text = args
                        .stdin
                        .ok_or_else(|| ToolExecutionError::invalid_args("write requires stdin"))?;
                    job.touch();
                    let mut w = job.lock(&job.writer, "stdin")?;
                    let w = w.as_mut().ok_or_else(|| err("stdin closed or job finished"))?;
                    if let Err(error) = w.write_all(text.as_bytes()).and_then(|_| w.flush()) {
                        job.problem(format!("stdin write failed: {error}"));
                        return Err(err(error));
                    }
                }
                "resize" => {
                    let m = job.lock(&job.master, "PTY master")?;
                    let m = m.as_ref().ok_or_else(|| err("only PTY jobs can be resized"))?;
                    m.resize(PtySize {
                        rows: args.rows.unwrap_or(24),
                        cols: args.cols.unwrap_or(100),
                        pixel_width: 0,
                        pixel_height: 0,
                    })
                    .map_err(err)?;
                    if let Some(parser) = job.lock(&job.screen, "PTY screen")?.as_mut() {
                        parser
                            .screen_mut()
                            .set_size(args.rows.unwrap_or(24), args.cols.unwrap_or(100));
                    }
                }
                "close" => {
                    job.stop.store(true, Ordering::SeqCst);
                }
                _ => return Err(ToolExecutionError::invalid_args("unknown bash action")),
            }
            return Ok(json!({"id":id,"accepted":true,"action":action}).to_string());
        }
        if args.id.is_some() {
            return Err(ToolExecutionError::invalid_args("new job cannot specify an existing id"));
        }
        let pty = action == "open";
        let mut launcher = self
            .launcher
            .clone()
            .without_env(crate::process::inherited_credentials())
            .without_env(crate::process::PRIVATE_ENV);
        for (key, value) in &args.env_delta {
            if key.contains('=') || key.contains('\0') || key.is_empty() {
                return Err(ToolExecutionError::invalid_args("invalid env variable name"));
            }
            if let Some(value) = value {
                // 显式传入的第三方凭据可覆盖默认过滤；ZiAgent 自身密钥始终不外传。
                if !crate::process::PRIVATE_ENV
                    .iter()
                    .any(|n| key.eq_ignore_ascii_case(n))
                {
                    launcher
                        .unset_env
                        .retain(|n| !n.to_string_lossy().eq_ignore_ascii_case(key));
                }
                launcher.env.push((key.into(), value.into()));
            } else {
                launcher.unset_env.push(key.into());
            }
        }
        launcher.env.retain(|(name, _)| {
            !launcher.unset_env.iter().any(|key| {
                name.to_string_lossy()
                    .eq_ignore_ascii_case(&key.to_string_lossy())
            })
        });
        let cwd = args
            .cwd
            .as_ref()
            .map(|p| {
                <dyn crate::workspace::Workspace>::resolve(
                    &crate::workspace::Local,
                    launcher.cwd.as_deref(),
                    p,
                )
            })
            .or_else(|| launcher.cwd.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::fs::canonicalize(cwd).map_err(err)?;
        let cwd = ziagent_core::paths::strip_win_verbatim_path(cwd);
        launcher.cwd = Some(cwd.clone());
        let resolved_shell = if !pty
            && args.program.is_none()
            && args.args.is_empty()
            && args.command.is_some()
        {
            Some(crate::shell::resolve_shell(args.shell.as_deref())?)
        } else {
            None
        };
        let direct = if let (Some(c), Some(shell)) = (args.command.as_deref(), resolved_shell.as_ref())
            && args
                .shell
                .as_deref()
                .is_none_or(|s| s.eq_ignore_ascii_case("auto"))
        {
            crate::shell::try_direct_command(c, &cwd, shell, &args.env_delta)
        } else {
            None
        };
        #[cfg(windows)]
        if let (Some(c), Some(shell)) = (args.command.as_deref(), resolved_shell.as_ref()) {
            // 当已有并发 bash 在途且脚本涉及 cargo 构建时，绕过 WarmShell 改走独立管道以便干净注入并发 CARGO_BUILD_JOBS 上限。
            let avoid_warm_for_concurrent_cargo =
                ACTIVE_BASH_JOBS.load(Ordering::Relaxed) >= 1
                    && c.to_ascii_lowercase().contains("cargo");
            if direct.is_none()
                && !avoid_warm_for_concurrent_cargo
                && !args.background
                && args.stdin.is_none()
                && args.env_delta.is_empty()
                && self.launcher.prefix.is_empty()
                && self.launcher.env.is_empty()
                && matches!(
                    shell.kind,
                    crate::shell::ShellKind::Pwsh | crate::shell::ShellKind::PowerShell
                )
            {
                apply_env_defaults(&mut launcher, shell.env_defaults());
                let job = self.hub.create(
                    &owner,
                    "exec",
                    c.to_owned(),
                    &cwd,
                    dispatch.as_ref().and_then(|context| context.execution.clone()),
                )?;
                job.wake_on_exit.store(args.wake_on_exit, Ordering::SeqCst);
                if let Some(em) = event_emitter
                    && let Ok(mut slot) = job.emitter.lock()
                {
                    *slot = Some(em);
                }
                let job_meta = job.clone();
                let res = run_warm_powershell(
                    &self.hub,
                    shell,
                    launcher,
                    &cwd,
                    c,
                    job,
                    args.timeout_secs,
                    args.wait_ms,
                    yield_signal,
                )
                .await;
                let v = job_meta.view().clone();
                let _ = context.insert_result(UiMetadata(json!({
                    "job_id": v.id,
                    "status": v.status,
                    "exit_code": v.exit_code,
                    "elapsed_ms": v.elapsed_ms,
                    "backgrounded": v.kind == "background",
                })));
                return res;
            }
        }
        let (mut program, argv, shell_env_defaults) =
            if let (Some(c), Some(shell)) = (args.command.as_deref(), resolved_shell.as_ref()) {
                if let Some((prog, argv)) = direct {
                    (prog, argv, shell.env_defaults())
                } else {
                    let (prog, argv) = shell.build_command(c);
                    (prog, argv, shell.env_defaults())
                }
            } else {
                command(&args, pty)?
            };
        apply_env_defaults(&mut launcher, shell_env_defaults);
        if !pty
            && args.program.is_some()
            && (program.contains('/') || program.contains('\\'))
            && !Path::new(&program).is_absolute()
        {
            let candidate = cwd.join(&program);
            if candidate.is_file() {
                program = candidate.to_string_lossy().into_owned();
            }
        }
        let shown = args
            .command
            .clone()
            .unwrap_or_else(|| format!("{} {}", program, argv.join(" ")));
        let job = self.hub.create(
            &owner,
            if pty {
                "pty"
            } else if args.background {
                "background"
            } else {
                "exec"
            },
            shown,
            &cwd,
            dispatch
                .as_ref()
                .and_then(|context| context.execution.clone()),
        )?;
        job.wake_on_exit.store(args.wake_on_exit, Ordering::SeqCst);
        if let Some(em) = event_emitter
            && let Ok(mut slot) = job.emitter.lock()
        {
            *slot = Some(em);
        }
        let start = Instant::now();
        let launched = if pty {
            start_pty(job.clone(), launcher, program, argv, &args)
        } else {
            start_pipe(job.clone(), launcher, program, argv, &args)
        };
        if let Err(e) = launched {
            finish(&job, "failed", None, Some(e.to_string()), start);
            return Err(e);
        }
        if let Err(error) = persist(&job) {
            job.problem(format!("Start status persist failed: {error}"));
            return Err(error);
        }
        if pty || args.background {
            let v = job.view().clone();
            let _ = context.insert_result(UiMetadata(json!({
                "job_id": v.id,
                "status": v.status,
                "backgrounded": true,
                "wake_on_exit": args.wake_on_exit,
            })));
            return Ok(page(&job, 0)?.to_string());
        }
        let wait_ms = args.wait_ms;
        bind_yield_wake(yield_signal.as_ref(), &job);
        let mut guard = Foreground(Some(job.clone()));
        let job_meta = job.clone();
        let result = blocking(move || {
            let deadline = wait_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
            let mut v = job.view();
            while !job.finished.load(Ordering::SeqCst) {
                if crate::process::Scope::current().is_some_and(|s| s.is_stopping()) {
                    job.stop.store(true, Ordering::SeqCst);
                }
                if yield_signal.as_ref().is_some_and(YieldSignal::is_requested) {
                    drop(v);
                    return yield_to_background(&job);
                }
                if let Some(dl) = deadline {
                    let rem = dl.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        drop(v);
                        v = job.view();
                        v.kind = "background".into();
                        drop(v);
                        persist(&job)?;
                        let mut paged = page(&job, 0)?;
                        if let Some(obj) = paged.as_object_mut() {
                            obj.insert("auto_backgrounded".into(), json!(true));
                        }
                        return Ok(paged.to_string());
                    }
                    v = wait_changed(&job, v, rem.min(Duration::from_millis(50)));
                } else {
                    v = wait_changed(&job, v, Duration::from_millis(50));
                }
            }
            drop(v);
            finished_page(&job)
        })
        .await;
        guard.0 = None;
        let v = job_meta.view().clone();
        let _ = context.insert_result(UiMetadata(json!({
            "job_id": v.id,
            "status": v.status,
            "exit_code": v.exit_code,
            "elapsed_ms": v.elapsed_ms,
            "backgrounded": v.kind == "background",
        })));
        result
    }
}
pub(super) fn finished_page(job: &Job) -> Result<String, ToolExecutionError> {
    let mut page = page(job, 0)?;
    // v16: job 头行——状态/退出码一眼定位，warm 池残留尾随行混入输出时可归属到具体 job。
    {
        let hid = page.pointer("/job/id").and_then(Value::as_str).unwrap_or("?").to_owned();
        let hstatus = page.pointer("/job/status").and_then(Value::as_str).unwrap_or("?").to_owned();
        let hexit = page.pointer("/job/exit_code").cloned().unwrap_or(Value::Null);
        if let Some(jobj) = page.pointer_mut("/job").and_then(Value::as_object_mut) {
            jobj.insert(
                "header".into(),
                json!(format!("[job {hid} · {hstatus} · exit={hexit}]" )),
            );
        }
    }
    if page["job"]["status"] != "completed" {
        if let Some(hint) = missing_command_diagnostic(&page)
            && let Some(obj) = page.as_object_mut()
        {
            obj.insert("diagnostic_hint".into(), json!(hint));
        }
        return Err(
            ToolExecutionError::other(format!("Bash {}", page["job"]["status"]))
                .with_model_output(ziagent_core::tool::ToolOutput::json(page)),
        );
    }
    Ok(page.to_string())
}

fn missing_command_diagnostic(page: &Value) -> Option<String> {
    let code = page.pointer("/job/exit_code").and_then(Value::as_i64);
    let out = page.get("output").and_then(Value::as_str).unwrap_or("");
    let lower = out.to_ascii_lowercase();
    let looks_missing = matches!(code, Some(127) | Some(9009))
        || lower.contains("command not found")
        || lower.contains("is not recognized as")
        || lower.contains("commandnotfoundexception")
        || lower.contains("not recognized as an internal or external command");
    if !looks_missing {
        return None;
    }
    let cmd = page.pointer("/job/command").and_then(Value::as_str).unwrap_or("");
    let first_tok = cmd
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c| c == '"' || c == '\'');
    let path_entries = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).count())
        .unwrap_or(0);
    let mut found_alt: Option<String> = None;
    if !first_tok.is_empty() {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            let h = PathBuf::from(home);
            candidates.push(h.join(".cargo").join("bin"));
            candidates.push(h.join(".local").join("bin"));
            candidates.push(h.join("scoop").join("shims"));
        }
        #[cfg(windows)]
        {
            for env_key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
                if let Some(pf) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
                    let base = PathBuf::from(pf);
                    candidates.push(base.join("Git").join("cmd"));
                    candidates.push(base.join("Git").join("usr").join("bin"));
                    candidates.push(base.join("nodejs"));
                }
            }
            if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
                let local_dir = PathBuf::from(local);
                candidates.push(local_dir.join("Programs").join("Git").join("cmd"));
                candidates.push(local_dir.join("Programs").join("nodejs"));
            }
        }
        for dir in candidates {
            let p1 = dir.join(first_tok);
            let p2 = dir.join(format!("{first_tok}.exe"));
            if p2.is_file() {
                found_alt = Some(p2.display().to_string());
                break;
            }
            if p1.is_file() {
                found_alt = Some(p1.display().to_string());
                break;
            }
        }
    }
    Some(match found_alt {
        Some(alt) => format!(
            "Command `{first_tok}` was not found on PATH ({path_entries} entries), but exists at `{alt}`. Invoke it directly via `program: \"{alt}\"` or prepend its directory to PATH."
        ),
        None => format!(
            "Command `{first_tok}` was not found on PATH ({path_entries} entries). Verify spelling, check installed toolchain with `where`/`which`, or pass explicit `program` + `args`."
        ),
    })
}
pub(super) fn apply_env_defaults(launcher: &mut Launcher, defaults: &[(&str, &str)]) {
    for &(k, v) in defaults {
        let overridden = launcher
            .env
            .iter()
            .any(|(ek, _)| ek.to_string_lossy().eq_ignore_ascii_case(k))
            || launcher
                .unset_env
                .iter()
                .any(|uk| uk.to_string_lossy().eq_ignore_ascii_case(k));
        if !overridden {
            launcher.env.push((k.into(), v.into()));
        }
    }
}
