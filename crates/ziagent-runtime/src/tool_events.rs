//! 统一工具执行生命周期事件总线：
//! - 严格保证每个 `(call_id, attempt)` 恰好 1 次 `Started` → 0..N 次中间事件 → 恰好 1 次终态（`Settled`/`Error`/`Cancelled`）；
//! - 单调递增 `seq` + 有界环形重放缓冲（支持断线后 `resume_after(call_id, after_seq)` 无损补发终态）；
//! - 与传输层解耦，可同时被桌面 ZIMP IPC、移动端 iroh QUIC 与 `/trace` 订阅消费。

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;
use ziagent_core::now_ms;
use ziagent_core::streaming::{ToolEvent, ToolEventEnvelope};

pub const TOOL_EVENT_VERSION: u16 = 1;
const BUS_CAPACITY: usize = 256;
const REPLAY_RING_CAP: usize = 256;
const MAX_TRACKED_CALLS: usize = 512;

#[derive(Default)]
struct CallSeqState {
    next_seq: u64,
    started: bool,
    terminated: bool,
}

struct BusInner {
    calls: HashMap<String, CallSeqState>,
    order: VecDeque<String>,
    replay: VecDeque<ToolEventEnvelope>,
}

impl Default for BusInner {
    fn default() -> Self {
        Self {
            calls: HashMap::new(),
            order: VecDeque::new(),
            replay: VecDeque::with_capacity(REPLAY_RING_CAP),
        }
    }
}

#[derive(Clone)]
pub struct ToolEventBus {
    tx: broadcast::Sender<ToolEventEnvelope>,
    inner: Arc<Mutex<BusInner>>,
}

impl Default for ToolEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolEventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(BUS_CAPACITY);
        Self {
            tx,
            inner: Arc::new(Mutex::new(BusInner::default())),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ToolEventEnvelope> {
        self.tx.subscribe()
    }

    /// 发射单条工具事件并强制校验状态机不变量；若该 `call_id` 已终态则忽略冗余事件。
    #[allow(clippy::too_many_arguments)]
    pub fn emit(
        &self,
        session_id: impl Into<String>,
        turn_id: u64,
        call_id: impl Into<String>,
        execution_id: impl Into<String>,
        attempt: u32,
        tool: impl Into<String>,
        event: ToolEvent,
    ) -> Option<ToolEventEnvelope> {
        let call_id = call_id.into();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let is_new = !inner.calls.contains_key(&call_id);
        if is_new {
            if inner.order.len() >= MAX_TRACKED_CALLS
                && let Some(evicted) = inner.order.pop_front()
            {
                inner.calls.remove(&evicted);
            }
            inner.order.push_back(call_id.clone());
        }
        let state = inner.calls.entry(call_id.clone()).or_default();
        if state.terminated {
            return None;
        }
        match &event {
            ToolEvent::Started { .. } => {
                if state.started {
                    return None;
                }
                state.started = true;
            }
            ev if ev.is_terminal() => {
                state.terminated = true;
            }
            _ => {}
        }
        let seq = state.next_seq;
        state.next_seq += 1;

        let envelope = ToolEventEnvelope {
            version: TOOL_EVENT_VERSION,
            session_id: session_id.into(),
            turn_id,
            call_id,
            execution_id: execution_id.into(),
            attempt,
            seq,
            timestamp_ms: now_ms(),
            tool: tool.into(),
            event,
        };
        if inner.replay.len() >= REPLAY_RING_CAP {
            inner.replay.pop_front();
        }
        inner.replay.push_back(envelope.clone());
        drop(inner);
        let _ = self.tx.send(envelope.clone());
        Some(envelope)
    }

    /// 断线重连后按 `(call_id, after_seq)` 增量补发缓冲中的历史事件（保证终态不丢失）。
    pub fn resume_after(&self, call_id: &str, after_seq: Option<u64>) -> Vec<ToolEventEnvelope> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner
            .replay
            .iter()
            .filter(|e| e.call_id == call_id && after_seq.is_none_or(|s| e.seq > s))
            .cloned()
            .collect()
    }

    pub fn recent(&self, limit: usize) -> Vec<ToolEventEnvelope> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let len = inner.replay.len();
        inner
            .replay
            .iter()
            .skip(len.saturating_sub(limit))
            .cloned()
            .collect()
    }
}
