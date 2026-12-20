//! 子代理等待（`wait`）、产物收集与交接消息消费。
use super::*;

pub(crate) fn is_target_active(rt: &Runtime, target: Entity) -> bool {
    rt.turns.contains_key(&target)
        || rt
            .store
            .get::<AgentInbox>(target)
            .is_some_and(AgentInbox::has_pending)
}

pub(super) fn is_swarm_peer(rt: &Runtime, caller: Entity, target: Entity) -> bool {
    let root = board_owner(rt, caller);
    board_owner(rt, target) == root
        && rt
            .store
            .get::<crate::strategies::StrategyState>(root)
            .is_some_and(|s| s.swarm)
}

pub(super) fn has_live_children(rt: &Runtime, entity: Entity) -> bool {
    rt.store
        .get::<Spawned>(entity)
        .is_some_and(|children| children.0.iter().any(|&c| rt.store.has::<Agent>(c)))
}

pub(super) fn inherit_or_get<T: Send + Sync + Clone + Default + 'static>(
    rt: &Runtime,
    entity: Entity,
    caller: Entity,
    fork: bool,
) -> T {
    let primary = rt.store.get::<T>(entity);
    if fork {
        primary.or_else(|| rt.store.get::<T>(caller)).cloned().unwrap_or_default()
    } else {
        primary.cloned().unwrap_or_default()
    }
}

pub(super) fn serialized_effort(rt: &Runtime, entity: Entity) -> Option<String> {
    let setting = rt.store.get::<ReasoningSetting>(entity)?;
    match setting.0? {
        ziagent_core::completion::Reasoning::Off => Some("off".to_owned()),
        ziagent_core::completion::Reasoning::Effort(e) => Some(e.as_str().to_owned()),
        ziagent_core::completion::Reasoning::Budget { tokens } => Some(format!("{tokens} tokens")),
        other => Some(format!("{other:?}").to_lowercase()),
    }
}

pub(super) fn wait_target_done(rt: &Runtime, target: &WaitTarget) -> bool {
    let Some(entity) = target.entity.filter(|&e| rt.store.has::<Agent>(e)) else {
        return true;
    };
    let changed = rt
        .store
        .get::<AgentTask>(entity)
        .is_some_and(|t| t.reported_turn != target.previous);
    !target.initially_active || changed || !is_target_active(rt, entity)
}

pub(super) fn collect_agent_artifacts(
    rt: &Runtime,
    entity: Entity,
) -> Vec<crate::evidence::ArtifactSource> {
    let cid = id(rt, entity);
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut push_unique = |item: crate::evidence::ArtifactSource| {
        if seen.insert(item.reference.uri.clone()) {
            out.push(item);
        }
    };
    if let Some(task) = rt.store.get::<AgentTask>(entity) {
        for item in &task.artifacts {
            push_unique(item.clone());
        }
        for h in task.handoffs.values().rev() {
            if let Ok(list) = serde_json::from_value::<Vec<crate::evidence::ArtifactSource>>(
                h.payload["artifacts"].clone(),
            ) {
                for item in list {
                    push_unique(item);
                }
            }
        }
    }
    if let Some(conv) = rt.store.get::<Conversation>(entity) {
        for item in crate::evidence::artifact_sources(conv.entries().rev(), &cid) {
            push_unique(item);
        }
    }
    if let Some(ledger) = rt.store.get::<crate::scripts::ScriptLedger>(entity) {
        for script in ledger.0.values().rev() {
            if let Some(reference) = script.result.clone() {
                push_unique(crate::evidence::ArtifactSource {
                    reference,
                    agent_id: cid.clone(),
                    source: format!("script:{}", script.id),
                });
            }
            for reference in &script.sub_artifacts {
                push_unique(crate::evidence::ArtifactSource {
                    reference: reference.clone(),
                    agent_id: cid.clone(),
                    source: format!("script_call:{}", script.id),
                });
            }
        }
    }
    out.truncate(32);
    out
}

fn compact_wait_view(mut v: Value, arts: Vec<crate::evidence::ArtifactSource>) -> Value {
    let Some(obj) = v.as_object_mut() else {
        return v;
    };
    let mut summary = obj
        .get("task")
        .and_then(|t| t.get("report"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if summary.is_none() {
        summary = obj
            .get("task")
            .and_then(|t| t.get("handoffs"))
            .and_then(Value::as_object)
            .and_then(|m| m.values().next_back())
            .and_then(|h| h.get("payload"))
            .and_then(|p| p.get("summary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if summary.is_none() {
        summary = obj
            .get("partial_text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if let Some(s) = summary {
        obj.insert("summary".into(), json!(s));
    }
    // 消除 wait 返回体在 items / task.report / task.handoffs 中的 3 倍报告重复膨胀
    obj.remove("items");
    obj.remove("partial_reasoning_summary");
    if let Some(task_obj) = obj.get_mut("task").and_then(Value::as_object_mut) {
        task_obj.remove("report");
        if let Some(handoffs) = task_obj.get("handoffs").and_then(Value::as_object) {
            let count = handoffs.len();
            task_obj.insert("handoff_count".into(), json!(count));
        }
        task_obj.remove("handoffs");
        task_obj.remove("artifacts");
    }
    if !arts.is_empty() {
        obj.insert("artifacts".into(), json!(arts));
    }
    v
}

pub(super) fn wait_target_view(rt: &Runtime, caller: Entity, target: &WaitTarget) -> Value {
    if let Some(entity) = target.entity.filter(|&e| rt.store.has::<Agent>(e)) {
        let v = receipt_view(rt, entity);
        let arts = collect_agent_artifacts(rt, entity);
        return compact_wait_view(v, arts);
    }
    if let Some(archived) = rt
        .store
        .get::<ArchivedAgents>(board_owner(rt, caller))
        .and_then(|a| a.0.get(&target.agent_id))
    {
        return compact_wait_view(archived.clone(), Vec::new());
    }
    json!({
        "agent_id": target.agent_id,
        "retired": true,
        "busy": false,
    })
}

pub(super) fn strip_agent_msg_blocks(text: &str, delivered_ids: &[String]) -> String {
    let mut kept = Vec::new();
    let mut cursor = text;
    while let Some(start) = cursor.find("<agent_msg ") {
        let before = cursor[..start].trim();
        if !before.is_empty() {
            kept.push(before.to_owned());
        }
        let rest = &cursor[start..];
        let end = rest
            .find("</agent_msg>")
            .map(|i| i + "</agent_msg>".len())
            .unwrap_or(rest.len());
        let block = &rest[..end];
        let matched = delivered_ids
            .iter()
            .any(|did| block.contains(&format!("delivery_id=\"{did}\"")));
        if !matched {
            kept.push(block.to_owned());
        }
        cursor = &rest[end..];
    }
    let tail = cursor.trim();
    if !tail.is_empty() {
        kept.push(tail.to_owned());
    }
    kept.join("\n\n")
}

pub(super) fn purge_queued_handoffs(rt: &mut Runtime, parent: Entity, delivered_ids: &[String]) {
    let Some(inbox) = rt.store.get_mut_untracked::<AgentInbox>(parent) else {
        return;
    };
    for did in delivered_ids {
        inbox.seen_deliveries.insert(did.clone());
    }
    let existing = std::mem::take(&mut inbox.follow_up);
    for mut msg in existing {
        if !is_handoff_message(&msg) {
            inbox.follow_up.push_back(msg);
            continue;
        }
        let mut all_ids = Vec::new();
        if let Some(did) = &msg.delivery_id {
            all_ids.push(did.clone());
        }
        for did in &msg.delivery_ids {
            if !all_ids.iter().any(|seen| seen == did) {
                all_ids.push(did.clone());
            }
        }
        let remaining: Vec<String> = all_ids
            .iter()
            .filter(|did| !delivered_ids.iter().any(|d| d == *did))
            .cloned()
            .collect();
        if remaining.is_empty() {
            continue;
        }
        if remaining.len() == all_ids.len() {
            inbox.follow_up.push_back(msg);
            continue;
        }
        for part in &mut msg.parts {
            if let ziagent_runtime::agent::MessagePart::Text(t) = part {
                *t = strip_agent_msg_blocks(t, delivered_ids);
            }
        }
        msg.parts.retain(|p| match p {
            ziagent_runtime::agent::MessagePart::Text(t) => !t.trim().is_empty(),
            _ => true,
        });
        if msg.parts.is_empty() {
            continue;
        }
        msg.delivery_id = remaining.first().cloned();
        msg.delivery_ids = remaining;
        inbox.follow_up.push_back(msg);
    }
}

pub(super) fn consume_waited_handoffs(rt: &mut Runtime, caller: Entity, targets: &[WaitTarget]) {
    let caller_id = id(rt, caller);
    let mut delivered_ids = Vec::new();
    for target in targets {
        if !wait_target_done(rt, target) {
            continue;
        }
        let Some(entity) = target.entity.filter(|&e| rt.store.has::<Agent>(e)) else {
            continue;
        };
        let dids: Vec<String> = rt
            .store
            .get::<AgentTask>(entity)
            .map(|t| {
                t.handoffs
                    .values()
                    .filter(|h| h.parent == caller_id && h.delivery != "delivered")
                    .map(|h| h.delivery_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for did in dids {
            mark_handoff_state(rt, entity, &did, "delivered");
            delivered_ids.push(did);
        }
    }
    if !delivered_ids.is_empty() {
        purge_queued_handoffs(rt, caller, &delivered_ids);
    }
}

pub(super) fn build_wait_result(
    rt: &Runtime,
    caller: Entity,
    targets: &[WaitTarget],
    multi: bool,
    timed_out: bool,
) -> Value {
    if !multi {
        let mut agent = wait_target_view(rt, caller, &targets[0]);
        agent["timed_out"] = json!(timed_out);
        return agent;
    }
    let mut agents = Vec::with_capacity(targets.len());
    let mut completed = Vec::new();
    let mut unsuccessful = Vec::new();
    let mut pending = Vec::new();
    for target in targets {
        let agent = wait_target_view(rt, caller, target);
        if wait_target_done(rt, target) {
            // Keep completed as the compatibility set of all settled IDs, not just successes.
            completed.push(&target.agent_id);
            if matches!(agent["task"]["status"].as_str(), Some("failed" | "cancelled" | "interrupted")) {
                unsuccessful.push(&target.agent_id);
            }
        } else {
            pending.push(&target.agent_id);
        }
        agents.push(agent);
    }
    let all_done = pending.is_empty();
    json!({
        "agents": agents,
        "completed": completed,
        "unsuccessful": unsuccessful,
        "pending": pending,
        "all_done": all_done,
        "timed_out": timed_out,
    })
}

pub(super) fn handle_wait(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    let caller = call.agent;
    let (multi, raw_ids): (bool, Vec<String>) = if let Some(ids) = &args.agent_ids {
        (true, ids.clone())
    } else if let Some(id) = &args.agent_id {
        (false, vec![id.clone()])
    } else {
        return Err("wait requires agent_id or non-empty agent_ids".into());
    };
    let owner_root = board_owner(rt, caller);
    let mut requested = Vec::with_capacity(raw_ids.len());
    let mut seen_ids = std::collections::BTreeSet::new();
    for raw_id in raw_ids {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            return Err("wait agent_ids cannot contain empty entries".into());
        }
        let resolved = crate::agent_comms::resolve_target_id(rt, owner_root, trimmed);
        if seen_ids.insert(resolved.clone()) {
            requested.push(resolved);
        }
    }
    if requested.is_empty() {
        return Err("wait requires agent_id or non-empty agent_ids".into());
    }

    let mut targets = Vec::with_capacity(requested.len());
    for req_id in requested {
        if let Some(target) = find(rt, &req_id) {
            if target == caller {
                return Err("cannot wait on self".into());
            }
            if !permitted(rt, caller, target) && !is_swarm_peer(rt, caller, target) {
                return Err("agent is outside coordination scope".into());
            }
            let previous = rt.store.get::<AgentTask>(target).and_then(|t| t.reported_turn);
            let initially_active = is_target_active(rt, target);
            targets.push(WaitTarget {
                entity: Some(target),
                agent_id: req_id,
                previous,
                initially_active,
            });
        } else if rt
            .store
            .get::<ArchivedAgents>(owner_root)
            .is_some_and(|a| a.0.contains_key(&req_id))
        {
            targets.push(WaitTarget {
                entity: None,
                agent_id: req_id,
                previous: None,
                initially_active: false,
            });
        } else {
            return Err(format!("wait: agent {req_id:?} not found; use spawned IDs or @handles, not failed shards"));
        }
    }

    let mut waits: BTreeMap<Entity, Vec<Entity>> = BTreeMap::new();
    for w in rt.store.resource::<PendingAgentWaits>().0.values() {
        waits
            .entry(w.caller)
            .or_default()
            .extend(w.targets.iter().filter_map(|t| t.entity));
    }
    let mut stack: Vec<Entity> = targets.iter().filter_map(|t| t.entity).collect();
    let mut visited = std::collections::BTreeSet::new();
    while let Some(cursor) = stack.pop() {
        if cursor == caller {
            return Err("wait would form a deadlock cycle; use message or status".into());
        }
        if visited.insert(cursor)
            && let Some(nexts) = waits.get(&cursor)
        {
            stack.extend(nexts.iter().copied());
        }
    }

    let wait_all = if multi {
        args.wait_all.unwrap_or(true)
    } else {
        true
    };
    let done_count = targets.iter().filter(|t| !t.initially_active).count();
    let already_done =
        (wait_all && done_count == targets.len()) || (!wait_all && done_count > 0);
    let wait_ms = args.wait_ms.unwrap_or(90_000).min(300_000);
    if already_done || wait_ms == 0 {
        let out = build_wait_result(
            rt,
            caller,
            &targets,
            multi,
            !already_done && wait_ms == 0,
        );
        consume_waited_handoffs(rt, caller, &targets);
        return Ok(Some(out));
    }

    let target_ids: Vec<&str> = targets.iter().map(|t| t.agent_id.as_str()).collect();
    crate::diagnostic::event(
        "agent.wait_started",
        json!({
            "caller": id(rt, caller),
            "targets": target_ids,
            "wait_all": wait_all,
            "wait_ms": wait_ms,
            "request_id": call.effect_id.as_u64(),
        }),
    );
    let delay = std::time::Duration::from_millis(wait_ms);
    let timer = rt.schedule_wake(delay);
    rt.store.resource_mut::<PendingAgentWaits>().0.insert(
        call.effect_id,
        AwaitAgent {
            caller,
            multi,
            wait_all,
            targets,
            deadline: std::time::Instant::now() + delay,
            timer: Some(timer),
        },
    );
    Ok(None)
}
