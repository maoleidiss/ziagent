//! 移动端单栈嵌入式 `iroh 1.6` E2EE QUIC 自适应客户端内核。
//! 同时向 Kotlin `ZiLinkService`（JNI，Slot 0 后台原生通知/网络切换）与 Flutter UI（C-ABI `dart:ffi`，Slot 1 实时渲染）
//! 暴露同一进程内单例连接，彻底消除双连接与后台无头 FlutterEngine 内存开销。

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, SecretKey, TransportAddr};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, mpsc};
use tokio::task::JoinHandle;
pub use ziagent_iroh_wire::{
    MAX_PUSH_FRAME_BYTES, PushAuthHeader, PushControlOp, RpcResponse, STREAM_PUSH, STREAM_RPC,
    ZI_MOBILE_ALPN, low_mem_quic_config, write_stream_header_json,
};
use ziagent_iroh_wire::{
    QrRootV2, RpcConnError, build_endpoint_addr,
};

pub mod ffi;
#[cfg(target_os = "android")]
mod jni_android;
mod push;
#[cfg(test)]
mod net_tests;

const EVENT_QUEUE_CAP: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkConfig {
    pub peer_endpoint_id: String,
    #[serde(default)]
    pub direct_addrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    pub device_token: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl LinkConfig {
    fn same_identity_mode(&self, other: &Self) -> bool {
        self.peer_endpoint_id == other.peer_endpoint_id
            && self.device_token == other.device_token
            && self.device_id == other.device_id
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MultiLinkConfig {
    #[serde(default)]
    pub primary_host_id: Option<String>,
    #[serde(default)]
    pub active_host_id: Option<String>,
    #[serde(default)]
    pub hosts: Vec<LinkConfig>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LinkTelemetry {
    pub state: String,
    pub path_type: String,
    pub rtt_ms: Option<u64>,
    /// 应用层 Ping/Pong 实测 RTT EMA（与 QUIC 路径 RTT 互补，反映整条 Push 通道真实往返）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ping_rtt_ms: Option<u64>,
    /// 实测抖动 EMA（相邻 RTT 偏差的指数滑动平均，毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jitter_ms: Option<u64>,
    /// 最近一次成功建连耗时（毫秒），诊断报告用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_ms: Option<u64>,
    pub host_name: String,
    pub peer_endpoint_id: String,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// STUN 预探对称 NAT 提示（多台 STUN 服务器映射端口不一致多半为对称型/CGNAT）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nat_symmetric: Option<bool>,
    /// 最近一次直连升级探针结果（如 direct-ok·s2 / fail·s2 / seen-direct-not-selected）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub probe_last: String,
    /// 本机端点当前直连地址清单（诊断对照用）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_addrs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QrPairResult {
    pub device_id: String,
    pub name: String,
    pub token: String,
    pub expires_at_ms: u64,
    pub peer_endpoint_id: String,
    #[serde(default)]
    pub direct_addrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub host_name: String,
}

#[derive(Debug, Deserialize)]
struct RedeemBody {
    device_id: String,
    name: String,
    token: String,
    expires_at_ms: u64,
}

struct EventHub {
    slots: [StdMutex<VecDeque<String>>; 2],
    conds: [Condvar; 2],
    ui_active: AtomicBool,
}

impl Default for EventHub {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            conds: Default::default(),
            ui_active: AtomicBool::new(true),
        }
    }
}

impl EventHub {
    fn set_ui_active(&self, active: bool) {
        self.ui_active.store(active, Ordering::Release);
        if !active {
            let mut q = self.slots[1].lock().unwrap_or_else(|e| e.into_inner());
            q.clear();
            q.shrink_to_fit();
            self.conds[1].notify_all();
        }
    }

    fn push_into_queue(q: &mut VecDeque<String>, json_line: &str) {
        if json_line.contains("\"type\":\"telemetry\"") {
            q.retain(|s| !s.contains("\"type\":\"telemetry\""));
        } else if json_line.contains("\"type\":\"catalog\"") {
            q.retain(|s| !s.contains("\"type\":\"catalog\""));
        } else if q.len() >= 16
            && json_line.contains("\"type\":\"delta\"")
            && let Some(prev) = q.back()
            && prev.contains("\"type\":\"delta\"")
            && let Some(merged) = try_coalesce_delta_json(prev, json_line)
        {
            if let Some(back) = q.back_mut() {
                *back = merged;
            }
            return;
        }
        if q.len() >= EVENT_QUEUE_CAP {
            if let Some(idx) = q.iter().position(|s| s.contains("\"type\":\"telemetry\"")) {
                q.remove(idx);
            } else if let Some(idx) = q.iter().position(|s| s.contains("\"type\":\"catalog\"")) {
                q.remove(idx);
            } else {
                q.pop_front();
            }
        }
        q.push_back(json_line.to_owned());
    }

    fn push_all(&self, json_line: &str) {
        let active_ui = self.ui_active.load(Ordering::Acquire);
        let limit = if active_ui { 2 } else { 1 };
        for idx in 0..limit {
            let mut q = self.slots[idx].lock().unwrap_or_else(|e| e.into_inner());
            Self::push_into_queue(&mut q, json_line);
            self.conds[idx].notify_one();
        }
    }

    fn push_slot1(&self, json_line: &str) {
        if !self.ui_active.load(Ordering::Acquire) {
            return;
        }
        let mut q = self.slots[1].lock().unwrap_or_else(|e| e.into_inner());
        Self::push_into_queue(&mut q, json_line);
        self.conds[1].notify_one();
    }

    fn poll_blocking(&self, slot: usize, timeout_ms: u64) -> Option<String> {
        let idx = slot.min(1);
        let mut q = self.slots[idx].lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ev) = q.pop_front() {
            return Some(ev);
        }
        if timeout_ms == 0 || (idx == 1 && !self.ui_active.load(Ordering::Acquire)) {
            return None;
        }
        let dur = Duration::from_millis(timeout_ms.min(30_000));
        let (mut q2, _) = self.conds[idx]
            .wait_timeout_while(q, dur, |pending| {
                pending.is_empty() && (idx == 0 || self.ui_active.load(Ordering::Acquire))
            })
            .unwrap_or_else(|e| e.into_inner());
        q2.pop_front()
    }

    fn poll_batch(&self, slot: usize, timeout_ms: u64, max_items: usize) -> Vec<String> {
        let idx = slot.min(1);
        let cap = max_items.clamp(1, 64);
        let mut q = self.slots[idx].lock().unwrap_or_else(|e| e.into_inner());
        if q.is_empty() && timeout_ms > 0 && (idx == 0 || self.ui_active.load(Ordering::Acquire)) {
            let dur = Duration::from_millis(timeout_ms.min(30_000));
            q = self.conds[idx]
                .wait_timeout_while(q, dur, |pending| {
                    pending.is_empty() && (idx == 0 || self.ui_active.load(Ordering::Acquire))
                })
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        let take = q.len().min(cap);
        if take == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(take);
        for _ in 0..take {
            if let Some(ev) = q.pop_front() {
                out.push(ev);
            }
        }
        out
    }

    fn clear_all(&self) {
        for idx in 0..2 {
            let mut q = self.slots[idx].lock().unwrap_or_else(|e| e.into_inner());
            q.clear();
            q.shrink_to_fit();
            self.conds[idx].notify_all();
        }
    }
}

fn try_coalesce_delta_json(prev_raw: &str, next_raw: &str) -> Option<String> {
    const NON_COALESCIBLE: &[&str] = &[
        "items",
        "appended_items",
        "updated_last_item",
        "updated_items",
        "run_item_start",
    ];
    let mut prev: Value = serde_json::from_str(prev_raw).ok()?;
    let next: Value = serde_json::from_str(next_raw).ok()?;
    if prev.get("type").and_then(Value::as_str) != Some("delta")
        || next.get("type").and_then(Value::as_str) != Some("delta")
    {
        return None;
    }
    let sid = prev.get("session_id").and_then(Value::as_str)?;
    if sid.is_empty() || Some(sid) != next.get("session_id").and_then(Value::as_str) {
        return None;
    }
    let pd = prev.get_mut("delta")?.as_object_mut()?;
    let nd = next.get("delta")?.as_object()?;
    if NON_COALESCIBLE
        .iter()
        .any(|k| pd.contains_key(*k) || nd.contains_key(*k))
    {
        return None;
    }
    // 严格合同（阶段2 (2)）：prev 与 next 必须都同时具备 `seq` 与 `seq_min`，且
    // `next_seq_min == prev_seq + 1` 才允许合并。任一字段缺失即无法验证区间
    // 连续性，直接不合并——旧逻辑在字段缺失时跳过跳号检查放行合并的回退路径
    // 就此关闭。`seq_min <= prev_seq` 的重叠区间同样无法满足 `== prev_seq + 1`，
    // 一并拒绝（`checked_add` 防 `u64::MAX` 回绕误判）。
    let (Some(prev_seq), Some(prev_seq_min), Some(next_seq), Some(next_seq_min)) = (
        pd.get("seq").and_then(Value::as_u64),
        pd.get("seq_min").and_then(Value::as_u64),
        nd.get("seq").and_then(Value::as_u64),
        nd.get("seq_min").and_then(Value::as_u64),
    ) else {
        return None;
    };
    if prev_seq_min > prev_seq || next_seq_min > next_seq
        || prev_seq.checked_add(1) != Some(next_seq_min)
        || nd.get("base_seq").is_some_and(|b| b.as_u64() != Some(prev_seq))
    {
        return None;
    }
    // 跨代不合并：两侧都带订阅代次且不等时基线不可信（旧槽位帧与新槽位帧序号体系不同源），
    // 任一侧缺代次（旧端）沿用旧合同行为。
    let epoch_mismatch = matches!(
        (
            pd.get("subscription_epoch").and_then(Value::as_u64),
            nd.get("subscription_epoch").and_then(Value::as_u64)
        ),
        (Some(a), Some(b)) if a != b
    );
    if epoch_mismatch {
        return None;
    }
    // 合并结果的 `seq_min` 保留 prev 的区间起点（下方循环跳过 next 的 `seq_min`），
    // `seq` 由循环覆写为 next 的 `seq`，区间即 [prev_seq_min, next_seq]。
    for (k, v) in nd {
        match k.as_str() {
            "partial_text" => {
                pd.remove("partial_text_append");
                pd.insert(k.clone(), v.clone());
            }
            "partial_text_append" => {
                let add = v.as_str().unwrap_or("");
                if let Some(Value::String(cur)) = pd.get_mut("partial_text") {
                    cur.push_str(add);
                } else if let Some(Value::String(cur)) = pd.get_mut("partial_text_append") {
                    cur.push_str(add);
                } else {
                    pd.insert(k.clone(), v.clone());
                }
            }
            "partial_reasoning_summary" => {
                pd.remove("partial_reasoning_append");
                pd.insert(k.clone(), v.clone());
            }
            "partial_reasoning_append" => {
                let add = v.as_str().unwrap_or("");
                if let Some(Value::String(cur)) = pd.get_mut("partial_reasoning_summary") {
                    cur.push_str(add);
                } else if let Some(Value::String(cur)) = pd.get_mut("partial_reasoning_append") {
                    cur.push_str(add);
                } else {
                    pd.insert(k.clone(), v.clone());
                }
            }
            "seq_min" | "base_seq" => {}
            _ => {
                pd.insert(k.clone(), v.clone());
            }
        }
    }
    serde_json::to_string(&prev).ok()
}

pub(crate) fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unique_local()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn inspect_conn_path(conn: &Connection) -> (String, Option<u64>) {
    let paths = conn.paths();
    let selected = paths
        .iter()
        .find(|p| p.is_selected())
        .or_else(|| paths.iter().next());
    let Some(path) = selected else {
        return ("offline".into(), None);
    };
    let kind = match path.remote_addr() {
        TransportAddr::Ip(sa) => {
            if is_lan_ip(sa.ip()) {
                "lan"
            } else {
                "direct"
            }
        }
        TransportAddr::Relay(_) => "relay",
        _ => "direct",
    };
    let rtt = conn
        .rtt(path.id())
        .or_else(|| Some(path.rtt()))
        .map(|d| d.as_millis() as u64);
    (kind.to_owned(), rtt)
}

/// 合并直连地址：新鲜实测地址在前、去重、截断 6 个（防陈旧地址无限堆积拖慢直连竞速）。
pub(crate) fn merge_direct_addrs(existing: &[String], fresh: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in fresh.iter().chain(existing.iter()) {
        let t = a.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_owned());
        }
        if out.len() >= 6 {
            break;
        }
    }
    out
}

/// 收集活连接全部路径中对端的 IP 直连地址（含未被选中的路径）：
/// 对端通告的公网地址与已验证的直连地址都在此回收，
/// 供后续重连直连竞速与会话期升级探针使用（配对时的旧地址会随对端换网/重启失效）。
fn conn_direct_addrs(conn: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    for p in conn.paths().iter() {
        if let TransportAddr::Ip(sa) = p.remote_addr() {
            out.push(sa.to_string());
        }
    }
    out
}

fn probe_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) struct EndpointState {
    pub(crate) endpoint: Endpoint,
    pub(crate) mem_lookup: MemoryLookup,
    pub(crate) nat_symmetric: bool,
    pub(crate) externals: Vec<SocketAddr>,
    pub(crate) registered_ext: HashSet<SocketAddr>,
}

/// 移动端/平板端单例 QUIC 连接宿主：支持单主机极简长连接与多 PC 节点按需路由、自动重连、自适应路径切换与双端实时推送。
pub struct MobileNetClient {
    ep_state: Mutex<Option<EndpointState>>,
    conn: Mutex<Option<Connection>>,
    conns: Mutex<HashMap<String, Connection>>,
    configure_gate: Mutex<()>,
    connect_gates: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    config: Mutex<Option<LinkConfig>>,
    hosts: Mutex<HashMap<String, LinkConfig>>,
    primary_host_id: Mutex<Option<String>>,
    subscribed_sessions: Mutex<Vec<String>>,
    subscribed_groups: Mutex<Vec<String>>,
    settled_revs: Mutex<HashMap<(String, String), u64>>,
    host_catalog_epochs: Mutex<HashMap<String, u64>>,
    telemetry: StdRwLock<LinkTelemetry>,
    push_ctrl: Mutex<Option<mpsc::Sender<Value>>>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    wake_reconnect: Notify,
    push_gen: Arc<AtomicU64>,
    last_net_change_ms: AtomicU64,
    stop_flag: AtomicBool,
    loopback_only: bool,
    events: EventHub,
    ping_rtt_ema: StdMutex<Option<f64>>,
    ping_jitter_ema: StdMutex<Option<f64>>,
    lan_discovery_started: AtomicBool,
    /// 局域网升级退避状态：主机 -> (上次地址, 上次尝试时刻ms, 失败次数)。
    lan_upgrade_state: StdMutex<HashMap<String, (String, u64, u32)>>,
    /// 远程直连升级探针状态：主机 -> (上次尝试时刻ms, 连续失败次数)。中继会话期间周期探直连并无缝接管，
    /// 失败退避（前台 20s 起、后台 60s 起、上限 10 分钟），网络切换时清零立即重探。
    direct_probe_state: StdMutex<HashMap<String, (u64, u32)>>,
}

impl Default for MobileNetClient {
    fn default() -> Self {
        Self::new()
    }
}

static NET_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// 注入移动端数据目录（Android filesDir），供持久化本机 QUIC 身份密钥。
/// 首次注入生效；未注入时（桌面测试）退回临时密钥，保持既有行为。
pub fn set_mobile_data_dir(path: &str) {
    let p = path.trim();
    if !p.is_empty() {
        let _ = NET_DATA_DIR.set(PathBuf::from(p));
    }
}

/// 加载或生成移动端持久身份密钥（稳定 EndpointId）：
/// 使地址发布/会话续用跨重启稳定，且配对探针端点与正式端点同身份。
/// 加密会合节流表：同主机 12 秒内只发布一轮 offer，避免目录写入风暴。
fn rv_last_map() -> &'static std::sync::Mutex<HashMap<String, Instant>> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// 彻底遗忘：删除本机持久节点身份密钥文件（下次绑定将生成新节点编号）。
pub fn clear_mobile_identity_file() {
    if let Some(dir) = NET_DATA_DIR.get() {
        let _ = std::fs::remove_file(dir.join("net_identity.key"));
    }
}

fn load_or_create_mobile_secret() -> SecretKey {
    if let Some(dir) = NET_DATA_DIR.get() {
        let path = dir.join("net_identity.key");
        if let Ok(bytes) = std::fs::read(&path)
            && bytes.len() == 32
        {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            return SecretKey::from_bytes(&arr);
        }
        let sk = ziagent_iroh_wire::generate_ephemeral_secret();
        let _ = std::fs::write(&path, sk.to_bytes());
        return sk;
    }
    ziagent_iroh_wire::generate_ephemeral_secret()
}

impl MobileNetClient {
    pub fn new() -> Self {
        Self::with_loopback(false)
    }

    pub fn new_loopback_for_test() -> Self {
        Self::with_loopback(true)
    }

    fn with_loopback(loopback_only: bool) -> Self {
        Self {
            ep_state: Mutex::new(None),
            conn: Mutex::new(None),
            conns: Mutex::new(HashMap::new()),
            configure_gate: Mutex::new(()),
            connect_gates: Mutex::new(HashMap::new()),
            config: Mutex::new(None),
            hosts: Mutex::new(HashMap::new()),
            primary_host_id: Mutex::new(None),
            subscribed_sessions: Mutex::new(Vec::new()),
            subscribed_groups: Mutex::new(Vec::new()),
            settled_revs: Mutex::new(HashMap::new()),
            host_catalog_epochs: Mutex::new(HashMap::new()),
            telemetry: StdRwLock::new(LinkTelemetry {
                state: "disconnected".into(),
                path_type: "offline".into(),
                ..Default::default()
            }),
            push_ctrl: Mutex::new(None),
            supervisor: Mutex::new(None),
            wake_reconnect: Notify::new(),
            push_gen: Arc::new(AtomicU64::new(0)),
            last_net_change_ms: AtomicU64::new(0),
            stop_flag: AtomicBool::new(false),
            loopback_only,
            events: EventHub::default(),
            ping_rtt_ema: StdMutex::new(None),
            ping_jitter_ema: StdMutex::new(None),
            lan_discovery_started: AtomicBool::new(false),
            lan_upgrade_state: StdMutex::new(HashMap::new()),
            direct_probe_state: StdMutex::new(HashMap::new()),
        }
    }

    pub fn telemetry(&self) -> LinkTelemetry {
        self.telemetry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn poll_event(&self, slot: usize, timeout_ms: u64) -> Option<String> {
        self.events.poll_blocking(slot, timeout_ms)
    }

    pub fn poll_batch(&self, slot: usize, timeout_ms: u64, max_items: usize) -> Vec<String> {
        self.events.poll_batch(slot, timeout_ms, max_items)
    }

    pub fn set_ui_active(&self, active: bool) {
        self.events.set_ui_active(active);
        if active {
            let snap = self.telemetry();
            if let Ok(line) = serde_json::to_string(&json!({
                "type": "telemetry",
                "telemetry": snap,
            })) {
                self.events.push_slot1(&line);
            }
            self.wake_reconnect.notify_waiters();
        }
    }

    fn set_telemetry(&self, update: impl FnOnce(&mut LinkTelemetry)) {
        let snap = {
            let mut guard = self.telemetry.write().unwrap_or_else(|e| e.into_inner());
            update(&mut guard);
            guard.clone()
        };
        if let Ok(line) = serde_json::to_string(&json!({
            "type": "telemetry",
            "telemetry": snap,
        })) {
            self.events.push_all(&line);
        }
    }

    /// 记录一次应用层 Ping/Pong 实测往返：更新 RTT/抖动 EMA 并按整数毫秒变化推送遥测（约 2.5s 一次）。
    pub(crate) fn record_ping_rtt(&self, rtt_ms: f64) {
        if !(0.0..10_000.0).contains(&rtt_ms) {
            return;
        }
        let (next_rtt, next_jitter) = {
            let mut rtt_guard = self.ping_rtt_ema.lock().unwrap_or_else(|e| e.into_inner());
            let mut jit_guard = self.ping_jitter_ema.lock().unwrap_or_else(|e| e.into_inner());
            let old = *rtt_guard;
            let new_rtt = match old {
                Some(p) => p * 0.75 + rtt_ms * 0.25,
                None => rtt_ms,
            };
            *rtt_guard = Some(new_rtt);
            let jitter_sample = match old {
                Some(p) => (rtt_ms - p).abs(),
                None => 0.0,
            };
            let new_jitter = match *jit_guard {
                Some(j) => j * 0.75 + jitter_sample * 0.25,
                None => jitter_sample,
            };
            *jit_guard = Some(new_jitter);
            (new_rtt, new_jitter)
        };
        let rtt_i = next_rtt.round() as u64;
        let jit_i = next_jitter.round() as u64;
        let changed = {
            let cur = self.telemetry.read().unwrap_or_else(|e| e.into_inner());
            cur.ping_rtt_ms != Some(rtt_i) || cur.jitter_ms != Some(jit_i)
        };
        if changed {
            self.set_telemetry(|t| {
                t.ping_rtt_ms = Some(rtt_i);
                t.jitter_ms = Some(jit_i);
            });
        }
    }

    async fn bind_endpoint(
        loopback_only: bool,
        custom_relay: Option<&str>,
    ) -> Result<(Endpoint, MemoryLookup, bool, Vec<SocketAddr>, HashSet<SocketAddr>), String> {
        let mem_lookup = MemoryLookup::new();
        // 双栈通配绑定 + STUNv4/STUNv6 并发预探：
        // 移动端绝不将套接字钉死在单一网卡 IP（否则 Wi-Fi ↔ 5G 切换后旧源地址套接字立即失效无法漫游）；
        // 统一绑定 `0.0.0.0:probed_v4_port` 与 `[::]:probed_v6_port` 并把实测双栈公网地址注入 `Endpoint::add_external_addr` 以发布到 Pkarr。
        let (probed_v4_port, nat_symmetric, mut externals, probed_v6_port) =
            if cfg!(test) || loopback_only {
                (0, false, Vec::new(), 0)
            } else {
                let (v4_res, v6_res) = tokio::join!(
                    ziagent_iroh_wire::probe_stun_nat_mapping(0),
                    ziagent_iroh_wire::probe_stun_v6_mapping(0),
                );
                let mut exts = v4_res.external_addrs;
                for sa6 in v6_res.external_addrs {
                    if !exts.contains(&sa6) {
                        exts.push(sa6);
                    }
                }
                (
                    v4_res.bound_v4_port,
                    v4_res.symmetric_hint,
                    exts,
                    v6_res.bound_v6_port,
                )
            };
        let make_builder = || -> Result<iroh::endpoint::Builder, String> {
            let mut builder = if cfg!(test) || loopback_only {
                Endpoint::builder(presets::Minimal).address_lookup(mem_lookup.clone())
            } else {
                let b = Endpoint::builder(presets::N0DisableRelay).address_lookup(mem_lookup.clone());
                match custom_relay.map(str::trim).filter(|s| !s.is_empty()) {
                    Some(raw) => {
                        let url: iroh::RelayUrl =
                            raw.parse().map_err(|e| format!("中继地址格式无效：{e}"))?;
                        b.relay_mode(iroh::RelayMode::Custom(iroh::RelayMap::from_iter([
                            iroh::RelayConfig::from(url),
                        ])))
                    }
                    None => b,
                }
            };
            if cfg!(test) || loopback_only {
                let local = if std::env::var_os("ZI_TEST_LOOPBACK_V6").is_some() {
                    SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0))
                } else { SocketAddr::from(([127, 0, 0, 1], 0)) };
                builder = builder
                    .clear_ip_transports()
                    .bind_addr(local)
                    .map_err(|e| format!("绑定测试回环 QUIC 地址失败：{e}"))?
                    .relay_mode(iroh::RelayMode::Disabled);
            }
            Ok(builder)
        };
        let mut builder = make_builder()?;
        if !(cfg!(test) || loopback_only) {
            if probed_v4_port > 0 {
                builder = match builder.bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, probed_v4_port))) {
                    Ok(b) => b,
                    Err(_) => make_builder()?,
                };
            }
            if probed_v6_port > 0 {
                builder = match builder
                    .bind_addr(SocketAddr::from((Ipv6Addr::UNSPECIFIED, probed_v6_port)))
                {
                    Ok(b6) => b6,
                    Err(_) => {
                        let mut nb = make_builder()?;
                        if probed_v4_port > 0 {
                            nb = match nb.bind_addr(SocketAddr::from((
                                Ipv4Addr::UNSPECIFIED,
                                probed_v4_port,
                            ))) {
                                Ok(b4) => b4,
                                Err(_) => make_builder()?,
                            };
                        }
                        nb
                    }
                };
            }
        }
        let ep = builder
            .secret_key(load_or_create_mobile_secret())
            .alpns(vec![ZI_MOBILE_ALPN.to_vec()])
            .transport_config(low_mem_quic_config())
            .bind()
            .await
            .map_err(|e| format!("初始化移动 QUIC 节点失败：{e}"))?;

        let mut registered_ext = HashSet::<SocketAddr>::new();
        if !(cfg!(test) || loopback_only) {
            if let Some(v6_port) = ep
                .bound_sockets()
                .into_iter()
                .find(|s| s.is_ipv6())
                .map(|s| s.port())
                .filter(|&p| p > 0)
            {
                for ip in ziagent_iroh_wire::physical_ipv6_candidates() {
                    let sa = SocketAddr::new(IpAddr::V6(ip), v6_port);
                    if !externals.contains(&sa) {
                        externals.push(sa);
                    }
                }
            }
            for &sa in &externals {
                if !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip()) {
                    ep.add_external_addr(sa).await;
                    registered_ext.insert(sa);
                }
            }
            Self::bump_pkarr_knock(&ep, nat_symmetric);
        }
        Ok((ep, mem_lookup, nat_symmetric, externals, registered_ext))
    }

    /// 刷新 Pkarr `UserData` 时间戳以触发 `PkarrPublisher` 立即将手机最新双栈公网地址推送至 `dns.iroh.link/pkarr`。
    pub(crate) fn bump_pkarr_knock(ep: &Endpoint, nat_symmetric: bool) {
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let tag = format!("zi1:knock={now_sec}:sym={}", u8::from(nat_symmetric));
        if let Ok(ud) = tag.parse::<iroh::address_lookup::UserData>() {
            ep.set_user_data_for_address_lookup(Some(ud));
        }
    }

    /// 网络切换或重连前刷新手机本机公网 IPv6 与局域网候选并同步至 `Endpoint`（确保 PC 反向打洞拿到最新 5G/Wi-Fi 地址）。
    pub(crate) async fn refresh_local_externals(&self) {
        if cfg!(test) || self.loopback_only {
            return;
        }
        let mut guard = self.ep_state.lock().await;
        let Some(st) = guard.as_mut() else {
            return;
        };
        let v6_port = st
            .endpoint
            .bound_sockets()
            .into_iter()
            .find(|s| s.is_ipv6())
            .map(|s| s.port())
            .filter(|&p| p > 0);
        let mut desired: Vec<SocketAddr> = st
            .externals
            .iter()
            .copied()
            .filter(SocketAddr::is_ipv4)
            .collect();
        if let Some(p6) = v6_port {
            for ip in ziagent_iroh_wire::physical_ipv6_candidates() {
                let sa = SocketAddr::new(IpAddr::V6(ip), p6);
                if !desired.contains(&sa) {
                    desired.push(sa);
                }
            }
        }
        let desired_set: HashSet<SocketAddr> = desired.iter().copied().collect();
        let stale: Vec<SocketAddr> = st.registered_ext.difference(&desired_set).copied().collect();
        for old in stale {
            let _ = st.endpoint.remove_external_addr(&old).await;
            st.registered_ext.remove(&old);
        }
        for &sa in &desired {
            if !st.registered_ext.contains(&sa)
                && !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip())
            {
                st.endpoint.add_external_addr(sa).await;
                st.registered_ext.insert(sa);
            }
        }
        st.externals = desired;
        Self::bump_pkarr_knock(&st.endpoint, st.nat_symmetric);
    }

    /// 主动向当前 Wi-Fi 局域网发送一次 UDP `discover` 探测：PC 收到后单播秒回最新局域网 IPv4/IPv6 直连地址。
    pub(crate) async fn send_lan_discover_probe(&self, target_id: Option<&str>) {
        if cfg!(test) || self.loopback_only {
            return;
        }
        let Ok(sock) = tokio::net::UdpSocket::bind("0.0.0.0:0").await else {
            return;
        };
        let _ = sock.set_broadcast(true);
        let payload = match target_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tid) => json!({ "zi": 1, "type": "discover", "target_id": tid }).to_string(),
            None => json!({ "zi": 1, "type": "discover" }).to_string(),
        };
        for dst in ziagent_iroh_wire::lan_broadcast_targets(ziagent_iroh_wire::ZI_LAN_BEACON_PORT) {
            let _ = sock.send_to(payload.as_bytes(), dst).await;
        }
    }


    /// 多候选并发竞速：钉住地址与发现解析地址同时建连（各自预算内），首个成功立即返回。
    /// 中继切换瞬间新旧地址并存时靠发现解析一路救场，不必等钉住一路超时（此前是串行两段等待）。
    async fn connect_racing_multi(
        ep: &Endpoint,
        candidates: Vec<(iroh::EndpointAddr, Duration, Duration)>,
    ) -> Result<Connection, String> {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Connection, String>>(candidates.len().max(1));
        for (addr, budget, delay) in candidates {
            let ep_c = ep.clone();
            let tx_c = tx.clone();
            tokio::spawn(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let r = match tokio::time::timeout(budget, ep_c.connect(addr, ZI_MOBILE_ALPN)).await {
                    Ok(Ok(c)) => Ok(c),
                    Ok(Err(e)) => Err(format!("{e}")),
                    Err(_) => Err("timeout".to_owned()),
                };
                let _ = tx_c.send(r).await;
            });
        }
        drop(tx);
        let mut last_err = String::new();
        while let Some(r) = rx.recv().await {
            match r {
                Ok(c) => return Ok(c),
                Err(e) => last_err = e,
            }
        }
        Err(if last_err.is_empty() {
            "timeout".to_owned()
        } else {
            last_err
        })
    }

    /// 扫码即连：经二维码中的直连/中继地址竞速握手，原子兑换 `zidev_` 长期令牌。
    pub async fn pair_with_qr(
        &self,
        qr_json: &str,
        device_name: &str,
    ) -> Result<QrPairResult, String> {
        let parsed: QrRootV2 =
            serde_json::from_str(qr_json).map_err(|e| format!("二维码内容格式无效：{e}"))?;
        if parsed.v != 2 {
            return Err(format!("不支持的二维码协议版本 v={}，请升级 PC 端", parsed.v));
        }
        let iroh_info = parsed
            .iroh
            .ok_or_else(|| "二维码缺少 iroh 节点信息".to_owned())?;
        build_endpoint_addr(&iroh_info.id, iroh_info.relay.as_deref(), &iroh_info.addrs)?;
        let (ep, _mem_lookup, _nat_symmetric, externals, _reg_ext) =
            Self::bind_endpoint(self.loopback_only, iroh_info.relay.as_deref()).await?;
        let mobile_ep_id = ep.id().to_string();

        // 并行竞速 + 加密会合（返工）：二维码候选拨号与会合轮询同时进行，不再串行等待回信；
        // 轮询任务周期重发同一 offer（同请求号去重）并取回电脑端回信地址后立即追加拨号，
        // 使手机出站握手与电脑反向打洞在同一时间窗交叉，双端状态防火墙同步打开。
        let pc_id_opt = iroh_info.id.trim().parse::<iroh::EndpointId>().ok();
        let rv_channel = pc_id_opt.and_then(|pc_id| {
            ziagent_iroh_wire::rendezvous::Channel::qr(pc_id, &parsed.code)
        });
        let rv_dir = if cfg!(test) || self.loopback_only {
            None
        } else {
            ziagent_iroh_wire::rendezvous::Directory::new(&ep)
        };
        let rv_offer = if rv_channel.is_some() && rv_dir.is_some() {
            ziagent_iroh_wire::rendezvous::Record::offer(ep.id(), externals.clone())
        } else {
            None
        };
        let learned_addrs = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let answer_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (conn_tx, mut conn_rx) =
            tokio::sync::mpsc::channel::<Result<Connection, String>>(24);
        let mut qr_candidates: Vec<SocketAddr> = Vec::new();
        for raw in &iroh_info.addrs {
            if let Ok(sa) = raw.trim().parse::<SocketAddr>()
                && !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip())
                && !qr_candidates.contains(&sa)
            {
                qr_candidates.push(sa);
            }
        }
        let qr_total = qr_candidates.len();
        if let Some(pc_id) = pc_id_opt {
            for (i, sa) in qr_candidates.iter().enumerate() {
                let ep_c = ep.clone();
                let tx_c = conn_tx.clone();
                let target = iroh::EndpointAddr::new(pc_id).with_ip_addr(*sa);
                let budget = if is_lan_ip(sa.ip()) {
                    Duration::from_secs(3)
                } else {
                    Duration::from_secs(12)
                };
                let delay_ms = 120 * i as u64;
                tokio::spawn(async move {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    let r = match tokio::time::timeout(budget, ep_c.connect(target, ZI_MOBILE_ALPN))
                        .await
                    {
                        Ok(Ok(c)) => Ok(c),
                        Ok(Err(e)) => Err(format!("{e}")),
                        Err(_) => Err("timeout".to_owned()),
                    };
                    let _ = tx_c.send(r).await;
                });
            }
            let ep_c = ep.clone();
            let tx_c = conn_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let r = match tokio::time::timeout(
                    Duration::from_secs(14),
                    ep_c.connect(iroh::EndpointAddr::new(pc_id), ZI_MOBILE_ALPN),
                )
                .await
                {
                    Ok(Ok(c)) => Ok(c),
                    Ok(Err(e)) => Err(format!("{e}")),
                    Err(_) => Err("timeout".to_owned()),
                };
                let _ = tx_c.send(r).await;
            });
        }
        if let (Some(ch), Some(dir), Some(offer)) = (rv_channel, rv_dir, rv_offer) {
            let ep_c = ep.clone();
            let tx_c = conn_tx.clone();
            let learned_c = learned_addrs.clone();
            let count_c = answer_count.clone();
            tokio::spawn(async move {
                let Some(pc_id) = pc_id_opt else { return };
                let _ = dir.offer(&ch, &offer).await;
                let poll_start = Instant::now();
                let mut last_publish = Instant::now();
                loop {
                    if poll_start.elapsed() > Duration::from_secs(24) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    if let Some(ans) = dir.response(&ch, &offer, pc_id).await
                        && !ans.addrs.is_empty()
                    {
                        count_c.fetch_add(1, Ordering::AcqRel);
                        for sa in ans.addrs {
                            let s = sa.to_string();
                            {
                                let mut g = learned_c.lock().unwrap_or_else(|e| e.into_inner());
                                if !g.contains(&s) {
                                    g.push(s);
                                }
                            }
                            let ep_a = ep_c.clone();
                            let tx_a = tx_c.clone();
                            tokio::spawn(async move {
                                let target = iroh::EndpointAddr::new(pc_id).with_ip_addr(sa);
                                let r = match tokio::time::timeout(
                                    Duration::from_secs(6),
                                    ep_a.connect(target, ZI_MOBILE_ALPN),
                                )
                                .await
                                {
                                    Ok(Ok(c)) => Ok(c),
                                    Ok(Err(e)) => Err(format!("{e}")),
                                    Err(_) => Err("timeout".to_owned()),
                                };
                                let _ = tx_a.send(r).await;
                            });
                        }
                    }
                    if last_publish.elapsed() >= Duration::from_secs(5) {
                        let _ = dir.offer(&ch, &offer).await;
                        last_publish = Instant::now();
                    }
                }
            });
        }
        let mut last_err = String::new();
        let mut conn_opt: Option<Connection> = None;
        let pair_deadline = Instant::now() + Duration::from_secs(24);
        while Instant::now() < pair_deadline {
            match tokio::time::timeout(Duration::from_millis(500), conn_rx.recv()).await {
                Ok(Some(Ok(c))) => {
                    conn_opt = Some(c);
                    break;
                }
                Ok(Some(Err(e))) => {
                    if e != "timeout" {
                        last_err = e;
                    }
                }
                Ok(None) => break,
                Err(_) => {}
            }
        }
        let conn = match conn_opt {
            Some(c) => c,
            None => {
                let ans_n = answer_count.load(Ordering::Acquire);
                let diag = format!("pair-fail qr={qr_total} answers={ans_n} err={last_err}");
                self.set_telemetry(|t| t.probe_last = diag.clone());
                let _ = tokio::time::timeout(Duration::from_millis(400), ep.close()).await;
                return Err(format!("QUIC 配对连接超时（{diag}）"));
            }
        };

        let body = serde_json::to_vec(&json!({
            "device_name": device_name,
            "endpoint_id": mobile_ep_id,
        }))
        .unwrap_or_default();
        let path = format!("/v1/auth/connect/{}", parsed.code.trim());
        let resp = tokio::time::timeout(
            Duration::from_secs(15),
            Self::exchange_rpc_on_conn(&conn, "POST", &path, None, HashMap::new(), &body),
        )
        .await
        .map_err(|_| "配对兑换响应超时".to_owned())
        .and_then(|r| r.map_err(|e| e.into_message()));
        conn.close(0u32.into(), b"pair-done");
        let _ = tokio::time::timeout(Duration::from_millis(400), ep.close()).await;

        let resp = resp?;
        if resp.status < 200 || resp.status >= 300 {
            let msg = String::from_utf8_lossy(&resp.body);
            return Err(format!("配对兑换失败（{}）：{msg}", resp.status));
        }
        let redeemed: RedeemBody = serde_json::from_slice(&resp.body)
            .map_err(|e| format!("解析设备令牌响应失败：{e}"))?;

        Ok(QrPairResult {
            device_id: redeemed.device_id,
            name: redeemed.name,
            token: redeemed.token,
            expires_at_ms: redeemed.expires_at_ms,
            peer_endpoint_id: iroh_info.id,
            direct_addrs: {
                let mut all = iroh_info.addrs.clone();
                if let Ok(g) = learned_addrs.lock() {
                    for s in g.iter() {
                        if !all.contains(s) {
                            all.push(s.clone());
                        }
                    }
                }
                all
            },
            relay_url: iroh_info.relay,
            host_name: parsed.host,
        })
    }

    /// 配置单台目标电脑凭据并启动自愈 QUIC 长连接保活与推送线程。
    pub async fn configure_and_start(self: &Arc<Self>, config: LinkConfig) -> Result<(), String> {
        let single = MultiLinkConfig {
            primary_host_id: Some(config.peer_endpoint_id.clone()),
            active_host_id: Some(config.peer_endpoint_id.clone()),
            hosts: vec![config],
        };
        self.configure_multi_and_start(single).await
    }

    /// 配置多台 PC 主机凭据并连接到当前主控节点（仅 1 台主机时与单连接零开销完全一致）。
    pub async fn configure_multi_and_start(
        self: &Arc<Self>,
        multi: MultiLinkConfig,
    ) -> Result<(), String> {
        let _cfg_gate = self.configure_gate.lock().await;
        let mut host_map = HashMap::new();
        for mut h in multi.hosts {
            let key = h.peer_endpoint_id.trim().to_owned();
            h.peer_endpoint_id.clone_from(&key);
            h.session_id = h.session_id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
            if !key.is_empty() {
                host_map.insert(key, h);
            }
        }
        if host_map.is_empty() {
            return Err("未提供任何有效主机凭据".into());
        }
        let active_key = multi
            .active_host_id
            .as_deref()
            .filter(|k| host_map.contains_key(*k))
            .or_else(|| {
                multi
                    .primary_host_id
                    .as_deref()
                    .filter(|k| host_map.contains_key(*k))
            })
            .or_else(|| host_map.keys().next().map(String::as_str))
            .map(str::to_owned)
            .ok_or_else(|| "未找到可用主机".to_owned())?;
        let primary_key = multi
            .primary_host_id
            .as_deref()
            .filter(|k| host_map.contains_key(*k))
            .map(str::to_owned)
            .unwrap_or_else(|| active_key.clone());

        let config = host_map
            .get(&active_key)
            .cloned()
            .ok_or_else(|| "主控主机不存在".to_owned())?;

        // 幂等复用：若活跃主机身份与令牌未变且端点/监督器存活，仅无感合并地址提示与可选订阅，绝不打断正在运行的推送流。
        let same_running = {
            let cur_cfg = self.config.lock().await;
            let ep_alive = self.ep_state.lock().await.is_some();
            let sup_alive = self
                .supervisor
                .lock()
                .await
                .as_ref()
                .is_some_and(|h| !h.is_finished());
            ep_alive
                && sup_alive
                && !self.stop_flag.load(Ordering::Acquire)
                && cur_cfg
                    .as_ref()
                    .is_some_and(|c| c.same_identity_mode(&config))
        };
        if same_running {
            if let Some(current) = host_map.get_mut(&active_key)
                && current.session_id.is_none()
            {
                current.session_id = self.config.lock().await.as_ref().and_then(|c| c.session_id.clone());
            }
            *self.hosts.lock().await = host_map;
            *self.primary_host_id.lock().await = Some(primary_key);
            let mut sub_to = None;
            {
                let mut cur_cfg = self.config.lock().await;
                if let Some(cur) = cur_cfg.as_mut() {
                    if !config.direct_addrs.is_empty() {
                        cur.direct_addrs = config.direct_addrs.clone();
                    }
                    if !config.host_name.trim().is_empty() {
                        cur.host_name = config.host_name.clone();
                    }
                    if let Some(sid) = config.session_id.clone().filter(|s| !s.trim().is_empty())
                        && cur.session_id.as_deref() != Some(sid.as_str())
                    {
                        sub_to = Some(sid);
                    }
                }
            }
            if let Some(sid) = sub_to {
                self.subscribe_session_locked(Some(sid), None).await;
            }
            return Ok(());
        }

        *self.hosts.lock().await = host_map;
        *self.primary_host_id.lock().await = Some(primary_key);

        let needs_rebind = {
            let guard = self.ep_state.lock().await;
            guard.as_ref().is_none()
        };
        if needs_rebind {
            self.disconnect_inner(false).await;
            self.stop_flag.store(false, Ordering::Release);
            let (ep, mem_lookup, nat_symmetric, externals, registered_ext) =
                Self::bind_endpoint(self.loopback_only, config.relay_url.as_deref()).await?;
            Self::record_cfg_in_lookup(&mem_lookup, &config);
            let accept_ep = ep.clone();
            *self.ep_state.lock().await = Some(EndpointState {
                endpoint: ep,
                mem_lookup,
                nat_symmetric,
                externals,
                registered_ext,
            });
            // 入站反向打洞接受环：PC 端经 Pkarr 会合反向发起 QUIC 握手打穿双端 IPv6 防火墙/NAT 后，
            // 立即回收实测打通的对端 `SocketAddr` 置顶并唤醒 `supervisor_loop` 复用该热五元组秒连。
            {
                let accept_self = self.clone();
                tokio::spawn(async move {
                    loop {
                        let Some(incoming) = accept_ep.accept().await else { break; };
                        let Ok(accepting) = incoming.accept() else { continue; };
                        let Ok(conn) = accepting.await else { continue; };
                        if conn.alpn() != ZI_MOBILE_ALPN {
                            conn.close(0u32.into(), b"bad-alpn");
                            continue;
                        }
                        let peer = conn.remote_id().to_string();
                        let matched_cfg = accept_self.hosts.lock().await.get(&peer).cloned();
                        if let Some(cfg_hit) = matched_cfg {
                            accept_self.apply_discovered_direct_addrs(&cfg_hit, &conn).await;
                        }
                        accept_self
                            .direct_probe_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&peer);
                        accept_self
                            .lan_upgrade_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&peer);
                        accept_self.set_telemetry(|t| {
                            t.probe_last = "punch-inbound".to_owned();
                        });
                        accept_self.wake_reconnect.notify_waiters();
                        let _ = tokio::time::sleep(Duration::from_millis(120)).await;
                        conn.close(0u32.into(), b"punch-ok");
                    }
                });
            }
        } else {
            self.stop_flag.store(false, Ordering::Release);
            if let Some(ref st) = *self.ep_state.lock().await {
                Self::record_cfg_in_lookup(&st.mem_lookup, &config);
            }
        }

        let peer_id = config.peer_endpoint_id.clone();
        let dev_id = config.device_id.clone();
        let host = config.host_name.clone();
        self.replace_push_target(config).await;
        self.set_telemetry(|t| {
            t.state = "connecting".into();
            t.path_type = "offline".into();
            t.host_name = host;
            t.peer_endpoint_id = peer_id;
            t.device_id = dev_id;
            t.last_error = None;
        });

        let mut sup_guard = self.supervisor.lock().await;
        let dead = sup_guard.as_ref().is_some_and(|h| h.is_finished());
        if sup_guard.is_none() || dead {
            let me = Arc::clone(self);
            *sup_guard = Some(tokio::spawn(async move {
                me.supervisor_loop().await;
            }));
        }
        drop(sup_guard);
        self.ensure_lan_discovery_started();
        self.wake_reconnect.notify_waiters();
        Ok(())
    }

    /// 运行时无中断切换当前主控 PC 节点（复用同一 `iroh::Endpoint` 与已缓存 QUIC 连接）。
    pub async fn switch_host(
        self: &Arc<Self>,
        host_id: &str,
        session_id: Option<String>,
    ) -> Result<(), String> {
        let _cfg_gate = self.configure_gate.lock().await;
        let key = host_id.trim();
        let mut next_cfg = self
            .hosts
            .lock()
            .await
            .get(key)
            .cloned()
            .ok_or_else(|| format!("未配对该 PC 节点：{key}"))?;
        if let Some(sid) = session_id {
            next_cfg.session_id = Some(sid.trim().to_owned()).filter(|s| !s.is_empty());
            if let Some(saved) = self.hosts.lock().await.get_mut(key) {
                saved.session_id.clone_from(&next_cfg.session_id);
            }
        }
        let cached = self.replace_push_target(next_cfg.clone()).await;
        if let Some(ref conn) = cached {
            let (path_type, rtt_ms) = inspect_conn_path(conn);
            self.set_telemetry(|t| {
                t.state = "connected".into();
                t.path_type = path_type;
                t.rtt_ms = rtt_ms;
                t.host_name = next_cfg.host_name.clone();
                t.peer_endpoint_id = next_cfg.peer_endpoint_id.clone();
                t.device_id = next_cfg.device_id.clone();
                t.last_error = None;
            });
        } else {
            self.set_telemetry(|t| {
                t.state = "connecting".into();
                t.path_type = "offline".into();
                t.rtt_ms = None;
                t.host_name = next_cfg.host_name.clone();
                t.peer_endpoint_id = next_cfg.peer_endpoint_id.clone();
                t.device_id = next_cfg.device_id.clone();
                t.last_error = None;
            });
        }
        self.wake_reconnect.notify_waiters();
        Ok(())
    }

    /// 启动局域网发现监听（进程内仅一次）：接收 PC 端 UDP 广播公告，
    /// 命中已配对主机时把最新直连地址注入 MemoryLookup 并合并进配置；
    /// 当前走中继且公告来自当前主机时，走先探通再切换的升级流程（见 try_lan_upgrade）。
    fn ensure_lan_discovery_started(self: &Arc<Self>) {
        if self.lan_discovery_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.lan_discovery_loop().await;
        });
    }

    async fn lan_discovery_loop(&self) {
        let Ok(sock) = tokio::net::UdpSocket::bind((
            std::net::Ipv4Addr::UNSPECIFIED,
            ziagent_iroh_wire::ZI_LAN_BEACON_PORT,
        ))
        .await
        else {
            return;
        };
        let _ = sock.set_broadcast(true);
        let _ = sock.join_multicast_v4(
            ziagent_iroh_wire::ZI_LAN_MULTICAST_V4,
            Ipv4Addr::UNSPECIFIED,
        );
        // 启动监听瞬间主动发出一次局域网单播诱发探测，免等 4 秒周期广播。
        self.send_lan_discover_probe(None).await;
        let mut buf = [0u8; 512];
        loop {
            let Ok((n, sender)) = sock.recv_from(&mut buf).await else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&buf[..n]) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
                continue;
            };
            if v.get("zi").and_then(Value::as_u64) != Some(1) {
                continue;
            }
            if v.get("type").and_then(Value::as_str) == Some("discover") {
                continue;
            }
            let Some(ep_id) = v.get("endpoint_id").and_then(Value::as_str) else {
                continue;
            };
            let port_val = v.get("port").and_then(Value::as_u64).unwrap_or(0);
            if sender.ip().is_unspecified() || port_val == 0 || port_val > 65535 {
                continue;
            }
            let addr = SocketAddr::from((sender.ip(), port_val as u16));
            let mut fresh_addrs = vec![addr.to_string()];
            if let Some(v6_arr) = v.get("v6_addrs").and_then(Value::as_array) {
                for item in v6_arr {
                    if let Some(s) = item.as_str()
                        && s.parse::<SocketAddr>().is_ok()
                        && !fresh_addrs.iter().any(|x| x == s)
                    {
                        fresh_addrs.push(s.to_owned());
                    }
                }
            }
            let mut matched_cfg: Option<LinkConfig> = None;
            {
                let mut hosts = self.hosts.lock().await;
                if let Some(cfg) = hosts.get_mut(ep_id) {
                    cfg.direct_addrs = merge_direct_addrs(&cfg.direct_addrs, &fresh_addrs);
                    matched_cfg = Some(cfg.clone());
                }
            }
            let Some(cfg) = matched_cfg else {
                continue;
            };
            {
                let guard = self.ep_state.lock().await;
                if let Some(st) = guard.as_ref() {
                    Self::record_cfg_in_lookup(&st.mem_lookup, &cfg);
                }
            }
            let is_active = self
                .config
                .lock()
                .await
                .as_ref()
                .is_some_and(|c| c.peer_endpoint_id == ep_id);
            if is_active {
                {
                    let mut cur_guard = self.config.lock().await;
                    if let Some(cur) = cur_guard.as_mut().filter(|c| c.peer_endpoint_id == ep_id) {
                        cur.direct_addrs = merge_direct_addrs(&cur.direct_addrs, &fresh_addrs);
                    }
                }
                let (cur_state, cur_path) = {
                    let t = self.telemetry.read().unwrap_or_else(|e| e.into_inner());
                    (t.state.clone(), t.path_type.clone())
                };
                if cur_state != "connected" || cur_path == "offline" {
                    self.wake_reconnect.notify_waiters();
                } else if cur_path != "lan" {
                    self.try_lan_upgrade(&cfg, addr).await;
                }
            }
        }
    }

    /// 局域网直连升级（先探通再切换）：用独立探针连接验证直连可达，成功才关闭中继连接无缝接管；
    /// 失败按地址记录退避（1 分钟起、指数退避至 30 分钟上限），广播只更新地址不主动断连，
    /// 杜绝「广播→断开→重连中继→再广播」每 5 秒一次的掐断死循环（此前联网超时的主因）。
    async fn try_lan_upgrade(&self, cfg: &LinkConfig, addr: SocketAddr) {
        let generation = self.push_gen.load(Ordering::Acquire);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let addr_s = addr.to_string();
        {
            let mut guard = self.lan_upgrade_state.lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard
                .entry(cfg.peer_endpoint_id.clone())
                .or_insert_with(|| (addr_s.clone(), 0, 0));
            if entry.0 != addr_s {
                *entry = (addr_s.clone(), 0, 0);
            }
            if entry.2 > 0 {
                let required = (60_000u64 << (entry.2 - 1).min(5)).min(1_800_000);
                if now_ms.saturating_sub(entry.1) < required {
                    return;
                }
            }
            entry.1 = now_ms;
        }
        let ep = {
            let guard = self.ep_state.lock().await;
            guard.as_ref().map(|s| s.endpoint.clone())
        };
        let Some(ep) = ep else { return; };
        let Ok(pid) = cfg.peer_endpoint_id.parse::<iroh::EndpointId>() else {
            return;
        };
        let probe_addr = iroh::EndpointAddr::new(pid).with_ip_addr(addr);
        let probe = tokio::time::timeout(
            Duration::from_millis(2500),
            ep.connect(probe_addr, ZI_MOBILE_ALPN),
        )
        .await;
        match probe {
            Ok(Ok(new_conn)) => {
                let _gate = self.configure_gate.lock().await;
                if generation != self.push_gen.load(Ordering::Acquire)
                    || !self.config.lock().await.as_ref().is_some_and(|c| c.same_identity_mode(cfg))
                { return; }
                let already_lan = self
                    .telemetry
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .path_type
                    == "lan";
                if already_lan {
                    new_conn.close(0u32.into(), b"probe-already-lan");
                    return;
                }
                let old_conn = self.conn.lock().await.clone();
                self.conns
                    .lock()
                    .await
                    .insert(cfg.peer_endpoint_id.clone(), new_conn.clone());
                *self.conn.lock().await = Some(new_conn.clone());
                let (path_type, rtt_ms) = inspect_conn_path(&new_conn);
                self.set_telemetry(|t| {
                    t.state = "connected".into();
                    t.path_type = path_type;
                    t.rtt_ms = rtt_ms;
                    t.last_error = None;
                });
                self.lan_upgrade_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&cfg.peer_endpoint_id);
                if let Some(old) = old_conn
                    && old.stable_id() != new_conn.stable_id()
                {
                    old.close(0u32.into(), b"lan-upgrade");
                }
            }
            _ => {
                let mut guard = self.lan_upgrade_state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = guard.get_mut(&cfg.peer_endpoint_id)
                    && entry.0 == addr_s
                {
                    entry.1 = now_ms;
                    entry.2 = entry.2.saturating_add(1);
                }
            }
        }
    }

    /// 系统网络切换（Wi-Fi ↔ 5G ↔ VPN 开关）由 Kotlin `ConnectivityManager` 瞬时触发，无需等超时。
    pub async fn network_changed(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = self.last_net_change_ms.load(Ordering::Acquire);
        if prev > 0 && now.saturating_sub(prev) < 800 {
            return;
        }
        self.last_net_change_ms.store(now, Ordering::Release);
        // 网络切换后直连地址重新评估：清退避记忆，允许立即重试升级探测。
        self.lan_upgrade_state.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.direct_probe_state.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let ep = {
            let guard = self.ep_state.lock().await;
            guard.as_ref().map(|s| s.endpoint.clone())
        };
        if let Some(ep) = ep {
            ep.network_change().await;
        }
        self.refresh_local_externals().await;
        let target_id = self
            .config
            .lock()
            .await
            .as_ref()
            .map(|c| c.peer_endpoint_id.clone());
        self.send_lan_discover_probe(target_id.as_deref()).await;
        self.wake_reconnect.notify_waiters();
    }

    pub async fn subscribe_session(&self, session_id: Option<String>) {
        self.subscribe_session_with_rev(session_id, None).await;
    }

    pub async fn subscribe_session_with_rev(
        &self,
        session_id: Option<String>,
        known_rev: Option<u64>,
    ) {
        let _gate = self.configure_gate.lock().await;
        self.subscribe_session_locked(session_id, known_rev).await;
    }

    async fn subscribe_session_locked(&self, session_id: Option<String>, known_rev: Option<u64>) {
        let clean = session_id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let host_id = {
            let mut cfg_guard = self.config.lock().await;
            let hid = cfg_guard.as_ref().map(|c| c.peer_endpoint_id.clone());
            if let Some(cfg) = cfg_guard.as_mut() {
                cfg.session_id = clean.clone();
            }
            hid
        };
        let effective_rev = if let (Some(hid), Some(sid)) = (host_id.as_deref(), clean.as_deref()) {
            let mut revs = self.settled_revs.lock().await;
            if let Some(rev) = known_rev.filter(|&r| r > 0) {
                revs.insert((hid.to_owned(), sid.to_owned()), rev);
                Some(rev)
            } else {
                revs.get(&(hid.to_owned(), sid.to_owned())).copied()
            }
        } else {
            known_rev.filter(|&r| r > 0)
        };
        {
            let mut sids = self.subscribed_sessions.lock().await;
            match clean.as_deref() {
                Some(sid) => {
                    sids.retain(|s| s != sid);
                    sids.push(sid.to_owned());
                    if sids.len() > 8 {
                        let excess = sids.len() - 8;
                        sids.drain(0..excess);
                    }
                }
                None => sids.clear(),
            }
        }
        // `hosts` 是切换主机时的持久配置副本；同步主会话，避免切走再切回后恢复旧订阅。
        if let Some(hid) = host_id.as_deref() {
            if let Some(host_cfg) = self.hosts.lock().await.get_mut(hid) {
                host_cfg.session_id = clean.clone();
            }
        }
        self.send_subscription(match clean {
            Some(sid) => PushControlOp::SubscribeSession { session_id: sid, known_rev: effective_rev },
            None => PushControlOp::UnsubscribeSession { session_id: None },
        }).await;
    }

    // 持 configure_gate 时不等待写端背压。订阅已落本地，队满则换流重放完整状态。
    async fn send_subscription(&self, op: PushControlOp) {
        let mut writer = self.push_ctrl.lock().await;
        if let Some(tx) = writer.as_ref()
            && let Ok(frame) = serde_json::to_value(op)
            && tx.try_send(frame).is_err()
        {
            self.push_gen.fetch_add(1, Ordering::AcqRel);
            *writer = None;
            self.wake_reconnect.notify_one();
        }
    }

    pub async fn unsubscribe_session_id(&self, session_id: &str) {
        let _gate = self.configure_gate.lock().await;
        let clean = session_id.trim();
        if clean.is_empty() {
            return;
        }
        let next_primary = {
            let mut sids = self.subscribed_sessions.lock().await;
            sids.retain(|s| s != clean);
            sids.last().cloned()
        };
        let host_id = {
            let mut cfg_guard = self.config.lock().await;
            let hid = cfg_guard.as_ref().map(|c| c.peer_endpoint_id.clone());
            if let Some(cfg) = cfg_guard.as_mut()
                && cfg.session_id.as_deref() == Some(clean)
            {
                cfg.session_id = next_primary.clone();
            }
            hid
        };
        if let Some(ref hid) = host_id {
            self.settled_revs.lock().await.remove(&(hid.clone(), clean.to_owned()));
        }
        // 与当前配置同步持久主会话，切换主机后再次切回仍保持订阅状态。
        if let Some(hid) = host_id.as_deref()
            && let Some(host_cfg) = self.hosts.lock().await.get_mut(hid)
            && host_cfg.session_id.as_deref() == Some(clean)
        {
            host_cfg.session_id = next_primary.clone();
        }
        self.send_subscription(PushControlOp::UnsubscribeSession {
            session_id: Some(clean.to_owned()),
        }).await;
    }

    pub async fn subscribe_group(&self, group_id: String) {
        let _gate = self.configure_gate.lock().await;
        let clean = group_id.trim().to_owned();
        if clean.is_empty() {
            return;
        }
        {
            let mut gids = self.subscribed_groups.lock().await;
            gids.retain(|g| g != &clean);
            gids.push(clean.clone());
            if gids.len() > 8 {
                let excess = gids.len() - 8;
                gids.drain(0..excess);
            }
        }
        self.send_subscription(PushControlOp::SubscribeGroup { group_id: clean }).await;
    }

    pub async fn unsubscribe_group(&self, group_id: &str) {
        let _gate = self.configure_gate.lock().await;
        let clean = group_id.trim();
        if clean.is_empty() {
            return;
        }
        self.subscribed_groups.lock().await.retain(|g| g != clean);
        self.send_subscription(PushControlOp::UnsubscribeGroup { group_id: clean.to_owned() }).await;
    }

    pub async fn apply_push_control(&self, val: Value) {
        let op = val.get("op").and_then(Value::as_str).unwrap_or("");
        match op {
            "ping" => {
                if let Some(ts) = val.get("ts").and_then(Value::as_u64)
                    && let Some(tx) = self.push_ctrl.lock().await.as_ref()
                {
                    let _ = tx.try_send(json!({"op":"ping", "ts":ts}));
                }
            }
            "subscribe_session" => {
                if let Some(sid) = val.get("session_id").and_then(Value::as_str) {
                    let known_rev = val.get("known_rev").and_then(Value::as_u64);
                    self.subscribe_session_with_rev(Some(sid.to_owned()), known_rev).await;
                }
            }
            "unsubscribe_session" => {
                if let Some(sid) = val.get("session_id").and_then(Value::as_str) {
                    self.unsubscribe_session_id(sid).await;
                } else {
                    self.subscribe_session(None).await;
                }
            }
            "subscribe_group" => {
                if let Some(gid) = val.get("group_id").and_then(Value::as_str) {
                    self.subscribe_group(gid.to_owned()).await;
                }
            }
            "unsubscribe_group" => {
                if let Some(gid) = val.get("group_id").and_then(Value::as_str) {
                    self.unsubscribe_group(gid).await;
                }
            }
            _ => {}
        }
    }

    pub async fn disconnect(&self) {
        let _gate = self.configure_gate.lock().await;
        self.disconnect_inner(true).await;
    }

    async fn disconnect_inner(&self, clear_config: bool) {
        self.stop_flag.store(true, Ordering::Release);
        self.push_gen.fetch_add(1, Ordering::AcqRel);
        self.wake_reconnect.notify_waiters();
        if let Some(h) = self.supervisor.lock().await.take() {
            h.abort();
            let _ = h.await;
        }
        *self.push_ctrl.lock().await = None;
        if let Some(c) = self.conn.lock().await.take() {
            c.close(0u32.into(), b"disconnect");
        }
        for (_, c) in self.conns.lock().await.drain() {
            c.close(0u32.into(), b"disconnect");
        }
        if let Some(st) = self.ep_state.lock().await.take() {
            st.endpoint.close().await;
        }
        if clear_config {
            *self.config.lock().await = None;
            self.hosts.lock().await.clear();
            *self.primary_host_id.lock().await = None;
            self.subscribed_sessions.lock().await.clear();
            self.subscribed_groups.lock().await.clear();
            self.settled_revs.lock().await.clear();
            self.host_catalog_epochs.lock().await.clear();
            self.connect_gates.lock().await.clear();
            self.events.clear_all();
        }
        self.set_telemetry(|t| {
            t.state = "disconnected".into();
            t.path_type = "offline".into();
            t.rtt_ms = None;
        });
    }

    pub(crate) fn record_cfg_in_lookup(mem: &MemoryLookup, cfg: &LinkConfig) {
        // 直连地址与中继地址一并钉进内存地址簿（直连竞速、中继兜底）。
        if let Ok(addr) = build_endpoint_addr(&cfg.peer_endpoint_id, cfg.relay_url.as_deref(), &cfg.direct_addrs) {
            mem.add_endpoint_info(addr);
        }
    }

    /// 连接成功/路径刷新时把实测直连地址回收进主机表与当前配置并同步内存地址簿、界面存档：
    /// 活连接路径是对端当前地址的唯一可信来源；回收后下一次重连直连竞速与升级探针都用新鲜清单，
    /// 不再钉住配对当时的旧地址（对端重启/换网后旧地址必然失效，是直连永远赛不过中继的根因之一）。
    async fn apply_discovered_direct_addrs(&self, cfg: &LinkConfig, conn: &Connection) {
        let fresh = conn_direct_addrs(conn);
        if fresh.is_empty() {
            return;
        }
        let mut merged_host: Option<Vec<String>> = None;
        {
            let mut hosts = self.hosts.lock().await;
            if let Some(h) = hosts.get_mut(&cfg.peer_endpoint_id) {
                let merged = merge_direct_addrs(&h.direct_addrs, &fresh);
                if merged != h.direct_addrs {
                    h.direct_addrs = merged.clone();
                    merged_host = Some(merged);
                }
            }
        }
        let mut merged_active: Option<Vec<String>> = None;
        if let Some(cur) = self.config.lock().await.as_mut()
            && cur.peer_endpoint_id == cfg.peer_endpoint_id
        {
            let merged = merge_direct_addrs(&cur.direct_addrs, &fresh);
            if merged != cur.direct_addrs {
                cur.direct_addrs = merged.clone();
                merged_active = Some(merged);
            }
        }
        if merged_host.is_none() && merged_active.is_none() {
            return;
        }
        if let Some(st) = self
            .ep_state
            .lock()
            .await
            .as_ref()
            .map(|s| s.mem_lookup.clone())
            && let Ok(addr) = build_endpoint_addr(&cfg.peer_endpoint_id, cfg.relay_url.as_deref(), &fresh)
        {
            st.add_endpoint_info(addr);
        }
        if self.config.lock().await.as_ref().is_some_and(|c| c.peer_endpoint_id == cfg.peer_endpoint_id) {
            let addrs = merged_active.or(merged_host).unwrap_or(fresh);
            let frame = json!({
                "type": "host_hint",
                "peer_endpoint_id": cfg.peer_endpoint_id,
                "direct_addrs": addrs,
                "relay_url": cfg.relay_url,
            });
            if let Ok(line) = serde_json::to_string(&frame) {
                self.events.push_all(&line);
            }
        }
    }

    async fn host_connect_gate(&self, peer_id: &str) -> Arc<Mutex<()>> {
        let mut gates = self.connect_gates.lock().await;
        gates
            .entry(peer_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn ensure_connected_for(&self, cfg: &LinkConfig) -> Result<Connection, String> {
        {
            let guard = self.conns.lock().await;
            if let Some(existing) = guard
                .get(&cfg.peer_endpoint_id)
                .filter(|c| c.close_reason().is_none())
                .cloned()
            {
                return Ok(existing);
            }
        }
        let gate = self.host_connect_gate(&cfg.peer_endpoint_id).await;
        let _gate = gate.lock().await;
        {
            let mut guard = self.conns.lock().await;
            guard.retain(|_, c| c.close_reason().is_none());
            if let Some(existing) = guard.get(&cfg.peer_endpoint_id).cloned() {
                return Ok(existing);
            }
        }
        let (ep, mem) = {
            let guard = self.ep_state.lock().await;
            guard
                .as_ref()
                .map(|s| (s.endpoint.clone(), s.mem_lookup.clone()))
                .ok_or_else(|| "QUIC 节点尚未启动".to_owned())?
        };
        // 每次发起新连接前刷新本机公网 IPv6 / Pkarr 会合敲门信号，并并发触发局域网单播诱发探测。
        self.refresh_local_externals().await;
        self.send_lan_discover_probe(Some(&cfg.peer_endpoint_id)).await;
        // 给电脑端单播回信留出落地时间窗：回信通常数十毫秒内到达并写入发现表，
        // 随后构建候选时身份候选即可解析到刚探到的同网局域网地址（纯局域网无 IPv6 场景）。
        tokio::time::sleep(Duration::from_millis(350)).await;
        Self::record_cfg_in_lookup(&mem, cfg);

        // 加密会合（裁定 3B）：无存活连接时先发布本机公网候选到短时加密目录，
        // 取回电脑端回信地址并入竞速；节流 12 秒/主机，失败完全静默不影响既有路径。
        let mut rendezvous_addrs: Vec<String> = Vec::new();
        if !(cfg!(test) || self.loopback_only)
            && let Ok(pc_id) = cfg.peer_endpoint_id.trim().parse::<iroh::EndpointId>()
            && let Some(token) = Some(cfg.device_token.trim()).filter(|t| !t.is_empty())
        {
            let due = {
                let mut g = rv_last_map().lock().unwrap_or_else(|e| e.into_inner());
                let last = g
                    .entry(cfg.peer_endpoint_id.clone())
                    .or_insert_with(|| Instant::now() - Duration::from_secs(60));
                if last.elapsed() >= Duration::from_secs(12) {
                    *last = Instant::now();
                    true
                } else {
                    false
                }
            };
            if due
                && let Some(ch) = ziagent_iroh_wire::rendezvous::Channel::paired(
                    pc_id,
                    &ziagent_iroh_wire::rendezvous::token_hash(token),
                )
                && let Some(dir) = ziagent_iroh_wire::rendezvous::Directory::new(&ep)
            {
                let my_addrs = {
                    let guard = self.ep_state.lock().await;
                    guard
                        .as_ref()
                        .map(|st| st.externals.clone())
                        .unwrap_or_default()
                };
                if let Some(offer) =
                    ziagent_iroh_wire::rendezvous::Record::offer(ep.id(), my_addrs)
                {
                    let _ = dir.offer(&ch, &offer).await;
                    if let Ok(Some(ans)) = tokio::time::timeout(
                        Duration::from_millis(2600),
                        dir.response(&ch, &offer, pc_id),
                    )
                    .await
                        && !ans.addrs.is_empty()
                    {
                        rendezvous_addrs =
                            ans.addrs.iter().map(|a| a.to_string()).collect();
                        self.set_telemetry(|t| {
                            t.probe_last = format!(
                                "rendezvous-answer·{}",
                                rendezvous_addrs.len()
                            );
                        });
                    }
                }
            }
        }
        // 多族均衡并发竞速：
        // - 同局域网候选（若手机当前有私有局域网地址）与公网 IPv6 / STUN IPv4 并列首批竞速（同网 5~20ms 即可胜出）；
        // - 跨网单候选预算从 2.5s 提升至 8.5s，留足 PC 端 Pkarr 会合轮询反向打洞（~1.8~4s）的双向包交叉窗口；
        // - 仅身份候选（触发 Pkarr/DNS 实时拉取 PC 最新双栈地址）在 250ms 后即跟进并发建连。
        let has_local_lan = !ziagent_iroh_wire::physical_ipv4_candidates()
            .into_iter()
            .filter(Ipv4Addr::is_private)
            .collect::<Vec<_>>()
            .is_empty();
        let mut candidates: Vec<(iroh::EndpointAddr, Duration, Duration)> = Vec::new();
        if let Ok(pid) = cfg.peer_endpoint_id.trim().parse::<iroh::EndpointId>() {
            let mut parsed_addrs: Vec<SocketAddr> = cfg
                .direct_addrs
                .iter()
                .filter_map(|s| s.trim().parse::<SocketAddr>().ok())
                .filter(|sa| !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip()))
                .collect();
            for raw in &rendezvous_addrs {
                if let Ok(sa) = raw.trim().parse::<SocketAddr>()
                    && !parsed_addrs.contains(&sa)
                {
                    parsed_addrs.push(sa);
                }
            }
            parsed_addrs.sort_by_key(|sa| {
                let prio = if has_local_lan && is_lan_ip(sa.ip()) && sa.is_ipv4() {
                    0
                } else {
                    ziagent_iroh_wire::addr_priority(sa.ip()).saturating_add(1)
                };
                (prio, *sa)
            });
            parsed_addrs.dedup();
            for (i, sa) in parsed_addrs.into_iter().take(6).enumerate() {
                let budget = if is_lan_ip(sa.ip()) {
                    Duration::from_millis(4_500)
                } else {
                    Duration::from_millis(8_500)
                };
                candidates.push((
                    iroh::EndpointAddr::new(pid).with_ip_addr(sa),
                    budget,
                    Duration::from_millis(120 * i as u64),
                ));
            }
        }
        if let Some(relay) = cfg.relay_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match build_endpoint_addr(&cfg.peer_endpoint_id, Some(relay), &cfg.direct_addrs) {
                Ok(a) => candidates.push((a, Duration::from_secs(14), Duration::from_millis(1200))),
                Err(e) => return Err(e),
            }
        }
        // 仅身份候选：通过 PkarrResolver/DNS 实时获取 PC 重启或重拨后的最新公网 IPv6 与 STUN IPv4 地址。
        if let Ok(pid) = cfg.peer_endpoint_id.trim().parse::<iroh::EndpointId>() {
            candidates.push((
                iroh::EndpointAddr::new(pid),
                Duration::from_secs(12),
                Duration::from_millis(250),
            ));
        }
        if candidates.is_empty() {
            return Err("配对信息缺少可连接的地址".to_owned());
        }
        let conn = Self::connect_racing_multi(&ep, candidates)
            .await
            .map_err(|e| {
                if e == "timeout" {
                    "连接目标电脑超时".to_owned()
                } else {
                    format!("QUIC 连接失败：{e}")
                }
            })?;
        // 逐候选诊断：记录实际选中的路径与对端地址（v6/v4/中继一目了然）。
        let (path_now, _rtt_now) = inspect_conn_path(&conn);
        let remote_now = conn
            .paths()
            .iter()
            .find(|p| p.is_selected())
            .map(|p| format!("{:?}", p.remote_addr()))
            .unwrap_or_default();
        self.set_telemetry(|t| {
            t.probe_last = format!(
                "connected·{path_now}·{}",
                if remote_now.is_empty() { "?" } else { remote_now.as_str() }
            );
        });
        self.apply_discovered_direct_addrs(cfg, &conn).await;

        self.conns
            .lock()
            .await
            .insert(cfg.peer_endpoint_id.clone(), conn.clone());
        Ok(conn)
    }

    // 调用者持 configure_gate：切主机与重放、实时订阅、旧流入队互斥。
    async fn replace_push_target(&self, cfg: LinkConfig) -> Option<Connection> {
        let cached = self.conns.lock().await.get(&cfg.peer_endpoint_id)
            .filter(|c| c.close_reason().is_none()).cloned();
        let mut active = self.config.lock().await;
        self.push_gen.fetch_add(1, Ordering::AcqRel);
        *self.push_ctrl.lock().await = None;
        *self.conn.lock().await = cached.clone();
        *self.subscribed_sessions.lock().await = cfg.session_id.iter().cloned().collect();
        self.subscribed_groups.lock().await.clear();
        if active.as_ref().is_some_and(|old| !old.same_identity_mode(&cfg)) {
            // 无主机标识的旧帧不得交给新主机；被清掉的快照也不能作为下次续传基线。
            self.events.clear_all();
            self.settled_revs.lock().await.clear();
            self.host_catalog_epochs.lock().await.clear();
        }
        *active = Some(cfg);
        cached
    }

    async fn ensure_connected(&self) -> Result<Connection, String> {
        let generation = self.push_gen.load(Ordering::Acquire);
        if let Some(existing) = self.conn.lock().await.clone()
            && existing.close_reason().is_none()
        {
            return Ok(existing);
        }
        let cfg = self
            .config
            .lock()
            .await
            .clone()
            .ok_or_else(|| "尚未配置目标电脑配对凭据".to_owned())?;
        let started = std::time::Instant::now();
        let conn = self.ensure_connected_for(&cfg).await?;
        let connect_ms = started.elapsed().as_millis() as u64;
        let (path_type, rtt_ms) = inspect_conn_path(&conn);
        let _gate = self.configure_gate.lock().await;
        {
            let mut current = self.conn.lock().await;
            if generation != self.push_gen.load(Ordering::Acquire) {
                return Err("连接期间目标电脑已变更".into());
            }
            *current = Some(conn.clone());
        }
        let (nat_sym, local_addrs) = match self.ep_state.lock().await.as_ref() {
            Some(st) => (
                Some(st.nat_symmetric),
                st.endpoint
                    .addr()
                    .addrs
                    .iter()
                    .filter_map(|ta| match ta {
                        TransportAddr::Ip(sa) => Some(sa.to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            ),
            None => (None, Vec::new()),
        };
        self.set_telemetry(|t| {
            t.nat_symmetric = nat_sym;
            t.local_addrs = local_addrs;
            t.state = "connected".into();
            t.path_type = path_type;
            t.rtt_ms = rtt_ms;
            t.connect_ms = Some(connect_ms);
            t.host_name = cfg.host_name;
            t.peer_endpoint_id = cfg.peer_endpoint_id;
            t.device_id = cfg.device_id;
            t.last_error = None;
        });
        Ok(conn)
    }

    pub async fn rpc(
        &self,
        method: &str,
        path: &str,
        headers: HashMap<String, String>,
        body: &[u8],
    ) -> Result<RpcResponse, String> {
        self.rpc_to_host(None, method, path, headers, body).await
    }

    /// 向指定 PC 节点（或当前主控节点）发送单栈 QUIC RPC；非当前主控节点按需建连不打断主推送流。
    pub async fn rpc_to_host(
        &self,
        host_id: Option<&str>,
        method: &str,
        path: &str,
        headers: HashMap<String, String>,
        body: &[u8],
    ) -> Result<RpcResponse, String> {
        let active_cfg = self.config.lock().await.clone();
        let target_cfg = match host_id.map(str::trim).filter(|s| !s.is_empty()) {
            None => active_cfg.ok_or_else(|| "设备尚未配对".to_owned())?,
            Some(target) => {
                if let Some(cfg) = active_cfg.filter(|c| c.peer_endpoint_id == target) {
                    cfg
                } else {
                    self.hosts
                        .lock()
                        .await
                        .get(target)
                        .cloned()
                        .ok_or_else(|| format!("未配对目标 PC：{target}"))?
                }
            }
        };
        let is_active = self
            .config
            .lock()
            .await
            .as_ref()
            .is_some_and(|c| c.peer_endpoint_id == target_cfg.peer_endpoint_id);

        for attempt in 0..2 {
            let had_cached = self
                .conns
                .lock()
                .await
                .get(&target_cfg.peer_endpoint_id)
                .is_some_and(|c| c.close_reason().is_none());
            // Always bind the connection to this request's target, even if the UI switches hosts.
            let conn = match self.ensure_connected_for(&target_cfg).await {
                Ok(c) => c,
                Err(err) => {
                    if attempt == 0 && !self.loopback_only && !self.stop_flag.load(Ordering::Acquire) {
                        self.network_changed().await;
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    }
                    return Err(err);
                }
            };
            match Self::exchange_rpc_on_conn(
                &conn,
                method,
                path,
                Some(&target_cfg.device_token),
                headers.clone(),
                body,
            )
            .await
            {
                Ok(resp) => return Ok(resp),
                Err(rpc_err) => {
                    let conn_dead = rpc_err.is_transport_broken() || conn.close_reason().is_some();
                    let err_msg = rpc_err.into_message();
                    if !conn_dead {
                        return Err(err_msg);
                    }
                    {
                        let mut map = self.conns.lock().await;
                        if map
                            .get(&target_cfg.peer_endpoint_id)
                            .is_some_and(|c| c.stable_id() == conn.stable_id())
                        {
                            map.remove(&target_cfg.peer_endpoint_id);
                        }
                    }
                    if conn.close_reason().is_none() {
                        conn.close(0u32.into(), b"rpc-err");
                    }
                    if is_active {
                        let mut cur_conn = self.conn.lock().await;
                        if cur_conn
                            .as_ref()
                            .is_some_and(|c| c.stable_id() == conn.stable_id())
                        {
                            *cur_conn = None;
                        }
                        drop(cur_conn);
                        // 中继路径 RPC 失败多为延迟/丢包：立即重置直连探针退避，下个推送周期马上探直连。
                        {
                            let mut probe_guard = self
                                .direct_probe_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if let Some(entry) = probe_guard.get_mut(&target_cfg.peer_endpoint_id) {
                                entry.0 = 0;
                                entry.1 = 0;
                            }
                        }
                        self.set_telemetry(|t| {
                            t.state = "reconnecting".into();
                            t.last_error = Some(err_msg.clone());
                        });
                        self.wake_reconnect.notify_waiters();
                    }
                    if attempt == 0 && had_cached {
                        continue;
                    }
                    return Err(err_msg);
                }
            }
        }
        Err("RPC 重试后仍失败".into())
    }

    async fn exchange_rpc_on_conn(
        conn: &Connection,
        method: &str,
        path: &str,
        token: Option<&str>,
        headers: HashMap<String, String>,
        body: &[u8],
    ) -> Result<RpcResponse, RpcConnError> {
        let rpc_deadline = if path.starts_with("/v1/personal/blobs/") {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(20)
        };
        ziagent_iroh_wire::exchange_rpc_on_conn(
            conn,
            method,
            path,
            token,
            headers,
            body,
            Duration::from_secs(15),
            rpc_deadline,
        )
        .await
    }
}
