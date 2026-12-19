//! 闲置零内存的多平台按需网关与移动端按需配对托管器。
//! 原则：
//! 1. 默认全部 `Dormant`：不建 HTTP 客户端、不建 WebSocket、不配对、不启任务（堆增量 0 B）；
//! 2. 仅在用户显式连接某平台或开启手机配对时分配对应资源；
//! 3. 断开、取消或配对超时无设备连接时立即 `abort + drop` 彻底释放内存。
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock, broadcast, watch};
use tokio::task::JoinHandle;

use crate::daemon::{OpenSessionParams, SessionManager};
use crate::iroh_remote::IrohRemoteServer;
use crate::pairing::{
    DEFAULT_PAIRING_TTL_SECS, PairedDevicePublic, PairingGate, PairingTicket,
};

mod channels;
mod codec;
mod im_send;
mod media_out;
mod qq_media;
#[path = "qr.rs"]
pub(crate) mod gateway_qr;

pub(crate) use codec::{chunk_markdown_safe, platform_has_credentials};
pub(crate) use im_send::ImSendBridgeImpl;
use codec::{load_all_saved_profiles, load_saved_platform_profile, persist_platform_field, save_platform_profile, validate_platform_config};
use crate::protocol::{
    ClientKind, ClientProfile, Command, CommandRequest, DisplayAttachment, DisplayItem,
    EntrypointKind, EntrypointProfile, ImageInput, InputMode,
};
use ziagent_harness::command_service::AttachmentInput;

const MIN_EDIT_DELTA_CHARS: usize = 24;
const PROGRESS_STATUS_INTERVAL_SECS: u64 = 8;
const PROGRESS_HEARTBEAT_SECS: u64 = 20;

/// 回合过程事件（供各渠道按自身呈现方式转发：阶段语句直发、状态聚合、附件收尾）。
pub(super) enum TurnProgress {
    /// 已完成的中间答复分段（阶段性语句），渠道应以独立消息直接发出。
    Text(String),
    /// 过程状态（结构化）：本轮已完成工具、当前活跃工具、已用时秒数。
    /// 渠道必须聚合节流（合并为一段统一呈现），禁止逐条拆发。
    Status { done: Vec<String>, active: Vec<String>, elapsed_secs: u64 },
    /// 本轮最终答复附带的全部附件（答复段附件 + 工具结果媒体 + 正文附件注记），
    /// 回合结束时发出一次供渠道发送；发送失败必须向用户回执。
    Attachments(Vec<DisplayAttachment>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformId {
    Qq,
    Wechat,
    Feishu,
    Telegram,
    Discord,
    Mobile,
}

impl PlatformId {
    pub const ALL: [Self; 6] = [
        Self::Qq,
        Self::Wechat,
        Self::Feishu,
        Self::Telegram,
        Self::Discord,
        Self::Mobile,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Qq => "qq",
            Self::Wechat => "wechat",
            Self::Feishu => "feishu",
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Mobile => "mobile",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "qq" => Some(Self::Qq),
            "wechat" | "wecom" => Some(Self::Wechat),
            "feishu" | "lark" => Some(Self::Feishu),
            "telegram" | "tg" => Some(Self::Telegram),
            "discord" => Some(Self::Discord),
            "mobile" => Some(Self::Mobile),
            _ => None,
        }
    }

    pub fn entrypoint_kind(self, mode: &str) -> EntrypointKind {
        match self {
            Self::Qq => EntrypointKind::GatewayQq,
            Self::Wechat if mode.contains("wecom") || mode.contains("企业微信") => {
                EntrypointKind::GatewayWecom
            }
            Self::Wechat => EntrypointKind::GatewayWechat,
            Self::Feishu => EntrypointKind::GatewayFeishu,
            Self::Telegram => EntrypointKind::GatewayTelegram,
            Self::Discord => EntrypointKind::GatewayDiscord,
            Self::Mobile => EntrypointKind::MobileChat,
        }
    }

    pub fn client_kind(self, mode: &str) -> ClientKind {
        match self.entrypoint_kind(mode) {
            EntrypointKind::GatewayQq => ClientKind::GatewayQq,
            EntrypointKind::GatewayWecom => ClientKind::GatewayWecom,
            EntrypointKind::GatewayWechat => ClientKind::GatewayWechat,
            EntrypointKind::GatewayFeishu => ClientKind::GatewayFeishu,
            EntrypointKind::GatewayTelegram => ClientKind::GatewayTelegram,
            EntrypointKind::GatewayDiscord => ClientKind::GatewayDiscord,
            _ => ClientKind::MobileChat,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Dormant,
    Connecting,
    Pairing,
    Connected,
    Error,
}

#[derive(Clone, Debug)]
pub struct GatewayDelta {
    pub platform: String,
    pub state: ConnectionState,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlatformConfig {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub fields: HashMap<String, String>,
    #[serde(default)]
    pub qr_login: bool,
    /// 用户启用意愿：None = 旧档案（按已保存凭据视为启用，兼容存量渠道）；
    /// Some(true) = 用户已连接/启用，后端启动自动连接；Some(false) = 用户主动断开，重启保持休眠。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl PlatformConfig {
    pub(crate) fn field(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| {
            self.fields
                .get(*k)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
    }

    /// 后端启动时是否应自动连接：有完整凭据且未被用户主动断开（旧档案 enabled=None 视为启用）。
    fn should_auto_connect(&self, platform: PlatformId) -> bool {
        self.enabled != Some(false) && platform_has_credentials(platform, self)
    }

    fn allowlist(&self) -> HashSet<String> {
        let raw = self
            .field(&["allowList", "allowUsers", "allow_users", "guildIds"])
            .unwrap_or_default();
        raw.split([',', '，', ';', '；', '\n'])
            .map(|s| s.trim().trim_start_matches('@').to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlatformStatus {
    pub id: String,
    pub state: ConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qr_payload: Option<String>,
    #[serde(default)]
    pub has_credentials: bool,
}

impl PlatformStatus {
    fn of(
        id: &str,
        state: ConnectionState,
        mode: Option<String>,
        detail: Option<String>,
        bind_code: Option<String>,
        qr_payload: Option<String>,
        has_credentials: bool,
    ) -> Self {
        Self {
            id: id.into(),
            state,
            mode,
            detail,
            bind_code,
            qr_payload,
            has_credentials,
        }
    }
}

/// 已配置完整凭据且未被用户主动停用的远程渠道标识列表（按 PlatformId::ALL 顺序）。
/// 供会话目录收纳判断“该渠道是否应展示”：已配置 + 有实际消息的会话才标注来源。
pub(crate) fn configured_platform_ids() -> Vec<&'static str> {
    let profiles = load_all_saved_profiles();
    PlatformId::ALL
        .into_iter()
        .filter(|p| {
            profiles.get(p.as_str()).is_some_and(|cfg| {
                cfg.enabled != Some(false) && platform_has_credentials(*p, cfg)
            })
        })
        .map(|p| p.as_str())
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GatewaySnapshot {
    pub platforms: Vec<PlatformStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobile_pairing: Option<PairingTicket>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paired_devices: Vec<PairedDevicePublic>,
}

struct ActiveChannel {
    mode: String,
    state: Arc<RwLock<(ConnectionState, Option<String>, Option<String>)>>,
    bind_code: Arc<StdMutex<Option<String>>>,
    in_pairing_phase: Arc<AtomicBool>,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl ActiveChannel {
    fn shutdown(self) {
        let _ = self.stop.send(true);
        self.task.abort();
    }
}

struct ActiveIrohRemote {
    server: IrohRemoteServer,
    expiry_task: Option<JoinHandle<()>>,
}

/// 全局按需网关托管器：默认全休眠，不占连接、线程与缓冲区。
pub struct GatewayHub {
    manager: Arc<SessionManager>,
    pairing: Arc<PairingGate>,
    channels: RwLock<HashMap<PlatformId, ActiveChannel>>,
    iroh_remote: Arc<Mutex<Option<ActiveIrohRemote>>>,
    http: StdMutex<Option<reqwest::Client>>,
    events: broadcast::Sender<GatewayDelta>,
}

impl GatewayHub {
    pub fn new_dormant(manager: Arc<SessionManager>) -> Self {
        Self::new_dormant_with_pairing_path(manager, None)
    }

    pub fn new_dormant_with_pairing_path(
        manager: Arc<SessionManager>,
        pairing_path: Option<std::path::PathBuf>,
    ) -> Self {
        let _ = manager.peer_mesh();
        let (events, _) = broadcast::channel(32);
        Self {
            manager,
            pairing: Arc::new(
                PairingGate::new_dormant(pairing_path).with_change_notifier(events.clone()),
            ),
            channels: RwLock::new(HashMap::new()),
            iroh_remote: Arc::new(Mutex::new(None)),
            http: StdMutex::new(None),
            events,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GatewayDelta> {
        self.events.subscribe()
    }

    fn notify_changed(&self, platform: &str, state: ConnectionState) {
        let _ = self.events.send(GatewayDelta {
            platform: platform.to_owned(),
            state,
        });
    }

    pub fn pairing_gate(&self) -> Arc<PairingGate> {
        self.pairing.clone()
    }

    pub async fn active_channel_count(&self) -> usize {
        self.channels.read().await.len()
    }

    pub async fn is_remote_listener_running(&self) -> bool {
        self.iroh_remote.lock().await.is_some()
    }

    /// 守护进程启动时调用：仅当本机已存在已配对手机设备或可信互联 PC 时才按需唤醒单栈 `iroh` QUIC 节点，零设备时保持 0 B 休眠。
    pub async fn ensure_mobile_iroh_if_paired(&self) -> Result<bool, String> {
        if !self.pairing.has_paired_devices() && !self.manager.has_trusted_peers() {
            return Ok(false);
        }
        let mut guard = self.iroh_remote.lock().await;
        if guard.is_some() {
            return Ok(true);
        }
        let server = IrohRemoteServer::start(self.manager.clone(), self.pairing.clone(), None).await?;
        *guard = Some(ActiveIrohRemote {
            server,
            expiry_task: None,
        });
        // 默认常驻（手机随开随连优先，节点常驻不可改成等桌面唤醒）；仅当显式设置
        // ZIAGENT_IROH_IDLE_SECS>=60 时启用空闲自停，开配对页会中止本任务并按需重启。
        let idle_secs = std::env::var("ZIAGENT_IROH_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&s| s >= 60);
        if let Some(idle_secs) = idle_secs {
        let target_id = guard
            .as_ref()
            .map(|a| a.server.endpoint_id())
            .unwrap_or_default();
        let expiry_remote = self.iroh_remote.clone();
        let expiry_events = self.events.clone();
        let expiry_handle = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let should_stop = {
                    let g = expiry_remote.lock().await;
                    match g.as_ref() {
                        Some(active) => {
                            active.server.endpoint_id() == target_id
                                && active.server.live_connections() == 0
                                && active.server.idle_for() >= Duration::from_secs(idle_secs)
                        }
                        None => false,
                    }
                };
                if should_stop {
                    let taken = expiry_remote.lock().await.take();
                    if let Some(mut active) = taken {
                        let _ = active.expiry_task.take();
                        active.server.stop().await;
                        crate::trim_process_memory();
                        crate::daemon_log::write(
                            "INFO",
                            &format!(
                                "mobile iroh idle-stopped (no connection for {idle_secs}s); trim executed"
                            ),
                        );
                    }
                    let _ = expiry_events.send(GatewayDelta {
                        platform: "mobile".to_owned(),
                        state: ConnectionState::Dormant,
                    });
                    break;
                }
            }
        });
        if let Some(existing) = guard.as_mut() {
            existing.expiry_task = Some(expiry_handle);
        }
        }
        drop(guard);
        self.notify_changed("mobile", ConnectionState::Connected);
        Ok(true)
    }

    /// 守护进程启动时调用：已保存凭据且未被用户主动断开的 IM 平台自动连接（QQ/微信/飞书/Telegram/Discord），
    /// 与已配对设备自动唤醒 iroh 节点同一语义；从未启用或被主动断开的渠道保持休眠、零启动成本。
    pub async fn ensure_saved_platforms_connected(&self) -> usize {
        let saved_map = load_all_saved_profiles();
        let mut started = 0usize;
        for pid in PlatformId::ALL {
            if pid == PlatformId::Mobile {
                continue;
            }
            let Some(cfg) = saved_map.get(pid.as_str()) else {
                continue;
            };
            if !cfg.should_auto_connect(pid) {
                continue;
            }
            if self.channels.read().await.contains_key(&pid) {
                continue;
            }
            match self.connect_platform(pid, cfg.clone()).await {
                Ok(_) => started += 1,
                Err(e) => crate::daemon_log::write(
                    "WARN",
                    &format!("gateway auto-connect {} failed: {e}", pid.as_str()),
                ),
            }
        }
        if started > 0 {
            self.notify_changed("*", ConnectionState::Connecting);
        }
        started
    }

    fn acquire_http(&self, proxy: Option<&str>) -> Result<reqwest::Client, String> {
        ziagent_provider::ensure_tls_provider();
        if let Some(proxy_url) = proxy.filter(|s| !s.trim().is_empty()) {
            let p = reqwest::Proxy::all(proxy_url).map_err(|e| format!("代理地址无效：{e}"))?;
            return reqwest::Client::builder()
                .proxy(p)
                .connect_timeout(Duration::from_secs(12))
                .pool_max_idle_per_host(2)
                .build()
                .map_err(|e| format!("创建代理 HTTP 客户端失败：{e}"));
        }
        let mut guard = self.http.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .pool_max_idle_per_host(2)
            .build()
            .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
        *guard = Some(client.clone());
        Ok(client)
    }

    async fn maybe_release_http(&self) {
        if self.channels.read().await.is_empty() {
            let mut guard = self.http.lock().unwrap_or_else(|e| e.into_inner());
            *guard = None;
        }
    }

    pub async fn snapshot(&self) -> GatewaySnapshot {
        let guard = self.channels.read().await;
        let mobile_ticket = self.pairing.current_ticket();
        let paired_devices = self.pairing.list_devices();
        let remote_running = self.iroh_remote.lock().await.is_some();
        let saved_map = load_all_saved_profiles();
        let mut platforms = Vec::with_capacity(PlatformId::ALL.len());
        for pid in PlatformId::ALL {
            if pid == PlatformId::Mobile {
                let has_creds = !paired_devices.is_empty();
                let (state, detail, qr) = if let Some(ref ticket) = mobile_ticket {
                    (
                        ConnectionState::Pairing,
                        Some(format!("等待扫码配对（剩余 {}s）", ticket.expires_in_secs)),
                        Some(ticket.qr_payload.clone()),
                    )
                } else if remote_running || !paired_devices.is_empty() {
                    (
                        ConnectionState::Connected,
                        Some(format!("已配对 {} 台设备", paired_devices.len())),
                        None,
                    )
                } else {
                    (ConnectionState::Dormant, None, None)
                };
                platforms.push(PlatformStatus::of(pid.as_str(), state, None, detail, None, qr, has_creds));
                continue;
            }
            let has_creds = saved_map
                .get(pid.as_str())
                .is_some_and(|c| platform_has_credentials(pid, c));
            if let Some(active) = guard.get(&pid) {
                let (st, detail, qr) = active.state.read().await.clone();
                let bind = active
                    .bind_code
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                platforms.push(PlatformStatus::of(
                    pid.as_str(),
                    st,
                    Some(active.mode.clone()),
                    detail,
                    bind,
                    qr,
                    has_creds || st == ConnectionState::Connected,
                ));
            } else {
                platforms.push(PlatformStatus::of(
                    pid.as_str(),
                    ConnectionState::Dormant,
                    saved_map.get(pid.as_str()).map(|c| c.mode.clone()).filter(|m| !m.is_empty()),
                    None,
                    None,
                    None,
                    has_creds,
                ));
            }
        }
        GatewaySnapshot {
            platforms,
            mobile_pairing: mobile_ticket,
            paired_devices,
        }
    }

    /// 显式启动单个 IM 平台连接（闲置平台绝不启动）。
    pub async fn connect_platform(
        &self,
        platform: PlatformId,
        config: PlatformConfig,
    ) -> Result<PlatformStatus, String> {
        if platform == PlatformId::Mobile {
            let has_creds = self.pairing.has_paired_devices();
            let ticket = self
                .start_mobile_pairing(Some(config.mode.clone()), DEFAULT_PAIRING_TTL_SECS)
                .await?;
            return Ok(PlatformStatus::of(
                "mobile",
                ConnectionState::Pairing,
                Some(config.mode),
                Some(format!("等待扫码配对（{}s）", ticket.expires_in_secs)),
                None,
                Some(ticket.qr_payload),
                has_creds,
            ));
        }

        // 先停止旧连接确保干净重连
        self.disconnect_platform(platform).await;

        let mut config = config;
        let saved = load_saved_platform_profile(platform);
        if config.qr_login {
            // 扫码模式：保留白名单/代理，不复用旧凭证以免跳过扫码；未完成扫码前不覆盖磁盘已有凭证
            for k in [
                "token",
                "appId",
                "app_id",
                "secret",
                "appSecret",
                "app_secret",
                "corpId",
                "botId",
                "bot_id",
                "brand",
            ] {
                config.fields.remove(k);
            }
            if let Some(saved_cfg) = saved.as_ref() {
                if config.mode.trim().is_empty() && !saved_cfg.mode.is_empty() {
                    config.mode = saved_cfg.mode.clone();
                }
                for k in ["allowList", "allowUsers", "allow_users", "guildIds", "proxy"] {
                    if let Some(v) = saved_cfg.fields.get(k) {
                        config.fields.entry(k.to_owned()).or_insert_with(|| v.clone());
                    }
                }
            }
        } else if let Some(saved_cfg) = saved.as_ref() {
            // 合并持久化保存的配置与已授权白名单（保持按需连接、闲置零内存，避免重启丢失微信 token 或 /bind 授权）
            if config.mode.trim().is_empty() && !saved_cfg.mode.is_empty() {
                config.mode = saved_cfg.mode.clone();
            }
            for (k, v) in &saved_cfg.fields {
                config.fields.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }

        let proxy = config.field(&["proxy"]);
        let client = self.acquire_http(proxy.as_deref())?;
        if !config.qr_login {
            validate_platform_config(platform, &config)?;
        }
        config.enabled = Some(true);
        if !config.qr_login {
            save_platform_profile(platform, &config);
        }

        let (stop_tx, stop_rx) = watch::channel(false);
        let needs_qr_pairing = config.qr_login || !platform_has_credentials(platform, &config);
        let in_pairing_phase = Arc::new(AtomicBool::new(needs_qr_pairing));
        let init_state = if needs_qr_pairing {
            ConnectionState::Pairing
        } else {
            ConnectionState::Connecting
        };
        let init_detail = if needs_qr_pairing {
            "正在获取扫码登录二维码…".to_owned()
        } else {
            "正在连接…".to_owned()
        };
        let state = Arc::new(RwLock::new((init_state, Some(init_detail.clone()), None)));
        let allowlist = config.allowlist();
        let bind_code_val = if allowlist.is_empty() {
            Some(format!("{:06}", (uuid::Uuid::new_v4().as_u128() % 1_000_000) as u32))
        } else {
            None
        };
        let bind_code = Arc::new(StdMutex::new(bind_code_val.clone()));

        let ctx = ChannelRuntime {
            platform,
            mode: config.mode.clone(),
            config: config.clone(),
            manager: self.manager.clone(),
            http: client,
            state: state.clone(),
            allowlist: Arc::new(RwLock::new(allowlist)),
            bind_code: bind_code.clone(),
            in_pairing_phase: in_pairing_phase.clone(),
            events: self.events.clone(),
            stop: stop_rx,
        };

        let task = tokio::spawn(async move {
            run_platform_loop(ctx).await;
        });

        let mut guard = self.channels.write().await;
        guard.insert(
            platform,
            ActiveChannel {
                mode: config.mode.clone(),
                state,
                bind_code,
                in_pairing_phase,
                stop: stop_tx,
                task,
            },
        );
        drop(guard);
        self.notify_changed(platform.as_str(), ConnectionState::Connected);
        let has_creds = saved
            .as_ref()
            .is_some_and(|c| platform_has_credentials(platform, c));
        crate::daemon_log::write("INFO", &format!("gateway connected platform={}", platform.as_str()));
        Ok(PlatformStatus::of(
            platform.as_str(),
            init_state,
            Some(config.mode),
            Some(init_detail),
            bind_code_val,
            None,
            has_creds,
        ))
    }

    /// 立即断开指定平台并释放全部连接与内存。
    pub async fn disconnect_platform(&self, platform: PlatformId) {
        if platform == PlatformId::Mobile {
            self.cancel_mobile_pairing(true).await;
            return;
        }
        let removed = {
            let mut guard = self.channels.write().await;
            guard.remove(&platform)
        };
        if let Some(active) = removed {
            active.shutdown();
            crate::daemon_log::write("INFO", &format!("gateway disconnected platform={}", platform.as_str()));
            self.notify_changed(platform.as_str(), ConnectionState::Dormant);
        }
        // 用户主动断开：持久化 enabled=false，重启后保持休眠；凭据保留，可一键重新连接。
        // connect_platform 内部的「先断开再重连」会在随后即刻改回 Some(true)，不影响重连语义。
        if let Some(mut saved_cfg) = load_saved_platform_profile(platform) {
            saved_cfg.enabled = Some(false);
            save_platform_profile(platform, &saved_cfg);
        }
        self.maybe_release_http().await;
    }

    /// 仅当平台仍处于未完成的扫码配对阶段时终止配对并释放资源（已获凭证并建立连接时不误断）。
    pub async fn cancel_pairing_if_pending(&self, platform: PlatformId) -> bool {
        if platform == PlatformId::Mobile {
            let was_active = self.pairing.is_pairing_active();
            self.cancel_mobile_pairing(false).await;
            return was_active;
        }
        let is_pending = {
            let guard = self.channels.read().await;
            let Some(active) = guard.get(&platform) else {
                return false;
            };
            active.in_pairing_phase.load(Ordering::Acquire)
        };
        if !is_pending {
            return false;
        }
        let removed = {
            let mut guard = self.channels.write().await;
            guard.remove(&platform)
        };
        if let Some(active) = removed {
            let st_now = active.state.read().await.0;
            if !active.in_pairing_phase.load(Ordering::Acquire) || st_now == ConnectionState::Connected {
                // 竞态保护：恰好在同一时刻已扫码完成并转入连接，放回托管表
                let mut guard = self.channels.write().await;
                guard.insert(platform, active);
                return false;
            }
            active.shutdown();
            crate::daemon_log::write(
                "INFO",
                &format!("gateway pairing cancelled platform={}", platform.as_str()),
            );
            self.notify_changed(platform.as_str(), ConnectionState::Dormant);
            self.maybe_release_http().await;
            return true;
        }
        false
    }

    /// 按需开启移动端单栈 `iroh 1.6` E2EE QUIC 配对：仅在此刻才启动 QUIC 节点，超时无人连接自动关闭归零。
    pub async fn start_mobile_pairing(
        &self,
        mode: Option<String>,
        ttl_secs: u64,
    ) -> Result<PairingTicket, String> {
        // mode 仅为兼容旧桌面端发送而保留，值不影响行为（直连优先、n0 中继兜底）。
        let _ = &mode;
        let mut remote_guard = self.iroh_remote.lock().await;
        if let Some(existing) = remote_guard.as_mut()
            && let Some(t) = existing.expiry_task.take()
        {
            t.abort();
        }
        let hint = if let Some(ref existing) = *remote_guard {
            existing.server.qr_hint()
        } else {
            let server =
                IrohRemoteServer::start(self.manager.clone(), self.pairing.clone(), None).await?;
            let hint = server.qr_hint();
            *remote_guard = Some(ActiveIrohRemote {
                server,
                expiry_task: None,
            });
            hint
        };

        let ticket = self.pairing.issue_with_iroh(Vec::new(), Some(hint.clone()), ttl_secs);
        // 启动配对超时自动清理任务：过期且无已配对设备时自动关闭临时 QUIC 节点，兑现闲置零内存。
        let expiry_remote = self.iroh_remote.clone();
        let expiry_pairing = self.pairing.clone();
        let expiry_events = self.events.clone();
        let expiry_wait = Duration::from_secs(ticket.expires_in_secs.saturating_add(2));
        let expiry_handle = tokio::spawn(async move {
            tokio::time::sleep(expiry_wait).await;
            if !expiry_pairing.is_pairing_active() && !expiry_pairing.has_paired_devices() {
                let taken = expiry_remote.lock().await.take();
                if let Some(active) = taken {
                    active.server.stop().await;
                    crate::daemon_log::write("INFO", "mobile pairing expired; iroh endpoint auto-stopped");
                }
            }
            let _ = expiry_events.send(GatewayDelta {
                platform: "mobile".to_owned(),
                state: ConnectionState::Dormant,
            });
        });
        if let Some(existing) = remote_guard.as_mut() {
            existing.expiry_task = Some(expiry_handle);
        }
        crate::daemon_log::write(
            "INFO",
            &format!(
                "mobile iroh pairing started id={} ttl={}s addrs={}",
                hint.id,
                ticket.expires_in_secs,
                hint.addrs.len()
            ),
        );
        Ok(ticket)
    }

    /// 取消当前配对；若 `force_stop_listener` 且没有已配对手机或可信互联 PC，立刻关闭 `iroh` 节点回收内存。
    pub async fn cancel_mobile_pairing(&self, force_stop_listener: bool) {
        self.pairing.cancel();
        let should_stop = force_stop_listener
            || (!self.pairing.has_paired_devices() && !self.manager.has_trusted_peers());
        if should_stop {
            let taken = self.iroh_remote.lock().await.take();
            if let Some(mut active) = taken {
                if let Some(t) = active.expiry_task.take() {
                    t.abort();
                }
                active.server.stop().await;
                crate::trim_process_memory();
                self.notify_changed("mobile", ConnectionState::Dormant);
            }
        }
    }

    pub async fn revoke_mobile_device(&self, device_id: &str) -> bool {
        let removed = self.pairing.revoke_device(device_id);
        if removed
            && !self.pairing.has_paired_devices()
            && !self.manager.has_trusted_peers()
            && !self.pairing.is_pairing_active()
        {
            self.cancel_mobile_pairing(true).await;
        }
        removed
    }

    pub async fn shutdown_all(&self) {
        let drained: Vec<ActiveChannel> = {
            let mut guard = self.channels.write().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for ch in drained {
            ch.shutdown();
        }
        self.cancel_mobile_pairing(true).await;
        let mut guard = self.http.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}


// ── 统一入站会话路由与流式回复分发 ───────────────────────────────────────

pub(super) struct ChannelRuntime {
    pub(super) platform: PlatformId,
    pub(super) mode: String,
    pub(super) config: PlatformConfig,
    pub(super) manager: Arc<SessionManager>,
    pub(super) http: reqwest::Client,
    pub(super) state: Arc<RwLock<(ConnectionState, Option<String>, Option<String>)>>,
    allowlist: Arc<RwLock<HashSet<String>>>,
    pub(super) bind_code: Arc<StdMutex<Option<String>>>,
    in_pairing_phase: Arc<AtomicBool>,
    events: broadcast::Sender<GatewayDelta>,
    stop: watch::Receiver<bool>,
}

impl ChannelRuntime {
    pub(super) async fn set_state(&self, st: ConnectionState, detail: Option<String>, qr: Option<String>) {
        if st == ConnectionState::Connected {
            self.in_pairing_phase.store(false, Ordering::Release);
        }
        *self.state.write().await = (st, detail, qr);
        let _ = self.events.send(GatewayDelta {
            platform: self.platform.as_str().to_owned(),
            state: st,
        });
    }

    pub(super) async fn notify_delivery(
        &self,
        session_name: &str,
        platform: &str,
        outcome: &media_out::DeliveryOutcome,
    ) {
        if outcome.sent == 0 && outcome.failed.is_empty() {
            return;
        }
        let Some(sid) = self.manager.session_id_by_name(session_name).await else {
            return;
        };
        let mut text = format!("\u{9644}\u{4ef6}\u{6295}\u{9012}\u{56de}\u{6267}\u{ff08}{platform}\u{ff09}\u{ff1a}\u{6210}\u{529f} {} \u{4e2a}", outcome.sent);
        if !outcome.failed.is_empty() {
            text.push_str(&format!("\u{ff1b}\u{5931}\u{8d25}\u{ff1a}{}", outcome.failed.join("\u{3001}")));
        }
        let _ = self
            .manager
            .dispatch_from(
                &sid,
                None,
                CommandRequest {
                    request_id: None,
                    command: Command::SetDynamicPrompt {
                        tag: "ziagent.delivery_receipt".to_owned(),
                        text,
                    },
                },
            )
            .await;
    }

    async fn authorize_or_bind(&self, sender: &str, text: &str) -> Result<Option<String>, ()> {
        let sender_clean = sender.trim().trim_start_matches('@');
        if let Some(code_input) = text.trim().strip_prefix("/bind").map(str::trim) {
            let matched = {
                let mut guard = self.bind_code.lock().unwrap_or_else(|e| e.into_inner());
                if guard.as_deref() == Some(code_input) && !code_input.is_empty() {
                    *guard = None;
                    true
                } else {
                    false
                }
            };
            if matched {
                let mut guard = self.allowlist.write().await;
                guard.insert(sender_clean.to_owned());
                let joined = guard.iter().cloned().collect::<Vec<_>>().join(",");
                drop(guard);
                persist_platform_field(self.platform, "allowList", joined);
                let cur_state = self.state.read().await.0;
                let _ = self.events.send(GatewayDelta {
                    platform: self.platform.as_str().to_owned(),
                    state: cur_state,
                });
                return Ok(Some("绑定成功，后续消息已授权接入 ZiAgent。".into()));
            }
            return Ok(Some("配对码无效或已使用。".into()));
        }
        let guard = self.allowlist.read().await;
        if guard.contains("*") || guard.contains(sender_clean) {
            Ok(None)
        } else {
            Err(())
        }
    }

    pub(super) async fn run_turn_streaming_progress<F, Fut, P, PFut>(
        &self,
        chat_key: &str,
        msg_id: &str,
        text: &str,
        edit_interval: Option<Duration>,
        on_output: F,
        on_progress: P,
        images: Vec<ImageInput>,
        attachments: Vec<AttachmentInput>,
        session_name_override: Option<String>,
    ) -> Result<(), String>
    where
        F: FnMut(String, bool) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
        P: FnMut(TurnProgress) -> PFut,
        PFut: std::future::Future<Output = Result<(), String>>,
    {
        self.run_turn_streaming_inner(
            chat_key,
            msg_id,
            text,
            edit_interval,
            on_output,
            on_progress,
            images,
            attachments,
            session_name_override,
        )
        .await
    }

    async fn run_turn_streaming_inner<F, Fut, P, PFut>(
        &self,
        chat_key: &str,
        msg_id: &str,
        text: &str,
        edit_interval: Option<Duration>,
        mut on_output: F,
        mut on_progress: P,
        images: Vec<ImageInput>,
        attachments: Vec<AttachmentInput>,
        session_name_override: Option<String>,
    ) -> Result<(), String>
    where
        F: FnMut(String, bool) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
        P: FnMut(TurnProgress) -> PFut,
        PFut: std::future::Future<Output = Result<(), String>>,
    {
        let session_name = session_name_override.unwrap_or_else(|| gateway_effective_session_name(self.platform, chat_key));
        let summary = self
            .manager
            .open_or_attach(OpenSessionParams {
                workspace: None,
                name: Some(session_name.clone()),
                resume: None,
                session_dir: None,
                client: ClientProfile {
                    kind: self.platform.client_kind(&self.mode),
                    interactive: false,
                    supports_images: true,
                    sidebar_preview: false,
                    visual_components: false,
                    prompt_hint: None,
                    ..Default::default()
                },
                run_budget: None,
            })
            .await?;

        let mut views = self.manager.subscribe(&summary.session_id).await?;
        let before_count = views.borrow().session.items.len();
        let req_id = format!(
            "im-{}-{}",
            self.platform.as_str(),
            sanitize_session_key(msg_id)
        );
        let origin = EntrypointProfile::remote(self.platform.entrypoint_kind(&self.mode));
        match self
            .manager
            .dispatch_from(
                &summary.session_id,
                Some(origin),
                CommandRequest {
                    request_id: Some(req_id),
                    command: Command::Submit {
                        text: text.to_owned(),
                        images,
                        attachments,
                        mode: InputMode::Queue,
                        effort: None,
                    },
                },
            )
            .await?
        {
            Ok(_) => {}
            Err(f) => return Err(f.message),
        }

        let mut last_sent = String::new();
        let mut last_edit_at = Instant::now() - Duration::from_secs(60);
        let deadline = Instant::now() + Duration::from_secs(300);
        // 过程事件扫描状态：已完成分段游标、已宣布/已完成工具、待发状态与心跳计时。
        let turn_start = Instant::now();
        let mut segment_cursor = before_count;
        let mut announced_tools: Vec<(String, String)> = Vec::new();
        let mut finished_tools: HashSet<String> = HashSet::new();
        let mut pending_finished: Vec<String> = Vec::new();
        let mut active_dirty = false;
        let mut last_progress_at = Instant::now();
        let mut last_status_at = Instant::now() - Duration::from_secs(60);

        loop {
            let (busy, partial, latest_full, err_opt, items_len, new_segments, active_now, turn_attachments) = {
                let v = views.borrow_and_update();
                let latest_full = v
                    .session
                    .items
                    .iter()
                    .skip(before_count)
                    .rev()
                    .find_map(|item| match item {
                        DisplayItem::Assistant {
                            text, attachments, ..
                        } if !text.trim().is_empty() || !attachments.is_empty() => {
                            Some((text.clone(), attachments.clone()))
                        }
                        _ => None,
                    });
                let items_len = v.session.items.len();
                // 本轮全部附件来源：各答复段附件 + 工具结果媒体（截图/生成图/资源文件）。
                let mut turn_attachments: Vec<DisplayAttachment> = Vec::new();
                for item in v.session.items.iter().skip(before_count) {
                    match item {
                        DisplayItem::Assistant { attachments, .. } | DisplayItem::Tool { attachments, .. } => {
                            turn_attachments.extend(attachments.iter().cloned());
                        }
                        _ => {}
                    }
                }
                let new_segments: Vec<String> = v
                    .session
                    .items
                    .iter()
                    .skip(segment_cursor)
                    .filter_map(|item| match item {
                        DisplayItem::Assistant { text, .. } if !text.trim().is_empty() => {
                            Some(text.clone())
                        }
                        _ => None,
                    })
                    .collect();
                let active_now: Vec<(String, String)> = v
                    .session
                    .active_tools
                    .iter()
                    .filter_map(|item| match item {
                        DisplayItem::Tool { call_id, name, .. } => {
                            Some((call_id.clone(), name.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                (
                    v.session.busy,
                    v.session.partial_text.clone(),
                    latest_full,
                    v.error.clone(),
                    items_len,
                    new_segments,
                    active_now,
                    turn_attachments,
                )
            };

            let (latest_assistant, _latest_attachments) = match latest_full {
                Some((text, attachments)) => (Some(text), attachments),
                None => (None, Vec::new()),
            };

            if !busy {
                let mut final_text = latest_assistant
                    .or_else(|| (!partial.trim().is_empty()).then_some(partial))
                    .or(err_opt)
                    .unwrap_or_else(|| "任务已完成。".into());
                // 正文附件注记行是给网关的投递指令：提取为附件并从发出文本中移除；
                // 路径不存在的注记行保持原文不动。
                let (cleaned, note_atts) = media_out::extract_note_attachments(&final_text);
                if !cleaned.trim().is_empty() {
                    final_text = cleaned;
                }
                let mut all_attachments = turn_attachments;
                all_attachments.extend(note_atts);
                let mut seen_keys: HashSet<String> = HashSet::new();
                all_attachments.retain(|a| {
                    let key = a
                        .artifact
                        .as_ref()
                        .map(|art| art.hash.0.clone())
                        .or_else(|| a.uri.clone())
                        .unwrap_or_else(|| format!("{}|{:?}|{:?}", a.kind, a.title, a.size_bytes));
                    seen_keys.insert(key)
                });
                if !all_attachments.is_empty() {
                    // blob 产物补本地路径：渠道解析器即可按普通文件发送。
                    if let Some(dir) = self.manager.session_dir_by_name(&session_name).await {
                        for att in &mut all_attachments {
                            let blob_uri = att.uri.as_deref().filter(|u| u.starts_with("blob:"))
                                .or_else(|| att.artifact.as_ref().map(|a| a.uri.as_str()));
                            if let Some(uri) = blob_uri
                                && let Some(path) = media_out::blob_path(&dir, uri)
                                && path.is_file()
                            {
                                att.uri = Some(path.to_string_lossy().into_owned());
                            }
                        }
                    }
                    let _ = on_progress(TurnProgress::Attachments(all_attachments)).await;
                }
                on_output(final_text, true).await?;
                return Ok(());
            }

            // 过程事件：已完成的中间答复分段先行发出（QQ 单聊据此收尾成段），
            // 再登记本轮工具的开始/离开活跃集，状态行在下方正文增量之后节流发出。
            for segment in new_segments {
                let _ = on_progress(TurnProgress::Text(segment)).await;
                last_progress_at = Instant::now();
            }
            segment_cursor = items_len;
            for (call_id, name) in &active_now {
                if !announced_tools.iter().any(|(seen, _)| seen == call_id) {
                    announced_tools.push((call_id.clone(), name.clone()));
                    active_dirty = true;
                }
            }
            for (call_id, name) in announced_tools.clone() {
                if !finished_tools.contains(&call_id)
                    && !active_now.iter().any(|(active, _)| active == &call_id)
                {
                    finished_tools.insert(call_id);
                    pending_finished.push(name);
                }
            }

            let mut partial_fired = false;
            if let Some(interval) = edit_interval
                && !partial.trim().is_empty()
                && partial != last_sent
                && partial.chars().count().saturating_sub(last_sent.chars().count())
                    >= MIN_EDIT_DELTA_CHARS
                && last_edit_at.elapsed() >= interval
            {
                let _ = on_output(partial.clone(), false).await;
                last_sent = partial;
                last_edit_at = Instant::now();
                last_progress_at = Instant::now();
                partial_fired = true;
            }

            // 状态行/心跳：正文刚更新过则让路；工具状态节流聚合，无增量满 20 秒发心跳。
            // 事件保持结构化（已完成/活跃/已用时），由渠道聚合呈现，禁止逐条拆发。
            if !partial_fired {
                let status_due = last_status_at.elapsed() >= Duration::from_secs(PROGRESS_STATUS_INTERVAL_SECS);
                let active_names: Vec<String> = active_now.iter().map(|(_, name)| name.clone()).collect();
                let mut status_event: Option<(Vec<String>, Vec<String>)> = None;
                if status_due && !pending_finished.is_empty() {
                    status_event = Some((std::mem::take(&mut pending_finished), active_names.clone()));
                    active_dirty = false;
                } else if status_due && active_dirty && !active_now.is_empty() {
                    status_event = Some((Vec::new(), active_names.clone()));
                    active_dirty = false;
                }
                if status_event.is_none() && last_progress_at.elapsed() >= Duration::from_secs(PROGRESS_HEARTBEAT_SECS) {
                    let done_now = std::mem::take(&mut pending_finished);
                    status_event = Some((done_now, active_names));
                }
                if let Some((done, active)) = status_event {
                    let _ = on_progress(TurnProgress::Status {
                        done,
                        active,
                        elapsed_secs: turn_start.elapsed().as_secs(),
                    })
                    .await;
                    last_status_at = Instant::now();
                    last_progress_at = Instant::now();
                }
            }

            if Instant::now() >= deadline {
                return Err("会话回复等待超时".into());
            }

            let mut stop_rx = self.stop.clone();
            tokio::select! {
                res = views.changed() => {
                    if res.is_err() {
                        return Err("会话视图已关闭".into());
                    }
                }
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        return Ok(());
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
    }
}

fn sanitize_session_key(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    if out.is_empty() {
        out.push_str("default");
    }
    out
}

async fn run_platform_loop(mut ctx: ChannelRuntime) {
    let mut backoff_secs = 2u64;
    loop {
        if *ctx.stop.borrow() {
            break;
        }
        let res = match ctx.platform {
            PlatformId::Telegram => channels::run_telegram(&ctx).await,
            PlatformId::Discord => channels::run_discord(&ctx).await,
            PlatformId::Feishu => channels::run_feishu(&mut ctx).await,
            PlatformId::Qq => channels::run_qq(&mut ctx).await,
            PlatformId::Wechat => channels::run_wechat(&mut ctx).await,
            PlatformId::Mobile => Ok(()),
        };
        if *ctx.stop.borrow() {
            break;
        }
        match res {
            Ok(()) => backoff_secs = 2,
            Err(err) => {
                ctx.set_state(ConnectionState::Error, Some(err.clone()), None)
                    .await;
                crate::daemon_log::write(
                    "WARN",
                    &format!("gateway {} error: {err}; retry in {backoff_secs}s", ctx.platform.as_str()),
                );
                // 尚未拿到凭证前的扫码错误/过期/拒授权不再后台无限重试生成新二维码，交由用户显式刷新或关闭清理。
                if ctx.in_pairing_phase.load(Ordering::Acquire) {
                    break;
                }
            }
        }
        let mut stop_rx = ctx.stop.clone();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() { break; }
            }
        }
        backoff_secs = (backoff_secs * 2).min(60);
    }
}

/// 草稿流式渠道分发（Telegram/Discord/飞书）：过程正文在同一条草稿上编辑，
/// 聚合状态行只作草稿后缀滚动更新（不单独发消息）；阶段语句定稿为独立消息；
/// 本轮附件经 media_sink 回交调用方发送，失败须向用户回执。
pub(super) async fn dispatch_inbound_draft<Id, SendFn, SendFut, EditFn, EditFut>(
    ctx: &ChannelRuntime,
    sender: &str,
    chat_key: &str,
    msg_id: &str,
    text: &str,
    interval_ms: u64,
    max_chunk: usize,
    send: SendFn,
    edit: EditFn,
    images: Vec<ImageInput>,
    attachments: Vec<AttachmentInput>,
    media_sink: Arc<Mutex<Vec<DisplayAttachment>>>,
) where
    Id: Clone + Send + Sync + 'static,
    SendFn: Fn(String) -> SendFut + Clone + Send + Sync + 'static,
    SendFut: std::future::Future<Output = Result<Option<Id>, String>> + Send,
    EditFn: Fn(Id, String) -> EditFut + Clone + Send + Sync + 'static,
    EditFut: std::future::Future<Output = Result<(), String>> + Send,
{
    match ctx.authorize_or_bind(sender, text).await {
        Ok(Some(reply)) => {
            let _ = send(reply).await;
        }
        Ok(None) => {
            // 远程斜杠命令在网关层直接处理（不走模型回合）；带附件或非命令文本照常走回合。
            if images.is_empty()
                && attachments.is_empty()
                && let Some(cmd) = parse_remote_command(text, false)
            {
                let reply = ctx.handle_remote_command(chat_key, cmd).await;
                for chunk in chunk_markdown_safe(&reply, max_chunk) {
                    let _ = send(chunk).await;
                }
                return;
            }
            let draft_id: Arc<Mutex<Option<Id>>> = Arc::new(Mutex::new(None));
            let status_line: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
            let done_seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let last_finalized: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
            let (out_draft, out_send, out_edit) = (draft_id.clone(), send.clone(), edit.clone());
            let (out_status, out_last) = (status_line.clone(), last_finalized.clone());
            let (prog_draft, prog_send, prog_edit) = (draft_id.clone(), send.clone(), edit.clone());
            let (prog_status, prog_done, prog_last, prog_media) =
                (status_line.clone(), done_seen.clone(), last_finalized.clone(), media_sink.clone());
            let _ = ctx
                .run_turn_streaming_progress(
                    chat_key,
                    msg_id,
                    text,
                    Some(Duration::from_millis(interval_ms)),
                    move |content, is_final| {
                        let draft_id = out_draft.clone();
                        let send = out_send.clone();
                        let edit = out_edit.clone();
                        let status_line = out_status.clone();
                        let last_finalized = out_last.clone();
                        async move {
                            if is_final && content == *last_finalized.lock().await {
                                return Ok(()); // 已作为阶段语句定稿发出，避免重复
                            }
                            let chunks = chunk_markdown_safe(&content, max_chunk);
                            let existing = draft_id.lock().await.clone();
                            if !is_final {
                                let mut preview = chunks.into_iter().next().unwrap_or_default();
                                let suffix = status_line.lock().await.clone();
                                if !suffix.is_empty() {
                                    let budget = max_chunk.saturating_sub(suffix.chars().count() + 2);
                                    if preview.chars().count() > budget {
                                        let cut = preview.floor_char_boundary(budget.min(preview.len()));
                                        preview.truncate(cut);
                                    }
                                    preview = format!("{preview}\n\n{suffix}");
                                }
                                if let Some(mid) = existing {
                                    let _ = edit(mid, preview).await;
                                } else if let Ok(Some(mid)) = send(preview).await {
                                    *draft_id.lock().await = Some(mid);
                                }
                                return Ok(());
                            }
                            for (idx, chunk) in chunks.into_iter().enumerate() {
                                if idx == 0 && let Some(ref mid) = existing && edit(mid.clone(), chunk.clone()).await.is_ok() {
                                    continue;
                                }
                                let _ = send(chunk).await;
                            }
                            Ok(())
                        }
                    },
                    move |ev| {
                        let draft_id = prog_draft.clone();
                        let send = prog_send.clone();
                        let edit = prog_edit.clone();
                        let status_line = prog_status.clone();
                        let done_seen = prog_done.clone();
                        let last_finalized = prog_last.clone();
                        let media_sink = prog_media.clone();
                        async move {
                            match ev {
                                TurnProgress::Text(segment) => {
                                    if segment.trim().is_empty() {
                                        return Ok(());
                                    }
                                    // 阶段语句定稿为独立消息：当前草稿改为该段（改失败则新发），
                                    // 超长余下分块续发；草稿清空，下一生成段重新起草。
                                    let chunks = chunk_markdown_safe(&segment, max_chunk);
                                    let existing = draft_id.lock().await.clone();
                                    for (idx, chunk) in chunks.into_iter().enumerate() {
                                        if idx == 0 && let Some(ref mid) = existing && edit(mid.clone(), chunk.clone()).await.is_ok() {
                                            continue;
                                        }
                                        let _ = send(chunk).await;
                                    }
                                    *draft_id.lock().await = None;
                                    status_line.lock().await.clear();
                                    *last_finalized.lock().await = segment;
                                }
                                TurnProgress::Status { done, active, elapsed_secs } => {
                                    // 状态只滚动更新草稿后缀的一行摘要：合并呈现，不单独发消息。
                                    let mut seen = done_seen.lock().await;
                                    for name in done {
                                        if !seen.contains(&name) {
                                            seen.push(name);
                                        }
                                    }
                                    let line = media_out::format_process_status(seen.len(), &active, elapsed_secs);
                                    drop(seen);
                                    *status_line.lock().await = line;
                                }
                                TurnProgress::Attachments(list) => {
                                    media_sink.lock().await.extend(list);
                                }
                            }
                            Ok(())
                        }
                    },
                    images,
                    attachments,
                    None,
                )
                .await;
        }
        Err(()) => {}
    }
}

/// 仅终态渠道分发（微信 iLink：不支持编辑）：阶段语句逐条直发；长任务每 60 秒
/// 至多一条聚合状态小结；本渠道不支持附件发送时，失败回执并入终态文本（禁止静默丢失）。
pub(super) async fn dispatch_inbound_final<SendFn, SendFut>(
    ctx: &ChannelRuntime,
    sender: &str,
    chat_key: &str,
    msg_id: &str,
    text: &str,
    images: Vec<ImageInput>,
    attachments: Vec<AttachmentInput>,
    send: SendFn,
) where
    SendFn: Fn(String) -> SendFut + Clone + Send + Sync + 'static,
    SendFut: std::future::Future<Output = ()> + Send,
{
    match ctx.authorize_or_bind(sender, text).await {
        Ok(Some(reply)) => send(reply).await,
        Ok(None) => {
            if images.is_empty()
                && attachments.is_empty()
                && let Some(cmd) = parse_remote_command(text, false)
            {
                let reply = ctx.handle_remote_command(chat_key, cmd).await;
                for chunk in chunk_markdown_safe(&reply, 2000) {
                    send(chunk).await;
                }
                return;
            }
            struct FinalState {
                done_seen: Vec<String>,
                last_sent: String,
                last_progress_at: Option<Instant>,
                stash: Vec<DisplayAttachment>,
            }
            let state = Arc::new(Mutex::new(FinalState {
                done_seen: Vec::new(),
                last_sent: String::new(),
                last_progress_at: None,
                stash: Vec::new(),
            }));
            let (out_state, out_send) = (state.clone(), send.clone());
            let (prog_state, prog_send) = (state.clone(), send.clone());
            let _ = ctx
                .run_turn_streaming_progress(
                    chat_key,
                    msg_id,
                    text,
                    None,
                    move |out, is_final| {
                        let state = out_state.clone();
                        let send = out_send.clone();
                        async move {
                            if !is_final {
                                return Ok(());
                            }
                            let payload = {
                                let mut g = state.lock().await;
                                if out == g.last_sent {
                                    return Ok(()); // 已作为阶段语句发出，避免重复
                                }
                                let suffix = if g.stash.is_empty() {
                                    String::new()
                                } else {
                                    let names: Vec<String> = g.stash.iter().map(media_out::attachment_title).collect();
                                    format!(
                                        "\n\n以下附件无法在本渠道发送：{}（渠道暂不支持附件消息，请到桌面端查看对应文件）。",
                                        names.join("、")
                                    )
                                };
                                g.stash.clear();
                                g.last_sent = out.clone();
                                format!("{out}{suffix}")
                            };
                            send(payload).await;
                            Ok(())
                        }
                    },
                    move |ev| {
                        let state = prog_state.clone();
                        let send = prog_send.clone();
                        async move {
                            match ev {
                                TurnProgress::Text(segment) => {
                                    if segment.trim().is_empty() {
                                        return Ok(());
                                    }
                                    {
                                        let mut g = state.lock().await;
                                        if segment == g.last_sent {
                                            return Ok(());
                                        }
                                        g.last_sent = segment.clone();
                                    }
                                    send(segment).await;
                                }
                                TurnProgress::Status { done, active, elapsed_secs } => {
                                    // 长任务才发一条聚合小结：45 秒后首发，此后每 60 秒至多一条。
                                    let line = {
                                        let mut g = state.lock().await;
                                        for name in done {
                                            if !g.done_seen.contains(&name) {
                                                g.done_seen.push(name);
                                            }
                                        }
                                        let due = elapsed_secs >= 45
                                            && g.last_progress_at.map_or(true, |t| t.elapsed() >= Duration::from_secs(60));
                                        if !due {
                                            return Ok(());
                                        }
                                        let line = media_out::format_process_status(g.done_seen.len(), &active, elapsed_secs);
                                        if !line.is_empty() {
                                            g.last_progress_at = Some(Instant::now());
                                        }
                                        line
                                    };
                                    if !line.is_empty() {
                                        send(line).await;
                                    }
                                }
                                TurnProgress::Attachments(list) => {
                                    state.lock().await.stash.extend(list);
                                }
                            }
                            Ok(())
                        }
                    },
                    images,
                    attachments,
                    None,
                )
                .await;
        }
        Err(()) => {}
    }
}

// ── 远程斜杠命令（全渠道）：解析 → 网关层执行 → 文本回复 ─────────────────────
// 约定：整条消息即单个命令（参数至多一个词元，/compact 焦点文本除外）、无随行附件时才拦截；
// 带正文的斜杠文本（如 /swarm 做某事）与可叠加策略前缀永远透传给模型回合，不在网关拦截。

#[derive(Clone, Debug, PartialEq)]
pub(super) enum RemoteCommand {
    Help,
    Status,
    Context,
    ModelList,
    ModelSwitch(String),
    ModelProbe,
    Effort(Option<String>),
    New,
    Sessions,
    Resume(Option<usize>),
    History(usize),
    Compact(String),
    Uncompact,
    Stop,
}

pub(super) fn parse_remote_command(text: &str, has_media: bool) -> Option<RemoteCommand> {
    if has_media {
        return None;
    }
    let t = text.trim();
    if !t.starts_with('/') {
        return None;
    }
    let head_end = t.find(char::is_whitespace).unwrap_or(t.len());
    let head = t[..head_end].to_ascii_lowercase();
    let rest = t[head_end..].trim();
    fn single(s: &str) -> Option<&str> {
        if s.is_empty() || !s.contains(char::is_whitespace) {
            Some(s)
        } else {
            None
        }
    }
    match head.as_str() {
        "/help" | "/帮助" => Some(RemoteCommand::Help),
        "/status" | "/状态" if rest.is_empty() => Some(RemoteCommand::Status),
        "/context" | "/上下文" if rest.is_empty() || rest.eq_ignore_ascii_case("refresh") => Some(RemoteCommand::Context),
        "/model" | "/模型" => {
            let tok = single(rest)?;
            if tok.is_empty() {
                Some(RemoteCommand::ModelList)
            } else if tok.eq_ignore_ascii_case("probe") {
                Some(RemoteCommand::ModelProbe)
            } else {
                Some(RemoteCommand::ModelSwitch(tok.to_owned()))
            }
        }
        "/effort" | "/强度" => {
            let tok = single(rest)?;
            Some(RemoteCommand::Effort(if tok.is_empty() { None } else { Some(tok.to_owned()) }))
        }
        "/new" | "/新对话" | "/新会话" if rest.is_empty() => Some(RemoteCommand::New),
        "/sessions" | "/会话列表" | "/对话列表" if rest.is_empty() => Some(RemoteCommand::Sessions),
        "/resume" | "/切换" | "/恢复" => {
            let tok = single(rest)?;
            Some(RemoteCommand::Resume(tok.parse::<usize>().ok()))
        }
        "/history" | "/历史" | "/聊天记录" => {
            let tok = single(rest)?;
            let limit = if tok.is_empty() { 15 } else { tok.parse::<usize>().unwrap_or(15) }.clamp(3, 40);
            Some(RemoteCommand::History(limit))
        }
        "/compact" | "/压缩" => Some(RemoteCommand::Compact(rest.to_owned())),
        "/uncompact" | "/撤销压缩" if rest.is_empty() => Some(RemoteCommand::Uncompact),
        "/stop" | "/停止" if rest.is_empty() => Some(RemoteCommand::Stop),
        _ => None,
    }
}

/// 渠道会话名前缀：与历史默认命名一致（im-<平台>-<净化聊天键>），世代后缀 -gN。
pub(super) fn gateway_session_prefix(platform: PlatformId, chat_key: &str) -> String {
    format!("im-{}-{}", platform.as_str(), sanitize_session_key(chat_key))
}

pub(super) fn gateway_pointer_key(platform: PlatformId, chat_key: &str) -> String {
    format!("gwSession:{}:{chat_key}", platform.as_str())
}

/// 当前聊天生效的会话名：优先新指针，其次 QQ 历史指针（qqSession: 前缀），都没有则基础名。
pub(super) fn gateway_effective_session_name(platform: PlatformId, chat_key: &str) -> String {
    let prefix = gateway_session_prefix(platform, chat_key);
    let mut keys = vec![gateway_pointer_key(platform, chat_key)];
    if platform == PlatformId::Qq {
        keys.push(format!("qqSession:{chat_key}"));
    }
    if let Some(profile) = load_saved_platform_profile(platform) {
        for key in &keys {
            if let Some(saved) = profile.field(&[key.as_str()]) {
                let saved = saved.trim();
                if (saved == prefix || saved.starts_with(&format!("{prefix}-g")))
                    && saved.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    return saved.to_owned();
                }
            }
        }
    }
    prefix
}

fn gateway_persist_pointer(platform: PlatformId, chat_key: &str, name: &str) {
    persist_platform_field(platform, &gateway_pointer_key(platform, chat_key), name.to_owned());
    if platform == PlatformId::Qq {
        // 同步写旧键，兼容按 qqSession 读取的旧逻辑。
        persist_platform_field(platform, &format!("qqSession:{chat_key}"), name.to_owned());
    }
}

pub(super) fn gateway_generation_of(name: &str, prefix: &str) -> u64 {
    if name == prefix {
        return 1;
    }
    name.strip_prefix(&format!("{prefix}-g")).and_then(|rest| rest.parse().ok()).unwrap_or(1)
}

pub(super) struct GatewaySessionInfo {
    pub(super) name: String,
    pub(super) title: String,
    pub(super) updated_ms: u64,
}

pub(super) fn gateway_list_sessions(ctx: &ChannelRuntime, prefix: &str) -> Vec<GatewaySessionInfo> {
    let root = ctx.manager.default_workspace().join(".ziagent").join("sessions");
    let Ok(entries) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut out: Vec<GatewaySessionInfo> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != prefix && !name.starts_with(&format!("{prefix}-g")) {
            continue;
        }
        let path = entry.path();
        let (title, updated_ms) = match ziagent_harness::saved_session_meta(&path) {
            Some(m) => (
                if m.title.trim().is_empty() { name.clone() } else { m.title },
                m.updated_ms,
            ),
            None => {
                let ms = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                (name.clone(), ms)
            }
        };
        out.push(GatewaySessionInfo { name, title, updated_ms });
    }
    out.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    out
}

pub(super) fn format_gateway_history(items: &[DisplayItem], limit: usize) -> String {
    fn trunc(s: &str, max: usize) -> String {
        let mut out = String::new();
        for (i, ch) in s.chars().enumerate() {
            if i >= max {
                out.push('…');
                break;
            }
            out.push(ch);
        }
        out
    }
    let mut entries: Vec<String> = Vec::new();
    for item in items {
        match item {
            DisplayItem::User { text, attachments, .. } => {
                entries.push(format!("你：{}{}", trunc(text.trim(), 400), if attachments.is_empty() { "" } else { "（含附件）" }));
            }
            DisplayItem::Assistant { text, attachments, .. } if !text.trim().is_empty() => {
                entries.push(format!("助手：{}{}", trunc(text.trim(), 400), if attachments.is_empty() { "" } else { "（含附件）" }));
            }
            _ => {}
        }
    }
    if entries.is_empty() {
        return "还没有聊天记录。".to_owned();
    }
    let start = entries.len().saturating_sub(limit);
    entries[start..].join("\n")
}

pub(super) fn gateway_help_text(platform: PlatformId) -> String {
    let media_note = match platform {
        PlatformId::Wechat => "本渠道暂不支持收发附件；图片/文件请到桌面端处理。",
        _ => "直接发送图片、语音或文件，我会接收并处理；工具生成的文件也会自动发回这里。",
    };
    format!("远程会话指令（直接发送即可）：\n/status 查看模型与上下文状态\n/model 查看模型列表；/model 编号或名称 切换模型（仅当前会话）\n/effort 查看或设置思考强度（如 /effort high）\n/new 开启新会话；/sessions 会话列表；/resume 编号 切换会话；/history 查看聊天记录\n/compact 压缩上下文；/uncompact 撤销压缩；/context 上下文用量\n/stop 停止当前正在进行的任务\n{media_note}")
}

fn gateway_grouped_number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 远程回执里把上下文上限写成人读的短格式（如 `400K tokens` / `1.5M tokens`）。
pub(super) fn format_gateway_token_count(n: u64) -> String {
    if n >= 1_000_000 {
        if n % 1_000_000 == 0 {
            return format!("{}M tokens", n / 1_000_000);
        }
        if n % 100_000 == 0 {
            return format!("{:.1}M tokens", n as f64 / 1_000_000.0);
        }
    } else if n >= 1_000 && n % 1_000 == 0 {
        return format!("{}K tokens", n / 1_000);
    }
    format!("{} tokens", gateway_grouped_number(n))
}

/// 按当前模型在已配置供应商里反查（供应商名, 端点）。先精确匹配模型,
/// 再按 `vendor/id` 引用的 vendor 匹配；都匹配不上返回 None（回执里就不编造端点）。
pub(super) fn resolve_gateway_provider(
    snapshot: &crate::model_admin::ModelAdminSnapshot,
    model: Option<&str>,
    reference: Option<&str>,
) -> Option<(String, String)> {
    let ref_id = reference.and_then(|r| r.split_once('/')).map(|(_, id)| id);
    let mut candidates: Vec<String> = Vec::new();
    for raw in [model, reference, ref_id] {
        let Some(raw) = raw else { continue };
        let t = raw.trim().strip_prefix("configured/").unwrap_or(raw.trim());
        if !t.is_empty() && !candidates.iter().any(|c| c.eq_ignore_ascii_case(t)) {
            candidates.push(t.to_owned());
        }
    }
    let named = |name: &str, url: &str| (name.trim().to_owned(), url.trim().trim_end_matches('/').to_owned());
    for p in &snapshot.providers {
        for m in &p.models {
            let keys = [Some(m.id.as_str()), Some(m.request_id.as_str()), m.display_name.as_deref(), m.matched_model_id.as_deref()];
            if keys.iter().flatten().any(|k| candidates.iter().any(|c| c.eq_ignore_ascii_case(k.trim()))) {
                return Some(named(&p.name, &p.base_url));
            }
        }
    }
    if let Some((vendor, _)) = reference.and_then(|r| r.split_once('/')) {
        let vendor = vendor.trim();
        for p in &snapshot.providers {
            let hit = vendor.eq_ignore_ascii_case(p.name.trim())
                || vendor.eq_ignore_ascii_case(p.id.trim())
                || p.models.iter().any(|m| m.matched_provider.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(vendor)));
            if hit {
                return Some(named(&p.name, &p.base_url));
            }
        }
    }
    None
}

/// `/new` 回执：首行确认 + ◆ 条目式状态 + 下一步指引。
/// 状态取自新会话视图（按新会话解析的模型/上下文，不沿用旧会话的临时切换）；
/// 取不到的项直接省略，绝不凭空编造。旧会话忙碌时才额外提醒它会在旧会话继续。
pub(super) fn format_gateway_new_session(
    generation: u64,
    session: Option<&crate::protocol::SessionView>,
    snapshot: Option<&crate::model_admin::ModelAdminSnapshot>,
    old_busy: bool,
) -> String {
    let model_display = session
        .and_then(|s| {
            let m = s.model.trim();
            (!m.is_empty()).then(|| m.to_owned())
        })
        .or_else(|| session.and_then(|s| s.model_reference.clone()).filter(|s| !s.trim().is_empty()))
        .or_else(|| snapshot.and_then(|sn| {
            let d = sn.default_model.trim();
            (!d.is_empty()).then(|| d.to_owned())
        }));
    let resolved = snapshot.and_then(|sn| {
        resolve_gateway_provider(sn, model_display.as_deref(), session.and_then(|s| s.model_reference.as_deref()))
    });
    let reference_vendor = session
        .and_then(|s| s.model_reference.as_deref())
        .and_then(|r| r.split_once('/'))
        .map(|(v, _)| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let provider_name = resolved.as_ref().map(|(n, _)| n.clone()).or(reference_vendor);
    let endpoint = resolved.map(|(_, u)| u).filter(|u| !u.is_empty());

    let mut lines = vec![
        "✨ 新会话已开启，重新开始。".to_owned(),
        String::new(),
        format!("◆ 会话：第 {generation} 个会话"),
    ];
    if let Some(m) = &model_display {
        lines.push(format!("◆ 模型：{m}"));
    }
    if let Some(p) = &provider_name {
        lines.push(format!("◆ 供应商：{p}"));
    }
    if let Some(e) = &endpoint {
        lines.push(format!("◆ 端点：{e}"));
    }
    let limit = session
        .and_then(|s| s.context_limit)
        .filter(|&v| v > 0)
        .or_else(|| {
            snapshot.and_then(|sn| {
                let name = session
                    .and_then(|s| s.model_reference.as_deref())
                    .map(|r| r.strip_prefix("configured/").unwrap_or(r).trim())
                    .filter(|n| !n.is_empty());
                let per_model = name.and_then(|n| {
                    sn.providers
                        .iter()
                        .flat_map(|p| p.models.iter())
                        .find(|m| m.id == n || m.request_id == n)
                        .and_then(|m| m.context_length.or(m.builtin_context_length))
                });
                per_model
                    .map(u64::from)
                    .filter(|&v| v > 0)
                    .or_else(|| {
                        let d = u64::from(sn.default_context_window);
                        (d > 0).then_some(d)
                    })
            })
        });
    if let Some(limit) = limit {
        let suffix = match session.and_then(|s| s.context_tokens) {
            Some(used) if used > 0 => format!("（已用 {}）", gateway_grouped_number(used)),
            _ => "（全新会话）".to_owned(),
        };
        lines.push(format!("◆ 上下文：{}{suffix}", format_gateway_token_count(limit)));
    }
    if let Some(effort) = session.and_then(|s| s.effort.as_deref()).map(str::trim).filter(|v| !v.is_empty()) {
        lines.push(format!("◆ 思考强度：{effort}"));
    }
    if old_busy {
        lines.push("◆ 提醒：旧会话还有任务在进行，会在旧会话里继续完成，不受影响。".to_owned());
    }
    lines.push(String::new());
    lines.push("直接发消息即可开始新对话。".to_owned());
    lines.push("旧记录没有删除：/sessions 查看 · /resume 编号 切回".to_owned());
    lines.join("\n")
}

pub(super) fn format_gateway_status(session: &crate::protocol::SessionView, session_name: &str, detail: bool) -> String {
    let title = if session.session_title.trim().is_empty() { session_name } else { session.session_title.trim() };
    let mut lines = vec![format!("会话：{title}")];
    if session.busy {
        let active: Vec<String> = session
            .active_tools
            .iter()
            .filter_map(|item| match item {
                DisplayItem::Tool { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        lines.push(if active.is_empty() {
            "状态：正在生成回复".to_owned()
        } else {
            format!("状态：正在处理（调用 {}）", active.join("、"))
        });
    } else {
        lines.push("状态：空闲".to_owned());
    }
    lines.push(format!(
        "模型：{}{}",
        if session.model.is_empty() { "（未设置）" } else { &session.model },
        session.model_reference.as_deref().map(|r| format!("（{r}）")).unwrap_or_default()
    ));
    lines.push(match (session.context_tokens, session.context_limit) {
        (Some(used), Some(limit)) if limit > 0 => format!("上下文：已用 {used} / {limit} tokens（{}%）", used * 100 / limit),
        (Some(used), _) => format!("上下文：已用 {used} tokens"),
        _ => "上下文：暂无统计".to_owned(),
    });
    if detail {
        match &session.compaction {
            Some(c) => lines.push(format!(
                "自动压缩：{} · 摘要阈值 {}% · 保留最近 {}% · 已摘要 {} 次{}",
                if session.auto_compact { "开" } else { "关" },
                session.compaction_summary_percent,
                session.compaction_keep_percent,
                c.summaries,
                c.last_freed_tokens.map(|f| format!(" · 上次释放 {f} tokens")).unwrap_or_default()
            )),
            None => lines.push("自动压缩：开（引擎就绪）".to_owned()),
        }
        lines.push(format!(
            "思考强度：{}",
            session.effort_source.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("跟随模型默认")
        ));
    }
    lines.push(format!("累计 tokens：{}", session.session_tokens));
    lines.join("\n")
}

pub(super) fn format_gateway_model_list(snapshot: &crate::model_admin::ModelAdminSnapshot, current: &str) -> String {
    let mut lines = vec![format!("当前模型：{}", if current.trim().is_empty() { snapshot.default_model.as_str() } else { current })];
    lines.push("回复 /model 编号 或 /model 名称片段即可切换（仅当前远程会话）：".to_owned());
    let mut entries: Vec<(String, String)> = Vec::new();
    for p in &snapshot.providers {
        for m in &p.models {
            let label = m.display_name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| m.id.clone());
            entries.push((label, p.name.clone()));
        }
    }
    if entries.is_empty() {
        lines.push("（暂无可用模型，请先在桌面端配置供应商）".to_owned());
        return lines.join("\n");
    }
    let multi = snapshot.providers.len() > 1;
    for (i, (label, provider)) in entries.iter().take(15).enumerate() {
        lines.push(format!("{}. {}{}", i + 1, label, if multi { format!("（{provider}）") } else { String::new() }));
    }
    if entries.len() > 15 {
        lines.push(format!("…共 {} 个模型，可直接发送 /model 名称片段切换。", entries.len()));
    }
    lines.join("\n")
}

pub(super) fn resolve_gateway_model(snapshot: &crate::model_admin::ModelAdminSnapshot, sel: &str) -> Result<(String, String), String> {
    struct Cand {
        dispatch: String,
        label: String,
        id: String,
        request_id: String,
        display: String,
    }
    let mut cands: Vec<Cand> = Vec::new();
    for p in &snapshot.providers {
        for m in &p.models {
            let display = m.display_name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| m.id.clone());
            let dispatch = if m.request_id.trim().is_empty() { m.id.clone() } else { m.request_id.clone() };
            cands.push(Cand { dispatch, label: display.clone(), id: m.id.clone(), request_id: m.request_id.clone(), display });
        }
    }
    let sel_t = sel.trim();
    if let Ok(n) = sel_t.parse::<usize>() {
        if n >= 1
            && let Some(c) = cands.get(n - 1)
        {
            return Ok((c.dispatch.clone(), c.label.clone()));
        }
        return Err(format!("编号 {n} 超出范围，回复 /model 查看列表。"));
    }
    let lower = sel_t.to_ascii_lowercase();
    let mut hits: Vec<&Cand> = cands.iter().filter(|c| c.id.eq_ignore_ascii_case(sel_t) || c.request_id.eq_ignore_ascii_case(sel_t) || c.display.eq_ignore_ascii_case(sel_t)).collect();
    if hits.len() != 1 {
        hits = cands.iter().filter(|c| c.id.to_ascii_lowercase().contains(&lower) || c.request_id.to_ascii_lowercase().contains(&lower) || c.display.to_ascii_lowercase().contains(&lower)).collect();
    }
    match hits.len() {
        1 => Ok((hits[0].dispatch.clone(), hits[0].label.clone())),
        0 => Err(format!("没找到匹配“{sel_t}”的模型，回复 /model 查看列表。")),
        _ => Err(format!("“{sel_t}”匹配到多个模型：{}。请用编号或更精确的名称。", hits.iter().take(5).map(|c| c.label.clone()).collect::<Vec<_>>().join("、"))),
    }
}

impl ChannelRuntime {
    /// 按会话名打开（或创建）会话并订阅视图，供远程命令读取状态/下发命令。
    async fn open_session_named(&self, name: &str) -> Result<(String, watch::Receiver<Arc<crate::worker::View>>), String> {
        let summary = self
            .manager
            .open_or_attach(OpenSessionParams {
                workspace: None,
                name: Some(name.to_owned()),
                resume: None,
                session_dir: None,
                client: ClientProfile {
                    kind: self.platform.client_kind(&self.mode),
                    interactive: false,
                    supports_images: true,
                    sidebar_preview: false,
                    visual_components: false,
                    prompt_hint: None,
                    ..Default::default()
                },
                run_budget: None,
            })
            .await?;
        let views = self.manager.subscribe(&summary.session_id).await?;
        Ok((summary.session_id, views))
    }

    async fn open_gateway_view(&self, chat_key: &str) -> Result<(String, watch::Receiver<Arc<crate::worker::View>>), String> {
        let name = gateway_effective_session_name(self.platform, chat_key);
        self.open_session_named(&name).await
    }

    async fn gateway_dispatch(&self, session_id: &str, command: Command) -> Result<ziagent_harness::command_service::Reply, String> {
        let origin = EntrypointProfile::remote(self.platform.entrypoint_kind(&self.mode));
        let request = CommandRequest {
            request_id: Some(format!("gw-cmd-{}", uuid::Uuid::new_v4().simple())),
            command,
        };
        match self.manager.dispatch_from(session_id, Some(origin), request).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(failure)) => Err(failure.message),
            Err(e) => Err(e),
        }
    }

    /// 执行一条已解析的远程命令，返回给用户看的回复文本（错误也格式化为回复，禁止静默失败）。
    pub(super) async fn handle_remote_command(&self, chat_key: &str, cmd: RemoteCommand) -> String {
        use ziagent_harness::command_service::Reply;
        match cmd {
            RemoteCommand::Help => gateway_help_text(self.platform),
            RemoteCommand::Status | RemoteCommand::Context => {
                let detail = matches!(cmd, RemoteCommand::Context);
                match self.open_gateway_view(chat_key).await {
                    Ok((_, views)) => {
                        let name = gateway_effective_session_name(self.platform, chat_key);
                        format_gateway_status(&views.borrow().session, &name, detail)
                    }
                    Err(e) => format!("读取会话状态失败：{e}"),
                }
            }
            RemoteCommand::ModelList => {
                let snapshot = self.manager.model_admin_snapshot();
                let current = match self.open_gateway_view(chat_key).await {
                    Ok((_, views)) => views.borrow().session.model.clone(),
                    Err(_) => String::new(),
                };
                format_gateway_model_list(&snapshot, &current)
            }
            RemoteCommand::ModelProbe => match self.open_gateway_view(chat_key).await {
                Ok((sid, _)) => match self.gateway_dispatch(&sid, Command::ProbeModels).await {
                    Ok(Reply::Data(v)) => {
                        let ids: Vec<String> = v
                            .get("model_ids")
                            .and_then(|a| a.as_array())
                            .map(|arr| arr.iter().filter_map(|x| x.as_str().map(ToOwned::to_owned)).collect())
                            .unwrap_or_default();
                        if ids.is_empty() {
                            "未探测到可用模型。".to_owned()
                        } else {
                            let mut lines = vec!["探测到的可用模型（回复 /model 编号或名称切换）：".to_owned()];
                            for (i, id) in ids.iter().take(25).enumerate() {
                                lines.push(format!("{}. {id}", i + 1));
                            }
                            if ids.len() > 25 {
                                lines.push(format!("…共 {} 个，可用 /model 名称片段直接切换。", ids.len()));
                            }
                            lines.join("\n")
                        }
                    }
                    Ok(_) => "探测完成，但没有模型列表数据；可发送 /model 查看已配置模型。".to_owned(),
                    Err(e) => format!("模型探测失败：{e}"),
                },
                Err(e) => format!("打开会话失败：{e}"),
            },
            RemoteCommand::ModelSwitch(sel) => {
                let snapshot = self.manager.model_admin_snapshot();
                match resolve_gateway_model(&snapshot, &sel) {
                    Ok((dispatch_name, label)) => match self.open_gateway_view(chat_key).await {
                        Ok((sid, _)) => match self.gateway_dispatch(&sid, Command::Model { name: dispatch_name }).await {
                            Ok(_) => format!("已切换到模型 {label}（仅影响当前远程会话，不改变桌面端默认模型）。"),
                            Err(e) => format!("切换模型失败：{e}。任务进行中时模型不可切换，请等待完成或先 /stop。"),
                        },
                        Err(e) => format!("打开会话失败：{e}"),
                    },
                    Err(e) => e,
                }
            }
            RemoteCommand::Effort(None) => match self.open_gateway_view(chat_key).await {
                Ok((_, views)) => {
                    let cur = views.borrow().session.effort_source.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "跟随模型默认".to_owned());
                    format!("当前思考强度：{cur}\n发送 /effort low、/effort medium、/effort high、/effort max 切换，或 /effort default 恢复跟随默认（仅当前会话）。")
                }
                Err(e) => format!("读取会话失败：{e}"),
            },
            RemoteCommand::Effort(Some(v)) => match self.open_gateway_view(chat_key).await {
                Ok((sid, _)) => match self.gateway_dispatch(&sid, Command::Effort { value: v.clone() }).await {
                    Ok(_) => format!("已将思考强度切换为 {v}（仅当前远程会话）。"),
                    Err(e) => format!("切换思考强度失败：{e}。任务进行中时不可切换，请等待完成或先 /stop。"),
                },
                Err(e) => format!("打开会话失败：{e}"),
            },
            RemoteCommand::New => {
                let prefix = gateway_session_prefix(self.platform, chat_key);
                // 切换前 best-effort 记下旧会话是否忙碌（打不开就不提，不因此失败）。
                let old_busy = match self.open_gateway_view(chat_key).await {
                    Ok((_, views)) => views.borrow().session.busy,
                    Err(_) => false,
                };
                let sessions = gateway_list_sessions(self, &prefix);
                let next = sessions.iter().map(|s| gateway_generation_of(&s.name, &prefix)).max().unwrap_or(1) + 1;
                let new_name = format!("{prefix}-g{next}");
                gateway_persist_pointer(self.platform, chat_key, &new_name);
                // 打开新会话取真实状态：模型/上下文按新会话解析，不沿用旧会话的临时切换；失败则退回默认模型快照。
                let snapshot = self.manager.model_admin_snapshot();
                let new_view = match self.open_gateway_view(chat_key).await {
                    Ok((_, views)) => Some(views.borrow().session.clone()),
                    Err(_) => None,
                };
                format_gateway_new_session(next, new_view.as_ref(), Some(&snapshot), old_busy)
            }
            RemoteCommand::Sessions => {
                let prefix = gateway_session_prefix(self.platform, chat_key);
                let sessions = gateway_list_sessions(self, &prefix);
                if sessions.is_empty() {
                    "还没有历史会话记录。发送 /new 可以开启一个新会话。".to_owned()
                } else {
                    let current = gateway_effective_session_name(self.platform, chat_key);
                    let mut lines = vec!["你的历史会话（最新在前）：".to_owned()];
                    for (i, s) in sessions.iter().enumerate() {
                        lines.push(format!("{}. {}{} · {}", i + 1, s.title, if s.name == current { "（当前）" } else { "" }, qq_media::qq_format_ts(s.updated_ms)));
                    }
                    lines.push("回复 /resume 编号 可回到对应会话；/new 开一个新会话。".to_owned());
                    lines.join("\n")
                }
            }
            RemoteCommand::Resume(n_opt) => match n_opt {
                None => "用法：/resume 编号（先用 /sessions 查看编号）。".to_owned(),
                Some(n) => {
                    let prefix = gateway_session_prefix(self.platform, chat_key);
                    let sessions = gateway_list_sessions(self, &prefix);
                    match n.checked_sub(1).and_then(|idx| sessions.get(idx)) {
                        Some(s) => {
                            gateway_persist_pointer(self.platform, chat_key, &s.name);
                            format!("已切换到会话「{}」（{}）。之后的消息会记在这个会话里。", s.title, qq_media::qq_format_ts(s.updated_ms))
                        }
                        None => "这个编号不对。回复 /sessions 查看编号。".to_owned(),
                    }
                }
            },
            RemoteCommand::History(limit) => match self.open_gateway_view(chat_key).await {
                Ok((_, views)) => format_gateway_history(&views.borrow().session.items, limit),
                Err(e) => format!("读取历史失败：{e}"),
            },
            RemoteCommand::Compact(focus) => match self.open_gateway_view(chat_key).await {
                Err(e) => format!("打开会话失败：{e}"),
                Ok((sid, mut views)) => {
                    let (before_summaries, before_freed) = {
                        let v = views.borrow();
                        v.session.compaction.as_ref().map(|c| (c.summaries, c.last_freed_tokens)).unwrap_or((0, None))
                    };
                    match self.gateway_dispatch(&sid, Command::Compact { focus }).await {
                        Err(e) => format!("压缩失败：{e}。如果当前有任务在进行，请等待完成或先 /stop 再压缩。"),
                        Ok(_) => {
                            let deadline = Instant::now() + Duration::from_secs(150);
                            loop {
                                let (running, summaries, freed, error) = {
                                    let v = views.borrow();
                                    match &v.session.compaction {
                                        Some(c) => (c.status.to_ascii_lowercase().contains("run"), c.summaries, c.last_freed_tokens, c.error.clone()),
                                        None => (false, 0, None, None),
                                    }
                                };
                                let settled = summaries > before_summaries || (freed.is_some() && freed != before_freed);
                                if settled && !running {
                                    let v = views.borrow();
                                    let s = &v.session;
                                    let freed_text = s.compaction.as_ref().and_then(|c| c.last_freed_tokens).map(|f| format!("，释放约 {f} tokens")).unwrap_or_default();
                                    let usage = match (s.context_tokens, s.context_limit) {
                                        (Some(used), Some(limit)) if limit > 0 => format!("。当前上下文已用 {used} / {limit}（{}%）。", used * 100 / limit),
                                        _ => "。".to_owned(),
                                    };
                                    return format!("已压缩上下文{freed_text}{usage}");
                                }
                                if !running && summaries == before_summaries
                                    && let Some(err) = error.filter(|e| !e.trim().is_empty())
                                {
                                    return format!("压缩失败：{err}");
                                }
                                if Instant::now() >= deadline {
                                    return "压缩耗时较长，已在后台继续进行；稍后发送 /context 可查看最新状态。".to_owned();
                                }
                                let _ = tokio::time::timeout(Duration::from_secs(2), views.changed()).await;
                            }
                        }
                    }
                }
            },
            RemoteCommand::Uncompact => match self.open_gateway_view(chat_key).await {
                Ok((sid, _)) => match self.gateway_dispatch(&sid, Command::Uncompact).await {
                    Ok(_) => "已撤销最近一次上下文压缩。".to_owned(),
                    Err(e) => format!("撤销压缩失败：{e}"),
                },
                Err(e) => format!("打开会话失败：{e}"),
            },
            RemoteCommand::Stop => match self.open_gateway_view(chat_key).await {
                Ok((sid, views)) => {
                    if !views.borrow().session.busy {
                        "当前没有正在进行的任务。".to_owned()
                    } else {
                        match self.gateway_dispatch(&sid, Command::Cancel).await {
                            Ok(Reply::Data(v)) if v.get("cancelled").and_then(|x| x.as_bool()) == Some(true) => "已停止当前任务。".to_owned(),
                            Ok(_) => "已发送停止指令。".to_owned(),
                            Err(e) => format!("停止失败：{e}"),
                        }
                    }
                }
                Err(e) => format!("打开会话失败：{e}"),
            },
        }
    }
}

#[cfg(test)]
mod remote_command_tests {
    use super::*;

    #[test]
    fn parses_core_commands() {
        assert_eq!(parse_remote_command("/help", false), Some(RemoteCommand::Help));
        assert_eq!(parse_remote_command("/状态", false), Some(RemoteCommand::Status));
        assert_eq!(parse_remote_command("/model", false), Some(RemoteCommand::ModelList));
        assert_eq!(parse_remote_command("/model 3", false), Some(RemoteCommand::ModelSwitch("3".into())));
        assert_eq!(parse_remote_command("/model gpt-5", false), Some(RemoteCommand::ModelSwitch("gpt-5".into())));
        assert_eq!(parse_remote_command("/model probe", false), Some(RemoteCommand::ModelProbe));
        assert_eq!(parse_remote_command("/effort high", false), Some(RemoteCommand::Effort(Some("high".into()))));
        assert_eq!(parse_remote_command("/effort", false), Some(RemoteCommand::Effort(None)));
        assert_eq!(parse_remote_command("/切换 2", false), Some(RemoteCommand::Resume(Some(2))));
        assert_eq!(parse_remote_command("/切换 abc", false), Some(RemoteCommand::Resume(None)));
        assert_eq!(parse_remote_command("/历史 20", false), Some(RemoteCommand::History(20)));
        assert_eq!(parse_remote_command("/历史", false), Some(RemoteCommand::History(15)));
        assert_eq!(parse_remote_command("/compact 把前面总结一下", false), Some(RemoteCommand::Compact("把前面总结一下".into())));
        assert_eq!(parse_remote_command("/new", false), Some(RemoteCommand::New));
        assert_eq!(parse_remote_command("/stop", false), Some(RemoteCommand::Stop));
    }

    #[test]
    fn non_commands_fall_through() {
        // 可叠加策略前缀带正文：绝不能被网关拦截
        assert_eq!(parse_remote_command("/swarm 帮我拆任务并行做", false), None);
        assert_eq!(parse_remote_command("/plan 先看代码", false), None);
        assert_eq!(parse_remote_command("/effort high 帮我看看这段代码", false), None);
        assert_eq!(parse_remote_command("/model gpt 5", false), None);
        // 带随行媒体时不拦截
        assert_eq!(parse_remote_command("/new", true), None);
        // 非行首斜杠只是普通文本
        assert_eq!(parse_remote_command("你好 /model", false), None);
        assert_eq!(parse_remote_command("普通消息", false), None);
        assert_eq!(parse_remote_command("/unknown", false), None);
    }

    fn test_snapshot() -> crate::model_admin::ModelAdminSnapshot {
        use crate::model_admin::{AdminModelItem, ModelAdminSnapshot, ModelProviderSummary};
        ModelAdminSnapshot {
            default_model: "gemini-4-hydrogen-xhigh".to_owned(),
            default_context_window: 400_000,
            compaction_summary_percent: 90,
            compaction_keep_percent: 5,
            global_effort: None,
            image_model: None,
            models_dev_count: 0,
            models_dev_cached: false,
            providers: vec![ModelProviderSummary {
                id: "custom".to_owned(),
                name: "custom".to_owned(),
                base_url: "http://127.0.0.1:8317/v1".to_owned(),
                protocol: ziagent_provider::Protocol::OpenaiChat,
                has_api_key: false,
                api_key_source: String::new(),
                enabled: true,
                api_key_hint: None,
                api_key: None,
                fetch_status: "idle".to_owned(),
                fetch_latency_ms: None,
                fetch_error: None,
                fetched_models: Vec::new(),
                models: vec![AdminModelItem {
                    id: "gemini-4-hydrogen-xhigh".to_owned(),
                    provider_id: "custom".to_owned(),
                    request_id: "gemini-4-hydrogen-xhigh".to_owned(),
                    display_name: None,
                    context_length: Some(400_000),
                    max_output_tokens: None,
                    matched_model_id: None,
                    matched_provider: None,
                    builtin_context_length: None,
                    builtin_max_output_tokens: None,
                    image_input: None,
                    audio_input: None,
                    video_input: None,
                    pdf_input: None,
                    supports_image: true,
                    supports_audio: false,
                    supports_video: false,
                    supports_pdf: true,
                    pricing: None,
                    builtin_pricing: None,
                }],
            }],
        }
    }

    #[test]
    fn new_session_reply_is_structured_and_truthful() {
        let snapshot = test_snapshot();
        let mut session = crate::protocol::SessionView::default();
        session.model = "gemini-4-hydrogen-xhigh".to_owned();
        session.context_limit = Some(400_000);
        let text = format_gateway_new_session(4, Some(&session), Some(&snapshot), true);
        assert!(text.starts_with("✨ 新会话已开启，重新开始。"), "{text}");
        assert!(text.contains("◆ 会话：第 4 个会话"), "{text}");
        assert!(text.contains("◆ 模型：gemini-4-hydrogen-xhigh"), "{text}");
        assert!(text.contains("◆ 供应商：custom"), "{text}");
        assert!(text.contains("◆ 端点：http://127.0.0.1:8317/v1"), "{text}");
        assert!(text.contains("◆ 上下文：400K tokens（全新会话）"), "{text}");
        assert!(text.contains("◆ 提醒：旧会话还有任务在进行"), "{text}");
        assert!(text.contains("直接发消息即可开始新对话。"), "{text}");
        assert!(text.contains("/sessions 查看 · /resume 编号 切回"), "{text}");
        // 取不到状态时只留骨架行，不编造模型/提醒。
        let idle = format_gateway_new_session(2, None, None, false);
        assert!(idle.contains("◆ 会话：第 2 个会话"), "{idle}");
        assert!(!idle.contains("提醒"), "{idle}");
        assert!(!idle.contains("◆ 模型："), "{idle}");
    }

    #[test]
    fn token_count_formatting() {
        assert_eq!(format_gateway_token_count(400_000), "400K tokens");
        assert_eq!(format_gateway_token_count(1_000_000), "1M tokens");
        assert_eq!(format_gateway_token_count(1_500_000), "1.5M tokens");
        assert_eq!(format_gateway_token_count(32_768), "32,768 tokens");
        assert_eq!(format_gateway_token_count(999), "999 tokens");
    }

    #[test]
    fn generation_parsing() {
        let prefix = "im-qq-users_ABC";
        assert_eq!(gateway_generation_of(prefix, prefix), 1);
        assert_eq!(gateway_generation_of("im-qq-users_ABC-g3", prefix), 3);
        assert_eq!(gateway_generation_of("im-qq-users_ABC-gx", prefix), 1);
        assert_eq!(gateway_session_prefix(PlatformId::Telegram, "12345"), "im-telegram-12345");
    }
}

#[cfg(test)]
mod auto_connect_tests {
    use super::*;

    fn cfg(fields: &[(&str, &str)], enabled: Option<bool>) -> PlatformConfig {
        PlatformConfig {
            fields: fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn legacy_saved_credentials_auto_connect() {
        let qq = cfg(&[("appId", "1"), ("secret", "s")], None);
        assert!(qq.should_auto_connect(PlatformId::Qq));
        let tg = cfg(&[("botToken", "t")], Some(true));
        assert!(tg.should_auto_connect(PlatformId::Telegram));
    }

    #[test]
    fn explicitly_disconnected_stays_dormant() {
        let qq = cfg(&[("appId", "1"), ("secret", "s")], Some(false));
        assert!(!qq.should_auto_connect(PlatformId::Qq));
    }

    #[test]
    fn missing_credentials_never_auto_connect() {
        assert!(!cfg(&[], None).should_auto_connect(PlatformId::Telegram));
        assert!(!cfg(&[], Some(true)).should_auto_connect(PlatformId::Discord));
        let partial = cfg(&[("appId", "1")], None);
        assert!(!partial.should_auto_connect(PlatformId::Feishu));
    }

    #[test]
    fn wechat_personal_token_auto_connects() {
        let wx = cfg(&[("token", "tok")], None);
        assert!(wx.should_auto_connect(PlatformId::Wechat));
    }
}

