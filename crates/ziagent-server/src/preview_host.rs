//! Desktop 右侧预览区按需宿主管线（闲置零资源）：
//! 1. `PtySessionHub`：直连 `portable-pty`（Windows ConPTY）的零 LLM 交互终端，按需开启、断开即杀；
//! 2. `StaticPreviewHost`：按需启动的 `127.0.0.1:0` 静态预览服务器（供 HTML 网页 / 小游戏与本地静态资源同源加载），
//!    关闭预览或断开 IPC 时立即停止释放监听；
//! 3. `read_document_preview`：复用 `ziagent-tools::extract_document_preview` 读取 PDF/DOCX/PPTX/XLSX 结构化文本。
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Path as AxPath, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc;

use crate::ipc::{IpcPush, encode_frame};

const PTY_IDLE_TIMEOUT_MS: u64 = 300_000;

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

struct ActivePty {
    pty_id: String,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
    term: Mutex<ziagent_tools::InteractiveTerminal>,
    out_tx: mpsc::Sender<Vec<u8>>,
    #[cfg(windows)]
    job: Option<ziagent_tools::process::ProcessJob>,
    last_activity_ms: AtomicU64,
}

impl ActivePty {
    fn touch(&self) {
        self.last_activity_ms.store(epoch_ms(), Ordering::Relaxed);
    }

    fn terminate(&self) {
        if let Ok(mut k) = self.killer.lock() {
            let _ = k.kill();
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            let _ = job.terminate();
        }
    }
}

/// 每个 IPC 连接独立的按需交互 PTY 管理器（默认空表零内存）。
#[derive(Default)]
pub struct PtySessionHub {
    sessions: HashMap<String, Arc<ActivePty>>,
    by_key: HashMap<String, String>,
}

impl PtySessionHub {
    pub fn open(
        &mut self,
        cwd: PathBuf,
        cols: u16,
        rows: u16,
        shell_override: Option<&str>,
        out_tx: mpsc::Sender<Vec<u8>>,
        key: Option<&str>,
        force_new: bool,
    ) -> Result<(String, String), String> {
        // 同一逻辑终端（会话+Shell）重复打开时复用已存活的 Shell：关闭预览页签再回来不丢
        // 命令历史与正在运行的进程（Shell 进程内的行编辑历史随进程保留）。显式重启传 force_new。
        if let Some(k) = key.filter(|s| !s.is_empty()) {
            if force_new {
                if let Some(old) = self.by_key.remove(k) {
                    self.close(&old);
                }
            } else if let Some(id) = self.by_key.get(k).cloned() {
                if let Some(active) = self.sessions.get(&id).cloned() {
                    active.touch();
                    let _ = self.resize(&id, cols, rows);
                    let screen = active
                        .term
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .snapshot();
                    if let Ok(frame) = encode_frame(&IpcPush::PtyScreen { pty_id: id.clone(), screen }) {
                        // 本函数在异步运行时线程调用：blocking_send 会 panic 拖死 IPC；快照只是顺带刷新帧，满则丢。
                        let _ = out_tx.try_send(frame);
                    }
                    return Ok((id, resolve_interactive_shell(shell_override).label));
                }
                self.by_key.remove(k);
            }
        }
        // 限制单连接最多 4 个并存终端，防止失控膨胀
        if self.sessions.len() >= 4 {
            return Err("同时打开的终端已达上限（4）".into());
        }
        let cols = cols.clamp(20, 400);
        let rows = rows.clamp(6, 160);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("创建 PTY 失败：{e}"))?;

        let spec = resolve_interactive_shell(shell_override);
        let (program, args) = interactive_command(&spec);
        let label = spec.label.clone();
        let mut cmd = CommandBuilder::new(&program);
        for a in args {
            cmd.arg(a);
        }
        if cwd.is_dir() {
            cmd.cwd(&cwd);
        }
        for (k, v) in spec.env_defaults() {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "ZiAgent");

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("启动交互 Shell ({program}) 失败：{e}"))?;
        let killer = child.clone_killer();
        #[cfg(windows)]
        let job = child
            .process_id()
            .and_then(|pid| ziagent_tools::process::ProcessJob::attach_pid(pid).ok());
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("获取 PTY 输出流失败：{e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("获取 PTY 输入流失败：{e}"))?;

        let pty_id = format!("pty_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let active = Arc::new(ActivePty {
            pty_id: pty_id.clone(),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
            term: Mutex::new(ziagent_tools::InteractiveTerminal::new(rows, cols, true)),
            out_tx: out_tx.clone(),
            #[cfg(windows)]
            job,
            last_activity_ms: AtomicU64::new(epoch_ms()),
        });
        let reader_weak = Arc::downgrade(&active);
        let term_weak = Arc::downgrade(&active);
        let reaper_weak = Arc::downgrade(&active);
        self.sessions.insert(pty_id.clone(), active);
        if let Some(k) = key.filter(|s| !s.is_empty()) {
            self.by_key.insert(k.to_string(), pty_id.clone());
        }

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let Some(active) = reaper_weak.upgrade() else {
                        break;
                    };
                    let idle = epoch_ms().saturating_sub(active.last_activity_ms.load(Ordering::Relaxed));
                    if idle >= PTY_IDLE_TIMEOUT_MS {
                        active.terminate();
                        break;
                    }
                }
            });
        }

        let pid_clone = pty_id.clone();
        let _ = std::thread::Builder::new()
            .name(format!("ziagent-pty-{pty_id}"))
            .spawn(move || {
                let mut buf = [0u8; 32768];
                let mut last_emit = std::time::Instant::now()
                    .checked_sub(Duration::from_millis(20))
                    .unwrap_or_else(std::time::Instant::now);
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let Some(a) = term_weak.upgrade() else {
                                break;
                            };
                            a.touch();
                            let (replies, snap) = {
                                let mut term = a
                                    .term
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                let replies = term.feed(&buf[..n]);
                                let should_emit =
                                    n < buf.len() || last_emit.elapsed() >= Duration::from_millis(16);
                                let snap = should_emit.then(|| term.snapshot());
                                (replies, snap)
                            };
                            if !replies.is_empty()
                                && let Ok(mut w) = a.writer.lock()
                            {
                                for rep in replies {
                                    let _ = w.write_all(&rep);
                                }
                                let _ = w.flush();
                            }
                            if let Some(screen) = snap {
                                last_emit = std::time::Instant::now();
                                if let Ok(frame) = encode_frame(&IpcPush::PtyScreen {
                                    pty_id: pid_clone.clone(),
                                    screen,
                                }) && out_tx.blocking_send(frame).is_err()
                                {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                if let Some(a) = reader_weak.upgrade() {
                    let screen = a
                        .term
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .snapshot();
                    if let Ok(frame) = encode_frame(&IpcPush::PtyScreen {
                        pty_id: pid_clone.clone(),
                        screen,
                    }) {
                        let _ = out_tx.blocking_send(frame);
                    }
                }
                let code = child
                    .wait()
                    .ok()
                    .map(|st| st.exit_code() as i32);
                crate::daemon_log::write(
                    "INFO",
                    &format!("pty {pid_clone} exited code={code:?}"),
                );
                if let Ok(frame) = encode_frame(&IpcPush::PtyExit {
                    pty_id: pid_clone,
                    code,
                }) {
                    let _ = out_tx.blocking_send(frame);
                }
            });

        Ok((pty_id, label))
    }

    pub fn write(&self, pty_id: &str, data: &[u8]) -> Result<(), String> {
        let Some(active) = self.sessions.get(pty_id) else {
            return Err("终端已关闭或不存在".into());
        };
        active.touch();
        let mut w = active
            .writer
            .lock()
            .map_err(|_| "终端写入锁异常".to_owned())?;
        w.write_all(data).map_err(|e| format!("写入终端失败：{e}"))?;
        let _ = w.flush();
        Ok(())
    }

    pub fn resize(&self, pty_id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let Some(active) = self.sessions.get(pty_id) else {
            return Err("终端已关闭或不存在".into());
        };
        let safe_cols = cols.clamp(20, 400);
        let safe_rows = rows.clamp(6, 160);
        let snap = {
            let mut term = active
                .term
                .lock()
                .map_err(|_| "终端屏幕锁异常".to_owned())?;
            term.resize(safe_rows, safe_cols);
            term.snapshot()
        };
        {
            let m = active
                .master
                .lock()
                .map_err(|_| "终端尺寸锁异常".to_owned())?;
            m.resize(PtySize {
                rows: safe_rows,
                cols: safe_cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("调整终端尺寸失败：{e}"))?;
        }
        if let Ok(frame) = encode_frame(&IpcPush::PtyScreen {
            pty_id: active.pty_id.clone(),
            screen: snap,
        }) {
            let _ = active.out_tx.try_send(frame);
        }
        Ok(())
    }

    pub fn close(&mut self, pty_id: &str) {
        self.by_key.retain(|_, v| v != pty_id);
        if let Some(active) = self.sessions.remove(pty_id) {
            active.terminate();
        }
    }

    pub fn close_all(&mut self) {
        for (_, active) in self.sessions.drain() {
            active.terminate();
        }
    }
}

impl Drop for PtySessionHub {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn resolve_interactive_shell(override_kind: Option<&str>) -> ziagent_tools::shell::ShellSpec {
    ziagent_tools::shell::resolve_shell(override_kind)
        .unwrap_or_else(|_| ziagent_tools::shell::default_shell())
}

fn interactive_command(spec: &ziagent_tools::shell::ShellSpec) -> (String, Vec<String>) {
    use ziagent_tools::shell::ShellKind;
    match spec.kind {
        // 原生交互终端加载用户个人 Profile（conda / oh-my-posh / posh-git / 自定义别名），仅静默 Logo
        ShellKind::Pwsh | ShellKind::PowerShell => (spec.program.clone(), vec!["-NoLogo".into()]),
        ShellKind::Bash => (spec.program.clone(), vec!["-i".into(), "-l".into()]),
        ShellKind::Sh => (spec.program.clone(), Vec::new()),
        ShellKind::Cmd => (spec.program.clone(), Vec::new()),
    }
}

// ── 按需回环静态预览服务器（供 HTML / 小游戏加载，闲置零监听） ────────────

#[derive(Default)]
pub struct StaticPreviewHost {
    // 按根目录并存多个服务器：此前全局单根、启动新根先停旧根，多标签/多窗口打开不同目录的 HTML 时互相抢占，
    // 先启的页面地址随即失效（404 → WebView 加载失败回退到播放面板），这是「刚打开就打不开」的根因之一。
    servers: std::collections::HashMap<PathBuf, ActiveStaticServer>,
}

struct ActiveStaticServer {
    root: PathBuf,
    base_url: String,
    task: tokio::task::JoinHandle<()>,
}

impl StaticPreviewHost {
    pub async fn start(&mut self, root_dir: PathBuf) -> Result<(String, PathBuf), String> {
        let canonical = std::fs::canonicalize(&root_dir)
            .map_err(|e| format!("预览根目录无效 ({}): {e}", root_dir.display()))?;
        if !canonical.is_dir() {
            return Err("预览根目录必须是文件夹".into());
        }
        if let Some(cur) = self.servers.get(&canonical) {
            return Ok((cur.base_url.clone(), cur.root.clone()));
        }
        let listener = tokio::net::TcpListener::bind(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
        ))
        .await
        .map_err(|e| format!("启动本地预览服务失败：{e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let root_arc = Arc::new(canonical.clone());
        let app = Router::new()
            .route("/", get(serve_index))
            .route("/{*path}", get(serve_static))
            .with_state(root_arc);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base_url = format!("http://{addr}");
        self.servers.insert(
            canonical.clone(),
            ActiveStaticServer {
                root: canonical.clone(),
                base_url: base_url.clone(),
                task,
            },
        );
        Ok((base_url, canonical))
    }

    pub async fn stop(&mut self) {
        for (_, srv) in self.servers.drain() {
            srv.task.abort();
        }
    }

    /// 只停掉某一个根目录的服务器（标签关闭/用户停止该标签托管时用），不影响其它窗口/标签的预览。
    pub async fn stop_root(&mut self, root: &std::path::Path) {
        let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if let Some(srv) = self.servers.remove(&key) {
            srv.task.abort();
        }
    }
}

impl Drop for StaticPreviewHost {
    fn drop(&mut self) {
        for (_, srv) in self.servers.drain() {
            srv.task.abort();
        }
    }
}

async fn serve_index(State(root): State<Arc<PathBuf>>) -> Response {
    serve_file_under(&root, "index.html").await
}

async fn serve_static(State(root): State<Arc<PathBuf>>, AxPath(rel): AxPath<String>) -> Response {
    serve_file_under(&root, &rel).await
}

async fn serve_file_under(root: &Path, rel: &str) -> Response {
    let trimmed = rel.trim_start_matches('/');
    let rel_path = Path::new(trimmed);
    for comp in rel_path.components() {
        if matches!(
            comp,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        ) {
            return (StatusCode::FORBIDDEN, "禁止越权路径").into_response();
        }
    }
    let mut candidate = root.join(rel_path);
    if candidate.is_dir() {
        candidate = candidate.join("index.html");
    }
    let Ok(canon) = std::fs::canonicalize(&candidate) else {
        return (StatusCode::NOT_FOUND, "文件不存在").into_response();
    };
    if !canon.starts_with(root) || !canon.is_file() {
        return (StatusCode::FORBIDDEN, "路径越界").into_response();
    }
    match tokio::fs::read(&canon).await {
        Ok(bytes) => {
            let mime = guess_mime(&canon);
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "读取文件失败").into_response(),
    }
}

fn guess_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn read_document_preview(path: &Path) -> Result<(String, String), String> {
    if let Ok(res) = ziagent_tools::extract_document_preview(path) {
        return Ok(res);
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("读取文件失败：{e}"))?;
    if meta.len() > 8 * 1024 * 1024 {
        return Err("文件超过 8 MB 预览上限".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
    let (enc, text) = ziagent_tools::decode_text_bytes(&bytes)
        .ok_or_else(|| "不支持的二进制文件格式".to_owned())?;
    Ok((enc.to_owned(), text))
}

pub fn read_pdf_outline(path: &Path) -> Result<Vec<ziagent_tools::PdfOutlineItem>, String> {
    ziagent_tools::extract_pdf_outline(path)
}

pub fn read_table_preview(
    path: &Path,
    sheet: Option<usize>,
    row_offset: Option<usize>,
    row_limit: Option<usize>,
) -> Result<ziagent_tools::TablePreviewData, String> {
    ziagent_tools::extract_table_preview(path, sheet, row_offset, row_limit)
}

pub fn read_file_chunk(path: &Path, offset: u64, length: u32) -> Result<(u64, u64, String), String> {
    ziagent_tools::read_file_chunk_b64(path, offset, length)
}

fn modified_ms_of(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

pub fn stat_path(path: &Path) -> serde_json::Value {
    match std::fs::metadata(path) {
        Ok(meta) => serde_json::json!({
            "exists": true,
            "is_file": meta.is_file(),
            "is_dir": meta.is_dir(),
            "size_bytes": meta.len(),
            "modified_ms": modified_ms_of(&meta),
        }),
        Err(_) => serde_json::json!({
            "exists": false,
            "is_file": false,
            "is_dir": false,
            "size_bytes": 0,
            "modified_ms": serde_json::Value::Null,
        }),
    }
}

pub fn write_text_file(
    path: &Path,
    content: &str,
    expected_modified_ms: Option<u64>,
    force: bool,
) -> Result<serde_json::Value, String> {
    if !force
        && let Some(expected) = expected_modified_ms
        && let Ok(meta) = std::fs::metadata(path)
        && let Some(actual) = modified_ms_of(&meta)
        && actual != expected
    {
        return Ok(serde_json::json!({
            "conflict": true,
            "modified_ms": actual,
        }));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    std::fs::write(path, content.as_bytes()).map_err(|e| format!("保存文件失败：{e}"))?;
    let next_ms = std::fs::metadata(path)
        .ok()
        .and_then(|m| modified_ms_of(&m));
    Ok(serde_json::json!({
        "conflict": false,
        "modified_ms": next_ms,
    }))
}

pub fn probe_workspace(path: &Path) -> serde_json::Value {
    if !path.is_dir() {
        return serde_json::json!({
            "exists": false,
            "has_git": false,
            "has_agents_md": false,
            "saved_sessions": 0,
            "stacks": Vec::<String>::new(),
        });
    }
    let mut stacks: Vec<&'static str> = Vec::new();
    if path.join("Cargo.toml").is_file() {
        stacks.push("Rust");
    }
    if path.join("pubspec.yaml").is_file() {
        stacks.push("Flutter / Dart");
    }
    if path.join("package.json").is_file() {
        stacks.push("Node.js");
    }
    if path.join("pyproject.toml").is_file() || path.join("requirements.txt").is_file() {
        stacks.push("Python");
    }
    if path.join("go.mod").is_file() {
        stacks.push("Go");
    }
    let mut saved_sessions = 0usize;
    let sess_dir = path.join(".ziagent/sessions");
    if let Ok(entries) = std::fs::read_dir(&sess_dir) {
        for ent in entries.flatten() {
            if ent.file_type().is_ok_and(|ft| ft.is_dir()) {
                saved_sessions += 1;
            }
        }
    }
    serde_json::json!({
        "exists": true,
        "has_git": path.join(".git").is_dir(),
        "has_agents_md": path.join("AGENTS.md").is_file(),
        "saved_sessions": saved_sessions,
        "stacks": stacks,
    })
}

pub fn list_directory(path: Option<&Path>) -> Result<serde_json::Value, String> {
    let home = crate::daemon::user_home_dir().unwrap_or_else(|_| PathBuf::from("."));
    let raw = match path {
        Some(p) if !p.as_os_str().is_empty() => {
            let s = p.to_string_lossy();
            let trimmed = s.trim();
            if trimmed == "~" {
                home.clone()
            } else if let Some(rest) = trimmed.strip_prefix("~/") {
                home.join(rest)
            } else {
                PathBuf::from(trimmed)
            }
        }
        _ => home.clone(),
    };
    let canon = std::fs::canonicalize(&raw).unwrap_or(raw);
    if !canon.is_dir() {
        return Err(format!("目录不存在：{}", canon.display()));
    }
    let mut items: Vec<(bool, String, PathBuf, u64, Option<u64>)> = Vec::new();
    let rd = std::fs::read_dir(&canon).map_err(|e| format!("读取目录失败：{e}"))?;
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        let entry_path = ent.path();
        let meta = std::fs::metadata(&entry_path).ok();
        let is_dir = meta
            .as_ref()
            .map(std::fs::Metadata::is_dir)
            .unwrap_or_else(|| ent.file_type().is_ok_and(|ft| ft.is_dir()));
        let size_bytes = meta.as_ref().map(std::fs::Metadata::len).unwrap_or(0);
        let mod_ms = meta.as_ref().and_then(modified_ms_of);
        items.push((is_dir, name, entry_path, size_bytes, mod_ms));
    }
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });
    items.truncate(500);
    let entries: Vec<serde_json::Value> = items
        .into_iter()
        .map(|(is_dir, name, ep, size_bytes, modified_ms)| {
            serde_json::json!({
                "name": name,
                "path": crate::daemon_catalog::strip_win_unc(&ep),
                "is_dir": is_dir,
                "size_bytes": size_bytes,
                "modified_ms": modified_ms,
            })
        })
        .collect();
    let parent = canon
        .parent()
        .map(crate::daemon_catalog::strip_win_unc)
        .filter(|s| !s.is_empty());
    Ok(serde_json::json!({
        "path": crate::daemon_catalog::strip_win_unc(&canon),
        "parent": parent,
        "home": crate::daemon_catalog::strip_win_unc(&home),
        "sep": std::path::MAIN_SEPARATOR_STR,
        "entries": entries,
    }))
}

#[cfg(test)]
mod static_preview_host_tests {
    use super::*;

    #[tokio::test]
    async fn multiple_roots_coexist_and_stop_root_is_surgical() {
        let base = std::env::temp_dir().join(format!("ziagent_preview_host_test_{}", std::process::id()));
        let dir_a = base.join("a");
        let dir_b = base.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let mut host = StaticPreviewHost::default();
        let (url_a, _) = host.start(dir_a.clone()).await.unwrap();
        let (url_b, _) = host.start(dir_b.clone()).await.unwrap();
        assert_ne!(url_a, url_b);
        // 再次启动已托管根目录应复用同一地址（不重启、不影响并存的另一根）
        let (url_a2, _) = host.start(dir_a.clone()).await.unwrap();
        assert_eq!(url_a, url_a2);
        host.stop_root(&dir_a).await;
        let (url_b2, _) = host.start(dir_b.clone()).await.unwrap();
        assert_eq!(url_b, url_b2);
        host.stop().await;
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod pty_open_tests {
    use super::*;

    /// 终端能真实拉起默认 Shell 并接受写入（复现「预览终端初始化失败/黑屏」回归）；
    /// 同键二次打开必须复用同一 Shell（关预览再回来历史/进程不丢），force_new 才换新。
    #[test]
    fn pty_hub_opens_default_shell_and_writes() {
        let (tx, _rx) = mpsc::channel::<Vec<u8>>(64);
        let mut hub = PtySessionHub::default();
        let cwd = std::env::temp_dir();
        let (pty_id, label) = hub
            .open(cwd.clone(), 80, 24, None, tx.clone(), Some("sid:test"), false)
            .expect("pty open must succeed");
        assert!(!pty_id.is_empty(), "pty id empty");
        assert!(!label.is_empty(), "shell label empty");
        hub.write(&pty_id, b"echo zi-pty-probe\r\n")
            .expect("pty write must succeed");
        let (again, _) = hub
            .open(cwd.clone(), 80, 24, None, tx.clone(), Some("sid:test"), false)
            .expect("pty reopen must succeed");
        assert_eq!(again, pty_id, "same key must reuse the live shell");
        let (fresh, _) = hub
            .open(cwd, 80, 24, None, tx, Some("sid:test"), true)
            .expect("pty force-new open must succeed");
        assert_ne!(fresh, pty_id, "force_new must spawn a new shell");
        hub.close(&fresh);
    }
}
