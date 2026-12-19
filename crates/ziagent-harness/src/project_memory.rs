//! 模型产生知识草案，用户经同一命令服务批准具体版本后才写入项目。
use crate::{
    HarnessError, command_service::MemoryCommand, extensions::RuntimePaths, native_tools::options,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use ziagent_core::tool::{
    ContextValue, Scope, ToolContext, ToolExecutionError, ToolOutput, ToolResult, Touches,
};
use ziagent_memory::{
    MemoryBucket, MemoryDraft, MemoryRecord, ProjectMemory, UserMemory, UserMemoryDraft,
};
use ziagent_runtime::{effects::RuntimeInstance, prelude::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MemoryAction {
    Recall,
    Save,
    Update,
    Revoke,
    Feedback,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum MemoryScope {
    #[default]
    Project,
    User,
    Bot,
    Session,
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum UserBucketArg {
    HardRule,
    #[default]
    SoftHabit,
}

impl From<UserBucketArg> for MemoryBucket {
    fn from(value: UserBucketArg) -> Self {
        match value {
            UserBucketArg::HardRule => Self::HardRule,
            UserBucketArg::SoftHabit => Self::SoftHabit,
        }
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MemoryArgs {
    /// Action: recall, save, update (alias of keyed save), revoke (soft-delete by key across project/user/bot), or feedback (record whether user preference helped).
    action: MemoryAction,
    /// Scope: `project` (default), `user` (cross-project personal preferences), `bot` (current Bot memories), `session` (deprecated alias — prefer `artifact` recall with `mode="raw"`/`regex=true` for lossless pre-compaction logs), or `all` (unified bilingual BM25 recall across user + project + bot).
    #[serde(default)]
    scope: MemoryScope,
    /// Bucket for scope=user save: hard_rule or soft_habit (default, decaying reference).
    #[serde(default)]
    bucket: Option<UserBucketArg>,
    /// Required for recall: search keywords.
    #[serde(default)]
    query: Option<String>,
    /// Optional for recall: max results (1–16).
    #[schemars(range(min = 1, max = 16))]
    #[serde(default)]
    limit: Option<usize>,
    /// Required for save/feedback: unique key.
    #[serde(default)]
    key: Option<String>,
    /// Required for save: knowledge body.
    #[serde(default)]
    value: Option<String>,
    /// Optional for save: factual source or invalidation condition.
    /// v185: 缺省时落盘为会话来源而不是拒绝，与 bot 层保存契约一致。
    #[serde(default)]
    source: Option<String>,
    /// Optional for scope=user save: search tags.
    #[serde(default)]
    tags: Option<Vec<String>>,
    /// Optional for scope=project save: future Unix timestamp in seconds.
    #[serde(default)]
    expires_at: Option<u64>,
    /// Optional for save: omit for new, or current version when updating.
    #[serde(default)]
    expected_version: Option<u64>,
    /// Optional for save: when true, commits directly to governed storage with audit trail, MemClaw contradiction-supersede, and `/memory revoke` rollback (no manual approval wait); omit/false to create a pending proposal draft.
    #[serde(default)]
    direct: bool,
    /// Required for feedback: whether the preference helped (false drives decay).
    #[serde(default)]
    helpful: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Proposal {
    id: String,
    #[serde(default)]
    scope: MemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft: Option<MemoryDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_draft: Option<UserMemoryDraft>,
}
impl ContextValue for Proposal {
    const KEY: &'static str = "ziagent.memory_proposal";
}

pub(crate) fn install(rt: &mut Runtime) {
    let mem_options = ToolOptions {
        footprint_fn: Some(|args| {
            let act = args["action"].as_str().unwrap_or("recall");
            if act == "recall" {
                Touches::Reads(Scope::Anything)
            } else {
                Touches::Writes(Scope::Anything)
            }
        }),
        ..options("memory", Touches::Writes(Scope::Anything))
    };
    rt.tools.register_stateful(
        "memory",
        "Governed project knowledge, Bot memories, and personal user preferences. `recall` queries records by scope (`project`/`user`/`bot`/`all`, bilingual cross-language BM25 ranked); `user` distinguishes `hard_rule` from decaying `soft_habit`. `save`/`update` with `direct: true` commits immediately with key+version+audit trail (`scope=bot` also preserves key/source/version/tags and upserts by key); `revoke` soft-deletes a record by key across project/user/bot; `feedback` updates soft_habit utility.",
        mem_options,
        |rt, call_ctx, args: MemoryArgs| match call(rt, &call_ctx, &args) {
            Ok((val, Some(facts))) => Ok(StatefulReply::ImmediateWithFacts(
                ToolResult::success(ToolOutput::json(val)),
                facts,
            )),
            Ok((val, None)) => Ok(StatefulReply::Immediate(ToolResult::success(
                ToolOutput::json(val),
            ))),
            Err(e) => Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::other(e.to_string()),
            ))),
        },
    );
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn store(rt: &Runtime) -> Result<ProjectMemory, HarnessError> {
    Ok(ProjectMemory::new(
        &rt.store.resource::<RuntimePaths>().workspace,
    )?)
}

pub(crate) fn user_store(rt: &Runtime) -> Result<UserMemory, HarnessError> {
    let _ = rt;
    if let Some(dir) = std::env::var_os("ZIAGENT_USER_MEMORY_DIR").filter(|v| !v.is_empty()) {
        return Ok(UserMemory::at(dir));
    }
    Ok(UserMemory::default_store()?)
}

pub fn list_global_user_memory(query: &str, limit: usize) -> Result<Value, String> {
    let store = if let Some(dir) =
        std::env::var_os("ZIAGENT_USER_MEMORY_DIR").filter(|v| !v.is_empty())
    {
        UserMemory::at(dir)
    } else {
        UserMemory::default_store().map_err(|e| e.to_string())?
    };
    let time = now();
    let limit = limit.clamp(1, 64);
    let records: Vec<Value> = if query.trim().is_empty() {
        store
            .list()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|r| !r.revoked)
            .take(limit)
            .map(|r| {
                json!({
                    "key": r.key,
                    "bucket": r.bucket.as_str(),
                    "value": r.value,
                    "source": r.source,
                    "tags": r.tags,
                    "version": r.version,
                    "utility": r.utility_score(time),
                    "updated_at": r.updated_at,
                })
            })
            .collect()
    } else {
        store
            .recall_relevant(query, time, limit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(r, score)| {
                json!({
                    "key": r.key,
                    "bucket": r.bucket.as_str(),
                    "value": r.value,
                    "source": r.source,
                    "tags": r.tags,
                    "version": r.version,
                    "score": score,
                    "updated_at": r.updated_at,
                })
            })
            .collect()
    };
    Ok(json!({ "scope": "user", "records": records }))
}

/// 供 `ziagent-server` AutoDream 后台整合读取有效（未撤销、未过期）的项目级记忆条目。
pub fn list_active_project_memory(workspace: &std::path::Path, now_secs: u64) -> Vec<Value> {
    let Ok(pm) = ProjectMemory::new(workspace) else {
        return Vec::new();
    };
    let Ok(list) = pm.list() else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|r| !r.revoked && r.expires_at.is_none_or(|exp| exp > now_secs))
        .map(|r| {
            json!({
                "key": r.key,
                "version": r.version,
                "source": r.source,
                "updated_at": r.updated_at,
                "value": r.value,
            })
        })
        .collect()
}

fn proposals(rt: &Runtime, agent: Entity) -> impl Iterator<Item = Proposal> + '_ {
    rt.store
        .get::<Conversation>(agent)
        .into_iter()
        .flat_map(|conversation| conversation.entries().rev())
        .flat_map(|entry| entry.facts.iter().rev())
        .filter_map(|(_, facts)| facts.get::<Proposal>().ok().flatten())
}

fn matching(
    records: Vec<MemoryRecord>,
    query: &str,
    limit: usize,
    include_revoked: bool,
) -> Vec<Value> {
    let now = now();
    let filtered: Vec<MemoryRecord> = records
        .into_iter()
        .filter(|r| include_revoked || !r.revoked)
        .collect();
    let q_trim = query.trim();
    let mut ranked: Vec<(f64, MemoryRecord)> = if q_trim.is_empty() {
        filtered.into_iter().map(|r| (1.0, r)).collect()
    } else {
        let q_tokens = ziagent_memory::tokenize_bilingual(q_trim);
        let docs: Vec<String> = filtered
            .iter()
            .map(|r| format!("{} {} {}", r.key, r.value, r.source))
            .collect();
        let bm25 = ziagent_memory::bm25_rank(&docs, &q_tokens);
        let q_lower = q_trim.to_lowercase();
        filtered
            .into_iter()
            .enumerate()
            .filter_map(|(i, record)| {
                let hay = docs[i].to_lowercase();
                let exact = q_lower.split_whitespace().all(|w| hay.contains(w));
                let raw_score = bm25[i] + if exact { 2.0 } else { 0.0 };
                let age_days = now.saturating_sub(record.updated_at) as f64 / 86_400.0;
                let score = raw_score / (1.0 + age_days / 180.0);
                (score > 0.0).then_some((score, record))
            })
            .collect()
    };
    ranked.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.1.updated_at.cmp(&a.1.updated_at))
            .then(a.1.key.cmp(&b.1.key))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(score, record)| {
            json!({
                "key": record.key,
                "version": record.version,
                "source": record.source,
                "updated_at": record.updated_at,
                "expires_at": record.expires_at,
                "status": record.status(now),
                "score": (score * 1000.0).round() / 1000.0,
                "value": if record.status(now) == "active" || include_revoked { Some(record.value) } else { None }
            })
        })
        .collect()
}

fn bot_memory_folder(rt: &Runtime, agent: Entity) -> Option<std::path::PathBuf> {
    if let Some(ident) = rt.store.get::<crate::agents::BotIdentity>(agent) {
        return crate::agents::bot_folder_in_rt(rt, &ident.scope, &ident.name).ok();
    }
    if let Some(task) = rt.store.get::<crate::agents::AgentTask>(agent)
        && let Some(name) = task.bot_name.as_deref()
    {
        let scope = if task.bot_scope.is_empty() {
            "project"
        } else {
            task.bot_scope.as_str()
        };
        return crate::agents::bot_folder_in_rt(rt, scope, name).ok();
    }
    crate::agents::bot_folder_in_rt(
        rt,
        crate::agents::DEFAULT_BOT_SCOPE,
        crate::agents::DEFAULT_BOT_NAME,
    )
    .ok()
}

fn recall_bot_memories(rt: &Runtime, agent: Entity, query: &str, limit: usize) -> Vec<Value> {
    let Some(folder) = bot_memory_folder(rt, agent) else {
        return Vec::new();
    };
    let entries: Vec<crate::agents::BotMemoryEntry> = crate::agents::read_bot_memory(&folder)
        .into_iter()
        .filter(|m| !m.revoked)
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    let project_entry = |m: crate::agents::BotMemoryEntry, score: f64| {
        json!({
            "scope": "bot",
            "key": m.key,
            "value": m.summary,
            "source": m.source,
            "version": m.version,
            "tags": m.tags,
            "updated_at": m.updated_at,
            "session_id": m.session_id,
            "score": (score * 1000.0).round() / 1000.0,
            "utility_score": (score * 1000.0).round() / 1000.0,
        })
    };
    let q_tokens = ziagent_memory::tokenize_bilingual(query);
    if q_tokens.is_empty() {
        return entries
            .into_iter()
            .rev()
            .take(limit)
            .map(|m| project_entry(m, 1.0))
            .collect();
    }
    let docs: Vec<String> = entries
        .iter()
        .map(|m| {
            format!(
                "{} {} {} {}",
                m.key.as_deref().unwrap_or(""),
                m.tags.join(" "),
                m.source.as_deref().unwrap_or(""),
                m.summary
            )
        })
        .collect();
    let scores = ziagent_memory::bm25_rank(&docs, &q_tokens);
    let mut ranked: Vec<(f64, crate::agents::BotMemoryEntry)> = entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let s = scores.get(i).copied().unwrap_or(0.0);
            let age_days = now().saturating_sub(m.updated_at) as f64 / 86_400.0;
            let s = s / (1.0 + age_days / 180.0);
            (s > 0.0).then_some((s, m))
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(s, m)| project_entry(m, s))
        .collect()
}

fn call(
    rt: &mut Runtime,
    event: &StatefulCall,
    args: &MemoryArgs,
) -> Result<(Value, Option<ziagent_core::tool::ToolResultContext>), HarnessError> {
    match args.action {
        MemoryAction::Recall => {
            let query = args.query.as_deref().unwrap_or("");
            if query.len() > 512 {
                return Err(HarnessError::Agent("query exceeds 512 bytes".into()));
            }
            let limit = args.limit.unwrap_or(8).clamp(1, 16);
            match args.scope {
                MemoryScope::Project => Ok((
                    json!({"scope":"project","records":matching(store(rt)?.list()?, query, limit, false)}),
                    None,
                )),
                MemoryScope::User => {
                    let time = now();
                    let found = user_store(rt)?.recall_relevant(query, time, limit)?;
                    let records: Vec<Value> = found
                        .into_iter()
                        .map(|(rec, score)| {
                            let non_dogmatic = rec.bucket == MemoryBucket::SoftHabit;
                            json!({
                                "key": rec.key,
                                "bucket": rec.bucket.as_str(),
                                "non_dogmatic_reference": non_dogmatic,
                                "value": rec.value,
                                "source": rec.source,
                                "tags": rec.tags,
                                "version": rec.version,
                                "utility_score": score,
                                "status": rec.status(time),
                            })
                        })
                        .collect();
                    Ok((
                        json!({
                            "scope": "user",
                            "anti_cocoon_note": "hard_rule is an explicit long-term constraint; soft_habit is a decaying reference you may override when a better approach exists.",
                            "records": records
                        }),
                        None,
                    ))
                }
                MemoryScope::Bot => Ok((
                    json!({
                        "scope": "bot",
                        "records": recall_bot_memories(rt, event.agent, query, limit),
                    }),
                    None,
                )),
                MemoryScope::Session => {
                    let recalled =
                        crate::evidence::recall_session_for_memory(rt, event, query, limit)
                            .map_err(HarnessError::Agent)?;
                    Ok((
                        json!({
                            "scope": "session",
                            "recall": recalled,
                        }),
                        None,
                    ))
                }
                MemoryScope::All => {
                    let time = now();
                    let per = (limit / 2).clamp(2, 8);
                    let mut combined: Vec<(f64, Value)> = Vec::new();
                    if let Ok(um) = user_store(rt)
                        && let Ok(found) = um.recall_relevant(query, time, per)
                    {
                        for (rec, score) in found {
                            combined.push((
                                score + 0.1,
                                json!({
                                    "scope": "user",
                                    "key": rec.key,
                                    "bucket": rec.bucket.as_str(),
                                    "value": rec.value,
                                    "source": rec.source,
                                    "version": rec.version,
                                    "utility_score": score,
                                }),
                            ));
                        }
                    }
                    if let Ok(pm) = store(rt)
                        && let Ok(list) = pm.list()
                    {
                        for mut rec in matching(list, query, per, false) {
                            let raw_score = rec["score"].as_f64().unwrap_or(0.5);
                            // Normalize project BM25 score into comparable [0, 1] scale alongside user/bot utility scores.
                            let norm = (raw_score / (raw_score + 1.0)).clamp(0.0, 1.0);
                            if let Some(obj) = rec.as_object_mut() {
                                obj.insert("scope".into(), json!("project"));
                                obj.insert("utility_score".into(), json!((norm * 1000.0).round() / 1000.0));
                            }
                            combined.push((norm, rec));
                        }
                    }
                    for rec in recall_bot_memories(rt, event.agent, query, per) {
                        let s = rec["utility_score"].as_f64().unwrap_or(0.5);
                        combined.push((s, rec));
                    }
                    combined.sort_by(|a, b| b.0.total_cmp(&a.0));
                    let records: Vec<Value> = combined
                        .into_iter()
                        .take(limit)
                        .map(|(_, v)| v)
                        .collect();
                    Ok((json!({"scope": "all", "records": records}), None))
                }
            }
        }
        MemoryAction::Feedback => {
            if args.scope != MemoryScope::User {
                return Err(HarnessError::Agent("feedback is only valid for scope=\"user\"".into()));
            }
            let key = args
                .key
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| HarnessError::Agent("feedback requires a non-empty key".into()))?;
            let helpful = args
                .helpful
                .ok_or_else(|| HarnessError::Agent("feedback requires boolean helpful".into()))?;
            let time = now();
            let rec = user_store(rt)?.record_feedback(key, helpful, time)?;
            Ok((
                json!({
                    "scope": "user",
                    "key": rec.key,
                    "utility_score": rec.utility_score(time),
                    "hits": rec.hits,
                    "helpful": rec.helpful,
                    "reverted": rec.reverted,
                }),
                None,
            ))
        }
        MemoryAction::Revoke => {
            let key = args
                .key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("revoke requires a non-empty key".into()))?;
            let time = now();
            match args.scope {
                MemoryScope::Bot => {
                    let folder = bot_memory_folder(rt, event.agent)
                        .ok_or_else(|| HarnessError::Agent("no active Bot memory folder".into()))?;
                    let revoked = crate::agents::revoke_bot_memory(&folder, key, time)
                        .map_err(HarnessError::Agent)?
                        .ok_or_else(|| {
                            HarnessError::Agent(format!("bot memory key `{key}` not found"))
                        })?;
                    if let Some(mem_block) = crate::agents::compose_bot_dynamic_memories(&folder) {
                        rt.set_prompt_section(
                            PromptSection::new("ziagent.bot_memories", mem_block)
                                .order(17)
                                .dynamic()
                                .for_agent(event.agent),
                        );
                    } else {
                        rt.remove_prompt_section("ziagent.bot_memories", Some(event.agent));
                    }
                    audit(
                        rt,
                        event.agent,
                        "memory.bot_revoked",
                        json!({"key": revoked.key, "version": revoked.version, "summary": revoked.summary}),
                    )?;
                    return Ok((
                        json!({
                            "status": "revoked",
                            "revoked": true,
                            "scope": "bot",
                            "key": revoked.key,
                            "version": revoked.version,
                        }),
                        None,
                    ));
                }
                MemoryScope::User => {
                    let version = match args.expected_version {
                        Some(v) => v,
                        None => user_store(rt)?
                            .list()?
                            .into_iter()
                            .find(|r| r.key == key && !r.revoked)
                            .map(|r| r.version)
                            .ok_or_else(|| {
                                HarnessError::Agent(format!("user memory key `{key}` not found"))
                            })?,
                    };
                    let record = user_store(rt)?.revoke(key, version, time)?;
                    audit(
                        rt,
                        event.agent,
                        "memory.revoked",
                        json!({"scope":"user","key":record.key,"version":record.version}),
                    )?;
                    return Ok((
                        json!({
                            "status": "revoked",
                            "revoked": true,
                            "scope": "user",
                            "key": record.key,
                            "version": record.version,
                        }),
                        None,
                    ));
                }
                MemoryScope::Session => {
                    return Err(HarnessError::Agent(
                        "scope=\"session\" only supports action=\"recall\"".into(),
                    ));
                }
                MemoryScope::Project | MemoryScope::All => {
                    let version = match args.expected_version {
                        Some(v) => v,
                        None => store(rt)?
                            .list()?
                            .into_iter()
                            .find(|r| r.key == key && !r.revoked)
                            .map(|r| r.version)
                            .ok_or_else(|| {
                                HarnessError::Agent(format!("project memory key `{key}` not found"))
                            })?,
                    };
                    let record = store(rt)?.revoke(key, version, time)?;
                    audit(
                        rt,
                        event.agent,
                        "memory.revoked",
                        json!({"scope":"project","key":record.key,"version":record.version}),
                    )?;
                    return Ok((
                        json!({
                            "status": "revoked",
                            "revoked": true,
                            "scope": "project",
                            "key": record.key,
                            "version": record.version,
                        }),
                        None,
                    ));
                }
            }
        }
        MemoryAction::Save | MemoryAction::Update => {
            let value = args
                .value
                .as_ref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| HarnessError::Agent("save requires a non-empty value".into()))?;
            if args.scope == MemoryScope::Session {
                return Err(HarnessError::Agent(
                    "scope=\"session\" only supports action=\"recall\"".into(),
                ));
            }
            if args.scope == MemoryScope::Bot {
                let folder = if let Some(f) = bot_memory_folder(rt, event.agent) {
                    if !f.join("profile.json").is_file()
                        && rt.store.get::<crate::agents::BotIdentity>(event.agent).is_none_or(|b| {
                            b.scope == crate::agents::DEFAULT_BOT_SCOPE
                                && b.name == crate::agents::DEFAULT_BOT_NAME
                        })
                    {
                        let _ = crate::agents::ensure_default_bot_in_rt(rt);
                    }
                    f
                } else {
                    crate::agents::ensure_default_bot_in_rt(rt)
                        .map_err(HarnessError::Agent)?
                        .1
                };
                let sid = rt
                    .store
                    .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
                    .map(|s| s.id.clone())
                    .unwrap_or_default();
                let summary: String = value.trim().chars().take(512).collect();
                let saved = crate::agents::upsert_bot_memory(
                    &folder,
                    crate::agents::BotMemoryEntry {
                        key: args
                            .key
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                        summary: summary.clone(),
                        source: args
                            .source
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned),
                        version: args.expected_version.unwrap_or(1),
                        tags: args.tags.clone().unwrap_or_default(),
                        revoked: false,
                        updated_at: now(),
                        session_id: sid,
                    },
                )
                .map_err(HarnessError::Agent)?;
                if let Some(mem_block) = crate::agents::compose_bot_dynamic_memories(&folder) {
                    rt.set_prompt_section(
                        PromptSection::new("ziagent.bot_memories", mem_block)
                            .order(17)
                            .dynamic()
                            .for_agent(event.agent),
                    );
                }
                audit(
                    rt,
                    event.agent,
                    "memory.bot_saved",
                    json!({"key": saved.key, "version": saved.version, "summary": saved.summary}),
                )?;
                return Ok((
                    json!({
                        "status": "saved",
                        "scope": "bot",
                        "key": saved.key,
                        "version": saved.version,
                        "source": saved.source,
                        "tags": saved.tags,
                        "summary": saved.summary,
                    }),
                    None,
                ));
            }
            let key = args
                .key
                .as_ref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| HarnessError::Agent("save requires a non-empty key".into()))?;
            // v185: source 对 project/user 层同样可选——缺省补会话来源落盘，
            // 不再与 bot 层「可不填」不一致而让模型空跑一轮。
            let source = args
                .source
                .as_ref()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "session save via memory tool (effect {})",
                        event.effect_id.as_u64()
                    )
                });
            let id = format!(
                "{}-{}",
                rt.store.resource::<RuntimeInstance>().0,
                event.effect_id.as_u64()
            );
            if args.direct {
                let time = now();
                match args.scope {
                    MemoryScope::Project | MemoryScope::All => {
                        let existing_records = store(rt)?.list()?;
                        let actual = existing_records
                            .iter()
                            .find(|record| record.key == *key)
                            .map(|record| record.version);
                        let new_tokens: std::collections::HashSet<String> =
                            ziagent_memory::tokenize_bilingual(value).into_iter().collect();
                        let similar_existing: Vec<String> = existing_records
                            .iter()
                            .filter(|record| record.key != *key && !record.revoked)
                            .filter_map(|record| {
                                let toks: std::collections::HashSet<String> =
                                    ziagent_memory::tokenize_bilingual(&record.value)
                                        .into_iter()
                                        .collect();
                                let inter = new_tokens.intersection(&toks).count() as f64;
                                let union = new_tokens.union(&toks).count().max(1) as f64;
                                (inter / union >= 0.55).then(|| record.key.clone())
                            })
                            .collect();
                        let draft = MemoryDraft {
                            key: key.clone(),
                            value: value.clone(),
                            source: source.clone(),
                            expires_at: args.expires_at,
                            expected_version: args.expected_version.or(actual),
                        };
                        draft.validate(time).map_err(|e| HarnessError::Agent(e.to_string()))?;
                        let record = store(rt)?
                            .save(draft, &format!("auto:{id}"), time)
                            .map_err(|e| HarnessError::Agent(e.to_string()))?;
                        audit(
                            rt,
                            event.agent,
                            "memory.auto_committed",
                            json!({"scope":"project","key":record.key,"version":record.version}),
                        )?;
                        let mut saved_out = json!({
                                "status": "saved",
                                "scope": "project",
                                "key": record.key,
                                "version": record.version,
                                "reversible_via": format!("memory(action=\"revoke\", scope=\"project\", key=\"{}\")", record.key),
                            });
                        if !similar_existing.is_empty()
                            && let Some(obj) = saved_out.as_object_mut()
                        {
                            obj.insert("similar_existing".into(), json!(similar_existing));
                        }
                        return Ok((saved_out, None));
                    }
                    MemoryScope::User => {
                        let actual = user_store(rt)?
                            .list()?
                            .into_iter()
                            .find(|record| record.key == *key)
                            .map(|record| record.version);
                        let udraft = UserMemoryDraft {
                            key: key.clone(),
                            bucket: args.bucket.unwrap_or_default().into(),
                            value: value.clone(),
                            source: source.clone(),
                            tags: args.tags.clone().unwrap_or_default(),
                            expected_version: args.expected_version.or(actual),
                        };
                        udraft.validate().map_err(|e| HarnessError::Agent(e.to_string()))?;
                        let record = user_store(rt)?
                            .save(udraft, &format!("auto:{id}"), time)
                            .map_err(|e| HarnessError::Agent(e.to_string()))?;
                        audit(
                            rt,
                            event.agent,
                            "memory.auto_committed",
                            json!({"scope":"user","bucket":record.bucket.as_str(),"key":record.key,"version":record.version}),
                        )?;
                        return Ok((
                            json!({
                                "status": "saved",
                                "scope": "user",
                                "bucket": record.bucket.as_str(),
                                "key": record.key,
                                "version": record.version,
                                "reversible_via": format!("memory(action=\"revoke\", scope=\"user\", key=\"{}\")", record.key),
                            }),
                            None,
                        ));
                    }
                    MemoryScope::Bot | MemoryScope::Session => unreachable!(),
                }
            }
            if rt.store.get::<SpawnedBy>(event.agent).is_some() {
                return Err(HarnessError::Agent(
                    "only the session root agent can propose memory drafts (pass direct: true for governed immediate save)".into(),
                ));
            }
            let proposal = match args.scope {
                MemoryScope::Project | MemoryScope::All => {
                    let draft = MemoryDraft {
                        key: key.clone(),
                        value: value.clone(),
                        source: source.clone(),
                        expires_at: args.expires_at,
                        expected_version: args.expected_version,
                    };
                    draft.validate(now())?;
                    let actual = store(rt)?
                        .list()?
                        .into_iter()
                        .find(|record| record.key == *key)
                        .map(|record| record.version);
                    if actual != draft.expected_version {
                        return Err(HarnessError::Agent(format!(
                            "project memory version conflict: current {actual:?}"
                        )));
                    }
                    Proposal {
                        id: id.clone(),
                        scope: MemoryScope::Project,
                        draft: Some(draft),
                        user_draft: None,
                    }
                }
                MemoryScope::User => {
                    let udraft = UserMemoryDraft {
                        key: key.clone(),
                        bucket: args.bucket.unwrap_or_default().into(),
                        value: value.clone(),
                        source: source.clone(),
                        tags: args.tags.clone().unwrap_or_default(),
                        expected_version: args.expected_version,
                    };
                    udraft.validate()?;
                    let actual = user_store(rt)?
                        .list()?
                        .into_iter()
                        .find(|record| record.key == *key)
                        .map(|record| record.version);
                    if actual != udraft.expected_version {
                        return Err(HarnessError::Agent(format!(
                            "user memory version conflict: current {actual:?}"
                        )));
                    }
                    Proposal {
                        id: id.clone(),
                        scope: MemoryScope::User,
                        draft: None,
                        user_draft: Some(udraft),
                    }
                }
                MemoryScope::Bot | MemoryScope::Session => unreachable!(),
            };
            let result = json!({"status":"pending_approval","scope":proposal.scope,"proposal":proposal,"approval_command":format!("/memory approve {id}")});
            let mut context = ToolContext::new();
            context
                .insert_result(proposal)
                .map_err(|e| HarnessError::Agent(e.to_string()))?;
            Ok((result, Some(context.into_result_context())))
        }
    }
}

pub(crate) fn manage(
    rt: &Runtime,
    agent: Entity,
    command: MemoryCommand,
) -> Result<Value, HarnessError> {
    let store = store(rt)?;
    let time = now();
    let result = match command {
        MemoryCommand::List { query } => {
            if query.len() > 512 {
                return Err(HarnessError::Agent("查询超过 512 字节".into()));
            }
            json!({"records": matching(store.list()?, &query, 16, true)})
        }
        MemoryCommand::Pending => {
            let current = store
                .list()?
                .into_iter()
                .map(|record| (record.key, record.version))
                .collect::<BTreeMap<_, _>>();
            let user_current = user_store(rt)
                .and_then(|u| Ok(u.list()?))
                .unwrap_or_default()
                .into_iter()
                .map(|record| (record.key, record.version))
                .collect::<BTreeMap<_, _>>();
            let pending = proposals(rt, agent)
                .filter(|proposal| match proposal.scope {
                    MemoryScope::Project | MemoryScope::All => proposal.draft.as_ref().is_some_and(|d| {
                        current.get(&d.key).copied() == d.expected_version
                            && d.expires_at.is_none_or(|at| at > time)
                    }),
                    MemoryScope::User => proposal.user_draft.as_ref().is_some_and(|d| {
                        user_current.get(&d.key).copied() == d.expected_version
                    }),
                    MemoryScope::Bot | MemoryScope::Session => false,
                })
                .take(8)
                .collect::<Vec<_>>();
            json!({"pending": pending})
        }
        MemoryCommand::Approve { id } => {
            let proposal = proposals(rt, agent)
                .find(|proposal| proposal.id == id)
                .ok_or_else(|| HarnessError::Agent("当前会话未找到该记忆草案".into()))?;
            match proposal.scope {
                MemoryScope::Project | MemoryScope::All => {
                    let draft = proposal
                        .draft
                        .ok_or_else(|| HarnessError::Agent("项目知识草案内容缺失".into()))?;
                    audit(
                        rt,
                        agent,
                        "memory.approval_requested",
                        json!({"proposal_id":id,"scope":"project","key":draft.key,"expected_version":draft.expected_version}),
                    )?;
                    let record = store.save(draft, &proposal.id, time)?;
                    audit(
                        rt,
                        agent,
                        "memory.approved",
                        json!({"proposal_id":id,"scope":"project","key":record.key,"version":record.version}),
                    )?;
                    json!({"message":format!("已保存项目知识 {} · 版本 {}", record.key, record.version),"scope":"project","key":record.key,"version":record.version})
                }
                MemoryScope::User => {
                    let udraft = proposal
                        .user_draft
                        .ok_or_else(|| HarnessError::Agent("用户记忆草案内容缺失".into()))?;
                    audit(
                        rt,
                        agent,
                        "memory.approval_requested",
                        json!({"proposal_id":id,"scope":"user","bucket":udraft.bucket.as_str(),"key":udraft.key,"expected_version":udraft.expected_version}),
                    )?;
                    let record = user_store(rt)?.save(udraft, &proposal.id, time)?;
                    audit(
                        rt,
                        agent,
                        "memory.approved",
                        json!({"proposal_id":id,"scope":"user","bucket":record.bucket.as_str(),"key":record.key,"version":record.version}),
                    )?;
                    json!({"message":format!("已保存用户记忆 {} [{}] · 版本 {}", record.key, record.bucket.as_str(), record.version),"scope":"user","bucket":record.bucket.as_str(),"key":record.key,"version":record.version})
                }
                MemoryScope::Bot | MemoryScope::Session => {
                    return Err(HarnessError::Agent("Bot/Session 记忆无需草案批准".into()));
                }
            }
        }
        MemoryCommand::Revoke { key, version } => {
            audit(
                rt,
                agent,
                "memory.revocation_requested",
                json!({"scope":"project","key":key,"version":version}),
            )?;
            let record = store.revoke(&key, version, time)?;
            audit(
                rt,
                agent,
                "memory.revoked",
                json!({"scope":"project","key":record.key,"version":record.version}),
            )?;
            json!({"message":format!("已撤回项目知识 {} · 版本 {}", record.key, record.version),"scope":"project","key":record.key,"version":record.version})
        }
        MemoryCommand::UserList { query } => {
            if query.len() > 512 {
                return Err(HarnessError::Agent("查询超过 512 字节".into()));
            }
            let found = user_store(rt)?.recall_relevant(&query, time, 16)?;
            let records: Vec<Value> = found
                .into_iter()
                .map(|(rec, score)| {
                    json!({
                        "key": rec.key,
                        "bucket": rec.bucket.as_str(),
                        "value": rec.value,
                        "source": rec.source,
                        "tags": rec.tags,
                        "version": rec.version,
                        "hits": rec.hits,
                        "helpful": rec.helpful,
                        "reverted": rec.reverted,
                        "utility_score": score,
                        "status": rec.status(time),
                    })
                })
                .collect();
            json!({"scope":"user","records":records})
        }
        MemoryCommand::UserRevoke { key, version } => {
            audit(
                rt,
                agent,
                "memory.revocation_requested",
                json!({"scope":"user","key":key,"version":version}),
            )?;
            let record = user_store(rt)?.revoke(&key, version, time)?;
            audit(
                rt,
                agent,
                "memory.revoked",
                json!({"scope":"user","key":record.key,"version":record.version}),
            )?;
            json!({"message":format!("已撤回用户记忆 {} · 版本 {}", record.key, record.version),"scope":"user","key":record.key,"version":record.version})
        }
        MemoryCommand::UserPrune => {
            let pruned = user_store(rt)?.prune_stale(time, 0.15)?;
            json!({"scope":"user","pruned":pruned,"message":format!("已淘汰 {} 条过期或低效软习惯", pruned.len())})
        }
    };
    Ok(json!({"project_memory": result}))
}

fn audit(rt: &Runtime, agent: Entity, kind: &str, data: Value) -> Result<(), HarnessError> {
    ziagent_runtime::execution::record_control_event(&rt.store, agent, kind, data)
        .map_err(|error| HarnessError::Persistence(error.to_string()))
}
