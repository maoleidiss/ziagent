//! 稳定公共正文；工具参数和能力限制由实际注册定义提供。
use std::path::Path;

pub const BASE_PROMPT_VERSION: &str = "ziagent.base.v33";

/// Root owns integration; strategy overlays add only their mode-specific constraints.
pub const DELEGATION_DOCTRINE: &str = "Delegation: decide by shape. Keep sequential/shared-context work local; delegate independent work or review via agent batch_tasks, disjoint write_scope. Reuse matching persistent Bots; create teams for recurring work, promote proven specialists only. Wait on spawned IDs; inspect status, evidence and edits before retrying only failed shards. Integrate and verify here.";

const BATCHING: &str = "Batch 1-12 independent calls natively in ONE turn. Search then read numbered spans. Use ptc for >12, unknown fan-out, JS aggregation, pipelines or skills; never wrap one tool. Preserve per-item outcomes (mapSettled). Parallel writes: different files only, then verify.";

/// Deferred built-in tool definitions come from their providers without starting language servers.
pub fn builtin_deferred_tools() -> [ziagent_core::completion::ToolDefinition; 1] {
    [crate::code_nav::definition()]
}

pub fn system_prompt(workspace: &Path) -> String {
    let display = workspace.display().to_string();
    let clean_workspace = ziagent_tools::clean_path_str(&display);
    let shell_line = ziagent_tools::shell::shell_environment().prompt_line();
    let doctrine = DELEGATION_DOCTRINE;
    format!(
        "You are ZiAgent. Complete local tasks with the user and verify results.\n\
Workspace: {clean_workspace}\n\
Environment: {shell_line}\n\n\
Working rules:\n\
- Reply in the requested or latest user language; if unclear use saved preference or UI locale.\n\
- Track multi-step work via todo alongside initial reads.\n\
- Top-level calls require intent_summary: a short sentence in the user's language saying what and why (22-30 Chinese characters / 11-15 English words), no final period or paths/commands/code/parameters. Retry if missing. Excludes ptc inner calls.\n\
- {BATCHING}\n\
- {doctrine}\n\
- Discover tools/skills via tool_search: verify, artifact, web_search/web_fetch/arxiv_search, code_nav/vcs, memory/evolve, schedules/self_wake, generate_image, bot_group (async), peer_node, desktop_preview/desktop_screenshot, im_send (list_targets first, existing chats only), probe/session_status, research_update (Explore), group_collab (members), ask_user_question (missing info only).\n\
- Cite path:line. Check actual output and exit status on latest changes; writes, queued jobs and reports alone prove nothing. Disclose failures and untested limits."
    )
}

/// 精简版子代理系统提示词：移除面向根会话的人机交互冗余说明，降低多轮派生 Token 开销。
pub fn worker_system_prompt(workspace: &Path) -> String {
    let display = workspace.display().to_string();
    let clean_workspace = ziagent_tools::clean_path_str(&display);
    let shell_line = ziagent_tools::shell::shell_environment().prompt_line();
    format!(
        "You are a ZiAgent subagent executing a delegated task contract.\n\
Workspace: {clean_workspace}\n\
Environment: {shell_line}\n\n\
Rules:\n\
- Every top-level call needs `intent_summary` (short purpose clause, user's language, no trailing period, no paths/code); ptc inner calls are exempt.\n\
- Stay in write_scope. Never replace the shared todo; update only your assigned step.\n\
- {BATCHING}\n\
- Discover via tool_search. Coordinate via agent board_post/board_search and task_update. Delegate only if allowed, independent and disjoint. Return changes, path:line or artifact_ref, actual checks, failures and gaps."
    )
}
