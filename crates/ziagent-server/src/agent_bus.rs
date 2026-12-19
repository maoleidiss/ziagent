//! Daemon 级跨会话与持久 Bot 实时消息总线（零拷贝内存广播 + 有界环形缓冲 + 可选 JSONL 审计）。
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use tokio::sync::broadcast;
use ziagent_harness::agent_comms::{EnvelopeKind, ProofStatus, format_peer_envelope};

const MAX_RING_ENVELOPES: usize = 256;
const DEFAULT_MAX_WAKES_PER_HOUR: u32 = 32;
const HOUR_MS: u64 = 3_600_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BusTarget {
    Session {
        session_id: String,
    },
    Bot {
        name: String,
        #[serde(default = "default_bot_scope")]
        scope: String,
    },
    Topic {
        topic: String,
    },
}

fn default_bot_scope() -> String {
    "project".to_owned()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BusEnvelope {
    #[serde(default)]
    pub id: String,
    pub from_session: String,
    pub from_handle: String,
    pub target: BusTarget,
    #[serde(default)]
    pub kind: EnvelopeKind,
    #[serde(default)]
    pub urgent: bool,
    pub summary: String,
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default)]
    pub proof: ProofStatus,
    #[serde(default)]
    pub created_at_ms: u64,
}

impl BusEnvelope {
    pub fn render_machine_envelope(&self) -> String {
        let priority = if self.urgent { "steer" } else { "queue" };
        let origin = if self.from_session.is_empty() {
            self.from_handle.clone()
        } else {
            format!("{}@{}", self.from_handle, self.from_session)
        };
        format_peer_envelope(
            &self.id,
            &origin,
            self.kind,
            priority,
            self.proof,
            &self.refs,
            &self.summary,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusSubscriber {
    pub subscriber_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct CrossSessionGrant {
    pub allow_bots: bool,
    pub allowed_session_pairs: BTreeSet<(String, String)>,
    pub max_wakes_per_hour: u32,
}

impl Default for CrossSessionGrant {
    fn default() -> Self {
        Self {
            allow_bots: true,
            allowed_session_pairs: BTreeSet::new(),
            max_wakes_per_hour: DEFAULT_MAX_WAKES_PER_HOUR,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BusDeliveryReport {
    pub envelope_id: String,
    pub delivered_sessions: Vec<String>,
    pub queued_bots: Vec<String>,
    pub warnings: Vec<String>,
}

struct BusInner {
    next_seq: u64,
    ring: VecDeque<BusEnvelope>,
    topics: BTreeMap<String, Vec<BusSubscriber>>,
    bot_inboxes: BTreeMap<String, VecDeque<BusEnvelope>>,
    grant: CrossSessionGrant,
    wake_windows: HashMap<String, VecDeque<u64>>,
    audit_path: Option<PathBuf>,
}

pub struct AgentBus {
    tx: broadcast::Sender<BusEnvelope>,
    inner: Mutex<BusInner>,
}

impl AgentBus {
    pub fn new(audit_path: Option<PathBuf>) -> Self {
        let (tx, _) = broadcast::channel(128);
        Self {
            tx,
            inner: Mutex::new(BusInner {
                next_seq: 0,
                ring: VecDeque::with_capacity(64),
                topics: BTreeMap::new(),
                bot_inboxes: BTreeMap::new(),
                grant: CrossSessionGrant::default(),
                wake_windows: HashMap::new(),
                audit_path,
            }),
        }
    }

    pub fn subscribe_stream(&self) -> broadcast::Receiver<BusEnvelope> {
        self.tx.subscribe()
    }

    pub fn grant_session_pair(&self, a: impl Into<String>, b: impl Into<String>) {
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let a = a.into();
        let b = b.into();
        g.grant.allowed_session_pairs.insert((a.clone(), b.clone()));
        g.grant.allowed_session_pairs.insert((b, a));
    }

    pub fn set_max_wakes_per_hour(&self, limit: u32) {
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.grant.max_wakes_per_hour = limit.max(1);
    }

    pub fn subscribe_topic(&self, topic: impl Into<String>, sub: BusSubscriber) {
        let topic = topic.into().trim().to_ascii_lowercase();
        if topic.is_empty() {
            return;
        }
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let list = g.topics.entry(topic).or_default();
        if !list.iter().any(|s| s.subscriber_id == sub.subscriber_id) {
            list.push(sub);
        }
    }

    pub fn unsubscribe_topic(&self, topic: &str, subscriber_id: &str) {
        let topic = topic.trim().to_ascii_lowercase();
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(list) = g.topics.get_mut(&topic) {
            list.retain(|s| s.subscriber_id != subscriber_id);
        }
    }

    pub fn publish(
        &self,
        mut env: BusEnvelope,
    ) -> Result<(BusEnvelope, Vec<BusSubscriber>), String> {
        if env.summary.trim().is_empty() {
            return Err("跨会话消息摘要不能为空".into());
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        let route_key = match &env.target {
            BusTarget::Session { session_id } => {
                if env.from_session != *session_id
                    && !g
                        .grant
                        .allowed_session_pairs
                        .contains(&(env.from_session.clone(), session_id.clone()))
                {
                    return Err(format!(
                        "会话 {} 未获得向会话 {session_id} 发送跨会话消息的授权",
                        env.from_session
                    ));
                }
                format!("{}->session:{session_id}", env.from_session)
            }
            BusTarget::Bot { name, scope } => {
                if !g.grant.allow_bots {
                    return Err("当前策略禁止跨会话唤醒持久 Bot".into());
                }
                format!("{}->bot:{scope}:{name}", env.from_session)
            }
            BusTarget::Topic { topic } => {
                format!("{}->topic:{}", env.from_session, topic.to_ascii_lowercase())
            }
        };

        let limit = g.grant.max_wakes_per_hour as usize;
        let window = g.wake_windows.entry(route_key).or_default();
        while window
            .front()
            .is_some_and(|&ts| now_ms.saturating_sub(ts) > HOUR_MS)
        {
            window.pop_front();
        }
        if window.len() >= limit {
            return Err(format!("跨会话唤醒速率已达每小时上限（{limit} 次）"));
        }
        window.push_back(now_ms);

        g.next_seq = g.next_seq.saturating_add(1);
        if env.id.trim().is_empty() {
            env.id = format!("bus-{}", g.next_seq);
        }
        if env.created_at_ms == 0 {
            env.created_at_ms = now_ms;
        }
        let trimmed_summary: String = env.summary.trim().chars().take(2400).collect();
        // 写入前确定性凭据脱敏：避免跨会话 / Bot / agent-bus.jsonl 审计意外透传密钥
        let (safe_summary, _) = ziagent_harness::user_hooks::redact_sensitive_text(&trimmed_summary);
        env.summary = safe_summary;

        let matched_subs = match &env.target {
            BusTarget::Topic { topic } => g
                .topics
                .get(&topic.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default(),
            BusTarget::Bot { name, scope } => {
                let key = format!("{scope}:{name}");
                let inbox = g.bot_inboxes.entry(key).or_default();
                inbox.push_back(env.clone());
                while inbox.len() > 64 {
                    inbox.pop_front();
                }
                Vec::new()
            }
            BusTarget::Session { .. } => Vec::new(),
        };

        if let Some(path) = &g.audit_path {
            append_audit_line(path, &env);
        }
        g.ring.push_back(env.clone());
        while g.ring.len() > MAX_RING_ENVELOPES {
            g.ring.pop_front();
        }
        drop(g);
        let _ = self.tx.send(env.clone());
        Ok((env, matched_subs))
    }

    pub fn drain_bot_inbox(&self, scope: &str, name: &str) -> Vec<BusEnvelope> {
        let mut g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        g.bot_inboxes
            .remove(&format!("{scope}:{name}"))
            .map(|q| q.into_iter().collect())
            .unwrap_or_default()
    }

    pub fn recent(&self, limit: usize) -> Vec<BusEnvelope> {
        let limit = limit.clamp(1, MAX_RING_ENVELOPES);
        let g = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out: Vec<BusEnvelope> = g.ring.iter().rev().take(limit).cloned().collect();
        out.reverse();
        out
    }
}

fn append_audit_line(path: &PathBuf, env: &BusEnvelope) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(path)
        && meta.len() > 2 * 1024 * 1024
    {
        let mut rotated = path.as_os_str().to_os_string();
        rotated.push(".1");
        let _ = std::fs::rename(path, PathBuf::from(rotated));
    }
    if let Ok(line) = serde_json::to_string(env)
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}
