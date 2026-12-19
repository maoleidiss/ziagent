//! 扩展装配模块：向唯一纯异步 `Runtime` 注册工具、服务、钩子与只读投影。

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use ziagent_core::tool::{Scope, Touches};
use ziagent_runtime::prelude::*;
use ziagent_tools::{
    Edit, Read, Search, Seen, SeenSnapshot, Terminal, TerminalHub, Write, process::Launcher,
    workspace::Root,
};

#[derive(Clone)]
pub struct RuntimePaths {
    pub workspace: PathBuf,
    pub session_dir: PathBuf,
}

/// 扩展后台活动探测器：供 `LiveSession` 判断后台任务是否仍在推进。
pub struct ExtensionProjection {
    pub background_work: fn(&Runtime) -> bool,
}

#[derive(Default)]
pub struct RuntimeExtensions(pub BTreeMap<String, ExtensionProjection>);

pub fn register_extension(rt: &mut Runtime, name: &str, projection: ExtensionProjection) {
    rt.store.init_resource::<RuntimeExtensions>();
    let ext = rt.store.resource_mut::<RuntimeExtensions>();
    assert!(!ext.0.contains_key(name), "扩展重复注册：{name}");
    ext.0.insert(name.into(), projection);
}

impl RuntimeExtensions {
    pub fn background_work(&self, rt: &Runtime) -> bool {
        self.0.values().any(|p| (p.background_work)(rt))
    }
}

#[derive(Clone)]
pub struct TerminalService(pub TerminalHub);

#[derive(Clone)]
pub struct SharedSeen(pub Seen);

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSeen(pub SeenSnapshot);

pub fn install_coding_tools(rt: &mut Runtime, paths: &RuntimePaths) -> std::io::Result<()> {
    let hub = TerminalHub::open(paths.session_dir.join("terminal"))?;
    let root = Root {
        base: Some(paths.workspace.clone()),
        confine: false,
        ..Default::default()
    };
    let terminal = Terminal {
        hub: hub.clone(),
        launcher: Launcher::default()
            .in_dir(&paths.workspace)
            .without_env(ziagent_tools::process::PRIVATE_ENV),
    };
    let seen = Seen::default();
    let file_metadata = |read_only| ToolMetadata {
        source: "ziagent.coding".into(),
        read_only,
        side_effect_scope: "filesystem".into(),
        concurrency_safe: read_only,
        idempotency: "version_checked".into(),
        ..Default::default()
    };

    rt.store.insert_resource(TerminalService(hub));
    rt.store.insert_resource(SharedSeen(seen.clone()));
    rt.store.register_saved_component::<SavedSeen>(
        "ziagent_harness::extensions::SavedSeen",
        ForkRule::Copy,
    );
    rt.hooks.on_reconcile(|rt| {
        let Some(shared) = rt.store.get_resource::<SharedSeen>().cloned() else {
            return;
        };
        for entity in rt.store.entities_with::<SavedSeen>() {
            if let Some(saved) = rt.store.get::<SavedSeen>(entity) {
                shared.0.import_snapshot(saved.0.clone());
            }
        }
    });
    let last_exported_seen_rev =
        std::sync::Arc::new(std::sync::atomic::AtomicU64::new(seen.revision()));
    let rev_guard = last_exported_seen_rev.clone();
    rt.hooks.on_review_outcome(move |rt, settled| {
        if settled.is_model_call {
            return;
        }
        // PTC 内部大批量子调用期间不在每步全表导出 SavedSeen；待父级 `ptc` 结算或非程序化文件工具结算时按版本号一次性同步。
        if settled.is_programmatic {
            return;
        }
        if let Some(call) = settled.tool_call
            && !matches!(call.function.name.as_str(), "read" | "write" | "edit" | "ptc")
        {
            return;
        }
        let Some(shared) = rt.store.get_resource::<SharedSeen>().cloned() else {
            return;
        };
        if settled.outcome.is_ok()
            && let Some(view) = settled
                .facts
                .and_then(|f| f.get::<ziagent_tools::ReadViewDelivered>().ok().flatten())
        {
            shared
                .0
                .remember_view_scoped(&view.scope, &view.path, view.first, view.limit, view.hash);
        }
        let cur_rev = shared.0.revision();
        let prev_rev = rev_guard.load(std::sync::atomic::Ordering::Acquire);
        if cur_rev == prev_rev {
            return;
        }
        let snapshot = shared.0.export_snapshot();
        rev_guard.store(cur_rev, std::sync::atomic::Ordering::Release);
        if snapshot.scopes.is_empty() {
            return;
        }
        let mut root = settled.agent;
        while let Some(parent) = rt.store.get::<SpawnedBy>(root) {
            root = parent.parent();
        }
        let changed = rt
            .store
            .get::<SavedSeen>(root)
            .is_none_or(|prev| prev.0 != snapshot);
        if changed {
            rt.store.insert(root, SavedSeen(snapshot));
        }
    });

    rt.tools.register_tool(
        Read {
            root: root.clone(),
            seen: seen.clone(),
            blobs_dir: Some(paths.session_dir.join("files").join("blobs")),
        },
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Anything)),
            metadata: Some(file_metadata(true)),
            inline_threshold: Some(56 * 1024),
            ..Default::default()
        },
    );
    rt.tools.register_tool(
        Search { root: root.clone() },
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Anything)),
            metadata: Some(file_metadata(true)),
            ..Default::default()
        },
    );
    rt.tools.register_tool(
        Write {
            root: root.clone(),
            seen: seen.clone(),
        },
        ToolOptions {
            footprint: Some(Touches::Writes(Scope::Anything)),
            metadata: Some(file_metadata(false)),
            ..Default::default()
        },
    );
    rt.tools.register_tool(
        Edit { root, seen },
        ToolOptions {
            footprint: Some(Touches::Writes(Scope::Anything)),
            metadata: Some(file_metadata(false)),
            ..Default::default()
        },
    );
    rt.tools.register_tool(
        terminal,
        ToolOptions {
            footprint: Some(Touches::Writes(Scope::Anything)),
            metadata: Some(ToolMetadata {
                source: "ziagent.terminal".into(),
                side_effect_scope: "local_process".into(),
                backgrounding: true,
                resource_claims: "unbounded_process_effects".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    rt.hooks.on_pre_tick(|rt| {
        let Some(svc) = rt.store.get_resource::<TerminalService>().cloned() else {
            return;
        };
        let completed = svc.0.drain_completed_wake_jobs();
        if completed.is_empty() {
            return;
        }
        let agents: Vec<(Entity, String)> = rt
            .live_agents()
            .iter()
            .filter_map(|&e| rt.store.get::<AgentId>(e).map(|id| (e, id.0.clone())))
            .collect();
        for job in completed {
            let Some((agent, _)) = agents.iter().find(|(_, id)| *id == job.owner) else {
                continue;
            };
            // 已完成主轮次的 temporary/fork 子代理不再被滞后的后台任务二次唤醒，避免冗余 turn=1 与重复 handoff。
            if let Some(task) = rt.store.get::<crate::agents::AgentTask>(*agent)
                && matches!(task.lifetime.as_str(), "temporary" | "fork")
                && (task.status != "running"
                    || (task.reported_turn.is_some() && !rt.turns.contains_key(agent)))
            {
                continue;
            }
            let tail: String = job.tail.chars().take(600).collect();
            let note = serde_json::json!({
                "event": "bash_job_completed",
                "job_id": job.id,
                "status": job.status,
                "exit_code": job.exit_code,
                "elapsed_ms": job.elapsed_ms,
                "output_ref": ziagent_tools::clean_path_str(&job.output_ref),
                "tail": tail,
            });
            let delivery_id = format!("ziagent.bash:{}", job.id);
            let _ = rt.deliver(
                *agent,
                Incoming::new(
                    format!("<bash_job_done>\n{note}\n</bash_job_done>"),
                    DeliveryMode::Queue,
                )
                .with_author(ziagent_core::conversation::Author::plugin("ziagent.terminal"))
                .with_delivery_id(delivery_id),
            );
            rt.wake.notify();
        }
    });
    rt.hooks.on_shutdown(|rt| {
        if let Some(svc) = rt.store.get_resource::<TerminalService>() {
            svc.0.shutdown();
        }
    });
    register_extension(
        rt,
        "ziagent.terminal",
        ExtensionProjection {
            background_work: |rt| rt.store.resource::<TerminalService>().0.has_running(),
        },
    );
    Ok(())
}

pub fn install_capabilities(rt: &mut Runtime) {
    crate::capabilities::install(rt);
    register_extension(
        rt,
        "ziagent.capabilities",
        ExtensionProjection {
            background_work: |rt| {
                rt.store
                    .resource::<crate::capabilities::Capabilities>()
                    .needs_poll()
            },
        },
    );
}

pub fn install_agent_coordination(rt: &mut Runtime) {
    let workspace = rt.store.resource::<RuntimePaths>().workspace.clone();
    crate::agents::install(rt, &workspace);
    register_extension(
        rt,
        "ziagent.agents",
        ExtensionProjection {
            background_work: |_| false,
        },
    );
}
