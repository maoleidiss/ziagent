//! OpenCode 兼容替身入口：让 OpenDesign 的 OpenCode 槽位改跑 ZiAgent。
//!
//! OpenDesign 以固定方式拉起 OpenCode 槽位：
//! - `opencode-cli --version` 探活
//! - `opencode-cli models --verbose` 取模型清单（每行一个 `provider/model`）
//! - `opencode-cli run --format json [--dangerously-skip-permissions] --dir <cwd> [-s <session>] [-m <model>]`
//!   并把提示词从 stdin 喂入，stdout 期望 NDJSON 事件流
//!   （`step_start` / `text` / `tool_use` / `step_finish` / `error`）。
//!
//! 本二进制伪装成上述 CLI，内部直接使用 SessionManager 在进程内开 ZiAgent 会话、
//! 提交提示词，再把会话视图增量翻译成 OpenCode 的 NDJSON 事件后退出。
//! 会话目录落在 `~/.ziagent/opencode-shim/sessions/<name>`，
//! OpenDesign 回传的 `-s <name>` 即该目录名，用于跨次续接同一会话。
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use ziagent_server::daemon::{user_home_dir, OpenSessionParams, SessionManager};
use ziagent_server::protocol::{
    ClientKind, ClientProfile, Command, CommandRequest, DisplayItem, InputMode, ModelConfig,
};
use ziagent_server::worker::View;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const VERSION_LINE: &str = "ziagent-opencode 0.1.0";

fn main() {
    ziagent_provider::ensure_tls_provider();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = real_main(&args);
    std::process::exit(code);
}

fn real_main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => {
            print_top_help();
            2
        }
        Some("--version" | "-v" | "version") => {
            println!("{VERSION_LINE}");
            0
        }
        Some("--help" | "-h" | "help") => {
            print_top_help();
            0
        }
        Some("models") => cmd_models(&args[1..]),
        Some("run") => {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(1024 * 1024)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    eprintln!("ziagent-opencode: 运行时启动失败: {err}");
                    return 1;
                }
            };
            rt.block_on(cmd_run(&args[1..]))
        }
        Some(other) => {
            eprintln!("ziagent-opencode: 未知子命令 {other:?}（支持 --version / models / run / --help）");
            2
        }
    }
}

fn print_top_help() {
    println!("ziagent-opencode — ZiAgent 的 OpenCode 兼容替身入口");
    println!("用法: ziagent-opencode <子命令>");
    println!("  --version          打印版本");
    println!("  models --verbose   列出可用模型（每行 provider/model）");
    println!("  run [选项] [消息]  执行一轮任务（提示词走 stdin，输出 OpenCode NDJSON 事件）");
}

fn print_run_help() {
    println!("ziagent-opencode run — 在来源目录中以 ZiAgent 会话执行一轮任务");
    println!("选项:");
    println!("  --format <fmt>                  输出格式（接受 json，当前即默认）");
    println!("  --dir <目录>                    工作目录");
    println!("  -m, --model <provider/model>    指定模型");
    println!("  -s, --session <名称>            续接此前会话");
    println!("  --dangerously-skip-permissions  跳过权限确认（本替身始终自动放行）");
}

// ---------------------------------------------------------------- models

fn sanitize_segment(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if !out.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        out.insert(0, 'm');
    }
    out
}

fn emit_model_id(key: &str, _cfg: &ModelConfig) -> String {
    // 以目录键为准保真编号：键含斜杠直接用，否则加 ziagent/ 前缀凑满 provider/model 形状。
    let stripped = key.strip_prefix("configured/").unwrap_or(key);
    if stripped.contains('/') {
        sanitize_segment(stripped)
    } else {
        sanitize_segment(&format!("ziagent/{stripped}"))
    }
}

fn cmd_models(extra: &[String]) -> i32 {
    let verbose = extra.iter().any(|a| a == "--verbose" || a == "-v");
    let cfg = match ModelConfig::load_for_daemon(None) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("ziagent-opencode: 读取模型配置失败: {err}");
            return 1;
        }
    };
    let resolved = match cfg.resolved_models() {
        Ok(map) => map,
        Err(err) => {
            eprintln!("ziagent-opencode: 解析模型目录失败: {err}");
            return 1;
        }
    };
    let mut ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (key, entry) in &resolved {
        let id = emit_model_id(key, entry);
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    // 默认模型排到最前，方便宿主默认选中。
    let default_key = cfg
        .model
        .trim()
        .strip_prefix("configured/")
        .unwrap_or(cfg.model.trim())
        .to_owned();
    if let Some(pos) = ids.iter().position(|id| id == &default_key) {
        let first = ids.remove(pos);
        ids.insert(0, first);
    }
    let mut stdout = std::io::stdout().lock();
    for id in &ids {
        let _ = writeln!(stdout, "{id}");
        if verbose {
            let _ = writeln!(stdout, "{{}}");
        }
    }
    let _ = stdout.flush();
    0
}

/// 把宿主传回的 `provider/model` 解析为 ZiAgent 目录键（`configured/...` 或原键）。
fn resolve_model_override(cfg: &ModelConfig, requested: &str) -> Option<String> {
    let req = requested.trim();
    if req.is_empty() || req == "default" {
        return None;
    }
    let resolved = cfg.resolved_models().ok()?;
    if resolved.contains_key(req) {
        return Some(req.to_owned());
    }
    let stripped = req.strip_prefix("configured/").unwrap_or(req);
    let bare = stripped.strip_prefix("ziagent/").unwrap_or(stripped);
    if resolved.contains_key(bare) {
        return Some(bare.to_owned());
    }
    let prefixed = format!("configured/{bare}");
    if resolved.contains_key(&prefixed) {
        return Some(prefixed);
    }
    if resolved.contains_key(&format!("configured/{stripped}")) {
        return Some(format!("configured/{stripped}"));
    }
    // 按请求模型名精确匹配。
    let mut hit: Option<String> = None;
    for (key, entry) in &resolved {
        if entry.model.trim() == stripped || entry.model.trim() == req {
            if hit.is_some() {
                return None;
            }
            hit = Some(key.clone());
        }
    }
    if hit.is_some() {
        return hit;
    }
    // 按末段模型名匹配（`ziagent/<model>` 之类的合成 id）。
    let last = stripped.rsplit('/').next().unwrap_or(stripped);
    let mut hit: Option<String> = None;
    for (key, entry) in &resolved {
        let key_last = key.strip_prefix("configured/").unwrap_or(key);
        let key_last = key_last.rsplit('/').next().unwrap_or(key_last);
        if entry.model.trim() == last || key_last == last {
            if hit.is_some() {
                return None;
            }
            hit = Some(key.clone());
        }
    }
    if let Some(found) = hit {
        return Some(found);
    }
    eprintln!("ziagent-opencode: 模型 {req:?} 不在 ZiAgent 目录中，使用默认模型");
    None
}

// ---------------------------------------------------------------- run

struct RunOptions {
    dir: Option<PathBuf>,
    model: Option<String>,
    session: Option<String>,
    message_parts: Vec<String>,
    show_help: bool,
}

fn parse_run_args(args: &[String]) -> RunOptions {
    let mut opts = RunOptions {
        dir: None,
        model: None,
        session: None,
        message_parts: Vec::new(),
        show_help: false,
    };
    let mut i = 0;
    let mut positional_only = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if positional_only {
            opts.message_parts.push(args[i].clone());
            i += 1;
            continue;
        }
        match arg {
            "--" => positional_only = true,
            "--help" | "-h" => opts.show_help = true,
            "--format" => i += 1,
            "--dir" => {
                if i + 1 < args.len() {
                    opts.dir = Some(PathBuf::from(&args[i + 1]));
                }
                i += 1;
            }
            "-m" | "--model" => {
                if i + 1 < args.len() {
                    opts.model = Some(args[i + 1].clone());
                }
                i += 1;
            }
            "-s" | "--session" | "--continue" => {
                if i + 1 < args.len() && !args[i + 1].starts_with('-') {
                    opts.session = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--variant" | "--agent" | "--file" | "-f" | "--title" => {
                i += 1;
            }
            "--dangerously-skip-permissions" | "--auto" | "--print-logs" | "--log-level"
            | "--share" | "--password" => {
                if matches!(arg, "--log-level" | "--password") {
                    i += 1;
                }
            }
            _ if arg.starts_with("--dir=") => {
                opts.dir = Some(PathBuf::from(&arg["--dir=".len()..]));
            }
            _ if arg.starts_with("--model=") => {
                opts.model = Some(arg["--model=".len()..].to_owned());
            }
            _ if arg.starts_with("--session=") => {
                opts.session = Some(arg["--session=".len()..].to_owned());
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                // 未知开关：忽略（宿主只传已知集合）。
            }
            _ => opts.message_parts.push(args[i].clone()),
        }
        i += 1;
    }
    opts
}

fn sanitize_session_name(raw: &str) -> Option<String> {
    let name = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_owned();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.chars().any(char::is_control)
    {
        None
    } else {
        Some(name)
    }
}

fn fresh_session_name() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("od-{millis}-{}", std::process::id())
}

fn boundary_floor(text: &str, mut idx: usize) -> usize {
    if idx > text.len() {
        idx = text.len();
    }
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n… [输出过长已截断] …");
    out
}

/// 事件翻译器：把 ZiAgent 视图增量翻译成 OpenCode NDJSON 事件。
struct Translator {
    session_name: String,
    baseline_items: usize,
    emitted_text: String,
    pending_tools: HashSet<String>,
    settled_tools: HashSet<String>,
}

impl Translator {
    fn emit(&self, out: &mut impl Write, value: Value) {
        let _ = writeln!(out, "{value}");
        let _ = out.flush();
    }

    fn step_start(&self, out: &mut impl Write) {
        self.emit(
            out,
            json!({
                "type": "step_start",
                "sessionID": self.session_name,
                "part": {"type": "step-start"},
            }),
        );
    }

    fn error(&self, out: &mut impl Write, message: &str) {
        self.emit(
            out,
            json!({
                "type": "error",
                "sessionID": self.session_name,
                "error": {"message": message},
            }),
        );
    }

    fn step_finish(&self, out: &mut impl Write) {
        self.emit(
            out,
            json!({
                "type": "step_finish",
                "sessionID": self.session_name,
                "part": {"type": "step-finish", "reason": "stop", "cost": 0},
            }),
        );
    }

    fn cumulative_text(&self, view: &View) -> String {
        let mut text = String::new();
        for item in view.session.items.iter().skip(self.baseline_items) {
            if let DisplayItem::Assistant { text: t, .. } = item {
                text.push_str(t);
            }
        }
        let partial = &view.session.partial_text;
        if !partial.is_empty() && !text.ends_with(partial.as_str()) {
            text.push_str(partial);
        }
        text
    }

    /// 返回本帧新增的助手文本字符数（用于“确有输出”判定）。
    fn feed_text(&mut self, out: &mut impl Write, view: &View) -> usize {
        let cum = self.cumulative_text(view);
        if cum.len() <= self.emitted_text.len() {
            return 0;
        }
        let start = if cum.starts_with(self.emitted_text.as_str()) {
            self.emitted_text.len()
        } else {
            boundary_floor(&cum, self.emitted_text.len())
        };
        let delta = &cum[start..];
        if delta.is_empty() {
            self.emitted_text = cum;
            return 0;
        }
        let produced = delta.chars().count();
        self.emit(
            out,
            json!({
                "type": "text",
                "sessionID": self.session_name,
                "part": {"type": "text", "text": delta},
            }),
        );
        self.emitted_text = cum;
        produced
    }

    fn feed_tools(&mut self, out: &mut impl Write, view: &View) {
        for item in &view.session.active_tools {
            if let DisplayItem::Tool {
                call_id,
                name,
                arguments,
                ..
            } = item
            {
                if self.pending_tools.insert(call_id.clone()) {
                    self.emit(
                        out,
                        json!({
                            "type": "tool_use",
                            "sessionID": self.session_name,
                            "part": {
                                "type": "tool",
                                "tool": name,
                                "callID": call_id,
                                "state": {"status": "running", "input": arguments},
                            },
                        }),
                    );
                }
            }
        }
        for item in view.session.items.iter().skip(self.baseline_items) {
            if let DisplayItem::Tool {
                call_id,
                name,
                arguments,
                result: Some(result),
                is_error,
                ..
            } = item
            {
                if self.settled_tools.insert(call_id.clone()) {
                    self.pending_tools.remove(call_id);
                    self.emit(
                        out,
                        json!({
                            "type": "tool_use",
                            "sessionID": self.session_name,
                            "part": {
                                "type": "tool",
                                "tool": name,
                                "callID": call_id,
                                "state": {
                                    "status": if *is_error { "error" } else { "completed" },
                                    "input": arguments,
                                    "output": truncate_chars(result, 32_000),
                                },
                            },
                        }),
                    );
                }
            }
        }
    }

    fn feed(&mut self, out: &mut impl Write, view: &View) -> usize {
        let produced = self.feed_text(out, view);
        self.feed_tools(out, view);
        produced
    }
}

fn is_idle(view: &View) -> bool {
    !view.closed
        && !view.session.busy
        && view.session.partial_text.is_empty()
        && view.session.partial_reasoning_summary.is_empty()
        && view.session.active_tools.is_empty()
        && view.session.pending_question.is_none()
        && view.session.pending_inputs.is_empty()
        && view.error.is_none()
        && view.failure.is_none()
}

fn view_error_message(view: &View) -> Option<String> {
    if let Some(err) = &view.error {
        return Some(err.clone());
    }
    if let Some(failure) = &view.failure {
        let text = serde_json::to_value(failure)
            .map(|v| v.to_string())
            .unwrap_or_else(|_| format!("{failure:?}"));
        return Some(truncate_chars(&text, 2000));
    }
    None
}

async fn cmd_run(args: &[String]) -> i32 {
    let opts = parse_run_args(args);
    if opts.show_help {
        print_run_help();
        return 0;
    }

    // 提示词来源：位置消息优先，否则读 stdin 至 EOF（OpenDesign 正是如此喂入）。
    let prompt = if !opts.message_parts.is_empty() {
        opts.message_parts.join(" ")
    } else {
        let mut buf = String::new();
        let mut stdin = std::io::stdin().lock();
        // 同步读取：OpenDesign 写完提示词即关闭 stdin，不会长期阻塞。
        match stdin.read_to_string(&mut buf) {
            Ok(_) => buf,
            Err(err) => {
                eprintln!("ziagent-opencode: 读取 stdin 失败: {err}");
                return 1;
            }
        }
    };
    if prompt.trim().is_empty() {
        eprintln!("ziagent-opencode: 提示词为空");
        return 1;
    }

    let workspace = opts
        .dir
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    let home = match user_home_dir() {
        Ok(h) => h,
        Err(_) => {
            eprintln!("ziagent-opencode: 无法定位用户主目录");
            return 1;
        }
    };
    let local_root = home.join(".ziagent").join("opencode-shim");
    let sessions_dir = local_root.join("sessions");
    if let Err(err) = std::fs::create_dir_all(&sessions_dir) {
        eprintln!("ziagent-opencode: 创建会话目录失败: {err}");
        return 1;
    }

    let config = match ModelConfig::load_for_daemon(None) {
        Ok(cfg) => cfg,
        Err(err) => {
            let tr = Translator {
                session_name: fresh_session_name(),
                baseline_items: 0,
                emitted_text: String::new(),
                pending_tools: HashSet::new(),
                settled_tools: HashSet::new(),
            };
            tr.error(&mut out, &format!("ZiAgent 模型配置不可用：{err}"));
            return 1;
        }
    };
    let model_override = opts
        .model
        .as_deref()
        .and_then(|m| resolve_model_override(&config, m));

    let manager = SessionManager::new_with_local_root(config, workspace.clone(), local_root);
    let client = ClientProfile {
        kind: ClientKind::Desktop,
        interactive: false,
        supports_images: true,
        sidebar_preview: true,
        visual_components: false,
        prompt_hint: None,
        ..Default::default()
    };

    // 开会话：优先续接 (-s)，不行则新建。
    let (session_name, session_id, mut rx) = match open_session(
        &manager,
        &workspace,
        &sessions_dir,
        &client,
        opts.session.as_deref(),
        model_override.as_deref(),
    )
    .await
    {
        Ok(v) => v,
        Err(err) => {
            let tr = Translator {
                session_name: fresh_session_name(),
                baseline_items: 0,
                emitted_text: String::new(),
                pending_tools: HashSet::new(),
                settled_tools: HashSet::new(),
            };
            tr.error(&mut out, &err);
            return 1;
        }
    };

    let baseline_items = rx.borrow().session.items.len();
    let mut tr = Translator {
        session_name: session_name.clone(),
        baseline_items,
        emitted_text: String::new(),
        pending_tools: HashSet::new(),
        settled_tools: HashSet::new(),
    };
    tr.step_start(&mut out);

    let submit = CommandRequest {
        command: Command::Submit {
            text: prompt,
            images: Vec::new(),
            attachments: Vec::new(),
            mode: InputMode::Steer,
            effort: None,
        },
        request_id: None,
    };
    match manager.dispatch(&session_id, submit).await {
        Ok(Ok(_)) => {}
        Ok(Err(failure)) => {
            let text = serde_json::to_value(failure)
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "提交失败".to_owned());
            tr.error(&mut out, &format!("ZiAgent 拒绝了本次任务：{text}"));
            manager.shutdown_all().await;
            return 1;
        }
        Err(err) => {
            tr.error(&mut out, &format!("投递失败：{err}"));
            manager.shutdown_all().await;
            return 1;
        }
    }

    let timeout_secs: u64 = std::env::var("ZI_OC_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1800);
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(10));

    let mut saw_busy = false;
    let mut saw_output = false;
    let mut idle_candidate = false;
    // 最近一次空闲视图的轮次结局（已完成 / 执行失败…），用于区分真成功与失败收尾。
    let mut latest_outcome: Option<String> = None;
    let mut exit_code = 1;

    'run_loop: loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            tr.error(&mut out, "ZiAgent 替身运行超时，已中止");
            let _ = manager
                .dispatch(
                    &session_id,
                    CommandRequest {
                        command: Command::Cancel,
                        request_id: None,
                    },
                )
                .await;
            break 'run_loop;
        }
        let wait = if idle_candidate {
            remaining.min(Duration::from_millis(800))
        } else {
            remaining
        };
        match tokio::time::timeout(wait, rx.changed()).await {
            Err(_) => {
                let outcome_failed = latest_outcome
                    .as_deref()
                    .is_some_and(|o| o.starts_with("执行失败"));
                let outcome_done = latest_outcome.as_deref() == Some("已完成");
                if idle_candidate && !outcome_failed && (saw_output || (saw_busy && outcome_done)) {
                    exit_code = 0;
                    break 'run_loop;
                }
                if idle_candidate && saw_busy && latest_outcome.is_some() && !outcome_done {
                    // 已收尾但不是完成（中断/停止等）：按失败上报，不空转到总时限。
                    tr.error(
                        &mut out,
                        &truncate_chars(latest_outcome.as_deref().unwrap_or("执行失败"), 2000),
                    );
                    break 'run_loop;
                }
                if !idle_candidate {
                    // 等满剩余时限 = 超时（循环头部会处理）。
                    continue 'run_loop;
                }
            }
            Ok(Err(_)) => {
                // 视图通道关闭：已产生输出则视为完成，否则失败。
                let view = rx.borrow_and_update().clone();
                if tr.feed(&mut out, &view) > 0 {
                    saw_output = true;
                }
                let outcome_failed = latest_outcome
                    .as_deref()
                    .is_some_and(|o| o.starts_with("执行失败"));
                if outcome_failed {
                    tr.error(
                        &mut out,
                        &truncate_chars(latest_outcome.as_deref().unwrap_or("执行失败"), 2000),
                    );
                } else if saw_output {
                    exit_code = 0;
                } else {
                    tr.error(&mut out, "ZiAgent 会话通道提前关闭且无输出");
                }
                break 'run_loop;
            }
            Ok(Ok(())) => {
                let view = rx.borrow().clone();
                if view.session.pending_question.is_some() {
                    tr.feed(&mut out, &view);
                    tr.error(&mut out, "ZiAgent 需要人工回复才能继续，本次替身运行已终止");
                    let _ = manager
                        .dispatch(
                            &session_id,
                            CommandRequest {
                                command: Command::Cancel,
                                request_id: None,
                            },
                        )
                        .await;
                    break 'run_loop;
                }
                if tr.feed(&mut out, &view) > 0 {
                    saw_output = true;
                }
                if view.session.busy {
                    saw_busy = true;
                }
                let items_after = view.session.items.len().saturating_sub(baseline_items);
                if items_after > 0 {
                    saw_output = true;
                }
                if let Some(message) = view_error_message(&view) {
                    // 出错帧可能仍带有已完成的部分输出，先翻译再报错。
                    tr.error(&mut out, &truncate_chars(&message, 2000));
                    break 'run_loop;
                }
                if !view.session.busy {
                    if let Some(o) = &view.session.outcome {
                        latest_outcome = Some(o.clone());
                    }
                    // 本轮确已开跑（见过 busy）后才认失败结局，避免续接会话读到上一轮的旧结局。
                    if saw_busy
                        && latest_outcome
                            .as_deref()
                            .is_some_and(|o| o.starts_with("执行失败"))
                    {
                        tr.error(
                            &mut out,
                            &truncate_chars(latest_outcome.as_deref().unwrap_or("执行失败"), 2000),
                        );
                        break 'run_loop;
                    }
                }
                idle_candidate = is_idle(&view);
                if view.closed {
                    if saw_output {
                        exit_code = 0;
                    } else {
                        tr.error(&mut out, "ZiAgent 会话已关闭且无输出");
                    }
                    break 'run_loop;
                }
            }
        }
    }

    if exit_code == 0 {
        tr.step_finish(&mut out);
    }
    let _ = out.flush();
    drop(out);
    manager.shutdown_all().await;
    exit_code
}

async fn open_session(
    manager: &SessionManager,
    workspace: &Path,
    sessions_dir: &Path,
    client: &ClientProfile,
    resume: Option<&str>,
    model_override: Option<&str>,
) -> Result<(String, String, tokio::sync::watch::Receiver<std::sync::Arc<View>>), String> {
    if let Some(raw) = resume {
        if let Some(name) = sanitize_session_name(raw) {
            let dir = sessions_dir.join(&name);
            if dir.join("logs").join("session.jsonl").is_file() {
                let params = OpenSessionParams {
                    workspace: Some(workspace.to_path_buf()),
                    session_dir: Some(dir),
                    client: client.clone(),
                    ..Default::default()
                };
                match manager.open_or_attach(params).await {
                    Ok(summary) => {
                        let session_id = summary.session_id.clone();
                        if let Some(model) = model_override {
                            let req = CommandRequest {
                                command: Command::Model {
                                    name: model.to_owned(),
                                },
                                request_id: None,
                            };
                            if let Err(err) = manager.dispatch(&session_id, req).await {
                                eprintln!("ziagent-opencode: 续接会话时切换模型失败（继续使用会话原模型）: {err}");
                            }
                        }
                        let rx = manager.subscribe(&session_id).await?;
                        return Ok((name, session_id, rx));
                    }
                    Err(err) => {
                        eprintln!("ziagent-opencode: 续接会话 {name} 失败，改为新建: {err}");
                    }
                }
            }
        }
    }

    let name = fresh_session_name();
    let dir = sessions_dir.join(&name);
    let (session_id, _port, rx) = manager
        .open_managed_session(
            name.clone(),
            workspace.to_path_buf(),
            dir,
            client.clone(),
            None,
            model_override.map(str::to_owned),
            None,
            None,
            None,
            None,
            None,
        )
        .await?;
    Ok((name, session_id, rx))
}
