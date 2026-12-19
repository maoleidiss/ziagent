//! 结构化计划制品（PlanArtifact）与计划阶段状态（PlanSession）。
//!
//! 设计约束（与 `docs/governance/tools.md` 的 DEC-no-db-no-sandbox 一致）：
//! - 本模块只产生结构、校验、哈希与交接视图，绝不拦截工具执行：
//!   校验失败只是普通工具输入错误；证据哈希漂移与边界越界只产生通知建议。
//! - `plan_commit` 是经 `tool_search` 延迟加载的策略工具（不进 Tier-0 常驻前缀），
//!   仅在 Plan 模式经 `LoadedTools` 解锁（与 `research_update` 的探索模式先例一致）。
//! - Markdown 只是渲染投影；类型化制品是唯一真源，计划转待办从制品派生。
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use ziagent_runtime::prelude::*;

use crate::strategies::StrategyState;
use crate::todo::{TodoList, TodoPhase, TodoStatus, TodoStep};

/// 证据文件计算哈希的体积上限；超限只记录存在性，不做内容哈希（漂移检测退化为存在性）。
const MAX_EVIDENCE_HASH_BYTES: u64 = 2 * 1024 * 1024;
/// 粘性计划模式的软提醒间隔（轮）：只发通知建议提交或退出，不自动退出模式。
pub(crate) const STICKY_REMINDER_INTERVAL_TURNS: u64 = 25;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn root_of(rt: &Runtime, mut agent: Entity) -> Entity {
    while let Some(parent) = rt.store.get::<SpawnedBy>(agent) {
        agent = parent.parent();
    }
    agent
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanPhase {
    /// 调查取证：可发现的事实先自查，不向用户提问。
    #[default]
    Discover,
    /// 澄清：仅就无法从证据推导、且会改变实现的问题向用户提问。
    Clarify,
    /// 草拟：证据足够后提交结构化制品。
    Draft,
    /// 审阅：制品已提交（带修订号与哈希），等待用户在聊天中审阅/修订。
    Review,
    /// 已交接执行：退出 Plan 后标记，制品保留供复盘与漂移核对。
    Done,
}

impl PlanPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discover => "discover",
            Self::Clarify => "clarify",
            Self::Draft => "draft",
            Self::Review => "review",
            Self::Done => "done",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryRole {
    /// 计划内允许修改的目标。
    Editable,
    /// 只读核查，不得修改。
    InspectOnly,
    /// 必须保持不变的受保护目标。
    Protected,
    /// 必须被测试/证据覆盖的目标。
    Required,
}

impl BoundaryRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editable => "editable",
            Self::InspectOnly => "inspect_only",
            Self::Protected => "protected",
            Self::Required => "required",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PlanEvidenceInput {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default)]
    pub claim: String,
}

impl Default for PlanEvidenceInput {
    fn default() -> Self {
        Self {
            path: String::new(),
            start_line: None,
            end_line: None,
            symbol: None,
            claim: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanBoundaryInput {
    pub target: String,
    pub role: BoundaryRole,
    #[serde(default)]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanAssumptionInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
    /// valid | defective | unresolved（缺省 unresolved）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanDecisionInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    #[default]
    Implementation,
    /// 开放式探索步：须带语义分支（机制摘要互异），由分支产生候选。
    Exploration,
    /// 验证步：以可观察证据收口（如测试、渲染、评审）。
    Verification,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Implementation => "implementation",
            Self::Exploration => "exploration",
            Self::Verification => "verification",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanBranchInput {
    /// 核心机制摘要（一句话，按机制而非措辞判新颖度）。
    pub thesis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub representation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typicality: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CandidateScoreInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub novelty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usefulness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correctness: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidateVerdict {
    /// 进入 Pareto 前沿的方向（须附证据）。
    #[default]
    Frontier,
    /// 失败但保留的可回收机制（踏脚石）。
    SteppingStone,
    Rejected,
    /// 最终选中（须附证据）。
    Selected,
}

impl CandidateVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Frontier => "frontier",
            Self::SteppingStone => "stepping_stone",
            Self::Rejected => "rejected",
            Self::Selected => "selected",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CandidateInput {
    pub step_id: String,
    pub branch_index: usize,
    #[serde(default)]
    pub thesis: String,
    #[serde(default)]
    pub scores: Option<CandidateScoreInput>,
    #[serde(default)]
    pub verdict: Option<CandidateVerdict>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanStepInput {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub rationale: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_group: Option<String>,
    #[serde(default)]
    pub expected_changes: Vec<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub verification: Vec<String>,
    #[serde(default)]
    pub kind: Option<StepKind>,
    #[serde(default)]
    pub branches: Vec<PlanBranchInput>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEvidence {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// 提交时由 harness 计算的文件内容哈希（超体积上限时为 None）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default)]
    pub claim: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBoundary {
    pub target: String,
    pub role: BoundaryRole,
    #[serde(default)]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanAssumption {
    pub id: String,
    pub text: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDecision {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanBranch {
    pub thesis: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub representation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typicality: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CandidateScores {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub novelty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usefulness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correctness: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CandidateRecord {
    pub step_id: String,
    pub branch_index: usize,
    pub thesis: String,
    #[serde(default)]
    pub scores: CandidateScores,
    pub verdict: CandidateVerdict,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub rationale: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_group: Option<String>,
    #[serde(default)]
    pub expected_changes: Vec<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub verification: Vec<String>,
    #[serde(default)]
    pub kind: StepKind,
    #[serde(default)]
    pub branches: Vec<PlanBranch>,
}

/// 类型化计划制品：真源。字段顺序即规范序列化顺序，哈希基于去哈希字段的规范 JSON。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanArtifact {
    pub id: String,
    pub revision: u64,
    pub goal: String,
    pub in_scope: Vec<String>,
    pub out_of_scope: Vec<String>,
    pub evidence: Vec<PlanEvidence>,
    pub boundaries: Vec<PlanBoundary>,
    pub assumptions: Vec<PlanAssumption>,
    pub decisions: Vec<PlanDecision>,
    pub steps: Vec<PlanStep>,
    pub risks: Vec<String>,
    pub success_criteria: Vec<String>,
    /// 默认吸引子地图：任务最易滑向的默认答案（负空间，候选须声明距离）。
    #[serde(default)]
    pub attractors: Vec<String>,
    /// 探索候选档案：前沿/踏脚石/淘汰/选中（分开记分，不压成总分）。
    #[serde(default)]
    pub candidates: Vec<CandidateRecord>,
    pub plan_hash: String,
}

impl PlanArtifact {
    pub fn open_assumptions(&self) -> usize {
        self.assumptions
            .iter()
            .filter(|a| a.status == "unresolved")
            .count()
    }

    pub fn short_hash(&self) -> &str {
        &self.plan_hash[..self.plan_hash.len().min(8)]
    }

    /// 人类可读的精简渲染（聊天活动区/预览投影用，不参与状态回读）。
    pub fn rendered(&self) -> String {
        // Headings follow the goal's language (CJK goal -> Chinese headings), never fixed English.
        let zh = self.goal.chars().any(|c| {
            ('\u{3400}'..='\u{4dbf}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c)
        });
        let h = |en: &'static str, zh_text: &'static str| if zh { zh_text } else { en };
        let mut out = format!(
            "# {} rev{} ({})\n\n{}: {}\n",
            h("Plan", "计划"),
            self.revision,
            self.short_hash(),
            h("Goal", "目标"),
            self.goal
        );
        if !self.success_criteria.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Success criteria", "成功标准")));
            for c in &self.success_criteria {
                out.push_str(&format!("- {c}\n"));
            }
        }
        if !self.in_scope.is_empty() {
            out.push_str(&format!("\n{}: {}\n", h("In scope", "范围内"), self.in_scope.join("; ")));
        }
        if !self.out_of_scope.is_empty() {
            out.push_str(&format!("{}: {}\n", h("Out of scope", "范围外"), self.out_of_scope.join("; ")));
        }
        if !self.evidence.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Evidence", "证据")));
            for ev in &self.evidence {
                let mut loc = ev.path.clone();
                match (ev.start_line, ev.end_line) {
                    (Some(s), Some(e)) => loc.push_str(&format!(":{s}-{e}")),
                    (Some(s), None) => loc.push_str(&format!(":{s}")),
                    _ => {}
                }
                if let Some(sym) = &ev.symbol {
                    loc.push_str(&format!(" ({sym})"));
                }
                out.push_str(&format!("- {loc} \u{2014} {}\n", ev.claim));
            }
        }
        if !self.steps.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Steps", "步骤")));
            for step in &self.steps {
                let deps = if step.depends_on.is_empty() {
                    String::new()
                } else {
                    format!(" (depends on: {})", step.depends_on.join(", "))
                };
                out.push_str(&format!("- [{}] {}{}\n", step.id, step.title, deps));
                if !step.rationale.is_empty() {
                    out.push_str(&format!("  - {}: {}\n", h("Why", "为什么"), step.rationale));
                }
                for (label, items) in [
                    (h("Changes", "改动"), &step.expected_changes),
                    (h("Acceptance", "验收"), &step.acceptance_criteria),
                    (h("Verification", "验证"), &step.verification),
                ] {
                    if !items.is_empty() {
                        out.push_str(&format!("  - {label}: {}\n", items.join("; ")));
                    }
                }
            }
        }
        if !self.boundaries.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Boundaries", "边界")));
            for b in &self.boundaries {
                out.push_str(&format!("- {}: {} ({})\n", b.role.as_str(), b.target, b.reason));
            }
        }
        if !self.assumptions.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Assumptions", "假设")));
            for a in &self.assumptions {
                out.push_str(&format!("- {} [{}] {}\n", a.id, a.status, a.text));
            }
        }
        if !self.decisions.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Decisions needed", "待拍板")));
            for d in &self.decisions {
                out.push_str(&format!("- {} {}\n", d.id, d.text));
            }
        }
        if !self.risks.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Risks & mitigations", "风险与规避")));
            for r in &self.risks {
                out.push_str(&format!("- {r}\n"));
            }
        }
        if !self.attractors.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Default attractors avoided", "已避开的默认思路")));
            for a in &self.attractors {
                out.push_str(&format!("- {a}\n"));
            }
        }
        if !self.candidates.is_empty() {
            out.push_str(&format!("\n{}:\n", h("Candidates", "候选方案")));
            for c in &self.candidates {
                out.push_str(&format!(
                    "- [{}] {} {} {}: {} ({}: {})\n",
                    c.verdict.as_str(),
                    c.step_id,
                    h("branch", "分支"),
                    c.branch_index + 1,
                    c.thesis,
                    h("evidence", "证据"),
                    c.evidence_refs.join(", ")
                ));
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanSession {
    pub phase: PlanPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<PlanArtifact>,
    pub entered_turn: Option<u64>,
    pub sticky_reminded_turn: Option<u64>,
}

impl PlanSession {
    pub fn revision(&self) -> Option<u64> {
        self.artifact.as_ref().map(|a| a.revision)
    }
}

/// 进入 Plan 模式时初始化/恢复阶段状态（由 strategies 的 set_mode 与一次性入口调用）。
pub fn enter_plan(rt: &mut Runtime, agent: Entity, entered_turn: Option<u64>) {
    let mut sess = rt.store.get::<PlanSession>(agent).cloned().unwrap_or_default();
    if sess.entered_turn.is_none() {
        sess.entered_turn = entered_turn;
    }
    if sess.artifact.is_none() {
        sess.phase = PlanPhase::Discover;
    } else if sess.phase == PlanPhase::Done {
        // 已交接过一次又重新进入计划：回到审阅态，可提交新修订。
        sess.phase = PlanPhase::Review;
    }
    rt.store.insert(agent, sess);
}

/// 显式退出 Plan 模式：有制品时标记 Done（保留制品供交接与漂移核对）。
pub fn exit_plan(rt: &mut Runtime, agent: Entity) {
    if let Some(sess) = rt.store.get_mut::<PlanSession>(agent)
        && sess.artifact.is_some()
    {
        sess.phase = PlanPhase::Done;
    }
}

/// 一次性计划自动清算时调用：收回 `plan_commit` 解锁标记、标记 Done，
/// 返回被交接制品的修订号（供对称退出通知使用）。不产生任何拒绝。
pub fn on_plan_cleared(rt: &mut Runtime, agent: Entity) -> Option<u64> {
    let root = root_of(rt, agent);
    if let Some(loaded) = rt.store.get_mut::<LoadedTools>(root) {
        loaded.0.remove("plan_commit");
    }
    let mut revision = None;
    if let Some(sess) = rt.store.get_mut::<PlanSession>(root) {
        revision = sess.revision();
        if sess.artifact.is_some() {
            sess.phase = PlanPhase::Done;
        }
    }
    revision
}

/// 粘性计划每满间隔轮提醒一次（软提醒，不退出模式、不阻断任何工具）。
pub fn sticky_reminder_due(
    entered_turn: Option<u64>,
    reminded_turn: Option<u64>,
    finished_turn: u64,
) -> bool {
    let Some(entered) = entered_turn else {
        return false;
    };
    let base = reminded_turn.unwrap_or(entered);
    finished_turn > entered && finished_turn >= base.saturating_add(STICKY_REMINDER_INTERVAL_TURNS)
}

/// 步骤图校验：重复 id、未知依赖、自依赖、成环一律拒绝提交（输入校验，非工具权限拦截）。
/// 同一实现被 todo 的依赖校验复用。`steps` 为 (id, depends_on) 对。
pub(crate) fn validate_step_graph(steps: &[(String, Vec<String>)]) -> Result<(), String> {
    let mut ids = BTreeSet::new();
    for (id, _) in steps {
        if id.trim().is_empty() {
            return Err("each step requires a non-empty id".into());
        }
        if !ids.insert(id.as_str()) {
            return Err(format!("duplicate step id `{id}`"));
        }
    }
    for (id, deps) in steps {
        for dep in deps {
            if dep == id {
                return Err(format!("step `{id}` depends on itself"));
            }
            if !ids.contains(dep.as_str()) {
                return Err(format!("step `{id}` depends on unknown step `{dep}`"));
            }
        }
    }
    // Kahn 拓扑：未被消除的节点即在环内。
    let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, deps) in steps {
        indegree.insert(id.as_str(), deps.len());
        for dep in deps {
            dependents.entry(dep.as_str()).or_default().push(id.as_str());
        }
    }
    let mut ready: Vec<&str> = indegree
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut done = 0usize;
    while let Some(id) = ready.pop() {
        done += 1;
        if let Some(children) = dependents.get(id) {
            for child in children {
                if let Some(d) = indegree.get_mut(child) {
                    *d -= 1;
                    if *d == 0 {
                        ready.push(child);
                    }
                }
            }
        }
    }
    if done < steps.len() {
        let stuck = indegree
            .iter()
            .find(|(_, d)| **d > 0)
            .map(|(id, _)| *id)
            .unwrap_or("?");
        return Err(format!(
            "step dependencies contain a cycle involving `{stuck}`; remove a dependency edge"
        ));
    }
    Ok(())
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn canonical_hash(artifact: &PlanArtifact) -> String {
    let mut canonical = artifact.clone();
    canonical.plan_hash.clear();
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    hex_digest(&bytes)
}

fn hash_file_limited(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_EVIDENCE_HASH_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(hex_digest(&bytes))
}

fn thesis_token_set(thesis: &str) -> BTreeSet<String> {
    thesis
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

fn validate_exploration_branches(step: &PlanStepInput) -> Result<(), String> {
    let id = step.id.trim();
    if step.branches.len() < 2 {
        return Err(format!(
            "exploration step `{id}` requires at least two semantic branches (mechanism summaries, not resamples)"
        ));
    }
    for b in &step.branches {
        if b.thesis.trim().is_empty() {
            return Err(format!("exploration step `{id}` has a branch with empty thesis"));
        }
        if let Some(t) = b.typicality
            && !(0.0..=1.0).contains(&t)
        {
            return Err(format!(
                "exploration step `{id}` branch typicality must be within 0..=1"
            ));
        }
    }
    if !step.branches.iter().any(|b| {
        b.representation
            .as_deref()
            .is_some_and(|r| !r.trim().is_empty())
    }) {
        return Err(format!(
            "exploration step `{id}` needs at least one representation-changing branch (set representation on one branch)"
        ));
    }
    for i in 0..step.branches.len() {
        for j in (i + 1)..step.branches.len() {
            let a = thesis_token_set(&step.branches[i].thesis);
            let b = thesis_token_set(&step.branches[j].thesis);
            if a.is_empty() || b.is_empty() {
                continue;
            }
            let inter = a.intersection(&b).count() as f64;
            let union = a.union(&b).count() as f64;
            if inter / union > 0.75 {
                return Err(format!(
                    "exploration step `{id}` branches {} and {} are near-duplicates; make the mechanisms genuinely distinct",
                    i + 1,
                    j + 1
                ));
            }
        }
    }
    Ok(())
}

fn trim_list(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 把模型提交的输入校验并编译为类型化制品（含证据存在性与哈希）。
/// 返回 Err 的文案是给模型自修的输入错误，不代表任何权限结论。
fn validate_and_build(
    args: &PlanArgs,
    workspace: &Path,
    revision: u64,
    id: &str,
) -> Result<PlanArtifact, String> {
    let goal = args
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("plan_commit action=\"commit\" requires a non-empty goal")?
        .to_owned();
    let steps_in = args
        .steps
        .as_ref()
        .filter(|v| !v.is_empty())
        .ok_or("plan_commit requires at least one step (keep the plan concrete and executable)")?;
    let graph: Vec<(String, Vec<String>)> = steps_in
        .iter()
        .map(|s| {
            (
                s.id.trim().to_owned(),
                trim_list(s.depends_on.clone()),
            )
        })
        .collect();
    validate_step_graph(&graph)?;
    for step in steps_in {
        if step.title.trim().is_empty() {
            return Err(format!("step `{}` requires a non-empty title", step.id.trim()));
        }
        if !step
            .acceptance_criteria
            .iter()
            .any(|s| !s.trim().is_empty())
        {
            return Err(format!(
                "step `{}` requires at least one acceptance_criterion (what 'done' observably means)",
                step.id.trim()
            ));
        }
        if !step.verification.iter().any(|s| !s.trim().is_empty()) {
            return Err(format!(
                "step `{}` requires at least one verification (how the result will be checked)",
                step.id.trim()
            ));
        }
    }
    for step in steps_in {
        if step.kind.unwrap_or_default() == StepKind::Exploration {
            validate_exploration_branches(step)?;
        }
    }

    let mut role_by_target: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    let mut boundaries = Vec::new();
    for b in args.boundaries.as_deref().unwrap_or(&[]) {
        let target = b.target.trim().to_owned();
        if target.is_empty() {
            return Err("each boundary requires a non-empty target".into());
        }
        let roles = role_by_target.entry(target.clone()).or_default();
        roles.insert(b.role.as_str());
        if roles.contains("editable") && roles.contains("protected") {
            return Err(format!(
                "boundary `{target}` is both editable and protected; pick one role"
            ));
        }
        boundaries.push(PlanBoundary {
            target,
            role: b.role,
            reason: b.reason.trim().to_owned(),
        });
    }

    let mut evidence = Vec::new();
    for ev in args.evidence.as_deref().unwrap_or(&[]) {
        let rel = ev.path.trim();
        if rel.is_empty() {
            return Err("each evidence entry requires a non-empty path".into());
        }
        let resolved = if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            workspace.join(rel)
        };
        if std::fs::metadata(&resolved).is_err() {
            return Err(format!(
                "evidence path not found: {rel}; cite only files you actually inspected"
            ));
        }
        if ev.claim.trim().is_empty() {
            return Err(format!(
                "evidence `{rel}` requires a non-empty claim stating what it proves"
            ));
        }
        let has_locator = ev
            .symbol
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || ev.start_line.is_some();
        if !has_locator {
            return Err(format!(
                "evidence `{rel}` requires a locator: a symbol or a start_line (a bare path proves nothing)"
            ));
        }
        if let (Some(start), Some(end)) = (ev.start_line, ev.end_line)
            && (start == 0 || end < start)
        {
            return Err(format!(
                "evidence `{rel}` has an invalid line range {start}..={end}"
            ));
        }
        evidence.push(PlanEvidence {
            path: rel.to_owned(),
            start_line: ev.start_line,
            end_line: ev.end_line,
            symbol: ev.symbol.clone().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            hash: hash_file_limited(&resolved),
            claim: ev.claim.trim().to_owned(),
        });
    }

    let mut assumptions = Vec::new();
    for a in args.assumptions.as_deref().unwrap_or(&[]) {
        let text = a.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let id = a
            .id
            .clone()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("ASM-{}", assumptions.len() + 1));
        let status = a
            .status
            .clone()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unresolved".to_owned());
        assumptions.push(PlanAssumption { id, text, status });
    }

    let mut decisions = Vec::new();
    for d in args.decisions.as_deref().unwrap_or(&[]) {
        let text = d.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let id = d
            .id
            .clone()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("DEC-{}", decisions.len() + 1));
        decisions.push(PlanDecision { id, text });
    }
    if decisions.len() > 5 {
        return Err(format!(
            "at most 5 user decisions (DEC-n) are allowed, got {}; keep only the items that materially change the visible result, scope, cost/risk or are hard to reverse, and fold the rest into assumptions (ASM-n) with your recommended default",
            decisions.len()
        ));
    }

    let steps: Vec<PlanStep> = steps_in
        .iter()
        .map(|s| PlanStep {
            id: s.id.trim().to_owned(),
            title: s.title.trim().to_owned(),
            rationale: s.rationale.trim().to_owned(),
            depends_on: trim_list(s.depends_on.clone()),
            parallel_group: s
                .parallel_group
                .clone()
                .map(|g| g.trim().to_owned())
                .filter(|g| !g.is_empty()),
            expected_changes: trim_list(s.expected_changes.clone()),
            acceptance_criteria: trim_list(s.acceptance_criteria.clone()),
            verification: trim_list(s.verification.clone()),
            kind: s.kind.unwrap_or_default(),
            branches: s
                .branches
                .iter()
                .map(|b| PlanBranch {
                    thesis: b.thesis.trim().to_owned(),
                    representation: b
                        .representation
                        .clone()
                        .map(|v| v.trim().to_owned())
                        .filter(|v| !v.is_empty()),
                    operator: b
                        .operator
                        .clone()
                        .map(|v| v.trim().to_owned())
                        .filter(|v| !v.is_empty()),
                    typicality: b.typicality,
                })
                .collect(),
        })
        .collect();

    let mut candidates = Vec::new();
    for cand in args.candidates.as_deref().unwrap_or(&[]) {
        let step_id = cand.step_id.trim().to_owned();
        let step = steps
            .iter()
            .find(|s| s.id == step_id)
            .ok_or_else(|| format!("candidate references unknown step `{step_id}`"))?;
        if cand.branch_index >= step.branches.len() {
            return Err(format!(
                "candidate branch_index {} out of range for step `{step_id}` ({} branch(es))",
                cand.branch_index,
                step.branches.len()
            ));
        }
        let scores_in = cand.scores.clone().unwrap_or_default();
        for (name, value) in [
            ("novelty", scores_in.novelty),
            ("soundness", scores_in.soundness),
            ("usefulness", scores_in.usefulness),
            ("correctness", scores_in.correctness),
        ] {
            if let Some(v) = value
                && !(0.0..=1.0).contains(&v)
            {
                return Err(format!("candidate score {name} must be within 0..=1"));
            }
        }
        let verdict = cand.verdict.unwrap_or_default();
        let evidence_refs = trim_list(cand.evidence_refs.clone());
        if matches!(verdict, CandidateVerdict::Frontier | CandidateVerdict::Selected)
            && evidence_refs.is_empty()
        {
            return Err(
                "frontier/selected candidates require at least one evidence_ref (prototype, test, render, or critic artifact)"
                    .into(),
            );
        }
        let thesis = cand.thesis.trim().to_owned();
        candidates.push(CandidateRecord {
            step_id: step.id.clone(),
            branch_index: cand.branch_index,
            thesis: if thesis.is_empty() {
                step.branches[cand.branch_index].thesis.clone()
            } else {
                thesis
            },
            scores: CandidateScores {
                novelty: scores_in.novelty,
                soundness: scores_in.soundness,
                usefulness: scores_in.usefulness,
                correctness: scores_in.correctness,
            },
            verdict,
            evidence_refs,
        });
    }

    let mut artifact = PlanArtifact {
        id: id.to_owned(),
        revision,
        goal,
        in_scope: trim_list(args.in_scope.clone().unwrap_or_default()),
        out_of_scope: trim_list(args.out_of_scope.clone().unwrap_or_default()),
        evidence,
        boundaries,
        assumptions,
        decisions,
        steps,
        risks: trim_list(args.risks.clone().unwrap_or_default()),
        success_criteria: trim_list(args.success_criteria.clone().unwrap_or_default()),
        attractors: trim_list(args.attractors.clone().unwrap_or_default()),
        candidates,
        plan_hash: String::new(),
    };
    artifact.plan_hash = canonical_hash(&artifact);
    Ok(artifact)
}

/// 制品步骤 → 执行待办清单（单一 Plan 相位；步数超待办上限时模型应在提交前拆分相位说明）。
pub fn derive_todo(artifact: &PlanArtifact, prev_revision: u64) -> TodoList {
    let steps = artifact
        .steps
        .iter()
        .flat_map(|s| {
            let mut detail_parts: Vec<String> = Vec::new();
            if !s.rationale.is_empty() {
                detail_parts.push(s.rationale.clone());
            }
            if !s.expected_changes.is_empty() {
                detail_parts.push(format!("Expected changes: {}", s.expected_changes.join("; ")));
            }
            if !s.acceptance_criteria.is_empty() {
                detail_parts.push(format!(
                    "Acceptance: {}",
                    s.acceptance_criteria.join(" | ")
                ));
            }
            if !s.verification.is_empty() {
                detail_parts.push(format!("Verify: {}", s.verification.join(" | ")));
            }
            if s.kind == StepKind::Exploration && !s.branches.is_empty() {
                let detail = detail_parts.join("\n");
                s.branches
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        let mut d = detail.clone();
                        if let Some(rep) = &b.representation {
                            d.push_str(&format!("\nRepresentation: {rep}"));
                        }
                        if let Some(op) = &b.operator {
                            d.push_str(&format!("\nOperator: {op}"));
                        }
                        if let Some(t) = b.typicality {
                            d.push_str(&format!("\nTypicality (self-rated): {t:.2}"));
                        }
                        TodoStep {
                            id: format!("{}.b{}", s.id, i + 1),
                            title: format!("{}: {}", s.title, b.thesis),
                            detail: d,
                            status: TodoStatus::Pending,
                            depends_on: s.depends_on.clone(),
                            parallel_group: s.parallel_group.clone(),
                            evidence: s.verification.clone(),
                            owner: None,
                            task_id: None,
                        }
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![TodoStep {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    detail: detail_parts.join("\n"),
                    status: TodoStatus::Pending,
                    depends_on: s.depends_on.clone(),
                    parallel_group: s.parallel_group.clone(),
                    evidence: s.verification.clone(),
                    owner: None,
                    task_id: None,
                }]
            }
        })
        .collect();
    TodoList {
        title: artifact.goal.chars().take(80).collect(),
        goal: artifact.goal.clone(),
        mode: "plan".into(),
        require_before_execute: false,
        revision: prev_revision + 1,
        updated_at: now_secs(),
        collapsed: false,
        auto_collapsed_rev: 0,
        user_expanded_rev: 0,
        origin_plan_revision: Some(artifact.revision),
        phases: vec![TodoPhase {
            id: "p1".into(),
            label: "Plan".into(),
            summary: format!("Plan rev{} ({})", artifact.revision, artifact.short_hash()),
            steps,
        }],
    }
}

/// 按阶段生成的提示层文本（纯函数，便于测试）。阶段切换时全量，稳态只发短句。
pub fn phase_overlay_text(session: Option<&PlanSession>) -> String {
    // 拍板呈现约定：计划末尾的用户决策直接跟在正文后输出编号选择题，回字母即可，不用弹窗工具。
    const INLINE_DECISION_FORMAT: &str = " Final decisions for the user: at most 5 items, aim for 3-4 (zero is fine) - anything else is yours to decide. Ask only when the answer changes what the user sees, scope, cost/risk, or is hard to reverse, or when only they know it. Everything else: decide it yourself and note it as an assumption (ASM-n) with why. Mandatory multiple-choice format for every final decision: give each decision its own titled question line (number + title), one line on why the user must choose, then options A./B./C. on separate lines (never a D option), each option with a detailed explanation - what it does, what the user will see, its upside, downside and risk - with your recommendation marked and why. Never present a decision as plain prose without a titled A/B/C choice block; put the questions right after the plan in the same reply. Invite a reply like `1A 2B 3A`. Do not use the `ask_user_question` popup for these final decisions.";
    const PLAN_HARD_GATE: &str = " HARD GATE: Plan mode never implements - do not edit files or run write commands while planning. In the reply that presents the plan, talk to the person in plain human words, in the user's language: short sentences, everyday words, say what you found and why it matters to them; avoid machine-style lists unless a table truly helps. Use these headings in order, with labels localized to the user's language (a Chinese user gets 目标与成功标准 / 探查结论与证据 / 范围 / 方案 / 风险与规避 / 待定细节与假设 / 待你拍板): (1) Goal & success criteria; (2) Findings & evidence - each load-bearing claim with path + line/symbol plus one plain sentence on what it proves, unknowns marked unknown; (3) Scope in/out; (4) Chosen approach only - the exact plan to implement, with no alternatives section - per step with acceptance criteria and verification; (5) Risks & mitigations; (6) Open details & assumptions (ASM-n for defaults you adopted). Then the final decisions above, then stop and wait for approval; execute only after the user approves or exits Plan mode.";
    // 单一尾部真源：需要拍板格式的阶段统一拼这一份，阶段分支只传头部短句。
    let plan_tail: String = format!("{INLINE_DECISION_FORMAT}{PLAN_HARD_GATE}");
    let Some(sess) = session else {
        return "Plan mode (advisory): investigate read-only first, then commit a structured plan with `plan_commit`; exiting Plan hands the derived To Do list to execution.".to_owned() + &plan_tail;
    };
    match sess.phase {
        PlanPhase::Discover => {
            "Plan mode - Discover (advisory read-only): investigate before asking anything - to a standard where every load-bearing claim can be pointed at inspected code, not recalled titles or comments. Start from repo facts (`maint-map.py brief`/`pulse` capsules when in ZiAgent itself), then batch read-only calls in ONE `ptc` (dozens of reads/searches); delegation follows the single shared dynamic-agency doctrine (global prompt + swarm overlay): choose by task shape - bulk work in ONE `ptc`, direct search/solo when small or sequential, subagents only for independent parallel work, context isolation, or overflow - never forced spawning, no plan-local delegation rules. Evidence bar: each load-bearing claim (the problem really exists in current behaviour, its root cause, how far the blast radius reaches - entry point, callers/callees, tests, config and contract docs) must carry an evidence entry with path + precise line range or symbol + a claim stating what it proves; open the actual code spans and observe current behaviour rather than assuming it, and record refuting/negative evidence (searched-and-absent counts, with where you searched) in the ledger too. Classify every open point as known / discoverable-in-repo / user-only-decision; anything still unknown stays labelled unknown - never promote a guess into a finding. For open-ended work, first name the default attractors (the obvious first answers this task pulls toward) for the plan's attractors field, and record competing hypotheses in the exploration ledger (`research_update`: note_hypothesis / log_evidence with verified refs; conflicts derive from same-target supporting+refuting evidence). Cite evidence as path + line range + symbol whenever the span is known; a bare path with no locator proves nothing. Scratch files only in clearly temporary paths, stated in the plan. When only user-only decisions remain, move to Clarify; when evidence suffices, Draft.".to_owned() + PLAN_HARD_GATE
        }
        PlanPhase::Clarify => {
            "Plan mode - Clarify: ask only decision-changing questions that cannot be derived from the repo, via `ask_user_question` - at most 4 questions, each stating why it matters (what changes in the plan depending on the answer) with one recommended default option. Questions whose answer would not change the plan, the visible result, or the risk profile are yours to settle: decide, and record the default as an assumption. If the user skips a question, adopt the recommended default and record it as an explicit assumption (ASM-n) in the plan. Keep investigating discoverable facts; do not ask whether the plan is ready.".to_owned() + PLAN_HARD_GATE
        }
        PlanPhase::Draft => format!(
            "Plan mode - Draft: when evidence suffices, commit the decision-complete plan with `plan_commit` (goal + success_criteria, in/out scope, evidence entries each with path + line range or symbol + a non-empty claim saying what it proves, boundaries editable/inspect-only/protected/required, assumptions ASM-n for every default you adopted yourself, decisions DEC-n - at most 5, only items passing the final-decision test in the format below, steps with rationale + expected_changes + depends_on + acceptance_criteria + verification, risks each paired with a mitigation). Steps must be acyclic; keep to at most 12 steps in one phase. Committing creates a new revision and moves to Review; revise by committing a superseding revision, never by editing history. Your final reply this turn must present the full report in chat under the hard-gate headings (goal & success criteria, findings & evidence, scope, chosen approach per step, risks & mitigations, open details & assumptions) - not just a concise summary - followed by at most 5 numbered decision items with A./B./C. options only, then stop at the hard gate: do not start executing any step. Innovation rules: exploration steps need >=2 semantically distinct branches (mechanism summaries, at least one changing the representation primitive, divergence operators such as invert / remove-constraint / extremize / cross-domain-analogy / first-principles / hybridize / audience-swap); judge candidates by novelty x soundness x usefulness with feasibility only as tie-breaker, keep failed branches as stepping-stone candidates with a diagnosis, and require observable prototype evidence (tests, benchmarks, renders/screenshots, or blind critic review) before scoring a candidate frontier/selected.{}",
            &plan_tail
        ),
        PlanPhase::Review => match &sess.artifact {
            Some(a) => format!(
                "Plan mode - Review (advisory): committed plan rev{} ({}) \"{}\" with {} step(s), {} open assumption(s), {} evidence ref(s), {} candidate(s). The user reviews in chat; on revision feedback, re-investigate the gaps and commit a new revision. Stay at the hard gate below and wait for the user's review: do not execute any step in this mode. Exiting (`/plan off` or `/normal`) ends Plan mode explicitly and hands the derived To Do list to execution; committed evidence hashes are rechecked then, and drift is reported as a notice, not a refusal.{}",
                a.revision,
                a.short_hash(),
                a.goal,
                a.steps.len(),
                a.open_assumptions(),
                a.evidence.len(),
                a.candidates.len(),
                &plan_tail
            ),
            None => "Plan mode - Draft: commit the structured plan with `plan_commit`.".to_owned() + &plan_tail,
        },
        PlanPhase::Done => {
            "Plan mode (advisory read-only): investigate first, commit with `plan_commit`, exit to execute.".to_owned() + PLAN_HARD_GATE
        }
    }
}

fn session_summary(sess: &PlanSession) -> Value {
    match &sess.artifact {
        Some(a) => json!({
            "phase": sess.phase.as_str(),
            "plan_id": a.id,
            "revision": a.revision,
            "plan_hash": a.plan_hash,
            "goal": a.goal,
            "steps": a.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            "open_assumptions": a.open_assumptions(),
            "evidence_refs": a.evidence.len(),
        }),
        None => json!({ "phase": sess.phase.as_str(), "artifact": null }),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    /// Validate, hash, persist a new revision and derive the execution To Do list.
    #[default]
    Commit,
    /// Report current phase/revision without changing state.
    Status,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanArgs {
    #[serde(default)]
    pub action: Option<PlanAction>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub in_scope: Option<Vec<String>>,
    #[serde(default)]
    pub out_of_scope: Option<Vec<String>>,
    #[serde(default)]
    pub evidence: Option<Vec<PlanEvidenceInput>>,
    #[serde(default)]
    pub boundaries: Option<Vec<PlanBoundaryInput>>,
    #[serde(default)]
    pub assumptions: Option<Vec<PlanAssumptionInput>>,
    #[serde(default)]
    pub decisions: Option<Vec<PlanDecisionInput>>,
    #[serde(default)]
    pub steps: Option<Vec<PlanStepInput>>,
    #[serde(default)]
    pub risks: Option<Vec<String>>,
    #[serde(default)]
    pub success_criteria: Option<Vec<String>>,
    #[serde(default)]
    pub attractors: Option<Vec<String>>,
    #[serde(default)]
    pub candidates: Option<Vec<CandidateInput>>,
}

/// `plan_commit` 处理入口（注册于 strategies，模式外调用返回普通工具错误）。
pub fn handle_plan_commit(rt: &mut Runtime, agent: Entity, args: PlanArgs) -> Result<Value, String> {
    let root = root_of(rt, agent);
    if args.action.unwrap_or_default() == PlanAction::Status {
        let sess = rt.store.get::<PlanSession>(root).cloned().unwrap_or_default();
        return Ok(session_summary(&sess));
    }
    let plan_active = rt
        .store
        .get::<StrategyState>(root)
        .map(|s| s.plan)
        .unwrap_or(false);
    if !plan_active {
        return Err("plan_commit is only available in Plan mode; enter /plan first".into());
    }
    let workspace = rt
        .store
        .get_resource::<crate::extensions::RuntimePaths>()
        .map(|p| p.workspace.clone())
        .unwrap_or_default();
    let prev = rt.store.get::<PlanSession>(root).cloned().unwrap_or_default();
    let (prev_id, prev_rev) = match &prev.artifact {
        Some(a) => (a.id.clone(), a.revision),
        None => (format!("plan-{}", ziagent_core::now_ms()), 0),
    };
    let artifact = validate_and_build(&args, &workspace, prev_rev + 1, &prev_id)?;

    let prev_todo_rev = rt
        .store
        .get::<TodoList>(root)
        .map(|t| t.revision)
        .unwrap_or(0);
    let todo = derive_todo(&artifact, prev_todo_rev);
    let derived_steps: usize = todo.phases.iter().map(|p| p.steps.len()).sum();
    if derived_steps > crate::todo::MAX_TODO_STEPS {
        return Err(format!(
            "derived To Do list would have {derived_steps} steps (max {}); merge branches or split the plan into phases",
            crate::todo::MAX_TODO_STEPS
        ));
    }
    let todo_revision = todo.revision;

    rt.store.insert(root, todo);
    let sess = PlanSession {
        phase: PlanPhase::Review,
        artifact: Some(artifact.clone()),
        entered_turn: prev.entered_turn,
        sticky_reminded_turn: prev.sticky_reminded_turn,
    };
    rt.store.insert(root, sess);

    Ok(json!({
        "status": "committed",
        "plan_id": artifact.id,
        "revision": artifact.revision,
        "plan_hash": artifact.plan_hash,
        "phase": "review",
        "steps": artifact.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        "todo_revision": todo_revision,
        "rendered": artifact.rendered(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(pairs: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        pairs
            .iter()
            .map(|(id, deps)| (id.to_string(), deps.iter().map(|s| s.to_string()).collect()))
            .collect()
    }

    #[test]
    fn step_graph_accepts_dag_and_rejects_cycle_missing_self_dup() {
        assert!(validate_step_graph(&graph(&[("a", &[]), ("b", &["a"]), ("c", &["a"])])).is_ok());
        assert!(validate_step_graph(&graph(&[("a", &["b"]), ("b", &["a"])])).is_err());
        assert!(validate_step_graph(&graph(&[("a", &["ghost"])])).is_err());
        assert!(validate_step_graph(&graph(&[("a", &["a"])])).is_err());
        assert!(validate_step_graph(&graph(&[("a", &[]), ("a", &[])])).is_err());
    }

    fn minimal_args() -> PlanArgs {
        PlanArgs {
            action: Some(PlanAction::Commit),
            goal: Some("Ship the thing".into()),
            in_scope: None,
            out_of_scope: None,
            evidence: None,
            boundaries: None,
            assumptions: Some(vec![PlanAssumptionInput {
                id: None,
                text: "branch is unprotected".into(),
                status: None,
            }]),
            decisions: None,
            steps: Some(vec![PlanStepInput {
                id: "s1".into(),
                title: "Do the work".into(),
                rationale: "because".into(),
                depends_on: vec![],
                parallel_group: None,
                expected_changes: vec!["src/lib.rs".into()],
                acceptance_criteria: vec!["tests pass".into()],
                verification: vec!["cargo test".into()],
                kind: None,
                branches: vec![],
            }]),
            risks: None,
            success_criteria: None,
            attractors: None,
            candidates: None,
        }
    }

    #[test]
    fn build_assigns_ids_hash_is_stable_and_goal_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        let a = validate_and_build(&minimal_args(), dir.path(), 1, "plan-test").unwrap();
        let b = validate_and_build(&minimal_args(), dir.path(), 1, "plan-test").unwrap();
        assert_eq!(a.plan_hash, b.plan_hash);
        assert_eq!(a.assumptions[0].id, "ASM-1");
        assert_eq!(a.assumptions[0].status, "unresolved");
        let mut changed = minimal_args();
        changed.goal = Some("Ship the other thing".into());
        let c = validate_and_build(&changed, dir.path(), 1, "plan-test").unwrap();
        assert_ne!(a.plan_hash, c.plan_hash);
    }

    #[test]
    fn build_rejects_boundary_conflict_and_missing_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = minimal_args();
        args.boundaries = Some(vec![
            PlanBoundaryInput {
                target: "src/lib.rs".into(),
                role: BoundaryRole::Editable,
                reason: String::new(),
            },
            PlanBoundaryInput {
                target: "src/lib.rs".into(),
                role: BoundaryRole::Protected,
                reason: String::new(),
            },
        ]);
        assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());

        let mut args = minimal_args();
        args.evidence = Some(vec![PlanEvidenceInput {
            path: "does/not/exist.rs".into(),
            ..Default::default()
        }]);
        assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
    }

    #[test]
    fn build_hashes_existing_evidence_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
        let mut args = minimal_args();
        args.evidence = Some(vec![PlanEvidenceInput {
            path: "lib.rs".into(),
            symbol: Some("main".into()),
            claim: "entry point".into(),
            ..Default::default()
        }]);
        let a = validate_and_build(&args, dir.path(), 1, "p").unwrap();
        assert!(a.evidence[0].hash.as_deref().is_some_and(|h| h.len() == 64));
    }

    #[test]
    fn derive_todo_maps_steps_and_origin_revision() {
        let dir = tempfile::tempdir().unwrap();
        let a = validate_and_build(&minimal_args(), dir.path(), 3, "plan-test").unwrap();
        let todo = derive_todo(&a, 7);
        assert_eq!(todo.revision, 8);
        assert_eq!(todo.origin_plan_revision, Some(3));
        assert_eq!(todo.phases.len(), 1);
        let step = &todo.phases[0].steps[0];
        assert_eq!(step.id, "s1");
        assert!(step.detail.contains("Acceptance: tests pass"), "{}", step.detail);
        assert_eq!(step.evidence, vec!["cargo test".to_string()]);
        assert!(!todo.require_before_execute);
    }

    #[test]
    fn sticky_reminder_fires_once_per_interval() {
        assert!(!sticky_reminder_due(Some(10), None, 34));
        assert!(sticky_reminder_due(Some(10), None, 35));
        assert!(!sticky_reminder_due(Some(10), Some(35), 59));
        assert!(sticky_reminder_due(Some(10), Some(35), 60));
        assert!(!sticky_reminder_due(None, None, 10_000));
    }

    #[test]
    fn exploration_requires_two_distinct_representation_branches() {
        let dir = tempfile::tempdir().unwrap();
        let branch = |thesis: &str, representation: Option<&str>| PlanBranchInput {
            thesis: thesis.to_string(),
            representation: representation.map(str::to_string),
            operator: None,
            typicality: None,
        };
        let mut one = minimal_args();
        one.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
        one.steps.as_mut().unwrap()[0].branches =
            vec![branch("spatial canvas", Some("3d scene"))];
        assert!(validate_and_build(&one, dir.path(), 1, "p").is_err());
        let mut dup = minimal_args();
        dup.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
        dup.steps.as_mut().unwrap()[0].branches = vec![
            branch("spatial canvas with camera timeline", Some("3d scene")),
            branch("spatial canvas with camera timeline", Some("2d canvas")),
        ];
        assert!(validate_and_build(&dup, dir.path(), 1, "p").is_err());
        let mut ok = minimal_args();
        ok.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
        ok.steps.as_mut().unwrap()[0].branches = vec![
            branch("conventional structured slides", None),
            branch(
                "single spatial scene, camera reveals chapters",
                Some("3d scene system"),
            ),
        ];
        let built = validate_and_build(&ok, dir.path(), 1, "p").unwrap();
        assert_eq!(built.steps[0].kind, StepKind::Exploration);
        assert_eq!(built.steps[0].branches.len(), 2);
    }

    #[test]
    fn candidates_require_evidence_and_valid_branch() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = minimal_args();
        args.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
        args.steps.as_mut().unwrap()[0].branches = vec![
            PlanBranchInput {
                thesis: "alpha mechanism".into(),
                representation: Some("graph".into()),
                operator: None,
                typicality: None,
            },
            PlanBranchInput {
                thesis: "beta mechanism".into(),
                representation: None,
                operator: None,
                typicality: None,
            },
        ];
        args.candidates = Some(vec![CandidateInput {
            step_id: "s1".into(),
            branch_index: 0,
            thesis: String::new(),
            scores: None,
            verdict: Some(CandidateVerdict::Frontier),
            evidence_refs: vec![],
        }]);
        assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
        args.candidates.as_mut().unwrap()[0].evidence_refs = vec!["artifact://proto".into()];
        let built = validate_and_build(&args, dir.path(), 1, "p").unwrap();
        assert_eq!(built.candidates.len(), 1);
        assert_eq!(built.candidates[0].thesis, "alpha mechanism");
    }

    #[test]
    fn derive_todo_expands_exploration_branches() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = minimal_args();
        args.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
        args.steps.as_mut().unwrap()[0].branches = vec![
            PlanBranchInput {
                thesis: "alpha mechanism".into(),
                representation: Some("graph".into()),
                operator: Some("invert".into()),
                typicality: Some(0.4),
            },
            PlanBranchInput {
                thesis: "beta mechanism".into(),
                representation: None,
                operator: None,
                typicality: None,
            },
        ];
        let a = validate_and_build(&args, dir.path(), 2, "plan-test").unwrap();
        let todo = derive_todo(&a, 0);
        let ids: Vec<&str> = todo.phases[0].steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["s1.b1", "s1.b2"]);
        assert!(todo.phases[0].steps[0].detail.contains("Representation: graph"));
    }

    #[test]
    fn overlay_text_is_phase_specific() {
        let mut sess = PlanSession {
            phase: PlanPhase::Draft,
            ..Default::default()
        };
        assert!(phase_overlay_text(Some(&sess)).contains("plan_commit"));
        let draft = phase_overlay_text(Some(&sess));
        assert!(draft.contains("1A 2B 3A"), "{draft}");
        assert!(draft.contains("at most 5"), "{draft}");
        assert!(!draft.contains("A./B./C./D."), "{draft}");
        assert!(!draft.contains("A-D decision"), "{draft}");
        assert!(draft.contains("never a D option"), "{draft}");
        assert!(draft.contains("Findings & evidence"), "{draft}");
        assert!(draft.contains("user's language"), "{draft}");
        assert!(draft.contains("目标与成功标准"), "{draft}");
        assert!(draft.contains("ask_user_question"), "{draft}");
        sess.phase = PlanPhase::Review;
        assert!(phase_overlay_text(Some(&sess)).contains("1A 2B 3A"));
        sess.phase = PlanPhase::Discover;
        assert!(phase_overlay_text(Some(&sess)).contains("Discover"));
        let fallback = phase_overlay_text(None);
        assert!(fallback.contains("advisory"));
        assert!(fallback.contains("1A 2B 3A"));
        assert!(fallback.contains("at most 5"), "{fallback}");
        assert!(!fallback.contains("A./B./C./D."), "{fallback}");
    }

    #[test]
    fn build_rejects_over_five_decisions_and_unlocated_evidence() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
        let mut many = minimal_args();
        many.decisions = Some(
            (1..=6)
                .map(|i| PlanDecisionInput {
                    id: None,
                    text: format!("choice {i}"),
                })
                .collect(),
        );
        let err = validate_and_build(&many, dir.path(), 1, "p").unwrap_err();
        assert!(err.contains("at most 5"), "{err}");

        let mut bare = minimal_args();
        bare.evidence = Some(vec![PlanEvidenceInput {
            path: "lib.rs".into(),
            claim: "entry point".into(),
            ..Default::default()
        }]);
        assert!(validate_and_build(&bare, dir.path(), 1, "p").is_err());

        let mut no_claim = minimal_args();
        no_claim.evidence = Some(vec![PlanEvidenceInput {
            path: "lib.rs".into(),
            symbol: Some("main".into()),
            ..Default::default()
        }]);
        assert!(validate_and_build(&no_claim, dir.path(), 1, "p").is_err());
    }

    #[test]
    fn build_rejects_step_without_acceptance_or_verification() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = minimal_args();
        args.steps.as_mut().unwrap()[0].acceptance_criteria = vec![];
        assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
        let mut args = minimal_args();
        args.steps.as_mut().unwrap()[0].verification = vec!["  ".into()];
        assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
    }

    #[test]
    fn rendered_includes_evidence_decisions_risks_and_step_detail() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
        let mut args = minimal_args();
        args.success_criteria = Some(vec!["users can approve in one reply".into()]);
        args.evidence = Some(vec![PlanEvidenceInput {
            path: "lib.rs".into(),
            symbol: Some("main".into()),
            claim: "entry point".into(),
            ..Default::default()
        }]);
        args.decisions = Some(vec![PlanDecisionInput {
            id: None,
            text: "pick rollout scope".into(),
        }]);
        args.risks = Some(vec!["rollback: revert the commit".into()]);
        let a = validate_and_build(&args, dir.path(), 1, "p").unwrap();
        let text = a.rendered();
        assert!(text.contains("Success criteria:"), "{text}");
        assert!(text.contains("Evidence:"), "{text}");
        assert!(text.contains("(main)"), "{text}");
        assert!(text.contains("Acceptance: tests pass"), "{text}");
        assert!(text.contains("Verification: cargo test"), "{text}");
        assert!(text.contains("Decisions needed:"), "{text}");
        assert!(text.contains("DEC-1 pick rollout scope"), "{text}");
        assert!(text.contains("Risks & mitigations:"), "{text}");
    }

    #[test]
    fn rendered_headings_follow_goal_language() {
        let a = PlanArtifact {
            goal: "把计划标题改成本地语言".into(),
            success_criteria: vec!["看得懂".into()],
            risks: vec!["可能回退".into()],
            ..Default::default()
        };
        let text = a.rendered();
        assert!(text.contains("# 计划"), "{text}");
        assert!(text.contains("目标:"), "{text}");
        assert!(text.contains("成功标准:"), "{text}");
        assert!(text.contains("风险与规避:"), "{text}");
        assert!(!text.contains("Success criteria:"), "{text}");
        let en = PlanArtifact {
            goal: "localize plan headings".into(),
            success_criteria: vec!["readable".into()],
            ..Default::default()
        };
        let text = en.rendered();
        assert!(text.contains("# Plan"), "{text}");
        assert!(text.contains("Success criteria:"), "{text}");
    }
}
