//! 短时、按配对隔离的地址发现：只在已有直连候选未快速命中时由手机发请求。
//! pkarr 只承载地址记录的密文，绝不承载应用数据；QUIC 身份与业务鉴权仍独立校验。
//! 服务端不依赖 DNS TTL 删除记录，客户端必须验时间窗、验请求号并抑制重复拨号。
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{
    Endpoint,
    address_lookup::{EndpointInfo, N0_DNS_PKARR_RELAY_PROD, PkarrRelayClient, UserData},
};
use ring::{
    aead, digest, hkdf,
    rand::{SecureRandom, SystemRandom},
};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ADDRS: usize = 5;
pub const WINDOW: u64 = 45;

/// 开关：`local-only` 构建特性关闭全部公网地址交换（仍保留二维码直拨/局域网公告）。
pub const PUBLIC_DISCOVERY: bool = !cfg!(feature = "local-only");

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 设备令牌哈希：与电脑端 `pairing.rs::hash_token` 逐字一致（域分离前缀 + SHA-256 十六进制），
/// 使手机仅凭原始令牌即可派生与服务端一致的会合通道密钥材料。
pub fn token_hash(token: &str) -> String {
    use std::fmt::Write as _;
    let mut ctx = digest::Context::new(&digest::SHA256);
    ctx.update(b"ziagent-device-token-v1:");
    ctx.update(token.as_bytes());
    let mut out = String::with_capacity(64);
    for b in ctx.finish().as_ref() {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[derive(Clone)]
pub struct Channel {
    request: RecordKey,
    answer: RecordKey,
}
#[derive(Clone)]
struct RecordKey {
    signing: SecretKey,
    encryption: [u8; 32],
}

impl Channel {
    /// 扫码通道：种子是 128 位随机一次性配对码（现行签发格式恰为 22 字符 Base64URL）。
    pub fn qr(pc: EndpointId, code: &str) -> Option<Self> {
        if code.len() != 22 || URL_SAFE_NO_PAD.decode(code).ok()?.len() != 16 {
            return None;
        }
        Self::derive(pc, b"ziagent-qr-address-v1", code.as_bytes())
    }
    /// 已配对日常通道：种子是设备令牌哈希（服务端存档值与手机侧现算值一致）。
    pub fn paired(pc: EndpointId, hash: &str) -> Option<Self> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Self::derive(pc, b"ziagent-device-address-v1", hash.as_bytes())
    }
    fn derive(pc: EndpointId, domain: &[u8], seed: &[u8]) -> Option<Self> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, pc.as_bytes()).extract(seed);
        let subkey = |label: &[u8]| -> Option<[u8; 32]> {
            let mut key = [0; 32];
            prk.expand(&[domain, label], hkdf::HKDF_SHA256)
                .ok()?
                .fill(&mut key)
                .ok()?;
            Some(key)
        };
        Some(Self {
            request: RecordKey {
                signing: SecretKey::from_bytes(&subkey(b"offer-sign")?),
                encryption: subkey(b"offer-encrypt")?,
            },
            answer: RecordKey {
                signing: SecretKey::from_bytes(&subkey(b"answer-sign")?),
                encryption: subkey(b"answer-encrypt")?,
            },
        })
    }
    pub fn id(&self) -> EndpointId {
        self.request.signing.public()
    }
}

#[derive(Clone)]
pub struct Record {
    pub peer: EndpointId,
    pub addrs: Vec<SocketAddr>,
    pub request_id: [u8; 12],
    created: u64,
}
impl Record {
    pub fn offer(peer: EndpointId, addrs: Vec<SocketAddr>) -> Option<Self> {
        let mut request_id = [0; 12];
        SystemRandom::new().fill(&mut request_id).ok()?;
        Some(Self {
            peer,
            addrs,
            request_id,
            created: now(),
        })
    }
    pub fn reply(&self, peer: EndpointId, addrs: Vec<SocketAddr>) -> Self {
        Self {
            peer,
            addrs,
            request_id: self.request_id,
            created: now(),
        }
    }
    pub fn addr(&self) -> EndpointAddr {
        self.addrs
            .iter()
            .copied()
            .fold(EndpointAddr::new(self.peer), |a, sa| a.with_ip_addr(sa))
    }
    pub fn matches_reply(&self, answer: &Self, pc: EndpointId) -> bool {
        answer.request_id == self.request_id && pc == answer.peer
    }
}

fn is_public_addr(sa: SocketAddr) -> bool {
    match sa.ip() {
        IpAddr::V6(ip) => {
            is_usable_global_v6(ip) && matches!(sa, SocketAddr::V6(v) if v.scope_id() == 0)
        }
        IpAddr::V4(ip) => {
            !ip.is_private() && !ip.is_loopback() && !is_unusable_direct_ip(sa.ip())
        }
    }
}

// 二进制上限 52 + 5×19 + 12 字节 nonce + 16 字节 tag，Base64URL 后低于 245 字节。
fn eligible(sa: SocketAddr) -> bool {
    sa.port() >= 1024 && is_public_addr(sa)
}

/// 先过滤后截断：IPv6 与 IPv4 两类交替保留名额，避免单一地址族挤掉另一族。
fn balanced_public(addrs: impl IntoIterator<Item = SocketAddr>, limit: usize) -> Vec<SocketAddr> {
    let mut v6: Vec<SocketAddr> = Vec::new();
    let mut v4: Vec<SocketAddr> = Vec::new();
    for sa in addrs {
        if !eligible(sa) {
            continue;
        }
        let bucket = if sa.is_ipv6() { &mut v6 } else { &mut v4 };
        if !bucket.contains(&sa) {
            bucket.push(sa);
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while out.len() < limit {
        let mut any = false;
        if let Some(sa) = v6.get(i) {
            out.push(*sa);
            any = true;
        }
        if out.len() < limit && let Some(sa) = v4.get(i) {
            out.push(*sa);
            any = true;
        }
        if !any {
            break;
        }
        i += 1;
    }
    out
}

impl RecordKey {
    fn key(&self) -> Option<aead::LessSafeKey> {
        Some(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &self.encryption).ok()?,
        ))
    }
    fn encode(&self, r: &Record) -> Option<EndpointInfo> {
        let mut bytes = Vec::with_capacity(175);
        bytes.extend(r.created.to_be_bytes());
        bytes.extend(r.request_id);
        bytes.extend(r.peer.as_bytes());
        for a in balanced_public(r.addrs.iter().copied(), MAX_ADDRS) {
            match a.ip() {
                IpAddr::V4(ip) => {
                    bytes.push(4);
                    bytes.extend(ip.octets());
                }
                IpAddr::V6(ip) => {
                    bytes.push(6);
                    bytes.extend(ip.octets());
                }
            }
            bytes.extend(a.port().to_be_bytes());
        }
        let mut nonce = [0; 12];
        SystemRandom::new().fill(&mut nonce).ok()?;
        let id = self.signing.public();
        self.key()?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(id.as_bytes()),
                &mut bytes,
            )
            .ok()?;
        bytes.extend(nonce);
        let data = UserData::try_from(URL_SAFE_NO_PAD.encode(bytes)).ok()?;
        Some(EndpointInfo::new(id).with_user_data(Some(data)))
    }
    fn decode(&self, info: &EndpointInfo, at: u64) -> Option<Record> {
        let id = self.signing.public();
        if info.endpoint_id != id {
            return None;
        }
        let mut bytes = URL_SAFE_NO_PAD.decode(info.user_data()?.as_ref()).ok()?;
        if !(80..=175).contains(&bytes.len()) {
            return None;
        }
        let nonce = bytes.split_off(bytes.len() - 12);
        let mut plain = &*self.key()?.open_in_place(
            aead::Nonce::try_assume_unique_for_key(&nonce).ok()?,
            aead::Aad::from(id.as_bytes()),
            &mut bytes,
        ).ok()?;
        fn take<const N: usize>(p: &mut &[u8]) -> Option<[u8; N]> {
            let (head, tail) = p.split_at_checked(N)?;
            *p = tail;
            head.try_into().ok()
        }
        let created = u64::from_be_bytes(take(&mut plain)?);
        if created > at.saturating_add(15) || at.saturating_sub(created) > WINDOW {
            return None;
        }
        let request_id = take(&mut plain)?;
        let peer = EndpointId::from_bytes(&take(&mut plain)?).ok()?;
        let mut addrs = Vec::new();
        while !plain.is_empty() {
            let ip = match take::<1>(&mut plain)?[0] {
                4 => IpAddr::V4(Ipv4Addr::from(take::<4>(&mut plain)?)),
                6 => IpAddr::V6(Ipv6Addr::from(take::<16>(&mut plain)?)),
                _ => return None,
            };
            let a = SocketAddr::new(ip, u16::from_be_bytes(take(&mut plain)?));
            if !eligible(a) || addrs.len() >= MAX_ADDRS {
                return None;
            }
            if !addrs.contains(&a) {
                addrs.push(a);
            }
        }
        Some(Record {
            peer,
            addrs,
            request_id,
            created,
        })
    }
}

/// 仅使用 iroh 原有 pkarr 地址服务的 HTTPS 接口发布/取回密文记录；不建立任何数据中继。
#[derive(Clone)]
pub struct Directory(PkarrRelayClient);
impl Directory {
    pub fn new(ep: &Endpoint) -> Option<Self> {
        if !PUBLIC_DISCOVERY {
            return None;
        }
        Some(Self(PkarrRelayClient::new(
            N0_DNS_PKARR_RELAY_PROD.parse().ok()?,
            ep.tls_config().clone(),
            ep.dns_resolver().ok()?.clone(),
        )))
    }
    async fn put(&self, key: &RecordKey, r: &Record) -> Option<()> {
        let packet = key
            .encode(r)?
            .to_pkarr_signed_packet(&key.signing, WINDOW as u32)
            .ok()?;
        tokio::time::timeout(Duration::from_secs(3), self.0.publish(&packet))
            .await
            .ok()?
            .ok()?;
        Some(())
    }
    async fn get(&self, key: &RecordKey) -> Option<Record> {
        let packet = tokio::time::timeout(
            Duration::from_millis(2400),
            self.0.resolve(key.signing.public()),
        )
        .await
        .ok()?
        .ok()?;
        key.decode(
            &EndpointInfo::from_pkarr_signed_packet(&packet).ok()?,
            now(),
        )
    }
    pub async fn offer(&self, c: &Channel, r: &Record) -> Option<()> {
        self.put(&c.request, r).await
    }
    pub async fn request(&self, c: &Channel) -> Option<Record> {
        self.get(&c.request).await
    }
    pub async fn answer(&self, c: &Channel, r: &Record) -> Option<()> {
        self.put(&c.answer, r).await
    }
    pub async fn response(&self, c: &Channel, offer: &Record, pc: EndpointId) -> Option<Record> {
        let r = self.get(&c.answer).await?;
        offer.matches_reply(&r, pc).then_some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_pkarr_and_worst_case_size() {
        let pc = generate_ephemeral_secret().public();
        let phone = generate_ephemeral_secret().public();
        let c = Channel::qr(pc, &URL_SAFE_NO_PAD.encode([9; 16])).unwrap();
        let offer = Record::offer(
            phone,
            (1..=6)
                .map(|i| format!("[2409::{i}]:4800").parse().unwrap())
                .collect(),
        )
        .unwrap();
        let sealed = c.request.encode(&offer).unwrap();
        let packet = sealed
            .to_pkarr_signed_packet(&c.request.signing, 45)
            .unwrap();
        let info = EndpointInfo::from_pkarr_signed_packet(&packet).unwrap();
        assert_eq!(info.ip_addrs().count(), 0);
        assert_eq!(info.relay_urls().count(), 0);
        let r = c.request.decode(&info, now()).unwrap();
        assert_eq!(r.peer, phone);
        assert_eq!(r.addrs, &offer.addrs[..5]);
        assert!(c.answer.decode(&info, now()).is_none());
        assert!(c.request.decode(&info, now() + 46).is_none());
        assert!(c.request.decode(&info, now() - 16).is_none());
        let mut wrong = c.request.clone();
        wrong.encryption[3] ^= 1;
        assert!(wrong.decode(&info, now()).is_none());
    }

    #[test]
    fn scope_and_freshness() {
        let pc = generate_ephemeral_secret().public();
        let phone = generate_ephemeral_secret().public();
        let c = Channel::paired(pc, &token_hash("zidev_test-token")).unwrap();
        assert!(Channel::qr(pc, "123456").is_none());
        let req = Record::offer(
            phone,
            [
                "192.168.0.1:1234",
                "[::1]:4567",
                "1.2.3.4:80",
                "1.2.3.4:4011",
            ]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect(),
        )
        .unwrap();
        let r = c
            .request
            .decode(&c.request.encode(&req).unwrap(), now())
            .unwrap();
        assert_eq!(r.addrs.len(), 1);
        let ans = r.reply(pc, vec![]);
        assert!(req.matches_reply(&ans, pc));
        assert!(!req.matches_reply(&ans, phone));
        assert!(!Record::offer(phone, vec![])
            .unwrap()
            .matches_reply(&ans, pc));
    }

    #[test]
    fn token_hash_matches_server_domain_separation() {
        // 与电脑端 pairing.rs::hash_token 同算法：改一侧必须同改，否则已配对通道派生不一致。
        let h = token_hash("zidev_abc");
        assert_eq!(h.len(), 64);
        assert!(h.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(h, token_hash("zidev_abd"));
    }
}
