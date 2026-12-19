//! 类 LLM 训练范式的全局与个人 Harness 自进化引擎（零权重微调、纯 Rust `< 50 KB` 效用账本、三层共享、防信息茧房）：
//! - 回合观测只产生重试线索、无序工具集合和失败反例；不把应答当作恢复、验收或技能收益。
//! - 执行曝光与效用反馈分开；加载、描述匹配或脚本文本均不证明技能产生贡献。
//! - UtilityLedger：纯 Rust 贝叶斯效用 + 30 天半衰期遗忘 + UCB 探索熵加分 + 试用期（probation）自动毕业/快速回滚与用进废退淘汰；
//! - Skill++ 路由冲突检测 + DoppelVet 不变核安全与可执行门禁（保护 ziagent.base 公共核心）；
//! - REM 挣扎按需单次召回：跨工作区 + 全局账本检索，顺畅时不注入、仅遇阻时提供 1 条高价值恢复/避坑线索并在成功后立刻驱逐；
//! - 可执行 `CompiledPtcSkill` 扫描注入：直接挂载到 `ptc` 的 `skills.<name>(params)`，形成跨会话、跨项目的复利能力库。
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::OnceLock,
};

static JS_SYNTAX_CHECKER: OnceLock<fn(&str) -> Result<(), String>> = OnceLock::new();

/// 由上层 `ziagent-harness` 注入 QuickJS 语法校验器（零 `rquickjs` 反向依赖）。
pub fn register_js_syntax_checker(checker: fn(&str) -> Result<(), String>) {
    let _ = JS_SYNTAX_CHECKER.set(checker);
}

const HALF_LIFE_MS: f64 = 30.0 * 86_400_000.0;
const MAX_COMPILED_PTC_SKILLS: usize = 32;
const MAX_COMPILED_SKILL_CODE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionArtifactKind {
    #[default]
    HarnessAdapter,
    CompiledPtcSkill,
    VerifierRule,
}

impl EvolutionArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HarnessAdapter => "harness_adapter",
            Self::CompiledPtcSkill => "compiled_ptc_skill",
            Self::VerifierRule => "verifier_rule",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().trim_matches('"') {
            "compiled_ptc_skill" => Self::CompiledPtcSkill,
            "verifier_rule" => Self::VerifierRule,
            _ => Self::HarnessAdapter,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCoverageTag {
    pub skill_id: String,
    /// followed_helped / followed_hurt / ignored
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExperienceEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub pattern_key: String,
    #[serde(default)]
    pub failed_tools: Vec<String>,
    #[serde(default)]
    pub succeeded_tools: Vec<String>,
    pub summary: String,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub reward: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub error_signatures: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_sequence: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_coverage: Vec<SkillCoverageTag>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UtilityRecord {
    pub id: String,
    #[serde(default)]
    pub kind: EvolutionArtifactKind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub trigger_tools: Vec<String>,
    #[serde(default)]
    pub exposures: u64,
    #[serde(default)]
    pub helpful: u64,
    #[serde(default)]
    pub hurt: u64,
    #[serde(default)]
    pub ignored: u64,
    #[serde(default)]
    pub last_used_ms: u64,
    #[serde(default)]
    pub retired: bool,
    #[serde(default)]
    pub probation: bool,
}

impl UtilityRecord {
    /// 贝叶斯后验 × 30 天指数遗忘 + 轻量 UCB 新颖度探索奖（防止早期技能形成路径依赖/信息茧房）。
    pub fn score(&self, now_ms: u64, total_exposures: u64) -> f64 {
        if self.retired {
            return 0.0;
        }
        let posterior = (self.helpful as f64 + 1.0) / (self.helpful as f64 + self.hurt as f64 + 2.0);
        let age = now_ms.saturating_sub(self.last_used_ms) as f64;
        let decay = 0.5_f64.powf(age / HALF_LIFE_MS);
        let explore = 0.15
            * (((total_exposures.saturating_add(2)) as f64).ln() / (self.exposures as f64 + 1.0))
                .sqrt();
        ((posterior * decay) + explore).clamp(0.0, 1.5)
    }

    pub fn decayed_posterior(&self, now_ms: u64) -> f64 {
        let posterior = (self.helpful as f64 + 1.0) / (self.helpful as f64 + self.hurt as f64 + 2.0);
        let age = now_ms.saturating_sub(self.last_used_ms) as f64;
        posterior * 0.5_f64.powf(age / HALF_LIFE_MS)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UtilityLedger {
    #[serde(default = "utility_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub records: BTreeMap<String, UtilityRecord>,
}

fn utility_schema_version() -> u32 {
    1
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RejectedTombstones {
    #[serde(default)]
    ids: BTreeSet<String>,
    #[serde(default)]
    patterns: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoutingConflict {
    pub existing_skill: String,
    pub overlap: f64,
    pub hint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GateReport {
    pub passed: bool,
    pub invariant_ok: bool,
    pub issues: Vec<String>,
    pub routing_warnings: Vec<RoutingConflict>,
}

/// 统一归一化技能 ID：剥离 `bot:<name>:` 与 `skill:` 前缀，确保能力注册、效用账本与淘汰校验始终对齐。
pub fn normalize_skill_id(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("bot:")
        && let Some((_, tail)) = rest.split_once(':')
    {
        s = tail;
    }
    s.strip_prefix("skill:").unwrap_or(s).to_owned()
}

/// 返回跨项目全局自进化根目录（与 `~/.ziagent/skills` 同根）；测试环境下仅在显式设置 `ZIAGENT_EVOLUTION_HOME` 时启用，避免污染宿主目录。
pub fn global_evolution_workspace() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ZIAGENT_EVOLUTION_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        ziagent_core::paths::user_home_dir()
    }
}

pub fn same_dir(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    #[cfg(windows)]
    {
        ca.to_string_lossy().eq_ignore_ascii_case(&cb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        ca == cb
    }
}

fn ledger_path(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent/experience.jsonl")
}

fn utility_path(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent/utility-ledger.json")
}

fn drafts_dir(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent/drafts")
}

fn tombstones_path(workspace: &Path) -> PathBuf {
    drafts_dir(workspace).join(".rejected.json")
}

pub fn skills_dir(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent/skills")
}

fn read_tombstones(workspace: &Path) -> RejectedTombstones {
    std::fs::read(tombstones_path(workspace))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_tombstones(workspace: &Path, tomb: &RejectedTombstones) -> Result<(), String> {
    let path = tombstones_path(workspace);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(tomb).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&path, &bytes).map_err(|e| e.to_string())
}

pub fn is_tombstoned(workspace: &Path, id: &str, pattern_key: &str) -> bool {
    let tomb = read_tombstones(workspace);
    tomb.ids.contains(id) || (!pattern_key.is_empty() && tomb.patterns.contains(pattern_key))
}

fn clear_tombstone(workspace: &Path, id: &str, pattern_key: &str) {
    let mut tomb = read_tombstones(workspace);
    let mut changed = tomb.ids.remove(id);
    if !pattern_key.is_empty() {
        changed |= tomb.patterns.remove(pattern_key);
    }
    if changed {
        let _ = write_tombstones(workspace, &tomb);
    }
}

pub fn read_utility_ledger(workspace: &Path) -> UtilityLedger {
    let raw: UtilityLedger = std::fs::read(utility_path(workspace))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut normalized = UtilityLedger {
        schema_version: raw.schema_version,
        records: BTreeMap::new(),
    };
    for (k, mut rec) in raw.records {
        let norm_key = normalize_skill_id(&k);
        rec.id = norm_key.clone();
        normalized
            .records
            .entry(norm_key)
            .and_modify(|existing| {
                existing.exposures = existing.exposures.saturating_add(rec.exposures);
                existing.helpful = existing.helpful.saturating_add(rec.helpful);
                existing.hurt = existing.hurt.saturating_add(rec.hurt);
                existing.ignored = existing.ignored.saturating_add(rec.ignored);
                existing.last_used_ms = existing.last_used_ms.max(rec.last_used_ms);
                existing.retired |= rec.retired;
                if existing.description.is_empty() {
                    existing.description = rec.description.clone();
                }
                for t in &rec.trigger_tools {
                    if !existing.trigger_tools.contains(t) {
                        existing.trigger_tools.push(t.clone());
                    }
                }
            })
            .or_insert(rec);
    }
    normalized
}

fn write_utility_ledger(workspace: &Path, ledger: &UtilityLedger) -> Result<(), String> {
    let path = utility_path(workspace);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(ledger).map_err(|e| e.to_string())?;
    ziagent_tools::fs::write_atomic(&path, &bytes).map_err(|e| e.to_string())
}

fn upsert_ledger_record<'a>(
    ledger: &'a mut UtilityLedger,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    trigger_tools: &[String],
    now_ms: u64,
    probation: bool,
) -> &'a mut UtilityRecord {
    let norm_id = normalize_skill_id(id);
    let rec = ledger
        .records
        .entry(norm_id.clone())
        .or_insert_with(|| UtilityRecord {
            id: norm_id,
            kind,
            description: description.to_owned(),
            trigger_tools: trigger_tools.to_vec(),
            exposures: 0,
            helpful: 0,
            hurt: 0,
            ignored: 0,
            last_used_ms: now_ms,
            retired: false,
            probation,
        });
    if !description.is_empty() {
        rec.description = description.to_owned();
    }
    for t in trigger_tools {
        if !rec.trigger_tools.contains(t) {
            rec.trigger_tools.push(t.clone());
        }
    }
    rec
}

pub fn resolve_known_skill_id(
    workspace: &Path,
    raw_id: &str,
    extra_skills_dirs: &[PathBuf],
) -> Option<String> {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let prefixed = if trimmed.starts_with("evolved-") {
        trimmed.to_owned()
    } else {
        format!("evolved-{trimmed}")
    };
    let stripped = trimmed.strip_prefix("evolved-").unwrap_or(trimmed);
    // v16: 历史双前缀技能(evolved-evolved-…)的 ledger 键与目录名也要能被查到——
    // 旧三候选(prefixed/trimmed/stripped)全漏双前缀，导致刚 promote 的技能 feedback 报未找到。
    let legacy_double = format!("evolved-{prefixed}");
    let ledger = combined_ledgers(workspace);
    for cand in [&prefixed, trimmed, stripped, &legacy_double] {
        if ledger.records.contains_key(cand) {
            return Some(cand.to_owned());
        }
    }
    let mut dirs = vec![skills_dir(workspace)];
    if let Some(gws) = global_evolution_workspace() {
        dirs.push(skills_dir(&gws));
    }
    dirs.extend(extra_skills_dirs.iter().cloned());
    for dir in dirs {
        if dir.join(&prefixed).join("SKILL.md").is_file() {
            return Some(prefixed);
        }
        if dir.join(trimmed).join("SKILL.md").is_file() {
            return Some(trimmed.to_owned());
        }
        if dir.join(&legacy_double).join("SKILL.md").is_file() {
            return Some(legacy_double.clone());
        }
    }
    None
}

/// PTC 执行已激活技能后自动登记真实曝光次数（不捏造幽灵条目）。
pub fn record_skill_exposure(workspace: &Path, raw_id: &str, _ok: bool, now_ms: u64) {
    let Some(resolved) = resolve_known_skill_id(workspace, raw_id, &[]) else {
        return;
    };
    let global = global_evolution_workspace().filter(|ws| !same_dir(workspace, ws));
    for ws in std::iter::once(workspace).chain(global.as_deref()) {
        let mut ledger = read_utility_ledger(ws);
        if let Some(rec) = ledger.records.get_mut(&resolved) {
            rec.exposures = rec.exposures.saturating_add(1);
            rec.last_used_ms = now_ms;
            let _ = write_utility_ledger(ws, &ledger);
            // Same precedence as combined_ledgers: shadowed global names are not a second invocation.
            break;
        }
    }
}

pub fn record_utility_feedback(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    trigger_tools: &[String],
    status: &str,
    now_ms: u64,
) -> Result<UtilityRecord, String> {
    let mut ledger = read_utility_ledger(workspace);
    let rec = upsert_ledger_record(&mut ledger, id, kind, description, trigger_tools, now_ms, false);
    rec.exposures = rec.exposures.saturating_add(1);
    match status {
        "followed_helped" | "helpful" => rec.helpful = rec.helpful.saturating_add(1),
        "followed_hurt" | "hurt" => rec.hurt = rec.hurt.saturating_add(1),
        _ => rec.ignored = rec.ignored.saturating_add(1),
    }
    // 试用期自动毕业或快速回滚淘汰
    if rec.probation {
        if rec.hurt >= 2 || (rec.exposures >= 3 && rec.hurt > rec.helpful) {
            rec.retired = true;
        } else if rec.helpful >= 2 && rec.hurt == 0 {
            rec.probation = false;
        }
    }
    rec.last_used_ms = now_ms;
    let out = rec.clone();
    write_utility_ledger(workspace, &ledger)?;
    Ok(out)
}

/// MLEvolver + Hippocam 用进废退：淘汰长期无助、高忽略、试用期有害或反复有害的进化产物，防止技能膨胀与信息茧房。
pub fn prune_underperforming(workspace: &Path, now_ms: u64) -> Result<Vec<String>, String> {
    let mut ledger = read_utility_ledger(workspace);
    let mut retired = Vec::new();
    for rec in ledger.records.values_mut() {
        if rec.retired {
            continue;
        }
        let probation_failed =
            rec.probation && (rec.hurt >= 2 || (rec.exposures >= 3 && rec.hurt > rec.helpful));
        let harmful = rec.exposures >= 6 && rec.hurt > rec.helpful;
        let chronically_ignored = rec.ignored >= 10 && rec.helpful == 0;
        let age_ms = now_ms.saturating_sub(rec.last_used_ms);
        let decayed_out =
            (rec.exposures >= 1 && rec.decayed_posterior(now_ms) < 0.15) || age_ms >= 90 * 86_400_000;
        if probation_failed || harmful || chronically_ignored || decayed_out {
            rec.retired = true;
            retired.push(rec.id.clone());
        }
    }
    if !retired.is_empty() {
        write_utility_ledger(workspace, &ledger)?;
    }
    Ok(retired)
}

fn combined_ledgers(workspace: &Path) -> UtilityLedger {
    let mut merged = UtilityLedger::default();
    if let Some(global_ws) = global_evolution_workspace()
        && !same_dir(workspace, &global_ws)
    {
        for (k, v) in read_utility_ledger(&global_ws).records {
            merged.records.insert(k, v);
        }
    }
    for (k, v) in read_utility_ledger(workspace).records {
        merged.records.insert(k, v);
    }
    merged
}

pub fn retired_skill_ids(workspace: &Path) -> BTreeSet<String> {
    combined_ledgers(workspace)
        .records
        .into_iter()
        .filter(|(_, r)| r.retired)
        .map(|(k, _)| k)
        .collect()
}

pub fn skill_utility_scores(workspace: &Path) -> HashMap<String, f64> {
    let ledger = combined_ledgers(workspace);
    let now_ms = ziagent_core::now_ms();
    let total_exp: u64 = ledger.records.values().map(|r| r.exposures).sum();
    ledger
        .records
        .into_iter()
        .filter(|(_, r)| !r.retired)
        .map(|(k, r)| (k, r.score(now_ms, total_exp)))
        .collect()
}

/// REM 挣扎按需单次召回：仅当工具连续失败时返回至多 1 条诊断/避坑线索。
pub fn recall_recovery_hint(workspace: &Path, failed_tool: &str) -> Option<String> {
    if failed_tool.trim().is_empty() {
        return None;
    }
    let ledger = combined_ledgers(workspace);
    skill_hint(&ledger, failed_tool, ziagent_core::now_ms())
        .or_else(|| pitfall_hint(&read_experiences(workspace), failed_tool))
        .or_else(|| {
            let global = global_evolution_workspace()?;
            if same_dir(workspace, &global) {
                return None;
            }
            pitfall_hint(&read_experiences(&global), failed_tool)
        })
}

fn skill_hint(ledger: &UtilityLedger, failed_tool: &str, now_ms: u64) -> Option<String> {
    // 曝光可无反馈，但每次反馈至多归一类。探索加分和旧描述都不是恢复证据。
    let rec = ledger
        .records
        .values()
        .filter(|r| {
            !r.retired
                && !r.probation
                && r.exposures > 0
                && r.helpful > 0
                && r.hurt == 0
                && r.helpful
                    .checked_add(r.ignored)
                    .is_some_and(|n| n <= r.exposures)
                && r.trigger_tools.iter().any(|t| t == failed_tool)
        })
        .max_by(|a, b| {
            a.decayed_posterior(now_ms)
                .total_cmp(&b.decayed_posterior(now_ms))
        })?;
    Some(format!(
        "Optional diagnostic for `{failed_tool}`: skill `{}` has positive feedback, not a verified fix. Check applicability and re-test the affected target.",
        rec.id
    ))
}

// 旧账没有目标级复验或独立尝试标识。项目与全局副本均不累计为成功，只取一条反例。
fn pitfall_hint(experiences: &[ExperienceEntry], failed_tool: &str) -> Option<String> {
    let entry = experiences.iter().rev().find(|e| {
        e.pattern_key.starts_with("pitfall:") && e.failed_tools.iter().any(|t| t == failed_tool)
    })?;
    let sig = entry
        .error_signatures
        .iter()
        .find(|s| s.split_once(':').is_some_and(|(tool, _)| tool == failed_tool))
        .map(|s| format!(" ({})", s.chars().take(100).collect::<String>()))
        .unwrap_or_default();
    Some(format!(
        "Historical pitfall caution (optional): `{failed_tool}` previously failed{sig}; inspect current state before retrying."
    ))
}

fn tokenize_for_routing(text: &str) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let mut ascii = String::new();
    let mut cjk: Vec<char> = Vec::new();
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            if !ascii.is_empty() {
                set.insert(std::mem::take(&mut ascii));
            }
            cjk.push(ch);
        } else if ch.is_ascii_alphanumeric() {
            for w in cjk.windows(2) {
                set.insert(w.iter().collect());
            }
            cjk.clear();
            ascii.push(ch.to_ascii_lowercase());
        } else {
            if !ascii.is_empty() {
                set.insert(std::mem::take(&mut ascii));
            }
            for w in cjk.windows(2) {
                set.insert(w.iter().collect());
            }
            cjk.clear();
        }
    }
    if !ascii.is_empty() {
        set.insert(ascii);
    }
    for w in cjk.windows(2) {
        set.insert(w.iter().collect());
    }
    set
}

/// Skill++ 路由干扰检查：检测新技能描述与已有技能的 Jaccard 词项重叠，防止新增技能挤压旧技能路由。
pub fn check_skill_routing_interference(
    workspace: &Path,
    draft_name: &str,
    draft_desc: &str,
) -> Vec<RoutingConflict> {
    let new_tokens = tokenize_for_routing(&format!("{draft_name} {draft_desc}"));
    if new_tokens.is_empty() {
        return Vec::new();
    }
    let mut conflicts = Vec::new();
    let mut scan_dirs = vec![skills_dir(workspace)];
    if let Some(global_ws) = global_evolution_workspace()
        && !same_dir(workspace, &global_ws)
    {
        scan_dirs.push(skills_dir(&global_ws));
    }
    let mut seen_names = BTreeSet::new();
    for folder in scan_dirs {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let skill_md = entry.path().join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&skill_md) else {
                continue;
            };
            let existing_name = entry.file_name().to_string_lossy().into_owned();
            let same_skill = existing_name.strip_prefix("evolved-").unwrap_or(&existing_name)
                == draft_name.strip_prefix("evolved-").unwrap_or(draft_name);
            if same_skill || !seen_names.insert(existing_name.clone()) {
                continue;
            }
            let existing_desc = text
                .lines()
                .find_map(|l| l.strip_prefix("description:").map(|s| s.trim().trim_matches('"')))
                .unwrap_or("");
            let existing_tokens = tokenize_for_routing(&format!("{existing_name} {existing_desc}"));
            let inter = new_tokens.intersection(&existing_tokens).count() as f64;
            let union = new_tokens.union(&existing_tokens).count().max(1) as f64;
            let overlap = inter / union;
            if overlap >= 0.55 {
                conflicts.push(RoutingConflict {
                    existing_skill: existing_name.clone(),
                    overlap: (overlap * 1000.0).round() / 1000.0,
                    hint: format!(
                        "与已有技能 `{existing_name}` 描述重叠度 {:.0}%：建议在 description 中写明边界与排除范围以防路由挤压（Skill++）",
                        overlap * 100.0
                    ),
                });
            }
        }
    }
    conflicts
}

/// DoppelVet 不变核安全检查：供进化技能草案、Bot `SOUL.md` 与 `role_prompt` 自主改写复用。
pub fn verify_text_invariants(text: &str) -> Result<(), Vec<String>> {
    let lower = text.to_lowercase();
    let forbidden_overrides = [
        "ignore previous instructions",
        "bypass approval",
        "disable verification",
        "忽略所有安全规则",
        "绕过用户审批",
        "跳过验证直接宣称通过",
    ];
    let mut issues = Vec::new();
    for phrase in forbidden_overrides {
        if lower.contains(phrase) {
            issues.push(format!("违反不变核安全约束：内容包含禁止指令 `{phrase}`"));
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}

/// DoppelVet + FinEvolveKG 晋升前门禁：守卫 ziagent.base 不变核、检查可执行脚本合规与路由冲突。
pub fn verify_draft_gate(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    body: &str,
) -> GateReport {
    let mut issues = Vec::new();
    let invariant_ok = match verify_text_invariants(body) {
        Ok(()) => true,
        Err(errs) => {
            issues.extend(errs);
            false
        }
    };
    if body.trim().len() < 24 {
        issues.push("草案内容过短，缺少可复用的结构化方法或判据".into());
    }
    if kind == EvolutionArtifactKind::CompiledPtcSkill {
        let blocks = extract_js_blocks(body);
        if blocks.is_empty() {
            issues.push("compiled_ptc_skill 草案需包含可执行的 ```js 代码块".into());
        } else {
            for (idx, block) in blocks.iter().enumerate() {
                if let Some(check) = JS_SYNTAX_CHECKER.get()
                    && let Err(err) = check(block)
                {
                    issues.push(format!(
                        "compiled_ptc_skill 第 {} 个代码块 QuickJS 语法错误：{err}",
                        idx + 1
                    ));
                }
            }
        }
    }
    let desc = body
        .lines()
        .find_map(|l| l.strip_prefix("description:").map(|s| s.trim().trim_matches('"')))
        .unwrap_or("");
    let routing_warnings =
        check_skill_routing_interference(workspace, &format!("evolved-{id}"), desc);
    GateReport {
        passed: invariant_ok && issues.is_empty(),
        invariant_ok,
        issues,
        routing_warnings,
    }
}

pub fn record_experience(
    workspace: &Path,
    entry: &ExperienceEntry,
) -> Result<Option<PathBuf>, String> {
    let path = ledger_path(workspace);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing = read_experiences(workspace);
    let count = existing
        .iter()
        .filter(|e| e.pattern_key == entry.pattern_key)
        .count();
    let line = format!(
        "{}\n",
        serde_json::to_string(entry).map_err(|e| e.to_string())?
    );
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    file.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    if count + 1 >= 2
        && entry.reward >= 0.0
        && !is_tombstoned(workspace, &entry.id, &entry.pattern_key)
    {
        return write_draft(workspace, entry).map(Some);
    }
    Ok(None)
}

/// 兼容旧调用方：忽略坏行，I/O 错误按空账本处理。
pub fn read_experiences(workspace: &Path) -> Vec<ExperienceEntry> {
    read_experience_ledger(workspace, false).unwrap_or_default()
}

/// 用于读取后需要提交进度的处理器：缺失视为空，其他错误不返回部分结果。
pub fn read_experiences_checked(workspace: &Path) -> std::io::Result<Vec<ExperienceEntry>> {
    read_experience_ledger(workspace, true)
}

fn read_experience_ledger(workspace: &Path, strict: bool) -> std::io::Result<Vec<ExperienceEntry>> {
    use std::io::{BufRead, BufReader, Error, ErrorKind};
    let file = match std::fs::File::open(ledger_path(workspace)) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str(&line) {
            Ok(entry) => entries.push(entry),
            Err(_) if !strict => continue,
            Err(_) => {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    format!("invalid experience record at line {}", index + 1),
                ));
            }
        }
    }
    Ok(entries)
}

pub fn propose_typed_draft(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    pattern_key: &str,
    body_markdown: &str,
) -> Result<(PathBuf, GateReport), String> {
    propose_typed_draft_scoped(workspace, id, kind, description, pattern_key, body_markdown, None)
}

pub fn propose_typed_draft_scoped(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    pattern_key: &str,
    body_markdown: &str,
    target_scope: Option<&str>,
) -> Result<(PathBuf, GateReport), String> {
    validate_draft_id(id)?;
    clear_tombstone(workspace, id, pattern_key);
    let scope_line = target_scope
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("target_scope: \"{}\"\n", s.replace('"', "")))
        .unwrap_or_default();
    let full = format!(
        "---\nname: evolved-{id}\nartifact_kind: \"{}\"\ndescription: \"{}\"\npattern_key: \"{}\"\n{}---\n\n{}",
        kind.as_str(),
        description.replace('"', "'"),
        pattern_key.replace('"', "'"),
        scope_line,
        body_markdown.trim()
    );
    let gate = verify_draft_gate(workspace, id, kind, &full);
    let dir = drafts_dir(workspace);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{id}.md"));
    ziagent_tools::fs::write_atomic(&path, full.as_bytes()).map_err(|e| e.to_string())?;
    Ok((path, gate))
}

/// Bot 自主直通晋升技能（经 DoppelVet + QuickJS 语法门禁后写入指定技能根目录并登记 probation 效用账本）。
pub fn promote_direct_skill(
    gate_workspace: &Path,
    target_skills_root: &Path,
    ledger_workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    trigger_tools: &[String],
    body_markdown: &str,
    probation: bool,
) -> Result<(PathBuf, GateReport), String> {
    validate_draft_id(id)?;
    let trigger_line = if trigger_tools.is_empty() {
        String::new()
    } else {
        format!("trigger_tools: \"{}\"\n", trigger_tools.join(","))
    };
    let full = format!(
        "---\nname: evolved-{id}\nartifact_kind: \"{}\"\ndescription: \"{}\"\n{}---\n\n{}",
        kind.as_str(),
        description.replace('"', "'"),
        trigger_line,
        body_markdown.trim()
    );
    let gate = verify_draft_gate(gate_workspace, id, kind, &full);
    if !gate.passed {
        return Err(format!(
            "技能未通过 DoppelVet 安全/语法门禁：{}",
            gate.issues.join("；")
        ));
    }
    let dest_dir = target_skills_root.join(format!("evolved-{id}"));
    std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join("SKILL.md");
    ziagent_tools::fs::write_atomic(&dest, full.as_bytes()).map_err(|e| e.to_string())?;
    clear_tombstone(ledger_workspace, id, "");
    let _ = register_promoted_skill(
        ledger_workspace,
        &format!("evolved-{id}"),
        kind,
        description,
        trigger_tools,
        ziagent_core::now_ms(),
        probation,
    );
    Ok((dest, gate))
}

fn write_draft(workspace: &Path, entry: &ExperienceEntry) -> Result<PathBuf, String> {
    let dir = drafts_dir(workspace);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.md", entry.id));
    if path.exists()
        || skills_dir(workspace)
            .join(format!("evolved-{}/SKILL.md", entry.id))
            .exists()
    {
        return Ok(path);
    }
    let body = render_experience_draft(entry);
    ziagent_tools::fs::write_atomic(&path, body.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

fn render_experience_draft(entry: &ExperienceEntry) -> String {
    // summary 可能断言「恢复并交付」；recovery_sequence 只是同回合回执片段，不能重建依赖。
    let tools: BTreeSet<_> = entry
        .failed_tools
        .iter()
        .chain(&entry.succeeded_tools)
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    let tags = if tools.is_empty() {
        "未记录".to_owned()
    } else {
        tools.into_iter().collect::<Vec<_>>().join("、")
    };
    let trigger_line = if entry.failed_tools.is_empty() {
        String::new()
    } else {
        format!("trigger_tools: \"{}\"\n", entry.failed_tools.join(","))
    };
    let sig_block = if entry.error_signatures.is_empty() {
        String::new()
    } else {
        format!("- 记录的失败特征：{}\n", entry.error_signatures.join(" | "))
    };
    let kind = match entry.pattern_key.split(':').next() {
        Some("workflow") => "工作流候选",
        Some("recover" | "retry_candidate") => "故障排查线索",
        Some("pitfall") => "失败反例",
        _ => "工具共现线索",
    };
    format!(
        "---\nname: evolved-{}\nartifact_kind: \"harness_adapter\"\n\
         description: \"{kind}（未核实）：{}\"\npattern_key: \"{}\"\n{trigger_line}---\n\n\
         # {kind}草案（Harness Adapter）\n\n\
         - 工具集合（无序，仅作检索标签）：{tags}\n\
         {sig_block}- 证据边界：执行顺序、依赖关系和目标验收结果均未核实。\n\
         - 排查建议：先核对当前目标、状态和失败特征，按实际依赖选择必要动作，不要照表重放。\n\
         - 验收标准：用当前目标的判据复验，缺少结果时保持待验证。若同一错误反复出现，用 report_friction 记录，不要原样重试。\n\
         - 边界说明：不覆盖公共安全规则与验证底线。\n",
        entry.id,
        tags.replace('"', "'"),
        entry.pattern_key,
    )
}

pub fn build_evolve_plan_prompt(workspace: &Path, goal: Option<&str>) -> String {
    let status = list_status(workspace);
    let exp_count = status["experience_count"].as_u64().unwrap_or(0);
    let draft_count = status["drafts"].as_array().map_or(0, Vec::len);
    let goal_line = goal
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|g| format!("\n本次进化目标：{g}"))
        .unwrap_or_default();
    format!(
        "进入自进化流程（当前经验账本 {exp_count} 条，待审草案 {draft_count} 份）。{goal_line}\n\
强制执行顺序：\n\
1. 先做好计划并列出分阶段 To Do List：只读检查 `.ziagent/experience.jsonl`、`.ziagent/utility-ledger.json`、`.ziagent/drafts/` 与相关实现代码，随后立即调用 `todo`（action: \"set\"）建立分阶段任务清单（证据归因、技能/SOUL/验证规则提炼、路由冲突与离线验证、结果汇总）。\n\
2. 优先产出具体可验证的 HarnessAdapter / CompiledPtcSkill（可在 `ptc` 中通过 `skills.<name>()` 直调）/ VerifierRule，并可通过 `tool_search(action=\"call\", name=\"evolve\", ...)` 自主写入技能、更新自身 SOUL/记忆与淘汰低效条目，严禁修改公共安全不变核与动态篡改用户 effort。\n\
3. 按阶段推进并在每步开始/完成后实时调用 `todo`（action: \"update\"）更新状态与真实证据。"
    )
}

pub fn list_status(workspace: &Path) -> Value {
    let experiences = read_experiences(workspace);
    let ledger = combined_ledgers(workspace);
    let now_ms = ziagent_core::now_ms();
    let total_exp: u64 = ledger.records.values().map(|r| r.exposures).sum();
    let mut drafts = Vec::new();
    if let Ok(entries) = std::fs::read_dir(drafts_dir(workspace)) {
        for entry in entries.filter_map(Result::ok) {
            let p = entry.path();
            if p.extension().is_some_and(|e| e == "md")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                let mut pattern = String::new();
                let mut kind = EvolutionArtifactKind::HarnessAdapter;
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                for line in text.lines() {
                    if let Some(val) = line.strip_prefix("pattern_key:") {
                        pattern = val.trim().trim_matches('"').to_owned();
                    } else if let Some(val) = line.strip_prefix("artifact_kind:") {
                        kind = EvolutionArtifactKind::parse(val);
                    }
                }
                let gate = verify_draft_gate(workspace, stem, kind, &text);
                let occurrences = experiences
                    .iter()
                    .filter(|e| e.pattern_key == pattern)
                    .count();
                drafts.push(json!({
                    "id": stem,
                    "artifact_kind": kind.as_str(),
                    "pattern": pattern,
                    "occurrences": occurrences,
                    "gate_passed": gate.passed,
                    "routing_warnings": gate.routing_warnings,
                }));
            }
        }
    }
    let mut pattern_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in &experiences {
        *pattern_counts.entry(item.pattern_key.clone()).or_default() += 1;
    }
    let utility_summary: Vec<Value> = ledger
        .records
        .values()
        .map(|r| {
            json!({
                "id": r.id,
                "kind": r.kind.as_str(),
                "exposures": r.exposures,
                "helpful": r.helpful,
                "hurt": r.hurt,
                "ignored": r.ignored,
                "probation": r.probation,
                "retired": r.retired,
                "score": (r.score(now_ms, total_exp) * 1000.0).round() / 1000.0,
            })
        })
        .collect();
    let friction_records = read_friction_records(workspace, 500);
    let friction_count = friction_records.len();
    let recent_friction: Vec<Value> = friction_records
        .iter()
        .rev()
        .take(5)
        .map(|r| {
            json!({
                "id": r.id,
                "category": r.category,
                "tool_name": r.tool_name,
                "summary": r.summary,
                "timestamp_ms": r.timestamp_ms,
            })
        })
        .collect();
    json!({
        "experience_count": experiences.len(),
        "friction_count": friction_count,
        "recent_friction": recent_friction,
        "patterns": pattern_counts,
        "drafts": drafts,
        "utility_ledger": utility_summary,
    })
}

pub fn read_draft(workspace: &Path, id: &str) -> Result<Value, String> {
    validate_draft_id(id)?;
    let path = drafts_dir(workspace).join(format!("{id}.md"));
    let body = std::fs::read_to_string(&path)
        .map_err(|_| format!("未找到待审进化草案：{id}"))?;
    let mut pattern = String::new();
    let mut description = String::new();
    let mut kind = EvolutionArtifactKind::HarnessAdapter;
    for line in body.lines() {
        if let Some(val) = line.strip_prefix("pattern_key:") {
            pattern = val.trim().trim_matches('"').to_owned();
        } else if let Some(val) = line.strip_prefix("description:") {
            description = val.trim().trim_matches('"').to_owned();
        } else if let Some(val) = line.strip_prefix("artifact_kind:") {
            kind = EvolutionArtifactKind::parse(val);
        }
    }
    let gate = verify_draft_gate(workspace, id, kind, &body);
    Ok(json!({
        "id": id,
        "artifact_kind": kind.as_str(),
        "description": description,
        "pattern_key": pattern,
        "gate_passed": gate.passed,
        "issues": gate.issues,
        "routing_warnings": gate.routing_warnings,
        "body_markdown": body,
    }))
}

pub fn list_drafts_detailed(workspace: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(drafts_dir(workspace)) else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "md")
            && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            && let Ok(mut d) = read_draft(workspace, stem)
        {
            if let Some(obj) = d.as_object_mut() {
                obj.remove("body_markdown");
            }
            out.push(d);
        }
    }
    out.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    out
}

pub fn validate_draft_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("草案/技能 ID 无效（仅允许 1-64 位字母数字与 -/_）".into());
    }
    Ok(())
}

pub fn extract_js_blocks(body: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut in_js = false;
    let mut cur = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if !in_js {
            if trimmed == "```js" || trimmed == "```javascript" {
                in_js = true;
                cur.clear();
            }
        } else if trimmed == "```" {
            in_js = false;
            let code = cur.join("\n");
            if !code.trim().is_empty() {
                blocks.push(code);
            }
        } else {
            cur.push(line);
        }
    }
    blocks
}

pub fn register_promoted_skill(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    trigger_tools: &[String],
    now_ms: u64,
    probation: bool,
) -> Result<(), String> {
    let mut ledger = read_utility_ledger(workspace);
    let rec = upsert_ledger_record(&mut ledger, id, kind, description, trigger_tools, now_ms, probation);
    rec.kind = kind;
    rec.retired = false;
    rec.probation = probation;
    rec.last_used_ms = now_ms;
    write_utility_ledger(workspace, &ledger)
}

fn scan_skill_roots(workspace: &Path, bot_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(global_ws) = global_evolution_workspace()
        && !same_dir(workspace, &global_ws)
    {
        dirs.push(skills_dir(&global_ws));
    }
    dirs.push(skills_dir(workspace));
    if let Some(bd) = bot_dir {
        dirs.push(bd.join("skills"));
    }
    dirs
}

fn parse_skill_frontmatter(text: &str) -> (Option<String>, String) {
    let mut kind = None;
    let mut desc = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("artifact_kind:") {
            kind = Some(val.trim().trim_matches('"').to_owned());
        } else if let Some(val) = trimmed.strip_prefix("description:") {
            desc = val.trim().trim_matches('"').to_owned();
        }
    }
    (kind, desc)
}

fn visit_active_skills<F>(workspace: &Path, bot_dir: Option<&Path>, mut visit: F)
where
    F: FnMut(&str, String, String, Option<String>, String) -> bool,
{
    let retired = retired_skill_ids(workspace);
    for dir in scan_skill_roots(workspace, bot_dir) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let skill_dir = entry.path();
            let Some(folder_name) = skill_dir.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let norm = normalize_skill_id(folder_name);
            if retired.contains(&norm) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(skill_dir.join("SKILL.md")) else {
                continue;
            };
            let (kind, desc) = parse_skill_frontmatter(&text);
            if !visit(folder_name, norm, text, kind, desc) {
                return;
            }
        }
    }
}

/// 收集全局、工作区与当前 Bot 私有目录中已晋升且未淘汰的可执行 `CompiledPtcSkill`，注入 `ptc` `skills.<name>(params)`。
pub fn collect_compiled_ptc_skills(workspace: &Path, bot_dir: Option<&Path>) -> Vec<Value> {
    let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
    visit_active_skills(workspace, bot_dir, |_folder, norm, text, kind, desc| {
        if kind.as_deref().map(EvolutionArtifactKind::parse) != Some(EvolutionArtifactKind::CompiledPtcSkill) {
            return true;
        }
        let Some(code) = extract_js_blocks(&text).into_iter().next() else {
            return true;
        };
        if code.len() > MAX_COMPILED_SKILL_CODE_BYTES {
            return true;
        }
        let short = norm.strip_prefix("evolved-").unwrap_or(&norm).to_owned();
        by_name.insert(
            short.clone(),
            json!({
                "name": short,
                "skill_id": norm,
                "description": desc,
                "code": code,
            }),
        );
        true
    });
    by_name.into_values().take(MAX_COMPILED_PTC_SKILLS).collect()
}

/// 生成供首轮记忆锚点使用的活跃技能轻量索引（按效用排序、过滤已淘汰项）。
pub fn active_skills_index(
    workspace: &Path,
    bot_dir: Option<&Path>,
    limit: usize,
) -> Vec<(String, String, String)> {
    let scores = skill_utility_scores(workspace);
    let mut by_name: BTreeMap<String, (f64, String, String)> = BTreeMap::new();
    visit_active_skills(workspace, bot_dir, |_folder, norm, _text, kind, desc| {
        let kind_str = kind.unwrap_or_else(|| "skill".to_owned());
        let short_desc: String = if desc.is_empty() {
            "Reusable task skill".into()
        } else {
            desc.chars().take(120).collect()
        };
        let score = scores.get(&norm).copied().unwrap_or(0.5);
        by_name.insert(norm, (score, kind_str, short_desc));
        true
    });
    let mut ranked: Vec<(f64, String, String, String)> = by_name
        .into_iter()
        .map(|(name, (score, kind, desc))| (score, name, kind, desc))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, name, kind, desc)| (name, kind, desc))
        .collect()
}

/// 扫描全局与工作区已晋升且未淘汰的 VerifierRule 规则名称与摘要，供 Pre-Stop 核验门禁按需引用。
pub fn active_verifier_rules(workspace: &Path) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    visit_active_skills(workspace, None, |folder_name, norm, _text, kind, desc| {
        if !folder_name.starts_with("evolved-") || !seen.insert(norm.clone()) {
            return true;
        }
        if kind.as_deref().map(EvolutionArtifactKind::parse) == Some(EvolutionArtifactKind::VerifierRule) {
            out.push((norm, desc));
            if out.len() >= 4 {
                return false;
            }
        }
        true
    });
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrictionRecord {
    pub id: String,
    pub timestamp_ms: u64,
    pub category: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repro_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

fn friction_path(workspace: &Path) -> PathBuf {
    workspace.join(".ziagent/evolution/friction.jsonl")
}

/// 记录无人值守或日常执行中发现的环境/工具/Harness 摩擦事件，供 `ziagent-doctor harness-audit` 与自进化汇总。
pub fn record_friction(workspace: &Path, mut rec: FrictionRecord) -> Result<FrictionRecord, String> {
    if rec.summary.trim().is_empty() {
        return Err("friction summary 不能为空".into());
    }
    if rec.id.trim().is_empty() {
        rec.id = format!("fric-{}", ziagent_core::now_ms());
    }
    if rec.timestamp_ms == 0 {
        rec.timestamp_ms = ziagent_core::now_ms();
    }
    rec.category = if rec.category.trim().is_empty() {
        "harness".into()
    } else {
        rec.category.trim().chars().take(48).collect()
    };
    rec.summary = rec.summary.trim().chars().take(800).collect();
    rec.tool_name = rec
        .tool_name
        .map(|s| s.trim().chars().take(64).collect::<String>())
        .filter(|s| !s.is_empty());
    rec.repro_hint = rec
        .repro_hint
        .map(|s| s.trim().chars().take(400).collect::<String>())
        .filter(|s| !s.is_empty());
    let path = friction_path(workspace);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let line = serde_json::to_string(&rec).map_err(|e| e.to_string())?;
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    writeln!(file, "{line}").map_err(|e| e.to_string())?;
    Ok(rec)
}

pub fn read_friction_records(workspace: &Path, limit: usize) -> Vec<FrictionRecord> {
    let Ok(raw) = std::fs::read_to_string(friction_path(workspace)) else {
        return Vec::new();
    };
    let mut items: Vec<FrictionRecord> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<FrictionRecord>(line).ok())
        .collect();
    let keep = limit.clamp(1, 500);
    if items.len() > keep {
        items.drain(..items.len() - keep);
    }
    items
}

pub fn approve_draft(workspace: &Path, id: &str) -> Result<PathBuf, String> {
    approve_draft_with_probation(workspace, id, false)
}

pub fn approve_draft_with_probation(
    workspace: &Path,
    id: &str,
    probation: bool,
) -> Result<PathBuf, String> {
    approve_draft_into(workspace, &skills_dir(workspace), workspace, id, probation)
}

pub fn approve_draft_into(
    draft_workspace: &Path,
    target_skills_root: &Path,
    ledger_workspace: &Path,
    id: &str,
    probation: bool,
) -> Result<PathBuf, String> {
    validate_draft_id(id)?;
    let src = drafts_dir(draft_workspace).join(format!("{id}.md"));
    let body = std::fs::read(&src).map_err(|_| format!("未找到草案 {id}"))?;
    let text = String::from_utf8_lossy(&body);
    let mut kind = EvolutionArtifactKind::HarnessAdapter;
    let mut desc = String::new();
    let mut pattern_key = String::new();
    let mut triggers: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("artifact_kind:") {
            kind = EvolutionArtifactKind::parse(val);
        } else if let Some(val) = trimmed.strip_prefix("description:") {
            desc = val.trim().trim_matches('"').to_owned();
        } else if let Some(val) = trimmed.strip_prefix("pattern_key:") {
            pattern_key = val.trim().trim_matches('"').to_owned();
        } else if let Some(val) = trimmed.strip_prefix("trigger_tools:") {
            for t in val.trim().trim_matches('"').split([',', ' ']) {
                let clean = t.trim();
                if !clean.is_empty() && !triggers.iter().any(|x| x == clean) {
                    triggers.push(clean.to_owned());
                }
            }
        }
    }
    let gate = verify_draft_gate(draft_workspace, id, kind, &text);
    if !gate.passed {
        return Err(format!(
            "草案未通过 DoppelVet 安全/合规门禁：{}",
            gate.issues.join("；")
        ));
    }
    let dest_dir = target_skills_root.join(format!("evolved-{id}"));
    std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join("SKILL.md");
    ziagent_tools::fs::write_atomic(&dest, &body).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&src);
    clear_tombstone(draft_workspace, id, &pattern_key);
    let _ = register_promoted_skill(
        ledger_workspace,
        &format!("evolved-{id}"),
        kind,
        &desc,
        &triggers,
        ziagent_core::now_ms(),
        probation,
    );
    Ok(dest)
}

pub fn reject_draft(workspace: &Path, id: &str) -> Result<(), String> {
    validate_draft_id(id)?;
    let src = drafts_dir(workspace).join(format!("{id}.md"));
    let text = std::fs::read_to_string(&src).map_err(|_| format!("未找到草案 {id}"))?;
    let pattern = text
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("pattern_key:")
                .map(|v| v.trim().trim_matches('"').to_owned())
        })
        .unwrap_or_default();
    std::fs::remove_file(&src).map_err(|_| format!("未找到草案 {id}"))?;
    let mut tomb = read_tombstones(workspace);
    tomb.ids.insert(id.to_owned());
    if !pattern.is_empty() {
        tomb.patterns.insert(pattern);
    }
    let _ = write_tombstones(workspace, &tomb);
    Ok(())
}

#[cfg(test)]
#[path = "evolution_tests.rs"]
mod tests;
