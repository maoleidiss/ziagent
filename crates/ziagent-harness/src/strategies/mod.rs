//! 可组合策略只补充原请求尾部、Gate 与安全轮次的 Incoming，不另建 Agent 循环。
use crate::extensions::{ExtensionProjection, TerminalService, register_extension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use ziagent_core::{
    completion::{CompletionRequest, Effort, Message, Reasoning},
    conversation::{Author, TurnEnd},
    effect::{Answered, EffectId},
    tool::{
        ContentHash, FilesChanged, FilesRead, Scope, ToolExecutionError, ToolOutput, ToolResult,
        Touches, content_hash,
    },
};
use ziagent_runtime::{
    prelude::*,
    session_log::SessionStore,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExplorePhase {
    #[default]
    BroadScan,
    ConceptReframe,
    EvidenceGather,
    HypothesisCheck,
    Synthesize,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum EvidenceLabel {
    #[default]
    #[serde(rename = "conjecture", alias = "猜想")]
    Conjecture,
    #[serde(rename = "formal_proof", alias = "形式化证明器已通过")]
    FormalProof,
    #[serde(rename = "simulation", alias = "数值或模拟支持")]
    Simulation,
    #[serde(rename = "experiment", alias = "真实实验支持")]
    Experiment,
    #[serde(rename = "replicated", alias = "独立复现")]
    Replicated,
    #[serde(rename = "review_pending", alias = "待外部审查")]
    ReviewPending,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidencePolarity {
    /// 支持目标假设/主张。
    #[default]
    Support,
    /// 反驳目标假设/主张（反例）。
    Refute,
    /// 仅为背景证据，不支持也不反驳。
    Context,
}

impl EvidencePolarity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Support => "supports",
            Self::Refute => "refutes",
            Self::Context => "context",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ResearchEvidence {
    pub claim: String,
    pub label: EvidenceLabel,
    pub references: Vec<String>,
    /// 该证据对目标假设的极性（旧存档缺省为 supports）。
    #[serde(default)]
    pub polarity: EvidencePolarity,
    /// 证据作用的目标假设 id（冲突由同目标正反证据自动判定）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Hypothesis {
    pub id: String,
    pub premise: String,
    pub prediction: String,
    pub falsification_criteria: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FoldedBranch {
    pub branch_id: String,
    pub takeaway: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub artifact: Option<ziagent_core::execution::ArtifactRef>,
    pub folded_at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum HypothesisItem {
    Structured(Hypothesis),
    Text(String),
}
impl From<&str> for HypothesisItem {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}
impl From<String> for HypothesisItem {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ResearchProblem {
    pub original: String,
    pub hypotheses: Vec<HypothesisItem>,
    pub counterexamples: Vec<String>,
    pub evidence: Vec<ResearchEvidence>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folded_branches: BTreeMap<String, FoldedBranch>,
    pub version: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoalCriterion {
    Exit {
        command: String,
        code: i64,
    },
    File {
        path: String,
        hash: String,
    },
    Artifact {
        reference: ziagent_core::execution::ArtifactRef,
    },
    Semantic {
        condition: String,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    #[default]
    Active,
    Evaluating,
    Waiting,
    Satisfied,
    Blocked,
    Cancelled,
    Exhausted,
    Replaced,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evidence {
    pub reference: String,
    pub operation: Option<u64>,
    pub value: Value,
    pub files: BTreeMap<String, ContentHash>,
    #[serde(skip)]
    pub file_meta: BTreeMap<String, (u64, u64)>,
    pub stale: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub condition: String,
    pub criteria: Vec<GoalCriterion>,
    pub status: GoalStatus,
    pub evidence: Vec<Evidence>,
    pub reason: Option<String>,
    pub last_turn: Option<u64>,
    pub continuations: u32,
    pub max_continuations: u32,
    #[serde(default)]
    pub eval_retries: u8,
    #[serde(default)]
    pub consecutive_turn_failures: u8,
    #[serde(default)]
    pub next_retry_ms: u64,
    #[serde(default)]
    pub last_failure_reason: Option<String>,
    #[serde(default)]
    pub same_failure_streak: u8,
    pub run: Option<ziagent_core::execution::RunSnapshot>,
}
fn deserialize_legacy_plan<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    Ok(matches!(val, Some(Value::Bool(true) | Value::String(_))))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategyState {
    #[serde(default, deserialize_with = "deserialize_legacy_plan")]
    pub plan: bool,
    #[serde(default)]
    pub plan_one_shot: bool,
    #[serde(default)]
    pub plan_anchor_turn: Option<u64>,
    pub explore: Option<ExplorePhase>,
    pub problem: ResearchProblem,
    pub reframe_required: bool,
    pub swarm: bool,
    /// 代理（swarm）开关是否为 Plan 自动开启且未被用户手动接管：Plan 退出时据此跟随关闭。
    /// `Some(true)`=计划所有；`Some(false)`=非计划所有（关着，或用户已显式开关接管）；
    /// `None`=旧存档未知（字段新增前的存档，按计划带来的处理，见 claim/release 助手）。
    #[serde(default)]
    pub plan_owned_swarm: Option<bool>,
    pub max_agents: usize,
    pub goal: Option<Goal>,
    pub previous_goals: Vec<Goal>,
    failures: BTreeMap<String, u8>,
    queries: BTreeMap<String, u8>,
    pub(crate) observations: VecDeque<(String, String)>,
    #[serde(skip)]
    tool_fail_streak: BTreeMap<String, u8>,
    #[serde(skip)]
    pub(crate) struggle_hint: Option<String>,
    #[serde(skip)]
    pub(crate) verify_gate_enabled: bool,
    #[serde(skip)]
    pub(crate) has_verifier_rules: bool,
    #[serde(skip)]
    pub(crate) mutated_source_in_turn: bool,
    #[serde(skip)]
    pub(crate) dirty_files: BTreeMap<std::path::PathBuf, String>,
    #[serde(skip)]
    pub(crate) pre_stop_verify_turns_used: u8,
    #[serde(skip)]
    pub(crate) last_verified_turn: Option<u64>,
    revision: u64,
}

struct EvidenceValidated;

struct GoalEvaluation {
    effect_id: EffectId,
    agent: Entity,
    goal: String,
    turn: u64,
    references: Vec<String>,
}

#[derive(Default)]
struct PendingEvaluations(BTreeMap<Entity, GoalEvaluation>);

#[derive(Default)]
struct AttemptGuard(BTreeMap<Entity, (Option<String>, BTreeMap<String, u8>)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ResearchAction {
    #[serde(alias = "upsert_hypothesis")]
    NoteHypothesis,
    LogEvidence,
    Query,
    #[serde(alias = "fold_branch")]
    ArchiveBranch,
}

#[derive(Clone, Deserialize, schemars::JsonSchema)]
struct ResearchUpdateArgs {
    #[serde(default)]
    action: Option<ResearchAction>,
    #[serde(default)]
    original: Option<String>,
    #[serde(default)]
    hypothesis_id: Option<String>,
    #[serde(default)]
    premise: Option<String>,
    #[serde(default)]
    prediction: Option<String>,
    /// Discriminating test that would falsify the hypothesis.
    #[serde(default, alias = "falsification_criteria")]
    test: Option<String>,
    /// Hypothesis status: active, supported, or refuted.
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    claim: Option<String>,
    #[serde(default)]
    label: Option<EvidenceLabel>,
    #[serde(default)]
    references: Option<Vec<String>>,
    /// supports | refutes | context (default: refutes when counterexample is set, else supports).
    #[serde(default)]
    polarity: Option<EvidencePolarity>,
    /// Hypothesis id this evidence supports or refutes (enables automatic conflict detection).
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    counterexample: Option<String>,
    /// Query view: conflicts, frontier, folded, or summary.
    #[serde(default)]
    query_view: Option<String>,
    #[serde(default)]
    takeaway: Option<String>,
}

fn strategy_tool_options() -> ToolOptions {
    ToolOptions {
        dynamic: true,
        deferred: Some(DeferredTool {
            capability: "ziagent.strategies".into(),
            version: "1".into(),
            load_hint: Some("Strategy mode tool (auto-unlocked by /plan or /explore; invoke via tool_search(action=\"call\", name=...) or ptc)".into()),
        }),
        footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
        metadata: Some(ToolMetadata {
            source: "ziagent.strategies".into(),
            side_effect_scope: "runtime_control".into(),
            concurrency_safe: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn strategy_reply(res: Result<Value, String>) -> StatefulReply {
    match res {
        Ok(v) => StatefulReply::Immediate(ToolResult::success(ToolOutput::json(v))),
        Err(e) => StatefulReply::Immediate(ToolResult::failed(ToolExecutionError::other(e))),
    }
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<PendingEvaluations>();
    rt.store.init_resource::<AttemptGuard>();
    rt.store.register_saved_component::<StrategyState>(
        "ziagent_harness::strategies::StrategyState",
        ForkRule::Copy,
    );
    rt.store.register_saved_component::<crate::plan::PlanSession>(
        "ziagent_harness::plan::PlanSession",
        ForkRule::Copy,
    );
    rt.tools.register_stateful(
        "research_update",
        "Internal exploration ledger (auto-unlocked in Plan/Goal modes, also loadable via tool_search): note_hypothesis (competing explanation + discriminating test), log_evidence (claim + verified refs + polarity supports/refutes/context + optional target hypothesis), query (frontier/conflicts/folded/summary), archive_branch (retire a branch as a stepping-stone takeaway archived to the artifact store).",
        strategy_tool_options(),
        |rt, call, args: ResearchUpdateArgs| {
            Ok(strategy_reply(handle_research_update(rt, call.agent, args)))
        },
    );
    rt.tools.register_stateful(
        "plan_commit",
        "Commit a structured PlanArtifact (goal + success criteria/scope/evidence (path + line range or symbol + non-empty claim)/boundaries/assumptions/decisions - at most 5 user decisions, options A/B/C only/steps with rationale, expected changes, acceptance criteria and verification/risks with mitigations) or read status: action=\"commit\" validates, hashes evidence files, persists a new revision and derives the execution To Do list; action=\"status\" reports phase/revision. Only offered in Plan mode (auto-unlocked by /plan). Planning state only - while in Plan mode do not execute steps; present the plan and wait for user approval (hard gate).",
        strategy_tool_options(),
        |rt, call, args: crate::plan::PlanArgs| {
            Ok(strategy_reply(crate::plan::handle_plan_commit(rt, call.agent, args)))
        },
    );
    if let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>() {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "research_update".into(),
                kind: "native".into(),
                description: "Internal exploration ledger: note_hypothesis, log_evidence, query, archive_branch (auto-unlocked in Plan/Goal modes)."
                    .into(),
                source: "ziagent.strategies".into(),
            },
            "research_update".into(),
        );
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "plan_commit".into(),
                kind: "native".into(),
                description: "Plan mode structured artifact: commit (validate/hash/revision + derive execution To Do) or status (only offered in Plan mode)."
                    .into(),
                source: "ziagent.strategies".into(),
            },
            "plan_commit".into(),
        );
    }
    rt.hooks.on_pre_tick(|rt| {
        refresh(rt);
        evaluate_finished(rt);
        advance(rt);
    });
    rt.hooks.on_prepare_request(inject_struggle_hint);
    rt.hooks.on_gate_effect(gate);
    rt.hooks.on_review_outcome(observe);
    register_extension(
        rt,
        "ziagent.strategies",
        ExtensionProjection {
            background_work: |rt| evaluation_busy(rt, None),
        },
    );
}

fn ensure(rt: &mut Runtime, agent: Entity) {
    if !rt.store.has::<StrategyState>(agent) {
        rt.store.insert(
            agent,
            StrategyState {
                max_agents: 16,
                ..Default::default()
            },
        );
    }
}

pub(super) fn is_human_prompt_text(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with("<agent_msg ")
        && !trimmed.starts_with("<peer_msg ")
        && !trimmed.starts_with("<bash_job_done>")
        && !trimmed.starts_with("<delegation_report>")
        && !trimmed.starts_with("子任务 Handoff：")
}

pub(super) fn latest_user_prompt(rt: &Runtime, agent: Entity) -> Option<String> {
    let conv = rt.store.get::<Conversation>(agent)?;
    for entry in conv.entries().rev() {
        if !entry.is_users_own() {
            continue;
        }
        if let Message::User { content } = entry.message {
            let text = content
                .iter()
                .filter_map(|part| match part {
                    ziagent_core::message::UserContent::Text(t)
                        if !ziagent_core::conversation::is_attachment_text(&t.text) =>
                    {
                        Some(t.text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let trimmed = text.trim();
            if is_human_prompt_text(trimmed) {
                return Some(trimmed.chars().take(600).collect());
            }
        }
    }
    None
}

pub(crate) fn anchor_explore_problem(rt: &mut Runtime, agent: Entity, prompt: &str) {
    let trimmed = prompt.trim();
    if !is_human_prompt_text(trimmed) {
        return;
    }
    let Some(explore_on) = rt.store.get::<StrategyState>(agent).map(|s| s.explore.is_some()) else {
        return;
    };
    if !explore_on {
        return;
    }
    let needs_anchor = rt.store.get::<StrategyState>(agent).is_some_and(|s| {
        let cur = s.problem.original.trim();
        cur.is_empty() || cur == "exploration task"
    });
    if needs_anchor && let Some(s) = rt.store.get_mut::<StrategyState>(agent) {
        s.problem.original = trimmed.chars().take(600).collect();
        s.revision += 1;
    }
}

/// 进入 Plan（含一次性）时认领代理开关：原本关着则打开并记为计划所有；
/// 已开着且归属未知（旧存档）则认领为计划所有，使滞留的旧自动开关也能随本次 Plan 退出关闭；
/// 已开着且归属明确为用户显式开启（`Some(false)`）则不认领，退出 Plan 后继续保留。
pub(crate) fn claim_swarm_for_plan(s: &mut StrategyState) {
    if !s.swarm {
        s.swarm = true;
        s.plan_owned_swarm = Some(true);
    } else if s.plan_owned_swarm.is_none() {
        s.plan_owned_swarm = Some(true);
    }
}

/// 退出 Plan（粘性关闭 / 一次性轮末清算 / 目标取消清算）时释放计划所有的代理开关：
/// 只有归属明确为用户显式接管（`Some(false)`）时才保留代理状态，其余（计划自动开启、
/// 旧存档未知）都跟随关闭，避免代理在 Plan 结束后滞留常开。返回是否确实关掉了代理。
pub(crate) fn release_swarm_with_plan(s: &mut StrategyState) -> bool {
    let user_owned = s.plan_owned_swarm == Some(false);
    let released = !user_owned && s.swarm;
    if !user_owned {
        s.swarm = false;
    }
    s.plan_owned_swarm = Some(false);
    released
}

pub fn set_mode(rt: &mut Runtime, agent: Entity, mode: &str, enabled: bool) -> Result<(), String> {
    ensure(rt, agent);
    let seed_prompt = (enabled && mode == "explore")
        .then(|| latest_user_prompt(rt, agent))
        .flatten();
    let prev_enabled = rt.store.get::<StrategyState>(agent).map(|s| match mode {
        "plan" => s.plan,
        "explore" => s.explore.is_some(),
        "swarm" => s.swarm,
        _ => false,
    });
    let prev_any = rt.store.get::<StrategyState>(agent)
        .is_some_and(|s| s.plan || s.explore.is_some() || s.swarm);
    let plan_anchor = rt
        .store
        .get::<Conversation>(agent)
        .and_then(|c| c.turns().next_back().map(|(_, t)| t.index));
    let mut plan_toggle: Option<bool> = None;
    {
        let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
        match mode {
            "plan" => {
                s.plan = enabled;
                s.plan_one_shot = false;
                s.plan_anchor_turn = None;
                // Plan 默认开启代理协作：规划期并行取证。该开关记为计划所有，
                // 退出 Plan 时跟随关闭；用户进入 Plan 前已显式开启的代理不被认领、继续保留。
                if enabled {
                    claim_swarm_for_plan(s);
                } else {
                    release_swarm_with_plan(s);
                }
                plan_toggle = Some(enabled);
            }
            "explore" => {
                // 探索已内化（无独立开关）：仅保留账本播种兼容，状态由账本内容本身表达。
                if enabled
                    && let Some(prompt) = seed_prompt
                {
                    let cur = s.problem.original.trim();
                    if cur.is_empty() || cur == "exploration task" {
                        s.problem.original = prompt;
                    }
                }
            }
            // 用户显式开关代理即接管归属：此后 Plan 退出不再跟随关闭它。
            "swarm" => {
                s.swarm = enabled;
                s.plan_owned_swarm = Some(false);
            }
            "normal" => {
                s.plan = false;
                s.plan_one_shot = false;
                s.plan_anchor_turn = None;
                s.explore = None;
                s.swarm = false;
                s.plan_owned_swarm = Some(false);
                plan_toggle = Some(false);
            }
            _ => return Err("mode must be normal, plan, explore, or swarm".into()),
        }
        s.revision += 1;
    }
    if let Some(enabled) = plan_toggle {
        if enabled {
            crate::plan::enter_plan(rt, agent, plan_anchor);
        } else {
            crate::plan::exit_plan(rt, agent);
        }
    }
    // 仅更新内部 LoadedTools 解锁标记（`tools.offered()` 严格冻结 HTTP `tools` 为非动态常驻列表，
    // 绝不因 /explore 改写 HTTP tools 前缀）；支持 `tool_search(action="call")` 与 `ptc` 零开销调用。
    if mode == "normal" {
        if let Some(loaded) = rt.store.get_mut::<LoadedTools>(agent) {
            loaded.0.remove("research_update");
        }
    }
    if enabled && mode == "plan" {
        if !rt.store.has::<LoadedTools>(agent) {
            rt.store.insert(agent, LoadedTools::default());
        }
        if let Some(loaded) = rt.store.get_mut::<LoadedTools>(agent) {
            loaded.0.insert("plan_commit".into());
            loaded.0.insert("research_update".into());
        }
    } else if (!enabled && mode == "plan") || mode == "normal" {
        if let Some(loaded) = rt.store.get_mut::<LoadedTools>(agent) {
            loaded.0.remove("plan_commit");
            loaded.0.remove("research_update");
        }
    }
    let plan_exit_rev = if mode == "plan" && !enabled {
        rt.store
            .get::<crate::plan::PlanSession>(agent)
            .and_then(|p| p.revision())
    } else {
        None
    };
    let mode_notice = if mode == "explore" && enabled {
        Some("探索已内化到计划模式：假设与证据账本随计划自动可用（research_update 工具），直接使用 /plan 即可；查看账本用 /explore status。".to_owned())
    } else if mode == "plan" && prev_enabled == Some(true) && !enabled {
        Some(match plan_exit_rev {
            Some(rev) => format!("Plan Mode 已结束：你已进入执行模式，可以修改文件与运行命令；按已确认的计划 rev{rev} 推进。"),
            None => "Plan Mode 已结束：你已进入执行模式，可以修改文件与运行命令。".to_owned(),
        })
    } else if mode == "plan" && prev_enabled == Some(false) && enabled {
        Some("已进入 Plan 模式：先调查取证并提交结构化计划（plan_commit），退出 Plan 后再进入执行。".to_owned())
    } else if mode == "normal" {
        prev_any.then(|| "已切回 normal 模式：所有模式叠加已清除。".to_owned())
    } else if prev_enabled == Some(!enabled) {
        Some(if enabled {
            format!("已进入 {mode} 模式。")
        } else {
            format!("已退出 {mode} 模式。")
        })
    } else {
        None
    };
    if let Some(text) = mode_notice {
        rt.notices.push(Notice::info(agent, text));
    }
    refresh(rt);
    Ok(())
}

pub fn set_plan_one_shot(rt: &mut Runtime, agent: Entity) {
    set_plan_one_shot_for_mode(rt, agent, false);
}

pub fn set_plan_one_shot_for_mode(rt: &mut Runtime, agent: Entity, steer_active_turn: bool) {
    ensure(rt, agent);
    let current_last = rt
        .store
        .get::<Conversation>(agent)
        .and_then(|c| c.turns().next_back().map(|(_, t)| t.index));
    let anchor = if steer_active_turn && rt.turns.contains_key(&agent) {
        current_last.and_then(|idx| idx.checked_sub(1))
    } else {
        current_last
    };
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent) {
        s.plan = true;
        s.plan_one_shot = true;
        s.plan_anchor_turn = anchor;
        // 一次性 Plan 同样默认开启代理协作，并记为计划所有：轮末清算时跟随关闭。
        claim_swarm_for_plan(s);
        s.revision += 1;
    }
    if !rt.store.has::<LoadedTools>(agent) {
        rt.store.insert(agent, LoadedTools::default());
    }
    if let Some(loaded) = rt.store.get_mut::<LoadedTools>(agent) {
        loaded.0.insert("plan_commit".into());
        loaded.0.insert("research_update".into());
    }
    crate::plan::enter_plan(rt, agent, anchor);
    rt.notices.push(Notice::info(
        agent,
        "已进入 Plan 模式（一次性）：本轮先调查并提交结构化计划（plan_commit），完成后自动退出并进入执行。".to_owned(),
    ));
    refresh(rt);
}

pub fn reset_explore(rt: &mut Runtime, agent: Entity) -> Result<(), String> {
    ensure(rt, agent);
    let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
    s.problem = ResearchProblem::default();
    s.reframe_required = false;
    s.queries.clear();
    s.observations.clear();
    s.explore = None;
    s.revision += 1;
    crate::compaction::clear_research_tracked(rt, agent);
    refresh(rt);
    Ok(())
}

pub fn set_concurrency(rt: &mut Runtime, agent: Entity, limit: usize) -> Result<(), String> {
    if !(1..=64).contains(&limit) {
        return Err("max_agents must be between 1 and 64".into());
    }
    ensure(rt, agent);
    rt.store.get_mut::<StrategyState>(agent).unwrap().max_agents = limit;
    Ok(())
}

fn inject_struggle_hint(rt: &mut Runtime, agent: Entity, req: &mut ModelRequest) -> PrepareAction {
    if let Some(hint) = rt
        .store
        .get_mut::<StrategyState>(agent)
        .and_then(|s| s.struggle_hint.take())
    {
        req.overlay
            .push(ziagent_core::completion::Section::new("ziagent.struggle_hint", hint));
    }
    PrepareAction::Continue
}

pub fn suspend(rt: &mut Runtime, agent: Entity) {
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent)
        && let Some(g) = s
            .goal
            .as_mut()
            .filter(|g| matches!(g.status, GoalStatus::Active | GoalStatus::Evaluating))
    {
        g.status = GoalStatus::Waiting;
        g.reason = Some("宿主关闭，等待用户继续".into());
    }
    cancel_evaluation(rt, agent);
}

pub fn contract() -> Value {
    json!({"research":schemars::schema_for!(ResearchProblem),"goal_states":["active","evaluating","waiting","satisfied","blocked","cancelled","exhausted","replaced"],"overlay":"request tail only; schemas and static system unchanged","attempt_budget":3,"default_max_agents":16,"adoption":"bounded alternatives and environment feedback; no claim of reproducing full LATS/MCTS or paper benchmarks"})
}

pub fn validate_evidence(rt: &mut Runtime, agent: Entity) {
    if let Some(s) = rt.store.get_mut::<StrategyState>(agent)
        && let Some(g) = s.goal.as_mut()
    {
        for e in &mut g.evidence {
            freshness(e);
        }
        if g.status == GoalStatus::Satisfied && g.evidence.iter().any(|e| e.stale) {
            g.status = GoalStatus::Waiting;
            g.reason = Some("文件环境变化；旧证据已过期，需要重新验证".into());
        }
    }
}

mod eval;
mod goal;
mod research;

pub use goal::{begin_task, cancel, clear_goal, declare_goal, evaluation_busy, keeps_run_open, set_verify_gate, work_probe};
pub(crate) use goal::refresh_effort_overlay;
pub use self::set_plan_one_shot as _export_plan_one_shot_guard;
use eval::*;
use goal::*;
use research::*;

#[cfg(test)]
mod plan_swarm_tests {
    use super::*;

    #[test]
    fn entering_plan_enables_swarm_by_default() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_mode(&mut rt, agent, "plan", true).expect("enter plan");
        let s = rt.store.get::<StrategyState>(agent).expect("strategy state");
        assert!(s.plan);
        assert!(s.swarm, "Plan 默认开启代理协作");
        // Inside Plan the user may still switch swarm off explicitly.
        set_mode(&mut rt, agent, "swarm", false).expect("swarm off");
        assert!(!rt.store.get::<StrategyState>(agent).unwrap().swarm);
    }

    #[test]
    fn exiting_plan_releases_plan_owned_swarm() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_mode(&mut rt, agent, "plan", true).expect("enter plan");
        assert!(rt.store.get::<StrategyState>(agent).unwrap().swarm);
        set_mode(&mut rt, agent, "plan", false).expect("exit plan");
        let s = rt.store.get::<StrategyState>(agent).unwrap();
        assert!(!s.plan, "Plan 已退出");
        assert!(!s.swarm, "计划自动开启的代理必须随 Plan 一起关闭");
        assert_eq!(s.plan_owned_swarm, Some(false));
    }

    #[test]
    fn explicit_swarm_before_plan_survives_plan_exit() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_mode(&mut rt, agent, "swarm", true).expect("explicit swarm on");
        set_mode(&mut rt, agent, "plan", true).expect("enter plan");
        let s = rt.store.get::<StrategyState>(agent).unwrap();
        assert!(s.swarm);
        assert_eq!(s.plan_owned_swarm, Some(false), "用户先行显式开启的代理不被 Plan 认领");
        set_mode(&mut rt, agent, "plan", false).expect("exit plan");
        let s = rt.store.get::<StrategyState>(agent).unwrap();
        assert!(!s.plan);
        assert!(s.swarm, "用户显式开启的代理在 Plan 退出后继续保留");
    }

    #[test]
    fn explicit_swarm_off_inside_plan_stays_off_after_exit() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_mode(&mut rt, agent, "plan", true).expect("enter plan");
        set_mode(&mut rt, agent, "swarm", false).expect("explicit swarm off");
        set_mode(&mut rt, agent, "plan", false).expect("exit plan");
        assert!(!rt.store.get::<StrategyState>(agent).unwrap().swarm);
    }

    #[test]
    fn one_shot_plan_claims_swarm_ownership() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_plan_one_shot(&mut rt, agent);
        let s = rt.store.get::<StrategyState>(agent).unwrap();
        assert!(s.plan && s.plan_one_shot);
        assert!(s.swarm, "一次性 Plan 默认开启代理协作");
        assert_eq!(s.plan_owned_swarm, Some(true), "记为计划所有，轮末清算时跟随关闭");
    }

    #[test]
    fn normal_mode_clears_swarm_and_ownership() {
        let mut rt = Runtime::new();
        let agent = rt.store.spawn();
        set_mode(&mut rt, agent, "plan", true).expect("enter plan");
        set_mode(&mut rt, agent, "normal", true).expect("normal");
        let s = rt.store.get::<StrategyState>(agent).unwrap();
        assert!(!s.plan && !s.swarm);
        assert_eq!(s.plan_owned_swarm, Some(false));
    }
}
