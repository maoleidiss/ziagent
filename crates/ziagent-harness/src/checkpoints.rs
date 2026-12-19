//! 无阻塞写前文件检查点（持久化至会话 `artifacts/` + `SavedFileCheckpoints` 组件）：
//! - 严禁拦截或审批任何工具调用（遵循 `DEC-no-db-no-sandbox`：永久不做 OS 沙盒、永久不做工具调用审批/权限拦截）；
//! - 仅在 `write`/`edit` 执行前将修改前文件字节按 SHA-256 写入会话产物，工具成功后提交元数据并随会话落盘；
//! - 支持 `/rewind <id> --files`（含守护进程重启恢复后）安全回滚代码改动，并校验磁盘哈希绝不覆盖用户手工编辑。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use ziagent_core::effect::EffectId;
use ziagent_core::execution::ArtifactRef;
use ziagent_core::tool::{ContentHash, content_hash};
use ziagent_memory as memory;
use ziagent_runtime::prelude::*;

use crate::extensions::{RuntimePaths, SharedSeen};

const MAX_CHECKPOINT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CHECKPOINTS_PER_AGENT: usize = 64;

#[derive(Clone, Debug)]
struct PendingFileCheckpoint {
    agent: Entity,
    msg_index: usize,
    path: PathBuf,
    before_artifact: Option<ArtifactRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommittedFileCheckpoint {
    pub msg_index: usize,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_artifact: Option<ArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_hash: Option<ContentHash>,
}

/// 持久化保存在 Agent 实体上的文件回滚检查点列表（重开会话 / 重启守护进程不丢失）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFileCheckpoints(pub VecDeque<CommittedFileCheckpoint>);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileRollbackReport {
    pub restored: Vec<String>,
    pub deleted: Vec<String>,
    pub skipped_modified: Vec<String>,
}

#[derive(Default)]
struct PendingCheckpoints(HashMap<EffectId, PendingFileCheckpoint>);

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<PendingCheckpoints>();
    rt.store.register_saved_component::<SavedFileCheckpoints>(
        "ziagent_harness::checkpoints::SavedFileCheckpoints",
        ForkRule::Never,
    );
    rt.hooks.on_gate_effect(stage_before_write);
    rt.hooks.on_review_outcome(commit_after_write);
}

/// 无阻塞前置观察钩子：仅捕获 `write`/`edit` 执行前的文件快照，永远放行（`GateVerdict::Allow`）。
fn stage_before_write(rt: &mut Runtime, ctx: &GateContext<'_>) -> GateVerdict {
    let GateTarget::ToolCall { call, .. } = &ctx.target else {
        return GateVerdict::Allow;
    };
    if !matches!(call.function.name.as_str(), "write" | "edit") {
        return GateVerdict::Allow;
    }
    let raw_args = Value::Object(call.function.arguments.clone());
    let Some(raw_path) = raw_args.get("path").and_then(Value::as_str) else {
        return GateVerdict::Allow;
    };
    let Some(paths) = rt.store.get_resource::<RuntimePaths>().cloned() else {
        return GateVerdict::Allow;
    };
    let Some(store) = rt.store.get_resource::<SessionStore>().map(|s| s.0.clone()) else {
        return GateVerdict::Allow;
    };
    let p = Path::new(raw_path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        paths.workspace.join(p)
    };
    let before_artifact = match std::fs::metadata(&abs) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_CHECKPOINT_FILE_BYTES => {
            let Ok(bytes) = std::fs::read(&abs) else {
                return GateVerdict::Allow;
            };
            match memory::put_artifact(store.as_ref(), &bytes, "application/octet-stream") {
                Ok(reference) => Some(reference),
                Err(_) => return GateVerdict::Allow,
            }
        }
        Ok(_) => return GateVerdict::Allow,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return GateVerdict::Allow,
    };
    let msg_index = rt
        .store
        .get::<Conversation>(ctx.agent)
        .map(|c| c.messages().len().saturating_sub(1))
        .unwrap_or(0);
    if let Some(pending) = rt.store.get_resource_mut::<PendingCheckpoints>() {
        pending.0.insert(
            ctx.effect_id,
            PendingFileCheckpoint {
                agent: ctx.agent,
                msg_index,
                path: abs,
                before_artifact,
            },
        );
    }
    GateVerdict::Allow
}

fn root_of(rt: &Runtime, mut entity: Entity) -> Entity {
    while let Some(parent) = rt.store.get::<SpawnedBy>(entity) {
        entity = parent.parent();
    }
    entity
}

fn commit_after_write(rt: &mut Runtime, settled: &SettledEffect<'_>) {
    if settled.is_model_call {
        return;
    }
    let Some(staged) = rt
        .store
        .get_resource_mut::<PendingCheckpoints>()
        .and_then(|p| p.0.remove(&settled.effect_id))
    else {
        return;
    };
    let succeeded = matches!(
        settled.outcome,
        Ok(ziagent_core::effect::Answered::ToolResult { result }) if result.is_success()
    );
    if !succeeded {
        return;
    }
    // 优先直接取本工具事实里的准确 after_hash，避免并发写入场景下事后二次读盘竞态。
    let fact_after_hash = settled
        .facts
        .as_ref()
        .and_then(|facts| facts.get::<ziagent_core::tool::FilesChanged>().ok().flatten())
        .and_then(|fc| {
            fc.0.into_iter()
                .find_map(|change| change.after.and_then(|s| s.hash))
        });
    let after_hash = fact_after_hash
        .or_else(|| std::fs::read(&staged.path).ok().map(|b| content_hash(&b)));
    let cp = CommittedFileCheckpoint {
        msg_index: staged.msg_index,
        path: staged.path.to_string_lossy().into_owned(),
        before_artifact: staged.before_artifact,
        after_hash,
    };
    let push_cp = |rt: &mut Runtime, target: Entity, entry: CommittedFileCheckpoint| {
        let mut saved = rt
            .store
            .get::<SavedFileCheckpoints>(target)
            .cloned()
            .unwrap_or_default();
        if saved.0.len() >= MAX_CHECKPOINTS_PER_AGENT {
            saved.0.pop_front();
        }
        saved.0.push_back(entry);
        rt.store.insert(target, saved);
    };
    let root_entity = root_of(rt, staged.agent);
    if root_entity != staged.agent {
        let root_msg_index = rt
            .store
            .get::<Conversation>(root_entity)
            .map(|c| c.messages().len().saturating_sub(1))
            .unwrap_or(0);
        let mut root_cp = cp.clone();
        root_cp.msg_index = root_msg_index;
        push_cp(rt, root_entity, root_cp);
    }
    push_cp(rt, staged.agent, cp);
}

pub fn rollback_files_for_rewind(
    rt: &mut Runtime,
    agent: Entity,
    cut_from: usize,
) -> FileRollbackReport {
    let mut report = FileRollbackReport::default();
    let Some(store) = rt.store.get_resource::<SessionStore>().map(|s| s.0.clone()) else {
        return report;
    };
    let Some(mut saved) = rt.store.get::<SavedFileCheckpoints>(agent).cloned() else {
        return report;
    };

    // 按路径收集 msg_index >= cut_from 的改动：保留最早修改前快照与最晚写入后哈希
    let mut by_path: BTreeMap<PathBuf, (Option<ArtifactRef>, Option<ContentHash>)> =
        BTreeMap::new();
    for cp in saved.0.iter().filter(|c| c.msg_index >= cut_from) {
        let p = PathBuf::from(&cp.path);
        by_path
            .entry(p)
            .and_modify(|(_, latest_after)| *latest_after = cp.after_hash.clone())
            .or_insert_with(|| (cp.before_artifact.clone(), cp.after_hash.clone()));
    }

    for (path, (before_ref, latest_after)) in by_path {
        let label = path.display().to_string();
        let current_hash = std::fs::read(&path).ok().map(|b| content_hash(&b));
        if latest_after.is_some() && current_hash != latest_after {
            report.skipped_modified.push(label);
            continue;
        }
        match before_ref {
            Some(art_ref) => match memory::read_artifact(store.as_ref(), &art_ref) {
                Ok(bytes) => {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if std::fs::write(&path, bytes).is_ok() {
                        report.restored.push(label);
                    } else {
                        report.skipped_modified.push(label);
                    }
                }
                Err(_) => report.skipped_modified.push(label),
            },
            None => {
                if !path.exists() || std::fs::remove_file(&path).is_ok() {
                    report.deleted.push(label);
                } else {
                    report.skipped_modified.push(label);
                }
            }
        }
    }

    saved.0.retain(|c| c.msg_index < cut_from);
    rt.store.insert(agent, saved);

    if (!report.restored.is_empty() || !report.deleted.is_empty())
        && let Some(agent_id) = rt.store.get::<AgentId>(agent).map(|a| a.0.clone())
        && let Some(shared) = rt.store.get_resource::<SharedSeen>().cloned()
    {
        shared.0.invalidate_views_scoped(&agent_id);
    }
    report
}
