//! 移动端单栈嵌入式 `iroh 1.6` E2EE QUIC 远程传输服务端。
//! 设计原则：
//! 1. **闲置零内存**：默认 `Dormant` 不创建任何 `iroh::Endpoint`；仅在扫码配对或已有配对设备时按需启动；
//! 2. **IPv6/局域网直连优先，免费中继已移除**：局域网直连 / IPv6 直连 / UDP 打洞（STUN 同端口复用 + 路由器端口映射）优先；
//!    身份发现仍用 n0 的 pkarr/DNS（`presets::N0DisableRelay`，只发布 IP 地址、不接中继），手机凭稳定节点公钥即可寻址上线，全程 Ed25519 + TLS 1.3 端到端加密；
//! 3. **双路复用**：
//!    - `0x01` 双向流 `RPC`：零拷贝进程内复用 `http::build_inprocess_router` 全部 `/v1/*` 路由（含 `256 KiB` 二进制分片）；
//!    - `0x02` 双向流 `PUSH`：实时增量推送会话 delta、目录、群聊、定时、动态 AI 回复、委派状态与个人智能状态；
//! 4. **双重鉴权**：传输层 Ed25519 节点公钥 + 应用层 `PairingGate`（一次性配对码 / `zidev_` 可吊销设备令牌）。
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, TransportAddr};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tower_service::Service as _;
pub use ziagent_iroh_wire::{STREAM_PUSH, STREAM_RPC, ZI_MOBILE_ALPN, low_mem_quic_config};
use ziagent_iroh_wire::{
    MAX_PUSH_CTRL_BYTES, MAX_RPC_HEADER_BYTES, MAX_RPC_REQ_BODY_BYTES, MAX_RPC_RESP_BODY_BYTES,
    PushAuthHeader, PushControlOp, RpcRequestHeader, read_len_prefixed,
    write_len_prefixed_json as write_push_json,
};

use crate::daemon::{SessionManager, ViewPatch, diff_view};
use crate::http::build_inprocess_router_with_iroh;
use crate::pairing::{
    IrohQrHint, PairingGate, detect_global_ipv6s, detect_lan_ipv4s,
};

pub struct IrohRemoteServer {
    endpoint: Endpoint,
    accept_task: JoinHandle<()>,
    beacon_task: JoinHandle<()>,
    addr_refresh_task: JoinHandle<()>,
    rendezvous_task: JoinHandle<()>,
    stun_external_addrs: Arc<StdRwLock<Vec<String>>>,
    live_conns: Arc<AtomicUsize>,
    last_activity_ms: Arc<AtomicU64>,
}

impl IrohRemoteServer {
    pub async fn start(
        manager: Arc<SessionManager>,
        pairing: Arc<PairingGate>,
        key_path: Option<PathBuf>,
    ) -> Result<Self, String> {
        let secret = load_or_create_secret_key(key_path.as_deref())?;
        let saved_v4_port = load_preferred_port(key_path.as_deref());
        let saved_v6_port = load_preferred_v6_port(key_path.as_deref());
        // 双栈固定端口 + STUNv4/STUNv6 预探：
        // 1. 仅当默认路由被 TUN/VPN 劫持时才将 IPv4 钉绑到物理网卡源地址；常规环境绑 `0.0.0.0:port` 以同时监听有线/Wi-Fi/热点；
        // 2. IPv6 同步持久化固定端口（`[::]:v6_port`），杜绝守护休眠唤醒/重启后 IPv6 端口随机漂移导致手机存档失效；
        // 3. 将实测公网 IPv6 与 STUN IPv4 显式注册进 `Endpoint::add_external_addr`，确保无中继模式下 Pkarr/DNS 也能发布完整双栈直连地址。
        let tun_hijacked = if cfg!(test) {
            false
        } else {
            ziagent_iroh_wire::is_default_ipv4_route_hijacked()
        };
        let mut attempt_v4_port = saved_v4_port.unwrap_or(0);
        let attempt_v6_port = saved_v6_port.unwrap_or(0);
        let v6_probe = if cfg!(test) {
            ziagent_iroh_wire::StunV6ProbeOutcome::default()
        } else {
            ziagent_iroh_wire::probe_stun_v6_mapping(attempt_v6_port).await
        };
        let desired_v6_port = if v6_probe.bound_v6_port > 0 {
            Some(v6_probe.bound_v6_port)
        } else if attempt_v6_port > 0 {
            Some(attempt_v6_port)
        } else {
            None
        };

        let mut pinned_externals: Vec<SocketAddr> = Vec::new();
        let mut fallback_ep: Option<Endpoint> = None;
        let mut chosen_ep: Option<Endpoint> = None;
        for _attempt in 0..3 {
            let (src, outcome) = if cfg!(test) {
                (Ipv4Addr::UNSPECIFIED, ziagent_iroh_wire::StunProbeOutcome::default())
            } else if tun_hijacked {
                ziagent_iroh_wire::probe_physical_route(attempt_v4_port).await
            } else {
                (Ipv4Addr::UNSPECIFIED, ziagent_iroh_wire::probe_stun_nat_mapping(attempt_v4_port).await)
            };
            let bind_src = if tun_hijacked { src } else { Ipv4Addr::UNSPECIFIED };
            let use_v4_port = if outcome.bound_v4_port > 0 {
                Some(outcome.bound_v4_port)
            } else if attempt_v4_port > 0 {
                Some(attempt_v4_port)
            } else {
                None
            };
            let ep = bind_iroh_endpoint(
                secret.clone(),
                use_v4_port,
                desired_v6_port,
                bind_src,
                &outcome.external_addrs,
            )
            .await?;
            let actual_v4_port = ep
                .bound_sockets()
                .into_iter()
                .find(SocketAddr::is_ipv4)
                .map(|sa| sa.port());
            let port_matched = use_v4_port.is_some() && actual_v4_port == use_v4_port;
            if port_matched && !outcome.external_addrs.is_empty() {
                pinned_externals = outcome.external_addrs.clone();
                chosen_ep = Some(ep);
                break;
            }
            if fallback_ep.is_none() {
                if port_matched {
                    pinned_externals = outcome.external_addrs.clone();
                }
                fallback_ep = Some(ep);
            } else {
                ep.close().await;
            }
            if cfg!(test) {
                break;
            }
            attempt_v4_port = 0;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let endpoint = chosen_ep.or(fallback_ep).expect("iroh endpoint bind");

        let bound_v4_port = endpoint
            .bound_sockets()
            .into_iter()
            .find(SocketAddr::is_ipv4)
            .map(|sa| sa.port())
            .filter(|&p| p > 0);
        let bound_v6_port = endpoint
            .bound_sockets()
            .into_iter()
            .find(SocketAddr::is_ipv6)
            .map(|sa| sa.port())
            .filter(|&p| p > 0);
        if let Some(p4) = bound_v4_port {
            save_preferred_port(key_path.as_deref(), p4);
        }
        if let Some(p6) = bound_v6_port {
            save_preferred_v6_port(key_path.as_deref(), p6);
            if Some(p6) == desired_v6_port {
                for sa6 in &v6_probe.external_addrs {
                    if !pinned_externals.contains(sa6) {
                        pinned_externals.push(*sa6);
                    }
                }
            }
        }

        // 启动即同步预热直连地址并将公网 IPv6 / STUN IPv4 注入 Endpoint，确保首个配对二维码与 Pkarr 发布零遗漏。
        let initial_direct_ips = if endpoint_is_loopback_only(&endpoint) {
            Vec::new()
        } else {
            cached_direct_ips_async().await
        };
        let mut registered_ext = HashSet::<SocketAddr>::new();
        if !endpoint_is_loopback_only(&endpoint) {
            sync_endpoint_external_addrs(
                &endpoint,
                &initial_direct_ips,
                &pinned_externals,
                &mut registered_ext,
            )
            .await;
        }

        let stun_external_addrs = Arc::new(StdRwLock::new(
            pinned_externals.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        ));
        set_global_stun_addrs(&pinned_externals);

        let default_sid = manager.first_session_id().await.unwrap_or_default();
        let router = build_inprocess_router_with_iroh(
            manager.clone(),
            default_sid,
            pairing.clone(),
            Some(endpoint.clone()),
        );
        let ep_clone = endpoint.clone();
        let stun_for_accept = stun_external_addrs.clone();
        let live_conns = Arc::new(AtomicUsize::new(0));
        let active_peers = Arc::new(StdRwLock::new(HashSet::<String>::new()));
        let last_activity_ms = Arc::new(AtomicU64::new(ziagent_core::now_ms()));
        let accept_live = live_conns.clone();
        let accept_peers = active_peers.clone();
        let accept_activity = last_activity_ms.clone();
        let accept_pairing = pairing.clone();
        let accept_task = tokio::spawn(async move {
            accept_loop(
                ep_clone,
                manager,
                accept_pairing,
                router,
                stun_for_accept,
                accept_live,
                accept_peers,
                accept_activity,
            )
            .await;
        });

        // 守护级双栈地址与 Pkarr 保鲜循环（即使当前 0 台手机在线也持续跟踪 PPPoE 重拨与 SLAAC IPv6 轮换）。
        let addr_refresh_task = {
            let ep_maint = endpoint.clone();
            let stun_store = stun_external_addrs.clone();
            tokio::spawn(async move {
                if endpoint_is_loopback_only(&ep_maint) {
                    return;
                }
                let mut known_ips = initial_direct_ips;
                let mut reg = registered_ext;
                let mut tick = tokio::time::interval(Duration::from_secs(45));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                tick.tick().await;
                loop {
                    tick.tick().await;
                    let fresh_ips = refresh_direct_ips_cache_async().await;
                    let ext_snapshot: Vec<SocketAddr> = stun_store
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .filter_map(|s| s.parse::<SocketAddr>().ok())
                        .collect();
                    sync_endpoint_external_addrs(&ep_maint, &fresh_ips, &ext_snapshot, &mut reg)
                        .await;
                    if fresh_ips != known_ips {
                        known_ips = fresh_ips;
                        ep_maint.network_change().await;
                    }
                }
            })
        };

        // 局域网双向发现信标：
        // 1. 显式开启 `SO_BROADCAST`（修复此前 send_to 255.255.255.255 因 EACCES 恒静默失败的问题）；
        // 2. 同时向每张物理网卡的 `/24` 定向广播、管理域组播与受限广播周期公告双栈端口；
        // 3. 监听 `0.0.0.0:47777` 上手机发来的 `discover` 主动探测并立即单播回复（绕过安卓 Wi-Fi 广播硬件过滤，延迟 <5ms）。
        let beacon_task = {
            let ep_beacon = endpoint.clone();
            let ep_id = endpoint.id().to_string();
            let v4_port = bound_v4_port.unwrap_or(0);
            let v6_port = bound_v6_port.unwrap_or(0);
            tokio::spawn(async move {
                if v4_port == 0 && v6_port == 0 {
                    return;
                }
                let sock = match tokio::net::UdpSocket::bind((
                    Ipv4Addr::UNSPECIFIED,
                    ziagent_iroh_wire::ZI_LAN_BEACON_PORT,
                ))
                .await
                {
                    Ok(s) => s,
                    Err(_) => match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                        Ok(s) => s,
                        Err(_) => return,
                    },
                };
                let _ = sock.set_broadcast(true);
                let _ = sock.join_multicast_v4(
                    ziagent_iroh_wire::ZI_LAN_MULTICAST_V4,
                    Ipv4Addr::UNSPECIFIED,
                );
                let mut tick = tokio::time::interval(Duration::from_secs(4));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut recv_buf = [0u8; 512];
                loop {
                    let v6_list: Vec<String> = if v6_port > 0 && !endpoint_is_loopback_only(&ep_beacon) {
                        ziagent_iroh_wire::physical_ipv6_candidates()
                            .into_iter()
                            .take(2)
                            .map(|ip| SocketAddr::from((ip, v6_port)).to_string())
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let announce = json!({
                        "zi": 1,
                        "type": "announce",
                        "endpoint_id": ep_id,
                        "port": v4_port,
                        "v6_port": v6_port,
                        "v6_addrs": v6_list,
                    })
                    .to_string();
                    tokio::select! {
                        _ = tick.tick() => {
                            for target in ziagent_iroh_wire::lan_broadcast_targets(ziagent_iroh_wire::ZI_LAN_BEACON_PORT) {
                                let _ = sock.send_to(announce.as_bytes(), target).await;
                            }
                        }
                        incoming = sock.recv_from(&mut recv_buf) => {
                            if let Ok((n, sender)) = incoming
                                && let Ok(text) = std::str::from_utf8(&recv_buf[..n])
                                && let Ok(v) = serde_json::from_str::<Value>(text.trim())
                                && v.get("zi").and_then(Value::as_u64) == Some(1)
                                && v.get("type").and_then(Value::as_str) == Some("discover")
                            {
                                let target_ok = v
                                    .get("target_id")
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .is_none_or(|tid| tid == ep_id);
                                if target_ok {
                                    let _ = sock.send_to(announce.as_bytes(), sender).await;
                                }
                            }
                        }
                    }
                }
            })
        };

        // 零中继双向打洞会合循环：
        // - 配对扫码激活期：每 1.8s 解析手机写入会合公钥（由配对码确定性派生）的公网 IPv6/IPv4 地址并主动外发打洞包，
        //   打通家用光猫/路由器 IPv6 状态防火墙（SPI）与锥形 NAT；
        // - 已配对手机离线待连期：对尚未在线的已配对手机 `EndpointId` 周期触发 Pkarr 解析与反向 QUIC 握手打洞，
        //   与手机端重连发包在时间窗口内交叉穿透双端防火墙。
        let rendezvous_task = {
            let ep_rv = endpoint.clone();
            let pairing_rv = pairing.clone();
            let active_rv = active_peers.clone();
            tokio::spawn(async move {
                if cfg!(test) || endpoint_is_loopback_only(&ep_rv) {
                    return;
                }
                rendezvous_punch_loop(ep_rv, pairing_rv, active_rv).await;
            })
        };

        let ext_count = stun_external_addrs
            .read()
            .map(|g| g.len())
            .unwrap_or(0);
        crate::daemon_log::write(
            "INFO",
            &format!(
                "iroh mobile server started id={} relay=disabled(free-p2p) v4_port={:?} v6_port={:?} ext_addrs={}",
                endpoint.id(),
                bound_v4_port,
                bound_v6_port,
                ext_count
            ),
        );
        Ok(Self {
            endpoint,
            accept_task,
            beacon_task,
            addr_refresh_task,
            rendezvous_task,
            stun_external_addrs,
            live_conns,
            last_activity_ms,
        })
    }

    pub fn endpoint_id(&self) -> String {
        self.endpoint.id().to_string()
    }

    /// 当前存活的移动端连接数（空闲自停门禁）。
    pub fn live_connections(&self) -> usize {
        self.live_conns.load(Ordering::Acquire)
    }

    /// 距上次连接活动的时长（空闲自停门禁）。
    pub fn idle_for(&self) -> Duration {
        Duration::from_millis(
            ziagent_core::now_ms().saturating_sub(self.last_activity_ms.load(Ordering::Acquire)),
        )
    }

    pub fn mark_activity(&self) {
        self.last_activity_ms
            .store(ziagent_core::now_ms(), Ordering::Release);
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// 构造 v2 统一扫码二维码提示（Ed25519 EndpointId + 直连地址；IPv6 直连优先，免费中继已移除）。
    pub fn qr_hint(&self) -> IrohQrHint {
        let stun_addrs = self
            .stun_external_addrs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if endpoint_is_loopback_only(&self.endpoint) {
            build_qr_hint_from_endpoint(&self.endpoint, &[], &stun_addrs)
        } else {
            let ips = cached_direct_ips_sync();
            build_qr_hint_from_endpoint(&self.endpoint, &ips, &stun_addrs)
        }
    }

    pub async fn stop(self) {
        self.rendezvous_task.abort();
        self.addr_refresh_task.abort();
        self.beacon_task.abort();
        self.accept_task.abort();
        let _ = self.accept_task.await;
        let _ = tokio::time::timeout(Duration::from_millis(400), self.endpoint.close()).await;
        drop(self.endpoint);
        crate::daemon_log::write("INFO", "iroh mobile server stopped (dormant)");
    }
}

fn port_file_path(key_path: Option<&Path>) -> Option<PathBuf> {
    match key_path {
        Some(p) => Some(p.with_file_name("mobile_iroh_port")),
        None => ziagent_core::paths::ziagent_home_dir().map(|h| h.join("mobile_iroh_port")),
    }
}

fn load_preferred_port(key_path: Option<&Path>) -> Option<u16> {
    let path = port_file_path(key_path)?;
    let raw = std::fs::read_to_string(path).ok()?;
    raw.trim().parse::<u16>().ok().filter(|&p| p > 0)
}

fn v6_port_file_path(key_path: Option<&Path>) -> Option<PathBuf> {
    match key_path {
        Some(p) => Some(p.with_file_name("mobile_iroh_v6_port")),
        None => ziagent_core::paths::ziagent_home_dir().map(|h| h.join("mobile_iroh_v6_port")),
    }
}

fn load_preferred_v6_port(key_path: Option<&Path>) -> Option<u16> {
    let path = v6_port_file_path(key_path)?;
    let raw = std::fs::read_to_string(path).ok()?;
    raw.trim().parse::<u16>().ok().filter(|&p| p > 0)
}

fn save_preferred_v6_port(key_path: Option<&Path>, port: u16) {
    if port == 0 {
        return;
    }
    if let Some(path) = v6_port_file_path(key_path) {
        let _ = crate::http::write_private_file_atomic(&path, port.to_string().as_bytes());
    }
}

fn save_preferred_port(key_path: Option<&Path>, port: u16) {
    if port == 0 {
        return;
    }
    if let Some(path) = port_file_path(key_path) {
        let _ = crate::http::write_private_file_atomic(&path, port.to_string().as_bytes());
    }
}

fn build_iroh_builder(
    secret: SecretKey,
    v4_port: Option<u16>,
    v6_port: Option<u16>,
    source: Ipv4Addr,
    externals: &[SocketAddr],
) -> iroh::endpoint::Builder {
    let make_base = || {
        if cfg!(test) {
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
        } else {
            Endpoint::builder(presets::N0DisableRelay)
        }
    };
    let bind_ip = if cfg!(test) { [127, 0, 0, 1] } else { [0, 0, 0, 0] };
    let mut builder = if cfg!(test) && std::env::var_os("ZI_TEST_LOOPBACK_V6").is_some() {
        make_base().clear_ip_transports()
            .bind_addr(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0))).expect("[::1]:0 bind_addr")
    } else if cfg!(test) {
        make_base()
            .clear_ip_transports()
            .bind_addr(SocketAddr::from((bind_ip, v4_port.unwrap_or(0))))
            .unwrap_or_else(|_| {
                make_base()
                    .clear_ip_transports()
                    .bind_addr(SocketAddr::from((bind_ip, 0)))
                    .expect("127.0.0.1:0 bind_addr")
            })
    } else {
        let mut b = make_base();
        let mut v4_pinned = false;
        if let Some(p4) = v4_port.filter(|&v| v > 0) {
            let bind_v4 = if source.is_unspecified() {
                Ipv4Addr::from(bind_ip)
            } else {
                source
            };
            match b.bind_addr(SocketAddr::from((bind_v4, p4))) {
                Ok(bound) => {
                    b = bound;
                    v4_pinned = true;
                }
                Err(_) => b = make_base(),
            }
        }
        if let Some(p6) = v6_port.filter(|&v| v > 0) {
            b = match b.bind_addr(SocketAddr::from((Ipv6Addr::UNSPECIFIED, p6))) {
                Ok(bound6) => bound6,
                Err(_) => {
                    v4_pinned = false;
                    make_base()
                }
            };
        }
        if v4_pinned {
            for ext in externals {
                if !ziagent_iroh_wire::is_unusable_direct_ip(ext.ip()) {
                    b = b.external_addr(*ext);
                }
            }
        }
        b
    };
    builder = builder
        .secret_key(secret)
        .alpns(vec![ZI_MOBILE_ALPN.to_vec()])
        .transport_config(low_mem_quic_config());
    builder
}

async fn bind_iroh_endpoint(
    secret: SecretKey,
    preferred_v4_port: Option<u16>,
    preferred_v6_port: Option<u16>,
    source: Ipv4Addr,
    externals: &[SocketAddr],
) -> Result<Endpoint, String> {
    if (preferred_v4_port.is_some() || preferred_v6_port.is_some())
        && let Ok(ep) = build_iroh_builder(
            secret.clone(),
            preferred_v4_port,
            preferred_v6_port,
            source,
            externals,
        )
        .bind()
        .await
    {
        return Ok(ep);
    }
    if preferred_v4_port.is_some()
        && let Ok(ep) = build_iroh_builder(
            secret.clone(),
            preferred_v4_port,
            None,
            source,
            externals,
        )
        .bind()
        .await
    {
        return Ok(ep);
    }
    build_iroh_builder(secret, None, None, Ipv4Addr::UNSPECIFIED, &[])
        .bind()
        .await
        .map_err(|e| format!("启动 iroh QUIC 节点失败：{e}"))
}

/// 将本机当前所有可达公网 IPv6、局域网 IPv4 及 STUN 映射地址同步进 `iroh::Endpoint` 外部地址集：
/// 无中继模式（`N0DisableRelay`）下不经过中继 QAD，显式维护 `external_addr` 是让 `PkarrPublisher`
/// 将双栈直连地址实时发布到 `dns.iroh.link/pkarr` 的关键。
async fn sync_endpoint_external_addrs(
    endpoint: &Endpoint,
    direct_ips: &[IpAddr],
    extra_externals: &[SocketAddr],
    registered: &mut HashSet<SocketAddr>,
) {
    let mut v4_port: Option<u16> = None;
    let mut v6_port: Option<u16> = None;
    for sa in endpoint.bound_sockets() {
        if sa.is_ipv4() && v4_port.is_none() && sa.port() > 0 {
            v4_port = Some(sa.port());
        } else if sa.is_ipv6() && v6_port.is_none() && sa.port() > 0 {
            v6_port = Some(sa.port());
        }
    }
    let mut desired = HashSet::<SocketAddr>::new();
    for &ip in direct_ips {
        if ziagent_iroh_wire::is_unusable_direct_ip(ip) {
            continue;
        }
        let port = match ip {
            IpAddr::V4(_) => v4_port,
            IpAddr::V6(_) => v6_port,
        };
        if let Some(p) = port {
            desired.insert(SocketAddr::new(ip, p));
        }
    }
    for &ext in extra_externals {
        if !ziagent_iroh_wire::is_unusable_direct_ip(ext.ip()) {
            desired.insert(ext);
        }
    }
    let stale: Vec<SocketAddr> = registered.difference(&desired).copied().collect();
    for old in stale {
        let _ = endpoint.remove_external_addr(&old).await;
        registered.remove(&old);
    }
    let added: Vec<SocketAddr> = desired.difference(registered).copied().collect();
    for sa in added {
        endpoint.add_external_addr(sa).await;
        registered.insert(sa);
    }
}

fn lan_ip_cache() -> &'static StdRwLock<(Option<Instant>, Vec<std::net::IpAddr>)> {
    static CACHE: OnceLock<StdRwLock<(Option<Instant>, Vec<std::net::IpAddr>)>> = OnceLock::new();
    CACHE.get_or_init(|| StdRwLock::new((None, Vec::new())))
}

fn collect_direct_ips() -> Vec<std::net::IpAddr> {
    let mut ips = detect_lan_ipv4s();
    ips.truncate(3);
    for v6 in detect_global_ipv6s() {
        if !ips.contains(&v6) {
            ips.push(v6);
        }
    }
    ips
}

fn cached_ips_if_fresh() -> Option<Vec<std::net::IpAddr>> {
    let guard = lan_ip_cache().read().unwrap_or_else(|e| e.into_inner());
    guard.0.filter(|at| at.elapsed() < Duration::from_secs(60)).map(|_| guard.1.clone())
}

fn cached_direct_ips_sync() -> Vec<std::net::IpAddr> {
    if let Some(ips) = cached_ips_if_fresh() { return ips; }
    let fresh = collect_direct_ips();
    *lan_ip_cache().write().unwrap_or_else(|e| e.into_inner()) = (Some(Instant::now()), fresh.clone());
    fresh
}

async fn refresh_direct_ips_cache_async() -> Vec<std::net::IpAddr> {
    let fresh = tokio::task::spawn_blocking(collect_direct_ips).await.unwrap_or_default();
    *lan_ip_cache().write().unwrap_or_else(|e| e.into_inner()) = (Some(Instant::now()), fresh.clone());
    fresh
}

async fn cached_direct_ips_async() -> Vec<std::net::IpAddr> {
    if let Some(ips) = cached_ips_if_fresh() { return ips; }
    refresh_direct_ips_cache_async().await
}

fn global_stun_cache() -> &'static StdRwLock<Vec<String>> {
    static STUN_CACHE: OnceLock<StdRwLock<Vec<String>>> = OnceLock::new();
    STUN_CACHE.get_or_init(|| StdRwLock::new(Vec::new()))
}

fn set_global_stun_addrs(addrs: &[SocketAddr]) {
    *global_stun_cache().write().unwrap_or_else(|e| e.into_inner()) =
        addrs.iter().map(|a| a.to_string()).collect();
}

pub(crate) fn endpoint_hint_fast(endpoint: &Endpoint) -> IrohQrHint {
    let cached = cached_direct_ips_sync();
    let stun = global_stun_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    build_qr_hint_from_endpoint(endpoint, &cached, &stun)
}

fn rendezvous_local_addrs(ep: &Endpoint) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in ep.addr().addrs.iter() {
        if let TransportAddr::Ip(sa) = a
            && sa.port() >= 1024
            && !sa.ip().is_loopback()
            && !sa.ip().is_unspecified()
            && !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip())
            && !out.contains(sa)
        {
            out.push(*sa);
        }
    }
    let bound = ep.bound_sockets();
    if let Some(p) = bound.iter().find(|s| s.is_ipv6()).map(|s| s.port()) {
        for ip in ziagent_iroh_wire::physical_ipv6_candidates() {
            let sa = SocketAddr::new(IpAddr::V6(ip), p);
            if !out.contains(&sa) {
                out.push(sa);
            }
        }
    }
    if let Some(p) = bound.iter().find(|s| s.is_ipv4()).map(|s| s.port())
        && p >= 1024
    {
        for ip in ziagent_iroh_wire::physical_ipv4_candidates() {
            let sa = SocketAddr::new(IpAddr::V4(ip), p);
            if !out.contains(&sa) {
                out.push(sa);
            }
        }
    }
    out
}

fn rendezvous_request_key(req: &[u8; 12]) -> String {
    let mut out = String::with_capacity(24);
    for b in req {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// 零中继加密会合循环（裁定 3B）：以一次性配对码 / 设备令牌哈希派生短时加密通道，
/// 轮询手机发布的公网候选后立即反向拨号打洞，并回写本机候选供手机直拨；
/// 记录有效窗 45s 且按请求号去重，避免重复拨号风暴。`local-only` 构建无目录时空转。
async fn rendezvous_punch_loop(
    ep: Endpoint,
    pairing: Arc<PairingGate>,
    active_peers: Arc<StdRwLock<HashSet<String>>>,
) {
    use ziagent_iroh_wire::rendezvous::{Channel, Directory};
    let Some(dir) = Directory::new(&ep) else {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    };
    let mut handled: std::collections::HashMap<String, (String, std::time::Instant)> =
        std::collections::HashMap::new();
    let mut idle_rounds: u32 = 0;
    loop {
        let mut acted = false;
        if let Some(ticket) = pairing.current_ticket()
            && let Some(ch) = Channel::qr(ep.id(), &ticket.code)
            && let Some(offer) = dir.request(&ch).await
        {
            crate::daemon_log::write(
                "INFO",
                &format!(
                    "rendezvous qr offer peer={} addrs={} v6={}",
                    offer.peer,
                    offer.addrs.len(),
                    offer.addrs.iter().filter(|a| a.is_ipv6()).count()
                ),
            );
            let peer = offer.peer.to_string();
            let key = rendezvous_request_key(&offer.request_id);
            if handled.get(&peer).map(|(r, _)| r != &key).unwrap_or(true) {
                handled.insert(peer.clone(), (key, std::time::Instant::now()));
                let ans = offer.reply(ep.id(), rendezvous_local_addrs(&ep));
                let _ = dir.answer(&ch, &ans).await;
                let ep_c = ep.clone();
                let addrs: Vec<String> = offer.addrs.iter().map(|a| a.to_string()).collect();
                tokio::spawn(async move {
                    punch_peer_direct(ep_c, peer, addrs, false).await;
                });
                acted = true;
            }
        }
        let connected = active_peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for (hash, stored_peer) in pairing.paired_rendezvous_targets() {
            if stored_peer
                .as_deref()
                .is_some_and(|pid| connected.contains(pid))
            {
                continue;
            }
            let Some(ch) = Channel::paired(ep.id(), &hash) else {
                continue;
            };
            if let Some(offer) = dir.request(&ch).await {
                crate::daemon_log::write(
                    "INFO",
                    &format!(
                        "rendezvous paired offer peer={} addrs={} v6={}",
                        offer.peer,
                        offer.addrs.len(),
                        offer.addrs.iter().filter(|a| a.is_ipv6()).count()
                    ),
                );
                let peer = offer.peer.to_string();
                let key = rendezvous_request_key(&offer.request_id);
                if handled.get(&peer).map(|(r, _)| r != &key).unwrap_or(true) {
                    handled.insert(peer.clone(), (key, std::time::Instant::now()));
                    let ans = offer.reply(ep.id(), rendezvous_local_addrs(&ep));
                    let _ = dir.answer(&ch, &ans).await;
                    let ep_c = ep.clone();
                    let addrs: Vec<String> =
                        offer.addrs.iter().map(|a| a.to_string()).collect();
                    tokio::spawn(async move {
                        punch_peer_direct(ep_c, peer, addrs, false).await;
                    });
                    acted = true;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if handled.len() > 128 {
            handled.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(600));
        }
        if acted {
            idle_rounds = 0;
            tokio::time::sleep(Duration::from_millis(1200)).await;
        } else if pairing.current_ticket().is_some() {
            // 配对窗口内高频轮询：手机 offer 到达后尽快反向打洞并回信（解析本身有 2.4s 上限）。
            tokio::time::sleep(Duration::from_millis(400)).await;
        } else {
            idle_rounds = idle_rounds.saturating_add(1);
            let wait_ms = if idle_rounds < 20 { 3500 } else { 8000 };
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }
    }
}


/// 对称 NAT 打洞：按手机上报的公网候选（对称时扩展为端口窗口）逐个发起直连握手，
/// 任一命中即代表双向直连可达（手机端接受环会清退探针退避并由阶段探针接管主连接）。
async fn punch_peer_direct(ep: Endpoint, peer_id: String, addrs: Vec<String>, symmetric: bool) {
    let Ok(pid) = peer_id.parse::<iroh::EndpointId>() else { return; };
    let mut targets: Vec<SocketAddr> = Vec::new();
    for raw in &addrs {
        let Ok(sa) = raw.parse::<SocketAddr>() else { continue; };
        if symmetric && sa.is_ipv4() {
            let base = i32::from(sa.port());
            for off in -2..=14i32 {
                let p = base + off;
                if (1024..=65534).contains(&p) {
                    let cand = SocketAddr::new(sa.ip(), p as u16);
                    if !targets.contains(&cand) {
                        targets.push(cand);
                    }
                }
            }
        } else if !targets.contains(&sa) {
            targets.push(sa);
        }
    }
    let total = targets.len();
    let v6_count = targets.iter().filter(|t| t.is_ipv6()).count();
    targets.truncate(32);
    if targets.is_empty() {
        return;
    }
    let targets_desc = targets
        .iter()
        .take(8)
        .map(|a| a.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut set = tokio::task::JoinSet::new();
    for cand in targets {
        let ep_c = ep.clone();
        let pid_o = pid;
        set.spawn(async move {
            let addr = EndpointAddr::new(pid_o).with_ip_addr(cand);
            match tokio::time::timeout(Duration::from_millis(4000), ep_c.connect(addr, ZI_MOBILE_ALPN)).await {
                Ok(Ok(conn)) => {
                    let remote = conn.remote_id().to_string();
                    conn.close(0u32.into(), b"punch-ok");
                    Some((cand, remote))
                }
                _ => None,
            }
        });
    }
    let winner = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(joined) = set.join_next().await {
            if let Ok(Some(hit)) = joined {
                return Some(hit);
            }
        }
        None
    })
    .await;
    set.shutdown().await;
    match winner {
        Ok(Some((cand, remote))) => crate::daemon_log::write(
            "INFO",
            &format!("direct punch ok peer={} via={} remote={}", peer_id, cand, remote),
        ),
        _ => crate::daemon_log::write(
            "INFO",
            &format!(
                "direct punch fail peer={} targets={} v6={} v4={} addrs=[{}]",
                peer_id,
                total,
                v6_count,
                total.saturating_sub(v6_count),
                targets_desc
            ),
        ),
    }
}

fn endpoint_is_loopback_only(endpoint: &Endpoint) -> bool {
    let sockets = endpoint.bound_sockets();
    !sockets.is_empty() && sockets.iter().all(|sa| sa.ip().is_loopback())
}

fn build_qr_hint_from_endpoint(
    endpoint: &Endpoint,
    direct_ips: &[std::net::IpAddr],
    extra_addrs: &[String],
) -> IrohQrHint {
    let loopback_only = endpoint_is_loopback_only(endpoint);
    let addr = endpoint.addr();
    let mut direct_addrs: Vec<String> = Vec::new();
    let mut relay_url: Option<String> = None;
    let mut bound_v4_port: Option<u16> = None;
    let mut bound_v6_port: Option<u16> = None;
    for sa in endpoint.bound_sockets() {
        if sa.is_ipv4() && bound_v4_port.is_none() {
            bound_v4_port = Some(sa.port());
        } else if sa.is_ipv6() && bound_v6_port.is_none() {
            bound_v6_port = Some(sa.port());
        }
    }
    for ta in &addr.addrs {
        match ta {
            TransportAddr::Ip(sa) => {
                if sa.is_ipv4() && bound_v4_port.is_none() {
                    bound_v4_port = Some(sa.port());
                } else if sa.is_ipv6() && bound_v6_port.is_none() {
                    bound_v6_port = Some(sa.port());
                }
                if !sa.ip().is_loopback() && !sa.ip().is_unspecified() {
                    let s = sa.to_string();
                    if !direct_addrs.contains(&s) {
                        direct_addrs.push(s);
                    }
                }
            }
            TransportAddr::Relay(url) => {
                if relay_url.is_none() {
                    relay_url = Some(url.to_string());
                }
            }
            _ => {}
        }
    }
    // 将物理网卡局域网 IPv4 与公网 IPv6 置顶，同时保留 STUN/portmapper 外网映射地址，助力同网与跨网直连。
    if !loopback_only {
        let mut prioritized: Vec<String> = Vec::new();
        for &ip in direct_ips {
            // v6 地址只能用 v6 绑定端口（用 v4 端口必失败）；无 v6 绑定时跳过而非错配端口。
            let port = match ip {
                std::net::IpAddr::V4(_) => bound_v4_port.or(bound_v6_port),
                std::net::IpAddr::V6(_) => bound_v6_port,
            };
            if let Some(p) = port {
                let s = SocketAddr::new(ip, p).to_string();
                if !prioritized.contains(&s) {
                    prioritized.push(s);
                }
            }
        }
        for existing in direct_addrs {
            if !prioritized.contains(&existing) {
                prioritized.push(existing);
            }
        }
        prioritized.truncate(6);
        direct_addrs = prioritized;
    }
    if !loopback_only {
        // STUN 公网映射地址一并注入（去重后置于已有地址之后，供跨网直连尝试）。
        for extra in extra_addrs {
            if !direct_addrs.iter().any(|a| a == extra) {
                direct_addrs.push(extra.clone());
            }
        }
        direct_addrs.truncate(8);
    }
    // 纯本地离线测试时保留 loopback 地址便于单元测试直连。
    if direct_addrs.is_empty() {
        for sa in endpoint.bound_sockets().into_iter().take(2) {
            direct_addrs.push(sa.to_string());
        }
    }
    // 过滤 Fake-IP/隧道/文档段地址：永不把 VPN 隧道地址发布为直连候选。
    if !loopback_only {
        direct_addrs.retain(|s| {
            s.parse::<SocketAddr>()
                .map(|sa| !ziagent_iroh_wire::is_unusable_direct_ip(sa.ip()))
                .unwrap_or(false)
        });
        // 二维码载荷收敛：每类只留首个（局域网 IPv4 / 公网 IPv6 / 公网 IPv4），
        // 降低码密度便于手机扫码；其余地址由加密会合与身份发现补齐。
        let mut picked: Vec<String> = Vec::new();
        let mut classes_seen = [false; 3];
        for s in &direct_addrs {
            let Ok(sa) = s.parse::<SocketAddr>() else {
                continue;
            };
            let class = match sa.ip() {
                std::net::IpAddr::V6(_) => 1,
                std::net::IpAddr::V4(v4) if v4.is_private() => 0,
                std::net::IpAddr::V4(_) => 2,
            };
            if !classes_seen[class] {
                classes_seen[class] = true;
                picked.push(s.clone());
            }
            if picked.len() >= 4 {
                break;
            }
        }
        if picked.is_empty() {
            picked = direct_addrs.iter().take(4).cloned().collect();
        }
        direct_addrs = picked;
    }
    // 免费中继已移除：只透传端点实际接入的自定义中继（没有就是空）。
    let relay = relay_url;
    IrohQrHint {
        id: endpoint.id().to_string(),
        relay,
        addrs: direct_addrs,
    }
}

pub(crate) fn default_iroh_key_path() -> Result<PathBuf, String> {
    ziagent_core::paths::ziagent_home_dir()
        .map(|h| h.join("mobile_iroh_key.bin"))
        .ok_or_else(|| "找不到 ZiAgent 主目录".into())
}

pub(crate) fn load_or_create_secret_key(custom_path: Option<&Path>) -> Result<SecretKey, String> {
    let path = match custom_path {
        Some(p) => p.to_path_buf(),
        None => default_iroh_key_path()?,
    };
    if let Ok(bytes) = std::fs::read(&path)
        && bytes.len() == 32
    {
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        return Ok(SecretKey::from_bytes(&arr));
    }
    let mut raw = [0u8; 32];
    raw[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let sk = SecretKey::from_bytes(&raw);
    let _ = crate::http::write_private_file_atomic(&path, &sk.to_bytes());
    Ok(sk)
}

async fn accept_loop(
    endpoint: Endpoint,
    manager: Arc<SessionManager>,
    pairing: Arc<PairingGate>,
    router: Router,
    stun_addrs: Arc<StdRwLock<Vec<String>>>,
    live_conns: Arc<AtomicUsize>,
    active_peers: Arc<StdRwLock<HashSet<String>>>,
    last_activity_ms: Arc<AtomicU64>,
) {
    while let Some(incoming) = endpoint.accept().await {
        let endpoint = endpoint.clone();
        let manager = manager.clone();
        let pairing = pairing.clone();
        let router = router.clone();
        let stun_addrs = stun_addrs.clone();
        let live_conns = live_conns.clone();
        let active_peers = active_peers.clone();
        let last_activity_ms = last_activity_ms.clone();
        tokio::spawn(async move {
            let accepting = match incoming.accept() {
                Ok(a) => a,
                Err(e) => {
                    crate::daemon_log::write("WARN", &format!("iroh incoming accept error={e}"));
                    return;
                }
            };
            let conn = match accepting.await {
                Ok(c) => c,
                Err(e) => {
                    crate::daemon_log::write("WARN", &format!("iroh handshake failed error={e}"));
                    return;
                }
            };
            let peer_id = conn.remote_id().to_string();
            live_conns.fetch_add(1, Ordering::AcqRel);
            active_peers
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(peer_id.clone());
            last_activity_ms.store(ziagent_core::now_ms(), Ordering::Release);
            let (remote_desc, on_relay) = {
                let paths = conn.paths();
                paths
                    .iter()
                    .find(|pp| pp.is_selected())
                    .or_else(|| paths.iter().next())
                    .map(|pp| {
                        let ra = pp.remote_addr();
                        (format!("{:?}", ra), matches!(ra, TransportAddr::Relay(_)))
                    })
                    .unwrap_or_else(|| ("-".to_owned(), false))
            };
            crate::daemon_log::write(
                "INFO",
                &format!("iroh mobile peer connected peer={peer_id} remote={remote_desc}"),
            );
            loop {
                let Ok((send, recv)) = conn.accept_bi().await else {
                    break;
                };
                let endpoint = endpoint.clone();
                let manager = manager.clone();
                let pairing = pairing.clone();
                let router = router.clone();
                let stun_snapshot = stun_addrs
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let peer_id = peer_id.clone();
                tokio::spawn(async move {
                    handle_bi_stream(
                        send,
                        recv,
                        endpoint,
                        manager,
                        pairing,
                        router,
                        stun_snapshot,
                        peer_id,
                        on_relay,
                    )
                    .await;
                });
            }
            live_conns.fetch_sub(1, Ordering::AcqRel);
            if live_conns.load(Ordering::Acquire) == 0 {
                active_peers.write().unwrap_or_else(|e| e.into_inner()).clear();
            } else {
                active_peers
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&peer_id);
            }
            crate::daemon_log::write("INFO", &format!("iroh mobile peer disconnected peer={peer_id}"));
        });
    }
}

async fn handle_bi_stream(
    mut send: iroh::endpoint::SendStream,
    mut recv: iroh::endpoint::RecvStream,
    endpoint: Endpoint,
    manager: Arc<SessionManager>,
    pairing: Arc<PairingGate>,
    router: Router,
    stun_addrs: Vec<String>,
    peer_id: String,
    on_relay: bool,
) {
    let mut kind = [0u8; 1];
    if recv.read_exact(&mut kind).await.is_err() {
        return;
    }
    match kind[0] {
        STREAM_RPC => handle_rpc_stream(&mut send, &mut recv, router).await,
        STREAM_PUSH => handle_push_stream(send, recv, endpoint, manager, pairing, stun_addrs, peer_id, on_relay).await,
        _ => {
            let _ = send.finish();
        }
    }
}

async fn handle_rpc_stream(
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
    mut router: Router,
) {
    let Some(hdr_bytes) = read_len_prefixed(recv, MAX_RPC_HEADER_BYTES).await else {
        let _ = write_rpc_error(send, StatusCode::BAD_REQUEST, "RPC 请求头损坏").await;
        return;
    };
    let Ok(hdr) = serde_json::from_slice::<RpcRequestHeader>(&hdr_bytes) else {
        let _ = write_rpc_error(send, StatusCode::BAD_REQUEST, "RPC 请求头 JSON 无效").await;
        return;
    };
    let body_bytes = match recv.read_to_end(MAX_RPC_REQ_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let _ = write_rpc_error(send, StatusCode::PAYLOAD_TOO_LARGE, "RPC 请求体超限").await;
            return;
        }
    };
    let method = Method::from_bytes(hdr.method.trim().as_bytes()).unwrap_or(Method::GET);
    let path = if hdr.path.starts_with('/') {
        hdr.path
    } else {
        format!("/{}", hdr.path)
    };

    let mut req_builder = Request::builder()
        .method(method)
        .uri(&path)
        .header(header::HOST, "ziagent-iroh.local")
        .header("x-ziagent-protocol", "1");

    if let Some(tok) = hdr.token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        req_builder = req_builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    let mut has_entrypoint = false;
    let mut has_content_type = false;
    for (k, v) in &hdr.headers {
        let kl = k.to_ascii_lowercase();
        if kl == "host" || kl == "authorization" || kl == "content-length" {
            continue;
        }
        if kl == "x-ziagent-entrypoint" {
            has_entrypoint = true;
        }
        if kl == "content-type" {
            has_content_type = true;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            req_builder = req_builder.header(hn, hv);
        }
    }
    if !has_entrypoint {
        req_builder = req_builder.header("x-ziagent-entrypoint", "mobile_chat");
    }
    if !has_content_type && !body_bytes.is_empty() && !path.starts_with("/v1/personal/blobs/") {
        req_builder = req_builder.header(header::CONTENT_TYPE, "application/json");
    }

    let Ok(request) = req_builder.body(Body::from(body_bytes)) else {
        let _ = write_rpc_error(send, StatusCode::BAD_REQUEST, "无法构造内部请求").await;
        return;
    };

    let response = match router.call(request).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    let status = response.status();
    if path.starts_with("/v1/auth/connect/") {
        crate::daemon_log::write(
            "INFO",
            &format!("iroh pairing redeem status={}", status.as_u16()),
        );
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let resp_body =
        match axum::body::to_bytes(response.into_body(), MAX_RPC_RESP_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(err) => {
                // axum_core::Error 的 source 链含 http_body_util::LengthLimitError（Display="length limit exceeded"）；
                // 本 crate 未直依赖 http-body-util（Cargo.toml 不在本次改动范围），按类型名/消息识别超限。
                let mut is_length_limit = false;
                let mut cur = std::error::Error::source(&err);
                while let Some(src) = cur {
                    if src.to_string() == "length limit exceeded"
                        || std::any::type_name_of_val(src).ends_with("LengthLimitError")
                    {
                        is_length_limit = true;
                        break;
                    }
                    cur = std::error::Error::source(src);
                }
                if is_length_limit {
                    let _ = write_rpc_error(
                        send,
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "RPC 响应体超过上限",
                    )
                    .await;
                } else {
                    let _ = write_rpc_error(
                        send,
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "RPC 响应读取失败",
                    )
                    .await;
                }
                return;
            }
        };
    let _ = write_rpc_response(send, status, &content_type, &resp_body).await;
}

async fn write_rpc_error(
    send: &mut iroh::endpoint::SendStream,
    status: StatusCode,
    msg: &str,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(&json!({ "error": msg, "protocol_version": 1 })).unwrap_or_default();
    ziagent_iroh_wire::write_rpc_response(send, status.as_u16(), "application/json", &body).await
}

async fn write_rpc_response(
    send: &mut iroh::endpoint::SendStream,
    status: StatusCode,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    ziagent_iroh_wire::write_rpc_response(send, status.as_u16(), content_type, body).await
}

struct SessionSubGuard {
    manager: Arc<SessionManager>,
    session_id: String,
}

impl Drop for SessionSubGuard {
    fn drop(&mut self) {
        self.manager.sub_dec(&self.session_id);
    }
}

struct SessionSlot {
    session_id: String,
    rx: tokio::sync::watch::Receiver<Arc<crate::worker::View>>,
    _guard: SessionSubGuard,
    prev_view: Option<Arc<crate::worker::View>>,
    needs_emit: bool,
    seq: u64,
    /// 订阅代次：本槽位 incarnation 唯一编号，新槽位必新代次，槽位复用保持代次与序号连续。
    epoch: u64,
    /// PUSH 窗口起点（60 条/256 KiB 字节感知窗口的滑动状态，每槽位自维护）。
    window_start: Option<usize>,
}

const MAX_PUSH_SESSION_SLOTS: usize = 8;

/// 推送订阅代次发号器（进程级单调，0 保留给未协商旧路径）。
static NEXT_SUBSCRIPTION_EPOCH: AtomicU64 = AtomicU64::new(1);

fn next_subscription_epoch() -> u64 {
    NEXT_SUBSCRIPTION_EPOCH.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
struct ViewRingCache {
    sessions: std::collections::VecDeque<String>,
    entries: std::collections::HashMap<String, std::collections::VecDeque<Arc<crate::worker::View>>>,
}

fn view_ring_cache() -> &'static StdRwLock<ViewRingCache> {
    static CACHE: OnceLock<StdRwLock<ViewRingCache>> = OnceLock::new();
    CACHE.get_or_init(|| StdRwLock::new(ViewRingCache::default()))
}

/// 环内检查点窗口化（60 条/256 KiB，与 `ipc::slice_byte_window_view` 同规格）：
/// - 全量视图（watch 通道原样，`items_offset==0` 且 `total_items<=items.len()`）：以全新窗口
///   状态取尾窗口，不借发送槽位 sticky 起点——sticky 起点下发送窗口跨度可达 120 条，
///   直接存入环会突破 60 条规格；
/// - 已窗口化视图（PUSH 发送窗口）：二次 `slice_byte_window_view` 会按相对起点覆写
///   `items_offset`/`total_items`，故仅裁最旧超额条目并同步推进绝对起点与 `item_revs`；
///   其字节已由发送窗口切片保证（单条超限保留最新一条，交线协议写前封口兜底），裁剪子集仍满足。
fn windowed_checkpoint_view(view: &Arc<crate::worker::View>) -> Arc<crate::worker::View> {
    let items_len = view.session.items.len();
    let already_windowed = view.session.items_offset > 0 || view.session.total_items > items_len;
    if !already_windowed {
        return Arc::new(crate::ipc::slice_byte_window_view(view, &mut None));
    }
    let excess = items_len.saturating_sub(crate::ipc::PUSH_WINDOW_MAX_ITEMS);
    if excess == 0 {
        return Arc::clone(view);
    }
    let mut win = (**view).clone();
    win.session.items = Arc::new(win.session.items[excess..].to_vec());
    let old_revs = win.session.item_revs.take();
    win.session.item_revs = old_revs.and_then(|revs| {
        if revs.len() >= items_len {
            Some(Arc::new(revs[excess..].to_vec()))
        } else {
            None
        }
    });
    win.session.items_offset += excess;
    win.session.run_item_start = win.session.run_item_start.saturating_sub(excess);
    Arc::new(win)
}

fn record_idle_checkpoint(view: &Arc<crate::worker::View>) {
    let sid = view.session.session_id.as_str();
    if sid.is_empty() || view.event_revision == 0 || !view.is_idle_stable() {
        return;
    }
    // 先对全量/发送视图做窗口化，再把窗口视图记入环（16 会话 x 4 环恒为尾窗口，不再整段持有全量历史）。
    let checkpoint = windowed_checkpoint_view(view);
    let mut cache = view_ring_cache().write().unwrap_or_else(|e| e.into_inner());
    if !cache.entries.contains_key(sid) {
        if cache.sessions.len() >= 16
            && let Some(evicted) = cache.sessions.pop_front()
        {
            cache.entries.remove(&evicted);
        }
        cache.sessions.push_back(sid.to_owned());
    }
    let ring = cache.entries.entry(sid.to_owned()).or_default();
    if let Some(pos) = ring.iter().position(|v| v.event_revision == checkpoint.event_revision) {
        ring.remove(pos);
    } else if ring.len() >= 4 {
        ring.pop_front();
    }
    ring.push_back(checkpoint);
}

fn lookup_idle_checkpoint(session_id: &str, rev: u64) -> Option<Arc<crate::worker::View>> {
    if rev == 0 {
        return None;
    }
    let cache = view_ring_cache().read().unwrap_or_else(|e| e.into_inner());
    cache
        .entries
        .get(session_id)
        .and_then(|ring| ring.iter().find(|v| v.event_revision == rev).cloned())
}

fn is_idle_rev_match(v: &crate::worker::View, known_rev: Option<u64>) -> bool {
    known_rev.is_some_and(|r| r > 0 && v.event_revision == r) && v.is_idle_stable()
}

/// 轮转扫描起点：游标对当前槽位数取模（订阅增删后游标自动收敛）。
fn slot_scan_start(cursor: usize, len: usize) -> usize {
    if len == 0 { 0 } else { cursor % len }
}

/// 槽位推进：下一槽位（回绕）；空表恒 0。
fn slot_after(len: usize, idx: usize) -> usize {
    if len == 0 { 0 } else { (idx + 1) % len }
}

#[cfg(test)]
mod push_rotation_tests {
    use super::{slot_after, slot_scan_start};

    #[test]
    fn rotation_cycles_all_slots() {
        let mut cur = 0;
        let mut served = Vec::new();
        for _ in 0..9 {
            served.push(cur);
            cur = slot_after(3, cur);
        }
        assert_eq!(served, vec![0, 1, 2, 0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn cursor_clamps_after_shrink() {
        assert_eq!(slot_scan_start(7, 3), 1);
        assert_eq!(slot_scan_start(5, 0), 0);
        assert_eq!(slot_after(0, 0), 0);
        assert_eq!(slot_after(1, 0), 0);
    }
}

/// 激活或复用订阅槽位；若命中同 `known_rev` 空闲态则返回 `(rev, epoch)` 发送轻量 `SessionAck`，
/// 若命中 `ViewRingCache` 历史稳定检查点则以增量 `Delta` 续传，否则发全量快照。
async fn push_or_activate_slot(
    slots: &mut Vec<SessionSlot>,
    manager: &Arc<SessionManager>,
    session_id: String,
    known_rev: Option<u64>,
) -> Option<(u64, u64)> {
    let clean = session_id.trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(pos) = slots.iter().position(|s| s.session_id == clean) {
        let mut existing = slots.remove(pos);
        let existing_epoch = existing.epoch;
        let cur = existing.rx.borrow_and_update().clone();
        record_idle_checkpoint(&cur);
        let mut ack_rev = None;
        if is_idle_rev_match(&cur, known_rev) {
            existing.prev_view = Some(cur.clone());
            existing.needs_emit = false;
            ack_rev = Some(cur.event_revision);
        } else if let Some(prev) = known_rev
            .and_then(|r| lookup_idle_checkpoint(clean, r))
            .filter(|p| cur.session.items.len() >= p.session.items.len())
        {
            existing.prev_view = Some(prev);
            existing.needs_emit = true;
        } else {
            existing.prev_view = None;
            existing.needs_emit = true;
        }
        slots.push(existing);
        return ack_rev.map(|rev| (rev, existing_epoch));
    }
    let Ok(mut rx) = manager.subscribe(clean).await else {
        return None;
    };
    if slots.len() >= MAX_PUSH_SESSION_SLOTS {
        slots.remove(0);
    }
    manager.sub_inc(clean);
    let cur = rx.borrow_and_update().clone();
    record_idle_checkpoint(&cur);
    // 新槽位必为新代次：首帧强制全量快照（不走检查点增量续传，检查点基线与手机端本地基线
    // 的对应关系无法用代次证明），快照装好后增量同代连续。空闲精确命中仍可走轻量 Ack。
    let epoch = next_subscription_epoch();
    let (prev_view, needs_emit, ack_rev) = if is_idle_rev_match(&cur, known_rev) {
        (Some(cur.clone()), false, Some((cur.event_revision, epoch)))
    } else {
        (None, true, None)
    };
    slots.push(SessionSlot {
        session_id: clean.to_owned(),
        rx,
        _guard: SessionSubGuard {
            manager: manager.clone(),
            session_id: clean.to_owned(),
        },
        prev_view,
        needs_emit,
        seq: 0,
        epoch,
        window_start: None,
    });
    ack_rev
}

async fn wait_slots_changed(slots: &mut [SessionSlot]) -> Option<(usize, bool)> {
    if slots.is_empty() {
        return std::future::pending().await;
    }
    let futs: Vec<_> = slots
        .iter_mut()
        .enumerate()
        .map(|(idx, slot)| {
            Box::pin(async move {
                let ok = slot.rx.changed().await.is_ok();
                (idx, ok)
            })
        })
        .collect();
    let (res, _, _) = futures::future::select_all(futs).await;
    Some(res)
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum PushOutFrame<'a> {
    Unauthorized,
    Hello {
        device_id: &'a str,
        device_name: &'a str,
        peer_endpoint_id: &'a str,
        relay_url: Option<&'a str>,
        direct_addrs: &'a [String],
        catalog_epoch: u64,
        models_epoch: u64,
        personal_latest_seq: u64,
    },
    Session {
        session_id: &'a str,
        view: &'a ziagent_harness::live::SessionView,
        error: Option<&'a str>,
        notice: Option<&'a str>,
        event_revision: u64,
        seq: u64,
        subscription_epoch: u64,
        base_seq: u64,
    },
    SessionAck {
        session_id: &'a str,
        event_revision: u64,
        subscription_epoch: u64,
    },
    Delta {
        session_id: &'a str,
        delta: &'a crate::daemon::SessionDelta,
    },
    Catalog {
        catalog: &'a crate::daemon::SessionCatalog,
    },
    Models {
        default_model: &'a str,
        model_catalog: &'a [Value],
        configured_providers: &'a [Value],
    },
    BotEvent {
        event: &'a Value,
    },
    GroupEvent {
        event: &'a crate::group_orchestrator::GroupPushEvent,
    },
    ScheduleEvent {
        event: &'a crate::scheduler::SchedulePushEvent,
    },
    PersonalEvent {
        event: &'a crate::personal_space::PersonalPushEvent,
    },
    Pong {
        ts: u64,
    },
}

async fn handle_push_stream(
    mut send: iroh::endpoint::SendStream,
    mut recv: iroh::endpoint::RecvStream,
    endpoint: Endpoint,
    manager: Arc<SessionManager>,
    pairing: Arc<PairingGate>,
    stun_addrs: Vec<String>,
    peer_id: String,
    on_relay: bool,
) {
    let Some(auth_bytes) = read_len_prefixed(&mut recv, MAX_PUSH_CTRL_BYTES).await else {
        return;
    };
    let Ok(auth) = serde_json::from_slice::<PushAuthHeader>(&auth_bytes) else {
        return;
    };
    let Some(device) = pairing.verify_device_token(&auth.token) else {
        let _ = write_push_json(&mut send, &PushOutFrame::Unauthorized).await;
        let _ = send.finish();
        return;
    };
    // 自动回填已鉴权手机的持久 EndpointId，使此前已配对的存量手机无需重扫二维码即具备无中继 Pkarr 反向打洞能力。
    pairing.bind_device_endpoint(&device.device_id, &peer_id);

    let mut catalog_rx = manager.subscribe_catalog();
    let mut model_rx = manager.subscribe_models();
    let mut bot_rx = manager.subscribe_bots();
    let mut group_rx = manager.groups().subscribe();
    let mut sched_rx = manager.subscribe_schedule_events();
    let mut personal_rx = manager.personal().subscribe();

    let mut last_ips = if endpoint_is_loopback_only(&endpoint) {
        Vec::new()
    } else {
        cached_direct_ips_async().await
    };
    let mut last_hint = build_qr_hint_from_endpoint(&endpoint, &last_ips, &stun_addrs);
    let catalog_epoch_now = manager
        .catalog_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let models_epoch_now = manager
        .models_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let personal_latest_seq = manager.personal().latest_seq();
    if write_push_json(
        &mut send,
        &PushOutFrame::Hello {
            device_id: &device.device_id,
            device_name: &device.name,
            peer_endpoint_id: &last_hint.id,
            relay_url: last_hint.relay.as_deref(),
            direct_addrs: &last_hint.addrs,
            catalog_epoch: catalog_epoch_now,
            models_epoch: models_epoch_now,
            personal_latest_seq,
        },
    )
    .await
    .is_err()
    {
        return;
    }

    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel::<PushControlOp>(32);
    let ctrl_reader = tokio::spawn(async move {
        while let Some(buf) = read_len_prefixed(&mut recv, MAX_PUSH_CTRL_BYTES).await {
            if let Ok(op) = serde_json::from_slice::<PushControlOp>(&buf)
                && ctrl_tx.send(op).await.is_err()
            {
                break;
            }
        }
    });

    let skip_init_catalog = auth
        .known_catalog_epoch
        .is_some_and(|e| e > 0 && e == catalog_epoch_now);
    let (init_cat_tx, mut init_cat_rx) = tokio::sync::oneshot::channel();
    let mut init_cat_pending = !skip_init_catalog;
    if init_cat_pending {
        let mgr_cat = manager.clone();
        tokio::spawn(async move {
            let _ = init_cat_tx.send(mgr_cat.catalog(None).await);
        });
    }

    let mut subscribed_groups = std::collections::HashSet::<String>::new();

    let mut slots: Vec<SessionSlot> = Vec::with_capacity(MAX_PUSH_SESSION_SLOTS);
    let mut next_slot_cursor = 0usize;
    if let Some(sid) = auth.session_id.filter(|s| !s.trim().is_empty())
        && let Some((ack_rev, ack_epoch)) =
            push_or_activate_slot(&mut slots, &manager, sid.clone(), auth.known_rev).await
        && write_push_json(
            &mut send,
            &PushOutFrame::SessionAck {
                session_id: sid.trim(),
                event_revision: ack_rev,
                subscription_epoch: ack_epoch,
            },
        )
        .await
        .is_err()
    {
        ctrl_reader.abort();
        let _ = send.finish();
        return;
    }

    let mut hint_tick = tokio::time::interval(Duration::from_secs(30));
    hint_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    hint_tick.tick().await;

    'push_loop: loop {
        // 轮转扫描：起点为上次写入槽位的下一槽，热槽位连续写帧时其余槽位仍能被服务到；整圈至多扫 len 个。
        let mut i = slot_scan_start(next_slot_cursor, slots.len());
        let mut scanned = 0usize;
        while scanned < slots.len() {
            let should_emit = slots[i].needs_emit || slots[i].rx.has_changed().unwrap_or(false);
            if !should_emit {
                scanned += 1;
                i = slot_after(slots.len(), i);
                continue;
            }
            slots[i].needs_emit = false;
            let raw_current = slots[i].rx.borrow_and_update().clone();
            if raw_current.closed {
                slots.remove(i);
                scanned += 1;
                if i >= slots.len() {
                    i = 0;
                }
                continue;
            }
            // 先按槽位窗口切片得到发送窗口，再把窗口视图记入环（record 对窗口视图仅裁超额条目，
            // 环恒 ≤60 条；查找未命中→prev=None、起点不一致→diff_view Snapshot 两条回退保持不变）。
            let current =
                Arc::new(crate::ipc::slice_byte_window_view(&raw_current, &mut slots[i].window_start));
            record_idle_checkpoint(&current);
            let next_seq = slots[i].seq.saturating_add(1);
            let mut patch_written = false;
            if let Some(mut patch) = diff_view(slots[i].prev_view.as_deref(), &current, next_seq) {
                patch_written = true;
                slots[i].seq = next_seq;
                // 代次与基线由发送槽位回填：快照基线=自身序号，增量基线=上一个已发序号。
                match &mut patch {
                    ViewPatch::Snapshot {
                        subscription_epoch,
                        base_seq,
                        seq: snap_seq,
                        ..
                    } => {
                        *subscription_epoch = slots[i].epoch;
                        *base_seq = *snap_seq;
                    }
                    ViewPatch::Delta { delta } => {
                        delta.subscription_epoch = slots[i].epoch;
                        delta.base_seq = next_seq.saturating_sub(1);
                    }
                }
                let frame_res = match &patch {
                    ViewPatch::Snapshot {
                        session_id,
                        view,
                        seq,
                        subscription_epoch,
                        base_seq,
                    } => {
                        write_push_json(
                            &mut send,
                            &PushOutFrame::Session {
                                session_id,
                                view: &view.session,
                                error: view.error.as_deref(),
                                notice: view.notice.as_deref(),
                                event_revision: view.event_revision,
                                seq: *seq,
                                subscription_epoch: *subscription_epoch,
                                base_seq: *base_seq,
                            },
                        )
                        .await
                    }
                    ViewPatch::Delta { delta } => {
                        write_push_json(
                            &mut send,
                            &PushOutFrame::Delta {
                                session_id: &delta.session_id,
                                delta,
                            },
                        )
                        .await
                    }
                };
                match frame_res {
                    Ok(()) => {
                        slots[i].prev_view = Some(current);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        // 写前封口超限：不裸发全量、不标记 prev 已送达；置 prev=None 并强制 needs_emit，
                        // 下一轮以窗口快照重发（prev=None 时 diff_view 必发 Snapshot 窗口视图）。
                        slots[i].prev_view = None;
                        slots[i].needs_emit = true;
                    }
                    Err(_) => {
                        slots[i].prev_view = Some(current);
                        break 'push_loop;
                    }
                }
            }
            // 每轮至多写一帧后回 select：控制帧（Ping→Pong/订阅变更）借 biased 优先于下一帧大帧（实测B方案）。
            if patch_written {
                next_slot_cursor = slot_after(slots.len(), i);
                break;
            }
            scanned += 1;
            i = slot_after(slots.len(), i);
        }

        tokio::select! {
            biased;
            res = &mut init_cat_rx, if init_cat_pending => {
                init_cat_pending = false;
                if let Ok(Ok(catalog)) = res
                    && write_push_json(&mut send, &PushOutFrame::Catalog { catalog: &catalog })
                        .await
                        .is_err()
                {
                    break;
                }
            }
            _ = hint_tick.tick() => {
                if !endpoint_is_loopback_only(&endpoint) {
                    let fresh_ips = cached_direct_ips_async().await;
                    if fresh_ips != last_ips {
                        crate::daemon_log::write(
                            "INFO",
                            &format!(
                                "iroh mobile direct ips updated total={} v6={} v4={}",
                                fresh_ips.len(),
                                fresh_ips.iter().filter(|i| i.is_ipv6()).count(),
                                fresh_ips.iter().filter(|i| i.is_ipv4()).count()
                            ),
                        );
                        last_ips = fresh_ips;
                        endpoint.network_change().await;
                    }
                    let next_hint = build_qr_hint_from_endpoint(&endpoint, &last_ips, &stun_addrs);
                    if next_hint.relay != last_hint.relay || next_hint.addrs != last_hint.addrs {
                        last_hint = next_hint;
                        if write_push_json(
                            &mut send,
                            &PushOutFrame::Hello {
                                device_id: &device.device_id,
                                device_name: &device.name,
                                peer_endpoint_id: &last_hint.id,
                                relay_url: last_hint.relay.as_deref(),
                                direct_addrs: &last_hint.addrs,
                                catalog_epoch: manager.catalog_epoch.load(std::sync::atomic::Ordering::Acquire),
                                models_epoch: manager.models_epoch.load(std::sync::atomic::Ordering::Acquire),
                                personal_latest_seq: manager.personal().latest_seq(),
                            },
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            ctrl = ctrl_rx.recv() => {
                match ctrl {
                    Some(PushControlOp::SubscribeSession { session_id, known_rev }) => {
                        let clean_id = session_id.trim().to_owned();
                        if let Some((ack_rev, ack_epoch)) =
                            push_or_activate_slot(&mut slots, &manager, clean_id.clone(), known_rev)
                                .await
                            && write_push_json(
                                &mut send,
                                &PushOutFrame::SessionAck {
                                    session_id: &clean_id,
                                    event_revision: ack_rev,
                                    subscription_epoch: ack_epoch,
                                },
                            )
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(PushControlOp::UnsubscribeSession { session_id: Some(sid) }) => {
                        slots.retain(|s| s.session_id != sid);
                    }
                    Some(PushControlOp::UnsubscribeSession { session_id: None }) => {
                        slots.clear();
                    }
                    Some(PushControlOp::SubscribeGroup { group_id }) => {
                        subscribed_groups.insert(group_id.clone());
                        if let Ok(view) = manager.groups().get_group_view(&group_id) {
                            let ev = crate::group_orchestrator::GroupPushEvent::GroupSnapshot {
                                group_id,
                                view,
                            };
                            if write_push_json(&mut send, &PushOutFrame::GroupEvent { event: &ev }).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(PushControlOp::UnsubscribeGroup { group_id }) => {
                        subscribed_groups.remove(&group_id);
                    }
                    Some(PushControlOp::DirectCandidates { addrs, symmetric }) => {
                        // 无论当前是否走自定义中继，只要手机上报最新公网 IPv6/STUN IPv4 候选即协助反向打洞预热路径。
                        let _ = on_relay;
                        if !addrs.is_empty() {
                            let ep = endpoint.clone();
                            let peer = peer_id.clone();
                            tokio::spawn(async move {
                                punch_peer_direct(ep, peer, addrs, symmetric).await;
                            });
                        }
                    }
                    Some(PushControlOp::Ping { ts }) => {
                        if write_push_json(&mut send, &PushOutFrame::Pong { ts }).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            changed = wait_slots_changed(&mut slots) => {
                if let Some((idx, ok)) = changed && idx < slots.len() {
                    if ok {
                        slots[idx].needs_emit = true;
                    } else {
                        slots.remove(idx);
                    }
                }
            }
            cat = catalog_rx.recv() => {
                match cat {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        while catalog_rx.try_recv().is_ok() {}
                        if let Ok(catalog) = manager.catalog(None).await
                            && write_push_json(&mut send, &PushOutFrame::Catalog { catalog: &catalog }).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            mdl = model_rx.recv() => {
                match mdl {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        while model_rx.try_recv().is_ok() {}
                        let (default_model, model_catalog, configured_providers) =
                            manager.default_model_overview();
                        if write_push_json(
                            &mut send,
                            &PushOutFrame::Models {
                                default_model: &default_model,
                                model_catalog: &model_catalog,
                                configured_providers: &configured_providers,
                            },
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            bot = bot_rx.recv() => {
                match bot {
                    Ok(event) => {
                        if write_push_json(&mut send, &PushOutFrame::BotEvent { event: &event }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        while bot_rx.try_recv().is_ok() {}
                        let ev = json!({ "kind": "bots_refresh" });
                        if write_push_json(&mut send, &PushOutFrame::BotEvent { event: &ev }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
            grp = group_rx.recv() => {
                match grp {
                    Ok(ev) => {
                        let allow = match &ev {
                            crate::group_orchestrator::GroupPushEvent::GroupsListChanged { .. }
                            | crate::group_orchestrator::GroupPushEvent::GroupCreated { .. } => true,
                            crate::group_orchestrator::GroupPushEvent::GroupSnapshot { group_id, .. }
                            | crate::group_orchestrator::GroupPushEvent::MemberStream { group_id, .. } => {
                                subscribed_groups.contains(group_id)
                            }
                        };
                        if allow && write_push_json(&mut send, &PushOutFrame::GroupEvent { event: &ev }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if let Ok(groups) = manager.groups().list_group_summaries() {
                            let ev = crate::group_orchestrator::GroupPushEvent::GroupsListChanged { groups };
                            if write_push_json(&mut send, &PushOutFrame::GroupEvent { event: &ev }).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
            sch = sched_rx.recv() => {
                match sch {
                    Ok(ev) => {
                        if write_push_json(&mut send, &PushOutFrame::ScheduleEvent { event: &ev }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if let Some(sched) = manager.schedules_if_started() {
                            let jobs = sched.list_jobs().await;
                            let enabled = jobs.iter().filter(|j| j.enabled).count();
                            let ev = crate::scheduler::SchedulePushEvent::SchedulesChanged {
                                total: jobs.len(),
                                enabled,
                            };
                            if write_push_json(&mut send, &PushOutFrame::ScheduleEvent { event: &ev }).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
            per = personal_rx.recv() => {
                match per {
                    Ok(ev) => {
                        if write_push_json(&mut send, &PushOutFrame::PersonalEvent { event: &ev }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let latest_seq = manager.personal().pull_ops(0, 1).latest_seq;
                        let ev = crate::personal_space::PersonalPushEvent::SyncOpsAvailable { latest_seq };
                        if write_push_json(&mut send, &PushOutFrame::PersonalEvent { event: &ev }).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
        }
    }

    drop(slots);
    ctrl_reader.abort();
    let _ = send.finish();
}

#[cfg(test)]
mod view_ring_tests {
    use super::*;
    use ziagent_harness::live::DisplayItem;

    /// 构造空闲稳定全量视图：条目 `item-{i}-` 前缀互异、`item_revs` 按下标稳定，
    /// `items_offset=0` 且 `total_items==items.len()`（与 worker 投影一致）。
    fn idle_view(session_id: &str, rev: u64, n: usize, text_pad: usize) -> Arc<crate::worker::View> {
        let items: Vec<DisplayItem> = (0..n)
            .map(|i| DisplayItem::Assistant {
                text: format!("item-{i}-{}", "x".repeat(text_pad)),
                text_artifact: None,
                phase: None,
                is_milestone: false,
                attachments: Vec::new(),
            })
            .collect();
        let revs: Vec<u64> = (0..n).map(|i| i as u64 + 1).collect();
        let mut view = crate::worker::View::default();
        view.ready = true;
        view.event_revision = rev;
        view.session.session_id = session_id.to_owned();
        view.session.items = Arc::new(items);
        view.session.item_revs = Some(Arc::new(revs));
        view.session.total_items = n;
        view.session.items_offset = 0;
        Arc::new(view)
    }

    fn item_text(item: &DisplayItem) -> &str {
        match item {
            DisplayItem::Assistant { text, .. } => text,
            _ => "",
        }
    }

    fn approx_bytes(view: &crate::worker::View) -> usize {
        view.session.items.iter().map(|item| item_text(item).len()).sum()
    }

    #[test]
    fn ring_checkpoint_caps_items_and_bytes() {
        // 条数上限：200 条全量 -> 环内尾 60 条，绝对起点正确。
        record_idle_checkpoint(&idle_view("test-p2-ring-count", 7001, 200, 8));
        let stored = lookup_idle_checkpoint("test-p2-ring-count", 7001).expect("checkpoint stored");
        assert_eq!(stored.session.items.len(), 60);
        assert_eq!(stored.session.items_offset, 140);
        assert_eq!(stored.session.total_items, 200);
        assert!(item_text(&stored.session.items[0]).starts_with("item-140-"));
        assert!(item_text(stored.session.items.last().unwrap()).starts_with("item-199-"));
        assert!(approx_bytes(&stored) <= 256 * 1024);

        // 字节上限：60 条 x ~8KiB -> 按最旧优先丢弃至 <=256KiB，保留最新条目。
        record_idle_checkpoint(&idle_view("test-p2-ring-bytes", 7002, 60, 8192));
        let stored = lookup_idle_checkpoint("test-p2-ring-bytes", 7002).expect("checkpoint stored");
        assert!(stored.session.items.len() < 60);
        assert!(approx_bytes(&stored) <= 256 * 1024);
        assert_eq!(stored.session.items_offset, 60 - stored.session.items.len());
        assert!(item_text(stored.session.items.last().unwrap()).starts_with("item-59-"));

        // 已窗口化输入（sticky 发送窗口可达 120 条）：仅裁最旧至 60 条，绝对起点同步推进。
        let full = idle_view("test-p2-ring-win", 7003, 200, 8);
        let mut win = (*full).clone();
        win.session.items = Arc::new(full.session.items[40..160].to_vec());
        win.session.item_revs = full
            .session
            .item_revs
            .as_ref()
            .map(|revs| Arc::new(revs[40..160].to_vec()));
        win.session.items_offset = 40;
        record_idle_checkpoint(&Arc::new(win));
        let stored = lookup_idle_checkpoint("test-p2-ring-win", 7003).expect("checkpoint stored");
        assert_eq!(stored.session.items.len(), 60);
        assert_eq!(stored.session.items_offset, 100);
        assert_eq!(stored.session.total_items, 200);
        assert!(item_text(&stored.session.items[0]).starts_with("item-100-"));
    }

    #[test]
    fn ring_window_inner_checkpoint_hits_delta() {
        // 窗口内（同 items_offset）：环内检查点为差分基底，仅续传新增条目。
        let sid = "test-p2-ring-delta";
        record_idle_checkpoint(&idle_view(sid, 7101, 50, 8));
        let stored = lookup_idle_checkpoint(sid, 7101).expect("checkpoint stored");
        assert_eq!(stored.session.items_offset, 0);
        assert_eq!(stored.session.items.len(), 50);
        let next = idle_view(sid, 7102, 55, 8);
        let mut window_start = None;
        let current = crate::ipc::slice_byte_window_view(&next, &mut window_start);
        match diff_view(Some(&stored), &current, 1).expect("delta expected") {
            ViewPatch::Delta { delta } => {
                assert_eq!(delta.appended_items.len(), 5);
                assert!(item_text(&delta.appended_items[0]).starts_with("item-50-"));
            }
            other => panic!("expected Delta, got {other:?}"),
        }

        // PUSH 发送同款路径：先按槽位 sticky 窗口切片、再记入环，后续发送窗口同起点时仍命中差分。
        let sid = "test-p2-ring-sticky";
        let mut slot_window_start: Option<usize> = None;
        let first = idle_view(sid, 7201, 100, 8);
        let first_win = Arc::new(crate::ipc::slice_byte_window_view(&first, &mut slot_window_start));
        record_idle_checkpoint(&first_win);
        let stored = lookup_idle_checkpoint(sid, 7201).expect("checkpoint stored");
        assert_eq!(stored.session.items_offset, 40);
        assert_eq!(stored.session.items.len(), 60);
        let next = idle_view(sid, 7202, 110, 8);
        let current = crate::ipc::slice_byte_window_view(&next, &mut slot_window_start);
        assert_eq!(current.session.items_offset, 40);
        match diff_view(Some(&stored), &current, 1).expect("delta expected") {
            ViewPatch::Delta { delta } => {
                assert_eq!(delta.appended_items.len(), 10);
                assert!(item_text(&delta.appended_items[0]).starts_with("item-100-"));
            }
            other => panic!("expected Delta, got {other:?}"),
        }
    }

    #[test]
    fn ring_window_outer_checkpoint_falls_back_to_snapshot() {
        // 窗口外：检查点起点与当前窗口起点不一致 -> diff_view 回退 Snapshot（当前窗口快照），不误发差分。
        let sid = "test-p2-ring-outer";
        record_idle_checkpoint(&idle_view(sid, 7301, 50, 8));
        let stored = lookup_idle_checkpoint(sid, 7301).expect("checkpoint stored");
        assert_eq!(stored.session.items_offset, 0);
        let next = idle_view(sid, 7302, 200, 8);
        let mut window_start = None;
        let current = crate::ipc::slice_byte_window_view(&next, &mut window_start);
        assert_eq!(current.session.items_offset, 140);
        match diff_view(Some(&stored), &current, 1).expect("snapshot expected") {
            ViewPatch::Snapshot { view, .. } => {
                assert_eq!(view.session.items_offset, 140);
                assert_eq!(view.session.items.len(), 60);
                assert!(item_text(view.session.items.last().unwrap()).starts_with("item-199-"));
            }
            other => panic!("expected Snapshot, got {other:?}"),
        }

        // 查找未命中回退（既有路径）：prev=None 必发 Snapshot。
        assert!(lookup_idle_checkpoint(sid, 999_999).is_none());
        assert!(matches!(
            diff_view(None, &current, 2),
            Some(ViewPatch::Snapshot { .. })
        ));
    }
}

