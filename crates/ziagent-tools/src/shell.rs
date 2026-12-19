//! 跨平台 Shell 环境探测、状态透明报告与显式覆盖。
//! Windows 原生优先 PowerShell 7 (`pwsh`) > Windows PowerShell 5.1（含原生 stderr 退出码修正）> Git Bash > cmd；
//! 若处于 Git Bash/MSYS2 终端或 Unix 宿主则优先使用 bash；ZIAGENT_SHELL 与运行时偏好始终优先。
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use ziagent_core::tool::ToolExecutionError;

const UTF8_PS_PREFIX: &str =
    "try { [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $OutputEncoding=[Console]::OutputEncoding } catch {}; Remove-Item Alias:curl, Alias:wget -ErrorAction SilentlyContinue\n";

// Windows PowerShell 5.1 会把重定向的原生 stderr 标成 error record 并置 `$? = false`，
// 导致 `git push 2>&1 | ...` 退出码误报 1；PowerShell 7 已修复。此处保持与 -Command 语义一致的同时过滤误报。
const WINDOWS_PS51_EXIT_SUFFIX: &str = "\n;\nif ($?) { exit 0 }\nif (($LASTEXITCODE -eq 0) -and (\"$($Error[0].FullyQualifiedErrorId)\" -like \"NativeCommandError*\")) { exit 0 }\nif ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }\nexit 1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    Bash,
    Sh,
    Pwsh,
    #[serde(rename = "powershell")]
    PowerShell,
    Cmd,
}

impl ShellKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Sh => "sh",
            Self::Pwsh => "pwsh",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellSpec {
    pub kind: ShellKind,
    pub program: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellEnvironment {
    pub os: String,
    pub arch: String,
    pub host_context: String,
    pub default: ShellSpec,
    pub available: Vec<ShellSpec>,
    pub selection_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_override: Option<String>,
}

impl ShellEnvironment {
    /// Concise single-line environment summary for system prompts and diagnostics.
    pub fn prompt_line(&self) -> String {
        let others: Vec<&str> = self
            .available
            .iter()
            .filter(|s| s.kind != self.default.kind)
            .map(|s| s.kind.id())
            .collect();
        if others.is_empty() {
            format!(
                "{}/{} · default shell: {} (`{}`)",
                self.os,
                self.arch,
                self.default.label,
                self.default.kind.id()
            )
        } else {
            format!(
                "{}/{} · default shell: {} (`{}`); available: {} (`bash` supports `shell` override)",
                self.os,
                self.arch,
                self.default.label,
                self.default.kind.id(),
                others.join(", ")
            )
        }
    }
}

fn encode_powershell_script(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

impl ShellSpec {
    pub fn id(&self) -> &'static str {
        self.kind.id()
    }

    pub fn build_command(&self, script: &str) -> (String, Vec<String>) {
        match self.kind {
            ShellKind::Bash | ShellKind::Sh => {
                (self.program.clone(), vec!["-c".into(), script.into()])
            }
            ShellKind::Pwsh | ShellKind::PowerShell => {
                let suffix = if self.kind == ShellKind::PowerShell && !script.ends_with('`') {
                    WINDOWS_PS51_EXIT_SUFFIX
                } else {
                    ""
                };
                let encoded = encode_powershell_script(&format!("{UTF8_PS_PREFIX}{script}{suffix}"));
                let mut args = vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                ];
                if self.kind == ShellKind::PowerShell {
                    args.extend(["-ExecutionPolicy".into(), "Bypass".into()]);
                }
                args.extend(["-EncodedCommand".into(), encoded]);
                (self.program.clone(), args)
            }
            ShellKind::Cmd => (
                self.program.clone(),
                vec!["/d".into(), "/s".into(), "/c".into(), script.into()],
            ),
        }
    }

    #[cfg(windows)]
    pub fn build_warm_loop(&self) -> (String, Vec<String>) {
        let script = concat!(
            "try { [Console]::InputEncoding=[System.Text.UTF8Encoding]::new($false); ",
            "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); ",
            "$OutputEncoding=[Console]::OutputEncoding; ",
            "if ($PSStyle) { $PSStyle.OutputRendering = 'PlainText' } } catch {}; ",
            "$env:NO_COLOR='1'; ",
            "Remove-Item Alias:curl, Alias:wget -ErrorAction SilentlyContinue\n",
            "while ($null -ne ($__zi_ln = [Console]::In.ReadLine())) {\n",
            "  if ($__zi_ln -eq '') { continue }\n",
            "  $__zi_p = $__zi_ln.Split('|', 3)\n",
            "  $__zi_n = $__zi_p[0]\n",
            "  Set-Location -LiteralPath ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($__zi_p[1])))\n",
            "  $__zi_src = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($__zi_p[2]))\n",
            "  $global:LASTEXITCODE = 0\n",
            "  $Error.Clear()\n",
            "  try {\n",
            "    & ([ScriptBlock]::Create($__zi_src))\n",
            "    $__zi_rc = if ($?) { 0 } elseif (($LASTEXITCODE -eq 0) -and (\"$($Error[0].FullyQualifiedErrorId)\" -like \"NativeCommandError*\")) { 0 } elseif ($LASTEXITCODE -ne 0) { $LASTEXITCODE } else { 1 }\n",
            "  } catch {\n",
            "    [Console]::Error.WriteLine($_)\n",
            "    $__zi_rc = if ($LASTEXITCODE -ne 0) { $LASTEXITCODE } else { 1 }\n",
            "  }\n",
            "  [Console]::Out.Flush()\n",
            "  [Console]::Error.Flush()\n",
            "  [Console]::Error.Write(\"__ZI_E_${__zi_n}__`n\")\n",
            "  [Console]::Error.Flush()\n",
            "  [Console]::Out.Write(\"__ZI_O_${__zi_n}__:$__zi_rc`n\")\n",
            "  [Console]::Out.Flush()\n",
            "}"
        );
        let encoded = encode_powershell_script(script);
        let mut argv = vec!["-NoLogo".into(), "-NoProfile".into(), "-NonInteractive".into()];
        if self.kind == ShellKind::PowerShell {
            argv.push("-ExecutionPolicy".into());
            argv.push("Bypass".into());
        }
        argv.push("-EncodedCommand".into());
        argv.push(encoded);
        (self.program.clone(), argv)
    }

    pub fn build_interactive(&self) -> (String, Vec<String>) {
        match self.kind {
            ShellKind::Bash | ShellKind::Sh => (self.program.clone(), Vec::new()),
            ShellKind::Pwsh | ShellKind::PowerShell => (
                self.program.clone(),
                vec!["-NoLogo".into(), "-NoProfile".into()],
            ),
            ShellKind::Cmd => (self.program.clone(), Vec::new()),
        }
    }

    /// Shell 专用 UTF-8 环境变量（防止 Git Bash 与 Windows 原生 CLI 混跑乱码）。
    pub fn env_defaults(&self) -> &'static [(&'static str, &'static str)] {
        match self.kind {
            ShellKind::Bash | ShellKind::Sh => &[
                ("LANG", "C.UTF-8"),
                ("LC_ALL", "C.UTF-8"),
                ("PYTHONUTF8", "1"),
                ("NO_COLOR", "1"),
            ],
            ShellKind::Pwsh | ShellKind::PowerShell | ShellKind::Cmd => {
                &[("PYTHONUTF8", "1"), ("NO_COLOR", "1")]
            }
        }
    }
}

fn shell_pref_path() -> Option<PathBuf> {
    if cfg!(test) || std::env::var_os("ZIAGENT_DISABLE_SHELL_PERSIST").is_some() {
        return None;
    }
    ziagent_core::paths::resolve_local_dir(None).map(|d| d.join("preferred_shell"))
}

struct EnvState {
    override_req: Option<String>,
    cached: Option<(Option<std::ffi::OsString>, ShellEnvironment)>,
}

fn env_state() -> &'static RwLock<EnvState> {
    static STATE: OnceLock<RwLock<EnvState>> = OnceLock::new();
    STATE.get_or_init(|| {
        let initial = shell_pref_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
        RwLock::new(EnvState {
            override_req: initial,
            cached: None,
        })
    })
}

fn probed_shells() -> &'static Vec<ShellSpec> {
    static PROBED: OnceLock<Vec<ShellSpec>> = OnceLock::new();
    PROBED.get_or_init(probe_available_shells)
}

/// 允许用户或设置界面动态切换默认 Shell（传 None 或 `"auto"` 恢复环境自动探测）。
pub fn set_preferred_shell(requested: Option<&str>) -> Result<ShellEnvironment, ToolExecutionError> {
    let cleaned = requested
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
    if let Some(raw) = cleaned {
        let _ = resolve_shell_explicit(raw)?;
    }
    let mut guard = env_state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.override_req = cleaned.map(str::to_owned);
    guard.cached = None;
    drop(guard);
    if let Some(path) = shell_pref_path() {
        if let Some(val) = cleaned {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, val);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(shell_environment())
}

pub fn shell_environment() -> ShellEnvironment {
    let custom_env = std::env::var_os("ZIAGENT_SHELL").filter(|v| !v.is_empty());
    {
        let guard = env_state()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((ref cached_env, ref env)) = guard.cached
            && cached_env == &custom_env
        {
            return env.clone();
        }
    }
    let available = probed_shells().clone();
    let host_context = detect_host_context().to_owned();
    let mut guard = env_state()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let override_req = guard.override_req.clone();
    let (default, selection_reason, user_override) = if let Some(req) = override_req
        && let Ok(spec) = resolve_shell_explicit(&req)
    {
        (spec, format!("User override: {req}"), Some(req))
    } else if let Some(custom) = custom_env.as_ref().and_then(|v| {
        let s = v.to_string_lossy().into_owned();
        resolve_shell_explicit(&s).ok().map(|spec| (spec, s))
    }) {
        (
            custom.0,
            format!("ZIAGENT_SHELL override: {}", custom.1),
            Some(custom.1),
        )
    } else {
        let (spec, reason) = select_default_from_env(&available, &host_context);
        (spec, reason, None)
    };
    let built = ShellEnvironment {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        host_context,
        default,
        available,
        selection_reason,
        user_override,
    };
    guard.cached = Some((custom_env, built.clone()));
    built
}

/// macOS `.app` 脱离终端启动时单次有界（≤2s）捕获登录壳 `PATH` 并合并当前环境，根治找不到 Homebrew/Cargo/Python 的问题。
#[cfg(target_os = "macos")]
pub fn macos_login_path() -> Option<&'static str> {
    static LOGIN_PATH: OnceLock<Option<String>> = OnceLock::new();
    LOGIN_PATH
        .get_or_init(|| {
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/bin/zsh".to_owned());
            let mut child = std::process::Command::new(&shell)
                .args(["-l", "-c", "printf %s \"$PATH\""])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => break,
                    Ok(Some(_)) | Err(_) => return None,
                    Ok(None) if std::time::Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
            let out = child.wait_with_output().ok()?;
            let captured = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if captured.is_empty() {
                return None;
            }
            let mut merged: Vec<String> = Vec::new();
            for src in [captured.as_str(), &std::env::var("PATH").unwrap_or_default()] {
                for entry in src.split(':').filter(|e| !e.is_empty()) {
                    if !merged.iter().any(|m| m == entry) {
                        merged.push(entry.to_owned());
                    }
                }
            }
            (!merged.is_empty()).then(|| merged.join(":"))
        })
        .as_deref()
}

#[cfg(not(target_os = "macos"))]
pub fn macos_login_path() -> Option<&'static str> {
    None
}

pub fn default_shell() -> ShellSpec {
    shell_environment().default
}

pub fn resolve_shell(requested: Option<&str>) -> Result<ShellSpec, ToolExecutionError> {
    let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_shell());
    };
    if raw.eq_ignore_ascii_case("auto") {
        return Ok(default_shell());
    }
    resolve_shell_explicit(raw)
}

fn resolve_shell_explicit(raw: &str) -> Result<ShellSpec, ToolExecutionError> {
    #[cfg(windows)]
    {
        if raw.eq_ignore_ascii_case("bash") || raw.eq_ignore_ascii_case("git-bash") {
            return find_windows_bash().ok_or_else(|| {
                ToolExecutionError::invalid_args("Git Bash or bash.exe not found")
            });
        }
        if raw.eq_ignore_ascii_case("pwsh") {
            return match probe_windows_pwsh() {
                PwshProbe::Available(spec) => Ok(spec.clone()),
                PwshProbe::Blocked { path, reason } => Err(ToolExecutionError::invalid_args(
                    format!("pwsh.exe at {path} is blocked in this token: {reason}"),
                )),
                PwshProbe::Missing => {
                    Err(ToolExecutionError::invalid_args("pwsh.exe (PowerShell 7+) not found"))
                }
            };
        }
        if raw.eq_ignore_ascii_case("powershell") || raw.eq_ignore_ascii_case("ps") {
            return Ok(find_windows_powershell());
        }
        if raw.eq_ignore_ascii_case("cmd") || raw.eq_ignore_ascii_case("cmd.exe") {
            return Ok(ShellSpec {
                kind: ShellKind::Cmd,
                program: "cmd.exe".into(),
                label: "cmd.exe".into(),
            });
        }
        if let Some(resolved) = resolve_explicit_path(raw) {
            return Ok(classify_shell_path(&resolved));
        }
        Err(ToolExecutionError::invalid_args(format!(
            "unknown or missing shell: {raw}"
        )))
    }
    #[cfg(not(windows))]
    {
        if raw.eq_ignore_ascii_case("bash") {
            return find_unix_bash()
                .ok_or_else(|| ToolExecutionError::invalid_args("bash not found"));
        }
        if raw.eq_ignore_ascii_case("sh") {
            return Ok(ShellSpec {
                kind: ShellKind::Sh,
                program: "sh".into(),
                label: "sh".into(),
            });
        }
        if raw.eq_ignore_ascii_case("pwsh") {
            return find_on_path("pwsh")
                .map(|p| ShellSpec {
                    kind: ShellKind::Pwsh,
                    program: p.to_string_lossy().into_owned(),
                    label: "PowerShell 7 (pwsh)".into(),
                })
                .ok_or_else(|| ToolExecutionError::invalid_args("pwsh not found"));
        }
        if let Some(resolved) = resolve_explicit_path(raw) {
            return Ok(classify_shell_path(&resolved));
        }
        Err(ToolExecutionError::invalid_args(format!(
            "unknown or missing shell: {raw}"
        )))
    }
}

fn detect_host_context() -> &'static str {
    #[cfg(windows)]
    {
        if std::env::var_os("MSYSTEM").is_some() {
            return "msys2/git-bash";
        }
        if std::env::var_os("WSL_DISTRO_NAME").is_some() {
            return "wsl";
        }
        if std::env::var_os("PSModulePath").is_some()
            && std::env::var_os("WT_SESSION").is_some()
        {
            return "windows-terminal";
        }
        "windows-native"
    }
    #[cfg(not(windows))]
    {
        if std::env::var_os("WSL_DISTRO_NAME").is_some() {
            return "wsl";
        }
        "unix"
    }
}

fn select_default_from_env(available: &[ShellSpec], host_context: &str) -> (ShellSpec, String) {
    #[cfg(windows)]
    {
        if host_context == "msys2/git-bash"
            && let Some(bash) = available.iter().find(|s| s.kind == ShellKind::Bash)
        {
            return (bash.clone(), "Detected Git Bash / MSYS2 host".into());
        }
        if let Some(pwsh) = available.iter().find(|s| s.kind == ShellKind::Pwsh) {
            return (
                pwsh.clone(),
                "Preferred PowerShell 7 (pwsh) on native Windows".into(),
            );
        }
        if let Some(ps) = available.iter().find(|s| s.kind == ShellKind::PowerShell) {
            let reason = match probe_windows_pwsh() {
                PwshProbe::Blocked { reason, .. } => format!(
                    "Using Windows PowerShell 5.1 (Store PowerShell 7 alias blocked: {reason})"
                ),
                _ => "Using Windows PowerShell 5.1 on native Windows".into(),
            };
            return (ps.clone(), reason);
        }
        if let Some(bash) = available.iter().find(|s| s.kind == ShellKind::Bash) {
            return (bash.clone(), "Fallback to Git Bash".into());
        }
        (
            ShellSpec {
                kind: ShellKind::Cmd,
                program: "cmd.exe".into(),
                label: "cmd.exe".into(),
            },
            "Fallback to cmd.exe".into(),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = host_context;
        if let Some(bash) = available.iter().find(|s| s.kind == ShellKind::Bash) {
            return (bash.clone(), "Default bash on Unix".into());
        }
        (
            ShellSpec {
                kind: ShellKind::Sh,
                program: "sh".into(),
                label: "sh".into(),
            },
            "Fallback to POSIX sh".into(),
        )
    }
}

fn probe_available_shells() -> Vec<ShellSpec> {
    let mut list = Vec::new();
    #[cfg(windows)]
    {
        if let Some(pwsh) = find_windows_pwsh() {
            list.push(pwsh);
        }
        let ps = find_windows_powershell();
        if path_exists(Path::new(&ps.program)) || find_on_path("powershell.exe").is_some() {
            list.push(ps);
        }
        if let Some(bash) = find_windows_bash() {
            list.push(bash);
        }
        list.push(ShellSpec {
            kind: ShellKind::Cmd,
            program: "cmd.exe".into(),
            label: "cmd.exe".into(),
        });
    }
    #[cfg(not(windows))]
    {
        if let Some(bash) = find_unix_bash() {
            list.push(bash);
        }
        list.push(ShellSpec {
            kind: ShellKind::Sh,
            program: "sh".into(),
            label: "sh".into(),
        });
        if let Some(pwsh) = find_on_path("pwsh") {
            list.push(ShellSpec {
                kind: ShellKind::Pwsh,
                program: pwsh.to_string_lossy().into_owned(),
                label: "PowerShell 7 (pwsh)".into(),
            });
        }
    }
    list
}

#[cfg(not(windows))]
fn find_unix_bash() -> Option<ShellSpec> {
    if path_exists(Path::new("/bin/bash")) {
        return Some(ShellSpec {
            kind: ShellKind::Bash,
            program: "/bin/bash".into(),
            label: "bash".into(),
        });
    }
    find_on_path("bash").map(|p| ShellSpec {
        kind: ShellKind::Bash,
        program: p.to_string_lossy().into_owned(),
        label: "bash".into(),
    })
}

#[cfg(windows)]
fn find_windows_powershell() -> ShellSpec {
    if let Some(on_path) = find_on_path("powershell.exe") {
        return ShellSpec {
            kind: ShellKind::PowerShell,
            program: on_path.to_string_lossy().into_owned(),
            label: "Windows PowerShell 5.1".into(),
        };
    }
    if let Some(sys_root) = std::env::var_os("SystemRoot") {
        let candidate =
            PathBuf::from(sys_root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        if path_exists(&candidate) {
            return ShellSpec {
                kind: ShellKind::PowerShell,
                program: candidate.to_string_lossy().into_owned(),
                label: "Windows PowerShell 5.1".into(),
            };
        }
    }
    ShellSpec {
        kind: ShellKind::PowerShell,
        program: "powershell.exe".into(),
        label: "Windows PowerShell 5.1".into(),
    }
}

#[cfg(windows)]
fn find_windows_bash() -> Option<ShellSpec> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(env_key) {
            candidates.push(PathBuf::from(base).join("Git\\bin\\bash.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LocalAppData") {
        candidates.push(PathBuf::from(local).join("Programs\\Git\\bin\\bash.exe"));
    }
    for cand in candidates {
        if path_exists(&cand) {
            return Some(ShellSpec {
                kind: ShellKind::Bash,
                program: cand.to_string_lossy().into_owned(),
                label: "Git Bash".into(),
            });
        }
    }
    if let Some(git_bash) = find_git_bash_via_git_var() {
        return Some(ShellSpec {
            kind: ShellKind::Bash,
            program: git_bash.to_string_lossy().into_owned(),
            label: "Git Bash".into(),
        });
    }
    if let Some(path) = find_on_path("bash.exe")
        && !is_legacy_wsl_bash(&path)
    {
        return Some(ShellSpec {
            kind: ShellKind::Bash,
            program: path.to_string_lossy().into_owned(),
            label: "Git Bash".into(),
        });
    }
    None
}

#[cfg(windows)]
fn find_git_bash_via_git_var() -> Option<PathBuf> {
    let git = find_on_path("git.exe")?;
    let mut cmd = std::process::Command::new(&git);
    cmd.args(["var", "GIT_SHELL_PATH"]);
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let shell_str = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let lower = shell_str.replace('/', "\\").to_ascii_lowercase();
    let suffix = "\\usr\\bin\\sh.exe";
    if !lower.ends_with(suffix) {
        return None;
    }
    let prefix_len = shell_str.len() - suffix.len();
    let candidate = PathBuf::from(&shell_str[..prefix_len]).join("bin\\bash.exe");
    path_exists(&candidate).then_some(candidate)
}

#[cfg(windows)]
pub(crate) fn is_legacy_wsl_bash(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    let sys_root = std::env::var("SystemRoot")
        .unwrap_or_else(|_| "C:\\Windows".into())
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    normalized == format!("{sys_root}\\system32\\bash.exe")
        || normalized == format!("{sys_root}\\sysnative\\bash.exe")
}

#[cfg(windows)]
pub(crate) fn is_windows_apps_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    normalized.contains("\\windowsapps\\")
}

#[cfg(windows)]
enum PwshProbe {
    Available(ShellSpec),
    Blocked { path: String, reason: String },
    Missing,
}

#[cfg(windows)]
fn spawn_probe_pwsh(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(path)
        .args(["--version"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(2000);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("exit {status}")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(15)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("version probe timed out".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(windows)]
pub(crate) fn windows_pwsh_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::<String>::new();
    let mut push_unique = |p: PathBuf| {
        let key = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
        if seen.insert(key) {
            out.push(p);
        }
    };
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(env_key) {
            for sub in ["PowerShell\\7\\pwsh.exe", "PowerShell\\7-preview\\pwsh.exe"] {
                push_unique(PathBuf::from(&pf).join(sub));
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        push_unique(PathBuf::from(&local).join("Microsoft\\powershell\\pwsh.exe"));
    }
    if let Some(home) = ziagent_core::paths::user_home_dir() {
        push_unique(home.join(".dotnet\\tools\\pwsh.exe"));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() && !is_windows_apps_path(&dir.join("pwsh.exe")) {
                push_unique(dir.join("pwsh.exe"));
            }
        }
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let apps_dir = PathBuf::from(&pf).join("WindowsApps");
        if let Ok(entries) = std::fs::read_dir(&apps_dir) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase().starts_with("microsoft.powershell_"))
                })
                .collect();
            dirs.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
            for dir in dirs {
                push_unique(dir.join("pwsh.exe"));
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("pwsh.exe");
            if !dir.as_os_str().is_empty() && is_windows_apps_path(&cand) {
                push_unique(cand);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        push_unique(PathBuf::from(&local).join("Microsoft\\WindowsApps\\pwsh.exe"));
    }
    out
}

#[cfg(windows)]
fn probe_windows_pwsh() -> &'static PwshProbe {
    static PROBE: OnceLock<PwshProbe> = OnceLock::new();
    PROBE.get_or_init(|| {
        let mut first_blocked: Option<(String, String)> = None;
        for cand in windows_pwsh_candidates() {
            if !path_exists(&cand) {
                continue;
            }
            match spawn_probe_pwsh(&cand) {
                Ok(()) => {
                    return PwshProbe::Available(ShellSpec {
                        kind: ShellKind::Pwsh,
                        program: cand.to_string_lossy().into_owned(),
                        label: "PowerShell 7 (pwsh)".into(),
                    });
                }
                Err(reason) => {
                    if first_blocked.is_none() {
                        first_blocked = Some((cand.to_string_lossy().into_owned(), reason));
                    }
                }
            }
        }
        match first_blocked {
            Some((path, reason)) => PwshProbe::Blocked { path, reason },
            None => PwshProbe::Missing,
        }
    })
}

#[cfg(windows)]
fn find_windows_pwsh() -> Option<ShellSpec> {
    match probe_windows_pwsh() {
        PwshProbe::Available(spec) => Some(spec.clone()),
        _ => None,
    }
}

fn classify_shell_path(path: &Path) -> ShellSpec {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (kind, label) = if name.starts_with("pwsh") {
        (ShellKind::Pwsh, "PowerShell 7 (pwsh)")
    } else if name.starts_with("powershell") {
        (ShellKind::PowerShell, "Windows PowerShell 5.1")
    } else if name.starts_with("cmd") {
        (ShellKind::Cmd, "cmd.exe")
    } else if name == "sh" || name == "sh.exe" {
        (ShellKind::Sh, "sh")
    } else {
        (ShellKind::Bash, "bash")
    };
    ShellSpec {
        kind,
        program: path.to_string_lossy().into_owned(),
        label: label.into(),
    }
}

fn resolve_explicit_path(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw);
    if path.components().count() > 1 || path.is_absolute() {
        return path_exists(path).then(|| path.to_path_buf());
    }
    find_on_path(raw)
}

fn path_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn find_on_path(executable: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(executable);
        if path_exists(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        if !executable.to_ascii_lowercase().ends_with(".exe") {
            let exe = dir.join(format!("{executable}.exe"));
            if path_exists(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

/// 对纯外部原生命令跳过 Shell 冷启动，直接拆分为 `(program, args)`（含元字符/变量/内建命令则返回 None）。
pub fn try_direct_command(
    command: &str,
    cwd: &Path,
    shell: &ShellSpec,
    env_delta: &std::collections::BTreeMap<String, Option<String>>,
) -> Option<(String, Vec<String>)> {
    if env_delta.keys().any(|k| k.eq_ignore_ascii_case("PATH"))
        || command.contains(['\r', '\n', '\0'])
    {
        return None;
    }
    let is_posix = matches!(shell.kind, ShellKind::Bash | ShellKind::Sh);
    let tokens = split_direct_tokens(command, shell.kind != ShellKind::Cmd, !is_posix)?;
    let (prog, rest) = tokens.split_first()?;
    if prog.contains('=') {
        return None;
    }
    let stem = prog.rsplit(['/', '\\']).next().unwrap_or(prog);
    let bare = stem
        .strip_suffix(".exe")
        .or_else(|| stem.strip_suffix(".EXE"))
        .unwrap_or(stem)
        .to_ascii_lowercase();
    if matches!(
        bare.as_str(),
        "cd" | "chdir" | "pushd" | "popd" | "echo" | "printf" | "pwd" | "ls" | "dir"
            | "cat" | "type" | "more" | "cp" | "copy" | "mv" | "move" | "rm" | "del"
            | "erase" | "mkdir" | "md" | "rmdir" | "rd" | "touch" | "which" | "where"
            | "kill" | "ps" | "sleep" | "clear" | "cls" | "set" | "export" | "unset"
            | "env" | "exit" | "return" | "true" | "false" | "alias" | "test" | "["
            | "source" | "." | "start" | "open" | "invoke" | "select" | "sort" | "find"
            | "tee" | "time" | "read" | "write" | "command" | "exec" | "eval" | "help"
            | "man" | "whereis" | "curl" | "wget" | "cmd" | "pwsh" | "powershell" | "bash" | "sh"
    ) {
        return None;
    }
    let exe = find_direct_binary(prog, cwd)?;
    Some((exe.to_string_lossy().into_owned(), rest.to_vec()))
}

fn split_direct_tokens(
    s: &str,
    allow_single_quotes: bool,
    allow_unquoted_backslash: bool,
) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch == ' ' || ch == '\t' {
            chars.next();
            continue;
        }
        let mut tok = String::new();
        while let Some(&c) = chars.peek() {
            if c == ' ' || c == '\t' {
                break;
            }
            if c == '\'' && allow_single_quotes {
                chars.next();
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(inner) => tok.push(inner),
                        None => return None,
                    }
                }
            } else if c == '"' {
                chars.next();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('$' | '`' | '%') => return None,
                        Some('\\') if matches!(chars.peek(), Some('"' | '\\')) => return None,
                        Some(inner) => tok.push(inner),
                        None => return None,
                    }
                }
            } else if c.is_ascii_alphanumeric()
                || matches!(c, '_' | '-' | '.' | '/' | ':' | '+' | '=')
                || (c == '\\' && allow_unquoted_backslash)
            {
                tok.push(c);
                chars.next();
            } else {
                return None;
            }
        }
        tokens.push(tok);
    }
    (!tokens.is_empty()).then_some(tokens)
}

fn lookup_in_path_cached(prog: &str, path_var: &std::ffi::OsStr) -> Option<PathBuf> {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<(OsString, HashMap<String, Option<PathBuf>>)>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new((OsString::new(), HashMap::new())));
    let key = {
        #[cfg(windows)]
        {
            prog.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            prog.to_owned()
        }
    };
    if let Ok(guard) = lock.lock()
        && guard.0 == path_var
        && let Some(hit) = guard.1.get(&key)
        && hit.as_ref().is_none_or(|p| p.is_file())
    {
        return hit.clone();
    }
    #[cfg(windows)]
    let found = std::env::split_paths(path_var)
        .filter(|dir| !dir.as_os_str().is_empty() && !is_windows_apps_path(&dir.join(prog)))
        .find_map(|dir| resolve_windows_direct_exe(&dir.join(prog)));
    #[cfg(not(windows))]
    let found = std::env::split_paths(path_var)
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join(prog))
        .find(|p| is_unix_executable(p));
    if let Ok(mut guard) = lock.lock() {
        if guard.0 != path_var {
            guard.0 = path_var.to_os_string();
            guard.1.clear();
        } else if guard.1.len() >= 256 {
            guard.1.clear();
        }
        guard.1.insert(key, found.clone());
    }
    found
}

#[cfg(windows)]
fn resolve_windows_direct_exe(p: &Path) -> Option<PathBuf> {
    let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if matches!(ext.as_deref(), Some("exe" | "com")) && p.is_file() {
        return Some(p.to_path_buf());
    }
    if ext.is_none() {
        for e in ["com", "exe", "bat", "cmd", "ps1"] {
            let c = p.with_extension(e);
            if c.is_file() {
                return matches!(e, "com" | "exe").then_some(c);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn is_unix_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

fn find_direct_binary(prog: &str, cwd: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if prog.contains(['/', '\\']) {
            let p = if Path::new(prog).is_absolute() {
                PathBuf::from(prog)
            } else {
                cwd.join(prog)
            };
            return resolve_windows_direct_exe(&p);
        }
        if ["com", "exe", "bat", "cmd", "ps1"]
            .into_iter()
            .any(|e| cwd.join(prog).with_extension(e).is_file())
        {
            return None;
        }
        let path_var = std::env::var_os("PATH")?;
        lookup_in_path_cached(prog, &path_var)
    }
    #[cfg(not(windows))]
    {
        if prog.contains('/') {
            let p = if Path::new(prog).is_absolute() {
                PathBuf::from(prog)
            } else {
                cwd.join(prog)
            };
            return is_unix_executable(&p).then_some(p);
        }
        let path_var = std::env::var_os("PATH")?;
        lookup_in_path_cached(prog, &path_var)
    }
}
