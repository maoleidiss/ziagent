//! 自进化业务桥接：复用 `ziagent-harness-ext::evolution` 账本核，并向其注入 `rquickjs` 语法门禁、运行时观察者与离线评测。
use std::path::{Path, PathBuf};

pub use ziagent_harness_ext::evolution::*;

pub use crate::evolution_bench::eval_bench;
pub use crate::evolution_observer::install;

#[inline]
fn ensure_js_syntax_checker() {
    ziagent_harness_ext::evolution::register_js_syntax_checker(
        crate::script_engine::check_js_syntax,
    );
}

pub fn verify_draft_gate(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    body: &str,
) -> GateReport {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::verify_draft_gate(workspace, id, kind, body)
}

pub fn propose_typed_draft(
    workspace: &Path,
    id: &str,
    kind: EvolutionArtifactKind,
    description: &str,
    pattern_key: &str,
    body_markdown: &str,
) -> Result<(PathBuf, GateReport), String> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::propose_typed_draft(
        workspace,
        id,
        kind,
        description,
        pattern_key,
        body_markdown,
    )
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
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::propose_typed_draft_scoped(
        workspace,
        id,
        kind,
        description,
        pattern_key,
        body_markdown,
        target_scope,
    )
}

pub fn approve_draft_into(
    draft_workspace: &Path,
    target_skills_root: &Path,
    ledger_workspace: &Path,
    id: &str,
    probation: bool,
) -> Result<PathBuf, String> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::approve_draft_into(
        draft_workspace,
        target_skills_root,
        ledger_workspace,
        id,
        probation,
    )
}

pub fn approve_draft(workspace: &Path, id: &str) -> Result<PathBuf, String> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::approve_draft(workspace, id)
}

pub fn approve_draft_with_probation(
    workspace: &Path,
    id: &str,
    probation: bool,
) -> Result<PathBuf, String> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::approve_draft_with_probation(workspace, id, probation)
}

pub fn list_status(workspace: &Path) -> serde_json::Value {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::list_status(workspace)
}

pub fn read_draft(workspace: &Path, id: &str) -> Result<serde_json::Value, String> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::read_draft(workspace, id)
}

pub fn list_drafts_detailed(workspace: &Path) -> Vec<serde_json::Value> {
    ensure_js_syntax_checker();
    ziagent_harness_ext::evolution::list_drafts_detailed(workspace)
}
