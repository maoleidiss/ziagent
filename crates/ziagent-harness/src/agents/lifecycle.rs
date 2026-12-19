//! 子代理巡检维护、归档回收、交接和解、预算计量与门禁钩子。
use super::*;

pub(super) fn maintain(rt: &mut Runtime) {
    if rt.live_agents().len() <= 1 && rt.store.resource::<PendingAgentWaits>().0.is_empty() {
        return;
    }
    reconcile_handoffs(rt);

    let live_snapshot: Vec<Entity> = rt.live_agents().to_vec();
    let mut missing_roles: Vec<(Entity, String)> = Vec::new();
    let mut ended = Vec::new();
    let mut retire: Vec<(Entity, String)> = Vec::new();
    let mut idle_candidates: Vec<(u64, Entity, String, bool)> = Vec::new();

    for &entity in &live_snapshot {
        let Some(task) = rt.store.get::<AgentTask>(entity) else {
            continue;
        };
        if task.lifetime != "fork" && !rt.has_prompt_section("ziagent.worker", Some(entity)) {
            missing_roles.push((entity, task.role_prompt.clone()));
        }
        let in_turn = rt.turns.contains_key(&entity);
        if !in_turn
            && let Some(conv) = rt.store.get::<Conversation>(entity)
            && let Some((_, turn)) = conv.turns().next_back()
            && let Some(end) = turn.end.as_ref()
            && task.reported_turn != Some(turn.index)
        {
            // A mid-turn summary can replace turn.start. Use the same surviving range as artifacts.
            let text = conv.entries().skip(conv.start_of(turn.start)).rev()
                .find_map(|entry| match entry.message {
                    ChatMessage::Assistant(a) => Some(a.text()),
                    _ => None,
                })
                .unwrap_or_default();
            let (status, text) = match end {
                TurnEnd::Answered { .. } => ("completed", text),
                TurnEnd::Failed { why } => ("failed", why.clone()),
                TurnEnd::Stopped { by, .. } => (
                    "cancelled",
                    by.as_ref().map(ToString::to_string).unwrap_or(text),
                ),
            };
            ended.push((
                entity,
                task.parent.clone(),
                task.lifetime.clone(),
                task.contract.clone(),
                task.model_calls,
                task.tokens,
                task.usage_incomplete,
                turn.index,
                turn.start,
                status.to_string(),
                text,
            ));
        }
        if task.status == "running" || in_turn || has_live_children(rt, entity)
            || task.handoffs.values().any(|h| h.delivery != "delivered")
        {
            continue;
        }
        if task.reusable() {
            let last_ts = task.finished_at.max(task.active_since).max(task.created_at);
            idle_candidates.push((last_ts, entity, task.parent.clone(), task.lifetime == "bot"));
        } else if !task.handoffs.is_empty() || task.status == "interrupted" {
            retire.push((entity, task.parent.clone()));
        }
    }

    for (entity, role) in missing_roles {
        rt.set_prompt_section(
            PromptSection::new("ziagent.worker", format!("{WORKER_PROMPT}\n{role}"))
                .order(PromptSection::ORDER_ROLE)
                .dynamic()
                .for_agent(entity),
        );
    }
    let had_ended = !ended.is_empty();
    for (
        entity,
        parent,
        lifetime,
        contract,
        model_calls,
        tokens,
        usage_incomplete,
        index,
        start,
        status,
        mut text,
    ) in ended
    {
        let child_id = id(rt, entity);
        let delivery_id = format!("ziagent.handoff:{child_id}:{index}");
        crate::diagnostic::event(
            "agent.report",
            json!({"parent":parent,"child":child_id,"turn":index,"status":status,"delivery_id":delivery_id}),
        );
        let mut artifacts = Vec::new();
        let mut artifact_error = None;
        if !parent.is_empty() {
            let conversation = rt.store.get::<Conversation>(entity).unwrap();
            let entries = conversation
                .entries()
                .skip(conversation.start_of(start))
                .rev();
            let mut seen = std::collections::BTreeSet::new();
            artifacts.extend(
                crate::evidence::artifact_sources(entries, &child_id)
                    .filter(|item| seen.insert(item.reference.uri.clone()))
                    .take(16),
            );
            if text.len() > 8192 {
                let store = rt.store.resource::<ziagent_runtime::session_log::SessionStore>();
                match ziagent_memory::put_artifact(
                    store.0.as_ref(),
                    text.as_bytes(),
                    "text/plain; charset=utf-8",
                ) {
                    Ok(reference) => {
                        artifacts.insert(
                            0,
                            crate::evidence::ArtifactSource {
                                reference,
                                agent_id: child_id.clone(),
                                source: delivery_id.clone(),
                            },
                        );
                        text.truncate(text.floor_char_boundary(4096));
                    }
                    Err(error) => artifact_error = Some(error.to_string()),
                }
            }
        }
        let payload = json!({"delivery_id":delivery_id,"turn":index,"agent_id":child_id,"status":status,"summary":text,"artifacts":artifacts,"artifact_error":artifact_error,"task":contract,"usage":{"model_calls":model_calls,"tokens":tokens,"incomplete":usage_incomplete}});
        {
            let saved = rt.store.get_mut::<AgentTask>(entity).unwrap();
            saved.status = status.clone();
            saved.finished_at = now();
            saved.report = text.clone();
            saved.reported_turn = Some(index);
            for item in &artifacts {
                if !saved
                    .artifacts
                    .iter()
                    .any(|a| a.reference.uri == item.reference.uri)
                {
                    saved.artifacts.push(item.clone());
                }
            }
            if saved.artifacts.len() > 32 {
                let excess = saved.artifacts.len() - 32;
                saved.artifacts.drain(..excess);
            }
            if !parent.is_empty() {
                saved.handoffs.insert(
                    delivery_id.clone(),
                    AgentHandoff {
                        delivery_id: delivery_id.clone(),
                        parent,
                        turn: index,
                        delivery: "pending".into(),
                        payload,
                    },
                );
            }
        }
        if lifetime == "bot" {
            let _ = checkpoint_bot(rt, entity);
            let saved = rt.store.get_mut::<AgentTask>(entity).unwrap();
            let checkpoint =
                json!({"turn":saved.bot_checkpoint_turn,"error":saved.bot_checkpoint_error});
            if let Some(handoff) = saved.handoffs.get_mut(&delivery_id) {
                handoff.payload["bot_checkpoint"] = checkpoint;
            }
        }
        crate::user_hooks::fire_simple_event(
            rt,
            entity,
            crate::user_hooks::config::HookEventKind::SubagentStop,
            json!({
                "agent_type": lifetime,
                "status": status,
                "turn": index,
                "model_calls": model_calls,
                "tokens": tokens,
            }),
        );
    }
    if had_ended {
        rt.wake.notify();
    }

    let ready_waits: Vec<EffectId> = {
        let now_inst = std::time::Instant::now();
        rt.store
            .resource::<PendingAgentWaits>()
            .0
            .iter()
            .filter_map(|(&effect_id, w)| {
                let steered = rt
                    .store
                    .get::<AgentInbox>(w.caller)
                    .is_some_and(AgentInbox::has_steer_or_inform);
                let timed_out = now_inst >= w.deadline || steered;
                let done_count = w.targets.iter().filter(|t| wait_target_done(rt, t)).count();
                let finished = timed_out
                    || (w.wait_all && done_count == w.targets.len())
                    || (!w.wait_all && done_count > 0);
                finished.then_some(effect_id)
            })
            .collect()
    };
    for effect_id in ready_waits {
        let Some(w) = rt.store.resource_mut::<PendingAgentWaits>().0.remove(&effect_id) else {
            continue;
        };
        let steered = rt
            .store
            .get::<AgentInbox>(w.caller)
            .is_some_and(AgentInbox::has_steer_or_inform);
        let timed_out = (std::time::Instant::now() >= w.deadline || steered)
            && !((w.wait_all && w.targets.iter().all(|t| wait_target_done(rt, t)))
                || (!w.wait_all && w.targets.iter().any(|t| wait_target_done(rt, t))));
        let value = build_wait_result(rt, w.caller, &w.targets, w.multi, timed_out);
        consume_waited_handoffs(rt, w.caller, &w.targets);
        let target_ids: Vec<&str> = w.targets.iter().map(|t| t.agent_id.as_str()).collect();
        crate::diagnostic::event(
            "agent.wait_ended",
            json!({
                "targets": target_ids,
                "wait_all": w.wait_all,
                "timed_out": timed_out,
            }),
        );
        drop(w);
        answer_pending(rt, effect_id, Ok(value));
    }

    // 注意：此处沿用上方单遍扫描结果，但在新结束的轮次之后仍按需处理临时回收与空闲淘汰。
    for (entity, parent) in retire {
        retire_child_to_archive(rt, entity, &parent);
    }

    // 对长时间空闲或数量过多的非临时子代理（session / bot）做有界淘汰，防止长会话内存膨胀。
    let now_ts = now();
    if idle_candidates.len() > 16
        || idle_candidates
            .iter()
            .any(|(ts, ..)| now_ts.saturating_sub(*ts) >= 1800)
    {
        idle_candidates.sort_by_key(|(ts, ..)| *ts);
        let excess = idle_candidates.len().saturating_sub(16);
        for (idx, (ts, entity, parent, is_bot)) in idle_candidates.into_iter().enumerate() {
            if idx >= excess && now_ts.saturating_sub(ts) < 1800 {
                continue;
            }
            if is_bot {
                let _ = checkpoint_bot(rt, entity);
            }
            retire_child_to_archive(rt, entity, &parent);
        }
    }
}

pub(super) fn retire_child_to_archive(rt: &mut Runtime, entity: Entity, parent: &str) {
    let waited = rt
        .store
        .resource::<PendingAgentWaits>()
        .0
        .values()
        .any(|w| w.targets.iter().any(|t| t.entity == Some(entity)));
    if busy_for(rt, entity) || waited || has_live_children(rt, entity) {
        return;
    }
    let Some(parent) = find(rt, parent) else {
        return;
    };
    let parent = board_owner(rt, parent);
    let name = id(rt, entity);
    let snapshot = view(rt, entity);
    let task = &snapshot["task"];
    let effort = serialized_effort(rt, entity);
    let resume_meta = rt.store.get::<AgentTask>(entity).filter(|t| t.reusable()).map(|t| {
        json!({
            "title": t.title,
            "handle": t.handle,
            "profile": t.profile,
            "contract": t.contract,
            "role_prompt": t.role_prompt,
            "bot_name": t.bot_name,
            "bot_scope": t.bot_scope,
            "can_delegate": t.can_delegate,
            "budget": t.budget,
            "model": rt.store.get::<ModelChoice>(entity).map(|m| m.0.clone()),
            "effort": effort,
            "context_limit": rt
                .store
                .get::<crate::compaction::CompactionPreferences>(entity)
                .and_then(|p| p.context_limit),
            "max_output_tokens": rt.store.get::<MaxOutputTokens>(entity).and_then(|m| m.0),
        })
    });
    let worktree_note = rt
        .store
        .get::<AgentTask>(entity)
        .and_then(|t| t.worktree_path.clone())
        .and_then(|p| {
            let ws = rt.store.resource::<AgentEnvironment>().workspace.clone();
            crate::agent_comms::cleanup_worktree_if_clean(&ws, Path::new(&p))
        });
    let artifacts = collect_agent_artifacts(rt, entity);
    let compact = json!({
        "agent_id": name,
        "handle": snapshot["handle"],
        "retired": true,
        "retired_at_ms": ziagent_core::now_ms(),
        "busy": false,
        "task": {
            "title": task["title"],
            "profile": task["profile"],
            "lifetime": task["lifetime"],
            "status": task["status"],
            "report": task["report"].as_str().unwrap_or_default().chars().take(2000).collect::<String>(),
            "reported_turn": task["reported_turn"],
            "model_calls": task["model_calls"],
            "tokens": task["tokens"],
            "usage_incomplete": task["usage_incomplete"]
        },
        "artifacts": artifacts,
        "worktree_note": worktree_note,
        "resume_meta": resume_meta,
        "history_log": name
    });
    if !rt.store.has::<ArchivedAgents>(parent) {
        rt.store.insert(parent, ArchivedAgents::default());
    }
    let archive = rt.store.get_mut::<ArchivedAgents>(parent).unwrap();
    archive.0.insert(name.clone(), compact);
    if archive.0.len() > 64 {
        // UUID order is random; prefer evicting old one-shot reports over resumable workers.
        let (key, _) = archive.0.iter().min_by_key(|(_, a)| {
            (!a["resume_meta"].is_null(), a["retired_at_ms"].as_u64().unwrap_or(0))
        }).unwrap();
        let old = key.clone();
        archive.0.remove(&old);
        if let Some(roster) = rt.store.get_mut::<crate::agent_comms::AgentRoster>(parent)
            && let Some(h) = roster.id_to_handle.remove(&old)
        {
            roster.handle_to_id.remove(&h);
        }
    }
    if let Some(shared) = rt.store.get_resource::<crate::extensions::SharedSeen>() {
        shared.0.drop_scope(&name);
    }
    if crate::compaction::busy_for(rt, Some(entity)) {
        crate::compaction::cancel(rt, entity);
    }
    rt.retire_agent(entity);
}

pub(super) fn is_handoff_message(msg: &Incoming) -> bool {
    msg.delivery_id.as_deref().is_some_and(|id| {
        id.starts_with("ziagent.handoff:") || id.starts_with("ziagent.handoff.batch:")
    })
}

pub(super) fn mark_handoff_state(rt: &mut Runtime, entity: Entity, delivery_id: &str, state: &str) {
    let Some(task) = rt.store.get::<AgentTask>(entity) else {
        return;
    };
    let Some(prev_state) = task.handoffs.get(delivery_id).map(|h| h.delivery.as_str()) else {
        return;
    };
    if prev_state == state {
        return;
    }
    let parent_id = task.handoffs[delivery_id].parent.clone();
    let child_id = id(rt, entity);
    crate::diagnostic::event(
        "handoff.state",
        json!({"child": child_id, "parent": parent_id, "delivery_id": delivery_id, "delivery": state}),
    );
    let task = rt.store.get_mut::<AgentTask>(entity).unwrap();
    if let Some(handoff) = task.handoffs.get_mut(delivery_id) {
        handoff.delivery = state.into();
        if state == "delivered" {
            handoff.payload = Value::Null;
        }
    }
    if state == "delivered" && task.handoffs.len() > 16 {
        let mut delivered = task
            .handoffs
            .iter()
            .filter(|(_, h)| h.delivery == "delivered")
            .map(|(k, h)| (h.turn, k.clone()))
            .collect::<Vec<_>>();
        delivered.sort_by_key(|(turn, _)| *turn);
        let excess = task.handoffs.len().saturating_sub(16);
        for (_, key) in delivered.into_iter().take(excess) {
            task.handoffs.remove(&key);
        }
    }
}

pub(super) fn reconcile_handoffs(rt: &mut Runtime) {
    let mut records: Vec<(Entity, String, AgentHandoff)> = rt
        .live_agents()
        .iter()
        .copied()
        .flat_map(|entity| {
            let child_id = id(rt, entity);
            rt.store
                .get::<AgentTask>(entity)
                .map(|task| {
                    task.handoffs
                        .values()
                        .filter(|h| h.delivery != "delivered")
                        .cloned()
                        .map(|h| (entity, child_id.clone(), h))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    records.sort_by(|(_, cid_a, a), (_, cid_b, b)| {
        (&a.parent, a.turn, cid_a, &a.delivery_id).cmp(&(
            &b.parent,
            b.turn,
            cid_b,
            &b.delivery_id,
        ))
    });

    let mut by_parent: BTreeMap<String, Vec<(Entity, String, AgentHandoff)>> = BTreeMap::new();
    for item in records {
        by_parent.entry(item.2.parent.clone()).or_default().push(item);
    }

    for (parent_name, items) in by_parent {
        let Some(parent) = find(rt, &parent_name) else {
            for (entity, _, record) in items {
                mark_handoff_state(rt, entity, &record.delivery_id, "waiting_parent");
            }
            continue;
        };

        let mut to_deliver: Vec<(Entity, String, AgentHandoff)> = Vec::new();
        let mut seen_delivery_ids = std::collections::BTreeSet::new();
        let mut seen_child_turns = std::collections::BTreeSet::new();
        for (entity, child_id, record) in items {
            // 已被 wait()/purge_queued_handoffs 消费的 delivery_id 直接标记已交付，彻底杜绝重复入队。
            if rt
                .store
                .get::<AgentInbox>(parent)
                .is_some_and(|inbox| inbox.seen_deliveries.contains(&record.delivery_id))
            {
                mark_handoff_state(rt, entity, &record.delivery_id, "delivered");
                continue;
            }
            // 若父代理当前正阻塞在 `agent(action="wait")` 等待该子代理，则由 wait 结果直接交付并标记，不额外抢先入队。
            if rt
                .store
                .get_resource::<PendingAgentWaits>()
                .is_some_and(|pw| {
                    pw.0.values()
                        .any(|w| w.caller == parent && w.targets.iter().any(|t| t.entity == Some(entity)))
                })
            {
                continue;
            }
            let receipt = rt.store.get::<Conversation>(parent).and_then(|c| {
                delivery_state(c, rt.store.get::<AgentInbox>(parent), &record.delivery_id)
            });
            match receipt {
                Some(DeliveryState::Delivered) => {
                    mark_handoff_state(rt, entity, &record.delivery_id, "delivered");
                }
                Some(DeliveryState::Pending) => {
                    mark_handoff_state(rt, entity, &record.delivery_id, "queued");
                }
                None => {
                    if !seen_delivery_ids.insert(record.delivery_id.clone())
                        || !seen_child_turns.insert((child_id.clone(), record.turn))
                    {
                        continue;
                    }
                    to_deliver.push((entity, child_id, record));
                }
            }
        }

        if to_deliver.is_empty() {
            continue;
        }

        // 若父代理收件箱已有未消费的交接消息，则直接合并为同一轮次的批次 <agent_msg>，避免 N 次多余轮次。
        let mut coalesced = false;
        if let Some(inbox) = rt.store.get_mut_untracked::<AgentInbox>(parent)
            && let Some(existing) = inbox.follow_up.iter_mut().rev().find(|m| is_handoff_message(m))
        {
            let mut appended_ids = Vec::new();
            let mut appended_blocks = Vec::new();
            for (_, child_id, record) in &to_deliver {
                if existing.has_delivery_id(&record.delivery_id)
                    || inbox.seen_deliveries.contains(&record.delivery_id)
                {
                    continue;
                }
                appended_ids.push(record.delivery_id.clone());
                appended_blocks.push(format_agent_msg(child_id, record));
            }
            if !appended_blocks.is_empty() {
                if let Some(first) = existing.delivery_id.clone()
                    && !existing.delivery_ids.iter().any(|d| d == &first)
                {
                    existing.delivery_ids.insert(0, first);
                }
                for did in &appended_ids {
                    if !existing.delivery_ids.iter().any(|d| d == did) {
                        existing.delivery_ids.push(did.clone());
                    }
                    inbox.seen_deliveries.insert(did.clone());
                }
                if let Some(ziagent_runtime::agent::MessagePart::Text(text)) =
                    existing.parts.first_mut()
                {
                    text.push_str("\n\n");
                    text.push_str(&appended_blocks.join("\n\n"));
                } else {
                    existing.parts.push(ziagent_runtime::agent::MessagePart::Text(
                        appended_blocks.join("\n\n"),
                    ));
                }
                let batch_head = existing
                    .delivery_id
                    .as_deref()
                    .or_else(|| appended_ids.first().map(String::as_str))
                    .unwrap_or("batch");
                existing.author = Author::agent(
                    "ziagent.handoffs",
                    Some(RequestId(format!("ziagent.handoff.batch:{batch_head}"))),
                );
            }
            coalesced = true;
        }

        if !coalesced {
            if to_deliver.len() == 1 {
                let (_, child_id, record) = &to_deliver[0];
                let m2m = format_agent_msg(child_id, record);
                let _ = rt.deliver(
                    parent,
                    Incoming::new(m2m, DeliveryMode::Queue)
                        .with_author(Author::agent(
                            child_id.clone(),
                            Some(RequestId(record.delivery_id.clone())),
                        ))
                        .with_delivery_id(record.delivery_id.clone()),
                );
            } else {
                let all_ids: Vec<String> = to_deliver
                    .iter()
                    .map(|(_, _, r)| r.delivery_id.clone())
                    .collect();
                let combined: String = to_deliver
                    .iter()
                    .map(|(_, cid, r)| format_agent_msg(cid, r))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let batch_id = format!("ziagent.handoff.batch:{}", all_ids[0]);
                let _ = rt.deliver(
                    parent,
                    Incoming::new(combined, DeliveryMode::Queue)
                        .with_author(Author::agent("ziagent.handoffs", Some(RequestId(batch_id))))
                        .with_delivery_id(all_ids[0].clone())
                        .with_delivery_ids(all_ids),
                );
            }
        }

        for (entity, _, record) in to_deliver {
            mark_handoff_state(rt, entity, &record.delivery_id, "queued");
        }
    }
}

pub(super) fn recover_restored_tasks(rt: &mut Runtime) {
    let candidates: Vec<Entity> = rt.live_agents().to_vec();
    for entity in candidates {
        let Some(task) = rt.store.get::<AgentTask>(entity) else {
            continue;
        };
        if task.status != "running" {
            continue;
        }
        if rt.turns.contains_key(&entity) || ziagent_runtime::execution::busy(rt, entity) {
            continue;
        }
        let unreported = rt.store.get::<Conversation>(entity).is_some_and(|conv| {
            conv.turns()
                .next_back()
                .is_some_and(|(_, t)| t.end.is_some() && task.reported_turn != Some(t.index))
        });
        if !unreported && let Some(task) = rt.store.get_mut::<AgentTask>(entity) {
            task.status = "interrupted".into();
        }
    }
}

pub(super) fn checkpoint_bot(rt: &mut Runtime, entity: Entity) -> Result<(), String> {
    let task_snapshot = rt
        .store
        .get::<AgentTask>(entity)
        .filter(|task| task.lifetime == "bot")
        .cloned()
        .ok_or("checkpoint only applies to Bots")?;
    let result: Result<(u64, Option<PathBuf>, String), String> = (|| {
        let conversation = rt.store.get::<Conversation>(entity).ok_or("Bot missing conversation")?;
        let turn = conversation
            .turns()
            .next_back()
            .filter(|(_, t)| t.end.is_some())
            .map(|(_, t)| t.index)
            .ok_or("Bot has no finished turns yet")?;
        let log = rt
            .store
            .resource::<ziagent_runtime::session_log::SessionLog>()
            .clone();
        let agent_id = id(rt, entity);
        let current = rt.store.get_mut_untracked::<Conversation>(entity).unwrap();
        log.save_agent(&agent_id, &mut current.0)
            .map_err(|e| e.to_string())?;
        let bot_folder = task_snapshot
            .bot_name
            .as_deref()
            .filter(|n| valid_bot_name(n))
            .and_then(|name| {
                let scope = if task_snapshot.bot_scope.is_empty() {
                    "project"
                } else {
                    task_snapshot.bot_scope.as_str()
                };
                bot_root(rt, scope).ok().map(|root| root.join(name))
            });
        let session_id = rt
            .store
            .get_resource::<SessionIdentity>()
            .map(|s| s.id.clone())
            .unwrap_or_default();
        Ok((turn, bot_folder, session_id))
    })();
    match result {
        Ok((turn, bot_folder, session_id)) => {
            let should_meter = task_snapshot.bot_checkpoint_turn != Some(turn);
            if should_meter && let Some(folder) = bot_folder {
                let session_ref = format!("{session_id}:{}", id(rt, entity));
                if let Err(err) = update_bot_stats(
                    &folder,
                    task_snapshot.model_calls,
                    task_snapshot.tokens,
                    &session_ref,
                ) {
                    let msg = format!("Bot stats save failed: {err}; retry checkpoint after fixing");
                    if let Some(task) = rt.store.get_mut::<AgentTask>(entity) {
                        task.bot_checkpoint_error = Some(msg.clone());
                    }
                    return Err(msg);
                }
            }
            let task = rt
                .store
                .get_mut::<AgentTask>(entity)
                .ok_or("Bot task not found")?;
            task.bot_checkpoint_turn = Some(turn);
            task.bot_checkpoint_error = None;
            Ok(())
        }
        Err(e) => {
            let e = format!("Bot session save failed: {e}; retry checkpoint after fixing");
            if let Some(task) = rt.store.get_mut::<AgentTask>(entity) {
                task.bot_checkpoint_error = Some(e.clone());
            }
            Err(e)
        }
    }
}

pub(super) fn balanced_prefix(
    messages: &[std::sync::Arc<ChatMessage>],
    max_tokens: Option<usize>,
) -> Vec<ChatMessage> {
    let mut open_calls: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut balanced_ends: Vec<usize> = Vec::new();
    for (idx, msg) in messages.iter().enumerate() {
        match msg.as_ref() {
            ChatMessage::Assistant(a) => {
                for call in a.tool_calls() {
                    open_calls.insert(call.id.wire().into_owned());
                }
            }
            ChatMessage::User { content } => {
                for item in content.iter() {
                    if let ziagent_core::message::UserContent::ToolResult(res) = item {
                        open_calls.remove(res.call.wire().as_ref());
                    }
                }
            }
            _ => {}
        }
        if open_calls.is_empty() {
            balanced_ends.push(idx + 1);
        }
    }
    let Some(&last_balanced) = balanced_ends.last() else {
        return Vec::new();
    };
    let Some(limit) = max_tokens else {
        return messages[..last_balanced]
            .iter()
            .map(|m| (**m).clone())
            .collect();
    };
    let total = ziagent_memory::estimate_tokens(&messages[..last_balanced]) as usize;
    if total <= limit {
        return messages[..last_balanced]
            .iter()
            .map(|m| (**m).clone())
            .collect();
    }
    let counter = ziagent_memory::HeuristicTokenCounter::default();
    let mut kept_tokens = 0usize;
    let mut start = last_balanced;
    let mut prev_end = 0usize;
    let mut candidates = Vec::new();
    for &end in &balanced_ends {
        candidates.push((prev_end, end));
        prev_end = end;
    }
    for (seg_start, seg_end) in candidates.into_iter().rev() {
        let seg_tokens: usize = messages[seg_start..seg_end]
            .iter()
            .map(|m| counter.count(m))
            .sum();
        if kept_tokens > 0 && kept_tokens + seg_tokens > limit {
            break;
        }
        kept_tokens += seg_tokens;
        start = seg_start;
    }
    messages[start..last_balanced]
        .iter()
        .map(|m| (**m).clone())
        .collect()
}

pub(super) fn format_agent_msg(child_id: &str, record: &AgentHandoff) -> String {
    let p = &record.payload;
    let status = p["status"].as_str().unwrap_or("completed");
    let calls = p["usage"]["model_calls"].as_u64().unwrap_or(0);
    let tokens = p["usage"]["tokens"].as_u64().unwrap_or(0);
    let summary = p["summary"].as_str().unwrap_or_default();
    let mut out = format!(
        "<agent_msg from=\"{child_id}\" status=\"{status}\" turn=\"{}\" delivery_id=\"{}\" model_calls=\"{calls}\" tokens=\"{tokens}\">\n{summary}",
        record.turn, record.delivery_id
    );
    if let Some(arts) = p["artifacts"].as_array().filter(|a| !a.is_empty()) {
        out.push_str("\n<artifacts>");
        out.push_str(&Value::Array(arts.clone()).to_string());
        out.push_str("</artifacts>");
    }
    if let Some(err) = p["artifact_error"].as_str() {
        out.push_str(&format!("\n<artifact_error>{err}</artifact_error>"));
    }
    if !p["bot_checkpoint"].is_null() {
        out.push_str(&format!("\n<bot_checkpoint>{}</bot_checkpoint>", p["bot_checkpoint"]));
    }
    out.push_str("\n</agent_msg>");
    out
}

pub(super) fn meter_model_start(rt: &mut Runtime, owner: Entity, effect: u64) {
    let mut agent = owner;
    loop {
        if let Some(task) = rt.store.get_mut::<AgentTask>(agent)
            && task.metered.insert(effect)
        {
            task.model_calls = task.model_calls.saturating_add(1);
        }
        match rt.store.get::<SpawnedBy>(agent) {
            Some(p) => agent = p.parent(),
            None => break,
        }
    }
}

pub(super) fn review_usage(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    if !settled.is_model_call {
        return;
    }
    let effect = settled.effect_id.as_u64();
    meter_model_start(rt, settled.agent, effect);
    let usage = match settled.outcome {
        Ok(Answered::Completion(r)) => Some(r.usage),
        _ => None,
    };
    let mut agent = settled.agent;
    loop {
        if let Some(task) = rt.store.get_mut::<AgentTask>(agent)
            && task.usage_metered.insert(effect)
        {
            if let Some(tokens) = usage.and_then(|u| {
                u.total_tokens
                    .or_else(|| Some(u.input_tokens?.saturating_add(u.output_tokens?)))
            }) {
                task.tokens = task.tokens.saturating_add(tokens);
            } else {
                task.usage_incomplete = true;
            }
        }
        match rt.store.get::<SpawnedBy>(agent) {
            Some(parent) => agent = parent.parent(),
            None => break,
        }
    }
}

pub(crate) fn real(path: &Path) -> PathBuf {
    use ziagent_tools::workspace::Workspace;
    ziagent_tools::workspace::Local.canonical(path)
}

/// 当子代理显式设置了预算（默认不施加额外限制）时，在接近或到达最后允许轮次时温和提醒并优雅收口，避免硬撞 gate 丢失前序进展。
pub(super) fn prepare_budget(rt: &mut Runtime, agent: Entity, model: &mut ModelRequest) -> PrepareAction {
    let Some(task) = rt.store.get::<AgentTask>(agent) else {
        return PrepareAction::Continue;
    };
    let b = &task.budget;
    if b.max_model_calls.is_none() && b.max_tokens.is_none() && b.timeout_secs.is_none() {
        return PrepareAction::Continue;
    }
    let started = if task.active_since == 0 {
        task.created_at
    } else {
        task.active_since
    };
    let elapsed = now().saturating_sub(started);
    let final_call = task.model_calls > 0
        && (b.max_model_calls.is_some_and(|n| task.model_calls + 1 >= n)
            || b.max_tokens
                .is_some_and(|n| task.tokens.saturating_mul(100) >= n.saturating_mul(85))
            || b.timeout_secs
                .is_some_and(|n| n > 15 && elapsed.saturating_add(15) >= n));
    if final_call {
        // 保持 HTTP tools 列表字节冻结，不清空 tools 击穿最后收口轮次的 KV Cache。
        model.overlay.push(ziagent_core::completion::Section::new(
            "ziagent.budget",
            "Final wrap-up turn: budget reached, do NOT call any tools. Summarize verified facts, `path:line` refs, completed changes, and remaining items immediately.",
        ));
        return PrepareAction::Continue;
    }
    let mut hints = Vec::new();
    if let Some(n) = b.max_model_calls {
        let rem = n.saturating_sub(task.model_calls);
        if rem <= 2 {
            hints.push(format!("model calls {}/{n} ({rem} left)", task.model_calls));
        }
    }
    if let Some(n) = b.max_tokens
        && task.tokens.saturating_mul(100) >= n.saturating_mul(70)
    {
        hints.push(format!("tokens {}/{n}", task.tokens));
    }
    if let Some(n) = b.timeout_secs
        && elapsed.saturating_mul(100) >= n.saturating_mul(75)
    {
        hints.push(format!("elapsed {elapsed}/{n}s"));
    }
    if !hints.is_empty() {
        model.overlay.push(ziagent_core::completion::Section::new(
            "ziagent.budget",
            format!("Budget notice: {} — converge and deliver key results.", hints.join(" · ")),
        ));
    }
    PrepareAction::Continue
}

pub(super) fn gate(rt: &mut Runtime, ctx: &GateContext<'_>) -> GateVerdict {
    let is_model = matches!(ctx.target, GateTarget::ModelCall { .. });
    let mut agent = ctx.agent;
    let mut refusal = None;
    loop {
        if let Some(task) = rt.store.get::<AgentTask>(agent) {
            if is_model
                && (task
                    .budget
                    .max_model_calls
                    .is_some_and(|n| task.model_calls >= n)
                    || task
                        .budget
                        .max_tokens
                        .is_some_and(|n| task.tokens >= n))
            {
                refusal = Some("任务预算已用完，或已设 Token 上限但用量无法核验".into());
            }
            if task.budget.timeout_secs.is_some_and(|n| {
                now().saturating_sub(if task.active_since == 0 {
                    task.created_at
                } else {
                    task.active_since
                }) >= n
            }) {
                refusal = Some("任务时限已到".into());
            }
        }
        match rt.store.get::<SpawnedBy>(agent) {
            Some(parent) => agent = parent.parent(),
            None => break,
        }
    }
    if let Some(why) = refusal {
        GateVerdict::Refuse(why)
    } else {
        if is_model {
            meter_model_start(rt, ctx.agent, ctx.effect_id.as_u64());
        }
        GateVerdict::Allow
    }
}
