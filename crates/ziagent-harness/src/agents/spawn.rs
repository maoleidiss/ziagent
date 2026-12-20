//! 子代理派生、状态查询、档案恢复、控制与任务看板操作。
use super::*;

/// Hard delegation depth cap: root is depth 0, so leaves live at depth 3 and
/// are physically stripped of further delegation (capability removal, mirroring
/// the `can_delegate` gate) instead of relying on prompt advice.
pub(super) const MAX_DELEGATION_DEPTH: usize = 3;

fn delegation_depth(rt: &Runtime, caller: Entity) -> usize {
    let mut depth = 0;
    let mut cur = caller;
    while let Some(parent) = rt.store.get::<SpawnedBy>(cur) {
        depth += 1;
        cur = parent.parent();
    }
    depth
}

fn effective_can_delegate(requested: bool, child_depth: usize) -> bool {
    requested && child_depth < MAX_DELEGATION_DEPTH
}

/// Unset budget fields stay unset: an omitted budget means no artificial ceiling -
/// the agent runs until it finishes, and context growth is handled by compaction
/// instead of a call/token cap. Explicit budgets are respected verbatim.
fn with_role_default_budget(budget: Budget, _profile: &str, _life: &str) -> Budget {
    budget
}

fn normalize_scope(scope: &str) -> String {
    let cleaned: String = scope.trim().replace('\\', "/");
    let cleaned = cleaned.strip_suffix("/**").unwrap_or(&cleaned);
    cleaned.trim_end_matches('/').to_owned()
}

fn scope_contains(outer: &str, inner: &str) -> bool {
    let (o, i) = (normalize_scope(outer), normalize_scope(inner));
    !o.is_empty() && (o == i || i.starts_with(&format!("{o}/")))
}

/// Parallel batch siblings must own disjoint file sets; overlap is prefix-aware
/// (and treats a trailing `/**` glob as its directory prefix).
fn scopes_overlap(a: &[String], b: &[String]) -> bool {
    a.iter()
        .any(|x| b.iter().any(|y| scope_contains(x, y) || scope_contains(y, x)))
}

#[cfg(test)]
mod delegation_admission_tests {
    use super::*;

    #[test]
    fn leaf_depth_strips_further_delegation() {
        assert!(effective_can_delegate(true, 2));
        assert!(!effective_can_delegate(true, MAX_DELEGATION_DEPTH));
        assert!(!effective_can_delegate(false, 1));
    }

    #[test]
    fn role_default_budget_only_when_unset() {
        let b = with_role_default_budget(Budget::default(), "explore", "temporary");
        assert_eq!(b.max_model_calls, None);
        let b = with_role_default_budget(Budget::default(), "implementer", "temporary");
        assert_eq!(b.max_model_calls, None);
        let b = with_role_default_budget(Budget::default(), "general", "fork");
        assert_eq!(b.max_model_calls, None);
        let explicit = Budget { max_model_calls: Some(5), ..Default::default() };
        let b = with_role_default_budget(explicit, "explore", "temporary");
        assert_eq!(b.max_model_calls, Some(5));
    }

    #[test]
    fn write_scope_overlap_is_prefix_aware() {
        assert!(scopes_overlap(&["crates/a".into()], &["crates/a/b.rs".into()]));
        assert!(!scopes_overlap(&["crates/a".into()], &["crates/ab".into()]));
        assert!(scopes_overlap(&["crates/**".into()], &["crates/a".into()]));
        assert!(!scopes_overlap(&[], &["crates/a".into()]));
    }
}

pub(super) fn handle_spawn(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    if let Some(batch) = args.batch_tasks.as_ref().filter(|b| !b.is_empty()) {
        if batch.len() > 16 {
            return Err("batch_tasks supports at most 16 shards per call".into());
        }
        // Contract-first: parallel writers in one batch must declare disjoint write_scope.
        for i in 0..batch.len() {
            for j in (i + 1)..batch.len() {
                if scopes_overlap(&batch[i].write_scope, &batch[j].write_scope) {
                    return Err(format!(
                        "write_scope overlap between shards {} and {}: parallel writers must declare disjoint file sets (contract-first); merge them into one shard or split the files",
                        batch[i].handle.as_deref().unwrap_or("?"),
                        batch[j].handle.as_deref().unwrap_or("?")
                    ));
                }
            }
        }
        let base_handle = args
            .handle
            .as_deref()
            .map(crate::agent_comms::normalize_handle)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "shard".into());
        let mut spawned = Vec::with_capacity(batch.len());
        let mut failed = Vec::new();
        let mut base = args.clone();
        base.batch_tasks = None;
        for (idx, contract) in batch.iter().enumerate() {
            let mut one = base.clone();
            one.task = Some(contract.clone());
            one.handle = Some(
                contract
                    .handle
                    .as_deref()
                    .map(crate::agent_comms::normalize_handle)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{base_handle}-{}", idx + 1)),
            );
            if let Some(p) = contract.profile.as_ref().filter(|s| !s.trim().is_empty()) {
                one.profile = Some(p.clone());
            }
            if let Some(m) = contract.model.as_ref().filter(|s| !s.trim().is_empty()) {
                one.model = Some(m.clone());
            }
            if let Some(e) = contract.effort.as_ref().filter(|s| !s.trim().is_empty()) {
                one.effort = Some(e.clone());
            }
            if let Some(cd) = contract.can_delegate {
                one.can_delegate = cd;
            }
            match spawn_single(rt, call, &one, Some(idx + 1)) {
                Ok(v) => spawned.push(json!({"shard":idx + 1, "agent_id":v["agent_id"],
                    "handle":v["handle"], "model":v["model"], "status":v["task"]["status"]})),
                Err(error) => failed.push(json!({"shard":idx + 1, "handle":one.handle, "error":error})),
            }
        }
        // A sibling failure cannot undo a running worker. Never hide its wait target.
        if spawned.is_empty() {
            return Err(format!("no shards started: {}", Value::Array(failed)));
        }
        let mut result = json!({ "spawned": spawned, "count": spawned.len() });
        if !failed.is_empty() {
            result["failed"] = Value::Array(failed);
        }
        return Ok(Some(result));
    }
    spawn_single(rt, call, args, None).map(Some)
}

fn spawn_single(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
    shard_index: Option<usize>,
) -> Result<Value, String> {
    let caller = call.agent;

    let request = match shard_index {
        Some(idx) => format!("{}:{idx}", call.effect_id.as_u64()),
        None => call.effect_id.as_u64().to_string(),
    };
    let existing = rt.live_agents().iter().copied().find(|&e| {
        rt.store
            .get::<AgentTask>(e)
            .is_some_and(|t| t.request == request)
    });
    if let Some(existing) = existing {
        return Ok(view(rt, existing));
    }
    let caller_depth = delegation_depth(rt, caller);
    if caller_depth >= MAX_DELEGATION_DEPTH {
        return Err(format!(
            "maximum delegation depth ({MAX_DELEGATION_DEPTH}) reached; finish this task directly instead of spawning further"
        ));
    }
    if rt
        .store
        .get::<AgentTask>(caller)
        .is_some_and(|t| !t.can_delegate)
    {
        return Err("this task cannot delegate further".into());
    }
    let root = board_owner(rt, caller);
    let normalized_handle = match args.handle.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let h = crate::agent_comms::normalize_handle(raw);
            if !crate::agent_comms::valid_handle(&h) {
                return Err(
                    "handle must be 1..32 alphanumeric/-/_ chars and not reserved (root/coordinator/all)"
                        .into(),
                );
            }
            if rt
                .store
                .get::<crate::agent_comms::AgentRoster>(root)
                .is_some_and(|r| r.handle_to_id.contains_key(&h))
            {
                return Err(format!("handle @{h} is already taken; choose another"));
            }
            Some(h)
        }
        None => None,
    };
    let workspace_mode = args.workspace_mode.as_deref().unwrap_or("inherit");
    if !matches!(workspace_mode, "inherit" | "worktree") {
        return Err("workspace_mode must be inherit or worktree".into());
    }
    let limit = rt
        .store
        .get::<crate::strategies::StrategyState>(root)
        .map(|s| if s.max_agents == 0 { 16 } else { s.max_agents })
        .unwrap_or(16);
    let live = rt
        .live_agents()
        .iter()
        .copied()
        .filter(|&e| {
            board_owner(rt, e) == root
                && rt.store.get::<AgentTask>(e).is_some_and(|t| {
                    t.status == "running"
                        || t.handoffs
                            .values()
                            .any(|h| matches!(h.delivery.as_str(), "pending" | "queued"))
                })
        })
        .count();
    if live >= limit {
        return Err(format!(
            "active subagent limit ({limit}) reached; wait for completion or raise concurrency"
        ));
    }
    let contract = args.task.clone().ok_or("spawn requires task contract")?;
    if contract.goal.trim().is_empty() {
        return Err("task.goal cannot be empty".into());
    }
    let workspace = rt.store.resource::<AgentEnvironment>().workspace.clone();
    let life = args.lifetime.as_deref().unwrap_or("temporary");
    if !matches!(life, "temporary" | "session" | "bot" | "fork") {
        return Err("lifetime must be temporary, session, bot, or fork".into());
    }
    let mut bot_scope = args.bot_scope.as_deref().unwrap_or("project");
    let (bot_folder, seed) = if life == "bot" {
        let name = args.bot_name.as_deref().ok_or("bot lifetime requires bot_name")?;
        let mut folder = bot_folder_in_rt(rt, bot_scope, name)?;
        let mut seed = read_bot_profile(&folder)?;
        if seed.is_none() && args.bot_scope.is_none() {
            bot_scope = "global";
            folder = bot_folder_in_rt(rt, bot_scope, name)?;
            seed = read_bot_profile(&folder)?;
        }
        if seed.is_none() {
            return Err("Bot not found; use bot_group list_bots/create_bot first".into());
        }
        (Some(folder), seed)
    } else {
        (None, None)
    };
    let budget = args.budget.clone().unwrap_or_default();
    if budget.max_model_calls == Some(0)
        || budget.max_tokens == Some(0)
        || budget.timeout_secs == Some(0)
    {
        return Err("budget limits must be positive integers or omitted".into());
    }
    let title = args
        .title
        .clone()
        .unwrap_or_else(|| contract.goal.chars().take(48).collect());
    let worktree_dir = if workspace_mode == "worktree" {
        let label = normalized_handle.as_deref().unwrap_or(&title);
        let wt_base = args
            .workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| {
                let p = Path::new(raw);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    workspace.join(p)
                }
            })
            .unwrap_or_else(|| {
                if workspace.ancestors().any(|p| p.join(".git").exists()) {
                    workspace.clone()
                } else {
                    contract
                        .context_refs
                        .iter()
                        .filter_map(|r| {
                            let p = Path::new(r.trim());
                            let abs = if p.is_absolute() {
                                p.to_path_buf()
                            } else {
                                workspace.join(p)
                            };
                            abs.ancestors().any(|a| a.join(".git").exists()).then_some(abs)
                        })
                        .next()
                        .unwrap_or_else(|| workspace.clone())
                }
            });
        Some(crate::agent_comms::create_temp_worktree(&wt_base, label)?)
    } else {
        None
    };
    let profile_name = args
        .profile
        .clone()
        .or_else(|| seed.as_ref().map(|s| s.profile.clone()))
        .unwrap_or_else(|| "general".into());
    let budget = with_role_default_budget(budget, &profile_name, life);
    let mut role = profile(&workspace, &profile_name)?;
    let soul_notes = bot_folder
        .as_ref()
        .and_then(|folder| std::fs::read_to_string(folder.join("SOUL.md")).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let custom_role = args
        .role_prompt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| seed.as_ref().and_then(|s| s.role_prompt.as_deref()))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    match (custom_role, soul_notes) {
        (Some(custom), Some(soul)) => {
            role = format!("{custom}\n\nPersistent persona notes (SOUL.md):\n{soul}");
        }
        (Some(custom), None) => role = custom,
        (None, Some(soul)) => role = soul,
        (None, None) => {}
    }
    let override_context_limit = args
        .context_limit
        .or_else(|| seed.as_ref().and_then(|s| s.context_limit));
    let resolved_model = resolve_model_alias(
        rt,
        args.model
            .as_deref()
            .or_else(|| seed.as_ref().and_then(|s| s.model.as_deref())),
    );
    let fork_budget_tokens = if life == "fork" {
        let target_limit = override_context_limit.map(u64::from).or_else(|| {
            resolved_model
                .as_deref()
                .and_then(|m| rt.store.resource::<Models>().connect(m).ok())
                .or_else(|| rt.store.get::<Connection>(caller).cloned())
                .and_then(|c| c.spec.input_limit().map(u64::from))
        });
        target_limit.map(|w| ((w * 70) / 100).max(4096) as usize)
    } else {
        None
    };
    let forked_prefix: Vec<ChatMessage> = if life == "fork" {
        rt.store
            .get::<Conversation>(caller)
            .map(|conv| balanced_prefix(conv.messages(), fork_budget_tokens))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let override_max_output = args
        .max_output_tokens
        .or_else(|| seed.as_ref().and_then(|s| s.max_output_tokens));
    // Resolve fallible Bot capabilities before publishing a live child or handle.
    let mut bot_skill_excerpts: Vec<(String, String)> = Vec::new();
    if let Some(folder) = &bot_folder
        && let Some(bot_name) = args.bot_name.as_deref()
        && rt
            .store
            .get_resource::<crate::capabilities::Capabilities>()
            .is_some()
    {
        let (_local_caps, local_skills) = rt
            .store
            .resource_mut::<crate::capabilities::Capabilities>()
            .register_bot_dir(bot_name, folder)?;
        bot_skill_excerpts.extend(local_skills);
        if let Some(seed_ref) = &seed {
            let caps_res = rt.store.resource::<crate::capabilities::Capabilities>();
            for skill in &seed_ref.skills {
                if let Some(excerpt) = caps_res.read_skill_excerpt(skill) {
                    bot_skill_excerpts.push(excerpt);
                }
            }
        }
    }
    let entity = rt
        .spawn_agent(
            Origin::ChildOf(caller),
            AgentSpec {
                name: title.clone(),
                model: resolved_model,
                effort: args
                    .effort
                    .clone()
                    .or_else(|| seed.as_ref().and_then(|s| s.effort.clone())),
                max_output_tokens: override_max_output,
                system_prompt: (life != "fork")
                    .then(|| crate::prompts::worker_system_prompt(&workspace)),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
    let child_id = id(rt, entity);
    let same_model = args.model.is_none()
        || rt.store.get::<Connection>(caller).is_some_and(|pc| {
            rt.store
                .get::<Connection>(entity)
                .is_some_and(|cc| cc.spec.reference() == pc.spec.reference())
        });
    if life == "fork" && same_model {
        let pk = rt
            .store
            .get::<AgentId>(caller)
            .map(|pid| CacheKey::of(rt.store.get::<CacheKey>(caller), pid).to_owned());
        if let Some(pk) = pk {
            rt.store.insert(entity, CacheKey(pk.clone()));
            rt.store.insert(entity, ParentCacheKey(pk));
        }
    } else if matches!(life, "temporary" | "session") && same_model {
        // 轻量同模型子代理共享统一 worker 前缀缓存键（shared tools + worker_system_prompt），
        // 避免 batch_tasks 多个临时分片互相击穿 KV Cache，同时不携带父级笨重上下文。
        let shared_worker_key = rt
            .store
            .get::<AgentId>(root)
            .map(|rid| format!("{}:worker", CacheKey::of(rt.store.get::<CacheKey>(root), rid)))
            .unwrap_or_else(|| child_id.clone());
        rt.store.insert(entity, CacheKey(child_id.clone()));
        rt.store.insert(entity, ParentCacheKey(shared_worker_key));
    } else {
        rt.store.insert(entity, CacheKey(child_id.clone()));
        rt.store.remove::<ParentCacheKey>(entity);
    }
    let mut comp_prefs = rt
        .store
        .get::<crate::compaction::CompactionPreferences>(caller)
        .or_else(|| rt.store.get::<crate::compaction::CompactionPreferences>(root))
        .cloned()
        .unwrap_or_default();
    if let Some(limit) = override_context_limit {
        comp_prefs.context_limit = Some(limit);
    }
    if let Some(sp) = seed.as_ref().and_then(|s| s.compaction_summary_percent) {
        comp_prefs.summary_percent = Some(sp);
    }
    if let Some(kp) = seed.as_ref().and_then(|s| s.compaction_keep_percent) {
        comp_prefs.keep_percent = Some(kp);
    }
    if comp_prefs != crate::compaction::CompactionPreferences::default() {
        rt.store.insert(entity, comp_prefs);
    }
    if let Some(seed_ref) = &seed {
        if let Some(style_raw) = seed_ref.output_style.as_deref()
            && let Some(style) = crate::quality::OutputStyle::parse(style_raw)
        {
            crate::quality::set_output_style(rt, entity, style);
        }
        for c in &seed_ref.pinned_constraints {
            crate::quality::pin_constraint(rt, entity, c);
        }
        if let Some(vg) = seed_ref.verify_gate {
            crate::strategies::set_verify_gate(rt, entity, vg);
        }
    }
    if life == "bot"
        && let Some(bot_name) = args.bot_name.as_deref()
    {
        rt.store.insert(
            entity,
            BotIdentity {
                scope: bot_scope.to_owned(),
                name: bot_name.to_owned(),
            },
        );
    }
    if !forked_prefix.is_empty()
        && let Some(conv) = rt.store.get_mut::<Conversation>(entity)
    {
        conv.0.extend(forked_prefix);
    }
    if let Some(h) = &normalized_handle {
        crate::agent_comms::register_handle(rt, root, h, &child_id)?;
    }
    let task = AgentTask {
        parent: id(rt, caller),
        title,
        profile: profile_name,
        lifetime: life.into(),
        contract: contract.clone(),
        status: "running".into(),
        report: String::new(),
        request,
        reported_turn: None,
        created_at: now(),
        active_since: now(),
        finished_at: 0,
        budget,
        model_calls: 0,
        tokens: 0,
        usage_incomplete: false,
        can_delegate: effective_can_delegate(args.can_delegate, caller_depth + 1),
        bot_name: args.bot_name.clone(),
        bot_scope: bot_scope.to_owned(),
        role_prompt: role.clone(),
        metered: Default::default(),
        usage_metered: Default::default(),
        handoffs: Default::default(),
        artifacts: Vec::new(),
        bot_checkpoint_turn: None,
        bot_checkpoint_error: None,
        handle: normalized_handle.clone(),
        worktree_path: worktree_dir.as_ref().map(|p| p.display().to_string()),
    };
    let parent_id = id(rt, caller);
    if let Some(shared) = rt.store.get_resource::<crate::extensions::SharedSeen>() {
        shared.0.fork_scope(&parent_id, &child_id);
    }
    if life == "fork" {
        if let Some(emitted) = rt.store.get::<EmittedOverlays>(caller).cloned() {
            rt.store.insert(entity, emitted);
        }
        if same_model
            && let Some(frozen) = rt.store.get::<FrozenOfferedTools>(caller).cloned()
        {
            rt.store.insert(entity, frozen);
        }
        // Cache-Safe Fork：继承父代理静态 PromptSection（如 ziagent.bot_persona / ziagent.bot_skills / ziagent.entrypoint），保证静态系统前缀 100% 字节一致。
        let inherited_sections: Vec<PromptSection> = rt
            .prompt_sections
            .iter()
            .filter(|s| !s.dynamic && s.agent == Some(caller))
            .cloned()
            .map(|s| s.for_agent(entity))
            .collect();
        for sec in inherited_sections {
            rt.set_prompt_section(sec);
        }
    }
    let mut loaded: LoadedTools = inherit_or_get(rt, entity, caller, life == "fork");
    if life != "fork" {
        loaded.0.retain(|name| name != "ask_user_question");
    }
    let mut capabilities: crate::capabilities::LoadedCapabilities =
        inherit_or_get(rt, entity, caller, life == "fork");
    capabilities.0.retain(|cap_name| !cap_name.starts_with("bot:"));
    rt.store.insert(entity, task);
    rt.store.insert(entity, loaded);
    rt.store.insert(entity, capabilities);
    let mut role_body = format!("{WORKER_PROMPT}\nRole: {role}");
    if let Some(h) = &normalized_handle {
        role_body.push_str(&format!("\nYour handle: @{h}"));
    }
    if life == "fork" {
        role_body.push_str("\nFork note: you inherited the parent conversation prefix; focus solely on this task contract and deliver independently.");
    } else {
        rt.set_prompt_section(
            PromptSection::new("ziagent.worker", role_body.clone())
                .order(PromptSection::ORDER_ROLE)
                .dynamic()
                .for_agent(entity),
        );
    }
    let clean_ws = workspace.display().to_string();
    let clean_ws = ziagent_tools::clean_path_str(&clean_ws);
    let mut refs = if let Some(wt) = &worktree_dir {
        let wt_s = wt.display().to_string();
        let wt_s = ziagent_tools::clean_path_str(&wt_s);
        format!(
            "Task contract: {}\nIsolated worktree: {wt_s}\nMain repo path: {clean_ws}",
            serde_json::to_string(&contract).unwrap(),
        )
    } else {
        format!(
            "Task contract: {}\nWorkspace: {clean_ws}",
            serde_json::to_string(&contract).unwrap(),
        )
    };
    if life == "fork" {
        // Cache-Safe Fork：把子代理角色说明与任务契约合并为父前缀之后的单条追加消息，
        // 保持 tools / system / chat_history 前缀与父会话 100% 字节一致，首轮即命中父级 KV Cache。
        refs = format!("<system-reminder name=\"ziagent.worker\">\n{role_body}\n</system-reminder>\n{refs}");
    }
    if !bot_skill_excerpts.is_empty() {
        for (sname, body) in &bot_skill_excerpts {
            if !body.trim().is_empty() {
                refs.push_str(&format!("\n<bot_skill name=\"{sname}\">\n{body}\n</bot_skill>"));
            }
        }
    }
    if let Some(folder) = &bot_folder {
        if let Some(bot_ws) = seed.as_ref().and_then(|s| s.default_workspace.as_deref()) {
            refs.push_str(&format!("\nBot default workspace: {bot_ws}"));
        }
        let memories = read_bot_memory(folder);
        if !memories.is_empty() {
            let recent: Vec<&str> = memories
                .iter()
                .rev()
                .take(5)
                .map(|m| m.summary.as_str())
                .collect();
            refs.push_str(&format!("\nBot cross-session memory: {}", recent.join(" | ")));
        }
    }
    let _ = rt.deliver(
        entity,
        Incoming::new(refs, DeliveryMode::Queue).with_author(Author::agent(
            parent_id.clone(),
            Some(RequestId(call.effect_id.as_u64().to_string())),
        )),
    );
    crate::diagnostic::event(
        "agent.spawned",
        json!({"parent":parent_id,"child":child_id,"request_id":call.effect_id.as_u64()}),
    );
    Ok(if shard_index.is_some() { receipt_view(rt, entity) } else { view(rt, entity) })
}

pub(super) fn handle_status(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    let caller = call.agent;
    let owner_root = board_owner(rt, caller);

    if let Some(raw_name) = &args.agent_id {
        let name = crate::agent_comms::resolve_target_id(rt, owner_root, raw_name);
        let Some(target) = find(rt, &name) else {
            return rt
                .store
                .get::<ArchivedAgents>(owner_root)
                .and_then(|a| a.0.get(&name))
                .cloned()
                .map(Some)
                .ok_or("agent not found".into());
        };
        if !permitted(rt, caller, target) && !is_swarm_peer(rt, caller, target) {
            return Err("agent is outside coordination scope".into());
        }
        return Ok(Some(view(rt, target)));
    }
    let targets: Vec<Entity> = rt
        .live_agents()
        .iter()
        .copied()
        .filter(|&e| permitted(rt, caller, e) || is_swarm_peer(rt, caller, e))
        .collect();
    let roster = rt
        .store
        .get::<crate::agent_comms::AgentRoster>(owner_root)
        .map(|r| r.handle_to_id.clone())
        .unwrap_or_default();
    Ok(Some(json!({
        "agents": targets.into_iter().map(|e| view(rt, e)).collect::<Vec<_>>(),
        "roster": roster,
    })))
}


pub(super) fn rehydrate_archived_agent(
    rt: &mut Runtime,
    call: &StatefulCall,
    archived_id: &str,
    followup_text: &str,
    delivery_mode: DeliveryMode,
    followup_budget: Option<Budget>,
) -> Result<Value, String> {
    let caller = call.agent;
    let owner_root = board_owner(rt, caller);
    let archived = rt
        .store
        .get::<ArchivedAgents>(owner_root)
        .and_then(|a| a.0.get(archived_id))
        .cloned()
        .ok_or("agent not found")?;
    let lifetime = archived["task"]["lifetime"].as_str().unwrap_or("temporary");
    if !matches!(lifetime, "session" | "bot") {
        return Err("temporary subagent already retired; spawn a new one".into());
    }
    let resume_contract: TaskContract =
        serde_json::from_value(archived["resume_meta"]["contract"].clone()).unwrap_or_else(|_| {
            TaskContract {
                goal: archived["task"]["title"]
                    .as_str()
                    .unwrap_or("Continue session subtask")
                    .into(),
                ..Default::default()
            }
        });
    let saved_handle = archived["resume_meta"]["handle"].as_str().map(str::to_owned);
    // 若旧别名仍指向旧归档 ID，先释放再重新绑定到新实体
    if let Some(h) = saved_handle.as_deref()
        && let Some(roster) = rt.store.get_mut::<crate::agent_comms::AgentRoster>(owner_root)
        && roster.handle_to_id.get(h).is_some_and(|id| id == archived_id)
    {
        roster.handle_to_id.remove(h);
        roster.id_to_handle.remove(archived_id);
    }
    let respawn_args = AgentArgs {
        action: AgentAction::Spawn,
        task: Some(resume_contract),
        title: archived["resume_meta"]["title"]
            .as_str()
            .or_else(|| archived["task"]["title"].as_str())
            .map(str::to_owned),
        handle: saved_handle.clone(),
        profile: archived["resume_meta"]["profile"]
            .as_str()
            .or_else(|| archived["task"]["profile"].as_str())
            .map(str::to_owned),
        model: archived["resume_meta"]["model"].as_str().map(str::to_owned),
        effort: archived["resume_meta"]["effort"].as_str().map(str::to_owned),
        context_limit: archived["resume_meta"]["context_limit"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        max_output_tokens: archived["resume_meta"]["max_output_tokens"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        lifetime: Some(lifetime.to_owned()),
        bot_name: archived["resume_meta"]["bot_name"].as_str().map(str::to_owned),
        bot_scope: archived["resume_meta"]["bot_scope"]
            .as_str()
            .map(str::to_owned),
        role_prompt: archived["resume_meta"]["role_prompt"]
            .as_str()
            .map(str::to_owned),
        budget: followup_budget
            .or_else(|| serde_json::from_value(archived["resume_meta"]["budget"].clone()).ok()),
        can_delegate: archived["resume_meta"]["can_delegate"]
            .as_bool()
            .unwrap_or(false),
        ..Default::default()
    };
    let prev_report = archived["task"]["report"].as_str().unwrap_or_default();
    let spawned = handle_spawn(rt, call, &respawn_args)?.ok_or("failed to rehydrate subagent")?;
    if let Some(new_id) = spawned["agent_id"].as_str()
        && let Some(new_entity) = find(rt, new_id)
    {
        if let Some(h) = saved_handle.as_deref() {
            crate::agent_comms::rebind_handle(rt, owner_root, h, new_id);
        }
        let followup_body = if prev_report.is_empty() {
            format!("Followup instruction (inherited from archived agent {archived_id}):\n{followup_text}")
        } else {
            format!(
                "Prior report (from archived agent {archived_id}):\n{prev_report}\n\nFollowup instruction:\n{followup_text}"
            )
        };
        let _ = rt.deliver(
            new_entity,
            Incoming::new(followup_body, delivery_mode)
                .with_author(Author::agent(id(rt, caller), None)),
        );
        return Ok(json!({
            "agent_id": new_id,
            "handle": saved_handle.map(|h| format!("@{h}")),
            "rehydrated_from": archived_id,
            "queued": true
        }));
    }
    Ok(spawned)
}

/// 用户直达投递（桌面端子代理对话输入框）：语义对齐 agent 工具的 Followup——原文直投、
/// 空闲时重置计数并置 running；临时任务已结束/已归档返回 Err，由调用方回退主会话提及。
pub(crate) fn deliver_user_followup(
    rt: &mut Runtime,
    owner: Entity,
    agent_id: &str,
    text: &str,
    mode: crate::command_service::InputMode,
) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("non-empty text is required".into());
    }
    let name = crate::agent_comms::resolve_target_id(rt, owner, agent_id);
    let Some(target) = find(rt, &name) else {
        return Err("agent not found".into());
    };
    if target == owner {
        return Err("target is the main agent".into());
    }
    if board_owner(rt, target) != owner {
        return Err("agent does not belong to this session".into());
    }
    let delivery_mode = match mode {
        crate::command_service::InputMode::Steer => DeliveryMode::Steer,
        crate::command_service::InputMode::Queue => DeliveryMode::Queue,
    };
    {
        let task = rt
            .store
            .get_mut::<AgentTask>(target)
            .ok_or("agent task not found")?;
        if task.lifetime == "temporary" && task.status != "running" {
            return Err("temporary subagent already retired; start a new task from the main agent".into());
        }
        if task.status != "running" {
            task.model_calls = 0;
            task.tokens = 0;
            task.usage_incomplete = false;
            task.active_since = now();
        }
        task.status = "running".into();
    }
    let target_id = id(rt, target);
    let _ = rt.deliver(target, Incoming::new(text.to_owned(), delivery_mode).with_author(Author::user()));
    Ok(target_id)
}

pub(super) fn collect_arg_refs(args: &AgentArgs) -> Vec<String> {
    let mut all_refs = args.refs.clone().unwrap_or_default();
    for extra in [&args.task_id, &args.artifact_ref].into_iter().flatten() {
        if !all_refs.contains(extra) {
            all_refs.push(extra.clone());
        }
    }
    all_refs
}

pub(super) fn handle_control(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    if args.action == AgentAction::Wait {
        return handle_wait(rt, call, args);
    }
    let caller = call.agent;
    let owner_root = board_owner(rt, caller);

    let raw_name = args.agent_id.as_deref().ok_or("agent_id is required")?;
    let name = crate::agent_comms::resolve_target_id(rt, owner_root, raw_name);
    let is_wakeup = matches!(args.action, AgentAction::Followup | AgentAction::Resume);
    let target = match find(rt, &name) {
        Some(entity) => entity,
        None if is_wakeup => {
            let text = args
                .text
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .ok_or("non-empty text is required")?;
            return Ok(Some(rehydrate_archived_agent(
                rt,
                call,
                &name,
                text,
                DeliveryMode::Queue,
                if args.action == AgentAction::Followup {
                    args.budget.clone()
                } else {
                    None
                },
            )?));
        }
        None => return Err("agent not found".into()),
    };
    if is_wakeup && rt.store.get::<SpawnedBy>(target).is_none() && target != caller {
        return Err("subagent cannot wake root agent; use message or wait for handoff".into());
    }
    if !permitted(rt, caller, target) {
        let peer = args.action == AgentAction::Message && is_swarm_peer(rt, caller, target);
        if !peer {
            return Err("agent is outside coordination scope; enable /swarm or use shared board for peer messages".into());
        }
    }
    if args.action == AgentAction::SetModel {
        if rt.turns.contains_key(&target) {
            return Err("target subagent is currently running; switch model while idle/waiting".into());
        }
        if target != caller
            && caller != owner_root
            && rt
                .store
                .get::<SpawnedBy>(target)
                .is_none_or(|p| p.parent() != caller)
        {
            return Err("only coordinator or parent can switch subagent model".into());
        }
        if let Some(m) = resolve_model_alias(rt, args.model.as_deref()) {
            rt.set_model(target, &m, ziagent_runtime::agent::ChoiceKind::ByUser)?;
        }
        if let Some(eff) = args.effort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let parsed = rt
                .store
                .get::<Connection>(target)
                .ok_or("target agent has no model bound; cannot set effort")?
                .spec
                .reasoning
                .parse(eff)
                .map_err(|e| e.to_string())?;
            rt.set_reasoning(
                target,
                ReasoningSetting(parsed),
                ziagent_runtime::agent::ChoiceKind::ByUser,
            )?;
            crate::strategies::refresh_effort_overlay(rt, target);
        }
        if let Some(limit) = args.context_limit {
            crate::compaction::set_context_limit(rt, target, Some(u64::from(limit)))?;
        }
        if let Some(max_out) = args.max_output_tokens {
            rt.store.insert(target, MaxOutputTokens(Some(max_out)));
        }
        return Ok(Some(view(rt, target)));
    }
    if args.action == AgentAction::Checkpoint {
        if rt.turns.contains_key(&target) {
            return Err("Bot is still running; checkpoint after turn finishes".into());
        }
        checkpoint_bot(rt, target)?;
        return Ok(Some(view(rt, target)));
    }
    if args.action == AgentAction::Stop {
        if target != caller
            && caller != owner_root
            && rt
                .store
                .get::<SpawnedBy>(target)
                .is_none_or(|p| p.parent() != caller)
        {
            return Err("can only stop self or direct subagents".into());
        }
        rt.stop_agent(target, StopCause::User, true);
        let wt_note = rt
            .store
            .get::<AgentTask>(target)
            .and_then(|t| t.worktree_path.clone())
            .and_then(|p| {
                let ws = rt.store.resource::<AgentEnvironment>().workspace.clone();
                crate::agent_comms::cleanup_worktree_if_clean(&ws, Path::new(&p))
            });
        return Ok(Some(json!({
            "agent_id": name,
            "stop_requested": true,
            "worktree_note": wt_note,
        })));
    }
    if let Some(task) = rt.store.get::<AgentTask>(target)
        && args.action == AgentAction::Message
        && task.lifetime == "temporary"
        && task.status != "running"
    {
        return Err("temporary task finished; use followup or resume".into());
    }
    let text = args
        .text
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .ok_or("non-empty text is required")?;
    let (priority, delivery_mode) = parse_priority(args.priority.as_deref())?;
    let caller_id = id(rt, caller);
    let target_id = id(rt, target);
    if target != caller {
        crate::agent_comms::check_and_consume_wake_budget(rt, owner_root, &caller_id, &target_id)?;
    }
    let all_refs = collect_arg_refs(args);
    let (proof, verified_refs) = crate::agent_comms::verify_refs(rt, owner_root, caller, &all_refs);
    let from_handle = crate::agent_comms::display_handle(rt, owner_root, caller);
    let target_handle = crate::agent_comms::display_handle(rt, owner_root, target);
    let kind = args.kind.unwrap_or(crate::agent_comms::EnvelopeKind::Directive);
    let msg_id = format!("m-{}", call.effect_id.as_u64());
    let envelope_text = if args.action == AgentAction::Message {
        crate::agent_comms::format_peer_envelope(
            &msg_id,
            &from_handle,
            kind,
            priority,
            proof,
            &all_refs,
            text,
        )
    } else {
        text.to_owned()
    };
    if let Some(task) = rt.store.get_mut::<AgentTask>(target) {
        if task.status != "running" {
            task.active_since = now();
        }
        if args.action == AgentAction::Followup {
            if let Some(b) = &args.budget {
                if b.max_model_calls == Some(0) || b.max_tokens == Some(0) || b.timeout_secs == Some(0) {
                    return Err("budget limits must be positive integers or omitted".into());
                }
                task.budget = b.clone();
            }
            task.model_calls = 0;
            task.tokens = 0;
            task.usage_incomplete = false;
            task.active_since = now();
        }
        task.status = "running".into();
    }
    rt.deliver(
        target,
        Incoming::new(envelope_text, delivery_mode).with_author(Author::agent(caller_id, None)),
    )?;
    Ok(Some(json!({
        "agent_id": target_id,
        "handle": target_handle,
        "msg_id": msg_id,
        "priority": priority,
        "proof": proof,
        "verified_refs": verified_refs,
        "queued": true
    })))
}

pub(super) fn parse_priority(raw: Option<&str>) -> Result<(&str, DeliveryMode), String> {
    let priority = raw.unwrap_or("queue");
    match priority {
        "queue" => Ok((priority, DeliveryMode::Queue)),
        "steer" => Ok((priority, DeliveryMode::Steer)),
        _ => Err("priority must be queue or steer".into()),
    }
}

pub(super) fn handle_board(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    let caller = call.agent;
    let owner_root = board_owner(rt, caller);
    match args.action {
        AgentAction::BoardSearch => Ok(Some(crate::agent_comms::search_board(
            rt,
            owner_root,
            args.query.as_deref(),
            args.limit.unwrap_or(6),
        ))),
        AgentAction::BoardVisit => {
            let post_id = args
                .post_id
                .as_deref()
                .ok_or("board_visit requires post_id")?;
            let post = crate::agent_comms::visit_board_post(rt, owner_root, caller, post_id)?;
            Ok(Some(json!({ "post": post })))
        }
        AgentAction::BoardPost => {
            let text = args.text.as_deref().ok_or("board_post requires non-empty text")?;
            let kind = args.kind.unwrap_or(crate::agent_comms::EnvelopeKind::Finding);
            let all_refs = collect_arg_refs(args);
            let mentions = args.mentions.clone().unwrap_or_default();
            let (priority, delivery_mode) = parse_priority(args.priority.as_deref())?;
            let (post, affected_consumers) = crate::agent_comms::post_to_board(
                rt,
                owner_root,
                caller,
                kind,
                text,
                all_refs,
                mentions,
                args.retract_id.as_deref(),
                now(),
            )?;

            let caller_id = id(rt, caller);
            let mut woken: Vec<Value> = Vec::new();
            let mut skipped_mentions: Vec<Value> = Vec::new();
            let mut post_refs = vec![post.id.clone()];
            post_refs.extend(post.refs.iter().cloned());
            let mention_envelope = crate::agent_comms::format_peer_envelope(
                &post.id,
                &post.from_handle,
                post.kind,
                priority,
                post.proof,
                &post_refs,
                &format!(
                    "{}\n[Board post {} full summary inlined; no need to call board_visit]",
                    post.summary, post.id
                ),
            );
            for raw_mention in &post.mentions {
                let resolved_id =
                    crate::agent_comms::resolve_target_id(rt, owner_root, raw_mention);
                if resolved_id == caller_id {
                    continue;
                }
                if let Err(why) = crate::agent_comms::check_and_consume_wake_budget(
                    rt,
                    owner_root,
                    &caller_id,
                    &resolved_id,
                ) {
                    skipped_mentions.push(json!({ "mention": raw_mention, "reason": why }));
                    continue;
                }
                if let Some(target) = find(rt, &resolved_id) {
                    if let Some(task) = rt.store.get_mut::<AgentTask>(target) {
                        if task.status != "running" {
                            task.active_since = now();
                        }
                        task.status = "running".into();
                    }
                    let _ = rt.deliver(
                        target,
                        Incoming::new(mention_envelope.clone(), delivery_mode)
                            .with_author(Author::agent(caller_id.clone(), None)),
                    );
                    if let Some(board) = rt.store.get_mut::<crate::agent_comms::SharedBoard>(owner_root)
                        && let Some(p) = board.posts.get_mut(&post.id)
                        && !p.consumers.contains(&resolved_id)
                    {
                        p.consumers.push(resolved_id.clone());
                    }
                    woken.push(json!({ "mention": raw_mention, "agent_id": resolved_id, "priority": priority }));
                } else if rt
                    .store
                    .get::<ArchivedAgents>(owner_root)
                    .is_some_and(|a| a.0.contains_key(&resolved_id))
                {
                    match rehydrate_archived_agent(
                        rt,
                        call,
                        &resolved_id,
                        &mention_envelope,
                        delivery_mode,
                        None,
                    ) {
                        Ok(info) => woken.push(json!({ "mention": raw_mention, "rehydrated": info })),
                        Err(why) => skipped_mentions.push(json!({ "mention": raw_mention, "reason": why })),
                    }
                } else {
                    skipped_mentions.push(json!({ "mention": raw_mention, "reason": "target agent not found" }));
                }
            }

            // Airlock lineage notification for active downstream consumers of retracted posts
            let mut notified_consumers = Vec::new();
            if let Some(old_id) = args.retract_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && !affected_consumers.is_empty()
            {
                let alert_refs = vec![old_id.to_owned(), post.id.clone()];
                let alert_body = format!(
                    "Board post {old_id} you cited was retracted/corrected by {} (new post {}): {}",
                    post.from_handle, post.id, post.summary
                );
                let alert_env = crate::agent_comms::format_peer_envelope(
                    &format!("retract-{}", post.id),
                    &post.from_handle,
                    crate::agent_comms::EnvelopeKind::Alert,
                    "steer",
                    crate::agent_comms::ProofStatus::Stale,
                    &alert_refs,
                    &alert_body,
                );
                for cid in affected_consumers {
                    if let Some(target) = find(rt, &cid) {
                        let _ = rt.deliver(
                            target,
                            Incoming::new(alert_env.clone(), DeliveryMode::Steer)
                                .with_author(Author::agent(caller_id.clone(), None)),
                        );
                        notified_consumers.push(cid);
                    }
                }
            }

            Ok(Some(json!({
                "post": post,
                "woken": woken,
                "skipped_mentions": skipped_mentions,
                "retract_notified_consumers": notified_consumers,
            })))
        }
        _ => Err("unsupported board action".into()),
    }
}

pub(super) fn handle_task_board(
    rt: &mut Runtime,
    call: &StatefulCall,
    args: &AgentArgs,
) -> Result<Option<Value>, String> {
    let caller = call.agent;

    let root = board_owner(rt, caller);
    if !rt.store.has::<TaskBoard>(root) {
        rt.store.insert(root, TaskBoard::default());
    }
    if args.action == AgentAction::TaskList {
        let board = &rt.store.get::<TaskBoard>(root).unwrap().0;
        let ready_task_ids: Vec<&str> = board
            .values()
            .filter(|t| {
                t.status == "pending"
                    && t.depends_on
                        .iter()
                        .all(|d| board.get(d).is_some_and(|dep| dep.status == "completed"))
            })
            .map(|t| t.id.as_str())
            .collect();
        return Ok(Some(json!({
            "tasks": board,
            "ready_task_ids": ready_task_ids,
        })));
    }
    let task_id = args
        .task_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or("task_update requires non-empty task_id")?;
    let owner = id(rt, caller);
    let is_root = caller == root;
    let board = rt.store.get_mut::<TaskBoard>(root).unwrap();
    let previous = board.0.get(&task_id);
    if let Some(expected) = args.expected_revision {
        match previous {
            None if expected != 0 => {
                return Err("new task does not exist; omit expected_revision or pass 0".into());
            }
            Some(prev) if prev.revision != expected => {
                return Err(format!(
                    "task {task_id} version conflict: expected revision={expected}, actual revision={}; run task_list first",
                    prev.revision
                ));
            }
            _ => {}
        }
    }
    if !is_root && previous.is_some_and(|t| t.status == "in_progress" && t.owner != owner) {
        return Err("task is already claimed by another agent".into());
    }
    let status = args
        .status
        .as_deref()
        .or_else(|| previous.map(|t| t.status.as_str()))
        .unwrap_or("pending");
    if !matches!(
        status,
        "pending" | "in_progress" | "completed" | "blocked" | "cancelled"
    ) {
        return Err("invalid task status".into());
    }
    let title = args
        .title
        .clone()
        .or_else(|| previous.map(|t| t.title.clone()))
        .filter(|s| !s.trim().is_empty())
        .ok_or("new task requires non-empty title")?;
    let depends_on = args
        .depends_on
        .clone()
        .unwrap_or_else(|| previous.map(|t| t.depends_on.clone()).unwrap_or_default());
    let evidence = args
        .evidence
        .clone()
        .unwrap_or_else(|| previous.map(|t| t.evidence.clone()).unwrap_or_default());
    if evidence.iter().any(|r| r.trim().is_empty())
        || (status == "completed" && evidence.is_empty())
    {
        return Err("completed requires non-empty evidence references".into());
    }
    if depends_on.contains(&task_id) {
        return Err("task cannot depend on itself".into());
    }
    if depends_on.iter().any(|dep| !board.0.contains_key(dep)) {
        return Err("dependency task does not exist".into());
    }
    let mut pending = depends_on.clone();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(dep) = pending.pop() {
        if dep == task_id {
            return Err("dependency cycle detected".into());
        }
        if seen.insert(dep.clone())
            && let Some(task) = board.0.get(&dep)
        {
            pending.extend(task.depends_on.clone());
        }
    }
    if matches!(status, "in_progress" | "completed")
        && depends_on
            .iter()
            .any(|d| board.0.get(d).is_none_or(|t| t.status != "completed"))
    {
        return Err("dependency tasks are not yet completed".into());
    }
    let task = BoardTask {
        id: task_id.clone(),
        title,
        status: status.into(),
        depends_on,
        evidence,
        owner: if status == "in_progress" {
            owner
        } else {
            previous.map(|t| t.owner.clone()).unwrap_or(owner)
        },
        revision: previous.map_or(1, |p| p.revision.saturating_add(1)),
    };
    board.0.insert(task_id, task.clone());
    crate::todo::sync_from_task_board(rt, root, &task);
    Ok(Some(json!({"task":task})))
}

pub(super) fn board_owner(rt: &Runtime, mut agent: Entity) -> Entity {
    while let Some(parent) = rt.store.get::<SpawnedBy>(agent) {
        agent = parent.parent();
    }
    agent
}
