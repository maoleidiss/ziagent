//! 回合结束采集可复核的工具观测、Bot 统计与定期淘汰。回合应答不是验收。
use crate::evolution::{
    ExperienceEntry, global_evolution_workspace, prune_underperforming, record_experience, same_dir,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use ziagent_core::{
    completion::Message as ChatMessage,
    conversation::EntryRef,
    message::{CallId, UserContent},
    tool::{ExitStatus, content_hash},
};
use ziagent_runtime::prelude::*;

#[derive(Clone, Default, Serialize, Deserialize)]
struct RecordedTurns(u64);

#[derive(Clone, Default, Serialize, Deserialize)]
struct BotTurnMeter(u64);

pub fn install(rt: &mut Runtime) {
    rt.store.register_saved_component::<RecordedTurns>(
        "ziagent_harness::evolution::RecordedTurns",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<BotTurnMeter>(
        "ziagent_harness::evolution::BotTurnMeter",
        ForkRule::Never,
    );
    rt.hooks.on_pre_tick(observe_turns);
}

// Path equality is deliberately narrow. An exact retry is a lead, not proof
// of a fix. No arguments, paths, or script text are stored in the pattern key.
#[derive(Default)]
struct TurnSignals {
    failed: BTreeSet<String>,
    succeeded: BTreeSet<String>,
    errors: Vec<String>,
    failed_targets: BTreeSet<(String, String)>,
    retried: BTreeSet<(String, String)>,
    failed_in_batch: BTreeSet<(String, String)>,
    pending: BTreeMap<CallId, (String, Option<String>, bool)>,
    model_calls: u64,
    tokens: u64,
}

impl TurnSignals {
    fn observe(&mut self, entry: EntryRef<'_>) {
        self.tokens =
            self.tokens
                .saturating_add(
                    ziagent_memory::estimate_tokens(std::slice::from_ref(entry.message)) as u64,
                );
        match entry.message {
            ChatMessage::Assistant(a) => {
                self.model_calls = self.model_calls.saturating_add(1);
                self.pending.clear();
                self.failed_in_batch.clear();
                let mut seen = BTreeSet::new();
                for call in a.tool_calls() {
                    if !seen.insert(call.id.clone()) {
                        self.pending.remove(&call.id);
                        continue;
                    }
                    let name = call.function.name.as_str();
                    let args = &call.function.arguments;
                    // Discovery, retrieval, and script inspection are not execution.
                    if matches!(
                        name,
                        "tool_search" | "artifact" | "probe" | "session_status"
                    ) || name == "ptc"
                        && (args.get("dry_run").and_then(|v| v.as_bool()) == Some(true)
                            || args
                                .get("action")
                                .and_then(|v| v.as_str())
                                .is_some_and(|a| a != "execute"))
                    {
                        continue;
                    }
                    let path = args
                        .get("path")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned);
                    // Freeze eligibility when issued. A sibling result cannot be a response
                    // to a failure it had not yet seen, regardless of settlement order.
                    let retry = path.as_ref().is_some_and(|path| {
                        self.failed_targets
                            .contains(&(name.to_owned(), path.clone()))
                    });
                    self.pending
                        .insert(call.id.clone(), (name.to_owned(), path, retry));
                }
            }
            ChatMessage::User { content } => {
                for part in content {
                    let UserContent::ToolResult(res) = part else {
                        continue;
                    };
                    let Some((name, path, retry)) = self.pending.remove(&res.call) else {
                        continue;
                    };
                    if res.name != name {
                        continue;
                    }
                    let exit = entry
                        .facts
                        .iter()
                        .find(|(id, _)| **id == res.call)
                        .and_then(|(_, facts)| facts.get::<ExitStatus>().ok().flatten());
                    if res.is_error || exit.is_some_and(|s| !s.success()) {
                        if let Some(path) = path {
                            let target = (name.clone(), path);
                            self.retried.remove(&target);
                            self.failed_in_batch.insert(target.clone());
                            self.failed_targets.insert(target);
                        }
                        if self.errors.len() < 8 {
                            let raw = res
                                .content
                                .iter()
                                .filter_map(|part| part.as_text())
                                .collect::<Vec<_>>()
                                .join(" ");
                            let (safe, _) = crate::user_hooks::redact_sensitive_text(&raw);
                            let sig = format!(
                                "{name}:{}",
                                safe.split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .chars()
                                    .take(80)
                                    .collect::<String>()
                            );
                            if !self.errors.contains(&sig) {
                                self.errors.push(sig);
                            }
                        }
                        self.failed.insert(name);
                    } else {
                        if retry && let Some(path) = path {
                            let target = (name.clone(), path);
                            if !self.failed_in_batch.contains(&target) {
                                self.retried.insert(target);
                            }
                        }
                        self.succeeded.insert(name);
                    }
                }
            }
            ChatMessage::System { .. } => {}
        }
    }

    fn experience(self, outcome: &str, now_ms: u64) -> Option<ExperienceEntry> {
        let failed_tools: Vec<_> = self.failed.into_iter().collect();
        let succeeded_tools: Vec<_> = self.succeeded.into_iter().collect();
        let (pattern_key, summary) = if !failed_tools.is_empty() {
            if outcome == "answered" && !self.retried.is_empty() {
                let names: Vec<_> = self
                    .retried
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                (
                    format!(
                        "retry_candidate:{}:{}",
                        failed_tools.join("+"),
                        names.join("+")
                    ),
                    format!(
                        "后续调用在同一路径返回成功：{}；目标是否恢复待复验",
                        names.join("、")
                    ),
                )
            } else {
                (
                    format!("pitfall:{}", failed_tools.join("+")),
                    format!("观测到调用失败：{}；未确认恢复", failed_tools.join("、")),
                )
            }
        } else if outcome == "answered"
            && (succeeded_tools.len() >= 3 || succeeded_tools.iter().any(|n| n == "ptc"))
        {
            (
                format!("workflow:{}", succeeded_tools.join("+")),
                format!("工具共现（无序，未验收）：{}", succeeded_tools.join("、")),
            )
        } else {
            return None;
        };
        // No turn-level positive/negative skill attribution. PTC records real
        // exposure at execution; loading, mentioning and answering prove no benefit.
        Some(ExperienceEntry {
            id: content_hash(pattern_key.as_bytes()).0[..12].to_owned(),
            timestamp_ms: now_ms,
            pattern_key,
            failed_tools,
            succeeded_tools,
            summary,
            outcome: outcome.into(),
            error_signatures: self.errors,
            ..Default::default()
        })
    }
}

/// 返回所有当前空闲且最新已结算回合尚未被指定标记组件记录的代理实体。
pub(crate) fn idle_agents_with_new_turn<M: 'static>(
    rt: &Runtime,
    recorded_of: impl Fn(&M) -> u64,
) -> Vec<Entity> {
    rt.live_agents()
        .iter()
        .copied()
        .filter(|&e| {
            !rt.turns.contains_key(&e)
                && rt.store.get::<Conversation>(e).is_some_and(|conv| {
                    conv.turns().next_back().is_some_and(|(_, turn)| {
                        turn.end.is_some()
                            && !rt
                                .store
                                .get::<M>(e)
                                .is_some_and(|m| recorded_of(m) >= turn.index + 1)
                    })
                })
        })
        .collect()
}

fn observe_turns(rt: &mut Runtime) {
    let Some(workspace) = rt
        .store
        .get_resource::<crate::extensions::RuntimePaths>()
        .map(|p| p.workspace.clone())
    else {
        return;
    };
    for entity in idle_agents_with_new_turn::<RecordedTurns>(rt, |r| r.0) {
        let Some(conv) = rt.store.get::<Conversation>(entity) else {
            continue;
        };
        let Some((_, turn)) = conv.turns().next_back() else {
            continue;
        };
        let Some(turn_end) = turn.end.as_ref() else {
            continue;
        };
        let outcome = match turn_end {
            ziagent_core::conversation::TurnEnd::Answered { .. } => "answered",
            ziagent_core::conversation::TurnEnd::Failed { .. } => "failed",
            ziagent_core::conversation::TurnEnd::Stopped { .. } => "stopped",
        };
        let mut signals = TurnSignals::default();
        for entry in conv.entries().skip_while(|e| e.id != turn.start) {
            signals.observe(entry);
        }

        // 持久 Bot 统计更新（覆盖普通默认 Bot、1v1 单聊、群聊、定时 Bot；子代理 Bot 仍由 checkpoint_bot 计量避免重复）。
        let next_idx = turn.index + 1;
        if !rt.store.has::<crate::agents::AgentTask>(entity)
            && let Some(identity) = rt.store.get::<crate::agents::BotIdentity>(entity).cloned()
            && !rt
                .store
                .get::<BotTurnMeter>(entity)
                .is_some_and(|m| m.0 >= next_idx)
        {
            let session_ref = rt
                .store
                .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
                .map(|s| s.id.clone())
                .unwrap_or_default();
            let _ = crate::agents::update_bot_stats_for_identity_in_rt(
                rt,
                &identity.scope,
                &identity.name,
                signals.model_calls.max(1),
                signals.tokens,
                &session_ref,
            );
            rt.store.insert(entity, BotTurnMeter(next_idx));
        }

        let now_ms = ziagent_core::now_ms();
        rt.store.insert(entity, RecordedTurns(next_idx));

        // 定期自动淘汰低效/长期失用或试用期失败的进化产物
        if next_idx % 10 == 0 {
            let mut auto_retired: Vec<String> =
                prune_underperforming(&workspace, now_ms).unwrap_or_default();
            if let Some(global_ws) = global_evolution_workspace()
                && !same_dir(&workspace, &global_ws)
                && let Ok(more) = prune_underperforming(&global_ws, now_ms)
            {
                for r in more {
                    if !auto_retired.contains(&r) {
                        auto_retired.push(r);
                    }
                }
            }
            // v16: 自动退休必须给回执——与手动 prune 同款 rsi_ack 提示段，
            // 否则系统悄悄淘汰了技能、模型事后在账本里才发现（无感 RSI 的黑箱感）。
            if !auto_retired.is_empty() {
                rt.set_prompt_section(
                    PromptSection::new(
                        "ziagent.rsi_ack",
                        format!(
                            "自进化自动淘汰已生效：{} 个技能退役（{}）。用 evolve status 的 summary 可查账。",
                            auto_retired.len(),
                            auto_retired.join(", ")
                        ),
                    )
                    .order(19)
                    .dynamic()
                    .for_agent(entity),
                );
            }
        }

        // Keep collecting leads and drafting; never auto-promote by co-occurrence count.
        if let Some(entry) = signals.experience(outcome, now_ms) {
            let _ = record_experience(&workspace, &entry);
            if let Some(global_ws) = global_evolution_workspace()
                && !same_dir(&workspace, &global_ws)
            {
                let _ = record_experience(&global_ws, &entry);
            }
        }
    }
}

#[cfg(test)]
#[path = "evolution_observer_tests.rs"]
mod tests;
