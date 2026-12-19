//! 普通页面主动发送桥：把文本/本地文件发到远程聊天（QQ/Telegram/Discord/飞书/个人微信）。
//! 收件人解析顺序：已有网关会话名/聊天键 → 直接地址（QQ users:<openid> 等，无需先有会话）→
//! 渠道内唯一已有聊天 → 配置档案 defaultTarget；list_targets 同时收录配置档案里网关记录过的
//! 聊天（gwSession/qqSession/ctx/allowList），会话目录被回收不丢失可达目标。
//! 每份文件单独回执成败，失败不静默。微信个人渠道仅文本可用（需最近对话留下的上下文令牌），
//! 附件发送明确回执不支持——详见 docs/adr/ADR-010。
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futures::future::BoxFuture;
use serde_json::{Value, json};
use ziagent_harness::im_tool::{ImSendAction, ImSendArgs, ImSendHandler};

use super::channels;
use super::codec::{load_all_saved_profiles, load_saved_platform_profile};
use super::qq_media::qq_send_one_media;
use super::{PlatformConfig, PlatformId};
use crate::protocol::DisplayAttachment;

#[derive(Clone)]
pub struct ImSendBridgeImpl {
    workspace: PathBuf,
    /// invoke 的 Send 路径开始时惰性构建（先确保 TLS 提供者，失败回结构化错误而非 panic）。
    http: Option<reqwest::Client>,
}

impl ImSendBridgeImpl {
    pub fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            http: None,
        }
    }

    fn http(&self) -> &reqwest::Client {
        // 仅 Send 路径在 invoke 内构建后调用，此处为内部不变式。
        self.http.as_ref().expect("invoke 已初始化 HTTP 客户端")
    }

    fn sessions_root(&self) -> PathBuf {
        self.workspace.join(".ziagent").join("sessions")
    }

    fn list_targets(&self, platform: Option<PlatformId>) -> Vec<TargetInfo> {
        let root = self.sessions_root();
        let Ok(rd) = std::fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut by_key: HashMap<(String, String), TargetInfo> = HashMap::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((plat, chat_rest)) = parse_gateway_session_name(&name) else {
                continue;
            };
            if platform.is_some_and(|p| p != plat) {
                continue;
            }
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let meta = ziagent_harness::saved_session_meta(&path);
            let (title, updated_ms) = match &meta {
                Some(m) => (
                    if m.title.trim().is_empty() {
                        name.clone()
                    } else {
                        m.title.clone()
                    },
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
            let key = (plat.as_str().to_owned(), chat_rest.clone());
            let cand = TargetInfo {
                platform: plat,
                chat_rest,
                session_name: name,
                title,
                updated_ms,
                direct: false,
            };
            match by_key.get(&key) {
                Some(old) if old.updated_ms >= cand.updated_ms => {}
                _ => {
                    by_key.insert(key, cand);
                }
            }
        }
        // 配置档案里网关记录过的聊天（gwSession/qqSession/ctx 映射与 allowList）同样是可发目标：
        // 会话目录被回收后不应连带丢失可达聊天（通道已配置却显示 has_target=false 的根因）。
        for (plat_name, cfg) in load_all_saved_profiles() {
            let Some(plat) = PlatformId::parse(&plat_name) else {
                continue;
            };
            if platform.is_some_and(|p| p != plat) {
                continue;
            }
            let mut push_profile = |chat_rest: String, session_name: String| {
                let key = (plat.as_str().to_owned(), chat_rest.clone());
                if !by_key.contains_key(&key) {
                    by_key.insert(
                        key,
                        TargetInfo {
                            platform: plat,
                            title: session_name.clone(),
                            chat_rest,
                            session_name,
                            updated_ms: 0,
                            direct: false,
                        },
                    );
                }
            };
            for (field_key, field_val) in &cfg.fields {
                if let Some(rest) = profile_chat_rest(plat, field_key) {
                    let session_name = if field_val.starts_with("im-") {
                        field_val.clone()
                    } else {
                        format!("im-{}-{}", plat.as_str(), rest)
                    };
                    push_profile(rest, session_name);
                }
            }
            if let Some(list) = cfg.fields.get("allowList") {
                for item in list.split(',') {
                    let item = item.trim();
                    if item.is_empty() {
                        continue;
                    }
                    // 直接地址形态优先（Telegram/Discord 数字号、飞书 ou_/oc_、微信 @im.wechat）；
                    // QQ 允许列表存裸 openid 时回退补 users_ 前缀；微信存原始 to_user 时补 _im_wechat 后缀。
                    let rest = match parse_direct_target(plat, item) {
                        Some(direct) => direct.chat_rest,
                        None => match plat {
                            PlatformId::Qq => {
                                let normalized = item.replace(':', "_");
                                if normalized.starts_with("users_")
                                    || normalized.starts_with("groups_")
                                    || normalized.starts_with("channels_")
                                {
                                    normalized
                                } else {
                                    format!("users_{normalized}")
                                }
                            }
                            PlatformId::Wechat => match item.strip_suffix("@im.wechat") {
                                Some(prefix) => format!("{prefix}_im_wechat"),
                                None => item.to_owned(),
                            },
                            _ => continue,
                        },
                    };
                    let session_name = format!("im-{}-{}", plat.as_str(), rest);
                    push_profile(rest, session_name);
                }
            }
        }
        let mut out: Vec<TargetInfo> = by_key.into_values().collect();
        out.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
        out
    }

    fn resolve_target(&self, platform: PlatformId, raw: &str) -> Result<TargetInfo, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(
                "send 需要 target：用 list_targets 查看已有聊天按会话名发送，或填写直接地址（如 QQ users:<openid>），或在渠道配置中设置 defaultTarget。".into(),
            );
        }
        for cand in self.list_targets(Some(platform)) {
            if cand.session_name == raw || cand.chat_rest == raw {
                return Ok(cand);
            }
            if platform == PlatformId::Qq
                && let Some((scope, target_id)) = cand.chat_rest.split_once('_')
                && format!("{scope}:{target_id}") == raw
            {
                return Ok(cand);
            }
        }
        Err(format!(
            "未找到目标远程聊天「{raw}」：请先用 list_targets 查看已有聊天并使用其会话名发送，或改用直接地址（如 QQ users:<openid>、groups:<群id>）。"
        ))
    }

    async fn send(&self, args: &ImSendArgs) -> Result<Value, String> {
        let platform = args
            .platform
            .as_deref()
            .and_then(PlatformId::parse)
            .ok_or("send 需要 platform（qq/wechat/feishu/telegram/discord）")?;
        if platform == PlatformId::Mobile {
            return Err("mobile 不是可主动发送的远程渠道。".into());
        }
        let cfg = load_saved_platform_profile(platform)
            .filter(|c| {
                c.enabled != Some(false) && super::codec::platform_has_credentials(platform, c)
            })
            .ok_or_else(|| format!("{} 渠道尚未配置或已停用，无法发送。", platform.as_str()))?;
        let raw_target = args.target.as_deref().unwrap_or("").trim();
        // 收件人解析：已有会话名/聊天键 → 直接地址（无需先有会话）→ 渠道内唯一已有聊天 →
        // 配置档案 defaultTarget。远程通道可用不依赖会话目录存活。
        let target = if !raw_target.is_empty() {
            match self.resolve_target(platform, raw_target) {
                Ok(t) => t,
                Err(_) => parse_direct_target(platform, raw_target).ok_or_else(|| {
                    format!(
                        "未找到目标「{raw_target}」：请先用 list_targets 查看已有聊天，或使用直接地址发送（QQ users:<openid>/groups:<群id>、Telegram 数字 chat_id、Discord 数字 id、飞书 ou_/oc_ 开头的 id）。"
                    )
                })?,
            }
        } else {
            let mut existing = self.list_targets(Some(platform));
            if existing.len() == 1 {
                existing.pop().expect("len==1")
            } else if let Some(def) = cfg
                .field(&["defaultTarget", "default_target"])
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                parse_direct_target(platform, &def).ok_or_else(|| {
                    format!("配置档案 defaultTarget「{def}」不是有效的直接地址，请填写 QQ users:<openid> 等形式。")
                })?
            } else {
                return Err(format!(
                    "{} 渠道有 {} 个已有聊天且未配置 defaultTarget：请指定 target（先用 list_targets 查看，或直接地址如 users:<openid>）。",
                    platform.as_str(),
                    existing.len()
                ));
            }
        };
        let text = args
            .message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let files: Vec<String> = args.files.clone().unwrap_or_default();
        if text.is_none() && files.is_empty() {
            return Err("send 至少需要 message 或 files 之一。".into());
        }
        let attachments: Vec<(String, DisplayAttachment)> = files
            .iter()
            .map(|f| (f.clone(), attachment_for_path(f)))
            .collect();

        let mut file_results: Vec<Value> = Vec::new();
        let mut platform_message_id: Option<String> = None;
        let text_sent = match text {
            Some(t) => {
                platform_message_id = self.send_text(platform, &cfg, &target, t).await?;
                true
            }
            None => false,
        };
        for (path_str, att) in &attachments {
            match self.send_one_file(platform, &cfg, &target, att).await {
                Ok(()) => file_results.push(json!({ "path": path_str, "ok": true })),
                Err(e) => file_results.push(json!({ "path": path_str, "ok": false, "error": e })),
            }
        }
        let all_ok = file_results
            .iter()
            .all(|r| r.get("ok").and_then(Value::as_bool) == Some(true));
        Ok(json!({
            "ok": all_ok,
            "platform": platform.as_str(),
            "target": target.chat_rest,
            "direct": target.direct,
            "session": target.session_name,
            "text_sent": text_sent,
            "files": file_results,
            "delivery": if all_ok { "gateway_accepted" } else { "partial_or_failed" },
            "receipt": "no_end_to_end_ack: ok means the gateway/channel API accepted the send, not that the user's device received or read it.",
            "is_test_target": is_im_test_target(&target.session_name, &target.chat_rest),
            "platform_message_id": platform_message_id,
        }))
    }

    async fn send_text(
        &self,
        platform: PlatformId,
        cfg: &PlatformConfig,
        target: &TargetInfo,
        text: &str,
    ) -> Result<Option<String>, String> {
        match platform {
            PlatformId::Qq => {
                let (scope, target_id) = qq_scope_target(&target.chat_rest)?;
                let token = qq_token(self.http(), cfg).await?;
                let plain = super::codec::markdown_to_qq_plain(text);
                for (i, chunk) in super::chunk_markdown_safe(&plain, 3000)
                    .into_iter()
                    .enumerate()
                {
                    channels::qq_reply(
                        self.http(),
                        &token,
                        scope,
                        target_id,
                        "",
                        &chunk,
                        (i + 1) as u32,
                    )
                    .await
                    .map_err(|e| {
                        format!("QQ 文本发送失败（主动消息可能受平台频控/资格限制）：{e}")
                    })?;
                }
                Ok(None)
            }
            PlatformId::Telegram => {
                let token = cfg
                    .field(&["botToken", "bot_token"])
                    .ok_or("Telegram 缺少 Bot Token")?;
                let chat_id: i64 = target.chat_rest.parse().map_err(|_| {
                    format!(
                        "目标「{}」不是有效的 Telegram 聊天，请用 list_targets 的会话名发送。",
                        target.chat_rest
                    )
                })?;
                let base = format!("https://api.telegram.org/bot{token}");
                let mid = channels::tg_send(self.http(), &base, chat_id, text)
                    .await
                    .map_err(|e| format!("Telegram 文本发送失败：{e}"))?;
                Ok(Some(mid.to_string()))
            }
            PlatformId::Discord => {
                let token = cfg
                    .field(&["botToken", "bot_token"])
                    .ok_or("Discord 缺少 Bot Token")?;
                let mid = channels::discord_send(self.http(), &token, &target.chat_rest, text)
                    .await
                    .map_err(|e| format!("Discord 文本发送失败：{e}"))?;
                Ok(Some(mid))
            }
            PlatformId::Feishu => {
                let token = feishu_token(self.http(), cfg).await?;
                let base = channels::feishu_open_base(cfg);
                let mid = channels::feishu_send_card(self.http(), base, &token, &target.chat_rest, text)
                    .await
                    .map_err(|e| format!("飞书文本发送失败：{e}"))?;
                Ok(Some(mid))
            }
            PlatformId::Wechat => {
                let (base, token, to_user, ctx_tok) = wechat_context(cfg, &target.chat_rest)?;
                channels::ilink_send(self.http(), &base, &token, &to_user, &ctx_tok, text)
                    .await
                    .map_err(|e| format!("微信文本发送失败：{e}"))?;
                Ok(None)
            }
            PlatformId::Mobile => Err("mobile 不是可主动发送的远程渠道。".into()),
        }
    }

    async fn send_one_file(
        &self,
        platform: PlatformId,
        cfg: &PlatformConfig,
        target: &TargetInfo,
        att: &DisplayAttachment,
    ) -> Result<(), String> {
        let path_str = att.uri.clone().unwrap_or_default();
        if !Path::new(&path_str).is_file() {
            return Err(format!("本地文件不存在或不可读：{path_str}"));
        }
        match platform {
            PlatformId::Qq => {
                let (scope, target_id) = qq_scope_target(&target.chat_rest)?;
                let token = qq_token(self.http(), cfg).await?;
                qq_send_one_media(self.http(), &token, scope, target_id, "", att, 1, None).await
            }
            PlatformId::Telegram => {
                let token = cfg
                    .field(&["botToken", "bot_token"])
                    .ok_or("Telegram 缺少 Bot Token")?;
                let chat_id: i64 = target.chat_rest.parse().map_err(|_| {
                    format!("目标「{}」不是有效的 Telegram 聊天。", target.chat_rest)
                })?;
                let base = format!("https://api.telegram.org/bot{token}");
                channels::tg_send_one(self.http(), &base, chat_id, att, None).await
            }
            PlatformId::Discord => {
                let token = cfg
                    .field(&["botToken", "bot_token"])
                    .ok_or("Discord 缺少 Bot Token")?;
                channels::discord_send_one(self.http(), &token, &target.chat_rest, att, None).await
            }
            PlatformId::Feishu => {
                let token = feishu_token(self.http(), cfg).await?;
                let base = channels::feishu_open_base(cfg);
                channels::feishu_send_one(self.http(), base, &token, &target.chat_rest, att, None)
                    .await
            }
            PlatformId::Wechat => {
                Err("个人微信渠道暂不支持发送附件（图片/文件请到桌面端处理）。".into())
            }
            PlatformId::Mobile => Err("mobile 不是可主动发送的远程渠道。".into()),
        }
    }
}

pub struct TargetInfo {
    pub platform: PlatformId,
    /// 会话名中的聊天键净化段（不含世代后缀 -gN）。
    pub chat_rest: String,
    pub session_name: String,
    pub title: String,
    pub updated_ms: u64,
    /// 直接地址寻址（无对应网关会话目录）。
    pub direct: bool,
}

/// 解析网关会话名 `im-<渠道>-<聊天键净化段>[-gN]`；世代后缀需为纯数字才剥离。
fn parse_gateway_session_name(name: &str) -> Option<(PlatformId, String)> {
    let rest = name.strip_prefix("im-")?;
    let (plat_str, tail) = rest.split_once('-')?;
    let platform = PlatformId::ALL
        .into_iter()
        .find(|p| p.as_str() == plat_str && *p != PlatformId::Mobile)?;
    let chat = match tail.rfind("-g") {
        Some(idx)
            if !tail[idx + 2..].is_empty()
                && tail[idx + 2..].chars().all(|c| c.is_ascii_digit()) =>
        {
            &tail[..idx]
        }
        _ => tail,
    };
    if chat.is_empty() {
        None
    } else {
        Some((platform, chat.to_owned()))
    }
}

/// 直接寻址（无需已有会话）：QQ `users:<openid>`/`groups:<id>`（`:` 或 `_` 分隔皆可）、
/// Telegram 数字 chat_id、Discord 数字 id、飞书 ou_/oc_ 等 id、微信 `<id>@im.wechat`。
/// 形状校验严格：不对一律 None，由调用方回到会话名/默认接收人路径，绝不捏造收件人。
fn parse_direct_target(platform: PlatformId, raw: &str) -> Option<TargetInfo> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let chat_rest: String = match platform {
        PlatformId::Qq => {
            let normalized = raw.replace(':', "_");
            let (scope, id) = normalized.split_once('_')?;
            if !matches!(scope, "users" | "groups" | "channels")
                || id.is_empty()
                || id.len() > 128
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return None;
            }
            normalized
        }
        PlatformId::Telegram => raw.parse::<i64>().ok()?.to_string(),
        PlatformId::Discord => {
            if raw.len() < 5 || raw.len() > 32 || !raw.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            raw.to_owned()
        }
        PlatformId::Feishu => {
            if raw.len() < 8
                || raw.contains(char::is_whitespace)
                || !raw
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return None;
            }
            raw.to_owned()
        }
        PlatformId::Wechat => match raw.strip_suffix("@im.wechat") {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}_im_wechat"),
            _ => return None,
        },
        PlatformId::Mobile => return None,
    };
    Some(TargetInfo {
        platform,
        session_name: format!("im-{}-{}", platform.as_str(), chat_rest),
        chat_rest,
        title: "direct".to_owned(),
        updated_ms: 0,
        direct: true,
    })
}

/// 配置档案字段键 → 聊天键净化段：`gwSession:<渠道>:<聊天键>` / `qqSession:<聊天键>` / `ctx:<段>`。
fn profile_chat_rest(platform: PlatformId, field_key: &str) -> Option<String> {
    let raw = field_key
        .strip_prefix("gwSession:")
        .or_else(|| field_key.strip_prefix("qqSession:"))
        .or_else(|| field_key.strip_prefix("ctx:"))?;
    let raw = match platform {
        PlatformId::Qq => raw.strip_prefix("qq:").unwrap_or(raw),
        PlatformId::Wechat => raw.strip_prefix("wechat:").unwrap_or(raw),
        _ => raw,
    };
    match platform {
        PlatformId::Qq => {
            let normalized = raw.replace(':', "_");
            let (scope, id) = normalized.split_once('_')?;
            if matches!(scope, "users" | "groups" | "channels") && !id.is_empty() {
                Some(normalized)
            } else {
                None
            }
        }
        PlatformId::Wechat => Some(match raw.strip_suffix("@im.wechat") {
            Some(prefix) => format!("{prefix}_im_wechat"),
            None => raw.to_owned(),
        }),
        _ => {
            let r = raw.trim();
            if r.is_empty() {
                None
            } else {
                Some(r.to_owned())
            }
        }
    }
}

/// QQ 聊天键净化段形如 `<scope>_<target>`（scope=users/groups，原分隔符 ':' 已净化为 '_'）。
fn qq_scope_target(rest: &str) -> Result<(&str, &str), String> {
    match rest.split_once('_') {
        Some((scope, target))
            if !target.is_empty() && matches!(scope, "users" | "groups" | "channels") =>
        {
            Ok((scope, target))
        }
        _ => Err(format!(
            "目标「{rest}」无法解析为 QQ 单聊/群聊，请用 list_targets 的会话名发送。"
        )),
    }
}

/// 与网关 acquire_http 同款：先确保 TLS 提供者再构建客户端，失败回可读错误（禁止 panic）。
fn build_http() -> Result<reqwest::Client, String> {
    ziagent_provider::ensure_tls_provider();
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))
}

async fn qq_token(http: &reqwest::Client, cfg: &PlatformConfig) -> Result<String, String> {
    let app_id = cfg.field(&["appId", "app_id"]).ok_or("QQ 缺少 App ID")?;
    let secret = cfg
        .field(&["secret", "appSecret", "app_secret"])
        .ok_or("QQ 缺少 App Secret")?;
    channels::fetch_qq_access_token(http, &app_id, &secret)
        .await
        .map(|(token, _expires)| token)
}

async fn feishu_token(http: &reqwest::Client, cfg: &PlatformConfig) -> Result<String, String> {
    let app_id = cfg.field(&["appId", "app_id"]).ok_or("飞书缺少 App ID")?;
    let secret = cfg
        .field(&["appSecret", "app_secret"])
        .ok_or("飞书缺少 App Secret")?;
    channels::feishu_tenant_token(http, channels::feishu_open_base(cfg), &app_id, &secret).await
}

/// 个人微信主动发送上下文：入站时按净化后的发送者标识保存了最近的 context_token。
/// 企业微信走另一条协议，不在此支持。
fn wechat_context(
    cfg: &PlatformConfig,
    chat_rest: &str,
) -> Result<(String, String, String, String), String> {
    let mode = cfg.mode.to_ascii_lowercase();
    if cfg.mode.contains("企业微信") || mode.contains("wecom") {
        return Err("企业微信渠道暂不支持从普通页面主动发送，请在企业微信会话内回复。".into());
    }
    let token = cfg
        .field(&["token"])
        .ok_or("微信（iLink）缺少登录令牌，请先扫码连接。")?;
    let ctx_tok = cfg.field(&[&format!("ctx:{chat_rest}")]).ok_or(
        "尚未收到该联系人的微信消息，缺少主动发送所需的会话上下文；请先让对方在微信里发一条消息。",
    )?;
    let to_user = match chat_rest.strip_suffix("_im_wechat") {
        Some(prefix) => format!("{prefix}@im.wechat"),
        None => chat_rest.to_owned(),
    };
    Ok((channels::ilink_base_url(cfg), token, to_user, ctx_tok))
}

fn attachment_for_path(path_str: &str) -> DisplayAttachment {
    let path = Path::new(path_str);
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".to_owned());
    let ext = filename
        .rsplit('.')
        .next()
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let kind = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" => "image",
        "mp4" | "mov" | "mkv" | "webm" | "avi" => "video",
        "mp3" | "wav" | "ogg" | "opus" | "flac" | "m4a" | "aac" => "audio",
        _ => "file",
    };
    DisplayAttachment {
        kind: kind.to_owned(),
        media_type: None,
        uri: Some(path_str.to_owned()),
        title: Some(filename),
        size_bytes: None,
        artifact: None,
    }
}

fn im_test_targets() -> Vec<String> {
    std::env::var("ZIAGENT_IM_TEST_TARGETS")
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn is_im_test_target(session_name: &str, chat_rest: &str) -> bool {
    im_test_targets()
        .iter()
        .any(|m| m == session_name || m == chat_rest)
}

impl ImSendHandler for ImSendBridgeImpl {
    fn invoke(&self, args: ImSendArgs) -> BoxFuture<'static, Result<Value, String>> {
        let mut this = self.clone();
        Box::pin(async move {
            match args.action {
                ImSendAction::ListTargets => {
                    let platform = match args.platform.as_deref() {
                        Some(p) => Some(PlatformId::parse(p).ok_or_else(|| {
                            format!("未知渠道「{p}」（qq/wechat/feishu/telegram/discord）")
                        })?),
                        None => None,
                    };
                    let infos = this.list_targets(platform);
                    let targets: Vec<Value> = infos
                        .iter()
                        .map(|t| {
                            json!({
                                "platform": t.platform.as_str(),
                                "session": t.session_name,
                                "chat": t.chat_rest,
                                "title": t.title,
                                "updated_ms": t.updated_ms,
                                "is_test_target": is_im_test_target(&t.session_name, &t.chat_rest),
                            })
                        })
                        .collect();
                    // v16: 脱敏渠道概览——已配置平台/启用意愿/有无现存聊天，绝不回配置字段值；
                    // 填补「WeChat enabled 却无目标」在模型侧不可观测的缺口。
                    let mut channels: Vec<Value> = load_all_saved_profiles()
                        .iter()
                        .map(|(plat, cfg)| {
                            json!({
                                "platform": plat,
                                "enabled": cfg.enabled.unwrap_or(true),
                                "has_target": infos.iter().any(|t| t.platform.as_str() == plat.as_str()),
                                "direct_send": matches!(plat.as_str(), "qq" | "telegram" | "discord" | "feishu" | "wechat"),
                            })
                        })
                        .collect();
                    channels.sort_by(|a, b| {
                        a.get("platform")
                            .and_then(Value::as_str)
                            .cmp(&b.get("platform").and_then(Value::as_str))
                    });
                    Ok(json!({ "targets": targets, "channels": channels }))
                }
                ImSendAction::Send => {
                    this.http = Some(build_http()?);
                    this.send(&args).await
                }
            }
        })
    }
}

#[cfg(test)]
mod im_send_tests {
    use super::*;

    #[test]
    fn parses_gateway_session_names() {
        let (p, rest) = parse_gateway_session_name("im-qq-users_ABC123-g3").expect("qq");
        assert_eq!(p, PlatformId::Qq);
        assert_eq!(rest, "users_ABC123");
        let (p, rest) = parse_gateway_session_name("im-telegram--12345").expect("tg");
        assert_eq!(p, PlatformId::Telegram);
        assert_eq!(rest, "-12345");
        let (p, rest) = parse_gateway_session_name("im-wechat-o9cq80z_im_wechat").expect("wx");
        assert_eq!(p, PlatformId::Wechat);
        assert_eq!(rest, "o9cq80z_im_wechat");
        assert!(parse_gateway_session_name("3ff147fe-90a2-4601-a8b9").is_none());
        assert!(parse_gateway_session_name("im-mobile-foo").is_none());
        // 世代后缀非纯数字时不剥离（聊天键本身含 -g 的极端情形保持原样）。
        let (_, rest) = parse_gateway_session_name("im-qq-groups_77-gx").expect("gx");
        assert_eq!(rest, "groups_77-gx");
    }

    #[test]
    fn qq_scope_target_parsing() {
        assert_eq!(
            qq_scope_target("users_ABC123").expect("ok"),
            ("users", "ABC123")
        );
        assert_eq!(qq_scope_target("groups_77").expect("ok"), ("groups", "77"));
        assert!(qq_scope_target("ABC123").is_err());
        assert!(qq_scope_target("dm_ABC").is_err());
    }

    #[test]
    fn wechat_recipient_restores_im_suffix() {
        let mut cfg = PlatformConfig::default();
        cfg.fields.insert("token".into(), "tok".into());
        cfg.fields
            .insert("ctx:o9cq80z_im_wechat".into(), "CTX".into());
        let (_base, token, to_user, ctx) =
            wechat_context(&cfg, "o9cq80z_im_wechat").expect("ctx present");
        assert_eq!(token, "tok");
        assert_eq!(to_user, "o9cq80z@im.wechat");
        assert_eq!(ctx, "CTX");
        assert!(wechat_context(&cfg, "someone_else").is_err());
    }

    #[test]
    fn direct_target_parsing() {
        let t = parse_direct_target(PlatformId::Qq, "users:ABC123").expect("qq user");
        assert_eq!(t.chat_rest, "users_ABC123");
        assert!(t.direct);
        assert_eq!(
            parse_direct_target(PlatformId::Qq, "groups_77").expect("g").chat_rest,
            "groups_77"
        );
        assert!(parse_direct_target(PlatformId::Qq, "dm_ABC").is_none());
        assert!(parse_direct_target(PlatformId::Qq, "users_").is_none());
        assert_eq!(
            parse_direct_target(PlatformId::Telegram, "-100123").expect("tg").chat_rest,
            "-100123"
        );
        assert!(parse_direct_target(PlatformId::Telegram, "abc").is_none());
        assert_eq!(
            parse_direct_target(PlatformId::Discord, "123456789012345678")
                .expect("dc")
                .chat_rest,
            "123456789012345678"
        );
        assert!(parse_direct_target(PlatformId::Discord, "abc").is_none());
        assert!(parse_direct_target(PlatformId::Feishu, "ou_abc123").is_some());
        assert!(parse_direct_target(PlatformId::Feishu, "x").is_none());
        assert_eq!(
            parse_direct_target(PlatformId::Wechat, "o9cq80z@im.wechat")
                .expect("wx")
                .chat_rest,
            "o9cq80z_im_wechat"
        );
        assert!(parse_direct_target(PlatformId::Mobile, "whatever").is_none());
    }

    #[test]
    fn profile_chat_rest_parsing() {
        assert_eq!(
            profile_chat_rest(PlatformId::Qq, "gwSession:qq:users:ABC123").as_deref(),
            Some("users_ABC123")
        );
        assert_eq!(
            profile_chat_rest(PlatformId::Qq, "qqSession:users:ABC123").as_deref(),
            Some("users_ABC123")
        );
        assert_eq!(
            profile_chat_rest(PlatformId::Wechat, "gwSession:wechat:o9cq80z@im.wechat").as_deref(),
            Some("o9cq80z_im_wechat")
        );
        assert_eq!(
            profile_chat_rest(PlatformId::Wechat, "ctx:o9cq80z_im_wechat").as_deref(),
            Some("o9cq80z_im_wechat")
        );
        assert!(profile_chat_rest(PlatformId::Qq, "token").is_none());
        assert!(profile_chat_rest(PlatformId::Qq, "gwSession:qq:dm:ABC").is_none());
    }
}
