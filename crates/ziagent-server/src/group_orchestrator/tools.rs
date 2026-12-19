//! 群聊内置协作工具处理器（`bot_group` 群管理与 `group_collab` 群内任务/提问/转发）。
use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::group_store::{self, BotRef, GroupCreateRequest, GroupMessage, GroupRecord, GroupTask, GroupUpdateRequest};
use crate::protocol::{BotGroupAction, BotGroupArgs, BotUpsertRequest, EntrypointProfile, GroupCollabAction, GroupCollabArgs};

use super::runtime::{display_name_of, preview_snippet};
use super::{GroupOrchestrator, GroupPushEvent, MAX_COLLAB_DEPTH, PostTurnWake, non_empty};

fn bot_slug_or_fallback(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else if c.is_whitespace() {
                '-'
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['-', '_']);
    if !trimmed.is_empty() && trimmed.bytes().any(|b| b.is_ascii_alphanumeric()) {
        trimmed.chars().take(48).collect()
    } else {
        format!("bot_{}", crate::group_store::now_ms())
    }
}

fn bot_topic_dirs(sessions_root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(sessions_root)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    dirs
}

fn bot_topic_for_sid(sessions_root: &std::path::Path, sid: &str) -> Option<std::path::PathBuf> {
    let direct = sessions_root.join(sid);
    if direct.is_dir() {
        return Some(direct);
    }
    bot_topic_dirs(sessions_root)
        .into_iter()
        .find(|d| d.join("logs").join(format!("{sid}.jsonl")).is_file())
}

fn latest_bot_session_id(topic_dir: &std::path::Path) -> Option<String> {
    let logs = topic_dir.join("logs");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&logs)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().is_some_and(|x| x == "jsonl")
                        && p.file_stem().is_some_and(|s| s != "session")
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    files.last().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
}

fn bot_sessions_root(workspace: &std::path::Path, scope: &str, name: &str) -> std::path::PathBuf {
    ziagent_harness::agents::bot_sessions_dir(workspace, scope, name)
        .unwrap_or_else(|_| workspace.join(".ziagent").join("bots").join(name).join("sessions"))
}

impl GroupOrchestrator {
    fn resolve_registered_bot(&self, query: &str) -> Result<BotRef, String> {
        let q = query.trim().trim_start_matches('@');
        if q.is_empty() {
            return Err("Bot 名称或标识不能为空".into());
        }
        let bots = ziagent_harness::agents::list_bots_on_disk(&self.default_workspace, None)?;
        if let Some(parsed) = BotRef::parse_key(q) {
            if bots
                .iter()
                .any(|b| b.scope == parsed.scope && b.name == parsed.name)
            {
                return Ok(parsed);
            }
            return Err(format!(
                "未找到已注册 Bot「{q}」（可用 Bot：{}，请先调用 bot_group(action=\"list_bots\") 查询）",
                bots.iter()
                    .take(12)
                    .map(|b| format!("{}:{}", b.scope, b.name))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        let matches: Vec<BotRef> = bots
            .into_iter()
            .filter(|b| {
                let disp = display_name_of(b);
                b.name.eq_ignore_ascii_case(q) || disp.eq_ignore_ascii_case(q) || disp == q
            })
            .map(|b| BotRef {
                scope: b.scope,
                name: b.name,
            })
            .collect();
        match matches.len() {
            1 => Ok(matches.into_iter().next().unwrap()),
            0 => Err(format!(
                "未找到已注册 Bot「{query}」，请先调用 bot_group(action=\"list_bots\") 查询可用成员"
            )),
            _ => {
                let keys: Vec<String> = matches.iter().map(BotRef::key).collect();
                Err(format!(
                    "存在多个名为「{query}」的 Bot（{}），请使用 scope:name 精确指定",
                    keys.join("、")
                ))
            }
        }
    }

    pub(super) async fn handle_bot_group_tool(
        self: &Arc<Self>,
        caller_bot: Option<&BotRef>,
        args: BotGroupArgs,
    ) -> Result<Value, String> {
        match args.action {
            BotGroupAction::ListBots => {
                let bots =
                    ziagent_harness::agents::list_bots_on_disk(&self.default_workspace, None)?;
                let default_limit = ziagent_harness::agents::get_bot_settings()
                    .map(|s| s.default_group_round_limit)
                    .unwrap_or(8);
                let brief = args.brief.unwrap_or(false);
                let items: Vec<Value> = bots
                    .into_iter()
                    .map(|b| {
                        let label = display_name_of(&b);
                        // v16: skills 合并 Bot 文件夹自建技能(回流) + 记账字段直达。
                        let mut skills = b.skills.clone();
                        for s in ziagent_harness::agents::bot_skills_on_disk(&self.default_workspace, &b.scope, &b.name) {
                            if !skills.contains(&s) {
                                skills.push(s);
                            }
                        }
                        if brief {
                            json!({
                                "key": format!("{}:{}", b.scope, b.name),
                                "name": b.name,
                                "profile": b.profile,
                            })
                        } else {
                            json!({
                                "key": format!("{}:{}", b.scope, b.name),
                                "scope": b.scope,
                                "name": b.name,
                                "display_name": label,
                                "tagline": b.tagline,
                                "profile": b.profile,
                                "skills": skills,
                                "can_delegate": b.can_delegate,
                                "total_runs": b.total_runs,
                                "total_tokens": b.total_tokens,
                                "last_active_at": b.last_active_at,
                                "session_count": b.session_count,
                                "active_session_id": b.active_session_id,
                            })
                        }
                    })
                    .collect();
                Ok(json!({
                    "bots": items,
                    "self_bot": caller_bot.map(BotRef::key),
                    "default_group_round_limit": default_limit,
                }))
            }
            BotGroupAction::CreateBot => {
                let raw_id = args
                    .name
                    .as_deref()
                    .or(args.bot.as_deref())
                    .or(args.display_name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("create_bot 需要提供 Bot 标识 name 或显示名称 display_name")?;
                let slug = bot_slug_or_fallback(raw_id);
                // v16: scope 硬校验——非法值必须报错(并给出合法值)，禁止静默落成 global。
                let scope = match args.scope.as_deref().map(str::trim) {
                    Some(s) if s.eq_ignore_ascii_case("project") => "project".to_owned(),
                    Some(s) if s.eq_ignore_ascii_case("global") => "global".to_owned(),
                    None => "global".to_owned(),
                    Some(other) => {
                        return Err(format!(
                            "非法 scope `{other}`：合法值为 global|project（缺省 global）"
                        ))
                    }
                };
                // v16: 技能存在性不静默——未在已发现技能索引中的名字回 warning(不阻断，允许先建 Bot 后补技能)。
                let skill_warnings: Vec<String> = match &args.skills {
                    Some(list) if !list.is_empty() => {
                        let known: HashSet<String> = ziagent_harness::evolution::active_skills_index(
                            &self.default_workspace,
                            None,
                            512,
                        )
                        .into_iter()
                        .map(|(n, _, _)| {
                            n.strip_prefix("evolved-").unwrap_or(&n).trim().to_ascii_lowercase()
                        })
                        .collect();
                        list.iter()
                            .filter(|s| {
                                let key = s
                                    .trim()
                                    .strip_prefix("evolved-")
                                    .unwrap_or(s.trim())
                                    .to_ascii_lowercase();
                                !key.is_empty() && !known.contains(&key)
                            })
                            .map(|s| format!("技能 `{s}` 未在已发现技能中（可能尚未创建或名称不精确）"))
                            .collect()
                    }
                    _ => Vec::new(),
                };
                let mgr = self.require_manager()?;
                let saved = mgr.upsert_bot(BotUpsertRequest {
                    name: slug,
                    scope,
                    display_name: args.display_name.clone(), // 省略时 upsert 保留既有显示名；新建时展示层回退到 name
                    tagline: args.tagline.clone(),
                    profile: args.profile.clone(),
                    role_prompt: args.role_prompt.clone(),
                    model: args.model.clone(),
                    effort: args.effort.clone(),
                    skills: args.skills.clone(),
                    can_delegate: args.can_delegate,
                    context_limit: args.context_limit,
                    max_output_tokens: args.max_output_tokens,
                    memory_note: args.memory_note.clone(),
                    default_workspace: args.default_workspace.clone(),
                    ..Default::default()
                })?;
                let mut out = json!({
                    "created": true,
                    "bot": saved,
                });
                if !skill_warnings.is_empty() {
                    out["skill_warnings"] = json!(skill_warnings);
                }
                Ok(out)
            }
            BotGroupAction::MessageBot => {
                let target_q = non_empty(
                    args.bot.as_deref().or(args.name.as_deref()),
                    "message_bot 需要指定目标持久 Bot（bot 标识或显示名称）",
                )?;
                let msg = non_empty(
                    args.message.as_deref().or(args.initial_message.as_deref()),
                    "message_bot 需要提供非空 message",
                )?;
                let target = self.resolve_registered_bot(target_q)?;
                let mgr = self.require_manager()?;
                let mut res = mgr
                    .dispatch_to_bot_topic(
                        &target.scope,
                        &target.name,
                        msg.to_owned(),
                        EntrypointProfile::desktop(false),
                        args.urgent.unwrap_or(false),
                        args.new_topic.unwrap_or(false),
                    )
                    .await?;
                if let Some(obj) = res.as_object_mut() {
                    obj.insert("messaged".into(), json!(true));
                    obj.insert(
                        "read_hint".into(),
                        json!("受理≠答案：用 bot_group(action=\"read_bot_session\", bot=目标) 读取它的回复"),
                    );
                }
                // v16 完工回注：后台 watcher 轮询到该 Bot 空闲后，把回复摘要经 bus envelope
                // 投递回发起方 Bot 的当前会话，发起方无需轮询 read_bot_session。投递目标解析不到则只靠 read_hint。
                if let (Some(caller), Some(bot_sid)) = (
                    caller_bot.cloned(),
                    res.get("session_id").and_then(Value::as_str).map(str::to_owned),
                ) {
                    let mgr2 = mgr.clone();
                    let watch_ws = self.default_workspace.clone();
                    let target2 = target.clone();
                    tokio::spawn(async move {
                        for _ in 0..100 {
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            let busy = ziagent_harness::agents::list_bots_on_disk(&watch_ws, None)
                                .unwrap_or_default()
                                .iter()
                                .find(|b| b.scope == target2.scope && b.name == target2.name)
                                .map(|b| b.busy)
                                .unwrap_or(false);
                            if !busy {
                                break;
                            }
                        }
                        let boards = ziagent_harness::agents::list_bots_on_disk(&watch_ws, None).unwrap_or_default();
                        let Some(caller_sid) = boards
                            .iter()
                            .find(|b| b.scope == caller.scope && b.name == caller.name)
                            .and_then(|b| b.active_session_id.clone())
                        else {
                            return;
                        };
                        let sessions_root = bot_sessions_root(&watch_ws, &target2.scope, &target2.name);
                        let mut snippet = String::new();
                        if let Some(dir) = bot_topic_for_sid(&sessions_root, &bot_sid)
                            && let Ok(session) = ziagent_harness::read_session(&dir)
                        {
                            'outer: for agent in session.agents.iter().rev() {
                                for entry in agent.conversation.entries().rev() {
                                    if let ziagent_core::completion::Message::Assistant(a) = &entry.message {
                                        let texts: Vec<String> = a
                                            .content
                                            .iter()
                                            .filter_map(|item| match item {
                                                ziagent_core::completion::AssistantContent::Text(text) => Some(text.text.clone()),
                                                _ => None,
                                            })
                                            .collect();
                                        if !texts.is_empty() {
                                            snippet = texts.join("\n");
                                            break 'outer;
                                        }
                                    }
                                }
                            }
                        }
                        let summary = if snippet.is_empty() {
                            format!("Bot {} 的单聊已完成（session {bot_sid}），用 read_bot_session 读取回复", target2.key())
                        } else {
                            format!(
                                "Bot {} 已回复：{}（用 bot_group(action=\"read_bot_session\", bot=\"{}\") 看全文）",
                                target2.key(),
                                snippet.chars().take(300).collect::<String>(),
                                target2.key()
                            )
                        };
                        let _ = mgr2
                            .send_bus_envelope(crate::agent_bus::BusEnvelope {
                                id: String::new(),
                                from_session: bot_sid.clone(),
                                from_handle: target2.key(),
                                target: crate::agent_bus::BusTarget::Session { session_id: caller_sid },
                                kind: Default::default(),
                                urgent: false,
                                summary,
                                refs: vec![bot_sid],
                                proof: Default::default(),
                                created_at_ms: 0,
                            })
                            .await;
                    });
                }
                Ok(res)
            }
            BotGroupAction::ReadBotSession => {
                let target_q = non_empty(
                    args.bot.as_deref().or(args.name.as_deref()),
                    "read_bot_session 需要指定目标持久 Bot",
                )?;
                let target = self.resolve_registered_bot(target_q)?;
                let refs = ziagent_harness::agents::bot_session_refs_on_disk(
                    &self.default_workspace,
                    &target.scope,
                    &target.name,
                )
                .unwrap_or_default();
                let active_sid = ziagent_harness::agents::list_bots_on_disk(&self.default_workspace, None)
                    .unwrap_or_default()
                    .iter()
                    .find(|b| b.scope == target.scope && b.name == target.name)
                    .and_then(|b| b.active_session_id.clone());
                let sessions_root = bot_sessions_root(&self.default_workspace, &target.scope, &target.name);
                let topics = bot_topic_dirs(&sessions_root);
                let requested_sid = args
                    .session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or(active_sid);
                let (sid, dir) = if let Some(want) = requested_sid {
                    match bot_topic_for_sid(&sessions_root, &want) {
                        Some(d) => (want, d),
                        None => {
                            return Err(format!(
                                "会话目录不存在: {}（该 Bot 可用会话: {}）",
                                sessions_root.join(&want).display(),
                                topics
                                    .iter()
                                    .filter_map(|d| latest_bot_session_id(d))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                    }
                } else if let Some(d) = topics.last() {
                    (
                        latest_bot_session_id(d).unwrap_or_else(|| {
                            d.file_name().unwrap_or_default().to_string_lossy().into_owned()
                        }),
                        d.clone(),
                    )
                } else if let Some(last_ref) = refs.last() {
                    return Err(format!(
                        "会话目录不存在: {}（该 Bot 可用会话: {}）",
                        sessions_root.join(last_ref).display(),
                        refs.join(", ")
                    ));
                } else {
                    return Err("该 Bot 尚无单聊会话（先用 message_bot 发送）".to_owned());
                };
                let session = ziagent_harness::read_session(&dir).map_err(|e| e.to_string())?;
                let mut all: Vec<Value> = Vec::new();
                for agent in &session.agents {
                    for entry in agent.conversation.entries() {
                        let (role, text, tools) = match &entry.message {
                            ziagent_core::completion::Message::System { content } => {
                                ("system", content.clone(), Vec::<String>::new())
                            }
                            ziagent_core::completion::Message::User { content } => (
                                "user",
                                content
                                    .iter()
                                    .map(|c| match c {
                                        ziagent_core::message::UserContent::Text(text) => text.text.clone(),
                                        other => serde_json::to_value(other)
                                            .unwrap_or_default()
                                            .to_string(),
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                                Vec::<String>::new(),
                            ),
                            ziagent_core::completion::Message::Assistant(a) => {
                                let mut texts = Vec::new();
                                let mut tools = Vec::new();
                                for item in &a.content {
                                    match item {
                                        ziagent_core::completion::AssistantContent::Text(text) => {
                                            texts.push(text.text.clone())
                                        }
                                        ziagent_core::completion::AssistantContent::ToolCall(tc) => {
                                            tools.push(tc.function.name.as_str().to_owned())
                                        }
                                        _ => {}
                                    }
                                }
                                ("assistant", texts.join("\n"), tools)
                            }
                        };
                        all.push(json!({
                            "id": serde_json::to_value(&entry.id).unwrap_or(Value::Null),
                            "role": role,
                            "text": text.chars().take(800).collect::<String>(),
                            "tools": tools,
                        }));
                    }
                }
                let total = all.len();
                let limit = args.limit.unwrap_or(20).clamp(1, 100);
                let start = if let Some(cur) = args.cursor {
                    (cur as usize).min(total)
                } else {
                    total.saturating_sub(limit)
                };
                let end = (start + limit).min(total);
                Ok(json!({
                    "bot": target.key(),
                    "session_id": sid,
                    "total": total,
                    "messages": all[start..end].to_vec(),
                    "next_cursor": (end < total).then_some(end as u64),
                }))
            }
            BotGroupAction::ListBotSessions => {
                let target_q = non_empty(
                    args.bot.as_deref().or(args.name.as_deref()),
                    "list_bot_sessions 需要指定目标持久 Bot",
                )?;
                let target = self.resolve_registered_bot(target_q)?;
                let refs = ziagent_harness::agents::bot_session_refs_on_disk(
                    &self.default_workspace,
                    &target.scope,
                    &target.name,
                )
                .unwrap_or_default();
                let sessions_root = bot_sessions_root(&self.default_workspace, &target.scope, &target.name);
                let mut sessions: Vec<Value> = bot_topic_dirs(&sessions_root)
                    .iter()
                    .rev()
                    .map(|dir| {
                        let topic = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let sid = latest_bot_session_id(dir).unwrap_or_else(|| topic.clone());
                        let meta = ziagent_harness::saved_session_meta(dir);
                        json!({
                            "session_id": sid,
                            "topic": topic,
                            "exists": true,
                            "title": meta.as_ref().map(|m| m.title.clone()),
                            "updated_ms": meta.map(|m| m.updated_ms),
                        })
                    })
                    .collect();
                for sid in refs.iter().rev() {
                    if !sessions.iter().any(|s| s.get("session_id") == Some(&json!(sid))) {
                        sessions.push(json!({
                            "session_id": sid,
                            "topic": null,
                            "exists": false,
                            "title": null,
                            "updated_ms": null,
                        }));
                    }
                }
                Ok(json!({"bot": target.key(), "sessions": sessions}))
            }
            BotGroupAction::DeleteBot => {
                if args.confirm != Some(true) {
                    return Err("delete_bot 需要 confirm=true 才会删除 Bot".into());
                }
                let target_q = non_empty(
                    args.bot.as_deref().or(args.name.as_deref()),
                    "delete_bot 需要指定目标持久 Bot",
                )?;
                let target = self.resolve_registered_bot(target_q)?;
                let mgr = self.require_manager()?;
                let deleted = mgr.delete_bot(&target.scope, &target.name)?;
                Ok(json!({"deleted": deleted, "bot": target.key()}))
            }
            BotGroupAction::GetGroup => {
                let q = non_empty(
                    args.group.as_deref().or(args.name.as_deref()),
                    "get_group 需要指定 group（id 或名称）",
                )?;
                let summaries = self.list_group_summaries()?;
                let Some(s) = summaries.iter().find(|s| s.group.id == q || s.group.name == q) else {
                    return Err(format!("未找到群聊「{q}」（用 list_groups 查看）"));
                };
                let gid = s.group.id.clone();
                let mut msgs = group_store::load_messages_since(
                    &self.groups_root,
                    &gid,
                    args.cursor.unwrap_or(0),
                )?;
                let limit = args.limit.unwrap_or(50).clamp(1, 200);
                if msgs.len() > limit {
                    msgs.drain(..msgs.len() - limit);
                }
                let next_cursor = msgs.last().map(|m| m.seq);
                let messages: Vec<Value> = msgs
                    .iter()
                    .map(|m| {
                        json!({
                            "seq": m.seq,
                            "sender": m.sender_label,
                            "kind": m.kind,
                            "content": m.content.chars().take(500).collect::<String>(),
                            "task_id": m.task_id,
                            "created_at_ms": m.created_at_ms,
                            "mentions": m.mentions.iter().map(|b| b.key()).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                let tasks: Vec<Value> = group_store::load_tasks(&self.groups_root, &gid)
                    .unwrap_or_default()
                    .iter()
                    .map(|t| {
                        json!({
                            "id": t.id,
                            "title": t.title,
                            "assignee": t.assignee.key(),
                            "status": t.status,
                            "result_summary": t.result_summary,
                        })
                    })
                    .collect();
                let bot_summaries = ziagent_harness::agents::list_bots_on_disk(&self.default_workspace, None).unwrap_or_default();
                let members: Vec<Value> = s
                    .group
                    .members
                    .iter()
                    .map(|m| {
                        let b = bot_summaries.iter().find(|b| b.scope == m.scope && b.name == m.name);
                        json!({
                            "key": m.key(),
                            "label": self.bot_display_label(m),
                            "busy": b.map(|b| b.busy).unwrap_or(false),
                            "total_tokens_lifetime": b.map(|b| b.total_tokens).unwrap_or(0),
                            "session_count": b.map(|b| b.session_count).unwrap_or(0),
                        })
                    })
                    .collect();
                Ok(json!({
                    "group": {
                        "id": s.group.id,
                        "name": s.group.name,
                        "members": members,
                        "coordinator": s.group.coordinator.key(),
                        "auto_round_limit": s.group.auto_round_limit,
                        "paused": s.group.paused,
                        "open_tasks": s.open_tasks,
                        "active_count": s.active_count,
                    },
                    "messages": messages,
                    "tasks": tasks,
                    "next_cursor": next_cursor,
                }))
            }
            BotGroupAction::DeleteGroup => {
                if args.confirm != Some(true) {
                    return Err("delete_group 需要 confirm=true 才会解散群聊".into());
                }
                let q = non_empty(
                    args.group.as_deref().or(args.name.as_deref()),
                    "delete_group 需要指定 group（id 或名称）",
                )?;
                let summaries = self.list_group_summaries()?;
                let Some(s) = summaries.iter().find(|s| s.group.id == q || s.group.name == q) else {
                    return Err(format!("未找到群聊「{q}」（用 list_groups 查看）"));
                };
                let gid = s.group.id.clone();
                let deleted = self.delete_group(&gid).await?;
                Ok(json!({"deleted": deleted, "group": gid}))
            }
            BotGroupAction::ListGroups => {
                let summaries = self.list_group_summaries()?;
                let items: Vec<Value> = summaries
                    .into_iter()
                    .map(|s| {
                        let members: Vec<Value> = s
                            .group
                            .members
                            .iter()
                            .map(|m| {
                                json!({
                                    "key": m.key(),
                                    "label": self.bot_display_label(m),
                                })
                            })
                            .collect();
                        json!({
                            "id": s.group.id,
                            "name": s.group.name,
                            "members": members,
                            "coordinator": s.group.coordinator.key(),
                            "auto_round_limit": s.group.auto_round_limit,
                            "paused": s.group.paused,
                            "open_tasks": s.open_tasks,
                            "active_count": s.active_count,
                        })
                    })
                    .collect();
                Ok(json!({ "groups": items }))
            }
            BotGroupAction::CreateGroup => {
                let name = non_empty(args.name.as_deref(), "create_group 需要指定非空群聊名称 name")?.to_owned();
                let raw_members = args
                    .members
                    .as_ref()
                    .filter(|m| !m.is_empty())
                    .ok_or("create_group 需要指定 members 成员列表")?;
                let mut members = Vec::new();
                let mut seen = HashSet::new();
                for raw in raw_members {
                    let r = self.resolve_registered_bot(raw)?;
                    if seen.insert(r.key()) {
                        members.push(r);
                    }
                }
                if let Some(me) = caller_bot
                    && members.len() == 1
                    && seen.insert(me.key())
                    && self.lookup_bot(me).is_ok()
                {
                    members.insert(0, me.clone());
                }
                if members.len() < 2 {
                    return Err("建群至少需要 2 位不同的已注册 Bot".into());
                }
                let coordinator = if let Ok(coord_q) = non_empty(args.coordinator.as_deref(), "") {
                    let c = self.resolve_registered_bot(coord_q)?;
                    if !members.iter().any(|m| m.key() == c.key()) {
                        return Err("指定的统筹 Bot 必须在群成员列表 members 中".into());
                    }
                    c
                } else if let Some(me) = caller_bot
                    && members.iter().any(|m| m.key() == me.key())
                {
                    me.clone()
                } else {
                    members[0].clone()
                };

                let created = self
                    .create_group(GroupCreateRequest {
                        name,
                        members,
                        coordinator,
                        auto_round_limit: args.auto_round_limit,
                        workspace: None,
                    })
                    .await?;
                let _ = self.events_tx.send(GroupPushEvent::GroupCreated {
                    view: created.clone(),
                    by_bot: true,
                });

                let mut kicked_off = false;
                let final_view = if let Ok(init_msg) = non_empty(args.initial_message.as_deref(), "") {
                    let mut explicit_mentions = Vec::new();
                    if let Some(list) = &args.mentions {
                        for item in list {
                            if let Ok(r) = self.resolve_group_member(&created.group, item) {
                                explicit_mentions.push(r);
                            }
                        }
                    }
                    kicked_off = true;
                    self.send_group_message(
                        &created.group.id,
                        init_msg.to_owned(),
                        explicit_mentions,
                        None,
                    )
                    .await?
                } else {
                    created
                };
                Ok(self.group_mutation_json(&final_view.group, "created", Some(("kicked_off", json!(kicked_off)))))
            }
            BotGroupAction::SendMessage => {
                let target_q = non_empty(args.group.as_deref(), "send_message 需要指定目标群聊 group（群 ID 或群名称）")?;
                let text = non_empty(args.message.as_deref().or(args.initial_message.as_deref()), "send_message 需要提供非空 message")?.to_owned();
                let target = self.resolve_group_target(target_q)?;
                let mut explicit_mentions = Vec::new();
                if let Some(list) = &args.mentions {
                    for item in list {
                        explicit_mentions.push(self.resolve_group_member(&target, item)?);
                    }
                }
                let view = self
                    .send_group_message(&target.id, text, explicit_mentions, None)
                    .await?;
                Ok(json!({
                    "sent": true,
                    "group_id": view.group.id,
                    "group_name": view.group.name,
                    "seq": view.messages.last().map(|m| m.seq).unwrap_or(0),
                }))
            }
            BotGroupAction::UpdateGroup => {
                let target_q = non_empty(args.group.as_deref(), "update_group 需要指定目标群聊 group（群 ID 或群名称）")?;
                let target = self.resolve_group_target(target_q)?;
                let members = if let Some(raw_list) = &args.members {
                    let mut list = Vec::new();
                    for raw in raw_list {
                        list.push(self.resolve_registered_bot(raw)?);
                    }
                    Some(list)
                } else {
                    None
                };
                let coordinator = if let Ok(raw_c) = non_empty(args.coordinator.as_deref(), "") {
                    Some(self.resolve_registered_bot(raw_c)?)
                } else {
                    None
                };
                let updated = self
                    .update_group(
                        &target.id,
                        GroupUpdateRequest {
                            name: args.name,
                            members,
                            coordinator,
                            auto_round_limit: args.auto_round_limit,
                            workspace: None,
                        },
                    )
                    .await?;
                Ok(self.group_mutation_json(&updated.group, "updated", None))
            }
        }
    }


    pub(super) fn resolve_group_target(&self, query: &str) -> Result<GroupRecord, String> {
        let q = query.trim();
        if q.is_empty() {
            return Err("目标群聊不能为空".into());
        }
        let all = group_store::list_groups(&self.groups_root)?;
        if let Some(g) = all.iter().find(|g| g.id == q) {
            return Ok(g.clone());
        }
        let matches: Vec<GroupRecord> = all
            .into_iter()
            .filter(|g| g.name.eq_ignore_ascii_case(q) || g.name == q)
            .collect();
        match matches.len() {
            1 => Ok(matches.into_iter().next().unwrap()),
            0 => Err(format!("未找到群聊「{q}」")),
            _ => Err(format!("存在多个名为「{q}」的群聊，请指定精确群 ID")),
        }
    }

    pub(super) async fn handle_collab_tool(
        self: &Arc<Self>,
        group_id: &str,
        caller_key: &str,
        args: GroupCollabArgs,
    ) -> Result<Value, String> {
        let caller_ref = BotRef::parse_key(caller_key)
            .ok_or_else(|| "无效的成员身份标识".to_owned())?;

        // relay_group 单独走跨群分支（先读取当前活跃上下文并记录来源消息）
        if args.action == GroupCollabAction::RelayGroup {
            let target_q = non_empty(args.group.as_deref(), "relay_group 需要指定目标 group（群 ID 或群名）")?;
            let summary = non_empty(
                args.summary.as_deref().or(args.instructions.as_deref()).or(args.question.as_deref()),
                "relay_group 需要提供非空 summary 内容",
            )?;
            let (relay_depth, cycle_id) = {
                let guard = self.active_turns.lock().unwrap_or_else(|e| e.into_inner());
                let ctx = guard
                    .get(&(group_id.to_owned(), caller_key.to_owned()))
                    .ok_or("当前没有活跃的群聊轮次")?;
                (ctx.relay_depth, ctx.cycle_id)
            };
            let caller_label = self.bot_display_label(&caller_ref);
            let source_group = group_store::load_group(&self.groups_root, group_id)?;
            let res = self
                .relay_between_groups(
                    group_id,
                    target_q,
                    summary.to_owned(),
                    Some(format!("{} · {}", source_group.name, caller_label)),
                    relay_depth,
                )
                .await?;
            let lock = self.group_lock(group_id).await;
            let _guard = lock.lock().await;
            let target_name = res["target_group_name"].as_str().unwrap_or(target_q);
            let mut note = GroupMessage::build(
                "system",
                Some(caller_ref),
                caller_label,
                "notice",
                format!("已跨群向「{target_name}」发送协同消息：{summary}"),
                cycle_id,
                group_store::now_ms(),
            );
            group_store::append_message(&self.groups_root, group_id, &mut note)?;
            self.emit_snapshot(group_id);
            return Ok(res);
        }

        let lock = self.group_lock(group_id).await;
        let _guard = lock.lock().await;
        let mut group = group_store::load_group(&self.groups_root, group_id)?;
        let mut cycle = group_store::load_cycle(&self.groups_root, group_id)?;
        let mut tasks = group_store::load_tasks(&self.groups_root, group_id)?;

        let active_meta = {
            let guard = self.active_turns.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get(&(group_id.to_owned(), caller_key.to_owned()))
                .map(|c| (c.cycle_id, c.ancestry.clone(), c.relay_depth, c.multi_mention_siblings.clone()))
                .ok_or("当前没有活跃的群聊轮次")?
        };
        let (turn_cycle_id, ancestry, relay_depth, multi_siblings) = active_meta;
        if cycle.cycle_id != turn_cycle_id {
            return Err("用户已开启新对话轮次，旧协同请求已自动作废".into());
        }
        let caller_label = self.bot_display_label(&caller_ref);

        match args.action {
            GroupCollabAction::AssignTask => {
                if caller_key != group.coordinator.key() {
                    return Err("只有当前群聊的统筹 Bot 可以使用 assign_task 分派任务".into());
                }
                if group.paused {
                    return Err("群聊当前已暂停，无法自动分派任务".into());
                }
                let target_query = non_empty(args.bot.as_deref(), "assign_task 需要指定目标成员 bot")?;
                let title = non_empty(args.title.as_deref(), "assign_task 需要填写简短 title")?;
                let instructions = non_empty(
                    args.instructions.as_deref().or(args.summary.as_deref()),
                    "assign_task 需要填写具体 instructions",
                )?;
                let target = self.resolve_group_member(&group, target_query)?;
                let target_key = target.key();
                if target_key == caller_key {
                    return Err("不能将任务分派给自己".into());
                }
                if ancestry.contains(&target_key) {
                    return Err("检测到成员协作环路，无法重复向祖先链成员分派任务".into());
                }
                if ancestry.len() >= MAX_COLLAB_DEPTH {
                    return Err("协作链深度已达上限，请直接由统筹总结交付".into());
                }
                if multi_siblings.contains(&target_key) {
                    return Err("用户本轮已同时 @ 了该成员，请各自回答自己的部分，勿重复分派".into());
                }
                if tasks.iter().any(|t| {
                    t.status == "open"
                        && t.cycle_id == cycle.cycle_id
                        && t.assignee.key() == target_key
                        && t.title.eq_ignore_ascii_case(title)
                }) {
                    return Err(format!("成员已有一个进行中的同名任务「{title}」"));
                }
                self.consume_auto_round(&mut group, &mut cycle, "assign_task")?;

                let task_num = tasks.len() + 1;
                let task_id = format!("t_{task_num}");
                let now = group_store::now_ms();
                let target_label = self.bot_display_label(&target);
                let task = GroupTask {
                    id: task_id.clone(),
                    title: title.to_owned(),
                    instructions: instructions.to_owned(),
                    assignee: target.clone(),
                    created_by: caller_ref.clone(),
                    status: "open".into(),
                    result_summary: None,
                    worktree_path: None,
                    cycle_id: cycle.cycle_id,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                tasks.push(task);
                group_store::save_tasks(&self.groups_root, group_id, &tasks)?;

                let preview = format!("分派给 @{target_label} · {title}\n{instructions}");
                self.append_bot_group_msg(
                    &mut group,
                    &caller_ref,
                    &caller_label,
                    "task_assigned",
                    preview,
                    cycle.cycle_id,
                    now,
                    vec![target.clone()],
                    Some(task_id.clone()),
                    target_label.clone(),
                    format!("任务「{title}」已派发给 {target_label}"),
                )?;
                group_store::save_cycle(&self.groups_root, group_id, &cycle)?;

                let mut next_ancestry = ancestry;
                next_ancestry.push(caller_key.to_owned());
                self.enqueue_auto_turn(
                    group_id, target, cycle.cycle_id,
                    format!("统筹向你分派了任务 [{task_id}]「{title}」，请执行并在完成后调用 group_collab(action=\"finish_task\", task_id=\"{task_id}\", status=\"done\", summary=...) 结项汇报。"),
                    next_ancestry, None, Some(task_id.clone()), relay_depth,
                );
                self.emit_snapshot(group_id);
                Ok(json!({
                    "queued": true,
                    "task_id": task_id,
                    "assignee": target_label,
                    "notice": "任务已异步入队并唤醒执行成员；请结束本轮等待对方完成后自动回调，勿轮询。"
                }))
            }
            GroupCollabAction::AskBot => {
                if group.paused {
                    return Err("群聊当前已暂停，无法向成员提问".into());
                }
                let target_query = non_empty(args.bot.as_deref(), "ask_bot 需要指定目标成员 bot")?;
                let question = non_empty(
                    args.question.as_deref().or(args.summary.as_deref()),
                    "ask_bot 需要填写具体 question",
                )?;
                let target = self.resolve_group_member(&group, target_query)?;
                let target_key = target.key();
                if target_key == caller_key {
                    return Err("不能向自己提问".into());
                }
                if ancestry.len() >= MAX_COLLAB_DEPTH {
                    return Err("协作深度已达上限，请直接基于已有信息汇报".into());
                }
                if multi_siblings.contains(&target_key) {
                    return Err("用户本轮已分别 @ 了该成员，勿再发协作提问".into());
                }
                self.consume_auto_round(&mut group, &mut cycle, "ask_bot")?;

                let target_label = self.bot_display_label(&target);
                let now = group_store::now_ms();
                let content = format!("@{target_label} {question}");
                let preview = preview_snippet(&content);
                self.append_bot_group_msg(
                    &mut group,
                    &caller_ref,
                    &caller_label,
                    "question",
                    content,
                    cycle.cycle_id,
                    now,
                    vec![target.clone()],
                    args.task_id.clone(),
                    caller_label.clone(),
                    preview,
                )?;
                group_store::save_cycle(&self.groups_root, group_id, &cycle)?;

                let mut next_ancestry = ancestry;
                next_ancestry.push(caller_key.to_owned());
                self.enqueue_auto_turn(
                    group_id, target, cycle.cycle_id,
                    format!("群成员「{caller_label}」向你提问，请简明准确回答；你回复后系统会自动唤醒对方继续推进。"),
                    next_ancestry, Some(caller_ref), args.task_id, relay_depth,
                );
                self.emit_snapshot(group_id);
                Ok(json!({
                    "queued": true,
                    "target_bot": target_label,
                    "notice": "提问已发出，请结束本轮等待对方回复后自动唤醒你。"
                }))
            }
            GroupCollabAction::FinishTask => {
                let status = match args.status.as_deref().unwrap_or("done").trim() {
                    "done" | "completed" => "done",
                    "failed" => "failed",
                    "cancelled" => "cancelled",
                    other => return Err(format!("无效任务状态：{other}（支持 done/failed/cancelled）")),
                };
                if status == "cancelled" && caller_key != group.coordinator.key() {
                    return Err("只有统筹可以取消任务".into());
                }
                let summary = non_empty(args.summary.as_deref(), "finish_task 需要提供经过核实的结果摘要 summary")?;

                let idx = if let Some(tid) = args.task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    tasks
                        .iter()
                        .position(|t| t.id == tid)
                        .ok_or_else(|| format!("未找到任务 {tid}"))?
                } else {
                    tasks
                        .iter()
                        .rposition(|t| t.status == "open" && t.assignee.key() == caller_key)
                        .ok_or("当前没有分配给你的未完成任务，请传入 task_id")?
                };
                if tasks[idx].assignee.key() != caller_key && caller_key != group.coordinator.key() {
                    return Err("无权结算他人的任务".into());
                }
                if tasks[idx].status != "open" {
                    return Err(format!("任务 {} 已经处于 {} 状态", tasks[idx].id, tasks[idx].status));
                }
                let now = group_store::now_ms();
                tasks[idx].status = status.into();
                tasks[idx].result_summary = Some(summary.to_owned());
                tasks[idx].updated_at_ms = now;
                let task_id = tasks[idx].id.clone();
                let task_title = tasks[idx].title.clone();
                let created_by = tasks[idx].created_by.clone();
                group_store::save_tasks(&self.groups_root, group_id, &tasks)?;

                let badge = match status {
                    "done" => "已完成",
                    "failed" => "未通过/失败",
                    _ => "已取消",
                };
                self.append_bot_group_msg(
                    &mut group,
                    &caller_ref,
                    &caller_label,
                    "task_finished",
                    format!("[{badge}] {task_title}\n{summary}"),
                    cycle.cycle_id,
                    now,
                    Vec::new(),
                    Some(task_id.clone()),
                    caller_label.clone(),
                    format!("[{badge}] {task_title}"),
                )?;

                // 非统筹自己结项时，登记在本轮结束时唤醒统筹汇总或派发下一步
                if caller_key != created_by.key() {
                    let mut guard = self.active_turns.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(ctx) = guard.get_mut(&(group_id.to_owned(), caller_key.to_owned())) {
                        let mut next_anc = ancestry;
                        next_anc.push(caller_key.to_owned());
                        ctx.pending_wakes.push(PostTurnWake {
                            target: created_by,
                            reason: format!(
                                "成员「{caller_label}」已将任务 [{task_id}]「{task_title}」标记为 {badge}，请核对结果决定是否派发后续步骤或向用户总结。"
                            ),
                            task_id: Some(task_id.clone()),
                            ancestry: next_anc,
                            relay_depth,
                        });
                    }
                }
                self.emit_snapshot(group_id);
                Ok(json!({
                    "ok": true,
                    "task_id": task_id,
                    "status": status,
                }))
            }
            GroupCollabAction::PostUpdate => {
                let text = non_empty(
                    args.summary.as_deref().or(args.instructions.as_deref()),
                    "post_update 需要提供 summary",
                )?;
                let now = group_store::now_ms();
                let seq = self.append_bot_group_msg(
                    &mut group,
                    &caller_ref,
                    &caller_label,
                    "notice",
                    text.to_owned(),
                    cycle.cycle_id,
                    now,
                    Vec::new(),
                    args.task_id,
                    caller_label.clone(),
                    preview_snippet(text),
                )?;
                self.emit_snapshot(group_id);
                Ok(json!({ "ok": true, "seq": seq }))
            }
            GroupCollabAction::RelayGroup => unreachable!(),
        }
    }

}
