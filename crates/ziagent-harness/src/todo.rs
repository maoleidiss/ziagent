//! 阶段式任务清单（To Do List）：粗粒度里程碑定向、随实际进展动态增删重排与运行态持久化投影。
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ziagent_core::tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

use crate::extensions::{ExtensionProjection, register_extension};

pub const MAX_TODO_STEPS: usize = 12;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Blocked,
    Cancelled,
}

impl TodoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub status: TodoStatus,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_group: Option<String>,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoPhase {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub summary: String,
    pub steps: Vec<TodoStep>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TodoList {
    pub title: String,
    pub goal: String,
    pub mode: String,
    pub require_before_execute: bool,
    pub revision: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub auto_collapsed_rev: u64,
    #[serde(default)]
    pub user_expanded_rev: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_plan_revision: Option<u64>,
    pub phases: Vec<TodoPhase>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TodoStats {
    pub total: usize,
    pub done: usize,
    pub running: usize,
    pub blocked: usize,
    pub cancelled: usize,
    pub pending: usize,
}

impl TodoList {
    pub fn stats(&self) -> TodoStats {
        let mut s = TodoStats::default();
        for phase in &self.phases {
            for step in &phase.steps {
                s.total += 1;
                match step.status {
                    TodoStatus::Completed => s.done += 1,
                    TodoStatus::InProgress => s.running += 1,
                    TodoStatus::Blocked => s.blocked += 1,
                    TodoStatus::Cancelled => s.cancelled += 1,
                    TodoStatus::Pending => s.pending += 1,
                }
            }
        }
        s
    }

    pub fn is_empty(&self) -> bool {
        self.phases.iter().all(|p| p.steps.is_empty())
    }

    pub fn is_all_finished(&self) -> bool {
        let s = self.stats();
        s.total > 0 && s.running == 0 && s.pending == 0 && s.blocked == 0
    }

    pub fn parallel_ready_ids(&self) -> Vec<String> {
        let mut completed = BTreeSet::new();
        for phase in &self.phases {
            for step in &phase.steps {
                if step.status == TodoStatus::Completed {
                    completed.insert(step.id.as_str());
                }
            }
        }
        let mut ready = Vec::new();
        for phase in &self.phases {
            for step in &phase.steps {
                if step.status == TodoStatus::Pending
                    && step.depends_on.iter().all(|dep| completed.contains(dep.as_str()))
                {
                    ready.push(step.id.clone());
                }
            }
        }
        ready
    }

    fn next_auto_id(used: &BTreeSet<String>) -> String {
        for n in 1..=256 {
            let cand = format!("s{n}");
            if !used.contains(&cand) {
                return cand;
            }
        }
        format!("s{}", now_secs())
    }

    fn validate(&self) -> Result<(), String> {
        let mut total_steps = 0usize;
        let mut ids = BTreeSet::new();
        for phase in &self.phases {
            for step in &phase.steps {
                total_steps += 1;
                if total_steps > MAX_TODO_STEPS {
                    return Err(format!("To Do List supports at most {MAX_TODO_STEPS} steps; merge items"));
                }
                if step.id.trim().is_empty() || step.title.trim().is_empty() {
                    return Err("each step requires non-empty id and title".into());
                }
                if !ids.insert(step.id.as_str()) {
                    return Err(format!("duplicate step id `{}`", step.id));
                }
            }
        }
        let graph: Vec<(String, Vec<String>)> = self
            .phases
            .iter()
            .flat_map(|p| p.steps.iter())
            .map(|s| (s.id.clone(), s.depends_on.clone()))
            .collect();
        crate::plan::validate_step_graph(&graph)?;
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > 32 * 1024 {
            let total = serde_json::to_vec(self).map(|v| v.len()).unwrap_or(0);
            let (big_id, big_len) = self
                .phases
                .iter()
                .flat_map(|p| p.steps.iter())
                .map(|s| {
                    (
                        s.id.as_str(),
                        serde_json::to_vec(s).map(|v| v.len()).unwrap_or_else(|_| s.title.len()),
                    )
                })
                .max_by_key(|(_, n)| *n)
                .unwrap_or(("", 0));
            return Err(format!(
                "To Do List exceeds 32 KiB limit ({total} bytes); largest step `{big_id}` (~{big_len} bytes) - shorten its title/notes"
            ));
        }
        Ok(())
    }

    pub fn overlay_summary(&self) -> String {
        self.overlay_summary_for(None)
    }

    pub fn overlay_summary_for(&self, self_agent_id: Option<&str>) -> String {
        if self.is_empty() {
            if self.require_before_execute {
                return "To Do List (plan before execute): empty; inspect read-only first, then call `todo` (action=\"set\") to record stages (independent steps can run in parallel).".into();
            }
            return String::new();
        }
        let st = self.stats();
        let title = if self.title.is_empty() { "Plan" } else { &self.title };
        let ready = self.parallel_ready_ids();
        let mut out = format!(
            "To Do \"{}\" (v{} · {}/{} done · {} running; independent steps may run in parallel; update/set anytime):",
            title, self.revision, st.done, st.total, st.running
        );
        let multi = self.phases.len() > 1;
        for phase in &self.phases {
            if multi {
                out.push_str(&format!("\n- {}:", phase.label));
            } else {
                out.push('\n');
            }
            for step in phase.steps.iter().take(MAX_TODO_STEPS) {
                if matches!(step.status, TodoStatus::Completed | TodoStatus::Cancelled) {
                    continue;
                }
                let mark = match step.status {
                    TodoStatus::Completed => "✓",
                    TodoStatus::InProgress => "▸",
                    TodoStatus::Blocked => "!",
                    TodoStatus::Cancelled => "−",
                    TodoStatus::Pending => "○",
                };
                let owner = step
                    .owner
                    .as_deref()
                    .filter(|o| !o.is_empty() && self_agent_id != Some(*o))
                    .map(|o| format!("@{o} "))
                    .unwrap_or_default();
                let group = step
                    .parallel_group
                    .as_deref()
                    .filter(|g| !g.is_empty())
                    .map(|g| format!(" [{g}]"))
                    .unwrap_or_default();
                let deps = if !step.depends_on.is_empty() && step.status == TodoStatus::Pending {
                    format!(" [after:{}]", step.depends_on.join(","))
                } else {
                    String::new()
                };
                let note = if !step.detail.is_empty()
                    && matches!(step.status, TodoStatus::InProgress | TodoStatus::Blocked)
                {
                    format!(" ({})", step.detail.chars().take(60).collect::<String>())
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    " {mark}[{}]{owner}{}{group}{deps}{note};",
                    step.id, step.title
                ));
            }
        }
        if ready.len() > 1 {
            out.push_str(&format!("\nparallel_ready: [{}]", ready.join(", ")));
        }
        out
    }
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoItemInput {
    pub title: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub status: TodoStatus,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    /// Optional dependency step IDs; omit when independent so steps can run in parallel.
    #[serde(default)]
    pub depends_on: Option<Vec<String>>,
    /// Optional parallel group tag (e.g., "g1").
    #[serde(default)]
    pub parallel_group: Option<String>,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoItemUpdate {
    /// Existing id updates step; new/omitted id appends a step (requires title).
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub status: Option<TodoStatus>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub depends_on: Option<Vec<String>>,
    #[serde(default)]
    pub parallel_group: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TodoAction {
    Set,
    Update,
    Get,
    Clear,
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TodoArgs {
    pub action: TodoAction,
    #[serde(default)]
    pub title: Option<String>,
    /// Items for action="set" (ids auto-assigned when omitted).
    #[serde(default)]
    pub items: Option<Vec<TodoItemInput>>,
    /// Upsert items for action="update" (by id; omitted/unknown id appends).
    #[serde(default)]
    pub updates: Option<Vec<TodoItemUpdate>>,
    /// Step IDs to remove during action="update".
    #[serde(default)]
    pub remove: Option<Vec<String>>,
}

fn root_of(rt: &Runtime, mut agent: Entity) -> Entity {
    while let Some(parent) = rt.store.get::<SpawnedBy>(agent) {
        agent = parent.parent();
    }
    agent
}

fn agent_id(rt: &Runtime, entity: Entity) -> String {
    rt.store
        .get::<AgentId>(entity)
        .map(|i| i.0.clone())
        .unwrap_or_default()
}

pub fn install(rt: &mut Runtime) {
    rt.store
        .register_saved_component::<TodoList>("ziagent_harness::todo::TodoList", ForkRule::Copy);
    rt.tools.register_stateful::<TodoArgs>(
        "todo",
        "Shared To-Do plan. Root: set/reorder, rename, remove or clear. All: get or update steps (unknown id needs title). Supports parallel in_progress, depends_on and parallel_group. Batch with initial reads or final checks; no standalone closeout needed.",
        ToolOptions {
            footprint_fn: Some(|args| match args.get("action").and_then(Value::as_str) {
                Some("get") => Touches::Reads(Scope::Paths(vec![])),
                _ => Touches::Writes(Scope::Paths(vec![])),
            }),
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            metadata: Some(ToolMetadata {
                source: "ziagent.todo".into(),
                side_effect_scope: "runtime_control".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        on_todo,
    );
    rt.hooks.on_pre_tick(refresh);
    rt.hooks.on_review_outcome(|rt, _| refresh(rt));
    rt.hooks.on_gate_effect(gate);
    register_extension(
        rt,
        "ziagent.todo",
        ExtensionProjection {
            background_work: |_| false,
        },
    );
}

fn todo_reply(res: Result<Value, String>) -> StatefulReply {
    match res {
        Ok(v) => StatefulReply::Immediate(ToolResult::success(ToolOutput::json(v))),
        Err(e) => StatefulReply::Immediate(ToolResult::failed(ToolExecutionError::other(e))),
    }
}

fn stats_json(list: &TodoList) -> Value {
    let stats = list.stats();
    json!({
        "todo": list,
        "parallel_ready_ids": list.parallel_ready_ids(),
        "stats": {
            "total": stats.total,
            "done": stats.done,
            "running": stats.running,
            "blocked": stats.blocked,
            "pending": stats.pending
        }
    })
}

fn compact_todo_reply(list: &TodoList) -> Value {
    let stats = list.stats();
    json!({
        "revision": list.revision,
        "title": list.title,
        "parallel_ready_ids": list.parallel_ready_ids(),
        "stats": {
            "total": stats.total,
            "done": stats.done,
            "running": stats.running,
            "blocked": stats.blocked,
            "pending": stats.pending
        }
    })
}

fn build_phases_from_items(items: Vec<TodoItemInput>) -> Vec<TodoPhase> {
    let mut used = BTreeSet::new();
    for item in &items {
        if let Some(id) = item.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            used.insert(id.to_owned());
        }
    }
    let mut phases: Vec<TodoPhase> = Vec::new();
    for item in items {
        let id = match item.id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            Some(id) => id,
            None => {
                let id = TodoList::next_auto_id(&used);
                used.insert(id.clone());
                id
            }
        };
        let stage_label = item
            .stage
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Execution")
            .to_owned();
        let step = TodoStep {
            id,
            title: item.title.trim().to_owned(),
            detail: item.note.unwrap_or_default().trim().to_owned(),
            status: item.status,
            depends_on: item
                .depends_on
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
            parallel_group: item
                .parallel_group
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            evidence: Vec::new(),
            owner: item.owner.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            task_id: None,
        };
        if let Some(last) = phases.last_mut().filter(|p| p.label == stage_label) {
            last.steps.push(step);
        } else {
            let pid = format!("p{}", phases.len() + 1);
            phases.push(TodoPhase {
                id: pid,
                label: stage_label,
                summary: String::new(),
                steps: vec![step],
            });
        }
    }
    phases
}

fn on_todo(
    rt: &mut Runtime,
    call: StatefulCall,
    args: TodoArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let caller = call.agent;
    let root = root_of(rt, caller);
    let res = match args.action {
        TodoAction::Get => {
            let list = rt.store.get::<TodoList>(root).cloned().unwrap_or_default();
            Ok(stats_json(&list))
        }
        TodoAction::Clear => {
            if caller != root {
                return Ok(todo_reply(Err("only root agent can clear To Do List".into())));
            }
            let mut next = rt.store.get::<TodoList>(root).cloned().unwrap_or_default();
            next.phases.clear();
            next.title.clear();
            next.goal.clear();
            next.collapsed = false;
            next.auto_collapsed_rev = 0;
            next.user_expanded_rev = 0;
            next.origin_plan_revision = None;
            next.revision += 1;
            next.updated_at = now_secs();
            rt.store.insert(root, next.clone());
            refresh(rt);
            Ok(json!({"cleared": true, "revision": next.revision}))
        }
        TodoAction::Set => {
            if caller != root {
                return Ok(todo_reply(Err("shared root plan: use get then update your assigned step, not set".into())));
            }
            let Some(items) = args.items.filter(|v| !v.is_empty()) else {
                return Ok(todo_reply(Err("action=\"set\" requires non-empty items".into())));
            };
            let prev = rt.store.get::<TodoList>(root).cloned().unwrap_or_default();
            let mapped_phases = build_phases_from_items(items);
            let resolved_title = args
                .title
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| (!prev.title.is_empty()).then_some(prev.title.clone()))
                .or_else(|| {
                    mapped_phases
                        .first()
                        .and_then(|p| p.steps.first())
                        .map(|s| s.title.clone())
                })
                .unwrap_or_else(|| "Task Plan".into());
            let step_count: usize = mapped_phases.iter().map(|p| p.steps.len()).sum();
            let next = TodoList {
                title: resolved_title,
                goal: String::new(),
                mode: if mapped_phases.len() == 1 && step_count <= 1 {
                    "single".into()
                } else {
                    "multi".into()
                },
                require_before_execute: prev.require_before_execute,
                revision: prev.revision + 1,
                updated_at: now_secs(),
                collapsed: false,
                auto_collapsed_rev: 0,
                user_expanded_rev: 0,
                origin_plan_revision: prev.origin_plan_revision,
                phases: mapped_phases,
            };
            if let Err(err) = next.validate() {
                return Ok(todo_reply(Err(err)));
            }
            rt.store.insert(root, next.clone());
            refresh(rt);
            Ok(compact_todo_reply(&next))
        }
        TodoAction::Update => {
            let updates = args.updates.unwrap_or_default();
            let removals = args.remove.unwrap_or_default();
            if updates.is_empty() && removals.is_empty() {
                return Ok(todo_reply(Err("action=\"update\" requires updates or remove".into())));
            }
            let mut next = rt.store.get::<TodoList>(root).cloned().unwrap_or_default();
            let caller_id = agent_id(rt, caller);
            let is_root = caller == root;
            if !is_root && (!removals.is_empty() || args.title.is_some()) {
                return Ok(todo_reply(Err("shared root plan: update your step without removing steps or renaming the plan".into())));
            }
            if let Some(title) = args.title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                next.title = title;
            }
            for rem_id in &removals {
                for phase in &mut next.phases {
                    phase.steps.retain(|s| s.id != *rem_id);
                }
            }
            next.phases.retain(|p| !p.steps.is_empty());

            let mut used: BTreeSet<String> = next
                .phases
                .iter()
                .flat_map(|p| p.steps.iter().map(|s| s.id.clone()))
                .collect();
            for upd in updates {
                let req_id = upd.id.as_deref().map(str::trim).filter(|s| !s.is_empty());
                if let Some(target_id) = req_id
                    && let Some(step) = next
                        .phases
                        .iter_mut()
                        .flat_map(|p| &mut p.steps)
                        .find(|s| s.id == target_id)
                {
                    if !is_root
                        && step.status == TodoStatus::InProgress
                        && step
                            .owner
                            .as_deref()
                            .is_some_and(|o| !o.is_empty() && o != caller_id)
                    {
                        return Ok(todo_reply(Err(format!(
                            "step `{target_id}` is claimed by another agent"
                        ))));
                    }
                    if let Some(title) = upd.title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                        step.title = title;
                    }
                    if let Some(note) = upd.note {
                        step.detail = note.trim().to_owned();
                    }
                    if let Some(deps) = upd.depends_on {
                        step.depends_on = deps
                            .into_iter()
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                    if let Some(pg) = upd.parallel_group {
                        step.parallel_group = (!pg.trim().is_empty()).then(|| pg.trim().to_owned());
                    }
                    let is_multi_agent = !is_root || rt.live_agents().len() > 1;
                    if let Some(owner) = upd.owner {
                        step.owner = (!owner.trim().is_empty()).then_some(owner);
                    } else if is_multi_agent
                        && upd.status == Some(TodoStatus::InProgress)
                        && step.owner.is_none()
                    {
                        step.owner = Some(caller_id.clone());
                    }
                    if let Some(status) = upd.status {
                        step.status = status;
                    }
                    continue;
                }
                let Some(title) = upd.title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) else {
                    return Ok(todo_reply(Err(match req_id {
                        Some(id) => format!("step `{id}` not found; provide title to append"),
                        None => "appending a new step requires a non-empty title".into(),
                    })));
                };
                let id = match req_id {
                    Some(id) => {
                        used.insert(id.to_owned());
                        id.to_owned()
                    }
                    None => {
                        let id = TodoList::next_auto_id(&used);
                        used.insert(id.clone());
                        id
                    }
                };
                let status = upd.status.unwrap_or_default();
                let is_multi_agent = !is_root || rt.live_agents().len() > 1;
                let owner = upd
                    .owner
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        (is_multi_agent && status == TodoStatus::InProgress)
                            .then(|| caller_id.clone())
                    });
                let step = TodoStep {
                    id,
                    title,
                    detail: upd.note.unwrap_or_default().trim().to_owned(),
                    status,
                    depends_on: upd
                        .depends_on
                        .unwrap_or_default()
                        .into_iter()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    parallel_group: upd
                        .parallel_group
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty()),
                    evidence: Vec::new(),
                    owner,
                    task_id: None,
                };
                if let Some(stage) = upd.stage.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(phase) = next.phases.iter_mut().find(|p| p.label == stage) {
                        phase.steps.push(step);
                    } else {
                        let pid = format!("p{}", next.phases.len() + 1);
                        next.phases.push(TodoPhase {
                            id: pid,
                            label: stage.to_owned(),
                            summary: String::new(),
                            steps: vec![step],
                        });
                    }
                } else if let Some(last) = next.phases.last_mut() {
                    last.steps.push(step);
                } else {
                    next.phases.push(TodoPhase {
                        id: "p1".into(),
                        label: "Execution".into(),
                        summary: String::new(),
                        steps: vec![step],
                    });
                }
            }
            if next.title.is_empty()
                && let Some(first) = next.phases.first().and_then(|p| p.steps.first())
            {
                next.title = first.title.clone();
            }

            next.revision += 1;
            next.updated_at = now_secs();
            if let Err(err) = next.validate() {
                return Ok(todo_reply(Err(err)));
            }
            rt.store.insert(root, next.clone());
            refresh(rt);
            Ok(compact_todo_reply(&next))
        }
    };
    Ok(todo_reply(res))
}

fn gate(rt: &mut Runtime, ctx: &GateContext<'_>) -> GateVerdict {
    let GateTarget::ToolCall { call, footprint, .. } = ctx.target else {
        return GateVerdict::Allow;
    };
    if matches!(
        call.function.name.as_str(),
        "todo" | "tool_search" | "ask_user_question"
    ) {
        return GateVerdict::Allow;
    }
    let Touches::Writes(_) = footprint else {
        return GateVerdict::Allow;
    };
    let root = root_of(rt, ctx.agent);
    if rt
        .store
        .get::<TodoList>(root)
        .is_some_and(|list| list.require_before_execute && list.is_empty())
    {
        return GateVerdict::Refuse(
            "Plan-before-execute is active: inspect read-only first and call `todo` (action: \"set\") before write or evolve actions."
                .into(),
        );
    }
    GateVerdict::Allow
}

pub fn set_require_before_execute(rt: &mut Runtime, agent: Entity, enabled: bool) {
    let root = root_of(rt, agent);
    let mut list = rt.store.get::<TodoList>(root).cloned().unwrap_or_default();
    list.require_before_execute = enabled;
    list.revision += 1;
    list.updated_at = now_secs();
    rt.store.insert(root, list);
    refresh(rt);
}

pub fn clear(rt: &mut Runtime, agent: Entity) {
    let root = root_of(rt, agent);
    if let Some(mut list) = rt.store.get::<TodoList>(root).cloned() {
        list.phases.clear();
        list.title.clear();
        list.goal.clear();
        list.require_before_execute = false;
        list.collapsed = false;
        list.auto_collapsed_rev = 0;
        list.user_expanded_rev = 0;
        list.origin_plan_revision = None;
        list.revision += 1;
        list.updated_at = now_secs();
        rt.store.insert(root, list);
    }
    refresh(rt);
}

pub fn set_collapsed(rt: &mut Runtime, agent: Entity, collapsed: bool) {
    let root = root_of(rt, agent);
    let Some(mut list) = rt.store.get::<TodoList>(root).cloned() else {
        return;
    };
    if list.collapsed == collapsed && (collapsed || list.user_expanded_rev == list.revision) {
        return;
    }
    list.collapsed = collapsed;
    if !collapsed {
        list.user_expanded_rev = list.revision;
    } else if list.is_all_finished() {
        list.auto_collapsed_rev = list.revision;
    }
    list.updated_at = now_secs();
    rt.store.insert(root, list);
}

pub fn sync_from_task_board(rt: &mut Runtime, root: Entity, task: &crate::agents::BoardTask) {
    let Some(mut list) = rt.store.get::<TodoList>(root).cloned() else {
        return;
    };
    let mut matched = false;
    let mapped_status = match task.status.as_str() {
        "in_progress" => TodoStatus::InProgress,
        "completed" => TodoStatus::Completed,
        "blocked" => TodoStatus::Blocked,
        "cancelled" => TodoStatus::Cancelled,
        _ => TodoStatus::Pending,
    };
    for phase in &mut list.phases {
        for step in &mut phase.steps {
            if step.task_id.as_deref() == Some(task.id.as_str()) || step.id == task.id {
                step.status = mapped_status;
                if !task.owner.is_empty() {
                    step.owner = Some(task.owner.clone());
                }
                for ev in &task.evidence {
                    if !step.evidence.contains(ev) {
                        step.evidence.push(ev.clone());
                    }
                }
                matched = true;
            }
        }
    }
    if matched {
        list.revision += 1;
        list.updated_at = now_secs();
        rt.store.insert(root, list);
        refresh(rt);
    }
}

pub fn refresh(rt: &mut Runtime) {
    let agents: Vec<Entity> = rt.store.entities_with::<TodoList>();
    for agent in agents {
        if let Some(mut list) = rt.store.get::<TodoList>(agent).cloned() {
            let finished = list.is_all_finished();
            if finished {
                if list.auto_collapsed_rev != list.revision
                    && list.user_expanded_rev != list.revision
                {
                    list.collapsed = true;
                    list.auto_collapsed_rev = list.revision;
                    list.updated_at = now_secs();
                    rt.store.insert(agent, list);
                }
            } else if list.auto_collapsed_rev != 0 {
                list.collapsed = false;
                list.auto_collapsed_rev = 0;
                list.user_expanded_rev = 0;
                list.updated_at = now_secs();
                rt.store.insert(agent, list);
            }
        }
        let self_id = agent_id(rt, agent);
        let text = rt
            .store
            .get::<TodoList>(agent)
            .map(|t| t.overlay_summary_for(Some(&self_id)))
            .unwrap_or_default();
        if text.is_empty() {
            rt.remove_prompt_section("ziagent.todo", Some(agent));
        } else {
            rt.set_prompt_section(
                PromptSection::new("ziagent.todo", text)
                    .dynamic()
                    .for_agent(agent),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str, deps: &[&str]) -> TodoStep {
        TodoStep {
            id: id.to_owned(),
            title: id.to_owned(),
            detail: String::new(),
            status: TodoStatus::Pending,
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            parallel_group: None,
            evidence: Vec::new(),
            owner: None,
            task_id: None,
        }
    }

    fn list_with(steps: Vec<TodoStep>) -> TodoList {
        TodoList {
            title: "t".into(),
            goal: String::new(),
            mode: "multi".into(),
            require_before_execute: false,
            revision: 1,
            updated_at: 0,
            collapsed: false,
            auto_collapsed_rev: 0,
            user_expanded_rev: 0,
            origin_plan_revision: None,
            phases: vec![TodoPhase {
                id: "p1".into(),
                label: "P".into(),
                summary: String::new(),
                steps,
            }],
        }
    }

    #[test]
    fn validate_accepts_dag_dependencies() {
        let list = list_with(vec![step("a", &[]), step("b", &["a"])]);
        assert!(list.validate().is_ok());
    }

    #[test]
    fn validate_rejects_unknown_self_and_cyclic_dependencies() {
        assert!(list_with(vec![step("a", &["ghost"])]).validate().is_err());
        assert!(list_with(vec![step("a", &["a"])]).validate().is_err());
        assert!(list_with(vec![step("a", &["b"]), step("b", &["a"])]).validate().is_err());
    }
}
