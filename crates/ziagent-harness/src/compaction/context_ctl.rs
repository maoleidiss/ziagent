//! 紧急压缩、上下文树/回退/撤销与世代交接。
use super::*;

pub(super) fn emergency_compact(rt: &mut Runtime, agent: Entity) -> Result<(), String> {
    rt.store.remove::<CompactionCooldown>(agent);
    ziagent_runtime::cold_offload::hydrate_live_in_place(&mut rt.store, agent);
    let mut state = rt
        .store
        .get::<Conversation>(agent)
        .map(|c| continuation::previous(c))
        .unwrap_or_default();
    if state.summary.is_empty() {
        state.summary = "## Goal & Invariants\nContinue current work and check the latest user input (emergency truncation recovery)".into();
    }
    tracked(rt, agent, &mut state);
    attach_pinned_objective(rt, agent, &mut state);
    crate::quality::attach_pinned_constraints(rt, agent, &mut state);
    // 严格向前回溯至合法对话边界，绝不截断在 User(ToolResult) 中间造成孤立 tool_result 触发 Provider HTTP 400。
    let keep_from = {
        let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
        let msgs = conv.messages();
        let from = memory::summarized_prefix(conv);
        if msgs.len() <= from + 1 {
            return Err("无法进一步紧急压缩".into());
        }
        let mut idx = msgs.len() - 1;
        while idx > from {
            let is_safe_start = match msgs[idx].as_ref() {
                ziagent_core::completion::Message::User { content } => !content
                    .iter()
                    .any(|p| matches!(p, ziagent_core::message::UserContent::ToolResult(_))),
                ziagent_core::completion::Message::Assistant(_) => false,
                ziagent_core::completion::Message::System { .. } => false,
            };
            if is_safe_start {
                break;
            }
            idx -= 1;
        }
        if idx > from {
            conv.id(idx)
        } else {
            // 若整个未压缩区全部处于单轮工具循环内且没有可安全拆分的纯用户边界，则将整段压入摘要后由摘要续接。
            None
        }
    };
    let (before_tokens, after_tokens, replaced, summary_id) = {
        let conv = rt.store.get_mut::<Conversation>(agent).ok_or("Agent不存在")?;
        let end = keep_from.and_then(|id| conv.index_of(id)).unwrap_or(conv.messages().len());
        let replaced: Vec<ziagent_core::conversation::Entry> = (0..end).filter_map(|i| conv.entry(i)).collect();
        let before = memory::estimate_tokens(conv.messages());
        continuation::attach(conv, 0..end, &mut state);
        memory::apply_summary(conv, keep_from, &state).ok_or("紧急截断锚点无效")?;
        let summary_id = conv.id(0);
        let after = memory::estimate_tokens(conv.messages());
        (before, after, replaced, summary_id)
    };
    record_compacted_ui(rt, agent, summary_id, replaced);
    sync_tracked_from_summary(rt, agent, &state.tracked);
    complete(rt, agent, before_tokens.saturating_sub(after_tokens));
    Ok(())
}

pub(super) fn entry_preview(message: &ziagent_core::completion::Message) -> String {
    match message {
        ziagent_core::completion::Message::System { content } => content.clone(),
        ziagent_core::completion::Message::User { content } => content
            .iter()
            .filter_map(|item| match item {
                ziagent_core::message::UserContent::Text(t) => Some(t.text.clone()),
                ziagent_core::message::UserContent::ToolResult(r) => {
                    let body = r
                        .content
                        .iter()
                        .map(|c| c.to_text("[media]"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    Some(format!("{}: {body}", r.name.as_str()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        ziagent_core::completion::Message::Assistant(a) => a
            .content
            .iter()
            .filter_map(|item| match item {
                ziagent_core::completion::AssistantContent::Text(t) => Some(t.text.clone()),
                ziagent_core::completion::AssistantContent::ToolCall(tc) => {
                    Some(format!("call:{}", tc.function.name.as_str()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// 查看当前会话树节点与压缩/编辑可逆记录。
pub fn context_tree(rt: &Runtime, agent: Entity) -> Result<Value, String> {
    let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
    let nodes: Vec<Value> = conv
        .entries()
        .map(|entry| {
            let role = match entry.message {
                ziagent_core::completion::Message::System { .. } => "system",
                ziagent_core::completion::Message::User { content } => {
                    if content.iter().any(|c| {
                        matches!(c, ziagent_core::message::UserContent::ToolResult(_))
                    }) {
                        "tool_result"
                    } else {
                        "user"
                    }
                }
                ziagent_core::completion::Message::Assistant(a) => {
                    if a.tool_calls().next().is_some() {
                        "assistant_tool_call"
                    } else {
                        "assistant"
                    }
                }
            };
            let preview_raw = entry_preview(entry.message);
            let preview: String = preview_raw.chars().take(80).collect();
            json!({
                "id": entry.id.to_string(),
                "index": entry.index,
                "role": role,
                "author": entry.author.map(|a| a.kind.clone()),
                "preview": preview,
            })
        })
        .collect();
    let edits: Vec<Value> = conv
        .asides()
        .filter(|(_, a)| {
            matches!(
                a.kind.as_str(),
                CLEAR_RECORD | REWIND_RECORD | FOLD_RECORD | HANDOVER_RECORD | memory::COMPACTED
            )
        })
        .map(|(id, a)| {
            json!({
                "aside_id": format!("{id:?}"),
                "kind": a.kind,
                "value": a.value,
            })
        })
        .collect();
    Ok(json!({
        "context_tree": {
            "count": nodes.len(),
            "nodes": nodes,
            "edits": edits,
        }
    }))
}

/// 可逆上下文编辑：将对话回退到指定 `MessageId`（包含该消息），移除部分归档至 Aside 且不丢失原日志。
pub fn rewind_to(rt: &mut Runtime, agent: Entity, target: MessageId) -> Result<usize, String> {
    rewind_at_with_files(rt, agent, target, false, false).map(|(n, _)| n)
}

/// 可逆上下文编辑：将对话回退到指定 `MessageId` 之前（移除该消息及其后续），供前端编辑重发。
pub fn rewind_before(rt: &mut Runtime, agent: Entity, target: MessageId) -> Result<usize, String> {
    rewind_at_with_files(rt, agent, target, true, false).map(|(n, _)| n)
}

/// 代码与上下文同步回退：当 `restore_files = true` 时，同步将 `cut_from` 之后由 `write`/`edit` 修改的文件恢复到修改前状态（未篡改保护）。
pub fn rewind_at_with_files(
    rt: &mut Runtime,
    agent: Entity,
    target: MessageId,
    before: bool,
    restore_files: bool,
) -> Result<(usize, crate::checkpoints::FileRollbackReport), String> {
    if crate::agents::busy_for(rt, agent) {
        return Err("请在当前任务完成后编辑上下文".into());
    }
    let store = rt.store.resource::<SessionStore>().0.clone();
    let (removed_count, entries_bytes, cut_from, anchor) = {
        let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
        let at = conv.index_of(target).ok_or("找不到目标消息 ID")?;
        let cut_from = if before { at } else { at + 1 };
        if cut_from > 0
            && let Err(err) = ziagent_core::conversation::pairing::validate(&conv.messages()[..cut_from])
        {
            return Err(format!(
                "不能回退到未闭合的工具调用或结果中间（{err}）；请选择工具结果或回复消息 ID"
            ));
        }
        let msgs = conv.messages();
        if cut_from >= msgs.len() {
            return Ok((0, crate::checkpoints::FileRollbackReport::default()));
        }
        let anchor = cut_from.checked_sub(1).and_then(|i| conv.id(i));
        let (entries_bytes, removed_count, _) = archive_slice_bytes(conv, cut_from..msgs.len())?;
        (removed_count, entries_bytes, cut_from, anchor)
    };
    let artifact = memory::put_artifact(store.as_ref(), &entries_bytes, "application/json")
        .map_err(|e| e.to_string())?;
    let conv = rt.store.get_mut::<Conversation>(agent).ok_or("Agent不存在")?;
    let spliced = conv.splice(cut_from.., [], memory::summary_author());
    conv.add_aside(Aside::new(
        REWIND_RECORD,
        memory::summary_author(),
        json!({ "target": anchor, "removed": spliced.removed, "artifact": artifact }),
    ));
    let file_report = if restore_files {
        crate::checkpoints::rollback_files_for_rewind(rt, agent, cut_from)
    } else {
        crate::checkpoints::FileRollbackReport::default()
    };
    mark_stale(rt, agent);
    Ok((removed_count, file_report))
}


pub fn undo(rt: &mut Runtime, agent: Entity) -> Result<(), String> {
    if crate::agents::busy_for(rt, agent) {
        return Err("请在当前任务完成后撤销压缩".into());
    }
    let store = rt.store.resource::<SessionStore>().0.clone();
    let name = rt.store.get::<AgentId>(agent).ok_or("Agent不存在")?.0.clone();
    let (id, kind, value) = {
        let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
        conv.asides()
            .rev()
            .find(|(_, a)| {
                matches!(
                    a.kind.as_str(),
                    CLEAR_RECORD
                        | REWIND_RECORD
                        | FOLD_RECORD
                        | HANDOVER_RECORD
                        | memory::COMPACTED
                )
            })
            .map(|(id, a)| (id, a.kind.clone(), a.value.clone()))
            .ok_or("没有可撤销的压缩或上下文编辑")?
    };
    if kind == CLEAR_RECORD {
        let archived: Vec<Archived> = serde_json::from_value(value).map_err(|e| e.to_string())?;
        let mut originals = BTreeMap::new();
        {
            let conv = rt.store.get::<Conversation>(agent).unwrap();
            for item in archived {
                let entry: Entry = serde_json::from_slice(
                    &memory::read_artifact(store.as_ref(), &item.artifact)
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                let now = conv
                    .index_of(item.id)
                    .and_then(|i| conv.messages().get(i))
                    .ok_or("归档消息已不在视图；先撤销后续摘要")?;
                if content_hash(&serde_json::to_vec(now).map_err(|e| e.to_string())?) != item.after
                {
                    return Err("归档后消息已变化，未覆盖当前视图".into());
                }
                originals.insert(item.id, entry.message.as_ref().clone());
            }
        }
        let conv = rt.store.get_mut::<Conversation>(agent).unwrap();
        conv.edit_each(memory::summary_author(), |e| originals.remove(&e.id));
        conv.remove_aside(id);
    } else if kind == REWIND_RECORD {
        let target: Option<MessageId> = serde_json::from_value(value["target"].clone())
            .map_err(|e| format!("回退记录缺少目标 ID：{e}"))?;
        let entries = read_archived_entries(store.as_ref(), &value["artifact"], "回退记录")?;
        let conv = rt.store.get_mut::<Conversation>(agent).unwrap();
        let valid_tail = match target {
            Some(t) => conv.index_of(t).ok_or("回退目标消息已不在视图中，无法恢复")? + 1 == conv.messages().len(),
            None => conv.messages().is_empty(),
        };
        if !valid_tail {
            return Err("回退后已追加新对话，请先回退后续消息再恢复".into());
        }
        let len = conv.messages().len();
        conv.restore(len..len, entries, memory::summary_author());
        conv.remove_aside(id);
    } else if matches!(kind.as_str(), FOLD_RECORD | HANDOVER_RECORD) {
        let inserted_id: MessageId = serde_json::from_value(value["inserted_id"].clone())
            .map_err(|e| format!("折叠/交接记录缺少锚点 ID：{e}"))?;
        let entries = read_archived_entries(store.as_ref(), &value["artifact"], "折叠/交接记录")?;
        let conv = rt.store.get_mut::<Conversation>(agent).unwrap();
        let at = conv
            .index_of(inserted_id)
            .ok_or("折叠/交接摘要消息已不在当前视图中，请先撤销更晚的压缩")?;
        conv.restore(at..=at, entries, memory::summary_author());
        conv.remove_aside(id);
    } else {
        memory::undo_summary(
            rt.store.get_mut::<Conversation>(agent).unwrap(),
            store.as_ref(),
            &name,
            memory::summary_author(),
        )
        .map_err(|e| e.to_string())?;
    }
    mark_stale(rt, agent);
    rt.store.remove::<CompactionCooldown>(agent);
    crate::quality::clear_compaction_resumed(rt, agent);
    Ok(())
}

pub(super) fn turn_end_idx(conv: &Conversation, next_index: u64, safe_end: usize) -> usize {
    conv.turns()
        .find(|(_, next)| next.index == next_index)
        .and_then(|(_, next)| conv.index_of(next.start))
        .unwrap_or(safe_end)
        .min(safe_end)
}

pub(super) fn safe_completed_boundary(rt: &Runtime, agent: Entity, conv: &Conversation) -> usize {
    if rt.turns.contains_key(&agent) {
        if let Some((_, active)) = conv.turns().next_back()
            && active.end.is_none()
            && let Some(idx) = conv.index_of(active.start)
        {
            return idx;
        }
    }
    conv.messages().len()
}

/// 返回 `(completed_turns_end, in_turn_safe_end)`：
/// 在长工具链的当前轮次内，`completed_turns_end + 1 .. in_turn_safe_end` 为已闭环的前序工具步骤区间（不含当前轮起始用户消息与当前执行批）。
pub(super) fn safe_fold_boundaries(rt: &Runtime, agent: Entity, conv: &Conversation) -> (usize, usize) {
    let completed = safe_completed_boundary(rt, agent, conv);
    let msgs = conv.messages();
    if !rt.turns.contains_key(&agent) || completed >= msgs.len() {
        return (completed, completed);
    }
    let Some(last_asst) = msgs[completed..]
        .iter()
        .rposition(|m| matches!(m.as_ref(), ziagent_core::completion::Message::Assistant(_)))
        .map(|rel| completed + rel)
    else {
        return (completed, completed);
    };
    let in_turn_end = if last_asst > completed + 1 {
        last_asst
    } else {
        completed
    };
    (completed, in_turn_end)
}

pub(super) fn completed_turn_spans(conv: &Conversation, safe_end: usize) -> Vec<(u64, usize, usize)> {
    conv.turns()
        .filter(|(_, turn)| turn.end.is_some())
        .filter_map(|(_, turn)| {
            let start = conv.index_of(turn.start)?;
            let end = turn_end_idx(conv, turn.index + 1, safe_end);
            (start < end).then_some((turn.index, start, end))
        })
        .collect()
}

pub fn context_status(rt: &Runtime, agent: Entity) -> Result<Value, String> {
    let conv = rt.store.get::<Conversation>(agent).ok_or("Agent不存在")?;
    let (safe_end, in_turn_end) = safe_fold_boundaries(rt, agent, conv);
    let used = status_used_tokens(rt, agent);
    let limit = effective_input_limit(rt, agent);
    let util_pct = limit
        .filter(|&w| w > 0)
        .map(|w| ((used as f64 / w as f64) * 1000.0).round() / 10.0);
    let span_json = |turn_idx: u64, start_idx: usize, end_idx: usize, in_active: bool| {
        let slice = &conv.messages()[start_idx..end_idx];
        let mut obj = json!({
            "turn": turn_idx,
            "from_id": conv.id(start_idx).map(|id| id.to_string()).unwrap_or_default(),
            "to_id": conv.id(end_idx - 1).map(|id| id.to_string()).unwrap_or_default(),
            "messages": end_idx - start_idx,
            "est_tokens": memory::estimate_tokens(slice),
            "preview": entry_preview(&slice[0]).chars().take(80).collect::<String>(),
        });
        if in_active {
            obj["in_active_turn"] = json!(true);
        }
        obj
    };
    let foldable_turns: Vec<Value> = completed_turn_spans(conv, safe_end)
        .into_iter()
        .map(|(turn_idx, start_idx, end_idx)| span_json(turn_idx, start_idx, end_idx, false))
        .collect();
    let mut foldable_spans = Vec::new();
    if in_turn_end > safe_end + 1
        && let Some((_, active_turn)) = conv.turns().next_back()
        && safe_end + 1 < in_turn_end
    {
        foldable_spans.push(span_json(active_turn.index, safe_end + 1, in_turn_end, true));
    }
    Ok(json!({
        "used_tokens_est": used,
        "context_limit": limit,
        "utilization_percent": util_pct,
        "total_messages": conv.messages().len(),
        "foldable_prefix_messages": in_turn_end,
        "foldable_turns": foldable_turns,
        "foldable_spans": foldable_spans,
    }))
}

pub(super) fn read_archived_entries(
    store: &dyn ziagent_memory::Store,
    raw: &Value,
    label: &str,
) -> Result<Vec<Entry>, String> {
    let artifact: ziagent_core::execution::ArtifactRef =
        serde_json::from_value(raw.clone()).map_err(|e| format!("{label}缺少归档引用：{e}"))?;
    serde_json::from_slice(&memory::read_artifact(store, &artifact).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

pub(super) fn archive_slice_bytes(
    conv: &Conversation,
    range: std::ops::Range<usize>,
) -> Result<(Vec<u8>, usize, u64), String> {
    let msgs = conv.messages();
    let tokens = memory::estimate_tokens(&msgs[range.clone()]);
    let removed: Vec<Entry> = range.filter_map(|i| conv.entry(i)).collect();
    let bytes = serde_json::to_vec(&removed).map_err(|e| e.to_string())?;
    Ok((bytes, removed.len(), tokens))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_fold_splice(
    rt: &mut Runtime,
    agent: Entity,
    store: &dyn ziagent_memory::Store,
    range: std::ops::Range<usize>,
    removed_bytes: &[u8],
    removed_count: usize,
    before_tokens: u64,
    aside_kind: &str,
    summary_body: &str,
    tag_prefix: &str,
    state: &SummaryState,
) -> Result<(MessageId, u64, ziagent_core::execution::ArtifactRef), String> {
    let artifact = memory::put_artifact(store, removed_bytes, "application/json")
        .map_err(|e| e.to_string())?;
    let replacement_text = format!(
        "[{tag_prefix} · archived {removed_count} messages; retrieve via artifact(ref=\"{}\")]\n{summary_body}",
        artifact.uri
    );
    let after_tokens = memory::estimate_tokens(&[ziagent_core::completion::Message::user(
        &replacement_text,
    )]);
    let replacement_entry = Entry::new(ziagent_core::completion::Message::user(replacement_text))
        .by(memory::summary_author());
    let start = range.start;
    let inserted_id = {
        let conv = rt.store.get_mut::<Conversation>(agent).ok_or("agent not found")?;
        let _ = conv.splice(range, [replacement_entry], memory::summary_author());
        let ins = conv
            .id(start)
            .ok_or("failed to write folded summary")?;
        conv.add_aside(Aside::new(
            aside_kind,
            memory::summary_author(),
            json!({
                "inserted_id": ins,
                "state": state,
                "artifact": artifact,
                "removed_count": removed_count,
            }),
        ));
        ins
    };
    mark_stale(rt, agent);
    Ok((inserted_id, before_tokens.saturating_sub(after_tokens), artifact))
}

pub fn handover_epoch(
    rt: &mut Runtime,
    agent: Entity,
    summary: &str,
    keep_refs: Vec<String>,
) -> Result<Value, String> {
    let clean_summary = summary.trim();
    if clean_summary.is_empty() {
        return Err("handover requires a non-empty summary".into());
    }
    let store = rt.store.resource::<SessionStore>().0.clone();
    flush_tracked_cache(rt, agent);
    let mut state = continuation::previous(rt.store.get::<Conversation>(agent).ok_or("agent not found")?);
    state.summary = clean_summary.to_owned();
    tracked(rt, agent, &mut state);
    attach_pinned_objective(rt, agent, &mut state);
    crate::quality::attach_pinned_constraints(rt, agent, &mut state);

    let (splice_start, safe_end, removed_bytes, removed_count, before_tokens) = {
        let conv = rt.store.get::<Conversation>(agent).ok_or("agent not found")?;
        let (completed_end, in_turn_end) = safe_fold_boundaries(rt, agent, conv);
        let (start, end) = if completed_end > 0 {
            (0, completed_end)
        } else if in_turn_end > completed_end + 1 {
            (completed_end + 1, in_turn_end)
        } else {
            return Err("no completed turns or closed steps available for handover".into());
        };
        let msgs = conv.messages();
        if let Err(err) = ziagent_core::conversation::pairing::validate(&msgs[start..end]) {
            return Err(format!("cannot handover at current boundary ({err})"));
        }
        let (bytes, count, tokens) = archive_slice_bytes(conv, start..end)?;
        continuation::attach(conv, start..end, &mut state);
        (start, end, bytes, count, tokens)
    };

    let mut sections = Vec::new();
    if !state.pinned_objective.trim().is_empty() {
        sections.push(format!(
            "<pinned-objective>\n{}\n</pinned-objective>",
            state.pinned_objective.trim()
        ));
    }
    if !state.pinned_constraints.is_empty() {
        let lines: Vec<String> = state
            .pinned_constraints
            .iter()
            .map(|c| format!("- {c}"))
            .collect();
        sections.push(format!(
            "<pinned-constraints>\n{}\n</pinned-constraints>",
            lines.join("\n")
        ));
    }
    if let Some(strat) = rt.store.get::<crate::strategies::StrategyState>(agent)
        && (!strat.problem.hypotheses.is_empty() || !strat.problem.counterexamples.is_empty())
    {
        let mut rlines = Vec::new();
        if !strat.problem.original.trim().is_empty() {
            rlines.push(format!("Problem: {}", strat.problem.original.trim()));
        }
        for h in strat.problem.hypotheses.iter().take(6) {
            rlines.push(format!("- hypothesis: {}", serde_json::to_string(h).unwrap_or_default()));
        }
        for c in strat.problem.counterexamples.iter().take(4) {
            rlines.push(format!("- counterexample: {c}"));
        }
        if !rlines.is_empty() {
            sections.push(format!(
                "<research-state>\n{}\n</research-state>",
                rlines.join("\n")
            ));
        }
    }
    if let Some(ps) = rt.store.get::<crate::plan::PlanSession>(agent)
        && let Some(a) = &ps.artifact
    {
        let mut plines = vec![format!(
            "phase={} rev{} ({}) goal={}",
            ps.phase.as_str(),
            a.revision,
            a.short_hash(),
            a.goal
        )];
        for s in a.steps.iter().take(12) {
            plines.push(format!("- step {}: {}", s.id, s.title));
        }
        for asm in a
            .assumptions
            .iter()
            .filter(|x| x.status == "unresolved")
            .take(4)
        {
            plines.push(format!("- assumption {}: {}", asm.id, asm.text));
        }
        sections.push(format!("<plan-state>\n{}\n</plan-state>", plines.join("\n")));
    }
    sections.push(clean_summary.to_owned());
    let mut ref_lines = Vec::new();
    for set in &state.tracked {
        if set.name == continuation::SECTION {
            if let Some(body) = set.values.first() {
                sections.push(format!("<continuation>\n{body}\n</continuation>"));
            }
        } else if !set.values.is_empty() {
            let vals: Vec<&str> = set.values.iter().take(12).map(String::as_str).collect();
            ref_lines.push(format!("- {}: {}", set.name, vals.join(" | ")));
        }
    }
    if !keep_refs.is_empty() {
        ref_lines.push(format!("- keep_refs: {}", keep_refs.join(", ")));
    }
    if !ref_lines.is_empty() {
        sections.push(format!("Tracked refs:\n{}", ref_lines.join("\n")));
    }
    let body = sections.join("\n\n");
    let (inserted_id, saved, artifact) = apply_fold_splice(
        rt,
        agent,
        store.as_ref(),
        splice_start..safe_end,
        &removed_bytes,
        removed_count,
        before_tokens,
        HANDOVER_RECORD,
        &body,
        "Epoch handover",
        &state,
    )?;
    rt.store.remove::<CompactionCooldown>(agent);
    crate::quality::mark_compaction_resumed(rt, agent);
    Ok(json!({
        "handover": true,
        "inserted_id": inserted_id.to_string(),
        "archived_messages": removed_count,
        "saved_tokens_est": saved,
        "artifact": artifact,
    }))
}
