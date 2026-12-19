//! 闲置零内存的按需设备配对与可吊销令牌管理。
//! 默认无活跃配对码（`Option::None`），仅在用户显式开启配对时临时创建并在消费/超时/取消后立即释放。
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PAIRING_TTL_SECS: u64 = 300;
const DEVICE_TOKEN_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_FAILED_ATTEMPTS_PER_MIN: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IrohQrHint {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingTicket {
    pub code: String,
    pub expires_at_ms: u64,
    pub expires_in_secs: u64,
    pub urls: Vec<String>,
    pub qr_payload: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iroh: Option<IrohQrHint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub name: String,
    pub token_hash: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    /// 手机端持久化 `iroh::EndpointId`（配对兑换或首次推送鉴权时自动绑定，供零中继跨网反向打洞寻址）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_endpoint_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedDevicePublic {
    pub device_id: String,
    pub name: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RedeemedSession {
    pub device_id: String,
    pub name: String,
    pub token: String,
    pub expires_at_ms: u64,
}

struct ActivePairingCode {
    code: String,
    expires_at: Instant,
    expires_at_ms: u64,
    urls: Vec<String>,
    qr_payload: String,
    host_name: String,
    iroh: Option<IrohQrHint>,
}

pub struct PairingGate {
    active: Mutex<Option<ActivePairingCode>>,
    devices: RwLock<Option<HashMap<String, PairedDevice>>>,
    failed: Mutex<VecDeque<Instant>>,
    allowed_hosts: RwLock<HashSet<String>>,
    store_path: PathBuf,
    on_change: Option<tokio::sync::broadcast::Sender<crate::gateway::GatewayDelta>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"ziagent-device-token-v1:");
    h.update(token.as_bytes());
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && std::hint::black_box(a.iter().zip(b).fold(0u8, |v, (x, y)| v | (x ^ y))) == 0
}

fn random_base64url(bytes_len: usize) -> String {
    let mut raw = Vec::with_capacity(bytes_len);
    while raw.len() < bytes_len {
        raw.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    raw.truncate(bytes_len);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

fn is_usable_lan_v4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    // 排除回环(127.0.0.0/8)、未指定(0.0.0.0)、链路本地 APIPA(169.254.0.0/16)、Clash/代理 Fake-IP(198.18.0.0/15)、组播/保留段
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !(o[0] == 169 && o[1] == 254)
        && !(o[0] == 198 && (o[1] == 18 || o[1] == 19))
        && o[0] < 224
}

fn is_virtual_or_vpn_adapter(lower: &str) -> bool {
    const VIRTUAL_KEYWORDS: &[&str] = &[
        "wsl",
        "hyper-v",
        "vethernet",
        "docker",
        "vmware",
        "virtualbox",
        "vbox",
        "mihomo",
        "clash",
        "sing-box",
        "singbox",
        "nekoray",
        "nekobox",
        "v2ray",
        "xray",
        "flclash",
        "verge",
        "wintun",
        "utun",
        "tun0",
        "tun1",
        "tun2",
        "tunnel",
        "tap-windows",
        "wireguard",
        "openvpn",
        "anyconnect",
        "radmin",
        "hamachi",
        "mullvad",
        "nordvpn",
        "surfshark",
        "protonvpn",
        "shadowsocks",
        "outline",
        "vpn",
        "proxy",
        "loopback",
    ];
    VIRTUAL_KEYWORDS.iter().any(|k| lower.contains(k))
}

fn lan_ip_priority(ip: std::net::Ipv4Addr, adapter_hint: &str) -> i32 {
    let lower = adapter_hint.to_ascii_lowercase();
    let virtual_adapter = is_virtual_or_vpn_adapter(&lower);
    let tailscale_like = lower.contains("tailscale") || lower.contains("zerotier");
    let o = ip.octets();
    let mut score = if o[0] == 192 && o[1] == 168 {
        100
    } else if o[0] == 10 {
        90
    } else if o[0] == 172 && (16..=31).contains(&o[1]) {
        75
    } else if o[0] == 100 && (64..=127).contains(&o[1]) {
        // Tailscale / CGNAT 组网段，跨网直连次优备选
        55
    } else {
        40
    };
    if !virtual_adapter
        && !tailscale_like
        && (lower.contains("wi-fi")
            || lower.contains("wlan")
            || lower.contains("wireless")
            || lower.contains("无线")
            || lower.contains("ethernet")
            || lower.contains("以太网"))
    {
        score += 25;
    }
    if tailscale_like {
        score -= 10;
    }
    if virtual_adapter {
        score -= 120;
    }
    score
}

#[cfg(windows)]
fn run_ipconfig_stdout() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("ipconfig").creation_flags(CREATE_NO_WINDOW).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 智能探测本机所有可达局域网 IPv4（先解析物理网卡再补默认路由，自动过滤 WSL/Docker/TUN/VPN 虚拟地址）。
pub fn detect_lan_ipv4s() -> Vec<IpAddr> {
    let mut scored: Vec<(i32, std::net::Ipv4Addr)> = Vec::new();
    #[allow(unused_mut)]
    let mut virtual_ips: HashSet<std::net::Ipv4Addr> = HashSet::new();
    #[cfg_attr(not(windows), allow(unused_mut, unused_variables))]
    let mut push_unique = |ip: std::net::Ipv4Addr, score: i32| {
        if !is_usable_lan_v4(ip) {
            return;
        }
        if let Some(existing) = scored.iter_mut().find(|(_, x)| *x == ip) {
            existing.0 = existing.0.max(score);
        } else {
            scored.push((score, ip));
        }
    };
    #[cfg(windows)]
    if let Some(text) = run_ipconfig_stdout() {
        let mut adapter = String::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if !line.starts_with(' ') && !line.starts_with('\t') && trimmed.ends_with(':') {
                adapter = trimmed.trim_end_matches(':').to_owned();
                continue;
            }
            if (trimmed.contains("IPv4") || trimmed.contains("IP Address"))
                && let Some((_, rhs)) = trimmed.rsplit_once(':')
                && let Ok(v4) = rhs.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("").parse::<std::net::Ipv4Addr>()
            {
                let lower = adapter.to_ascii_lowercase();
                if is_virtual_or_vpn_adapter(&lower) {
                    virtual_ips.insert(v4);
                    continue;
                }
                let p = lan_ip_priority(v4, &adapter);
                if p > 0 { push_unique(v4, p); }
            }
        }
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("192.0.2.1:80").is_ok()
        && let Ok(IpAddr::V4(v4)) = sock.local_addr().map(|a| a.ip())
        && !virtual_ips.contains(&v4)
    {
        if let Some(existing) = scored.iter_mut().find(|(_, x)| *x == v4) {
            existing.0 += 10;
        } else if is_usable_lan_v4(v4) {
            scored.push((lan_ip_priority(v4, "") + 15, v4));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.octets().cmp(&b.1.octets())));
    scored.into_iter().map(|(_, ip)| IpAddr::V4(ip)).collect()
}

/// 零网络发包探测本机首选局域网 IPv4（供移动端扫码直连，过滤回环与虚拟网卡地址）。
pub fn detect_lan_ipv4() -> Option<IpAddr> {
    detect_lan_ipv4s().into_iter().next()
}

/// 探测本机可用公网 IPv6 地址（跨网 IPv6-to-IPv6 直连的关键；排除虚拟/VPN/Teredo 隧道）。
/// 统一由 iroh-wire 的物理网卡枚举实现，与手机端共用同一口径；地址随隐私扩展轮换，调用方需周期刷新。
pub fn detect_global_ipv6s() -> Vec<IpAddr> {
    ziagent_iroh_wire::physical_ipv6_candidates()
        .into_iter()
        .map(IpAddr::V6)
        .collect()
}

pub fn local_host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "ZiAgent-PC".into())
        .trim()
        .chars()
        .take(32)
        .collect()
}

impl PairingGate {
    /// 构造默认休眠态 `PairingGate`：不读取磁盘、不分配设备表或配对码。
    pub fn new_dormant(store_path: Option<PathBuf>) -> Self {
        let store_path = store_path.unwrap_or_else(|| {
            ziagent_core::paths::resolve_local_dir(None)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("paired_devices.json")
        });
        Self {
            active: Mutex::new(None),
            devices: RwLock::new(None),
            failed: Mutex::new(VecDeque::new()),
            allowed_hosts: RwLock::new(HashSet::new()),
            store_path,
            on_change: None,
        }
    }

    pub fn with_change_notifier(mut self, tx: tokio::sync::broadcast::Sender<crate::gateway::GatewayDelta>) -> Self {
        self.on_change = Some(tx);
        self
    }

    fn notify_change(&self) {
        if let Some(ref tx) = self.on_change {
            let _ = tx.send(crate::gateway::GatewayDelta {
                platform: "mobile".to_owned(),
                state: crate::gateway::ConnectionState::Pairing,
            });
        }
    }

    pub fn allow_host(&self, host: impl Into<String>) {
        let h = host.into().trim().to_ascii_lowercase();
        if !h.is_empty()
            && let Ok(mut guard) = self.allowed_hosts.write()
        {
            guard.insert(h);
        }
    }

    pub fn remove_allowed_host(&self, host: &str) {
        let h = host.trim().to_ascii_lowercase();
        if let Ok(mut guard) = self.allowed_hosts.write() {
            guard.remove(&h);
        }
    }

    pub fn is_host_allowed(&self, host: &str, listen_addr: SocketAddr) -> bool {
        let host_lc = host.trim().to_ascii_lowercase();
        let loopback_ip = listen_addr.to_string().to_ascii_lowercase();
        let localhost = format!("localhost:{}", listen_addr.port());
        let ip127 = format!("127.0.0.1:{}", listen_addr.port());
        if host_lc == loopback_ip || host_lc == localhost || host_lc == ip127 {
            return true;
        }
        self.allowed_hosts
            .read()
            .ok()
            .is_some_and(|set| set.contains(&host_lc))
    }

    pub fn is_pairing_active(&self) -> bool {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref cur) = *guard
            && Instant::now() >= cur.expires_at
        {
            *guard = None;
        }
        guard.is_some()
    }

    pub fn current_ticket(&self) -> Option<PairingTicket> {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(ref cur) = *guard {
            if now >= cur.expires_at {
                *guard = None;
                return None;
            }
            return Some(PairingTicket {
                code: cur.code.clone(),
                expires_at_ms: cur.expires_at_ms,
                expires_in_secs: cur.expires_at.saturating_duration_since(now).as_secs(),
                urls: cur.urls.clone(),
                qr_payload: cur.qr_payload.clone(),
                host_name: cur.host_name.clone(),
                iroh: cur.iroh.clone(),
            });
        }
        None
    }

    /// 签发一次性配对码（自动过滤不可被手机访问的回环 URL 作为二维码候选）。
    pub fn issue(&self, urls: Vec<String>, ttl_secs: u64) -> PairingTicket {
        self.issue_with_iroh(urls, None, ttl_secs)
    }

    /// 签发一次性配对码：带 `iroh` 时生成 v2 单栈 E2EE QUIC 统一二维码，不含时保持 v1 兼容格式。
    pub fn issue_with_iroh(
        &self,
        urls: Vec<String>,
        iroh: Option<IrohQrHint>,
        ttl_secs: u64,
    ) -> PairingTicket {
        let ttl_secs = ttl_secs.clamp(30, 900);
        let code = random_base64url(16);
        let expires_at = Instant::now() + Duration::from_secs(ttl_secs);
        let expires_at_ms = now_ms().saturating_add(ttl_secs * 1000);
        let reachable: Vec<String> = urls
            .iter()
            .filter(|u| !is_loopback_url(u))
            .cloned()
            .collect();
        let qr_urls: Vec<String> = if reachable.is_empty() {
            urls.iter().take(2).cloned().collect()
        } else {
            // 仅将最优先的前 3 个可达局域网/中继地址放入二维码，减小 QR 版本号提升扫码速度与识别率。
            reachable.into_iter().take(3).collect()
        };
        let host_name = local_host_name();
        let qr_payload = if let Some(ref hint) = iroh {
            serde_json::json!({
                "v": 2,
                "code": code,
                "host": host_name,
                "iroh": hint,
            })
            .to_string()
        } else {
            serde_json::json!({
                "v": 1,
                "code": code,
                "urls": qr_urls,
                "host": host_name,
            })
            .to_string()
        };
        let ticket = PairingTicket {
            code: code.clone(),
            expires_at_ms,
            expires_in_secs: ttl_secs,
            urls: urls.clone(),
            qr_payload: qr_payload.clone(),
            host_name: host_name.clone(),
            iroh: iroh.clone(),
        };
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(ActivePairingCode {
            code,
            expires_at,
            expires_at_ms,
            urls,
            qr_payload,
            host_name,
            iroh,
        });
        drop(guard);
        self.notify_change();
        ticket
    }

    /// 取消当前配对并释放配对缓存。
    pub fn cancel(&self) {
        let had = {
            let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
            guard.take().is_some()
        };
        if had {
            self.notify_change();
        }
    }

    fn ensure_devices_loaded(&self) {
        if self.devices.read().ok().is_some_and(|g| g.is_some()) {
            return;
        }
        let loaded = match std::fs::read(&self.store_path) {
            Ok(bytes) => serde_json::from_slice::<Vec<PairedDevice>>(&bytes)
                .unwrap_or_default()
                .into_iter()
                .map(|d| (d.device_id.clone(), d))
                .collect(),
            Err(_) => HashMap::new(),
        };
        if let Ok(mut guard) = self.devices.write()
            && guard.is_none()
        {
            *guard = Some(loaded);
        }
    }

    fn save_devices(&self, map: &HashMap<String, PairedDevice>) {
        let list: Vec<&PairedDevice> = map.values().collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let _ = crate::http::write_private_file_atomic(&self.store_path, &bytes);
        }
    }

    /// 原子消费一次性配对码并签发 30 天有效可吊销设备令牌（含防爆破限流）。
    pub fn consume(&self, code: &str, device_name: Option<&str>) -> Result<RedeemedSession, &'static str> {
        self.consume_with_endpoint(code, device_name, None)
    }

    /// 原子消费一次性配对码并记录手机端稳定 `EndpointId`（供零中继 Pkarr 反向打洞会合）。
    pub fn consume_with_endpoint(
        &self,
        code: &str,
        device_name: Option<&str>,
        peer_endpoint_id: Option<&str>,
    ) -> Result<RedeemedSession, &'static str> {
        let now = Instant::now();
        {
            let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            while failed
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_secs(60))
            {
                failed.pop_front();
            }
            if failed.len() >= MAX_FAILED_ATTEMPTS_PER_MIN {
                return Err("配对尝试过于频繁，请一分钟后再试");
            }
        }

        let matched = {
            let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(cur) if now < cur.expires_at && constant_time_eq(cur.code.as_bytes(), code.as_bytes()) => {
                    *guard = None;
                    true
                }
                Some(cur) if now >= cur.expires_at => {
                    *guard = None;
                    false
                }
                _ => false,
            }
        };

        if !matched {
            let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            failed.push_back(now);
            return Err("配对码无效或已过期");
        }

        self.ensure_devices_loaded();
        let created = now_ms();
        let expires_at_ms = created.saturating_add(DEVICE_TOKEN_TTL_MS);
        let device_id = format!("dev_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let name = device_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Mobile")
            .chars()
            .take(48)
            .collect::<String>();
        let token = format!("zidev_{}", random_base64url(32));
        let clean_ep = peer_endpoint_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let record = PairedDevice {
            device_id: device_id.clone(),
            name: name.clone(),
            token_hash: hash_token(&token),
            created_at_ms: created,
            expires_at_ms,
            peer_endpoint_id: clean_ep,
        };
        if let Ok(mut guard) = self.devices.write() {
            let map = guard.get_or_insert_with(HashMap::new);
            map.insert(device_id.clone(), record);
            self.save_devices(map);
        }
        self.notify_change();
        Ok(RedeemedSession {
            device_id,
            name,
            token,
            expires_at_ms,
        })
    }

    pub fn verify_device_token(&self, token: &str) -> Option<PairedDevicePublic> {
        if !token.starts_with("zidev_") {
            return None;
        }
        self.ensure_devices_loaded();
        let hashed = hash_token(token);
        let now = now_ms();
        let guard = self.devices.read().ok()?;
        let map = guard.as_ref()?;
        map.values().find_map(|d| {
            if d.expires_at_ms > now && constant_time_eq(d.token_hash.as_bytes(), hashed.as_bytes())
            {
                Some(PairedDevicePublic {
                    device_id: d.device_id.clone(),
                    name: d.name.clone(),
                    created_at_ms: d.created_at_ms,
                    expires_at_ms: d.expires_at_ms,
                })
            } else {
                None
            }
        })
    }

    pub fn list_devices(&self) -> Vec<PairedDevicePublic> {
        if !self.store_path.is_file() && self.devices.read().ok().is_some_and(|g| g.is_none()) {
            return Vec::new();
        }
        self.ensure_devices_loaded();
        let now = now_ms();
        let Ok(guard) = self.devices.read() else {
            return Vec::new();
        };
        let Some(map) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out: Vec<PairedDevicePublic> = map
            .values()
            .filter(|d| d.expires_at_ms > now)
            .map(|d| PairedDevicePublic {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                created_at_ms: d.created_at_ms,
                expires_at_ms: d.expires_at_ms,
            })
            .collect();
        out.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        out
    }

    pub fn revoke_device(&self, device_id: &str) -> bool {
        self.ensure_devices_loaded();
        let Ok(mut guard) = self.devices.write() else {
            return false;
        };
        let Some(map) = guard.as_mut() else {
            return false;
        };
        let removed = map.remove(device_id).is_some();
        if removed {
            self.save_devices(map);
        }
        drop(guard);
        if removed {
            self.notify_change();
        }
        removed
    }

    pub fn has_paired_devices(&self) -> bool {
        !self.list_devices().is_empty()
    }

    /// 在已鉴权的推送连接上自动回填/刷新手机端 `EndpointId`（老版本已配对设备免重扫即可获得跨网反向打洞能力）。
    /// 已配对设备的会合目标：(令牌哈希, 已绑定手机节点编号)，供加密会合轮询使用。
    pub fn paired_rendezvous_targets(&self) -> Vec<(String, Option<String>)> {
        self.ensure_devices_loaded();
        let now = now_ms();
        let Ok(guard) = self.devices.read() else {
            return Vec::new();
        };
        let Some(map) = guard.as_ref() else {
            return Vec::new();
        };
        map.values()
            .filter(|d| d.expires_at_ms > now)
            .map(|d| (d.token_hash.clone(), d.peer_endpoint_id.clone()))
            .collect()
    }

    pub fn bind_device_endpoint(&self, device_id: &str, peer_endpoint_id: &str) {
        let ep = peer_endpoint_id.trim();
        if device_id.is_empty() || ep.is_empty() {
            return;
        }
        self.ensure_devices_loaded();
        let Ok(mut guard) = self.devices.write() else {
            return;
        };
        let Some(map) = guard.as_mut() else {
            return;
        };
        if let Some(dev) = map.get_mut(device_id)
            && dev.peer_endpoint_id.as_deref() != Some(ep)
        {
            dev.peer_endpoint_id = Some(ep.to_owned());
            self.save_devices(map);
        }
    }

    /// 返回所有未过期已配对手机的 `EndpointId`（去重），供无中继会合反向打洞任务寻址。
    pub fn paired_endpoint_ids(&self) -> Vec<String> {
        if !self.store_path.is_file() && self.devices.read().ok().is_some_and(|g| g.is_none()) {
            return Vec::new();
        }
        self.ensure_devices_loaded();
        let now = now_ms();
        let Ok(guard) = self.devices.read() else {
            return Vec::new();
        };
        let Some(map) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for d in map.values() {
            if d.expires_at_ms > now
                && let Some(ep) = d.peer_endpoint_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && !out.iter().any(|x| x == ep)
            {
                out.push(ep.to_owned());
            }
        }
        out
    }
}

fn is_loopback_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        matches!(
            u.host_str(),
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
        )
    })
}
