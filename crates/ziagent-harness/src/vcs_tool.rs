//! 轻量化原生延迟 `vcs` 能力：基于本机 `git --no-optional-locks` 提供结构化只读仓库观测，
//! 零 `gix` 二进制膨胀、零 Windows NTFS 大仓退化，且严禁选项注入（拒绝 `-` 开头路径/引用）。

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::message::ToolName;
use ziagent_core::tool::{
    DynamicTool, MachineValue, Scope, ToolContext, ToolExecutionError, ToolOutput, Touches,
    args_schema,
};
use ziagent_runtime::prelude::*;

use crate::capabilities::{Capabilities, CapabilityDescriptor};
use crate::extensions::RuntimePaths;

const MAX_VCS_OUTPUT_BYTES: usize = 128 * 1024;
const VCS_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct VcsArgs {
    /// Action: status (default), diff, log, show, changed_files, or branch.
    #[serde(default)]
    action: Option<String>,
    /// Optional target repository directory (defaults to current workspace).
    #[serde(default)]
    cwd: Option<String>,
    /// Optional path filter inside the repository (must not start with `-`).
    #[serde(default)]
    path: Option<String>,
    /// Optional git revision / commit / range (e.g. `HEAD~3..HEAD` or `abc1234`, must not start with `-`).
    #[serde(default)]
    rev: Option<String>,
    /// Include staged changes for `diff` (default false = working tree).
    #[serde(default)]
    staged: bool,
    /// Return only `--stat` summary for `diff` / `show`.
    #[serde(default)]
    stat_only: bool,
    /// Max commits for `log` (1-50, default 10).
    #[serde(default)]
    #[schemars(range(min = 1, max = 50))]
    limit: Option<usize>,
}

pub fn install(rt: &mut Runtime) {
    let workspace = rt.store.resource::<RuntimePaths>().workspace.clone();
    let tool = DynamicTool::new_with_context(
        ToolName::new("vcs").expect("static tool name"),
        "Structured read-only Git repository inspection via `git --no-optional-locks` (actions: status, diff, log, show, changed_files, branch). Safe against index locks and option injection; use `bash` for Git mutations.",
        args_schema::<VcsArgs>(),
        move |ctx: &mut ToolContext, raw: Value| {
            let ws = workspace.clone();
            Box::pin(async move { run_vcs(ctx, ws, raw).await })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(true));

    rt.tools.register_dynamic(
        tool,
        crate::native_tools::options("vcs", Touches::Reads(Scope::Anything)),
    );
    rt.store
        .resource_mut::<Capabilities>()
        .register_native(
            CapabilityDescriptor {
                name: "vcs".into(),
                kind: "native".into(),
                description: "Structured read-only Git inspection (status, diff, log, show, changed_files, branch) without index lock contention.".into(),
                source: "ziagent.builtin".into(),
            },
            "vcs".into(),
        );
}

fn safe_git_arg<'a>(val: Option<&'a str>, field: &str) -> Result<Option<&'a str>, ToolExecutionError> {
    let Some(s) = val.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.starts_with('-') || s.contains('\0') {
        return Err(ToolExecutionError::invalid_args(format!(
            "`{field}` must not start with `-` or contain NUL"
        )));
    }
    Ok(Some(s))
}

async fn run_vcs(
    ctx: &mut ToolContext,
    workspace: PathBuf,
    raw: Value,
) -> Result<ToolOutput, ToolExecutionError> {
    let args: VcsArgs = ziagent_core::tool::decode_args(&raw)
        .map_err(|e| ToolExecutionError::invalid_args(format!("invalid vcs args: {e}")))?;
    let action = args.action.as_deref().unwrap_or("status").trim();
    let path_filter = safe_git_arg(args.path.as_deref(), "path")?;
    let rev = safe_git_arg(args.rev.as_deref(), "rev")?;

    let mut argv: Vec<String> = vec![
        "--no-optional-locks".into(),
        "-c".into(),
        "core.quotepath=false".into(),
    ];
    match action {
        "status" => {
            argv.extend(["status".into(), "--porcelain=v1".into(), "-b".into()]);
            if let Some(p) = path_filter {
                argv.push("--".into());
                argv.push(p.into());
            }
        }
        "changed_files" => {
            argv.extend(["diff".into(), "--name-status".into()]);
            if args.staged {
                argv.push("--cached".into());
            }
            if let Some(r) = rev {
                argv.push(r.into());
            }
            if let Some(p) = path_filter {
                argv.push("--".into());
                argv.push(p.into());
            }
        }
        "diff" => {
            argv.push("diff".into());
            if args.staged {
                argv.push("--cached".into());
            }
            if args.stat_only {
                argv.push("--stat".into());
            }
            if let Some(r) = rev {
                argv.push(r.into());
            }
            if let Some(p) = path_filter {
                argv.push("--".into());
                argv.push(p.into());
            }
        }
        "log" => {
            let n = args.limit.unwrap_or(10).clamp(1, 50);
            argv.extend([
                "log".into(),
                format!("-n{n}"),
                "--format=%h\t%ad\t%an\t%s".into(),
                "--date=short".into(),
            ]);
            if let Some(r) = rev {
                argv.push(r.into());
            }
            if let Some(p) = path_filter {
                argv.push("--".into());
                argv.push(p.into());
            }
        }
        "show" => {
            let target = rev.unwrap_or("HEAD");
            argv.push("show".into());
            if args.stat_only {
                argv.push("--stat".into());
            }
            argv.push(target.into());
            if let Some(p) = path_filter {
                argv.push("--".into());
                argv.push(p.into());
            }
        }
        "branch" => {
            argv.extend(["branch".into(), "--list".into(), "-vv".into()]);
        }
        other => {
            return Err(ToolExecutionError::invalid_args(format!(
                "unsupported vcs action `{other}`; expected status/diff/log/show/changed_files/branch"
            )));
        }
    }

    let repo_dir = match args.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw_cwd) => {
            let candidate = PathBuf::from(raw_cwd);
            let resolved = if candidate.is_absolute() {
                candidate
            } else {
                workspace.join(candidate)
            };
            if !resolved.is_dir() {
                return Err(ToolExecutionError::invalid_args(format!(
                    "vcs `cwd` is not a readable directory: {}",
                    ziagent_tools::clean_path_str(&resolved.display().to_string())
                )));
            }
            resolved
        }
        None => workspace,
    };

    let mut cmd = tokio::process::Command::new("git");
    cmd.args(&argv)
        .current_dir(&repo_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let output = tokio::time::timeout(VCS_TIMEOUT, cmd.output())
        .await
        .map_err(|_| ToolExecutionError::timeout("git command timed out after 15s"))?
        .map_err(|e| ToolExecutionError::other(format!("failed to execute git: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(ToolExecutionError::other(if stderr.is_empty() {
            format!("git {action} exited with {}", output.status)
        } else {
            stderr
        }));
    }

    let raw_text = String::from_utf8_lossy(&output.stdout).into_owned();
    let total_bytes = raw_text.len();
    let truncated = total_bytes > MAX_VCS_OUTPUT_BYTES;
    let body = if truncated {
        let mut end = MAX_VCS_OUTPUT_BYTES;
        while end > 0 && !raw_text.is_char_boundary(end) {
            end -= 1;
        }
        format!(
            "{}\n… [truncated {} of {} bytes; narrow with `path` or `stat_only: true`]",
            &raw_text[..end],
            total_bytes - end,
            total_bytes
        )
    } else {
        raw_text
    };

    let payload = match action {
        "status" => {
            let mut lines = body.lines();
            let branch = lines
                .next()
                .and_then(|l| l.strip_prefix("## "))
                .unwrap_or("")
                .to_owned();
            let entries: Vec<Value> = lines
                .filter(|l| l.len() >= 3)
                .map(|l| json!({"xy": &l[..2], "path": l[3..].trim()}))
                .collect();
            json!({
                "action": action,
                "branch": branch,
                "clean": entries.is_empty(),
                "entries": entries,
                "truncated": truncated,
            })
        }
        "log" => {
            let commits: Vec<Value> = body
                .lines()
                .filter_map(|l| {
                    let mut parts = l.splitn(4, '\t');
                    Some(json!({
                        "hash": parts.next()?,
                        "date": parts.next()?,
                        "author": parts.next()?,
                        "subject": parts.next().unwrap_or(""),
                    }))
                })
                .collect();
            json!({"action": action, "commits": commits, "truncated": truncated})
        }
        _ => json!({
            "action": action,
            "output": body,
            "bytes": total_bytes,
            "truncated": truncated,
        }),
    };

    let _ = ctx.insert_result(MachineValue(payload.clone()));
    Ok(ToolOutput::json(payload))
}
