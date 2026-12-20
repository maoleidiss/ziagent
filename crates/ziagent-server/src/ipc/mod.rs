//! 高性能本地纯 `AF_UNIX` / UDS 二进制 IPC 服务：`8B 帧头 ("ZIMP" + u32_le 长度) + MessagePack` 载荷。
//! 跨 Windows（`afunix.sys` + Tokio IOCP 异步流）、macOS 与 Linux（标准 UDS）统一单栈，无 TCP 回退；
//! 在单连接上并发多路复用多会话控制 RPC、增量 `ViewPatch` 与网关/群聊/定时推送。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncRead, BufReader};
use tokio::sync::{Mutex, mpsc, watch};

use crate::daemon::{SessionManager, ViewPatch, diff_view};
use crate::group_orchestrator::GroupPushEvent;
use crate::ipc_transport::{UnixIpcStream, UnixListenerHandle, bind_unix_listener, equal_token};
use crate::msgpack;
use crate::protocol::Failure;
use crate::worker::View;
use ziagent_harness::live::DisplayItem;

mod dispatch;
mod protocol;

pub use protocol::{
    FRAME_MAGIC, IpcPush, IpcRequest, MAX_FRAME_BYTES, PROTOCOL_VERSION, RpcBody, encode_frame,
};
pub(crate) use protocol::read_tokio_frame;
use protocol::{encode_json_rpc_frame, write_frame_batch};

type SessionSubCounts = Arc<StdMutex<HashMap<String, usize>>>;

fn sub_inc(counts: &SessionSubCounts, sid: &str) {
    let mut map = counts.lock().unwrap_or_else(|e| e.into_inner());
    *map.entry(sid.to_owned()).or_insert(0) += 1;
}

fn sub_dec(counts: &SessionSubCounts, sid: &str) -> usize {
    let mut map = counts.lock().unwrap_or_else(|e| e.into_inner());
    let next = map.get(sid).copied().unwrap_or(0).saturating_sub(1);
    if next == 0 {
        map.remove(sid);
    } else {
        map.insert(sid.to_owned(), next);
    }
    next
}

fn sub_count(counts: &SessionSubCounts, sid: &str) -> usize {
    counts.lock().unwrap_or_else(|e| e.into_inner()).get(sid).copied().unwrap_or(0)
}

/// 桌面端探活握手可接受的最低守护协议版本（合同 B 的「协议版本下限」）。
/// 线协议 `Hello` 已按精确版本互检；此处下限供新桌面端对老守护做三态判定：
/// 元数据缺失 => 警告放行，版本低于下限 => 拒绝（防误连过旧守护）。
pub(crate) const MIN_PROTOCOL_VERSION: u32 = 1;

/// 由守护实例的 `local_root` 派生实例身份（纯函数）：
/// 标准布局 `~/.ziagent/local` => `"default"`，`~/.ziagent/instances/<name>/local` => `<name>`；
/// 其余形态（`--local-dir`/环境变量自定义根、测试临时目录）返回空串 = 身份未知，
/// 桌面端按「缺失」警告放行，不因自定义目录误杀合法连接。
pub(crate) fn daemon_instance_id_from_local_root(local_root: &Path) -> String {
    if local_root.file_name().and_then(|s| s.to_str()) != Some("local") {
        return String::new();
    }
    let Some(parent) = local_root.parent() else {
        return String::new();
    };
    let parent_name = parent.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if parent_name == ".ziagent" {
        return "default".to_owned();
    }
    let under_instances = parent
        .parent()
        .and_then(|grand| grand.file_name())
        .and_then(|s| s.to_str())
        == Some("instances");
    if under_instances && !parent_name.is_empty() {
        return parent_name.to_owned();
    }
    String::new()
}

/// 探活握手元数据专用 Response id（借既有 `IpcPush::Response` + `RpcBody::Json` 体承载）；
/// 桌面端 `_rpc` 只生成 `rpc_N` 形 id，与此魔数永不冲突；老桌面端对未知 id 的 response 直接忽略。
const HELLO_META_RPC_ID: &str = "__daemon_hello_meta__";

/// 探活握手元数据（连接 ack 的补充帧）：携带实例身份与协议版本下限，供桌面端核验「连到的是不是预期的那个守护实例」。
/// 以魔数 id 的既有 Response 帧承载、且必须在 `HelloAck` 之前发送——老桌面端无此 id 的 pending completer 直接忽略，
/// 新桌面端在 ack 到达前已存下元数据做匹配/不匹配/缺失三态判定（帧序由同一连接保证）。
/// `HelloAck` 枚举本身（ipc/protocol.rs）不在本次写范围，故不给枚举加字段、改以此帧等价承载。
fn build_hello_meta(local_root: &Path) -> serde_json::Value {
    json!({
        "kind": "daemon_hello_meta",
        "instance_id": daemon_instance_id_from_local_root(local_root),
        "local_root": local_root.display().to_string(),
        "protocol_version": PROTOCOL_VERSION,
        "min_protocol_version": MIN_PROTOCOL_VERSION,
        "daemon_pid": std::process::id(),
    })
}

/// `list_sessions` 分页参数窥视结构：typed `IpcRequest::ListSessions`（ipc/protocol.rs）
/// 不在本次写范围、不含分页字段，故在分发前由原始帧窥视 `after`/`limit` 两个可选键。
/// 字段缺失或显式 null 均得 `None`（非分页请求，走旧 dispatch 全量路径）。
#[derive(Deserialize)]
struct ListSessionsPeek {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// 纯函数：窥视帧是否为带分页参数的 `list_sessions`；是则返回 `(after, limit)`，否则 `None`。
fn peek_list_sessions_pagination(bytes: &[u8]) -> Option<(Option<String>, Option<usize>)> {
    let peek: ListSessionsPeek = msgpack::from_slice(bytes).ok()?;
    if peek.kind != "list_sessions" {
        return None;
    }
    if peek.after.is_none() && peek.limit.is_none() {
        return None;
    }
    Some((peek.after, peek.limit))
}

pub struct LocalIpcServer {
    pub unix_socket: PathBuf,
    pub discovery_path: Option<PathBuf>,
    pub token: String,
    gateway: Arc<crate::gateway::GatewayHub>,
    stop: Arc<AtomicBool>,
    listener: UnixListenerHandle,
}

impl LocalIpcServer {
    pub fn gateway(&self) -> &Arc<crate::gateway::GatewayHub> {
        &self.gateway
    }

    pub async fn bind(
        manager: Arc<SessionManager>,
        unix_path: PathBuf,
        discovery_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let gateway = Arc::new(crate::gateway::GatewayHub::new_dormant(manager.clone()));
        manager.bind_self();
        manager.bind_gateway(gateway.clone());
        let stop = Arc::new(AtomicBool::new(false));

        let mgr = manager.clone();
        let gw = gateway.clone();
        let tok = token.clone();
        let session_subs: SessionSubCounts = manager.session_subs();
        let listener = bind_unix_listener(unix_path.clone(), stop.clone(), move |stream| {
            let m = mgr.clone();
            let g = gw.clone();
            let t = tok.clone();
            let sc = session_subs.clone();
            tokio::spawn(async move {
                serve_connection(stream, m, g, t, sc).await;
            });
        })?;

        if let Some(ref disc) = discovery_path {
            let exe_path = std::env::current_exe()
                .ok()
                .map(|p| p.display().to_string());
            let meta = json!({
                "protocol_version": PROTOCOL_VERSION,
                "min_protocol_version": MIN_PROTOCOL_VERSION,
                "instance_id": daemon_instance_id_from_local_root(&manager.local_root),
                "local_root": manager.local_root.display().to_string(),
                "pid": std::process::id(),
                "exe": exe_path,
                "token": token,
                "unix_socket": unix_path.display().to_string(),
                "framing": "zimp-u32le-msgpack",
            });
            crate::http::write_private_file_atomic(
                disc,
                &serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?,
            )
            .map_err(|e| format!("写入 daemon 凭据失败：{e}"))?;
        }

        Ok(Self {
            unix_socket: unix_path,
            discovery_path,
            token,
            gateway,
            stop,
            listener,
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.listener.stop();
        let _ = std::fs::remove_file(&self.unix_socket);
        if let Some(ref disc) = self.discovery_path {
            let _ = std::fs::remove_file(disc);
        }
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn serve_connection(
    stream: UnixIpcStream,
    manager: Arc<SessionManager>,
    gateway: Arc<crate::gateway::GatewayHub>,
    token: String,
    session_subs: SessionSubCounts,
) {
    let (rd, wr) = stream.into_split();
    let reader = BufReader::with_capacity(32 * 1024, rd);
    let (out_tx, out_rx) = mpsc::channel(256);
    let mut writer_task = tokio::spawn(drain_frames(wr, out_rx, std::time::Duration::from_secs(30)));
    run_ipc_session(manager, gateway, token, reader, out_tx, session_subs).await;
    // Give a final reply (including a rejected Hello) a chance to flush, never detach a stuck writer.
    if tokio::time::timeout(std::time::Duration::from_millis(250), &mut writer_task).await.is_err() {
        writer_task.abort();
    }
}

async fn drain_frames<W: tokio::io::AsyncWrite + Unpin>(
    mut wr: W, mut rx: mpsc::Receiver<Vec<u8>>, deadline: std::time::Duration,
) {
    let mut batch = Vec::with_capacity(16);
    while let Some(first) = rx.recv().await {
        let mut bytes = first.len();
        batch.push(first);
        // Only batch ready frames: a backlogged stream needs draining, not an extra sleep.
        while batch.len() < 16 && bytes < 256 * 1024 && let Ok(frame) = rx.try_recv() {
            bytes += frame.len();
            batch.push(frame);
        }
        if !matches!(tokio::time::timeout(deadline, write_frame_batch(&mut wr, &batch)).await, Ok(Ok(()))) {
            break; // A partial frame must never be retried on the same stream.
        }
        batch.clear(); // Release large payloads before waiting for the next push.
    }
}

async fn send_push(tx: &mpsc::Sender<Vec<u8>>, msg: &IpcPush) -> bool {
    match encode_frame(msg) {
        Ok(frame) => tx.send(frame).await.is_ok(),
        Err(_) => false,
    }
}

async fn send_json_rpc<T: Serialize>(
    tx: &mpsc::Sender<Vec<u8>>,
    id: &str,
    res: Result<T, String>,
) -> bool {
    match encode_json_rpc_frame(id, res) {
        Ok(frame) => tx.send(frame).await.is_ok(),
        Err(_) => false,
    }
}

async fn run_ipc_session<R: AsyncRead + Unpin>(
    manager: Arc<SessionManager>,
    gateway: Arc<crate::gateway::GatewayHub>,
    token: String,
    mut reader: R,
    out_tx: mpsc::Sender<Vec<u8>>,
    session_subs: SessionSubCounts,
) {
    // 第一帧必须是 Hello 并校验 token
    let Ok(Ok(Some(first_bytes))) = tokio::time::timeout(
        std::time::Duration::from_secs(10), read_tokio_frame(&mut reader),
    ).await else {
        return;
    };
    let Ok(IpcRequest::Hello {
        protocol_version,
        token: client_token,
        client_name,
    }) = msgpack::from_slice::<IpcRequest>(&first_bytes)
    else {
        crate::daemon_log::write("WARN", "ipc hello rejected: invalid first frame");
        let _ = send_push(
            &out_tx,
            &IpcPush::Error {
                message: "首帧必须为 Hello 认证帧".into(),
            },
        )
        .await;
        return;
    };
    if protocol_version != PROTOCOL_VERSION || !equal_token(client_token.as_bytes(), token.as_bytes())
    {
        crate::daemon_log::write(
            "WARN",
            &format!("ipc hello auth/version mismatch client={client_name} proto={protocol_version}"),
        );
        let _ = send_push(
            &out_tx,
            &IpcPush::Error {
                message: "协议版本或本机令牌无效".into(),
            },
        )
        .await;
        return;
    }
    crate::daemon_log::write(
        "INFO",
        &format!("ipc client connected name={client_name}"),
    );
    let Ok(catalog) = manager.catalog(None).await else {
        return;
    };
    let (default_model, model_catalog, configured_providers) = manager.default_model_overview();
    // 探活握手元数据必须赶在 HelloAck 之前下发（见 build_hello_meta）；发送失败由随后 ack 发送兜底返回。
    let _ = send_push(
        &out_tx,
        &IpcPush::Response {
            id: HELLO_META_RPC_ID.to_owned(),
            ok: true,
            body: Some(RpcBody::Json {
                data: build_hello_meta(&manager.local_root),
            }),
            error: None,
        },
    )
    .await;
    if !send_push(
        &out_tx,
        &IpcPush::HelloAck {
            protocol_version: PROTOCOL_VERSION,
            daemon_pid: std::process::id(),
            catalog,
            default_model,
            model_catalog,
            configured_providers,
        },
    )
    .await
    {
        return;
    }

    let subs: Arc<Mutex<dispatch::SubTables>> = Arc::new(Mutex::new(dispatch::SubTables::default()));
    let pending_pair_platforms: Arc<StdMutex<HashSet<crate::gateway::PlatformId>>> =
        Arc::new(StdMutex::new(HashSet::new()));
    let subscribed_groups = Arc::new(std::sync::RwLock::new(HashSet::<String>::new()));
    let mut group_rx = manager.groups().subscribe();
    let tx_grp = out_tx.clone();
    let grp_filter = subscribed_groups.clone();
    let mgr_grp = manager.clone();
    let group_task = tokio::spawn(async move {
        loop {
            match group_rx.recv().await {
                Ok(event) => {
                    let allow = match &event {
                        GroupPushEvent::GroupsListChanged { .. }
                        | GroupPushEvent::GroupCreated { .. } => true,
                        GroupPushEvent::GroupSnapshot { group_id, .. }
                        | GroupPushEvent::MemberStream { group_id, .. } => grp_filter
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains(group_id),
                    };
                    if allow && !send_push(&tx_grp, &IpcPush::GroupEvent { event }).await {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    while group_rx.try_recv().is_ok() {}
                    if let Ok(groups) = mgr_grp.groups().list_group_summaries() {
                        let event = GroupPushEvent::GroupsListChanged { groups };
                        if !send_push(&tx_grp, &IpcPush::GroupEvent { event }).await {
                            break;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let mut bot_rx = manager.subscribe_bots();
    let tx_bot = out_tx.clone();
    let bot_task = tokio::spawn(async move {
        loop {
            match bot_rx.recv().await {
                Ok(event) => {
                    if !send_push(&tx_bot, &IpcPush::BotEvent { event }).await {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    while bot_rx.try_recv().is_ok() {}
                    let event = serde_json::json!({ "kind": "bots_refresh" });
                    if !send_push(&tx_bot, &IpcPush::BotEvent { event }).await {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let mut catalog_rx = manager.subscribe_catalog();
    let mut model_rx = manager.subscribe_models();
    let mgr_cat = manager.clone();
    let tx_cat = out_tx.clone();
    let cat_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                res = catalog_rx.recv() => {
                    match res {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            while catalog_rx.try_recv().is_ok() {}
                            if let Ok(catalog) = mgr_cat.catalog(None).await
                                && !send_push(&tx_cat, &IpcPush::CatalogChanged { catalog }).await
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                res = model_rx.recv() => {
                    match res {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            while model_rx.try_recv().is_ok() {}
                            let (default_model, model_catalog, configured_providers) =
                                mgr_cat.default_model_overview();
                            let admin = mgr_cat.model_admin_snapshot();
                            if !send_push(
                                &tx_cat,
                                &IpcPush::ModelCatalogChanged {
                                    default_model,
                                    model_catalog,
                                    configured_providers,
                                    admin,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });
    let mut sched_rx = manager.subscribe_schedule_events();
    let mgr_sched = manager.clone();
    let tx_sched = out_tx.clone();
    let sched_task = tokio::spawn(async move {
        loop {
            match sched_rx.recv().await {
                Ok(event) => {
                    if !send_push(&tx_sched, &IpcPush::ScheduleEvent { event }).await {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    while sched_rx.try_recv().is_ok() {}
                    if let Some(sched) = mgr_sched.schedules_if_started() {
                        let jobs = sched.list_jobs().await;
                        let enabled = jobs.iter().filter(|j| j.enabled).count();
                        let event = crate::scheduler::SchedulePushEvent::SchedulesChanged {
                            total: jobs.len(),
                            enabled,
                        };
                        if !send_push(&tx_sched, &IpcPush::ScheduleEvent { event }).await {
                            break;
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let mut gw_rx = gateway.subscribe();
    let gw_push = gateway.clone();
    let tx_gw = out_tx.clone();
    let gateway_task = tokio::spawn(async move {
        loop {
            match gw_rx.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // 合并同一时刻连续触发的多次状态变更，直接推送最新快照
                    while gw_rx.try_recv().is_ok() {}
                    let snapshot = gw_push.snapshot().await;
                    if !send_push(&tx_gw, &IpcPush::GatewayEvent { snapshot }).await {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut ctx = dispatch::IpcSessionCtx {
        manager,
        gateway,
        out_tx: out_tx.clone(),
        session_subs,
        subs,
        pending_pair_platforms,
        subscribed_groups,
        pty_hub: crate::preview_host::PtySessionHub::default(),
        preview_srv: Arc::new(Mutex::new(crate::preview_host::StaticPreviewHost::default())),
    };
    loop {
        // On write failure/timeout, still run all subscription and preview cleanup below.
        let bytes = tokio::select! {
            biased;
            _ = out_tx.closed() => break,
            frame = read_tokio_frame(&mut reader) => match frame {
                Ok(Some(bytes)) => bytes,
                _ => break,
            },
        };
        let req = match msgpack::from_slice::<IpcRequest>(&bytes) {
            Ok(req) => req,
            Err(err) => {
                if !send_push(
                    &out_tx,
                    &IpcPush::Error {
                        message: format!("无法解析请求：{err}"),
                    },
                )
                .await
                {
                    break;
                }
                continue;
            }
        };
        // 分页 list_sessions：typed 请求不含 after/limit（protocol.rs 不在写范围），
        // 故先窥视原始帧；带分页参数时在本层拦截自答（响应体 Json {catalog, next_cursor}，
        // 与 HTTP 分页信封同形），不带则原样落入 dispatch 的旧全量路径，行为不变。
        // 老守护收到带 after/limit 的帧时 typed 解析忽略未知键走全量路径，新桌面端据无 next_cursor 判定为到底。
        if let IpcRequest::ListSessions { id, workspace } = &req
            && let Some((after, limit)) = peek_list_sessions_pagination(&bytes)
        {
            let mgr = ctx.manager.clone();
            let tx = out_tx.clone();
            let id = id.clone();
            let ws = workspace.clone();
            tokio::spawn(async move {
                let res = mgr
                    .catalog_page(ws.as_deref(), after.as_deref(), limit)
                    .await
                    .map(|(catalog, next_cursor)| RpcBody::Json {
                        data: json!({"catalog": catalog, "next_cursor": next_cursor}),
                    });
                let _ = send_push(&tx, &body_rpc_reply(id, res)).await;
            });
            continue;
        }
        let push = dispatch::dispatch_ipc_request(&mut ctx, req).await;
        if let Some(msg) = push
            && !send_push(&out_tx, &msg).await
        {
            break;
        }
    }

    ctx.subs.lock().await.disconnect(&ctx.session_subs);
    let pending_to_cancel: Vec<crate::gateway::PlatformId> = ctx.pending_pair_platforms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .collect();
    for pid in pending_to_cancel {
        ctx.gateway.cancel_pairing_if_pending(pid).await;
    }
    ctx.pty_hub.close_all();
    ctx.preview_srv.lock().await.stop().await;
    cat_task.abort();
    group_task.abort();
    bot_task.abort();
    sched_task.abort();
    gateway_task.abort();
}

fn fail_rpc_reply(id: String, failure: Option<Failure>, error: Option<String>) -> IpcPush {
    IpcPush::Response {
        id,
        ok: false,
        body: failure.map(|f| RpcBody::CommandFailure { failure: f }),
        error,
    }
}

fn body_rpc_reply(id: String, res: Result<RpcBody, String>) -> IpcPush {
    match res {
        Ok(body) => IpcPush::Response { id, ok: true, body: Some(body), error: None },
        Err(e) => IpcPush::Response { id, ok: false, body: None, error: Some(e) },
    }
}

fn spawn_json_rpc<T, F, Fut>(
    manager: &Arc<SessionManager>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    id: String,
    work: F,
) where
    T: Serialize + Send + 'static,
    F: FnOnce(Arc<SessionManager>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>> + Send + 'static,
{
    let mgr = manager.clone();
    let tx = out_tx.clone();
    tokio::spawn(async move {
        let _ = send_json_rpc(&tx, &id, work(mgr).await).await;
    });
}

fn spawn_group_view_rpc<F, Fut>(
    manager: &Arc<SessionManager>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    id: String,
    work: F,
) where
    F: FnOnce(Arc<SessionManager>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<crate::group_store::GroupView, String>> + Send + 'static,
{
    #[derive(Serialize)]
    struct GroupViewWrap {
        view: crate::group_store::GroupView,
    }
    spawn_json_rpc(manager, out_tx, id, |mgr| async move {
        work(mgr).await.map(|view| GroupViewWrap { view })
    });
}

fn json_rpc_reply<T: Serialize>(id: String, res: Result<T, String>) -> IpcPush {
    body_rpc_reply(
        id,
        res.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
            .map(|data| RpcBody::Json { data }),
    )
}

#[derive(Default)]
pub(crate) struct WindowSliceCache {
    full_items: std::sync::Weak<Vec<ziagent_harness::live::DisplayItem>>,
    full_revs: Option<std::sync::Weak<Vec<u64>>>,
    start: usize,
    win_items: Option<Arc<Vec<ziagent_harness::live::DisplayItem>>>,
    win_revs: Option<Arc<Vec<u64>>>,
}

pub(crate) fn slice_window_view(
    full: &View,
    window_start: &mut Option<usize>,
    tail_limit: usize,
    cache: &mut WindowSliceCache,
) -> View {
    let total = full.session.items.len();
    let start = match *window_start {
        Some(prev_start) if prev_start <= total => {
            if full.session.busy && full.session.run_item_start < prev_start {
                let max_span = tail_limit.saturating_mul(2).max(120);
                full.session.run_item_start.max(total.saturating_sub(max_span))
            } else if total.saturating_sub(prev_start) > tail_limit.saturating_mul(2).max(120) {
                // 空闲冻结修复：非 busy 且窗口跨度超过 max_span 时分段前移至 total-max_span，
                // 避免 prev_start 钉死导致窗口随总条目数无限膨胀/过期。
                total.saturating_sub(tail_limit.saturating_mul(2).max(120))
            } else {
                prev_start
            }
        }
        _ => {
            let tail_start = total.saturating_sub(tail_limit);
            if full.session.busy {
                let max_span = tail_limit.saturating_mul(2).max(120);
                tail_start.min(full.session.run_item_start.max(total.saturating_sub(max_span)))
            } else {
                tail_start
            }
        }
    };
    *window_start = Some(start);
    let mut win = full.clone();
    if start > 0 {
        let same_items = cache.start == start
            && cache.full_items.strong_count() > 0
            && std::ptr::eq(cache.full_items.as_ptr(), Arc::as_ptr(&full.session.items));
        let same_revs = match (&cache.full_revs, &full.session.item_revs) {
            (Some(w), Some(r)) => w.strong_count() > 0 && std::ptr::eq(w.as_ptr(), Arc::as_ptr(r)),
            (None, None) => true,
            _ => false,
        };
        if same_items && same_revs && let Some(ref cached_items) = cache.win_items {
            win.session.items = cached_items.clone();
            win.session.item_revs = cache.win_revs.clone();
        } else {
            let sliced_items = Arc::new(full.session.items[start..].to_vec());
            let sliced_revs = full
                .session
                .item_revs
                .as_ref()
                .map(|r| Arc::new(r[start..].to_vec()));
            cache.full_items = Arc::downgrade(&full.session.items);
            cache.full_revs = full.session.item_revs.as_ref().map(Arc::downgrade);
            cache.start = start;
            cache.win_items = Some(sliced_items.clone());
            cache.win_revs = sliced_revs.clone();
            win.session.items = sliced_items;
            win.session.item_revs = sliced_revs;
        }
        win.session.run_item_start = full.session.run_item_start.saturating_sub(start);
    }
    win.session.items_offset = start;
    win.session.total_items = total;
    win
}

pub(crate) const PUSH_WINDOW_MAX_ITEMS: usize = 60;
pub(crate) const PUSH_WINDOW_MAX_BYTES: usize = 256 * 1024;

/// `DisplayItem` 文本近似字节：text（User/Assistant）与 reasoning 文本长度，
/// Tool 取 result/live_tail 文本长度加 arguments 序列化长度之和（近似值，仅用于窗口字节收缩）。
fn display_item_approx_bytes(item: &DisplayItem) -> usize {
    match item {
        DisplayItem::User { text, .. }
        | DisplayItem::Assistant { text, .. }
        | DisplayItem::ReasoningSummary { text, .. } => text.len(),
        DisplayItem::Tool {
            result, arguments, live_tail, ..
        } => {
            result.as_deref().map_or(0, str::len)
                + live_tail.as_deref().map_or(0, str::len)
                + arguments.to_string().len()
        }
    }
}

/// PUSH 字节感知窗口视图：先按 60 条切片（复用 `slice_window_view` 起点状态机），
/// 再按 `DisplayItem` 文本近似字节逐最旧条目丢弃至 <=256 KiB，同时推进 `window_start`。
/// 至少保留最新一条，避免单条超限时发空窗口快照（单帧硬上限由线协议写前封口兜底）。
/// PUSH 路径不保留切片缓存（槽位仅维护 `window_start`），内部用临时缓存借用起点状态机。
pub(crate) fn slice_byte_window_view(full: &View, window_start: &mut Option<usize>) -> View {
    let mut scratch_cache = WindowSliceCache::default();
    let mut win = slice_window_view(full, window_start, PUSH_WINDOW_MAX_ITEMS, &mut scratch_cache);
    let mut approx_bytes: usize = win.session.items.iter().map(display_item_approx_bytes).sum();
    if approx_bytes > PUSH_WINDOW_MAX_BYTES && win.session.items.len() > 1 {
        let item_count = win.session.items.len();
        let mut drop_n = 0usize;
        while approx_bytes > PUSH_WINDOW_MAX_BYTES && drop_n + 1 < item_count {
            approx_bytes -= display_item_approx_bytes(&win.session.items[drop_n]);
            drop_n += 1;
        }
        if drop_n > 0 {
            win.session.items = Arc::new(win.session.items[drop_n..].to_vec());
            let old_revs = win.session.item_revs.take();
            win.session.item_revs = old_revs.and_then(|revs| {
                if revs.len() >= item_count {
                    Some(Arc::new(revs[drop_n..].to_vec()))
                } else {
                    None
                }
            });
            win.session.items_offset += drop_n;
            win.session.run_item_start = win.session.run_item_start.saturating_sub(drop_n);
            *window_start = Some(win.session.items_offset);
        }
    }
    win
}

static NEXT_DESKTOP_STREAM_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

async fn stream_session_deltas(
    session_id: String,
    mut views: watch::Receiver<Arc<View>>,
    out_tx: mpsc::Sender<Vec<u8>>,
    tail_limit: Option<usize>,
) {
    let mut prev: Option<Arc<View>> = None;
    // Only revisions, never retain a second full view. Compare only on window resets.
    let mut sent_revs: Option<Arc<Vec<u64>>> = None;
    let mut window_start: Option<usize> = None;
    let mut slice_cache = WindowSliceCache::default();
    let mut seq = 0u64;
    let epoch = NEXT_DESKTOP_STREAM_EPOCH
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    views.mark_changed(); // 首次订阅也需要立即取当前视图。
    while views.changed().await.is_ok() {
        // 队列满时先等槽位，期间由 watch 合并更新；只从上一份实际入队的视图计算差分。
        let Ok(permit) = out_tx.reserve().await else { return };
        let raw_next = views.borrow_and_update().clone();
        if raw_next.ready {
            let win_next = match tail_limit {
                Some(limit) if limit > 0 => Arc::new(slice_window_view(
                    &raw_next,
                    &mut window_start,
                    limit,
                    &mut slice_cache,
                )),
                _ => raw_next.clone(),
            };
            if let Some(mut patch) = diff_view(prev.as_deref(), &win_next, seq + 1) {
                match &mut patch {
                    ViewPatch::Snapshot {
                        subscription_epoch,
                        base_seq,
                        seq: snap_seq,
                        ..
                    } => {
                        *subscription_epoch = epoch;
                        *base_seq = *snap_seq;
                    }
                    ViewPatch::Delta { delta } => {
                        delta.subscription_epoch = epoch;
                        delta.base_seq = seq;
                    }
                }
                let start = win_next.session.items_offset;
                let revs = raw_next.session.item_revs.as_ref();
                let stable_history = (start > 0 && matches!(patch, ViewPatch::Snapshot { .. }))
                    .then(|| sent_revs.as_ref().zip(revs).is_some_and(|(old, new)| {
                        old.len() <= new.len() && start <= old.len() && old[..start] == new[..start]
                    }));
                let Ok(frame) = encode_frame(&IpcPush::Patch {
                    session_id: session_id.clone(),
                    stable_history,
                    patch: Box::new(patch),
                }) else { return };
                permit.send(frame);
                seq += 1;
                sent_revs = revs.cloned();
                prev = Some(win_next);
            }
        }
        if raw_next.closed {
            return;
        }
    }
}

#[cfg(test)]
mod stream_tests;

#[cfg(test)]
mod hello_meta_and_pagination_tests {
    use super::*;

    #[test]
    fn instance_id_derived_from_standard_local_root_layouts() {
        assert_eq!(
            daemon_instance_id_from_local_root(Path::new("/home/u/.ziagent/local")),
            "default"
        );
        assert_eq!(
            daemon_instance_id_from_local_root(Path::new("/home/u/.ziagent/instances/dev/local")),
            "dev"
        );
        // 自定义根 / 非 local 尾：未知（空串），桌面端警告放行而非误拒。
        assert_eq!(
            daemon_instance_id_from_local_root(Path::new("/tmp/custom-root/local")),
            ""
        );
        assert_eq!(
            daemon_instance_id_from_local_root(Path::new("/home/u/.ziagent")),
            ""
        );
    }

    #[test]
    fn hello_meta_carries_instance_and_protocol_floor() {
        let meta = build_hello_meta(Path::new("/home/u/.ziagent/instances/dev/local"));
        assert_eq!(meta["kind"], "daemon_hello_meta");
        assert_eq!(meta["instance_id"], "dev");
        assert_eq!(meta["protocol_version"], PROTOCOL_VERSION);
        assert_eq!(meta["min_protocol_version"], MIN_PROTOCOL_VERSION);
        assert!(meta["daemon_pid"].is_number());
    }

    fn peek_bytes(map: serde_json::Value) -> Vec<u8> {
        msgpack::to_vec(&map).expect("encode peek fixture")
    }

    #[test]
    fn peek_detects_pagination_params_only_when_present() {
        let paged = peek_bytes(json!({"type": "list_sessions", "id": "1", "after": "s1", "limit": 2}));
        assert_eq!(
            peek_list_sessions_pagination(&paged),
            Some((Some("s1".to_owned()), Some(2)))
        );
        // 仅 limit / 仅 after 亦为分页请求。
        let only_limit = peek_bytes(json!({"type": "list_sessions", "id": "1", "limit": 5}));
        assert_eq!(
            peek_list_sessions_pagination(&only_limit),
            Some((None, Some(5)))
        );
        let only_after = peek_bytes(json!({"type": "list_sessions", "id": "1", "after": "s9"}));
        assert_eq!(
            peek_list_sessions_pagination(&only_after),
            Some((Some("s9".to_owned()), None))
        );
        // 无参数 / 显式 null / 非 list_sessions：非分页，走旧 dispatch。
        let plain = peek_bytes(json!({"type": "list_sessions", "id": "1"}));
        assert_eq!(peek_list_sessions_pagination(&plain), None);
        let nulls = peek_bytes(json!({"type": "list_sessions", "id": "1", "after": null, "limit": null}));
        assert_eq!(peek_list_sessions_pagination(&nulls), None);
        let other = peek_bytes(json!({"type": "ping", "after": "s1"}));
        assert_eq!(peek_list_sessions_pagination(&other), None);
    }
}
