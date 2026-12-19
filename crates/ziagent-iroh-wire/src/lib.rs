//! ZiAgent 单栈 `iroh 1.6` E2EE QUIC 线协议、帧编解码与低内存传输参数真源。
//! 同时由移动端客户端（`ziagent-mobile-net`）与服务端/跨机互联（`ziagent-server`）消费，
//! 零依赖任何上层业务 crate。
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use noq_proto::congestion::CubicConfig;

use iroh::endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, VarInt};
use iroh::{EndpointAddr, EndpointId, SecretKey};
pub use iroh::RelayUrl;
use serde::{Deserialize, Serialize};

pub const ZI_MOBILE_ALPN: &[u8] = b"ziagent/mobile/2";
pub const STREAM_RPC: u8 = 0x01;
pub const STREAM_PUSH: u8 = 0x02;
/// 局域网发现广播端口：PC 端周期广播端点公告并响应主动探测，移动端监听/探测并把最新直连地址注入连接（零依赖、零服务器）。
pub const ZI_LAN_BEACON_PORT: u16 = 47777;

pub mod rendezvous;
/// 局域网管理域组播地址：在跨 AP/多网卡路由器禁受限广播时与定向子网广播互补。
pub const ZI_LAN_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 77);

pub const MAX_RPC_HEADER_BYTES: usize = 32 * 1024;
pub const MAX_RPC_META_BYTES: usize = 32 * 1024;
pub const MAX_RPC_REQ_BODY_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_RPC_RESP_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PUSH_CTRL_BYTES: usize = 16 * 1024;
pub const MAX_PUSH_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// 单次 QUIC 帧写入的背压上限；对端停止读时及时释放推送/服务端任务，交给上层重连。
const FRAME_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize, Serialize)]
pub struct RpcRequestHeader {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
}

#[derive(Debug, Serialize)]
pub struct RpcRequestHeaderRef<'a> {
    pub method: &'a str,
    pub path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<&'a str>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RpcResponseMeta {
    pub content_type: String,
}

#[derive(Clone, Debug)]
pub struct RpcResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum RpcConnError {
    Transport(String),
    Stream(String),
}

impl RpcConnError {
    pub fn is_transport_broken(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    pub fn into_message(self) -> String {
        match self {
            Self::Transport(s) | Self::Stream(s) => s,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PushAuthHeader {
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_rev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_catalog_epoch: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PushControlOp {
    SubscribeSession {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_rev: Option<u64>,
    },
    UnsubscribeSession {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    SubscribeGroup {
        group_id: String,
    },
    UnsubscribeGroup {
        group_id: String,
    },
    Ping {
        ts: u64,
    },
    /// 手机上报自身 STUN 实测公网候选（对称 NAT 时服务端按端口窗口发起直连打洞）。
    DirectCandidates {
        addrs: Vec<String>,
        symmetric: bool,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct QrRootV2 {
    #[serde(default)]
    pub v: u32,
    pub code: String,
    #[serde(default)]
    pub host: String,
    pub iroh: Option<QrIrohBlock>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct QrIrohBlock {
    pub id: String,
    #[serde(default)]
    pub relay: Option<String>,
    #[serde(default)]
    pub addrs: Vec<String>,
}

/// 移动端/跨机长连接调优的 QUIC 传输参数（低内存交互档）：
/// 流窗 128 KiB、连接窗 1 MiB、Cubic 冷启动窗口 128 KiB（仍远大于默认 ~14 KiB，
/// 中继路径上数个 RTT 即可铺满）、并发流 16/4（RPC 并发补拉目录/模型/会话不排队饿死）、
/// keepalive 3s + idle 30s 匹配运营商 NAT 映射寿命并快速识别死连接。
/// 窗口是流控上限而非预分配：稳态不占内存，满速时上限约 128 KiB/RTT 每流。
pub fn low_mem_quic_config() -> QuicTransportConfig {
    let mut cubic = CubicConfig::default();
    cubic.initial_window(256 * 1024);
    let mut builder = QuicTransportConfig::builder()
        .stream_receive_window(VarInt::from_u32(512 * 1024))
        .receive_window(VarInt::from_u32(2 * 1024 * 1024))
        .send_window(1024 * 1024)
        .max_concurrent_bidi_streams(VarInt::from_u32(16))
        .max_concurrent_uni_streams(VarInt::from_u32(4))
        .keep_alive_interval(Duration::from_secs(3))
        .congestion_controller_factory(Arc::new(cubic));
    if let Ok(timeout) = Duration::from_secs(30).try_into() {
        builder = builder.max_idle_timeout(Some(timeout));
    }
    builder.build()
}

pub fn generate_ephemeral_secret() -> SecretKey {
    let mut raw = [0u8; 32];
    raw[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    SecretKey::from_bytes(&raw)
}

pub fn build_endpoint_addr(
    endpoint_id: &str,
    relay_url: Option<&str>,
    direct_addrs: &[String],
) -> Result<EndpointAddr, String> {
    let id = EndpointId::from_str(endpoint_id.trim())
        .map_err(|e| format!("节点公钥格式无效：{e}"))?;
    let mut addr = EndpointAddr::new(id);
    if let Some(raw_relay) = relay_url.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(parsed) = RelayUrl::from_str(raw_relay)
    {
        addr = addr.with_relay_url(parsed);
    }
    for raw_ip in direct_addrs {
        if let Ok(sa) = SocketAddr::from_str(raw_ip.trim()) {
            // 永不把 Fake-IP/隧道/文档段地址当直连候选（参考 OpenUU wan 地址筛选口径）。
            if !is_unusable_direct_ip(sa.ip()) {
                addr = addr.with_ip_addr(sa);
            }
        }
    }
    Ok(addr)
}

pub async fn read_len_prefixed(recv: &mut RecvStream, max_len: usize) -> Option<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf).await.ok()?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 {
        return None;
    }
    if len > max_len {
        // 超限帧：先分块读完并丢弃 payload（至多读 len 字节），避免流失步后后续帧错位，再返回 None。
        let mut remaining = len;
        let mut scratch = [0u8; 8192];
        while remaining > 0 {
            let take = remaining.min(scratch.len());
            if recv.read_exact(&mut scratch[..take]).await.is_err() {
                break;
            }
            remaining -= take;
        }
        return None;
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await.ok()?;
    Some(buf)
}

async fn write_all_with_timeout(send: &mut SendStream, bytes: &[u8]) -> std::io::Result<()> {
    match tokio::time::timeout(FRAME_WRITE_TIMEOUT, send.write_all(bytes)).await {
        Ok(result) => result.map_err(|e| std::io::Error::other(e.to_string())),
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "QUIC 帧写入背压超时",
        )),
    }
}

pub async fn write_len_prefixed_json<T: Serialize + ?Sized>(
    send: &mut SendStream,
    val: &T,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // 写前封口：序列化长度超过单帧上限时直接 Err 且不发出，避免对端按超限帧失步/拒收整流。
    if bytes.len() > MAX_PUSH_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "write_len_prefixed_json: {} bytes exceeds MAX_PUSH_FRAME_BYTES ({})",
                bytes.len(),
                MAX_PUSH_FRAME_BYTES
            ),
        ));
    }
    let mut framed = Vec::with_capacity(4 + bytes.len());
    framed.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    framed.extend_from_slice(&bytes);
    write_all_with_timeout(send, &framed).await
}

pub async fn write_stream_header_json<T: Serialize + ?Sized>(
    send: &mut SendStream,
    stream_kind: u8,
    val: &T,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let max_len = match stream_kind {
        STREAM_RPC => MAX_RPC_HEADER_BYTES,
        STREAM_PUSH => MAX_PUSH_CTRL_BYTES,
        _ => MAX_PUSH_CTRL_BYTES,
    };
    if bytes.len() > max_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("流头超过上限：{} > {}", bytes.len(), max_len),
        ));
    }
    let mut framed = Vec::with_capacity(5 + bytes.len());
    framed.push(stream_kind);
    framed.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    framed.extend_from_slice(&bytes);
    write_all_with_timeout(send, &framed).await
}

pub async fn write_rpc_response(
    send: &mut SendStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let meta = serde_json::to_vec(&RpcResponseMeta {
        content_type: content_type.to_owned(),
    })
    .unwrap_or_default();
    if meta.len() > MAX_RPC_META_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "RPC 响应元数据超限",
        ));
    }
    if body.len() > MAX_RPC_RESP_BODY_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "RPC 响应体超限",
        ));
    }
    let mut header_buf = Vec::with_capacity(6 + meta.len());
    header_buf.extend_from_slice(&status.to_be_bytes());
    header_buf.extend_from_slice(&(meta.len() as u32).to_be_bytes());
    header_buf.extend_from_slice(&meta);
    write_all_with_timeout(send, &header_buf).await?;
    if !body.is_empty() {
        write_all_with_timeout(send, body).await?;
    }
    send.finish()
        .map_err(|e| std::io::Error::other(e.to_string()))
}

pub async fn exchange_rpc_on_conn(
    conn: &Connection,
    method: &str,
    path: &str,
    token: Option<&str>,
    headers: HashMap<String, String>,
    body: &[u8],
    open_timeout: Duration,
    total_timeout: Duration,
) -> Result<RpcResponse, RpcConnError> {
    tokio::time::timeout(total_timeout, async {
        let (mut send, mut recv) = tokio::time::timeout(open_timeout, conn.open_bi())
            .await
            .map_err(|_| RpcConnError::Transport("打开 QUIC 双向流超时".to_owned()))?
            .map_err(|e| RpcConnError::Transport(format!("打开 QUIC 双向流失败：{e}")))?;

        write_stream_header_json(
            &mut send,
            STREAM_RPC,
            &RpcRequestHeaderRef {
                method,
                path,
                token,
                headers,
            },
        )
        .await
        .map_err(|e| RpcConnError::Transport(format!("写入 RPC 头失败：{e}")))?;
        if !body.is_empty() {
            send.write_all(body)
                .await
                .map_err(|e| RpcConnError::Transport(format!("写入 RPC 请求体失败：{e}")))?;
        }
        send.finish()
            .map_err(|e| RpcConnError::Stream(format!("结束 RPC 请求流失败：{e}")))?;

        let mut head = [0u8; 6];
        recv.read_exact(&mut head)
            .await
            .map_err(|e| RpcConnError::Stream(format!("读取 RPC 响应头失败：{e}")))?;
        let status = u16::from_be_bytes([head[0], head[1]]);
        let meta_len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]) as usize;
        if meta_len > MAX_RPC_META_BYTES {
            return Err(RpcConnError::Stream("RPC 响应元数据超限".into()));
        }
        let mut meta_buf = vec![0u8; meta_len];
        if meta_len > 0 {
            recv.read_exact(&mut meta_buf)
                .await
                .map_err(|e| RpcConnError::Stream(format!("读取 RPC 元数据失败：{e}")))?;
        }
        let meta: RpcResponseMeta =
            serde_json::from_slice(&meta_buf).unwrap_or(RpcResponseMeta {
                content_type: "application/json".into(),
            });
        let resp_body = recv
            .read_to_end(MAX_RPC_RESP_BODY_BYTES)
            .await
            .map_err(|e| RpcConnError::Stream(format!("读取 RPC 响应体失败：{e}")))?;
        Ok(RpcResponse {
            status,
            content_type: meta.content_type,
            body: resp_body,
        })
    })
    .await
    .map_err(|_| RpcConnError::Stream("RPC 请求超时，请检查与 PC 的连接".to_owned()))?
}

/// STUN 预探结果：公开映射地址、本端绑定端口、默认路由是否被虚拟网卡劫持与对称 NAT 提示。
#[derive(Clone, Debug, Default)]
pub struct StunProbeOutcome {
    pub external_addrs: Vec<SocketAddr>,
    pub bound_v4_port: u16,
    pub symmetric_hint: bool,
}

/// IPv6 STUN 预探结果：实测公网可达的 IPv6 端点地址与本端绑定端口（剔除 PPPoE 重拨遗留失效前缀并兼容 NAT66）。
#[derive(Clone, Debug, Default)]
pub struct StunV6ProbeOutcome {
    pub external_addrs: Vec<SocketAddr>,
    pub bound_v6_port: u16,
}

const STUN_SERVERS: [&str; 5] = [
    "stun.miwifi.com:3478",
    "stun.qq.com:3478",
    "stun.chat.bilibili.com:3478",
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
];

static PLATFORM_PHYSICAL_IPS: std::sync::OnceLock<std::sync::RwLock<Vec<IpAddr>>> =
    std::sync::OnceLock::new();

fn platform_physical_ips_store() -> &'static std::sync::RwLock<Vec<IpAddr>> {
    PLATFORM_PHYSICAL_IPS.get_or_init(|| std::sync::RwLock::new(Vec::new()))
}

/// 由宿主系统（如 Android `ConnectivityManager` `NET_CAPABILITY_NOT_VPN` `LinkProperties`）
/// 注入真实物理网卡 IPv4/IPv6 地址清单（逗号分隔），彻底绕过 Android 11+ SELinux 对
/// `getifaddrs()` 的 `NETLINK_ROUTE` 拦截以及 VPN TUN 虚拟网卡干扰。
pub fn set_platform_physical_ips_csv(csv: &str) {
    let mut parsed: Vec<IpAddr> = Vec::new();
    for part in csv.split(',') {
        let clean = part.trim().split('%').next().unwrap_or("").trim();
        if clean.is_empty() {
            continue;
        }
        if let Ok(ip) = clean.parse::<IpAddr>()
            && !ip.is_loopback()
            && !ip.is_unspecified()
            && !is_unusable_direct_ip(ip)
            && !parsed.contains(&ip)
        {
            parsed.push(ip);
        }
    }
    if let Ok(mut guard) = platform_physical_ips_store().write() {
        *guard = parsed;
    }
}

pub fn get_platform_physical_ips() -> Vec<IpAddr> {
    platform_physical_ips_store()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}
const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;

/// 不可达直连地址：TUN Fake-IP（198.18.0.0/15）、CGNAT 共享段（100.64.0.0/10）、
/// 文档/保留/链路本地/ULA 段永不发布为直连候选（思路参考 OpenUU MIT wan.rs 地址筛选）。
pub fn is_unusable_direct_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_unspecified()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || o[0] >= 240
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_unusable_direct_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_unspecified()
                || v6.is_unicast_link_local()
                || v6.is_multicast()
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
                || (seg[0] == 0xfdfe && seg[1] == 0xdcba && seg[2] == 0x9876)
                || (seg[0] & 0xfe00) == 0xfc00
        }
    }
}

/// 地址质量优先级：0=原生全局 IPv6（2000::/3，跨 CGNAT 最优直连）> 1=公网 IPv4
/// > 2=私有局域网 IPv4 > 3=过渡/其他 > 4=不可用（参考 OpenUU addr_priority）。
pub fn addr_priority(ip: IpAddr) -> u8 {
    if is_unusable_direct_ip(ip) {
        return 4;
    }
    match ip {
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            if v6.is_loopback() || v6.is_unicast_link_local() || v6.is_unspecified() {
                4
            } else if (seg[0] & 0xe000) == 0x2000 && seg[0] != 0x2002 && !(seg[0] == 0x2001 && seg[1] == 0x0000) {
                0
            } else {
                3
            }
        }
        IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
                4
            } else if v4.is_private() {
                2
            } else {
                1
            }
        }
    }
}

/// 对称 NAT 端口递增预测：到达顺序相邻样本同 IP 且端口步长 1~2 时外推下一映射端口作候选。
fn predict_adjacent_port(mapped: &[SocketAddr]) -> Option<SocketAddr> {
    for pair in mapped.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.ip() == b.ip() && a.is_ipv4() {
            let step = i32::from(b.port()) - i32::from(a.port());
            let next = i32::from(b.port()) + step;
            if (1..=2).contains(&step.abs()) && (1024..=65534).contains(&next) {
                return Some(SocketAddr::new(b.ip(), next as u16));
            }
        }
    }
    None
}

/// 虚拟网卡/VPN 隧道适配器名判定（Clash/Mihomo/Wintun/WireGuard/Tailscale/VM/Docker 等）。
pub fn is_virtual_or_vpn_iface_name(raw_name: &str) -> bool {
    let name = raw_name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return false;
    }
    name.starts_with("utun")
        || name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("wintun")
        || name.starts_with("wg")
        || name.starts_with("zt")
        || name.starts_with("wt")
        || name.starts_with("ppp")
        || name.starts_with("pptp")
        || name.starts_with("l2tp")
        || name.starts_with("ipsec")
        || name.starts_with("gif")
        || name.starts_with("stf")
        || name.starts_with("awdl")
        || name.starts_with("llw")
        || name.starts_with("anpi")
        || name.starts_with("bridge")
        || name.starts_with("br-")
        || name.starts_with("veth")
        || name.starts_with("docker")
        || name.starts_with("podman")
        || name.starts_with("virbr")
        || name.starts_with("vmnet")
        || name.starts_with("vboxnet")
        || [
            "wireguard", "tailscale", "zerotier", "hamachi", "radmin", "nebula", "netbird",
            "clash", "mihomo", "sing-box", "singbox", "singtun", "surge", "v2ray", "xray",
            "nekoray", "nekobox", "flclash", "verge", "wsl", "hyper-v", "vethernet", "vmware",
            "virtualbox", "vbox", "openvpn", "anyconnect", "mullvad", "nordvpn", "surfshark",
            "protonvpn", "shadowsocks", "outline", "atrust", "tap-windows", "wintun", "tunnel",
            "loopback", "proxy", "vpn",
        ]
        .iter()
        .any(|k| name.contains(k))
}

#[cfg(windows)]
fn physical_ipv4_candidates_impl() -> Vec<Ipv4Addr> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(out) = std::process::Command::new("ipconfig").creation_flags(CREATE_NO_WINDOW).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ips: Vec<Ipv4Addr> = Vec::new();
    let mut adapter_virtual = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') && trimmed.ends_with(':') {
            adapter_virtual = is_virtual_or_vpn_iface_name(trimmed.trim_end_matches(':'));
            continue;
        }
        if adapter_virtual {
            continue;
        }
        if trimmed.contains("IPv4") || trimmed.contains("IP Address") {
            if let Some((_, rhs)) = trimmed.rsplit_once(':') {
                let first = rhs.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("");
                if let Ok(ip) = first.parse::<Ipv4Addr>()
                    && !ip.is_loopback()
                    && !ip.is_unspecified()
                    && !is_unusable_direct_ip(IpAddr::V4(ip))
                    && !ips.contains(&ip)
                {
                    ips.push(ip);
                }
            }
        }
    }
    ips
}

#[cfg(unix)]
fn physical_ipv4_candidates_impl() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 || head.is_null() {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let entry = &*cur;
            if !entry.ifa_name.is_null() && !entry.ifa_addr.is_null() {
                let name = std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy();
                let up_ok = entry.ifa_flags & libc::IFF_UP as u32 != 0;
                let is_loop = entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
                if up_ok && !is_loop && (*entry.ifa_addr).sa_family as i32 == libc::AF_INET && !is_virtual_or_vpn_iface_name(&name) {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    if !ip.is_loopback() && !ip.is_unspecified() && !is_unusable_direct_ip(IpAddr::V4(ip)) && !out.contains(&ip) {
                        out.push(ip);
                    }
                }
            }
            cur = entry.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out
}

#[cfg(not(any(windows, unix)))]
fn physical_ipv4_candidates_impl() -> Vec<Ipv4Addr> {
    Vec::new()
}

#[cfg(windows)]
fn physical_ipv6_candidates_impl() -> Vec<Ipv6Addr> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(out) = std::process::Command::new("ipconfig").creation_flags(CREATE_NO_WINDOW).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ips: Vec<Ipv6Addr> = Vec::new();
    let mut adapter_virtual = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') && trimmed.ends_with(':') {
            adapter_virtual = is_virtual_or_vpn_iface_name(trimmed.trim_end_matches(':'));
            continue;
        }
        if adapter_virtual || trimmed.contains("网关") || trimmed.contains("Gateway") {
            continue;
        }
        if trimmed.contains("IPv6") && trimmed.contains(':') {
            if let Some((lhs, rhs)) = trimmed.split_once(':') {
                if !lhs.contains("IPv6") {
                    continue;
                }
                if let Some(ip) = extract_ipv6_token(rhs)
                    && is_usable_global_v6(ip)
                    && !ips.contains(&ip)
                {
                    ips.push(ip);
                }
            }
        }
    }
    ips
}

#[cfg(unix)]
fn physical_ipv6_candidates_impl() -> Vec<Ipv6Addr> {
    let mut out: Vec<Ipv6Addr> = Vec::new();
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 || head.is_null() {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let entry = &*cur;
            if !entry.ifa_name.is_null() && !entry.ifa_addr.is_null() {
                let name = std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy();
                let up_ok = entry.ifa_flags & libc::IFF_UP as u32 != 0;
                let is_loop = entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
                if up_ok
                    && !is_loop
                    && (*entry.ifa_addr).sa_family as i32 == libc::AF_INET6
                    && !is_virtual_or_vpn_iface_name(&name)
                {
                    let sin6 = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                    if is_usable_global_v6(ip) && !out.contains(&ip) {
                        out.push(ip);
                    }
                }
            }
            cur = entry.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out
}

#[cfg(not(any(windows, unix)))]
fn physical_ipv6_candidates_impl() -> Vec<Ipv6Addr> {
    Vec::new()
}

/// 从 `ipconfig` 或系统输出右侧文本中提取干净的 IPv6 字面量，自动剥离 `%zone`、`(首选)`、`(Preferred)` 等后缀。
pub fn extract_ipv6_token(rhs: &str) -> Option<Ipv6Addr> {
    let trimmed = rhs.trim();
    let token: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == ':' || *c == '.')
        .collect();
    if token.contains(':') {
        token.parse::<Ipv6Addr>().ok()
    } else {
        None
    }
}

/// 检测当前系统 IPv4 默认路由是否已被 TUN/VPN 虚拟网卡接管：
/// 仅当默认路由源地址不在物理网卡列表中时，PC 端才需将 IPv4 钉绑到物理网卡源地址；
/// 常规环境（无 TUN 劫持）下绑定 `0.0.0.0` 通配地址可同时覆盖有线、Wi-Fi、热点与跨子网漫游。
pub fn is_default_ipv4_route_hijacked() -> bool {
    let phys = physical_ipv4_candidates_impl();
    if phys.is_empty() {
        return false;
    }
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
        && sock.connect("223.5.5.5:53").is_ok()
        && let Ok(SocketAddr::V4(local)) = sock.local_addr()
    {
        let lip = *local.ip();
        if is_unusable_direct_ip(IpAddr::V4(lip)) {
            return true;
        }
        return !phys.contains(&lip);
    }
    false
}

/// 物理网卡 IPv4 源地址候选：融合宿主注入的物理网卡地址与系统枚举，排除虚拟/VPN 隧道适配器；多候选时以默认路由源地址置顶（最多 4 个）。
pub fn physical_ipv4_candidates() -> Vec<Ipv4Addr> {
    let mut ips: Vec<Ipv4Addr> = get_platform_physical_ips()
        .into_iter()
        .filter_map(|ip| match ip {
            IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() && !is_unusable_direct_ip(IpAddr::V4(v4)) => Some(v4),
            _ => None,
        })
        .collect();
    for ip in physical_ipv4_candidates_impl() {
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    for probe_dst in ["223.5.5.5:53", "1.1.1.1:53"] {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe_dst).is_ok()
            && let Ok(SocketAddr::V4(local)) = sock.local_addr()
        {
            let lip = *local.ip();
            if !lip.is_loopback() && !lip.is_unspecified() && !is_unusable_direct_ip(IpAddr::V4(lip)) {
                if ips.is_empty() {
                    ips.push(lip);
                } else if ips.contains(&lip) {
                    ips.sort_by_key(|ip| *ip != lip);
                }
                break;
            }
        }
    }
    ips.truncate(4);
    ips
}

/// 计算局域网发现广播与组播目标集：对每张物理局域网 IPv4 生成 `/24` 定向广播（避免 Windows 多网卡时 `255.255.255.255` 只发往 WSL/Hyper-V 虚拟交换机），并附带本地组播与受限广播。
pub fn lan_broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut targets: Vec<SocketAddr> = Vec::new();
    for ip in physical_ipv4_candidates() {
        if ip.is_private() {
            let o = ip.octets();
            let directed = SocketAddr::from((Ipv4Addr::new(o[0], o[1], o[2], 255), port));
            if !targets.contains(&directed) {
                targets.push(directed);
            }
        }
    }
    let mcast = SocketAddr::from((ZI_LAN_MULTICAST_V4, port));
    if !targets.contains(&mcast) {
        targets.push(mcast);
    }
    let limited = SocketAddr::from((Ipv4Addr::BROADCAST, port));
    if !targets.contains(&limited) {
        targets.push(limited);
    }
    targets
}

/// 可用公网 IPv6：排除回环/未指定/组播/链路本地/ULA/文档段/Teredo/6to4（与地址质量排序口径一致）。
pub fn is_usable_global_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_unique_local()
        && !ip.is_unicast_link_local()
        && (seg[0] & 0xe000) == 0x2000
        && !(seg[0] == 0x2001 && seg[1] == 0x0000)
        && seg[0] != 0x2002
        && !(seg[0] == 0x2001 && seg[1] == 0x0db8)
}

/// 物理网卡 IPv6 候选：融合宿主注入网卡地址、系统网卡枚举与多公共根默认出站源地址探测（最多 4 个）。
/// 注意：家用路由器/光猫与蜂窝基站普遍启用 IPv6 状态防火墙（SPI），仍需双向同时发包打通 conntrack 状态表。
pub fn physical_ipv6_candidates() -> Vec<Ipv6Addr> {
    let mut ips: Vec<Ipv6Addr> = get_platform_physical_ips()
        .into_iter()
        .filter_map(|ip| match ip {
            IpAddr::V6(v6) if is_usable_global_v6(v6) => Some(v6),
            _ => None,
        })
        .collect();
    for ip in physical_ipv6_candidates_impl() {
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    for probe_dst in ["[2400:3200::1]:53", "[240c::6666]:53", "[2606:4700:4700::1111]:53"] {
        if let Ok(sock) = std::net::UdpSocket::bind("[::]:0")
            && sock.connect(probe_dst).is_ok()
            && let Ok(SocketAddr::V6(local)) = sock.local_addr()
        {
            let lip = *local.ip();
            if is_usable_global_v6(lip) {
                ips.retain(|ip| *ip != lip);
                ips.insert(0, lip);
                break;
            }
        }
    }
    ips.truncate(4);
    ips
}

/// 在物理网卡源地址上错峰竞速 STUN 探针：首个拿到真实映射的源地址胜出并返回，
/// 绝不跨网卡复用映射；全部失败回退通配探针（源地址 0.0.0.0）。
pub async fn probe_physical_route(preferred_v4_port: u16) -> (Ipv4Addr, StunProbeOutcome) {
    let candidates = physical_ipv4_candidates();
    if candidates.is_empty() {
        return (Ipv4Addr::UNSPECIFIED, probe_stun_nat_mapping(preferred_v4_port).await);
    }
    let mut set = tokio::task::JoinSet::new();
    for (i, ip) in candidates.into_iter().enumerate() {
        set.spawn(async move {
            if i > 0 {
                tokio::time::sleep(Duration::from_millis(100 * i as u64)).await;
            }
            (ip, probe_stun_nat_mapping_on(ip, preferred_v4_port).await)
        });
    }
    let winner = tokio::time::timeout(Duration::from_millis(1500), async {
        while let Some(joined) = set.join_next().await {
            if let Ok((ip, outcome)) = joined {
                if outcome.bound_v4_port != 0 && !outcome.external_addrs.is_empty() {
                    return Some((ip, outcome));
                }
            }
        }
        None
    })
    .await;
    set.shutdown().await;
    match winner {
        Ok(Some((ip, outcome))) => (ip, outcome),
        _ => (Ipv4Addr::UNSPECIFIED, probe_stun_nat_mapping(preferred_v4_port).await),
    }
}

/// 并发向多台国内/全球 STUN 服务器探测本机公网映射（典型 40–80ms）。
/// 探针用临时 UDP socket 并在返回前关闭；调用方应立即以同一端口绑定 iroh
/// 端点以复用同一 NAT 映射（几十秒内有效）。任何失败都返回默认空结果，绝不阻塞主流程。
pub async fn probe_stun_nat_mapping(preferred_v4_port: u16) -> StunProbeOutcome {
    probe_stun_nat_mapping_on(Ipv4Addr::UNSPECIFIED, preferred_v4_port).await
}

/// 在指定源地址上探测 STUN 映射（物理网卡钉绑专用，禁止跨源复用映射结论）。
pub async fn probe_stun_nat_mapping_on(source: Ipv4Addr, preferred_v4_port: u16) -> StunProbeOutcome {
    let bind_sock = |port: u16| tokio::net::UdpSocket::bind(SocketAddr::from((source, port)));
    let sock = match bind_sock(preferred_v4_port).await {
        Ok(s) => s,
        Err(_) if preferred_v4_port != 0 => match bind_sock(0).await {
            Ok(s) => s,
            Err(_) => return StunProbeOutcome::default(),
        },
        Err(_) => return StunProbeOutcome::default(),
    };
    let bound_v4_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    if bound_v4_port == 0 {
        return StunProbeOutcome::default();
    }
    let mut txid = [0u8; 12];
    txid.copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..12]);
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&1u16.to_be_bytes());
    req[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    req[8..20].copy_from_slice(&txid);
    let mut targets: Vec<SocketAddr> = Vec::new();
    for srv in STUN_SERVERS {
        let resolved =
            tokio::time::timeout(Duration::from_millis(320), tokio::net::lookup_host(srv)).await;
        if let Ok(Ok(addrs)) = resolved {
            for a in addrs {
                if a.is_ipv4() {
                    if !targets.contains(&a) {
                        targets.push(a);
                    }
                    break;
                }
            }
        }
    }
    for t in &targets {
        let _ = sock.send_to(&req, t).await;
    }
    let mut mapped: Vec<SocketAddr> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1600);
    // 真实 STUN 响应常附带 MAPPED/SOURCE/CHANGED/SOFTWARE/FINGERPRINT 属性（88~160 字节）；
    // 此前 64 字节缓冲在 Windows Winsock 上直接触发 WSAEMSGSIZE (10040) 导致首包即 break 丢失全部映射。
    let mut buf = [0u8; 512];
    while mapped.len() < targets.len().max(1) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, sender))) => {
                if targets.contains(&sender)
                    && let Some(addr) = parse_stun_mapped_address(&buf[..n], &txid)
                    && !is_unusable_direct_ip(addr.ip())
                    && !mapped.contains(&addr)
                {
                    mapped.push(addr);
                }
            }
            Ok(Err(_)) => continue,
            Err(_) => break,
        }
    }
    let symmetric_hint = {
        let mut ports: Vec<u16> = mapped.iter().map(|a| a.port()).collect();
        ports.sort_unstable();
        ports.dedup();
        ports.len() > 1
    };
    if let Some(predicted) = predict_adjacent_port(&mapped) {
        if !mapped.contains(&predicted) {
            mapped.push(predicted);
        }
    }
    drop(sock);
    StunProbeOutcome {
        external_addrs: mapped,
        bound_v4_port,
        symmetric_hint,
    }
}

/// 在 `[::]:preferred_v6_port` 上并发探测公网 IPv6 STUN 映射：
/// 1. 验证本机公网 IPv6 链路真实出网可达（自动过滤路由器重拨遗留的失效 SLAAC 旧前缀）；
/// 2. 兼容少数存在 NAT66 的移动/校园网环境，拿到真实外部 `[IPv6]:port`；
/// 3. 返回绑定端口供紧接着的 `iroh::Endpoint` 同端口复用，同时在路由器 IPv6 状态防火墙预热出站表项。
pub async fn probe_stun_v6_mapping(preferred_v6_port: u16) -> StunV6ProbeOutcome {
    let bind_sock =
        |port: u16| tokio::net::UdpSocket::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)));
    let sock = match bind_sock(preferred_v6_port).await {
        Ok(s) => s,
        Err(_) if preferred_v6_port != 0 => match bind_sock(0).await {
            Ok(s) => s,
            Err(_) => return StunV6ProbeOutcome::default(),
        },
        Err(_) => return StunV6ProbeOutcome::default(),
    };
    let bound_v6_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    if bound_v6_port == 0 {
        return StunV6ProbeOutcome::default();
    }
    let mut txid = [0u8; 12];
    txid.copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..12]);
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&1u16.to_be_bytes());
    req[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    req[8..20].copy_from_slice(&txid);
    let mut targets: Vec<SocketAddr> = Vec::new();
    for srv in STUN_SERVERS {
        let resolved =
            tokio::time::timeout(Duration::from_millis(320), tokio::net::lookup_host(srv)).await;
        if let Ok(Ok(addrs)) = resolved {
            for a in addrs {
                if a.is_ipv6() {
                    if !targets.contains(&a) {
                        targets.push(a);
                    }
                    break;
                }
            }
        }
    }
    if targets.is_empty() {
        drop(sock);
        return StunV6ProbeOutcome {
            external_addrs: Vec::new(),
            bound_v6_port,
        };
    }
    for t in &targets {
        let _ = sock.send_to(&req, t).await;
    }
    let mut mapped: Vec<SocketAddr> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
    let mut buf = [0u8; 512];
    while mapped.len() < targets.len().max(1) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, sender))) => {
                if targets.contains(&sender)
                    && let Some(SocketAddr::V6(sa6)) = parse_stun_mapped_address(&buf[..n], &txid)
                    && is_usable_global_v6(*sa6.ip())
                {
                    let sa = SocketAddr::V6(sa6);
                    if !mapped.contains(&sa) {
                        mapped.push(sa);
                    }
                }
            }
            Ok(Err(_)) => continue,
            Err(_) => break,
        }
    }
    drop(sock);
    StunV6ProbeOutcome {
        external_addrs: mapped,
        bound_v6_port,
    }
}

/// 解析 STUN Binding 成功响应中的 XOR-MAPPED-ADDRESS（0x0020 / 兼容旧实现 0x8020，优先采用）或 MAPPED-ADDRESS（0x0001）。
pub fn parse_stun_mapped_address(buf: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if buf.len() < 20 {
        return None;
    }
    let mtype = u16::from_be_bytes([buf[0], buf[1]]);
    if mtype != 0x0101 && mtype != 0x0001 {
        return None;
    }
    if buf[4..8] != STUN_MAGIC_COOKIE.to_be_bytes() || &buf[8..20] != txid {
        return None;
    }
    let msg_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let end = (20 + msg_len).min(buf.len());
    let mut off = 20usize;
    let mut fallback_mapped: Option<SocketAddr> = None;
    while off + 4 <= end {
        let atype = u16::from_be_bytes([buf[off], buf[off + 1]]);
        let alen = u16::from_be_bytes([buf[off + 2], buf[off + 3]]) as usize;
        let vstart = off + 4;
        let vend = (vstart + alen).min(end);
        let val = &buf[vstart..vend];
        let is_xor = atype == 0x0020 || atype == 0x8020;
        if (is_xor || atype == 0x0001) && val.len() >= 8 {
            let family = val[1];
            let raw_port = u16::from_be_bytes([val[2], val[3]]);
            let port = if is_xor {
                raw_port ^ ((STUN_MAGIC_COOKIE >> 16) as u16)
            } else {
                raw_port
            };
            if family == 0x01 {
                let ip_u32 = u32::from_be_bytes([val[4], val[5], val[6], val[7]]);
                let final_ip = if is_xor {
                    ip_u32 ^ STUN_MAGIC_COOKIE
                } else {
                    ip_u32
                };
                let parsed = SocketAddr::from((std::net::Ipv4Addr::from(final_ip), port));
                if is_xor {
                    return Some(parsed);
                }
                if fallback_mapped.is_none() {
                    fallback_mapped = Some(parsed);
                }
            } else if family == 0x02 && val.len() >= 20 {
                let mut b = [0u8; 16];
                if is_xor {
                    let mut mask = [0u8; 16];
                    mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
                    mask[4..16].copy_from_slice(txid);
                    for i in 0..16 {
                        b[i] = val[4 + i] ^ mask[i];
                    }
                } else {
                    b.copy_from_slice(&val[4..20]);
                }
                let parsed = SocketAddr::from((std::net::Ipv6Addr::from(b), port));
                if is_xor {
                    return Some(parsed);
                }
                if fallback_mapped.is_none() {
                    fallback_mapped = Some(parsed);
                }
            }
        }
        off = vstart + ((alen + 3) & !3);
    }
    fallback_mapped
}



#[cfg(test)]
mod stun_tests {
    use super::*;

    #[test]
    fn usable_global_v6_classification() {
        assert!(is_usable_global_v6("2409:8d5b:729:3e90::1".parse().unwrap()));
        assert!(is_usable_global_v6("240e::1".parse().unwrap()));
        assert!(!is_usable_global_v6("fe80::1".parse().unwrap()));
        assert!(!is_usable_global_v6("fd00::1".parse().unwrap()));
        assert!(!is_usable_global_v6("2001:db8::1".parse().unwrap()));
        assert!(!is_usable_global_v6("::1".parse().unwrap()));
    }

    #[test]
    fn physical_ipv6_candidates_smoke() {
        for ip in physical_ipv6_candidates() {
            assert!(is_usable_global_v6(ip), "{ip}");
        }
    }

    #[test]
    fn parse_xor_mapped_ipv4() {
        let txid = [9u8; 12];
        let ip = u32::from_be_bytes([1, 2, 3, 4]) ^ STUN_MAGIC_COOKIE;
        let port = 3478u16 ^ ((STUN_MAGIC_COOKIE >> 16) as u16);
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0101u16.to_be_bytes());
        buf.extend_from_slice(&12u16.to_be_bytes());
        buf.extend_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        buf.extend_from_slice(&txid);
        buf.extend_from_slice(&0x0020u16.to_be_bytes());
        buf.extend_from_slice(&8u16.to_be_bytes());
        buf.push(0);
        buf.push(0x01);
        buf.extend_from_slice(&port.to_be_bytes());
        buf.extend_from_slice(&ip.to_be_bytes());
        assert_eq!(
            parse_stun_mapped_address(&buf, &txid),
            Some(SocketAddr::from(([1, 2, 3, 4], 3478)))
        );
        assert_eq!(parse_stun_mapped_address(&buf, &[8u8; 12]), None);
        assert_eq!(parse_stun_mapped_address(&buf[..10], &txid), None);
    }

    #[test]
    fn unusable_direct_ip_filters_fakeip_and_ranges() {
        assert!(is_unusable_direct_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 5))));
        assert!(is_unusable_direct_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 1, 1))));
        assert!(is_unusable_direct_ip(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1))));
        assert!(is_unusable_direct_ip(IpAddr::V6(std::net::Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 1))));
        assert!(!is_unusable_direct_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 2))));
        assert!(!is_unusable_direct_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert_eq!(addr_priority(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))), 1);
        assert_eq!(addr_priority(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 2))), 2);
        assert_eq!(addr_priority(IpAddr::V6("240e::1".parse().unwrap())), 0);
    }

    #[test]
    fn predict_adjacent_port_extrapolates() {
        let a = SocketAddr::from(([1, 2, 3, 4], 5000));
        let b = SocketAddr::from(([1, 2, 3, 4], 5002));
        assert_eq!(predict_adjacent_port(&[a, b]), Some(SocketAddr::from(([1, 2, 3, 4], 5004))));
        assert_eq!(predict_adjacent_port(&[a]), None);
    }

    #[test]
    fn iface_name_classification_smoke() {
        let _ = physical_ipv4_candidates();
        assert!(is_virtual_or_vpn_iface_name("Wintun Userspace Tunnel"));
        assert!(is_virtual_or_vpn_iface_name("tun0"));
        assert!(is_virtual_or_vpn_iface_name("Mihomo"));
        assert!(!is_virtual_or_vpn_iface_name("Wi-Fi"));
        assert!(!is_virtual_or_vpn_iface_name("eth0"));
    }

    #[test]
    fn extract_ipv6_strips_windows_preferred_suffix_and_zone() {
        assert_eq!(
            extract_ipv6_token(" 2409:8a00:1234::1(首选)"),
            Some("2409:8a00:1234::1".parse().unwrap())
        );
        assert_eq!(
            extract_ipv6_token(" 240e:3b7:100::abcd%14(Preferred)"),
            Some("240e:3b7:100::abcd".parse().unwrap())
        );
    }
}
