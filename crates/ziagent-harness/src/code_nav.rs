//! 通过本机 rust-analyzer 提供有界、按需的 Rust 定义和引用查询。
use crate::capabilities::{
    Capabilities, CapabilityDescriptor, CapabilityPackage, CapabilityProvider,
};
use futures::future::BoxFuture;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::{Mutex, Notify},
    task::JoinHandle,
};
use url::Url;
use ziagent_core::{
    completion::ToolAnnotations,
    message::ToolName,
    tool::{DynamicTool, ToolExecutionError, ToolOutput, args_schema, content_hash},
};

const SOURCE_MAX: u64 = 2 * 1024 * 1024;
const FRAME_MAX: usize = 8 * 1024 * 1024;
const MAX_LOCATIONS: usize = 2048;
const IDLE: Duration = Duration::from_secs(120);
const TIMEOUT: Duration = Duration::from_secs(45);
const INDEX_WAIT: Duration = Duration::from_secs(35);
const DESCRIPTION: &str = "Query Rust symbol `definition` or `references` via rust-analyzer. Auto-detects the Cargo workspace of the target `.rs` file; `line` and UTF-16 `column` are 1-based. Returns source hash, location spans, index state, and pagination cursor. Use `search` for plain text search.";

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Action {
    Definition,
    References,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Args {
    action: Action,
    path: String,
    /// 1-based line number.
    #[schemars(range(min = 1))]
    line: u32,
    /// 1-based UTF-16 column.
    #[schemars(range(min = 1))]
    column: u32,
    expected_hash: Option<String>,
    cursor: Option<String>,
    #[schemars(range(min = 1, max = 100))]
    limit: Option<usize>,
}

struct Provider(PathBuf);

pub(crate) fn definition() -> ziagent_core::completion::ToolDefinition {
    let mut def = ziagent_core::completion::ToolDefinition::new(
        ToolName::new("code_nav").expect("static tool name"),
        DESCRIPTION,
        args_schema::<Args>(),
    )
    .with_annotations(ToolAnnotations::default().with_read_only(true));
    // 直构造路径同样补必填 intent_summary，与注册收口同一函数。
    ziagent_core::tool::inject_intent_summary_schema(&mut def.parameters);
    def
}

pub(crate) fn register(caps: &mut Capabilities, workspace: &Path) -> Result<(), String> {
    caps.register(CapabilityDescriptor {
        name:"code_nav".into(), kind:"native".into(), source:"ziagent.builtin".into(),
        description:"Rust semantic navigation: query symbol definition or cross-file references via rust-analyzer. For plain-text/grep search over files use the `search` tool instead.".into(),
    }, Arc::new(Provider(workspace.to_path_buf())))
}

impl CapabilityProvider for Provider {
    fn load(&self) -> BoxFuture<'static, Result<CapabilityPackage, String>> {
        let workspace = self.0.clone();
        Box::pin(async move {
            let workspace = workspace.canonicalize().map_err(|e| e.to_string())?;
            let executable = resolve_executable().await?;
            let runtime = tokio::runtime::Handle::current();
            let service = Arc::new(Service {
                workspace,
                executable,
                state: Mutex::default(),
            });
            let definition = definition();
            let tool = DynamicTool::new(
                definition.name,
                definition.description,
                definition.parameters,
                move |value| {
                    let runtime = runtime.clone();
                    let service = service.clone();
                    Box::pin(async move {
                        let args: Args = serde_json::from_value(value)
                            .map_err(|e| ToolExecutionError::invalid_args(e.to_string()))?;
                        let cancel = Arc::new(AtomicBool::new(false));
                        let notify = Arc::new(Notify::new());
                        let _cancel = CancelOnDrop(cancel.clone(), notify.clone());
                        let task = runtime.spawn(async move {
                            let deadline = tokio::time::Instant::now() + TIMEOUT;
                            service.query(args, deadline, cancel, notify).await
                        });
                        task.await
                            .map_err(|e| {
                                ToolExecutionError::provider(format!("Rust indexer task failed: {e}"))
                            })?
                            .map(ToolOutput::json)
                    })
                },
            )
            .with_annotations(definition.annotations);
            Ok(CapabilityPackage::tools(vec![tool]))
        })
    }
}

struct CancelOnDrop(Arc<AtomicBool>, Arc<Notify>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        self.1.notify_waiters();
    }
}

async fn resolve_executable() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("ZIAGENT_RUST_ANALYZER") {
        let path = PathBuf::from(path);
        return path
            .is_absolute()
            .then(|| path.canonicalize().ok())
            .flatten()
            .filter(|path| path.is_file())
            .ok_or_else(|| "ZIAGENT_RUST_ANALYZER must point to an absolute rust-analyzer binary".into());
    }
    // 查询 rustup 已安装的真实二进制，避免启动未安装组件的 shim。
    for args in [
        &["which", "rust-analyzer"][..],
        &["which", "--toolchain", "stable", "rust-analyzer"][..],
    ] {
        if let Ok(output) = tokio::time::timeout(
            Duration::from_secs(3),
            Command::from(ziagent_tools::process::Launcher::default().command("rustup"))
                .args(args)
                .kill_on_drop(true)
                .output(),
        )
        .await
            && let Ok(output) = output
            && output.status.success()
            && output.stdout.len() < 4096
            && let Ok(path) = String::from_utf8(output.stdout)
        {
            let path = PathBuf::from(path.trim());
            if path.is_absolute() && path.is_file() && probe(&path).await {
                return Ok(path);
            }
        }
    }
    let filename = if cfg!(windows) {
        "rust-analyzer.exe"
    } else {
        "rust-analyzer"
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let path = directory.join(filename);
            if path.is_absolute() && path.is_file() && probe(&path).await {
                return Ok(path);
            }
        }
    }
    Err("rust-analyzer not found; install it or set ZIAGENT_RUST_ANALYZER".into())
}

async fn probe(path: &Path) -> bool {
    let command = ziagent_tools::process::Launcher::default().command(path);
    tokio::time::timeout(
        Duration::from_secs(3),
        Command::from(command)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await
    .is_ok_and(|status| status.is_ok_and(|status| status.success()))
}

struct Service {
    workspace: PathBuf,
    executable: PathBuf,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    clients: std::collections::BTreeMap<PathBuf, ClientEntry>,
}
struct ClientEntry {
    client: Option<Client>,
    idle: Option<JoinHandle<()>>,
    last_used: tokio::time::Instant,
}
impl Drop for ClientEntry {
    fn drop(&mut self) {
        if let Some(timer) = self.idle.take() {
            timer.abort();
        }
    }
}

pub(crate) fn find_cargo_root(file: &Path, fallback: &Path) -> PathBuf {
    let mut nearest = None;
    let mut workspace_root = None;
    for dir in file.ancestors().skip(1) {
        let cargo_toml = dir.join("Cargo.toml");
        if cargo_toml.is_file() {
            nearest.get_or_insert_with(|| dir.to_path_buf());
            if let Ok(text) = std::fs::read_to_string(&cargo_toml)
                && text.contains("[workspace]")
            {
                workspace_root = Some(dir.to_path_buf());
                break;
            }
        }
    }
    workspace_root
        .or(nearest)
        .or_else(|| file.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| fallback.to_path_buf())
}

impl Service {
    async fn query(
        self: &Arc<Self>,
        args: Args,
        deadline: tokio::time::Instant,
        cancel: Arc<AtomicBool>,
        notify: Arc<Notify>,
    ) -> Result<Value, ToolExecutionError> {
        let candidate = {
            let p = Path::new(&args.path);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                self.workspace.join(p)
            }
        };
        let path = candidate
            .canonicalize()
            .map_err(|e| ToolExecutionError::not_found(format!("failed to open Rust source file: {e}")))?;
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            return Err(ToolExecutionError::invalid_args(
                "requires a valid .rs source file",
            ));
        }
        let project_root = find_cargo_root(&path, &self.workspace);
        let text = read_source(&path).await?;
        let hash = content_hash(text.as_bytes()).0;
        if let Some(expected) = &args.expected_hash {
            if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(ToolExecutionError::invalid_args(
                    "expected_hash must be a 64-char SHA-256 hex digest",
                ));
            }
            if !expected.eq_ignore_ascii_case(&hash) {
                return Ok(
                    json!({"status":"stale","file_hash":hash,"reason":"source file hash differs from expected_hash"}),
                );
            }
        }
        let (line, column) = position(&text, args.line, args.column)?;
        let uri = Url::from_file_path(&path)
            .map_err(|_| ToolExecutionError::invalid_args("cannot construct URI for Rust source file"))?;
        let (warm, existing) = {
            let mut state = tokio::select! {
                guard = self.state.lock() => guard,
                _ = notify.notified(), if !cancel.load(Ordering::Acquire) => {
                    if cancel.load(Ordering::Acquire) {
                        return Err(ToolExecutionError::cancelled("Rust semantic navigation cancelled"));
                    }
                    self.state.lock().await
                }
                _ = tokio::time::sleep_until(deadline) => {
                    return Ok(unavailable("Rust language server busy; query wait timed out"));
                }
            };
            if cancel.load(Ordering::Acquire) {
                return Err(ToolExecutionError::cancelled("Rust semantic navigation cancelled"));
            }
            if let Some(entry) = state.clients.get_mut(&project_root)
                && let Some(timer) = entry.idle.take()
            {
                timer.abort();
            }
            let warm = state
                .clients
                .get(&project_root)
                .is_some_and(|e| e.client.is_some());
            let existing = state
                .clients
                .get_mut(&project_root)
                .and_then(|e| e.client.take());
            (warm, existing)
        };
        // 释放全局锁后再启动/等待 rust-analyzer（最高 35s+45s），避免阻塞其他工作区并发查询与空闲回收器。
        let mut client = match existing {
            Some(client) => client,
            None => match Client::start(&self.executable, &project_root, deadline).await {
                Ok(client) => client,
                Err(error) => return Ok(unavailable(&error)),
            },
        };
        enum Outcome {
            Ready(Value),
            Indexing,
            TimedOut,
            Cancelled,
        }
        let result = async {
            match client
                .ready_until(deadline.min(tokio::time::Instant::now() + INDEX_WAIT), &cancel, &notify)
                .await?
            {
                ReadyState::Ready => {}
                ReadyState::Indexing => return Ok(Outcome::Indexing),
                ReadyState::Cancelled => return Ok(Outcome::Cancelled),
            }
            client.notify("textDocument/didOpen", json!({"textDocument":{"uri":uri.as_str(),"languageId":"rust","version":1,"text":text}})).await?;
            let method = match args.action {
                Action::Definition => "textDocument/definition",
                Action::References => "textDocument/references",
            };
            let mut params =
                json!({"textDocument":{"uri":uri.as_str()},"position":{"line":line,"character":column}});
            if matches!(args.action, Action::References) {
                params["context"] = json!({"includeDeclaration":false});
            }
            let outcome = match client
                .request_cancellable(method, params, deadline, &cancel, &notify)
                .await?
            {
                RequestOutcome::Value(value) => Outcome::Ready(value),
                RequestOutcome::TimedOut => Outcome::TimedOut,
                RequestOutcome::Cancelled => Outcome::Cancelled,
            };
            let _ = client
                .notify(
                    "textDocument/didClose",
                    json!({"textDocument":{"uri":uri.as_str()}}),
                )
                .await;
            Ok::<_, String>(outcome)
        }
        .await;
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => return Ok(unavailable(&error)),
        };
        let health = client.health.clone();
        {
            let mut state = self.state.lock().await;
            while state.clients.len() >= 4 && !state.clients.contains_key(&project_root) {
                if let Some(oldest) = state
                    .clients
                    .iter()
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(k, _)| k.clone())
                {
                    state.clients.remove(&oldest);
                } else {
                    break;
                }
            }
            let weak = Arc::downgrade(self);
            let root_for_idle = project_root.clone();
            let idle = tokio::spawn(async move {
                tokio::time::sleep(IDLE).await;
                if let Some(service) = weak.upgrade() {
                    let mut guard = service.state.lock().await;
                    guard.clients.remove(&root_for_idle);
                }
            });
            state.clients.insert(
                project_root.clone(),
                ClientEntry {
                    client: Some(client),
                    idle: Some(idle),
                    last_used: tokio::time::Instant::now(),
                },
            );
        }
        let locations = match outcome {
            Outcome::Ready(locations) => locations,
            Outcome::Indexing => {
                return Ok(
                    json!({"status":"indexing","file_hash":hash,"index":health,"reason":"workspace is still indexing; retry shortly"}),
                );
            }
            Outcome::TimedOut => {
                return Ok(unavailable("Rust indexing or query timed out; cancelled request while keeping language server warm"));
            }
            Outcome::Cancelled => {
                return Err(ToolExecutionError::cancelled("Rust semantic navigation cancelled"));
            }
        };
        let actual_hash = content_hash(read_source(&path).await?.as_bytes()).0;
        if actual_hash != hash {
            return Ok(
                json!({"status":"stale","file_hash":actual_hash,"reason":"source file modified during query"}),
            );
        }
        let mut page = page(&project_root, locations, &hash, &args, warm, health);
        page["symbol_text"] = json!(symbol_text(&text, line as usize, column));
        Ok(page)
    }
}

async fn read_source(path: &Path) -> Result<String, ToolExecutionError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| ToolExecutionError::not_found(e.to_string()))?;
    let meta = file
        .metadata()
        .await
        .map_err(|e| ToolExecutionError::other(e.to_string()))?;
    if !meta.is_file() || meta.len() > SOURCE_MAX {
        return Err(ToolExecutionError::invalid_args(
            "source file must be a regular file under 2 MiB",
        ));
    }
    let mut bytes = Vec::new();
    file.take(SOURCE_MAX + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| ToolExecutionError::other(e.to_string()))?;
    if bytes.len() as u64 > SOURCE_MAX {
        return Err(ToolExecutionError::invalid_args("source file exceeds 2 MiB"));
    }
    String::from_utf8(bytes)
        .map_err(|_| ToolExecutionError::invalid_args("Rust source file must be valid UTF-8"))
}

fn position(text: &str, line: u32, column: u32) -> Result<(u32, u32), ToolExecutionError> {
    let invalid = || ToolExecutionError::invalid_args("position requires valid 1-based line and UTF-16 column");
    let line = line.checked_sub(1).ok_or_else(invalid)?;
    let column = column.checked_sub(1).ok_or_else(invalid)?;
    let line_text = text
        .split('\n')
        .nth(line as usize)
        .ok_or_else(invalid)?
        .trim_end_matches('\r');
    let ends = line_text.chars().scan(0u32, |n, c| {
        *n += c.len_utf16() as u32;
        Some(*n)
    });
    if column != 0 && !ends.into_iter().any(|n| n == column) {
        return Err(invalid());
    }
    Ok((line, column))
}

fn symbol_text(text: &str, line: usize, column: u32) -> String {
    let line = text.split('\n').nth(line).unwrap_or_default();
    let mut units = 0u32;
    let offset = line
        .char_indices()
        .find_map(|(offset, ch)| {
            let start = units;
            units += ch.len_utf16() as u32;
            (column == start).then_some(offset)
        })
        .unwrap_or(line.len());
    let is_ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let before = line[..offset].trim_end_matches(is_ident);
    let end = line[offset..]
        .find(|ch| !is_ident(ch))
        .map_or(line.len(), |n| n + offset);
    line[before.len()..end].chars().take(160).collect()
}

#[derive(Eq, PartialEq, Ord, PartialOrd, Serialize)]
pub(crate) struct Location {
    pub(crate) path: PathBuf,
    pub(crate) line: u64,
    column: u64,
    end_line: u64,
    end_column: u64,
}

pub(crate) fn location(workspace: &Path, value: Value) -> Option<Location> {
    let (uri, range) = if let Some(uri) = value["uri"].as_str() {
        (uri, &value["range"])
    } else {
        (value["targetUri"].as_str()?, &value["targetSelectionRange"])
    };
    let abs = Url::parse(uri)
        .ok()?
        .to_file_path()
        .ok()?
        .canonicalize()
        .ok()?;
    let path = abs
        .strip_prefix(workspace)
        .map(Path::to_path_buf)
        .unwrap_or(abs);
    let coordinate = |edge: &str, field: &str| range[edge][field].as_u64()?.checked_add(1);
    Some(Location {
        path,
        line: coordinate("start", "line")?,
        column: coordinate("start", "character")?,
        end_line: coordinate("end", "line")?,
        end_column: coordinate("end", "character")?,
    })
}

fn page(
    workspace: &Path,
    results: Value,
    hash: &str,
    args: &Args,
    warm: bool,
    health: Value,
) -> Value {
    let values = match results {
        Value::Array(values) => values,
        Value::Null => vec![],
        result => vec![result],
    };
    let returned = values.len();
    let mut outside_or_invalid = 0;
    let locations = values
        .into_iter()
        .take(MAX_LOCATIONS)
        .filter_map(|value| {
            let location = location(workspace, value);
            if location.is_none() {
                outside_or_invalid += 1;
            }
            location
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let digest = content_hash(&serde_json::to_vec(&json!([hash, locations])).unwrap_or_default()).0;
    let offset = match &args.cursor {
        None => 0,
        Some(cursor) => match cursor.split_once(':') {
            Some((tag, offset)) if tag == digest => match offset
                .parse::<usize>()
                .ok()
                .filter(|offset| *offset <= locations.len())
            {
                Some(offset) => offset,
                None => return json!({"status":"stale","reason":"cursor out of range"}),
            },
            _ => return json!({"status":"stale","reason":"query results changed; restart from page 1"}),
        },
    };
    let end = (offset + args.limit.unwrap_or(25).clamp(1, 100)).min(locations.len());
    let next_cursor = (end < locations.len()).then(|| format!("{digest}:{end}"));
    json!({"status":"ready","file_hash":hash,"reused_server":warm,"position_encoding":"utf-16","index":health,"locations":locations[offset..end],"next_cursor":next_cursor,"outside_or_invalid":outside_or_invalid,"truncated":returned > MAX_LOCATIONS})
}

fn unavailable(reason: &str) -> Value {
    json!({"status":"unavailable","reason":reason.chars().take(1200).collect::<String>()})
}

enum ReadyState {
    Ready,
    Indexing,
    Cancelled,
}

enum RequestOutcome {
    Value(Value),
    TimedOut,
    Cancelled,
}

struct Client {
    _child: Box<dyn ChildWrapper>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    health: Value,
    settings: Value,
}

impl Client {
    async fn start(
        executable: &Path,
        workspace: &Path,
        deadline: tokio::time::Instant,
    ) -> Result<Self, String> {
        let root = Url::from_directory_path(workspace).map_err(|_| "invalid workspace URI")?;
        let mut command = Command::new(executable);
        command
            .current_dir(workspace)
            .env("CARGO_NET_OFFLINE", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ziagent_tools::process::inherited_credentials()
            .into_iter()
            .chain(ziagent_tools::process::PRIVATE_ENV.map(Into::into))
        {
            command.env_remove(key);
        }
        let mut wrap = CommandWrap::from(command);
        wrap.wrap(KillOnDrop);
        #[cfg(windows)]
        wrap.wrap(process_wrap::tokio::CreationFlags(
            windows::Win32::System::Threading::CREATE_NO_WINDOW,
        ))
        .wrap(process_wrap::tokio::JobObject);
        #[cfg(unix)]
        wrap.wrap(process_wrap::tokio::ProcessGroup::leader());
        let mut child = wrap
            .spawn()
            .map_err(|e| format!("failed to start Rust language server: {e}"))?;
        let input = child.stdin().take().ok_or("missing language server stdin")?;
        let output = child.stdout().take().ok_or("missing language server stdout")?;
        let settings = json!({
            "checkOnSave":false, "cachePriming":{"enable":false}, "numThreads":2,
            "cargo":{"buildScripts":{"enable":false},"extraArgs":["--locked","--offline"]},
            "procMacro":{"enable":false},
            "files":{"watcher":"server","excludeDirs":[".ziagent","target",".git"]}
        });
        let mut client = Self {
            _child: child,
            input,
            output: BufReader::new(output),
            next: 0,
            health: Value::Null,
            settings,
        };
        let cancel = AtomicBool::new(false);
        let notify = Notify::new();
        let initialized = match client
            .request_cancellable(
                "initialize",
                json!({
                    "processId":std::process::id(), "rootUri":root.as_str(),
                    "workspaceFolders":[{"uri":root.as_str(),"name":"ZiAgent workspace"}],
                    "capabilities":{"general":{"positionEncodings":["utf-16"]},"experimental":{"serverStatusNotification":true}},
                    "initializationOptions":client.settings,
                }),
                deadline,
                &cancel,
                &notify,
            )
            .await?
        {
            RequestOutcome::Value(v) => v,
            RequestOutcome::TimedOut | RequestOutcome::Cancelled => {
                return Err("Rust language server initialization timed out".into());
            }
        };
        if initialized["capabilities"]["positionEncoding"]
            .as_str()
            .is_some_and(|encoding| encoding != "utf-16")
        {
            return Err("language server rejected UTF-16 position encoding".into());
        }
        client.notify("initialized", json!({})).await?;
        Ok(client)
    }

    async fn ready_until(
        &mut self,
        deadline: tokio::time::Instant,
        cancel: &AtomicBool,
        notify: &Notify,
    ) -> Result<ReadyState, String> {
        while self.health["quiescent"] != true {
            if cancel.load(Ordering::Acquire) {
                return Ok(ReadyState::Cancelled);
            }
            tokio::select! {
                _ = notify.notified() => {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(ReadyState::Cancelled);
                    }
                    continue;
                }
                res = tokio::time::timeout_at(deadline, self.output.fill_buf()) => {
                    match res {
                        Err(_) => return Ok(ReadyState::Indexing),
                        Ok(Err(e)) => return Err(e.to_string()),
                        Ok(Ok(buf)) if buf.is_empty() => return Err("Rust language server exited".into()),
                        Ok(Ok(_)) => {}
                    }
                }
            }
            let message = self.receive().await?;
            self.handle(message).await?;
        }
        if self.health["health"] == "error" {
            return Err(self.health["message"]
                .as_str()
                .unwrap_or("Rust index not ready")
                .into());
        }
        Ok(ReadyState::Ready)
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc":"2.0","method":method,"params":params}))
            .await
    }

    async fn request_cancellable(
        &mut self,
        method: &str,
        params: Value,
        deadline: tokio::time::Instant,
        cancel: &AtomicBool,
        notify: &Notify,
    ) -> Result<RequestOutcome, String> {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        loop {
            if cancel.load(Ordering::Acquire) {
                self.cancel_inflight(id).await?;
                return Ok(RequestOutcome::Cancelled);
            }
            tokio::select! {
                _ = notify.notified() => {
                    if cancel.load(Ordering::Acquire) {
                        self.cancel_inflight(id).await?;
                        return Ok(RequestOutcome::Cancelled);
                    }
                    continue;
                }
                res = tokio::time::timeout_at(deadline, self.output.fill_buf()) => {
                    match res {
                        Err(_) => {
                            self.cancel_inflight(id).await?;
                            return Ok(RequestOutcome::TimedOut);
                        }
                        Ok(Err(e)) => return Err(e.to_string()),
                        Ok(Ok(buf)) if buf.is_empty() => return Err("Rust language server stream closed".into()),
                        Ok(Ok(_)) => {}
                    }
                }
            }
            let mut message = self.receive().await?;
            if message["id"].as_u64() == Some(id) && message.get("method").is_none() {
                if let Some(error) = message.get("error") {
                    return Err(error["message"]
                        .as_str()
                        .unwrap_or("language server query failed")
                        .into());
                }
                return Ok(RequestOutcome::Value(message["result"].take()));
            }
            self.handle(message).await?;
        }
    }

    async fn cancel_inflight(&mut self, id: u64) -> Result<(), String> {
        self.notify("$/cancelRequest", json!({"id": id})).await?;
        let drain_until = tokio::time::Instant::now() + Duration::from_millis(250);
        while let Ok(Ok(buf)) = tokio::time::timeout_at(drain_until, self.output.fill_buf()).await
        {
            if buf.is_empty() {
                break;
            }
            let message = self.receive().await?;
            let done = message["id"].as_u64() == Some(id) && message.get("method").is_none();
            if message.get("method").is_some() {
                self.handle(message).await?;
            }
            if done {
                break;
            }
        }
        Ok(())
    }

    async fn handle(&mut self, mut message: Value) -> Result<(), String> {
        match message["method"].as_str() {
            Some("experimental/serverStatus") => self.health = message["params"].take(),
            Some(method) if message.get("id").is_some() => {
                let id = &message["id"];
                let response = match method {
                    "workspace/configuration" => {
                        let count = message["params"]["items"]
                            .as_array()
                            .map_or(0, |items| items.len().min(32));
                        json!({"jsonrpc":"2.0","id":id,"result":vec![self.settings.clone(); count]})
                    }
                    "window/workDoneProgress/create" => {
                        json!({"jsonrpc":"2.0","id":id,"result":null})
                    }
                    _ => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported LSP request"}})
                    }
                };
                self.send(&response).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        self.input
            .write_all(format!("Content-Length: {}\r\n\r\n", bytes.len()).as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        self.input
            .write_all(&bytes)
            .await
            .map_err(|e| e.to_string())?;
        self.input.flush().await.map_err(|e| e.to_string())
    }

    async fn receive(&mut self) -> Result<Value, String> {
        let mut length = None;
        for _ in 0..8 {
            let mut line = String::new();
            let bytes = (&mut self.output)
                .take(1024)
                .read_line(&mut line)
                .await
                .map_err(|e| e.to_string())?;
            if bytes == 0 || !line.ends_with("\r\n") {
                return Err("Rust language server closed or invalid frame header".into());
            }
            if line == "\r\n" {
                let size = length
                    .filter(|n: &usize| (1..=FRAME_MAX).contains(n))
                    .ok_or("invalid Rust language server frame length")?;
                let mut body = vec![0; size];
                self.output
                    .read_exact(&mut body)
                    .await
                    .map_err(|e| e.to_string())?;
                return serde_json::from_slice(&body).map_err(|e| e.to_string());
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("Content-Length")
            {
                length = value.trim().parse().ok();
            }
        }
        Err("Rust language server frame header exceeded limit".into())
    }
}
