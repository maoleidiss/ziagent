//! PC ↔ PC 加密网状节点协同（Win / Mac / Linux 同一单栈 `iroh 1.6` QUIC 互联）：
//! - **闲置零内存**：默认 `Dormant`，无 `trusted_peers.json` 时不初始化 `iroh::Endpoint`、不占线程与内存；
//! - **跨机传讯与委派**：支持桌面端及 Agent（按需加载 `peer_node`）向其他已配对电脑查看会话、发消息、异步委派任务（`<peer_report>` 回调唤醒）与双向个人空间向量同步。
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock as StdRwLock, Weak};
use std::time::Duration;

use futures::future::BoxFuture;
use iroh::endpoint::{Connection, presets};
use iroh::Endpoint;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use ziagent_harness::agent_comms::{EnvelopeKind, ProofStatus};
use ziagent_harness::command_service::{Command, CommandRequest, InputMode};
use ziagent_harness::peer_mesh_tool::{PeerNodeAction, PeerNodeArgs, PeerNodeHandler};
use ziagent_harness::usage::now_ms;
use ziagent_iroh_wire::{
    QrRootV2, ZI_MOBILE_ALPN, build_endpoint_addr, generate_ephemeral_secret, low_mem_quic_config,
};

use crate::agent_bus::{BusEnvelope, BusTarget};
use crate::daemon::{OpenSessionParams, SessionManager};
use crate::iroh_remote::load_or_create_secret_key;
use crate::pairing::local_host_name;
use crate::personal_space::{DEFAULT_SYNC_PAGE_LIMIT, SyncOp, SyncVectorExchangeResponse};
use crate::protocol::{ClientKind, ClientPlatform, ClientProfile, FormFactor};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrustedPeerRecord {
    pub peer_id: String,
    pub endpoint_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub direct_addrs: Vec<String>,
    pub device_token: String,
    pub host_name: String,
    #[serde(default = "default_os")]
    pub os: String,
    pub added_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
}

fn default_os() -> String {
    "unknown".to_owned()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrustedPeerView {
    pub peer_id: String,
    pub endpoint_id: String,
    pub host_name: String,
    pub os: String,
    pub connected: bool,
    pub added_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct RedeemBody {
    device_id: String,
    token: String,
}

pub struct PeerMeshHub {
    store_path: PathBuf,
    key_path: Option<PathBuf>,
    peers: StdRwLock<Option<Vec<TrustedPeerRecord>>>,
    endpoint: Mutex<Option<Endpoint>>,
    conns: Mutex<HashMap<String, Connection>>,
    manager: OnceLock<Weak<SessionManager>>,
}

impl PeerMeshHub {
    /// 构造默认休眠态 `PeerMeshHub`（不读磁盘、不初始化 `iroh::Endpoint`）。
    pub fn new_dormant(store_path: Option<PathBuf>, key_path: Option<PathBuf>) -> Self {
        let store_path = store_path.unwrap_or_else(|| {
            ziagent_core::paths::resolve_local_dir(None)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("trusted_peers.json")
        });
        Self {
            store_path,
            key_path,
            peers: StdRwLock::new(None),
            endpoint: Mutex::new(None),
            conns: Mutex::new(HashMap::new()),
            manager: OnceLock::new(),
        }
    }

    pub fn bind_manager(&self, mgr: Weak<SessionManager>) {
        let _ = self.manager.set(mgr);
    }

    pub fn manager_weak(&self) -> Weak<SessionManager> {
        self.manager.get().cloned().unwrap_or_default()
    }

    pub fn has_peers(&self) -> bool {
        if let Some(list) = self.peers.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return !list.is_empty();
        }
        std::fs::metadata(&self.store_path).is_ok_and(|m| m.len() > 4)
    }

    fn ensure_loaded(&self) -> Vec<TrustedPeerRecord> {
        {
            let guard = self.peers.read().unwrap_or_else(|e| e.into_inner());
            if let Some(list) = guard.as_ref() {
                return list.clone();
            }
        }
        let loaded = std::fs::read(&self.store_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<TrustedPeerRecord>>(&b).ok())
            .unwrap_or_default();
        let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(loaded.clone());
        }
        guard.clone().unwrap_or_default()
    }

    fn persist_peers(&self, list: &[TrustedPeerRecord]) {
        if let Ok(bytes) = serde_json::to_vec_pretty(list) {
            let _ = crate::http::write_private_file_atomic(&self.store_path, &bytes);
        }
    }

    pub fn local_node_info(&self) -> Value {
        let ep_id = load_or_create_secret_key(self.key_path.as_deref())
            .map(|k| k.public().to_string())
            .unwrap_or_default();
        json!({
            "host_name": local_host_name(),
            "os": std::env::consts::OS,
            "endpoint_id": ep_id,
        })
    }

    pub async fn list_peers(&self) -> Vec<TrustedPeerView> {
        let list = self.ensure_loaded();
        let conns = self.conns.lock().await;
        list.into_iter()
            .map(|p| {
                let connected = conns
                    .get(&p.endpoint_id)
                    .is_some_and(|c| c.close_reason().is_none());
                TrustedPeerView {
                    peer_id: p.peer_id,
                    endpoint_id: p.endpoint_id,
                    host_name: p.host_name,
                    os: p.os,
                    connected,
                    added_at_ms: p.added_at_ms,
                    last_seen_ms: p.last_seen_ms,
                }
            })
            .collect()
    }

    pub fn find_peer(&self, peer_ref: &str) -> Option<TrustedPeerRecord> {
        let needle = peer_ref.trim();
        if needle.is_empty() {
            return None;
        }
        let lower = needle.to_ascii_lowercase();
        let list = self.ensure_loaded();
        list.into_iter().find(|p| {
            p.peer_id == needle
                || p.endpoint_id == needle
                || p.host_name.eq_ignore_ascii_case(needle)
                || p.host_name.to_ascii_lowercase().contains(&lower)
                || p.endpoint_id.starts_with(needle)
        })
    }

    pub async fn remove_peer(&self, peer_ref: &str) -> bool {
        let target_ep = {
            let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
            let list = guard.get_or_insert_with(|| {
                std::fs::read(&self.store_path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Vec<TrustedPeerRecord>>(&b).ok())
                    .unwrap_or_default()
            });
            let idx = list.iter().position(|p| {
                p.peer_id == peer_ref
                    || p.endpoint_id == peer_ref
                    || p.host_name.eq_ignore_ascii_case(peer_ref)
            });
            let Some(i) = idx else {
                return false;
            };
            let removed = list.remove(i);
            self.persist_peers(list);
            removed.endpoint_id
        };
        if let Some(c) = self.conns.lock().await.remove(&target_ep) {
            c.close(0u32.into(), b"peer-removed");
        }
        true
    }

    async fn ensure_endpoint(&self) -> Result<Endpoint, String> {
        let mut guard = self.endpoint.lock().await;
        if let Some(ref ep) = *guard {
            return Ok(ep.clone());
        }
        let secret = load_or_create_secret_key(self.key_path.as_deref())
            .unwrap_or_else(|_| generate_ephemeral_secret());
        // 纯直连硬拒绝：恒 Minimal 预设，不使用 n0/任何中继。
        let mut builder = Endpoint::builder(presets::Minimal);
        if cfg!(test) {
            builder = builder
                .clear_ip_transports()
                .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
                .map_err(|e| format!("绑定测试回环 QUIC 地址失败：{e}"))?;
        }
        let ep = builder
            .secret_key(secret)
            .transport_config(low_mem_quic_config())
            .bind()
            .await
            .map_err(|e| format!("初始化 PC 协同 QUIC 节点失败：{e}"))?;
        *guard = Some(ep.clone());
        Ok(ep)
    }

    async fn connect_to_peer(
        &self,
        peer: &TrustedPeerRecord,
    ) -> Result<Connection, String> {
        if let Some(existing) = self.conns.lock().await.get(&peer.endpoint_id).cloned()
            && existing.close_reason().is_none()
        {
            return Ok(existing);
        }
        let ep = self.ensure_endpoint().await?;
        // 纯直连硬拒绝：不把历史落盘的 relay_url 注入连接地址（字段仅保留以兼容旧 trusted_peers.json 结构）。
        let addr = build_endpoint_addr(&peer.endpoint_id, None, &peer.direct_addrs)?;
        let conn = tokio::time::timeout(Duration::from_secs(12), ep.connect(addr, ZI_MOBILE_ALPN))
            .await
            .map_err(|_| format!("连接电脑 {} 超时", peer.host_name))?
            .map_err(|e| format!("连接电脑 {} 失败：{e}", peer.host_name))?;
        self.conns
            .lock()
            .await
            .insert(peer.endpoint_id.clone(), conn.clone());
        Ok(conn)
    }

    /// 扫码/粘贴配对载荷与另一台 ZiAgent 电脑（Win / Mac / Linux）建立可信互联。
    pub async fn pair_with_qr(
        &self,
        qr_json: &str,
    ) -> Result<TrustedPeerRecord, String> {
        let parsed: QrRootV2 =
            serde_json::from_str(qr_json).map_err(|e| format!("配对载荷 JSON 无效：{e}"))?;
        if parsed.v != 2 {
            return Err(format!("不支持的配对协议版本 v={}", parsed.v));
        }
        let iroh_info = parsed
            .iroh
            .ok_or_else(|| "配对载荷缺少 iroh 节点信息".to_owned())?;
        let addr = build_endpoint_addr(&iroh_info.id, None, &iroh_info.addrs)?;
        let ep = self.ensure_endpoint().await?;
        let conn = tokio::time::timeout(Duration::from_secs(12), ep.connect(addr, ZI_MOBILE_ALPN))
            .await
            .map_err(|_| "PC 互联配对连接超时".to_owned())?
            .map_err(|e| format!("PC 互联配对连接失败：{e}"))?;

        let my_name = format!("{} ({})", local_host_name(), std::env::consts::OS);
        let req_body = serde_json::to_vec(&json!({ "device_name": my_name })).unwrap_or_default();
        let path = format!("/v1/auth/connect/{}", parsed.code.trim());
        let (status, resp_body) =
            exchange_rpc_on_conn(&conn, "POST", &path, None, HashMap::new(), &req_body).await?;
        if status < 200 || status >= 300 {
            let msg = String::from_utf8_lossy(&resp_body);
            return Err(format!("PC 互联配对兑换失败（{status}）：{msg}"));
        }
        let redeemed: RedeemBody = serde_json::from_slice(&resp_body)
            .map_err(|e| format!("解析 PC 互联令牌失败：{e}"))?;

        let mut peer_os = "unknown".to_owned();
        let mut peer_host = parsed.host;
        if let Ok((st2, body2)) =
            exchange_rpc_on_conn(&conn, "GET", "/v1/peers", Some(&redeemed.token), HashMap::new(), &[])
                .await
            && (200..300).contains(&st2)
            && let Ok(val) = serde_json::from_slice::<Value>(&body2)
            && let Some(local) = val.get("local")
        {
            if let Some(os) = local.get("os").and_then(Value::as_str) {
                peer_os = os.to_owned();
            }
            if let Some(hn) = local.get("host_name").and_then(Value::as_str)
                && !hn.trim().is_empty()
            {
                peer_host = hn.trim().to_owned();
            }
        }

        self.conns.lock().await.insert(iroh_info.id.clone(), conn);
        let rec = TrustedPeerRecord {
            peer_id: redeemed.device_id,
            endpoint_id: iroh_info.id,
            relay_url: None,
            direct_addrs: iroh_info.addrs,
            device_token: redeemed.token,
            host_name: if peer_host.is_empty() {
                "ZiAgent-Peer".into()
            } else {
                peer_host
            },
            os: peer_os,
            added_at_ms: now_ms(),
            last_seen_ms: Some(now_ms()),
        };

        {
            let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
            let list = guard.get_or_insert_with(|| {
                std::fs::read(&self.store_path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Vec<TrustedPeerRecord>>(&b).ok())
                    .unwrap_or_default()
            });
            list.retain(|p| p.endpoint_id != rec.endpoint_id);
            list.push(rec.clone());
            self.persist_peers(list);
        }
        Ok(rec)
    }

    pub async fn rpc_peer(
        &self,
        peer_ref: &str,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let peer = self
            .find_peer(peer_ref)
            .ok_or_else(|| format!("未找到已配对电脑：{peer_ref}"))?;
        let req_bytes = match body {
            Some(v) => serde_json::to_vec(v).map_err(|e| e.to_string())?,
            None => Vec::new(),
        };
        for attempt in 0..2 {
            let conn = self.connect_to_peer(&peer).await?;
            match exchange_rpc_on_conn(
                &conn,
                method,
                path,
                Some(&peer.device_token),
                HashMap::new(),
                &req_bytes,
            )
            .await
            {
                Ok((status, resp_bytes)) => {
                    let parsed = serde_json::from_slice::<Value>(&resp_bytes)
                        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&resp_bytes) }));
                    if status >= 200 && status < 300 {
                        let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
                        if let Some(list) = guard.as_mut()
                            && let Some(p) = list.iter_mut().find(|x| x.endpoint_id == peer.endpoint_id)
                        {
                            p.last_seen_ms = Some(now_ms());
                        }
                        return Ok((status, parsed));
                    }
                    let msg = parsed
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("远程电脑请求失败");
                    return Err(format!("远程电脑 {} 返回 {status}：{msg}", peer.host_name));
                }
                Err(_) if attempt == 0 => {
                    self.conns.lock().await.remove(&peer.endpoint_id);
                }
                Err(e) => return Err(e),
            }
        }
        Err("远程电脑 RPC 重试后仍失败".into())
    }

    /// 优先通过 iroh `0x02 STREAM_PUSH` 实时监听远程会话完成（零轮询、毫秒级回调）；不支持或断链时自动退化至轻量指数退避 RPC 检查。
    pub async fn wait_remote_session_idle(
        &self,
        peer_ref: &str,
        remote_sid: &str,
        deadline: tokio::time::Instant,
    ) -> Result<Value, String> {
        if let Some(peer) = self.find_peer(peer_ref)
            && let Ok(conn) = self.connect_to_peer(&peer).await
            && let Ok((mut send, mut recv)) = conn.open_bi().await
        {
            let auth = json!({
                "token": peer.device_token,
                "session_id": remote_sid,
            });
            let auth_bytes = serde_json::to_vec(&auth).unwrap_or_default();
            let push_ok = send.write_all(&[crate::iroh_remote::STREAM_PUSH]).await.is_ok()
                && send
                    .write_all(&(auth_bytes.len() as u32).to_be_bytes())
                    .await
                    .is_ok()
                && send.write_all(&auth_bytes).await.is_ok();
            if push_ok {
                let mut saw_busy = false;
                loop {
                    let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if rem.is_zero() {
                        return Err("远程电脑任务等待超时，仍在后台运行".into());
                    }
                    let frame_res = tokio::time::timeout(rem, async {
                        let mut len_buf = [0u8; 4];
                        recv.read_exact(&mut len_buf).await.ok()?;
                        let len = u32::from_be_bytes(len_buf) as usize;
                        if len == 0 || len > 8 * 1024 * 1024 {
                            return None;
                        }
                        let mut payload = vec![0u8; len];
                        recv.read_exact(&mut payload).await.ok()?;
                        serde_json::from_slice::<Value>(&payload).ok()
                    })
                    .await;
                    let Ok(Some(msg)) = frame_res else {
                        break;
                    };
                    match msg.get("type").and_then(Value::as_str) {
                        Some("unauthorized") => break,
                        Some("session")
                            if msg.get("session_id").and_then(Value::as_str) == Some(remote_sid) =>
                        {
                            let busy = msg
                                .get("view")
                                .and_then(|v| v.get("busy"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if busy {
                                saw_busy = true;
                            } else {
                                let _ = send.finish();
                                return Ok(json!({
                                    "session": msg.get("view").cloned().unwrap_or(Value::Null),
                                    "error": msg.get("error").cloned().unwrap_or(Value::Null),
                                }));
                            }
                        }
                        Some("delta")
                            if msg.get("session_id").and_then(Value::as_str) == Some(remote_sid) =>
                        {
                            if let Some(busy) = msg
                                .get("delta")
                                .and_then(|d| d.get("busy"))
                                .and_then(Value::as_bool)
                            {
                                if busy {
                                    saw_busy = true;
                                } else if saw_busy {
                                    let _ = send.finish();
                                    let path = format!("/v1/sessions/{remote_sid}");
                                    return self
                                        .rpc_peer(peer_ref, "GET", &path, None)
                                        .await
                                        .map(|(_, v)| v);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        // 回退路径：指数退避轻量检查（1.5s -> 3s -> 5s），绝不产生高频 900ms 轮询风暴。
        let mut backoff_ms = 1500u64;
        loop {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                return Err("远程电脑任务等待超时，仍在后台运行".into());
            }
            tokio::time::sleep(rem.min(Duration::from_millis(backoff_ms))).await;
            backoff_ms = (backoff_ms * 2).min(5000);
            let path = format!("/v1/sessions/{remote_sid}");
            let (_, view) = self.rpc_peer(peer_ref, "GET", &path, None).await?;
            let sess = view.get("session").unwrap_or(&view);
            if !sess.get("busy").and_then(Value::as_bool).unwrap_or(false) {
                return Ok(view);
            }
        }
    }

    /// 跨 PC 双向向量同步个人空间（Moments / Notes / Profile），避免多电脑间重复 AI 评论与游标串号。
    pub async fn sync_personal_with_peer(
        &self,
        peer_ref: &str,
    ) -> Result<Value, String> {
        let mgr = self
            .manager
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "SessionManager 已关闭".to_owned())?;
        let space = mgr.personal();
        let peer = self
            .find_peer(peer_ref)
            .ok_or_else(|| format!("未找到已配对电脑：{peer_ref}"))?;
        let local_node_id = space.node_id();
        let mut peer_cursors: BTreeMap<String, u64> = BTreeMap::new();
        let mut total_pushed = 0usize;
        let mut total_pulled = 0usize;

        for _round in 0..24 {
            let local_cursors = space.origin_cursors();
            let outbound = space.pull_ops_vector(&peer_cursors, DEFAULT_SYNC_PAGE_LIMIT);
            let req = json!({
                "cursors": local_cursors,
                "ops": outbound.ops.iter().map(|op| {
                    let mut c = op.clone();
                    c.device_id = format!("peer_{local_node_id}");
                    c
                }).collect::<Vec<SyncOp>>(),
                "limit": DEFAULT_SYNC_PAGE_LIMIT,
            });
            total_pushed += outbound.ops.len();
            let (_st, resp_val) = self
                .rpc_peer(peer_ref, "POST", "/v1/personal/sync/exchange", Some(&req))
                .await?;
            let ex: SyncVectorExchangeResponse = serde_json::from_value(resp_val)
                .map_err(|e| format!("解析跨机同步响应失败：{e}"))?;
            peer_cursors = ex.cursors;
            if !ex.ops.is_empty() {
                let incoming: Vec<SyncOp> = ex
                    .ops
                    .into_iter()
                    .map(|mut o| {
                        o.device_id = format!("peer_{}", ex.node_id);
                        o
                    })
                    .collect();
                let pushed = space.push_ops(incoming, None)?;
                total_pulled += pushed.applied;
            }
            if !ex.has_more && !outbound.has_more {
                break;
            }
        }
        Ok(json!({
            "peer": peer.host_name,
            "endpoint_id": peer.endpoint_id,
            "pushed_ops": total_pushed,
            "pulled_applied": total_pulled,
        }))
    }

    pub async fn shutdown(&self) {
        for (_, c) in self.conns.lock().await.drain() {
            c.close(0u32.into(), b"shutdown");
        }
        if let Some(ep) = self.endpoint.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_millis(400), ep.close()).await;
        }
    }
}

pub(crate) struct PeerNodeBridgeImpl {
    mesh: Arc<PeerMeshHub>,
    session_id: OnceLock<String>,
}

impl PeerNodeBridgeImpl {
    pub(crate) fn new(mesh: Arc<PeerMeshHub>, session_id: Option<String>) -> Arc<Self> {
        let lock = OnceLock::new();
        if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
            let _ = lock.set(sid);
        }
        Arc::new(Self { mesh, session_id: lock })
    }

    pub(crate) fn set_session_id(&self, sid: String) {
        let _ = self.session_id.set(sid);
    }
}

impl PeerNodeHandler for PeerNodeBridgeImpl {
    fn invoke(&self, args: PeerNodeArgs) -> BoxFuture<'static, Result<Value, String>> {
        let mesh = self.mesh.clone();
        let mgr_weak = mesh.manager_weak();
        let caller_sid = self.session_id.get().cloned().unwrap_or_default();
        Box::pin(async move {
            match args.action {
                PeerNodeAction::ListPeers => Ok(json!({
                    "local": mesh.local_node_info(),
                    "peers": mesh.list_peers().await,
                })),
                PeerNodeAction::ListSessions => {
                    let peer = args.peer.as_deref().ok_or("list_sessions 需要指定 peer")?;
                    let (_st, val) = mesh.rpc_peer(peer, "GET", "/v1/sessions", None).await?;
                    Ok(val)
                }
                PeerNodeAction::InspectSession => {
                    let peer = args.peer.as_deref().ok_or("inspect_session 需要指定 peer")?;
                    let sid = args.session_id.as_deref().ok_or("inspect_session 需要指定 session_id")?;
                    let path = format!("/v1/sessions/{sid}");
                    let (_st, val) = mesh.rpc_peer(peer, "GET", &path, None).await?;
                    Ok(val)
                }
                PeerNodeAction::SendMessage => {
                    let peer = args.peer.as_deref().ok_or("send_message 需要指定 peer")?;
                    let msg = args
                        .message
                        .as_deref()
                        .or(args.instructions.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("send_message 需要提供 message")?;
                    let body = json!({
                        "session_id": args.session_id,
                        "workspace": args.workspace,
                        "message": msg,
                        "mode": args.mode.unwrap_or_else(|| "steer".into()),
                        "sender_host": local_host_name(),
                    });
                    let (_st, val) = mesh
                        .rpc_peer(peer, "POST", "/v1/peers/incoming-message", Some(&body))
                        .await?;
                    Ok(val)
                }
                PeerNodeAction::DelegateTask => {
                    let peer_ref = args.peer.as_deref().ok_or("delegate_task 需要指定 peer")?;
                    let instructions = args
                        .instructions
                        .as_deref()
                        .or(args.message.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or("delegate_task 需要提供 instructions")?
                        .to_owned();
                    let title = args
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("跨机协同任务")
                        .to_owned();
                    let body = json!({
                        "session_id": args.session_id,
                        "workspace": args.workspace,
                        "title": title,
                        "message": instructions,
                        "mode": "steer",
                        "sender_host": local_host_name(),
                    });
                    let (_st, resp) = mesh
                        .rpc_peer(peer_ref, "POST", "/v1/peers/incoming-message", Some(&body))
                        .await?;
                    let remote_sid = resp
                        .get("session_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let peer_label = resp
                        .get("host_name")
                        .and_then(Value::as_str)
                        .unwrap_or(peer_ref)
                        .to_owned();

                    if !remote_sid.is_empty() && !caller_sid.is_empty() {
                        let mesh_w = mesh.clone();
                        let peer_key = peer_ref.to_owned();
                        let rsid = remote_sid.clone();
                        let title_w = title.clone();
                        let peer_label_w = peer_label.clone();
                        tokio::spawn(async move {
                            let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
                            let mut final_summary = String::new();
                            let mut final_status = "done";
                            match mesh_w
                                .wait_remote_session_idle(&peer_key, &rsid, deadline)
                                .await
                            {
                                Ok(view) => {
                                    let sess = view.get("session").unwrap_or(&view);
                                    if let Some(err) = view
                                        .get("error")
                                        .or_else(|| sess.get("error"))
                                        .and_then(Value::as_str)
                                        && !err.is_empty()
                                    {
                                        final_status = "failed";
                                        final_summary = err.to_owned();
                                    } else if let Some(items) =
                                        sess.get("items").and_then(Value::as_array)
                                    {
                                        for item in items.iter().rev() {
                                            if item.get("kind").and_then(Value::as_str)
                                                == Some("assistant")
                                                && let Some(t) =
                                                    item.get("text").and_then(Value::as_str)
                                            {
                                                final_summary = t.chars().take(1800).collect();
                                                break;
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    final_status = if err.contains("超时") {
                                        "timeout"
                                    } else {
                                        "failed"
                                    };
                                    final_summary = err;
                                }
                            }
                            if let Some(mgr) = mgr_weak.upgrade() {
                                let from_sid = format!("peer:{peer_label_w}");
                                mgr.agent_bus().grant_session_pair(&from_sid, &caller_sid);
                                let report = format!(
                                    "<peer_report peer=\"{peer_label_w}\" session=\"{rsid}\" title=\"{title_w}\" status=\"{final_status}\">\n{}\n</peer_report>",
                                    if final_summary.is_empty() {
                                        "远程电脑已完成执行".to_owned()
                                    } else {
                                        final_summary
                                    }
                                );
                                let _ = mgr
                                    .send_bus_envelope(BusEnvelope {
                                        id: String::new(),
                                        from_session: from_sid,
                                        from_handle: peer_label_w,
                                        target: BusTarget::Session {
                                            session_id: caller_sid.clone(),
                                        },
                                        kind: EnvelopeKind::Handoff,
                                        urgent: false,
                                        summary: report,
                                        refs: Vec::new(),
                                        proof: ProofStatus::Unverified,
                                        created_at_ms: 0,
                                    })
                                    .await;
                            }
                        });
                    }
                    Ok(json!({
                        "status": "delegated",
                        "peer": peer_label,
                        "remote_session_id": remote_sid,
                        "title": title,
                    }))
                }
                PeerNodeAction::SyncPersonal => {
                    let peer = args.peer.as_deref().ok_or("sync_personal 需要指定 peer")?;
                    mesh.sync_personal_with_peer(peer).await
                }
            }
        })
    }
}

/// 供本机或远端 PC 入站投递跨机消息：自动打开/复用目标会话并投递指令。
pub(crate) async fn handle_incoming_peer_message(
    manager: &Arc<SessionManager>,
    session_id: Option<String>,
    workspace: Option<String>,
    title: Option<String>,
    message: String,
    mode: Option<String>,
    sender_host: Option<String>,
) -> Result<Value, String> {
    let clean = message.trim();
    if clean.is_empty() {
        return Err("跨机消息内容不能为空".into());
    }
    let sid = match session_id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
        Some(existing) => existing,
        None => {
            let ws_path = workspace
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let summary = manager
                .open_or_attach(OpenSessionParams {
                    workspace: ws_path,
                    name: title
                        .as_deref()
                        .map(|t| format!("peer_{}", t.chars().take(18).collect::<String>())),
                    client: ClientProfile {
                        kind: ClientKind::Rpc,
                        interactive: false,
                        supports_images: false,
                        sidebar_preview: false,
                        visual_components: false,
                        prompt_hint: None,
                        platform: current_client_platform(),
                        form_factor: FormFactor::Desktop,
                    },
                    ..Default::default()
                })
                .await?;
            summary.session_id
        }
    };
    let input_mode = match mode.as_deref() {
        Some("queue") => InputMode::Queue,
        _ => InputMode::Steer,
    };
    let prefix = sender_host
        .map(|h| h.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(|h| format!("[来自互联电脑 {h}] "))
        .unwrap_or_default();
    let _reply = manager
        .dispatch(
            &sid,
            CommandRequest {
                request_id: Some(format!("peer-{}", uuid::Uuid::new_v4().simple())),
                command: Command::Submit {
                    text: format!("{prefix}{clean}"),
                    images: Vec::new(),
                    attachments: Vec::new(),
                    mode: input_mode,
                    effort: None,
                },
            },
        )
        .await?;
    Ok(json!({
        "ok": true,
        "session_id": sid,
        "host_name": local_host_name(),
        "os": std::env::consts::OS,
    }))
}

fn current_client_platform() -> ClientPlatform {
    match std::env::consts::OS {
        "windows" => ClientPlatform::Windows,
        "macos" => ClientPlatform::Macos,
        "linux" => ClientPlatform::Linux,
        _ => ClientPlatform::Unknown,
    }
}

async fn exchange_rpc_on_conn(
    conn: &Connection,
    method: &str,
    path: &str,
    token: Option<&str>,
    headers: HashMap<String, String>,
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let resp = ziagent_iroh_wire::exchange_rpc_on_conn(
        conn,
        method,
        path,
        token,
        headers,
        body,
        Duration::from_secs(10),
        Duration::from_secs(30),
    )
    .await
    .map_err(ziagent_iroh_wire::RpcConnError::into_message)?;
    Ok((resp.status, resp.body))
}
