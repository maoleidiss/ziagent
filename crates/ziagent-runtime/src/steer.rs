//! 运行期 `Steer` 无损软收口、工具协作让渡与待发输入控制。

use ziagent_core::completion::{
    AssistantContent, CompletionRequest, Message, MessagePhase,
};
use ziagent_core::conversation::Author;
use ziagent_core::effect::Disposition;
use ziagent_core::error::{ErrorKind, ErrorReport};
use ziagent_core::message::{AssistantMessage, Origin};
use ziagent_core::now_ms;
use ziagent_core::providers::registry::Format;
use ziagent_core::tool::YieldSignal;

use crate::agent::{
    AgentInbox, Connection, Conversation, DeliveryMode, Incoming, RuntimeTelemetry,
};
use crate::engine::Runtime;
use crate::execution;
use crate::store::Entity;

fn fallback_origin(conn: Option<&Connection>) -> Option<Origin> {
    let conn = conn?;
    let api = match conn.spec.format() {
        Some(Format::Gemini) => "gemini",
        Some(Format::Anthropic) => "anthropic",
        Some(Format::OpenAi) | None => "openai_chat",
    };
    Some(Origin::new(
        api,
        conn.spec.provider.vendor(),
        conn.spec.id.clone(),
    ))
}

impl Runtime {
    /// 抽回指定待发输入（覆盖 `Steer` / `Queue` / `Inform`）。
    pub fn recall_pending_input(&mut self, agent: Entity, target: &str) -> Option<Incoming> {
        let recalled = self
            .store
            .get_mut_untracked::<AgentInbox>(agent)
            .and_then(|inbox| inbox.recall_by_id(target));
        if recalled.is_some() {
            self.needs_maintenance = true;
            self.wake.notify();
        }
        recalled
    }

    /// 将排队中的 `Queue` 输入提升为 `Steer`（立即触发插话软收口/工具让渡）。
    pub fn promote_pending_input(&mut self, agent: Entity, target: &str) -> bool {
        let promoted = self
            .store
            .get_mut_untracked::<AgentInbox>(agent)
            .is_some_and(|inbox| inbox.promote_to_steer(target));
        if promoted {
            self.on_steer_delivered(agent);
            self.needs_maintenance = true;
            self.wake.notify();
        }
        promoted
    }

    pub(crate) fn on_steer_delivered(&mut self, agent: Entity) {
        let Some(turn) = self.turns.get_mut(&agent) else {
            return;
        };
        turn.yield_signal.trigger();
        if turn.tool_slots.is_empty()
            && turn.backoff_abort.is_some()
            && let Some(handle) = turn.backoff_abort.take()
        {
            handle.abort();
            turn.backoff_until = None;
            turn.waiting_for_network = None;
        }
    }

    pub(crate) fn maybe_soft_yield_steered_turns(&mut self) {
        let targets: Vec<Entity> = self
            .turns
            .iter()
            .filter(|&(&agent, ref turn)| {
                self.store
                    .get::<AgentInbox>(agent)
                    .is_some_and(|inbox| !inbox.steer.is_empty())
                    && turn.tool_slots.is_empty()
                    && !turn.has_pre_dispatched()
                    && turn.partial.calls.is_empty()
                    && turn.held_model_request.is_none()
                    && turn.queued_slot_order.is_none()
                    && (turn.model_effect.is_some() || turn.backoff_until.is_none())
            })
            .map(|(&agent, _)| agent)
            .collect();
        for agent in targets {
            self.soft_yield_turn_for_steer(agent);
        }
    }

    fn soft_yield_turn_for_steer(&mut self, agent: Entity) {
        let Some((
            turn_id,
            old_effect,
            connection,
            started_ms,
            first_item_ms,
            execution,
            captured_origin,
            partial,
        )) = self.turns.get_mut(&agent).map(|turn| {
            if let Some(a) = turn.model_abort.take() {
                a.abort();
            }
            if let Some(a) = turn.backoff_abort.take() {
                a.abort();
            }
            turn.backoff_until = None;
            turn.waiting_for_network = None;
            turn.retries = 0;
            turn.stream_timing = None;
            turn.reported_usage = None;
            turn.yield_signal = YieldSignal::new();
            (
                turn.turn_id,
                turn.model_effect.take(),
                turn.model_connection.take(),
                turn.model_started_ms.take(),
                turn.first_item_ms.take(),
                turn.model_execution.take(),
                turn.model_origin.take(),
                std::mem::take(&mut turn.partial),
            )
        }) else {
            return;
        };

        if old_effect.is_some() {
            execution::record_settled_with_model(
                &self.store,
                execution,
                "completion",
                None,
                Disposition::Superseded,
                &Err(ErrorReport::new(
                    ErrorKind::Cancelled,
                    "steered_soft_yield",
                )),
                None,
                started_ms,
                now_ms(),
                first_item_ms,
                None,
                false,
                connection.as_ref(),
                false,
            );
        }

        let mut content = Vec::new();
        if !partial.reasoning.trim().is_empty() {
            content.push(AssistantContent::reasoning(partial.reasoning));
        }
        if !partial.text.trim().is_empty() {
            content.push(AssistantContent::text(partial.text));
        }
        if !content.is_empty()
            && let Some(conv) = self.store.get_mut_untracked::<Conversation>(agent)
        {
            let origin = captured_origin.or_else(|| fallback_origin(connection.as_ref()));
            let msg = AssistantMessage::new(content).with_origin(origin);
            conv.0.push(Message::Assistant(msg));
        }
        self.launch_model_step(agent, turn_id);
    }

    pub(crate) fn drain_steer_for_held_turn(
        &mut self,
        agent: Entity,
        req: &mut crate::hooks::ModelRequest,
    ) {
        self.drain_steer_and_reset_yield(agent);
        if let Some(history) = self.hydrated_request_view(agent) {
            req.history = Some(history);
        }
    }

    /// 主动向当前运行中的阻塞工具发送协作后台让渡信号（供桌面端/CLI `转后台` 原位按钮直接调用）。
    pub fn yield_active_tools(&mut self, agent: Entity) -> bool {
        let Some(turn) = self.turns.get_mut(&agent) else {
            return false;
        };
        if turn.tool_slots.iter().all(|s| s.settled) && !turn.has_pre_dispatched() {
            return false;
        }
        turn.yield_signal.trigger();
        self.needs_maintenance = true;
        self.wake.notify();
        true
    }

    /// 防早停终态门禁：当模型明确标为 `MessagePhase::Commentary` 却漏发工具调用时，受熔断（最多 2 次）续接推进。
    pub(crate) fn handle_commentary_continuation(
        &mut self,
        agent: Entity,
        turn_id: u64,
        assistant: &AssistantMessage,
    ) -> bool {
        if assistant.phase != Some(MessagePhase::Commentary) {
            return false;
        }
        let Some(turn) = self.turns.get_mut(&agent) else {
            return false;
        };
        if turn.commentary_continues >= 2 {
            return false;
        }
        turn.commentary_continues += 1;
        let mut tel = self
            .store
            .get::<RuntimeTelemetry>(agent)
            .cloned()
            .unwrap_or_default();
        tel.premature_stop_catches += 1;
        self.store.insert(agent, tel);
        let msg = Incoming::new(
            "You emitted an intermediate progress update (`phase: commentary`) without a tool call; returning text without tool calls ends the turn prematurely. Continue executing the next tool step directly, or provide the complete final answer if all work and verification are done.",
            DeliveryMode::Steer,
        )
        .with_author(Author::ziagent());
        self.commit_incoming_messages(agent, vec![msg]);
        self.launch_model_step(agent, turn_id);
        true
    }

    /// 正常回合结束前触发 `on_turn_stop` 钩子：带连续续推上限与无进展双熔断，用户手动停止绝不进入此处。
    pub(crate) fn handle_turn_stop_hooks(
        &mut self,
        agent: Entity,
        turn_id: u64,
        assistant: &AssistantMessage,
    ) -> bool {
        if self.hooks.turn_stop.is_empty() {
            return false;
        }
        let Some((turn_index, consecutive, no_tool_streak, tools_called)) =
            self.turns.get(&agent).map(|t| {
                (
                    t.index,
                    t.stop_continuation_count,
                    t.stop_no_tool_streak,
                    t.tools_called_in_turn,
                )
            })
        else {
            return false;
        };
        if consecutive >= self.max_stop_continuations || no_tool_streak >= 2 {
            self.notices.push(crate::agent::Notice::warn(
                agent,
                format!(
                    "TurnStop 钩子触发防死循环熔断（连续续推 {consecutive} 次 / 无工具进展 {no_tool_streak} 次），已放行正常收口。"
                ),
            ));
            return false;
        }
        // 若共享 Run 预算已耗尽，不再允许 TurnStop 续推
        if let Some(owner) = crate::execution::owner(&self.store, agent)
            && self
                .store
                .get::<crate::execution::RunState>(owner)
                .is_some_and(|r| r.0.failure.is_some())
        {
            return false;
        }
        let final_text = assistant.text();
        let ctx = crate::hooks::TurnStopContext {
            agent,
            turn_id,
            turn_index,
            final_text: &final_text,
            stop_hook_active: consecutive > 0,
            consecutive_continuations: consecutive,
            tools_called_in_turn: tools_called,
        };
        match self.run_turn_stop_hooks(&ctx) {
            crate::hooks::TurnStopVerdict::Allow => false,
            crate::hooks::TurnStopVerdict::Continue {
                message,
                source,
                delivery_id,
            } => {
                if message.trim().is_empty() {
                    return false;
                }
                if let Some(turn) = self.turns.get_mut(&agent) {
                    turn.stop_continuation_count = turn.stop_continuation_count.saturating_add(1);
                    turn.stop_no_tool_streak = turn.stop_no_tool_streak.saturating_add(1);
                }
                let mut incoming = Incoming::new(message, DeliveryMode::Steer)
                    .with_author(Author::plugin(if source.trim().is_empty() {
                        "ziagent.turn_stop".to_owned()
                    } else {
                        source
                    }));
                if let Some(did) = delivery_id {
                    incoming = incoming.with_delivery_id(did);
                }
                self.commit_incoming_messages(agent, vec![incoming]);
                self.launch_model_step(agent, turn_id);
                true
            }
        }
    }

    pub(crate) fn record_tool_batch_telemetry(
        &mut self,
        agent: Entity,
        call_count: usize,
        is_orchestrator_only: bool,
    ) {
        if call_count == 0 {
            return;
        }
        let mut tel = self
            .store
            .get::<RuntimeTelemetry>(agent)
            .cloned()
            .unwrap_or_default();
        tel.tool_batches += 1;
        if is_orchestrator_only {
            // v26：编排器外层那 1 次调用不再计入 total_tool_calls / recent_batch_sizes，
            // 内部真实子调用由 record_ptc_subcalls 在结算时计入，避免「1 次 ptc 裹 8 个读取」
            // 在遥测里被记为一批 1 次调用的低并发，也避免外层 + 子调用重复计数。
            tel.consecutive_single_tool_steps = 0;
        } else {
            tel.total_tool_calls += call_count as u64;
            tel.consecutive_single_tool_steps = if call_count == 1 {
                tel.consecutive_single_tool_steps.saturating_add(1)
            } else {
                0
            };
            tel.recent_batch_sizes.push(call_count.min(u8::MAX as usize) as u8);
            if tel.recent_batch_sizes.len() > 6 {
                let drop_n = tel.recent_batch_sizes.len() - 6;
                tel.recent_batch_sizes.drain(..drop_n);
            }
        }
        self.store.insert(agent, tel);
    }

    /// 记录一次 `ptc` 脚本内部真实子调用数（v26）。
    /// 此前编排器内部工作量完全不进遥测：`is_orchestrator_only` 批次既不清零也不算低并发，
    /// 于是「把 2–10 个读取/搜索塞进 ptc」在遥测里永远是一批 1 次调用，质量层彻底失明。
    pub(crate) fn record_ptc_subcalls(&mut self, agent: Entity, subcalls: u32) {
        if subcalls == 0 {
            return;
        }
        let mut tel = self
            .store
            .get::<RuntimeTelemetry>(agent)
            .cloned()
            .unwrap_or_default();
        tel.recent_ptc_subcalls
            .push(subcalls.min(u8::MAX as u32) as u8);
        if tel.recent_ptc_subcalls.len() > 6 {
            let drop_n = tel.recent_ptc_subcalls.len() - 6;
            tel.recent_ptc_subcalls.drain(..drop_n);
        }
        tel.ptc_subcall_total = tel.ptc_subcall_total.saturating_add(u64::from(subcalls));
        tel.total_tool_calls = tel.total_tool_calls.saturating_add(u64::from(subcalls));
        tel.last_ptc_subcalls = subcalls;
        tel.last_ptc_subcalls_batch = tel.tool_batches;
        self.store.insert(agent, tel);
    }

    /// 每次发送前校验静态前缀与历史前缀的逐条指纹，精准捕捉任何意外击穿 KV Cache 的退化。
    /// 利用 `Arc<Message>` 指针缓存 O(1) 跳过未变更历史消息，并用零分配流式 FNV 避免大字符串拷贝。
    pub(crate) fn record_request_cache_telemetry(&mut self, agent: Entity, req: &CompletionRequest) {
        let mut static_h = fnv_init();
        for tool in &req.tools {
            fnv_str(&mut static_h, tool.name.as_str());
            fnv_str(&mut static_h, &tool.description);
            let _ = serde_json::to_writer(FnvWriter(&mut static_h), &tool.parameters);
            fnv_sep(&mut static_h);
        }
        let prev = self.store.get::<RuntimeTelemetry>(agent);
        let prev_ptrs = prev.map(|t| t.last_history_ptrs.as_slice()).unwrap_or(&[]);
        let prev_hashes = prev.map(|t| t.last_history_hashes.as_slice()).unwrap_or(&[]);

        // 计算到最后一个稳定历史断点为止的前缀指纹（排除末尾动态 overlay）
        let stable_non_sys_cap = req
            .cache_points
            .iter()
            .filter_map(|p| match *p {
                ziagent_core::completion::CachePoint::Messages(n) => Some(n),
                _ => None,
            })
            .max();
        let cap_hint = stable_non_sys_cap
            .unwrap_or(req.chat_history.len())
            .min(req.chat_history.len());
        let mut history_hashes = Vec::with_capacity(cap_hint);
        let mut history_ptrs = Vec::with_capacity(cap_hint);
        let mut non_sys_seen = 0usize;
        for msg in &req.chat_history {
            if let Message::System { content } = msg.as_ref() {
                fnv_str(&mut static_h, content);
                continue;
            }
            non_sys_seen += 1;
            if stable_non_sys_cap.is_some_and(|cap| non_sys_seen > cap) {
                break;
            }
            let idx = history_hashes.len();
            let ptr = std::sync::Arc::as_ptr(msg) as usize;
            let mh = if idx < prev_ptrs.len() && idx < prev_hashes.len() && prev_ptrs[idx] == ptr {
                prev_hashes[idx]
            } else {
                let mut h = fnv_init();
                let _ = serde_json::to_writer(FnvWriter(&mut h), msg.as_ref());
                fnv_sep(&mut h);
                h
            };
            history_hashes.push(mh);
            history_ptrs.push(ptr);
        }

        let mut tel = self
            .store
            .get::<RuntimeTelemetry>(agent)
            .cloned()
            .unwrap_or_default();
        if let Some(prev_static) = tel.last_static_hash {
            if prev_static != static_h {
                tel.cache_break_count += 1;
                tel.last_cache_break_reason = Some("static_tools_or_system_changed".into());
            } else if !tel.last_history_hashes.is_empty() {
                let common = tel.last_history_hashes.len().min(history_hashes.len());
                let diverged = tel.last_history_hashes[..common] != history_hashes[..common]
                    || history_hashes.len() < tel.last_history_hashes.len();
                if diverged {
                    tel.cache_break_count += 1;
                    tel.last_cache_break_reason = Some("history_prefix_mutated".into());
                }
            }
        }
        tel.last_static_hash = Some(static_h);
        tel.last_history_hashes = history_hashes;
        tel.last_history_ptrs = history_ptrs;
        self.store.insert(agent, tel);
    }
}

struct FnvWriter<'a>(&'a mut u64);

impl std::io::Write for FnvWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for &b in buf {
            *self.0 ^= u64::from(b);
            *self.0 = self.0.wrapping_mul(0x100000001b3);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const fn fnv_init() -> u64 {
    0xcbf29ce484222325
}

fn fnv_sep(hash: &mut u64) {
    *hash ^= 0xff;
    *hash = hash.wrapping_mul(0x100000001b3);
}

fn fnv_str(hash: &mut u64, text: &str) {
    for &b in text.as_bytes() {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
    fnv_sep(hash);
}
