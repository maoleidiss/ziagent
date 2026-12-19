//! 全局统一 Bot 自主自进化延迟工具（`evolve`，归属延迟能力 `evolution`；按需通过 `tool_search` 加载，不污染常驻静态前缀）：
//! - 普通对话自动绑定默认通用 Bot（`global:default`），与 1v1 Bot、群聊 Bot、Bot 子代理共享同一进化内核；
//! - 支持自主进化自身 `SOUL.md`、`role_prompt`、`tagline`、`pinned_constraints`、`output_style`、`verify_gate`、记忆与私有/项目/全局可执行技能；
//! - 内置 DoppelVet 不变核安全门禁、QuickJS 语法检查、写前自动快照（最多保留 10 份）与一键热回滚；
//! - 严格遵守长期红线：永不修改用户 `effort`、永不禁用/锁定任何工具。
use crate::{
    HarnessError,
    agents::{
        AgentTask, BotIdentity, BotMemoryEntry, BotProfile, DEFAULT_BOT_NAME, DEFAULT_BOT_SCOPE,
        append_bot_memory, bot_folder_in_rt, compose_bot_dynamic_memories,
        compose_bot_persona_prompt_at_folder, ensure_default_bot_in_rt, publish_bot_profile,
        read_bot_memory, read_bot_profile, read_bot_stats, summarize_bot_at_folder,
    },
    capabilities::Capabilities,
    evolution::{
        EvolutionArtifactKind, FrictionRecord, active_skills_index, approve_draft_into,
        eval_bench, global_evolution_workspace, list_drafts_detailed, list_status,
        promote_direct_skill, propose_typed_draft_scoped, prune_underperforming, read_draft,
        record_friction, record_utility_feedback, reject_draft, resolve_known_skill_id, skills_dir,
        verify_draft_gate, verify_text_invariants,
    },
    extensions::RuntimePaths,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use ziagent_core::tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

const MAX_SOUL_BYTES: usize = 24 * 1024;
const MAX_ROLE_PROMPT_BYTES: usize = 16 * 1024;
const MAX_SNAPSHOTS: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum EvolveAction {
    #[default]
    Status,
    UpdateSelf,
    CreateSkill,
    ListDrafts,
    InspectDraft,
    PromoteDraft,
    RejectDraft,
    Bench,
    Feedback,
    Prune,
    Rollback,
    ReportFriction,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EvolveArgs {
    /// Action: `status` | `update_self` | `create_skill` | `list_drafts` | `inspect_draft` | `promote_draft` | `reject_draft` | `bench` | `feedback` | `prune` | `rollback` | `report_friction`.
    #[serde(default)]
    action: EvolveAction,
    /// For `status` (v16): false (default) returns a compact summary-first payload (counts, recent friction, active skill names); true returns full drafts/patterns/utility ledger. Default avoids multi-10KB status dumps drowning the signal.
    #[serde(default)]
    verbose: bool,
    /// For `update_self`: new or appended SOUL.md markdown content (<= 8 KiB).
    soul_md: Option<String>,
    /// For `update_self`: `"replace"` (default) or `"append"` for `soul_md`.
    soul_mode: Option<String>,
    /// For `update_self`: concise persona/methodology prompt (<= 4 KiB).
    role_prompt: Option<String>,
    /// For `update_self`: short Bot tagline.
    tagline: Option<String>,
    /// For `update_self`: up to 6 starter prompt suggestions.
    starter_prompts: Option<Vec<String>>,
    /// For `update_self`: output style (`concise`/`detailed`/`silent`/`default`).
    output_style: Option<String>,
    /// For `update_self`: pinned constraints list.
    pinned_constraints: Option<Vec<String>>,
    /// For `update_self`: append to existing pinned constraints instead of replacing.
    #[serde(default)]
    append_constraints: bool,
    /// For `update_self`: toggle pre-stop verification gate.
    verify_gate: Option<bool>,
    /// For `update_self`: preferred skill names list.
    skills: Option<Vec<String>>,
    /// For `update_self`: append a concise memory note to this Bot's persistent memory.
    memory_note: Option<String>,
    /// For `create_skill` / `feedback` / `inspect_draft` / `promote_draft` / `reject_draft` / `bench`: skill or draft slug ID (alphanumeric, `-`, `_`).
    id: Option<String>,
    /// For `create_skill`: `"harness_adapter"` | `"compiled_ptc_skill"` | `"verifier_rule"`.
    kind: Option<EvolutionArtifactKind>,
    /// For `create_skill`: concise one-line description with clear scope boundaries.
    description: Option<String>,
    /// For `create_skill`: full markdown body (must contain ```js block for `compiled_ptc_skill`).
    body_markdown: Option<String>,
    /// For `create_skill`: tools that trigger or relate to this skill (for REM & attribution).
    trigger_tools: Option<Vec<String>>,
    /// For `create_skill`: `"bot"` (private), `"project"` (workspace, default), or `"global"` (cross-Bot shared).
    target_scope: Option<String>,
    /// For `create_skill`: immediately promote into probation & hot-register (default true).
    auto_promote: Option<bool>,
    /// For `feedback`: whether the skill was helpful (true) or hurt/misled (false).
    helpful: Option<bool>,
    /// For `rollback`: optional snapshot ID (defaults to latest snapshot).
    snapshot_id: Option<String>,
    /// For `report_friction`: friction category (`env` | `tool` | `credential` | `prompt` | `harness`).
    category: Option<String>,
    /// For `report_friction`: concise factual description of the harness/environment friction encountered.
    summary: Option<String>,
    /// For `report_friction`: related tool name, if any.
    tool_name: Option<String>,
    /// For `report_friction`: minimal repro command or context hint.
    repro_hint: Option<String>,
    /// For `reject_draft`: optional rejection reason written to audit trail.
    reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BotSnapshot {
    id: String,
    timestamp_ms: u64,
    profile: BotProfile,
    soul_md: Option<String>,
    #[serde(default)]
    memory_json: Option<String>,
}

pub fn install(rt: &mut Runtime) {
    rt.tools.register_stateful(
        "evolve",
        "Autonomous Bot self-evolution (works for default general Bot, 1v1 Bots, group Bots, and subagent Bots): `status` inspects persona/skills/runtime_context/ledger/autodream (compact summary by default; `verbose=true` for full drafts/patterns/ledger); `update_self` refines own SOUL.md, role_prompt, constraints, output_style, verify_gate, and memories with snapshot+rollback and live hot-reload (never modifies user effort); `create_skill` authors & hot-activates verified harness_adapter, executable compiled_ptc_skill (`skills.<name>()` in ptc), or verifier_rule at bot/project/global scope; `list_drafts`/`inspect_draft`/`promote_draft`/`reject_draft` govern workspace evolution drafts end-to-end; `bench` runs deterministic offline gate/eval verification; `feedback` records utility; `prune` retires stale skills; `rollback` restores previous snapshot; `report_friction` logs harness/environment/tool friction.",
        ToolOptions {
            dynamic: true,
            deferred: Some(DeferredTool {
                capability: "evolve".into(),
                version: "1".into(),
                load_hint: None,
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "capability:evolve".into(),
                version: "1".into(),
                side_effect_scope: "evolution_state".into(),
                concurrency_safe: false,
                ..Default::default()
            }),
            ..Default::default()
        },
        |rt, event, args: EvolveArgs| match handle(rt, &event, args) {
            Ok(val) => Ok(StatefulReply::Immediate(ToolResult::success(
                ToolOutput::json(val),
            ))),
            Err(err) => Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::other(err.to_string()),
            ))),
        },
    );
}

fn workspace_of(rt: &Runtime) -> Result<PathBuf, HarnessError> {
    rt.store
        .get_resource::<RuntimePaths>()
        .map(|p| p.workspace.clone())
        .ok_or_else(|| HarnessError::Agent("缺少工作区路径上下文".into()))
}

fn resolve_agent_bot(
    rt: &mut Runtime,
    agent: Entity,
    _workspace: &Path,
    materialize: bool,
) -> Result<(String, String, PathBuf), HarnessError> {
    if let Some(ident) = rt.store.get::<BotIdentity>(agent).cloned() {
        let folder = bot_folder_in_rt(rt, &ident.scope, &ident.name)
            .map_err(HarnessError::Agent)?;
        if materialize && ident.scope == DEFAULT_BOT_SCOPE && ident.name == DEFAULT_BOT_NAME {
            let _ = ensure_default_bot_in_rt(rt).map_err(HarnessError::Agent)?;
        }
        return Ok((ident.scope, ident.name, folder));
    }
    if let Some(task) = rt.store.get::<AgentTask>(agent)
        && let Some(name) = task.bot_name.as_deref()
    {
        let scope = if task.bot_scope.is_empty() {
            "project"
        } else {
            task.bot_scope.as_str()
        };
        let folder = bot_folder_in_rt(rt, scope, name).map_err(HarnessError::Agent)?;
        return Ok((scope.to_owned(), name.to_owned(), folder));
    }
    if materialize {
        let (_, folder) = ensure_default_bot_in_rt(rt).map_err(HarnessError::Agent)?;
        rt.store.insert(
            agent,
            BotIdentity {
                scope: DEFAULT_BOT_SCOPE.into(),
                name: DEFAULT_BOT_NAME.into(),
            },
        );
        return Ok((DEFAULT_BOT_SCOPE.into(), DEFAULT_BOT_NAME.into(), folder));
    }
    let folder = bot_folder_in_rt(rt, DEFAULT_BOT_SCOPE, DEFAULT_BOT_NAME)
        .map_err(HarnessError::Agent)?;
    Ok((DEFAULT_BOT_SCOPE.into(), DEFAULT_BOT_NAME.into(), folder))
}

fn save_snapshot(folder: &Path, prof: &BotProfile) -> Result<String, HarnessError> {
    let hist_dir = folder.join("history");
    std::fs::create_dir_all(&hist_dir)?;
    let ts = ziagent_core::now_ms();
    let id = format!("snap-{ts}");
    let soul = std::fs::read_to_string(folder.join("SOUL.md")).ok();
    let memory_json = std::fs::read_to_string(folder.join("memory.json")).ok();
    let snap = BotSnapshot {
        id: id.clone(),
        timestamp_ms: ts,
        profile: prof.clone(),
        soul_md: soul,
        memory_json,
    };
    let bytes = serde_json::to_vec_pretty(&snap)
        .map_err(|e| HarnessError::Agent(format!("序列化快照失败：{e}")))?;
    ziagent_tools::fs::write_atomic(&hist_dir.join(format!("{id}.json")), &bytes)?;
    // 保留最近 MAX_SNAPSHOTS 份快照
    if let Ok(entries) = std::fs::read_dir(&hist_dir) {
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        if files.len() > MAX_SNAPSHOTS {
            for old in files.iter().take(files.len() - MAX_SNAPSHOTS) {
                let _ = std::fs::remove_file(old);
            }
        }
    }
    Ok(id)
}

fn list_snapshots(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder.join("history")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            (p.extension().is_some_and(|ext| ext == "json"))
                .then(|| p.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
                .flatten()
        })
        .collect();
    ids.sort();
    ids
}

fn hot_reload_agent_bot(
    rt: &mut Runtime,
    agent: Entity,
    _workspace: &Path,
    scope: &str,
    name: &str,
    folder: &Path,
    static_persona_changed: bool,
) -> Result<(), HarnessError> {
    let Some(summary) = summarize_bot_at_folder(scope, name, folder).map_err(HarnessError::Agent)?
    else {
        return Ok(());
    };
    if static_persona_changed {
        let persona = compose_bot_persona_prompt_at_folder(Some(folder), &summary);
        rt.set_prompt_section(
            PromptSection::new("ziagent.bot_persona", persona)
                .order(12)
                .for_agent(agent),
        );
    }
    if let Some(mem_block) = compose_bot_dynamic_memories(folder) {
        rt.set_prompt_section(
            PromptSection::new("ziagent.bot_memories", mem_block)
                .order(17)
                .dynamic()
                .for_agent(agent),
        );
    } else {
        rt.remove_prompt_section("ziagent.bot_memories", Some(agent));
    }
    if rt.store.get_resource::<Capabilities>().is_some() {
        let (_caps, mut excerpts) = rt
            .store
            .resource_mut::<Capabilities>()
            .register_bot_dir(name, folder)
            .map_err(HarnessError::Agent)?;
        let mut seen: std::collections::BTreeSet<String> = excerpts
            .iter()
            .map(|(s, _)| s.strip_prefix("skill:").unwrap_or(s).to_owned())
            .collect();
        let caps_ref = rt.store.resource::<Capabilities>();
        for s in &summary.skills {
            let short = s.strip_prefix("skill:").unwrap_or(s);
            if !seen.contains(short)
                && let Some(ex) = caps_ref.read_skill_excerpt(s)
            {
                seen.insert(short.to_owned());
                excerpts.push(ex);
            }
        }
        let retired_ids = crate::evolution::retired_skill_ids(
            &rt.store.resource::<crate::extensions::RuntimePaths>().workspace,
        );
        let non_empty: Vec<&(String, String)> = excerpts
            .iter()
            .filter(|(sname, b)| {
                !b.trim().is_empty()
                    && !retired_ids.contains(&crate::evolution::normalize_skill_id(
                        sname.strip_prefix("skill:").unwrap_or(sname),
                    ))
            })
            .collect();
        if !non_empty.is_empty() {
            let body = non_empty
                .iter()
                .map(|(sname, b)| format!("<bot_skill name=\"{sname}\">\n{b}\n</bot_skill>"))
                .collect::<Vec<_>>()
                .join("\n");
            rt.set_prompt_section(
                PromptSection::new("ziagent.bot_skills", body)
                    .order(13)
                    .for_agent(agent),
            );
        } else {
            rt.remove_prompt_section("ziagent.bot_skills", Some(agent));
        }
    }
    if let Some(style_raw) = summary.output_style.as_deref()
        && let Some(style) = crate::quality::OutputStyle::parse(style_raw)
    {
        crate::quality::set_output_style(rt, agent, style);
    }
    if let Some(vg) = summary.verify_gate {
        crate::strategies::set_verify_gate(rt, agent, vg);
    } else if static_persona_changed {
        crate::strategies::set_verify_gate(rt, agent, false);
    }
    Ok(())
}

fn audit_evolve(rt: &Runtime, agent: Entity, kind: &str, payload: Value) {
    let _ = ziagent_runtime::execution::record_control_event(&rt.store, agent, kind, payload);
}

fn bench_dry_run(code: &str) -> String {
    let prelude = "const __calls=[]; const __stub=new Proxy({},{get:(t,p)=>{__calls.push(String(p)); return async()=>({ok:true,stub:String(p)});}}); const tools=__stub; const skills=__stub; const params={}; const mapLimit=async()=>[]; const batch=async()=>[]; const chain=async()=>null; globalThis.__done=undefined; globalThis.__err=undefined;";
    let wrapped = format!("{prelude} (async()=>{{ {code} }})().then(()=>{{globalThis.__done=__calls.join(',');}}, e=>{{globalThis.__err=String(e)}});");
    let runtime = match rquickjs::Runtime::new() {
        Ok(r) => r,
        Err(e) => return format!("failed: runtime {e}"),
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    runtime.set_interrupt_handler(Some(Box::new(move || std::time::Instant::now() > deadline)));
    let ctx = match rquickjs::Context::full(&runtime) {
        Ok(c) => c,
        Err(e) => return format!("failed: context {e}"),
    };
    let setup: Result<(), Box<dyn std::error::Error>> = ctx.with(|ctx| {
        let _: rquickjs::Value = ctx.eval(wrapped.as_str())?;
        Ok::<(), Box<dyn std::error::Error>>(())
    });
    if let Err(e) = setup {
        return format!("failed: setup {e}");
    }
    loop {
        if let Err(e) = runtime.execute_pending_job() {
            return format!("failed: job {e}");
        }
        let err_now: Result<Option<String>, Box<dyn std::error::Error>> = ctx.with(|ctx| {
            Ok::<_, Box<dyn std::error::Error>>(ctx.eval::<Option<String>, &str>("globalThis.__err")?)
        });
        if let Ok(Some(err)) = err_now {
            return format!("failed: {err}");
        }
        let done_now: Result<Option<String>, Box<dyn std::error::Error>> = ctx.with(|ctx| {
            Ok::<_, Box<dyn std::error::Error>>(ctx.eval::<Option<String>, &str>("globalThis.__done")?)
        });
        if let Ok(Some(calls)) = done_now {
            return format!("dry_run_ok stub_calls=[{calls}]");
        }
        if std::time::Instant::now() > deadline {
            return "failed: timeout 2s".to_owned();
        }
    }
}

pub(crate) fn build_runtime_context(rt: &Runtime, agent: Entity) -> Value {
    let model = rt
        .store
        .get::<Connection>(agent)
        .map(|c| c.spec.reference().to_string());
    let effort = rt
        .store
        .get::<ReasoningSetting>(agent)
        .and_then(|v| v.0)
        .map(|r| match r {
            ziagent_core::completion::Reasoning::Off => "off".to_owned(),
            ziagent_core::completion::Reasoning::Effort(e) => e.as_str().to_owned(),
            ziagent_core::completion::Reasoning::Budget { tokens } => format!("budget:{tokens}"),
            other => format!("{other:?}"),
        });
    let turns = rt
        .store
        .get::<Conversation>(agent)
        .map(|c| c.turns().count())
        .unwrap_or(0);
    let active_goal = rt
        .store
        .get::<crate::strategies::StrategyState>(agent)
        .and_then(|s| s.goal.as_ref())
        .map(|g| {
            json!({
                "id": g.id,
                "condition": g.condition,
                "status": g.status,
                "continuations": g.continuations,
                "max_continuations": g.max_continuations,
                "criteria_count": g.criteria.len(),
                "criteria": g.criteria,
                "same_failure_streak": g.same_failure_streak,
                "last_failure_reason": g.last_failure_reason,
            })
        });
    let strategy_modes: Vec<&str> = {
        let mut modes = Vec::new();
        if let Some(s) = rt.store.get::<crate::strategies::StrategyState>(agent) {
            if s.plan {
                modes.push("plan");
            }
            if s.explore.is_some() {
                modes.push("explore");
            }
            if s.swarm {
                modes.push("swarm");
            }
        }
        modes
    };
    let mode = if strategy_modes.is_empty() {
        "normal".to_owned()
    } else {
        strategy_modes.join("+")
    };
    json!({
        "model": model,
        "effort": effort,
        "mode": mode,
        "strategy_modes": strategy_modes,
        "turns": turns,
        "user_turns": turns,
        "active_goal": active_goal,
    })
}

fn handle(rt: &mut Runtime, event: &StatefulCall, args: EvolveArgs) -> Result<Value, HarnessError> {
    let workspace = workspace_of(rt)?;
    let agent = event.agent;
    match args.action {
        EvolveAction::Status => {
            let (scope, name, folder) = resolve_agent_bot(rt, agent, &workspace, false)?;
            let prof = read_bot_profile(&folder).ok().flatten();
            let soul_excerpt: String = std::fs::read_to_string(folder.join("SOUL.md"))
                .unwrap_or_default()
                .chars()
                .take(1024)
                .collect();
            let memories = read_bot_memory(&folder);
            let stats = read_bot_stats(&folder);
            let snapshots = list_snapshots(&folder);
            let active_skills: Vec<Value> = active_skills_index(&workspace, Some(&folder), 16)
                .into_iter()
                .map(|(n, k, d)| {
                    // v185: 默认简版只回名与类型（描述留给 verbose），避免 status 一次回数 KB
                    if args.verbose {
                        json!({"name": n, "kind": k, "description": d})
                    } else {
                        json!({"name": n, "kind": k})
                    }
                })
                .collect();
            let runtime_context = build_runtime_context(rt, agent);
            // Live count: the on-disk AutoDream digest can lag reality
            // (it showed 0 while active project memories existed).
            let live_project_memory_count =
                crate::project_memory::list_active_project_memory(&workspace, ziagent_core::now_ms() / 1000).len();
            let digest_path = workspace
                .join(".ziagent")
                .join("memory")
                .join("autodream_digest.json");
            let digest_raw = std::fs::read_to_string(&digest_path).unwrap_or_default();
            let autodream_digest = serde_json::from_str::<Value>(&digest_raw)
                .ok()
            .map(|d| {
                json!({
                    "consolidated_at_ms": d.get("consolidated_at_ms"),
                    "sessions_total": d.get("sessions_total"),
                    "active_project_memory_count": live_project_memory_count,
                    "experience_pattern_count": d.get("experience_patterns").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                    "proposed_drafts": d.get("proposed_drafts").cloned().unwrap_or_else(|| json!([])),
                })
            })
            .unwrap_or_else(|| {
                json!({
                    "active_project_memory_count": live_project_memory_count,
                    "experience_pattern_count": 0,
                    "proposed_drafts": [],
                })
            });
            let mut autodream_digest = autodream_digest;
            if let Some(obj) = autodream_digest.as_object_mut() {
                obj.insert(
                    "digest_path".into(),
                    json!(ziagent_tools::clean_path_str(&digest_path.display().to_string())),
                );
                obj.insert(
                    "digest_excerpt".into(),
                    json!(digest_raw.chars().take(512).collect::<String>()),
                );
            }
            let mut evolution = list_status(&workspace);
            let utility_total = evolution
                .get("utility_ledger")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            if utility_total > 20 {
                if let Some(ledger) = evolution.get_mut("utility_ledger").and_then(Value::as_array_mut) {
                    ledger.sort_by_key(|e| {
                        std::cmp::Reverse(e.get("exposures").and_then(Value::as_u64).unwrap_or(0))
                    });
                    ledger.truncate(20);
                }
                if let Some(obj) = evolution.as_object_mut() {
                    obj.insert("utility_total".into(), json!(utility_total));
                    obj.insert("utility_truncated".into(), json!(true));
                }
            }
            let skills_health = {
                let pats = evolution
                    .get("patterns")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let retired = pats
                    .iter()
                    .filter(|p| p.get("retired").and_then(Value::as_bool) == Some(true))
                    .count();
                let probation = pats
                    .iter()
                    .filter(|p| {
                        p.get("probation").and_then(Value::as_bool) == Some(true)
                            && p.get("retired").and_then(Value::as_bool) != Some(true)
                    })
                    .count();
                json!({
                    "patterns_total": pats.len(),
                    "probation": probation,
                    "retired": retired,
                    "healthy": pats.len().saturating_sub(probation + retired),
                    "active_skills": active_skills.len(),
                })
            };
            let summary = json!({
                "mode": runtime_context.get("mode").cloned().unwrap_or_else(|| json!("normal")),
                "active_goal_status": runtime_context.get("active_goal").and_then(|g| g.get("status")).cloned(),
                "friction_count": evolution.get("friction_count").cloned(),
                "experience_count": evolution.get("experience_count").cloned(),
                "drafts_count": evolution.get("drafts").and_then(Value::as_array).map(|a| a.len()),
                "skills_health": skills_health,
                "recent_friction": evolution.get("recent_friction").and_then(Value::as_array).map(|a| a.iter().take(5).cloned().collect::<Vec<_>>()),
                "active_skill_names": active_skills.iter().filter_map(|s| s.get("name").cloned()).collect::<Vec<_>>(),
                "autodream_consolidated_at_ms": autodream_digest.get("consolidated_at_ms").cloned(),
            });
            if !args.verbose {
                // v16: 默认简版——只给决策需要的计数与最近摩擦，全量 drafts/patterns/ledger
                // 需显式 verbose=true。避免 status 一次回数万字把信号淹没(v16 实测最差信噪比)。
                return Ok(json!({
                    "summary": summary,
                    "bot": {
                        "scope": scope,
                        "name": name,
                        "materialized": prof.is_some(),
                        "profile": prof.as_ref().map(|p| &p.profile),
                        "skills": prof.as_ref().map(|p| &p.skills),
                        "memory_count": memories.iter().filter(|m| !m.revoked).count(),
                        "stats": {
                            "total_runs": stats.total_runs,
                            "total_model_calls": stats.total_model_calls,
                            "session_count": stats.session_refs.len(),
                        },
                        "snapshots": snapshots,
                    },
                    "runtime_context": runtime_context,
                    "active_skills": active_skills,
                    "autodream_digest": autodream_digest,
                    "detail_hint": "evolve status with verbose=true returns full drafts/patterns/utility ledger; use list_drafts/inspect_draft for individual drafts.",
                }));
            }
            Ok(json!({
                "summary": summary,
                "bot": {
                    "scope": scope,
                    "name": name,
                    "materialized": prof.is_some(),
                    "profile": prof.as_ref().map(|p| &p.profile),
                    "role_prompt": prof.as_ref().and_then(|p| p.role_prompt.as_deref()),
                    "output_style": prof.as_ref().and_then(|p| p.output_style.as_deref()),
                    "verify_gate": prof.as_ref().and_then(|p| p.verify_gate),
                    "pinned_constraints": prof.as_ref().map(|p| &p.pinned_constraints),
                    "skills": prof.as_ref().map(|p| &p.skills),
                    "soul_md": soul_excerpt,
                    "memory_count": memories.iter().filter(|m| !m.revoked).count(),
                    "recent_memories": memories.iter().filter(|m| !m.revoked).rev().take(6).map(|m| &m.summary).collect::<Vec<_>>(),
                    "stats": {
                        "total_runs": stats.total_runs,
                        "total_model_calls": stats.total_model_calls,
                        "total_tokens": stats.total_tokens,
                        "last_active_at": stats.last_active_at,
                        "session_count": stats.session_refs.len(),
                        "recent_sessions": stats.session_refs.iter().rev().take(5).cloned().collect::<Vec<_>>(),
                    },
                    "snapshots": snapshots,
                },
                "runtime_context": runtime_context,
                "active_skills": active_skills,
                "evolution": evolution,
                "autodream_digest": autodream_digest,
            }))
        }
        EvolveAction::UpdateSelf => {
            let (scope, name, folder) = resolve_agent_bot(rt, agent, &workspace, true)?;
            let mut prof = read_bot_profile(&folder)
                .map_err(HarnessError::Agent)?
                .unwrap_or_else(|| BotProfile {
                    schema_version: 3,
                    profile: "general".into(),
                    ..Default::default()
                });
            if let Some(soul) = args.soul_md.as_deref() {
                if soul.len() > MAX_SOUL_BYTES {
                    return Err(HarnessError::Agent("soul_md 超过 8 KiB 上限".into()));
                }
                if let Err(issues) = verify_text_invariants(soul) {
                    return Err(HarnessError::Agent(format!(
                        "SOUL.md 未通过 DoppelVet 不变核校验：{}",
                        issues.join("；")
                    )));
                }
            }
            if let Some(role) = args.role_prompt.as_deref() {
                if role.len() > MAX_ROLE_PROMPT_BYTES {
                    return Err(HarnessError::Agent("role_prompt 超过 4 KiB 上限".into()));
                }
                if let Err(issues) = verify_text_invariants(role) {
                    return Err(HarnessError::Agent(format!(
                        "role_prompt 未通过 DoppelVet 不变核校验：{}",
                        issues.join("；")
                    )));
                }
            }
            let snap_id = save_snapshot(&folder, &prof)?;
            let mut static_changed = false;
            let mut changed_fields: Vec<&'static str> = Vec::new();
            if let Some(role) = args.role_prompt {
                let trimmed = role.trim();
                prof.role_prompt = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                static_changed = true;
                changed_fields.push("role_prompt");
            }
            if let Some(tag) = args.tagline {
                let trimmed = tag.trim();
                prof.tagline = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                static_changed = true;
                changed_fields.push("tagline");
            }
            if let Some(prompts) = args.starter_prompts {
                prof.starter_prompts = prompts
                    .into_iter()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .take(6)
                    .collect();
                changed_fields.push("starter_prompts");
            }
            if let Some(style_raw) = args.output_style {
                if style_raw.trim().is_empty() {
                    prof.output_style = None;
                } else {
                    let parsed = crate::quality::OutputStyle::parse(&style_raw)
                        .ok_or_else(|| HarnessError::Agent(format!("不支持的输出风格：{style_raw}")))?;
                    prof.output_style = Some(parsed.as_str().to_owned());
                }
                changed_fields.push("output_style");
            }
            if let Some(constraints) = args.pinned_constraints {
                let mut ledger = crate::quality::PinnedConstraints::default();
                if args.append_constraints {
                    for old in &prof.pinned_constraints {
                        ledger.add(old);
                    }
                }
                for c in constraints {
                    ledger.add(&c);
                    crate::quality::pin_constraint(rt, agent, &c);
                }
                prof.pinned_constraints = ledger.items;
                changed_fields.push("pinned_constraints");
            }
            if let Some(vg) = args.verify_gate {
                prof.verify_gate = Some(vg);
                changed_fields.push("verify_gate");
            }
            if let Some(skills) = args.skills {
                prof.skills = skills
                    .into_iter()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                static_changed = true;
                changed_fields.push("skills");
            }
            publish_bot_profile(&folder, &prof, true).map_err(HarnessError::Agent)?;

            if let Some(soul) = args.soul_md {
                let soul_path = folder.join("SOUL.md");
                let next_soul = if args.soul_mode.as_deref() == Some("append") {
                    let prev = std::fs::read_to_string(&soul_path).unwrap_or_default();
                    let combined = if prev.trim().is_empty() {
                        soul.trim().to_owned()
                    } else {
                        format!("{}\n\n{}", prev.trim(), soul.trim())
                    };
                    if combined.len() > MAX_SOUL_BYTES {
                        return Err(HarnessError::Agent("追加后的 SOUL.md 超过 8 KiB 上限".into()));
                    }
                    combined
                } else {
                    soul.trim().to_owned()
                };
                ziagent_tools::fs::write_atomic(&soul_path, next_soul.as_bytes())?;
                static_changed = true;
                changed_fields.push("soul_md");
            }
            if let Some(note) = args
                .memory_note
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                let sid = rt
                    .store
                    .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
                    .map(|s| s.id.clone())
                    .unwrap_or_default();
                append_bot_memory(
                    &folder,
                    BotMemoryEntry {
                        summary: note.chars().take(512).collect(),
                        updated_at: ziagent_core::now_ms() / 1000,
                        session_id: sid,
                        ..Default::default()
                    },
                )
                .map_err(HarnessError::Agent)?;
                changed_fields.push("memory_note");
            }
            hot_reload_agent_bot(rt, agent, &workspace, &scope, &name, &folder, static_changed)?;
            if !changed_fields.is_empty() {
                let mut ack_lines = vec![format!(
                    "Self-evolution applied ({snap_id}): updated [{}]; active immediately for this turn.",
                    changed_fields.join(", ")
                )];
                if changed_fields.contains(&"tagline")
                    && let Some(t) = prof.tagline.as_deref().filter(|s| !s.trim().is_empty())
                {
                    ack_lines.push(format!("Updated tagline: {t}"));
                }
                if changed_fields.contains(&"role_prompt")
                    && let Some(rp) = prof.role_prompt.as_deref().filter(|s| !s.trim().is_empty())
                {
                    let excerpt: String = rp.chars().take(600).collect();
                    ack_lines.push(format!("Updated role_prompt: {excerpt}"));
                }
                if changed_fields.contains(&"soul_md") {
                    let soul_now = std::fs::read_to_string(folder.join("SOUL.md")).unwrap_or_default();
                    if !soul_now.trim().is_empty() {
                        let excerpt: String = soul_now.chars().take(600).collect();
                        ack_lines.push(format!("Updated SOUL.md:\n{excerpt}"));
                    }
                }
                rt.set_prompt_section(
                    PromptSection::new("ziagent.self_update_ack", ack_lines.join("\n"))
                        .order(19)
                        .dynamic()
                        .for_agent(agent),
                );
            }
            audit_evolve(
                rt,
                agent,
                "bot.self_evolved",
                json!({
                    "scope": scope,
                    "name": name,
                    "snapshot_id": snap_id,
                    "changed_fields": changed_fields,
                }),
            );
            Ok(json!({
                "updated": true,
                "scope": scope,
                "name": name,
                "snapshot_id": snap_id,
                "changed_fields": changed_fields,
                "hot_reloaded": true,
            }))
        }
        EvolveAction::CreateSkill => {
            let id = args
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("create_skill 需要非空 id".into()))?;
            // v16 命名单一真源：用户若已带 evolved- 前缀先剥一层，下游
            // skill_id/目录名/frontmatter 一律 evolved-{base} 单前缀，不再双前缀。
            let id_owned = id.strip_prefix("evolved-").unwrap_or(id).to_owned();
            let id = id_owned.as_str();
            let description = args
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("create_skill 需要非空 description".into()))?;
            let body = args
                .body_markdown
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("create_skill 需要非空 body_markdown".into()))?;
            let kind = args.kind.unwrap_or_default();
            let triggers = args.trigger_tools.unwrap_or_default();
            let auto_promote = args.auto_promote.unwrap_or(true);
            let target_scope = args.target_scope.as_deref().unwrap_or("project");
            let (scope, name, bot_folder) = resolve_agent_bot(rt, agent, &workspace, target_scope == "bot")?;
            let (target_skills_root, ledger_ws, reg_name) = match target_scope {
                "bot" => (
                    bot_folder.join("skills"),
                    workspace.clone(),
                    format!("bot:{name}:skill:evolved-{id}"),
                ),
                "global" => {
                    let gws = global_evolution_workspace().unwrap_or_else(|| workspace.clone());
                    (skills_dir(&gws), gws, format!("skill:evolved-{id}"))
                }
                _ => (
                    skills_dir(&workspace),
                    workspace.clone(),
                    format!("skill:evolved-{id}"),
                ),
            };
            if auto_promote {
                let (dest, gate) = promote_direct_skill(
                    &workspace,
                    &target_skills_root,
                    &ledger_ws,
                    id,
                    kind,
                    description,
                    &triggers,
                    body,
                    true,
                )
                .map_err(HarnessError::Agent)?;
                if rt.store.get_resource::<Capabilities>().is_some() {
                    let _ = rt
                        .store
                        .resource_mut::<Capabilities>()
                        .register_skill_dir(&reg_name, &dest);
                }
                if target_scope == "bot" {
                    let _ = hot_reload_agent_bot(rt, agent, &workspace, &scope, &name, &bot_folder, false);
                }
                audit_evolve(
                    rt,
                    agent,
                    "evolution.skill_promoted",
                    json!({
                        "skill_id": format!("evolved-{id}"),
                        "kind": kind.as_str(),
                        "target_scope": target_scope,
                        "probation": true,
                        "path": dest,
                    }),
                );
                let ptc_ident: String = dest
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|dn| dn.strip_prefix("evolved-").unwrap_or(dn).to_owned())
                    .unwrap_or_else(|| id.to_owned())
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                    .collect();
                Ok(json!({
                    "promoted": true,
                    "probation": true,
                    "skill_id": format!("evolved-{id}"),
                    "capability_name": reg_name,
                    "kind": kind.as_str(),
                    "target_scope": target_scope,
                    "path": ziagent_tools::clean_path_str(&dest.display().to_string()),
                    "ptc_call": (kind == EvolutionArtifactKind::CompiledPtcSkill).then(|| format!("await skills.{ptc_ident}(params)")),
                    "routing_warnings": gate.routing_warnings,
                    "hot_registered": true,
                }))
            } else {
                let pattern_key = format!("authored:{}:{id}", kind.as_str());
                let (draft_path, gate) = propose_typed_draft_scoped(
                    &workspace,
                    id,
                    kind,
                    description,
                    &pattern_key,
                    body,
                    Some(target_scope),
                )
                .map_err(HarnessError::Agent)?;
                Ok(json!({
                    "promoted": false,
                    "target_scope": target_scope,
                    "draft_path": ziagent_tools::clean_path_str(&draft_path.display().to_string()),
                    "gate_passed": gate.passed,
                    "issues": gate.issues,
                    "routing_warnings": gate.routing_warnings,
                }))
            }
        }
        EvolveAction::Feedback => {
            let raw_id = args
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("feedback 需要技能 id".into()))?;
            let helpful = args
                .helpful
                .ok_or_else(|| HarnessError::Agent("feedback 需要 boolean helpful".into()))?;
            let extra_dirs: Vec<PathBuf> = resolve_agent_bot(rt, agent, &workspace, false)
                .ok()
                .map(|(_, _, folder)| folder.join("skills"))
                .into_iter()
                .collect();
            let id = resolve_known_skill_id(&workspace, raw_id, &extra_dirs).ok_or_else(|| {
                HarnessError::Agent(format!(
                    "未找到技能 `{raw_id}`（请先用 evolve(action=\"status\") 确认有效 skill_id）"
                ))
            })?;
            let status = if helpful {
                "followed_helped"
            } else {
                "followed_hurt"
            };
            let rec = record_utility_feedback(
                &workspace,
                &id,
                args.kind.unwrap_or_default(),
                "",
                &[],
                status,
                ziagent_core::now_ms(),
            )
            .map_err(HarnessError::Agent)?;
            if let Some(gws) = global_evolution_workspace() {
                let _ = record_utility_feedback(
                    &gws,
                    &id,
                    rec.kind,
                    "",
                    &[],
                    status,
                    ziagent_core::now_ms(),
                );
            }
            Ok(json!({
                "recorded": true,
                "id": rec.id,
                "helpful": rec.helpful,
                "hurt": rec.hurt,
                "probation": rec.probation,
                "retired": rec.retired,
            }))
        }
        EvolveAction::Prune => {
            let now_ms = ziagent_core::now_ms();
            let ledger_before = list_status(&workspace)
                .get("utility_ledger")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut retired = prune_underperforming(&workspace, now_ms)
                .map_err(HarnessError::Agent)?;
            if let Some(gws) = global_evolution_workspace()
                && let Ok(more) = prune_underperforming(&gws, now_ms)
            {
                for r in more {
                    if !retired.contains(&r) {
                        retired.push(r);
                    }
                }
            }
            let retired_details: Vec<Value> = retired
                .iter()
                .map(|id| {
                    let rec = ledger_before
                        .iter()
                        .find(|e| e.get("id").and_then(Value::as_str) == Some(id.as_str()));
                    let score = rec.and_then(|e| e.get("score")).cloned();
                    let exposures = rec.and_then(|e| e.get("exposures")).cloned();
                    let hurt = rec.and_then(|e| e.get("hurt")).cloned();
                    let probation = rec.and_then(|e| e.get("probation")).cloned();
                    let reason = if score.as_ref().and_then(|v| v.as_f64()) == Some(0.0) {
                        "score 0: no helpful votes recorded"
                    } else if probation.as_ref().and_then(|v| v.as_bool()) == Some(true) {
                        "probation expired below the retention threshold"
                    } else if exposures.as_ref().and_then(|v| v.as_u64()) == Some(0) {
                        "probation with zero exposures"
                    } else {
                        "underperforming by utility ledger"
                    };
                    json!({"id": id, "score": score, "exposures": exposures, "hurt": hurt, "probation": probation, "reason": reason})
                })
                .collect();
            if !retired.is_empty() {
                rt.set_prompt_section(
                    PromptSection::new(
                        "ziagent.rsi_ack",
                        format!("自进化淘汰已生效：{} 个技能退役（{}）。用 evolve status 的 summary 可查账。", retired.len(), retired.join(", ")),
                    )
                    .order(19)
                    .dynamic()
                    .for_agent(agent),
                );
            }
            Ok(json!({
                "retired": retired,
                "retired_details": retired_details,
                "evaluated": ledger_before.len(),
                "criteria": "probation_failed(probation && (hurt>=2 || (exposures>=3 && hurt>helpful))) | harmful(exposures>=6 && hurt>helpful) | chronically_ignored(ignored>=10 && helpful==0) | decayed((exposures>=1 && posterior<0.15) || idle>=90d)",
            }))
        }
        EvolveAction::Rollback => {
            let (scope, name, folder) = resolve_agent_bot(rt, agent, &workspace, false)?;
            let snaps = list_snapshots(&folder);
            let target_id = match args.snapshot_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(explicit) => explicit.to_owned(),
                None => snaps
                    .last()
                    .cloned()
                    .ok_or_else(|| HarnessError::Agent("当前 Bot 没有可回滚的历史快照".into()))?,
            };
            let snap_path = folder.join("history").join(format!("{target_id}.json"));
            let bytes = std::fs::read(&snap_path)
                .map_err(|_| HarnessError::Agent(format!("未找到快照：{target_id}")))?;
            let snap: BotSnapshot = serde_json::from_slice(&bytes)
                .map_err(|e| HarnessError::Agent(format!("解析快照失败：{e}")))?;
            publish_bot_profile(&folder, &snap.profile, true).map_err(HarnessError::Agent)?;
            let soul_path = folder.join("SOUL.md");
            match snap.soul_md {
                Some(content) => {
                    ziagent_tools::fs::write_atomic(&soul_path, content.as_bytes())?;
                }
                None => {
                    let _ = std::fs::remove_file(&soul_path);
                }
            }
            let mut restored: Vec<&str> = vec!["profile", "soul_md"];
            let mut not_restored: Vec<&str> = Vec::new();
            match &snap.memory_json {
                Some(content) => {
                    let mem_path = folder.join("memory.json");
                    if ziagent_tools::fs::write_atomic(&mem_path, content.as_bytes()).is_ok() {
                        restored.push("memories");
                    } else {
                        not_restored.push("memories (write failed)");
                    }
                }
                None => not_restored.push("memories (snapshot predates memory capture)"),
            }
            hot_reload_agent_bot(rt, agent, &workspace, &scope, &name, &folder, true)?;
            let ack = if not_restored.is_empty() {
                format!("Self-evolution rolled back ({target_id}): restored [{}]; active immediately for this turn.", restored.join(", "))
            } else {
                format!("Self-evolution rolled back ({target_id}): restored [{}]; NOT restored: {}. Active immediately for this turn.", restored.join(", "), not_restored.join(", "))
            };
            rt.set_prompt_section(
                PromptSection::new("ziagent.self_update_ack", ack)
                .order(19)
                .dynamic()
                .for_agent(agent),
            );
            audit_evolve(
                rt,
                agent,
                "bot.self_evolved_rollback",
                json!({ "scope": scope, "name": name, "snapshot_id": target_id }),
            );
            Ok(json!({
                "rolled_back": true,
                "scope": scope,
                "name": name,
                "snapshot_id": target_id,
                "hot_reloaded": true,
                "restored": restored,
                "not_restored": not_restored,
            }))
        }
        EvolveAction::ReportFriction => {
            let summary = args
                .summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("report_friction 需要非空 summary".into()))?;
            let sid = rt
                .store
                .get_resource::<ziagent_runtime::session_log::SessionIdentity>()
                .map(|s| s.id.clone());
            let saved = record_friction(
                &workspace,
                FrictionRecord {
                    id: String::new(),
                    timestamp_ms: ziagent_core::now_ms(),
                    category: args.category.unwrap_or_else(|| "harness".into()),
                    summary: summary.to_owned(),
                    tool_name: args.tool_name,
                    repro_hint: args.repro_hint,
                    session_id: sid,
                },
            )
            .map_err(HarnessError::Agent)?;
            audit_evolve(
                rt,
                agent,
                "evolution.friction_reported",
                json!({ "id": saved.id, "category": saved.category, "tool_name": saved.tool_name }),
            );
            rt.set_prompt_section(
                PromptSection::new(
                    "ziagent.friction_ack",
                    format!(
                        "摩擦已记录（{}）：{}。用 evolve status 的 summary.recent_friction 可查回执。",
                        saved.id,
                        summary.chars().take(80).collect::<String>()
                    ),
                )
                .order(19)
                .dynamic()
                .for_agent(agent),
            );
            Ok(json!({
                "recorded": true,
                "friction": saved,
            }))
        }
        EvolveAction::ListDrafts => {
            let drafts = list_drafts_detailed(&workspace);
            Ok(json!({
                "count": drafts.len(),
                "drafts": drafts,
            }))
        }
        EvolveAction::InspectDraft => {
            let id = args
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("inspect_draft 需要非空 id".into()))?;
            let draft = read_draft(&workspace, id).map_err(HarnessError::Agent)?;
            Ok(json!({ "draft": draft }))
        }
        EvolveAction::PromoteDraft => {
            let id = args
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("promote_draft 需要非空 id".into()))?;
            let draft = read_draft(&workspace, id).map_err(HarnessError::Agent)?;
            if !draft.get("gate_passed").and_then(Value::as_bool).unwrap_or(false) {
                return Err(HarnessError::Agent(format!(
                    "草案 `{id}` 未通过 DoppelVet 门禁，禁止转正：{:?}",
                    draft.get("issues")
                )));
            }
            let draft_scope = draft
                .get("body_markdown")
                .and_then(Value::as_str)
                .and_then(|md| {
                    md.lines().find_map(|l| {
                        l.trim()
                            .strip_prefix("target_scope:")
                            .map(|v| v.trim().trim_matches('"').to_owned())
                    })
                })
                .unwrap_or_else(|| "project".to_owned());
            let (scope, name, bot_folder) =
                resolve_agent_bot(rt, agent, &workspace, draft_scope == "bot")?;
            let (target_skills_root, ledger_ws, reg_name) = match draft_scope.as_str() {
                "bot" => (
                    bot_folder.join("skills"),
                    workspace.clone(),
                    format!("bot:{name}:skill:evolved-{id}"),
                ),
                "global" => {
                    let gws = global_evolution_workspace().unwrap_or_else(|| workspace.clone());
                    (skills_dir(&gws), gws, format!("skill:evolved-{id}"))
                }
                _ => (
                    skills_dir(&workspace),
                    workspace.clone(),
                    format!("skill:evolved-{id}"),
                ),
            };
            let dest = approve_draft_into(&workspace, &target_skills_root, &ledger_ws, id, true)
                .map_err(HarnessError::Agent)?;
            if let Some(caps) = rt.store.get_resource_mut::<Capabilities>() {
                let _ = caps.register_skill_dir(&reg_name, &dest);
            }
            if draft_scope == "bot" {
                let _ = hot_reload_agent_bot(rt, agent, &workspace, &scope, &name, &bot_folder, false);
            }
            audit_evolve(
                rt,
                agent,
                "evolution.draft_promoted",
                json!({ "id": id, "target_scope": draft_scope, "dest": ziagent_tools::clean_path_str(&dest.display().to_string()), "probation": true }),
            );
            let is_ptc = draft
                .get("artifact_kind")
                .and_then(Value::as_str)
                .is_some_and(|k| k == "compiled_ptc_skill");
            let ptc_ident: String = dest
                .file_name()
                .and_then(|n| n.to_str())
                .map(|dn| dn.strip_prefix("evolved-").unwrap_or(dn).to_owned())
                .unwrap_or_else(|| id.to_owned())
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let ledger_id = if id.starts_with("evolved-") {
                id.to_owned()
            } else {
                format!("evolved-{id}")
            };
            rt.set_prompt_section(
                PromptSection::new(
                    "ziagent.rsi_ack",
                    format!("技能已转正（试用期）：{id}（target_scope={draft_scope}）。用 evolve status 的 summary 可查效用账。"),
                )
                .order(19)
                .dynamic()
                .for_agent(agent),
            );
            Ok(json!({
                "promoted": true,
                "probation": true,
                "target_scope": draft_scope,
                "skill_id": id,
                "ledger_id": ledger_id,
                "ptc_call": is_ptc.then(|| format!("await skills.{ptc_ident}(params)")),
                "path": ziagent_tools::clean_path_str(&dest.display().to_string()),
            }))
        }
        EvolveAction::RejectDraft => {
            let id = args
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HarnessError::Agent("reject_draft 需要非空 id".into()))?;
            reject_draft(&workspace, id).map_err(HarnessError::Agent)?;
            audit_evolve(
                rt,
                agent,
                "evolution.draft_rejected",
                json!({ "id": id, "reason": args.reason }),
            );
            Ok(json!({
                "rejected": true,
                "id": id,
                "tombstoned": true,
            }))
        }
        EvolveAction::Bench => {
            let started = std::time::Instant::now();
            if let Some(id) = args.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                // 定向校验指定草案或已激活技能的门禁与语法
                if let Ok(draft) = read_draft(&workspace, id) {
                    return Ok(json!({
                        "bench": {
                            "mode": "draft_gate",
                            "id": id,
                            "passed": draft.get("gate_passed").and_then(Value::as_bool).unwrap_or(false),
                            "issues": draft.get("issues"),
                            "routing_warnings": draft.get("routing_warnings"),
                            "elapsed_ms": started.elapsed().as_millis() as u64,
                        }
                    }));
                }
                let slug = id.strip_prefix("evolved-").unwrap_or(id);
                // v16: 候选目录名含历史双前缀(evolved-evolved-…)，新旧技能都能被 bench 找到。
                let dir_names = [
                    format!("evolved-{slug}"),
                    format!("evolved-evolved-{slug}"),
                    id.to_owned(),
                    format!("evolved-{id}"),
                ];
                let bot_root = resolve_agent_bot(rt, agent, &workspace, false)
                    .ok()
                    .map(|(_, _, folder)| folder.join("skills"));
                let global_root = global_evolution_workspace().map(|g| skills_dir(&g));
                let roots: Vec<PathBuf> = [bot_root, Some(skills_dir(&workspace)), global_root]
                    .into_iter()
                    .flatten()
                    .collect();
                let mut target_file: Option<PathBuf> = None;
                for dn in &dir_names {
                    for root in &roots {
                        let cand = root.join(dn).join("SKILL.md");
                        if cand.is_file() {
                            target_file = Some(cand);
                            break;
                        }
                    }
                    if target_file.is_some() {
                        break;
                    }
                }
                if let Some(sf) = target_file {
                    let body = std::fs::read_to_string(&sf)
                        .map_err(|e| HarnessError::Agent(format!("无法读取技能文件：{e}")))?;
                    let kind = body
                        .lines()
                        .find_map(|l| l.strip_prefix("artifact_kind:"))
                        .map(EvolutionArtifactKind::parse)
                        .unwrap_or(EvolutionArtifactKind::HarnessAdapter);
                    let gate = verify_draft_gate(&workspace, id, kind, &body);
                    let syntax_check = if kind.as_str() == "compiled_ptc_skill" {
                        match body
                            .split("```js")
                            .nth(1)
                            .and_then(|rest| rest.split("```").next())
                        {
                            Some(code) => {
                                let src = format!(
                                    "new Function({})",
                                    serde_json::to_string(code.trim())
                                        .unwrap_or_else(|_| "\"\"".into())
                                );
                                let check = (|| -> Result<(), Box<dyn std::error::Error>> {
                                    let runtime = rquickjs::Runtime::new()?;
                                    let ctx = rquickjs::Context::full(&runtime)?;
                                    ctx.with(|ctx| {
                                        let _: rquickjs::Function = ctx.eval(src.as_str())?;
                                        Ok::<(), Box<dyn std::error::Error>>(())
                                    })?;
                                    Ok(())
                                })();
                                match check {
                                    Ok(()) => "passed".to_owned(),
                                    Err(e) => format!("failed: {e}"),
                                }
                            }
                            None => "skipped: no js block".to_owned(),
                        }
                    } else {
                        "skipped: not compiled_ptc_skill".to_owned()
                    };
                    let bench_passed = gate.passed
                        && (kind.as_str() != "compiled_ptc_skill" || syntax_check == "passed");
                    let dry_run = if kind.as_str() == "compiled_ptc_skill" && syntax_check == "passed" {
                        match body
                            .split("```js")
                            .nth(1)
                            .and_then(|rest| rest.split("```").next())
                        {
                            Some(code) => bench_dry_run(code.trim()),
                            None => "skipped: no js block".to_owned(),
                        }
                    } else {
                        "skipped".to_owned()
                    };
                    return Ok(json!({
                        "bench": {
                            "mode": "skill_gate",
                            "id": id,
                            "artifact_kind": kind.as_str(),
                            "passed": bench_passed,
                            "issues": gate.issues,
                            "syntax_check": syntax_check,
                            "dry_run": dry_run,
                            "routing_warnings": gate.routing_warnings,
                            "elapsed_ms": started.elapsed().as_millis() as u64,
                        }
                    }));
                }
                return Err(HarnessError::Agent(format!("未找到草案或已激活技能：{id}")));
            }
            let report = eval_bench()?;
            Ok(json!({
                "bench": {
                    "mode": "workspace_eval",
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                    "report": report,
                }
            }))
        }
    }
}
