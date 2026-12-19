//! 国内消息平台（QQ / 飞书 / 企业微信）官方扫码创建与配对接入流，及纯净 Rust AES-256-GCM 解密。
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::{ChannelRuntime, ConnectionState, PlatformId, save_platform_profile};

// ── 纯净 Rust AES-256-GCM 解密（FIPS-197 + NIST SP 800-38D，零外部加密 crate）──

#[rustfmt::skip]
const SBOX: [u8; 256] = [
    0x63,0x7c,0x77,0x7b,0xf2,0x6b,0x6f,0xc5,0x30,0x01,0x67,0x2b,0xfe,0xd7,0xab,0x76,
    0xca,0x82,0xc9,0x7d,0xfa,0x59,0x47,0xf0,0xad,0xd4,0xa2,0xaf,0x9c,0xa4,0x72,0xc0,
    0xb7,0xfd,0x93,0x26,0x36,0x3f,0xf7,0xcc,0x34,0xa5,0xe5,0xf1,0x71,0xd8,0x31,0x15,
    0x04,0xc7,0x23,0xc3,0x18,0x96,0x05,0x9a,0x07,0x12,0x80,0xe2,0xeb,0x27,0xb2,0x75,
    0x09,0x83,0x2c,0x1a,0x1b,0x6e,0x5a,0xa0,0x52,0x3b,0xd6,0xb3,0x29,0xe3,0x2f,0x84,
    0x53,0xd1,0x00,0xed,0x20,0xfc,0xb1,0x5b,0x6a,0xcb,0xbe,0x39,0x4a,0x4c,0x58,0xcf,
    0xd0,0xef,0xaa,0xfb,0x43,0x4d,0x33,0x85,0x45,0xf9,0x02,0x7f,0x50,0x3c,0x9f,0xa8,
    0x51,0xa3,0x40,0x8f,0x92,0x9d,0x38,0xf5,0xbc,0xb6,0xda,0x21,0x10,0xff,0xf3,0xd2,
    0xcd,0x0c,0x13,0xec,0x5f,0x97,0x44,0x17,0xc4,0xa7,0x7e,0x3d,0x64,0x5d,0x19,0x73,
    0x60,0x81,0x4f,0xdc,0x22,0x2a,0x90,0x88,0x46,0xee,0xb8,0x14,0xde,0x5e,0x0b,0xdb,
    0xe0,0x32,0x3a,0x0a,0x49,0x06,0x24,0x5c,0xc2,0xd3,0xac,0x62,0x91,0x95,0xe4,0x79,
    0xe7,0xc8,0x37,0x6d,0x8d,0xd5,0x4e,0xa9,0x6c,0x56,0xf4,0xea,0x65,0x7a,0xae,0x08,
    0xba,0x78,0x25,0x2e,0x1c,0xa6,0xb4,0xc6,0xe8,0xdd,0x74,0x1f,0x4b,0xbd,0x8b,0x8a,
    0x70,0x3e,0xb5,0x66,0x48,0x03,0xf6,0x0e,0x61,0x35,0x57,0xb9,0x86,0xc1,0x1d,0x9e,
    0xe1,0xf8,0x98,0x11,0x69,0xd9,0x8e,0x94,0x9b,0x1e,0x87,0xe9,0xce,0x55,0x28,0xdf,
    0x8c,0xa1,0x89,0x0d,0xbf,0xe6,0x42,0x68,0x41,0x99,0x2d,0x0f,0xb0,0x54,0xbb,0x16,
];

const RCON: [u32; 8] = [
    0x0100_0000,
    0x0200_0000,
    0x0400_0000,
    0x0800_0000,
    0x1000_0000,
    0x2000_0000,
    0x4000_0000,
    0x8000_0000,
];

fn sub_word(w: u32) -> u32 {
    let b = w.to_be_bytes();
    u32::from_be_bytes([
        SBOX[b[0] as usize],
        SBOX[b[1] as usize],
        SBOX[b[2] as usize],
        SBOX[b[3] as usize],
    ])
}

fn aes256_expand_key(key: &[u8; 32]) -> [u32; 60] {
    let mut rk = [0u32; 60];
    for i in 0..8 {
        rk[i] = u32::from_be_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    for i in 8..60 {
        let mut temp = rk[i - 1];
        if i % 8 == 0 {
            temp = sub_word(temp.rotate_left(8)) ^ RCON[i / 8 - 1];
        } else if i % 8 == 4 {
            temp = sub_word(temp);
        }
        rk[i] = rk[i - 8] ^ temp;
    }
    rk
}

fn xtime(x: u8) -> u8 {
    (x << 1) ^ if (x & 0x80) != 0 { 0x1B } else { 0 }
}

fn add_round_key(state: &mut [u8; 16], rk: &[u32; 60], round: usize) {
    for c in 0..4 {
        let kb = rk[round * 4 + c].to_be_bytes();
        for r in 0..4 {
            state[c * 4 + r] ^= kb[r];
        }
    }
}

fn aes256_encrypt_block(rk: &[u32; 60], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    add_round_key(&mut s, rk, 0);
    for round in 1..=14 {
        for b in &mut s {
            *b = SBOX[*b as usize];
        }
        // ShiftRows (column-major: idx = col * 4 + row)
        let t1 = s[1];
        s[1] = s[5];
        s[5] = s[9];
        s[9] = s[13];
        s[13] = t1;
        s.swap(2, 10);
        s.swap(6, 14);
        let t3 = s[15];
        s[15] = s[11];
        s[11] = s[7];
        s[7] = s[3];
        s[3] = t3;

        if round < 14 {
            for c in 0..4 {
                let i = c * 4;
                let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
                let (x0, x1, x2, x3) = (xtime(a0), xtime(a1), xtime(a2), xtime(a3));
                s[i] = x0 ^ x1 ^ a1 ^ a2 ^ a3;
                s[i + 1] = a0 ^ x1 ^ x2 ^ a2 ^ a3;
                s[i + 2] = a0 ^ a1 ^ x2 ^ x3 ^ a3;
                s[i + 3] = x0 ^ a0 ^ a1 ^ a2 ^ x3;
            }
        }
        add_round_key(&mut s, rk, round);
    }
    s
}

fn gf128_mul(x: u128, y: u128) -> u128 {
    const R: u128 = 0xE100_0000_0000_0000_0000_0000_0000_0000;
    let mut z = 0u128;
    let mut v = y;
    for i in 0..128 {
        if ((x >> (127 - i)) & 1) != 0 {
            z ^= v;
        }
        let lsb = (v & 1) != 0;
        v >>= 1;
        if lsb {
            v ^= R;
        }
    }
    z
}

fn ghash_update_padded(y: &mut u128, h: u128, data: &[u8]) {
    for chunk in data.chunks(16) {
        let mut blk = [0u8; 16];
        blk[..chunk.len()].copy_from_slice(chunk);
        *y = gf128_mul(*y ^ u128::from_be_bytes(blk), h);
    }
}

fn ghash(h: u128, aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let mut y = 0u128;
    ghash_update_padded(&mut y, h, aad);
    ghash_update_padded(&mut y, h, ct);
    let mut len_blk = [0u8; 16];
    len_blk[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    len_blk[8..].copy_from_slice(&((ct.len() as u64) * 8).to_be_bytes());
    y = gf128_mul(y ^ u128::from_be_bytes(len_blk), h);
    y.to_be_bytes()
}

pub(crate) fn aes256_gcm_decrypt_raw(
    key: &[u8; 32],
    iv: &[u8; 12],
    aad: &[u8],
    ct: &[u8],
    tag: &[u8; 16],
) -> Result<Vec<u8>, String> {
    let rk = aes256_expand_key(key);
    let h = u128::from_be_bytes(aes256_encrypt_block(&rk, &[0u8; 16]));
    let mut counter = [0u8; 16];
    counter[..12].copy_from_slice(iv);
    counter[15] = 1;

    let s = ghash(h, aad, ct);
    let t0 = aes256_encrypt_block(&rk, &counter);
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= (s[i] ^ t0[i]) ^ tag[i];
    }
    if std::hint::black_box(diff) != 0 {
        return Err("QQ 密钥 AES-256-GCM 鉴权标签校验失败".into());
    }

    let mut pt = Vec::with_capacity(ct.len());
    let mut ctr_val = 2u32;
    for chunk in ct.chunks(16) {
        counter[12..].copy_from_slice(&ctr_val.to_be_bytes());
        ctr_val = ctr_val.wrapping_add(1);
        let keystream = aes256_encrypt_block(&rk, &counter);
        for (i, &b) in chunk.iter().enumerate() {
            pt.push(b ^ keystream[i]);
        }
    }
    Ok(pt)
}

/// 解密 QQ 官方扫码返回密文：`Base64([12B IV][ciphertext][16B AuthTag])`。
pub(crate) fn aes256_gcm_decrypt_b64(encrypted_b64: &str, key_b64: &str) -> Result<String, String> {
    let key_bytes = base64::engine::general_purpose::STANDARD
        .decode(key_b64.trim())
        .map_err(|e| format!("密钥解码失败：{e}"))?;
    let key: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "QQ 密钥长度不是 32 字节".to_owned())?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encrypted_b64.trim())
        .map_err(|e| format!("密文解码失败：{e}"))?;
    if raw.len() < 12 + 16 {
        return Err("QQ 密文长度不足".into());
    }
    let iv: [u8; 12] = raw[..12].try_into().map_err(|_| "IV 长度无效".to_owned())?;
    let tag: [u8; 16] = raw[raw.len() - 16..]
        .try_into()
        .map_err(|_| "AuthTag 长度无效".to_owned())?;
    let ct = &raw[12..raw.len() - 16];
    let pt = aes256_gcm_decrypt_raw(&key, &iv, &[], ct, &tag)?;
    String::from_utf8(pt).map_err(|e| format!("解密结果非有效 UTF-8：{e}"))
}

// ── 通用中断感知延时、HTTP JSON 校验与白名单自动写入 ───────────────────────

pub(super) async fn sleep_or_stop(
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    dur: Duration,
) -> bool {
    if *stop_rx.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(dur) => true,
        _ = stop_rx.changed() => false,
    }
}

pub(super) async fn auto_allow_user(ctx: &mut ChannelRuntime, user_id: Option<&str>) {
    let Some(uid) = user_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let mut guard = ctx.allowlist.write().await;
    guard.insert(uid.to_owned());
    let joined = guard.iter().cloned().collect::<Vec<_>>().join(",");
    drop(guard);
    ctx.config.fields.insert("allowList".into(), joined);
    if let Ok(mut b) = ctx.bind_code.lock() {
        *b = None;
    }
}

async fn read_json_checked(resp: reqwest::Response, label: &str) -> Result<Value, String> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("{label}读取响应失败：{e}"))?;
    if !status.is_success() {
        let preview: String = text.chars().take(160).collect();
        return Err(format!("{label}返回 HTTP {status}：{preview}"));
    }
    serde_json::from_str::<Value>(&text).map_err(|e| format!("{label}响应解析失败：{e}"))
}

async fn send_cancellable_json(
    req: reqwest::RequestBuilder,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    err_prefix: &str,
    label: &str,
) -> Result<Option<Value>, String> {
    let resp = tokio::select! {
        r = req.timeout(Duration::from_secs(15)).send() => r.map_err(|e| format!("{err_prefix}：{e}"))?,
        _ = stop_rx.changed() => return Ok(None),
    };
    read_json_checked(resp, label).await.map(Some)
}

/// 设备流轮询专用：飞书以 HTTP 400 + JSON 错误体表达 authorization_pending/slow_down/
/// access_denied/expired_token，均为协议内正常响应，按状态码判失败会误杀待扫码轮询。
async fn send_cancellable_json_any_status(
    req: reqwest::RequestBuilder,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    err_prefix: &str,
    label: &str,
) -> Result<Option<Value>, String> {
    let resp = tokio::select! {
        r = req.timeout(Duration::from_secs(15)).send() => r.map_err(|e| format!("{err_prefix}：{e}"))?,
        _ = stop_rx.changed() => return Ok(None),
    };
    let text = resp
        .text()
        .await
        .map_err(|e| format!("{label}读取响应失败：{e}"))?;
    serde_json::from_str::<Value>(&text)
        .map(Some)
        .map_err(|e| format!("{label}响应解析失败：{e}"))
}

async fn finish_qr_pairing(
    ctx: &mut ChannelRuntime,
    platform: PlatformId,
    mode: Option<&str>,
    allow_user: Option<&str>,
    detail: &str,
) {
    ctx.config.qr_login = false;
    if let Some(m) = mode {
        ctx.mode = m.into();
        ctx.config.mode = ctx.mode.clone();
    }
    if allow_user.is_some() {
        auto_allow_user(ctx, allow_user).await;
    }
    save_platform_profile(platform, &ctx.config);
    ctx.in_pairing_phase.store(false, Ordering::Release);
    ctx.set_state(ConnectionState::Connecting, Some(detail.into()), None)
        .await;
}

// ── 1. QQ 机器人官方扫码（q.qq.com/lite/create_bind_task）─────────────────

pub(super) async fn ensure_qq_credentials(ctx: &mut ChannelRuntime) -> Result<(), String> {
    let has_creds = !ctx.config.qr_login
        && ctx.config.field(&["appId", "app_id"]).is_some()
        && ctx
            .config
            .field(&["secret", "appSecret", "app_secret"])
            .is_some();
    if has_creds {
        return Ok(());
    }

    let mut key_bytes = [0u8; 32];
    key_bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    key_bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let key_b64 = base64::engine::general_purpose::STANDARD.encode(key_bytes);

    let mut stop_rx = ctx.stop.clone();
    let Some(create_v) = send_cancellable_json(
        ctx.http
            .post("https://q.qq.com/lite/create_bind_task")
            .json(&json!({ "key": key_b64 })),
        &mut stop_rx,
        "获取 QQ 扫码任务失败",
        "QQ 扫码初始化",
    )
    .await?
    else {
        return Ok(());
    };

    if create_v.get("retcode").and_then(Value::as_i64) != Some(0) {
        let msg = create_v
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("create_bind_task 失败");
        return Err(format!("QQ 扫码初始化失败：{msg}"));
    }
    let task_id = create_v
        .pointer("/data/task_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("QQ 未返回 task_id")?
        .to_owned();

    let qr_url = format!("https://q.qq.com/qqbot/openclaw/connect.html?task_id={task_id}&_wv=2");
    ctx.set_state(
        ConnectionState::Pairing,
        Some("请使用手机 QQ 扫描二维码创建或绑定机器人".into()),
        Some(qr_url.clone()),
    )
    .await;

    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        if *stop_rx.borrow() {
            return Ok(());
        }
        let Some(poll_v) = send_cancellable_json(
            ctx.http
                .post("https://q.qq.com/lite/poll_bind_result")
                .json(&json!({ "task_id": task_id })),
            &mut stop_rx,
            "轮询 QQ 扫码状态失败",
            "QQ 扫码结果",
        )
        .await?
        else {
            return Ok(());
        };
        let status = poll_v
            .pointer("/data/status")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .unwrap_or(0);
        if status == 1 {
            ctx.set_state(
                ConnectionState::Pairing,
                Some("已扫码，请在手机 QQ 上确认绑定机器人".into()),
                Some(qr_url.clone()),
            )
            .await;
        } else if status == 2 {
            let app_id = poll_v
                .pointer("/data/bot_appid")
                .and_then(|v| {
                    v.as_str()
                        .map(ToOwned::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .filter(|s| !s.is_empty())
                .ok_or("QQ 扫码成功但未返回 AppID")?;
            let enc_secret = poll_v
                .pointer("/data/bot_encrypt_secret")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or("QQ 扫码成功但未返回加密 Secret")?;
            let secret = aes256_gcm_decrypt_b64(enc_secret, &key_b64)?;
            let user_openid = poll_v
                .pointer("/data/user_openid")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            ctx.config.fields.insert("appId".into(), app_id);
            ctx.config.fields.insert("secret".into(), secret);
            finish_qr_pairing(
                ctx,
                PlatformId::Qq,
                Some("WebSocket 长连接"),
                user_openid.as_deref(),
                "QQ 扫码绑定成功，正在连接网关…",
            )
            .await;
            return Ok(());
        } else if status == 3 {
            return Err("QQ 登录二维码已过期，请点击刷新".into());
        }
        if !sleep_or_stop(&mut stop_rx, Duration::from_secs(2)).await {
            return Ok(());
        }
    }
    Err("QQ 扫码绑定超时，请点击刷新重试".into())
}

// ── 2. 飞书 / Lark 官方一键扫码创建机器人（OAuth Device Flow）─────────────

async fn feishu_reg_post(
    ctx: &ChannelRuntime,
    base: &str,
    form: &[(&str, &str)],
    label: &str,
    lenient_status: bool,
) -> Result<Value, String> {
    let url = format!("{base}/oauth/v1/app/registration");
    let body = {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in form {
            ser.append_pair(k, v);
        }
        ser.finish()
    };
    let mut stop_rx = ctx.stop.clone();
    let req = ctx
        .http
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body);
    let resp_v = if lenient_status {
        send_cancellable_json_any_status(req, &mut stop_rx, &format!("{label}请求失败"), label).await?
    } else {
        send_cancellable_json(req, &mut stop_rx, &format!("{label}请求失败"), label).await?
    };
    resp_v.ok_or_else(|| "cancelled".into())
}

enum FeishuPoll {
    Pending,
    SlowDown,
    Terminal(String),
}

/// 飞书设备流轮询错误分类：HTTP 400 的 JSON 错误体是协议内正常响应而非失败。
fn classify_feishu_poll(v: &Value) -> FeishuPoll {
    match v.get("error").and_then(Value::as_str).unwrap_or("") {
        "slow_down" => FeishuPoll::SlowDown,
        "access_denied" => FeishuPoll::Terminal("已在飞书端拒绝授权".into()),
        "expired_token" => FeishuPoll::Terminal("飞书授权二维码已过期，请点击刷新".into()),
        "" | "authorization_pending" => FeishuPoll::Pending,
        other => {
            let desc = v
                .get("error_description")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let msg = match desc {
                Some(d) => d.to_owned(),
                None => match v.get("code") {
                    Some(c) => format!("{other}（code {c}）"),
                    None => other.to_owned(),
                },
            };
            FeishuPoll::Terminal(format!("飞书扫码授权失败：{msg}"))
        }
    }
}

pub(super) async fn ensure_feishu_credentials(ctx: &mut ChannelRuntime) -> Result<(), String> {
    let has_creds = !ctx.config.qr_login
        && ctx.config.field(&["appId", "app_id"]).is_some()
        && ctx.config.field(&["appSecret", "app_secret"]).is_some();
    if has_creds {
        return Ok(());
    }

    let mut accounts_base = if ctx.config.field(&["brand"]).as_deref() == Some("lark") {
        "https://accounts.larksuite.com"
    } else {
        "https://accounts.feishu.cn"
    };

    let begin_v = match feishu_reg_post(
        ctx,
        accounts_base,
        &[
            ("action", "begin"),
            ("archetype", "PersonalAgent"),
            ("auth_method", "client_secret"),
            ("request_user_info", "open_id"),
        ],
        "飞书扫码初始化",
        false,
    )
    .await
    {
        Ok(v) => v,
        Err(e) if e == "cancelled" || *ctx.stop.borrow() => return Ok(()),
        Err(e) => return Err(e),
    };
    if *ctx.stop.borrow() {
        return Ok(());
    }
    if let Some(err_code) = begin_v.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let desc = begin_v
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(err_code);
        return Err(format!("飞书扫码初始化失败：{desc}"));
    }

    let device_code = begin_v
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("飞书未返回 device_code")?
        .to_owned();
    let raw_uri = begin_v
        .get("verification_uri_complete")
        .or_else(|| begin_v.get("verification_uri"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("飞书未返回扫码链接")?;
    let mut parsed = url::Url::parse(raw_uri).map_err(|e| format!("飞书扫码链接无效：{e}"))?;
    {
        let mut qp = parsed.query_pairs_mut();
        qp.append_pair("from", "sdk");
        qp.append_pair("tp", "sdk");
        qp.append_pair("source", "rust-sdk/ziagent");
    }
    let qr_url = parsed.to_string();
    let mut interval = begin_v
        .get("interval")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(2, 15);
    let expire_secs = begin_v
        .get("expire_in")
        .or_else(|| begin_v.get("expires_in"))
        .and_then(Value::as_u64)
        .unwrap_or(600)
        .clamp(60, 900);

    ctx.set_state(
        ConnectionState::Pairing,
        Some("请使用手机飞书扫描二维码，一键创建并授权机器人".into()),
        Some(qr_url),
    )
    .await;

    let mut stop_rx = ctx.stop.clone();
    let deadline = Instant::now() + Duration::from_secs(expire_secs);
    let mut domain_switched = false;
    while Instant::now() < deadline {
        if *stop_rx.borrow() {
            return Ok(());
        }
        let poll_v = match feishu_reg_post(
            ctx,
            accounts_base,
            &[("action", "poll"), ("device_code", &device_code)],
            "飞书扫码状态",
            true,
        )
        .await
        {
            Ok(v) => v,
            Err(e) if e == "cancelled" || *ctx.stop.borrow() => return Ok(()),
            // 瞬时传输/解析错误不终止配对：退避后继续轮询至截止时间。
            Err(_) => {
                if !sleep_or_stop(&mut stop_rx, Duration::from_secs(interval)).await {
                    return Ok(());
                }
                continue;
            }
        };

        if let (Some(cid), Some(csec)) = (
            poll_v
                .get("client_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty()),
            poll_v
                .get("client_secret")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty()),
        ) {
            let tenant_brand = poll_v
                .pointer("/user_info/tenant_brand")
                .and_then(Value::as_str)
                .unwrap_or("feishu");
            let brand = if tenant_brand == "lark" || accounts_base.contains("larksuite") {
                "lark"
            } else {
                "feishu"
            };
            let open_id = poll_v
                .pointer("/user_info/open_id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            ctx.config.fields.insert("appId".into(), cid.to_owned());
            ctx.config.fields.insert("appSecret".into(), csec.to_owned());
            ctx.config.fields.insert("brand".into(), brand.to_owned());
            finish_qr_pairing(
                ctx,
                PlatformId::Feishu,
                Some("WebSocket 长连接（推荐）"),
                open_id.as_deref(),
                "飞书授权完成，正在建立长连接…",
            )
            .await;
            return Ok(());
        }

        if poll_v
            .pointer("/user_info/tenant_brand")
            .and_then(Value::as_str)
            == Some("lark")
            && !domain_switched
        {
            accounts_base = "https://accounts.larksuite.com";
            domain_switched = true;
            continue;
        }

        match classify_feishu_poll(&poll_v) {
            FeishuPoll::Pending => {}
            FeishuPoll::SlowDown => interval = (interval + 5).min(30),
            FeishuPoll::Terminal(msg) => return Err(msg),
        }

        if !sleep_or_stop(&mut stop_rx, Duration::from_secs(interval)).await {
            return Ok(());
        }
    }
    Err("飞书扫码授权超时，请点击刷新重试".into())
}

// ── 3. 企业微信智能机器人官方扫码（work.weixin.qq.com/ai/qc/...）────────

pub(super) async fn ensure_wecom_credentials(ctx: &mut ChannelRuntime) -> Result<(), String> {
    let has_creds = !ctx.config.qr_login
        && ctx.config.field(&["corpId", "botId", "bot_id"]).is_some()
        && ctx.config.field(&["secret", "appSecret"]).is_some();
    if has_creds {
        return Ok(());
    }

    let plat = if cfg!(target_os = "macos") {
        1
    } else if cfg!(target_os = "windows") {
        2
    } else {
        3
    };
    let mut stop_rx = ctx.stop.clone();
    let gen_url = format!("https://work.weixin.qq.com/ai/qc/generate?source=wecom-cli&plat={plat}");
    let Some(gen_v) = send_cancellable_json(
        ctx.http.get(gen_url),
        &mut stop_rx,
        "获取企业微信扫码链接失败",
        "企业微信二维码",
    )
    .await?
    else {
        return Ok(());
    };

    let scode = gen_v
        .pointer("/data/scode")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("企业微信未返回 scode")?
        .to_owned();
    let auth_url = gen_v
        .pointer("/data/auth_url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("企业微信未返回 auth_url")?
        .to_owned();

    ctx.set_state(
        ConnectionState::Pairing,
        Some("请使用企业微信扫描二维码创建或绑定智能机器人".into()),
        Some(auth_url.clone()),
    )
    .await;

    let query_url = format!("https://work.weixin.qq.com/ai/qc/query_result?scode={scode}");
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline {
        if *stop_rx.borrow() {
            return Ok(());
        }
        let Some(poll_v) = send_cancellable_json(
            ctx.http.get(&query_url),
            &mut stop_rx,
            "轮询企业微信扫码状态失败",
            "企业微信扫码结果",
        )
        .await?
        else {
            return Ok(());
        };
        match poll_v
            .pointer("/data/status")
            .and_then(Value::as_str)
            .unwrap_or("")
        {
            "success" => {
                let bot_id = poll_v
                    .pointer("/data/bot_info/botid")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("企业微信扫码成功但未返回 BotID")?
                    .to_owned();
                let secret = poll_v
                    .pointer("/data/bot_info/secret")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("企业微信扫码成功但未返回 Secret")?
                    .to_owned();
                ctx.config.fields.insert("corpId".into(), bot_id);
                ctx.config.fields.insert("secret".into(), secret);
                finish_qr_pairing(
                    ctx,
                    PlatformId::Wechat,
                    None,
                    None,
                    "企业微信扫码成功，正在建立长连接…",
                )
                .await;
                return Ok(());
            }
            "scanned" | "scaned" => {
                ctx.set_state(
                    ConnectionState::Pairing,
                    Some("已扫码，请在企业微信确认创建机器人".into()),
                    Some(auth_url.clone()),
                )
                .await;
            }
            "expired" => return Err("企业微信二维码已过期，请点击刷新".into()),
            _ => {}
        }
        if !sleep_or_stop(&mut stop_rx, Duration::from_secs(3)).await {
            return Ok(());
        }
    }
    Err("企业微信扫码超时，请点击刷新重试".into())
}

#[cfg(test)]
mod feishu_poll_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn authorization_pending_body_is_pending_not_terminal() {
        // 飞书待扫码时以 HTTP 400 + 该 JSON 体响应（code 20094），必须是继续轮询而非失败。
        let v = json!({"error": "authorization_pending", "error_description": "", "code": 20094});
        assert!(matches!(classify_feishu_poll(&v), FeishuPoll::Pending));
        assert!(matches!(classify_feishu_poll(&json!({})), FeishuPoll::Pending));
    }

    #[test]
    fn slow_down_and_terminal_classification() {
        assert!(matches!(
            classify_feishu_poll(&json!({"error": "slow_down"})),
            FeishuPoll::SlowDown
        ));
        match classify_feishu_poll(&json!({"error": "access_denied"})) {
            FeishuPoll::Terminal(m) => assert!(m.contains("拒绝"), "{m}"),
            _ => panic!("expected terminal for access_denied"),
        }
        match classify_feishu_poll(&json!({"error": "expired_token"})) {
            FeishuPoll::Terminal(m) => assert!(m.contains("过期"), "{m}"),
            _ => panic!("expected terminal for expired_token"),
        }
        match classify_feishu_poll(&json!({"error": "invalid_grant", "error_description": "", "code": 20001})) {
            FeishuPoll::Terminal(m) => assert!(m.contains("20001"), "{m}"),
            _ => panic!("expected terminal for unknown error"),
        }
    }
}
