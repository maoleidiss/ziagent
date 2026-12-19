//! 所有产品宿主共用的会话所有权与分支复制；离线元数据探测由 `ziagent-harness-ext` 提供。
use std::path::Path;

pub use ziagent_harness_ext::session_meta::{
    SavedSessionMeta, saved_session_meta, saved_session_modified,
};

use crate::HarnessError;

/// 将源会话完整分叉到独立新会话目录（保留对话、blobs、工具冻结与 `ParentCacheKey` KV 溯源）。
pub fn fork_session_to_dir(
    source_dir: &Path,
    target_dir: &Path,
    new_session_id: &str,
    title_override: Option<&str>,
) -> Result<(), HarnessError> {
    use std::sync::Arc;
    let source_store = Arc::new(ziagent_memory::DirStore::open(source_dir)?);
    let source_session = ziagent_memory::Session::read(&*source_store)?;
    let source_agent = source_session
        .agents
        .iter()
        .find(|a| a.parent.is_none())
        .or_else(|| source_session.agents.first());
    let parent_cache_key = source_agent.map(|a| {
        a.saved
            .get("ziagent_runtime::agent::CacheKey")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| a.id.clone())
    });
    let custom_title = title_override.map(str::trim).filter(|s| !s.is_empty());
    let branch_title = {
        let raw = if let Some(t) = custom_title { t.to_owned() } else {
            let base_title = source_agent
                .and_then(|a| a.saved.get("ziagent_harness::live::SessionTitle"))
                .and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
                .or_else(|| saved_session_meta(source_dir).map(|m| m.title)).unwrap_or_default();
            if base_title.is_empty() { "新分支会话".to_owned() } else { format!("{base_title} (分支)") }
        };
        let existing = target_dir.parent().and_then(|p| p.parent()).and_then(|p| p.parent())
            .map(|ws| ziagent_harness_ext::session_meta::workspace_session_titles(ws, None)).unwrap_or_default();
        crate::live::deduplicate_session_title(&raw, &existing)
    };
    std::fs::create_dir_all(target_dir)?;
    let target_store = Arc::new(ziagent_memory::DirStore::open(target_dir)?);
    let (writer, _) = ziagent_memory::Writer::open(target_store)?;
    writer.start();
    let identity = ziagent_runtime::session_log::SessionIdentity {
        schema_version: 1,
        id: new_session_id.to_owned(),
    };
    let id_val = serde_json::to_value(&identity)
        .map_err(|e| ziagent_memory::SessionError::from(std::io::Error::other(e.to_string())))?;
    writer.save_value(
        ziagent_memory::SESSION,
        ziagent_runtime::session_log::IDENTITY_KEY,
        Some(id_val),
        true,
    );
    if let Some(src) = source_agent {
        writer.import_log(&*source_store, &src.id, new_session_id, None)?;
        for transient_key in [
            "ziagent.run",
            "ziagent_runtime::execution::RunState",
            "ziagent_runtime::agent::RestartCount",
        ] {
            writer.save_value(new_session_id, transient_key, None, true);
        }
        if let Some(pk) = parent_cache_key.filter(|k| k != new_session_id) {
            writer.save_value(
                new_session_id,
                "ziagent_runtime::agent::ParentCacheKey",
                Some(serde_json::Value::String(pk)),
                true,
            );
        }
    } else {
        writer.open_log(new_session_id, None);
    }
    writer.save_value(
        new_session_id,
        "ziagent_runtime::agent::CacheKey",
        Some(serde_json::Value::String(new_session_id.to_owned())),
        true,
    );
    writer.save_value(
        new_session_id,
        "ziagent_harness::live::SessionTitle",
        Some(serde_json::Value::String(branch_title)),
        true,
    );
    writer.flush()?;
    Ok(())
}

// 会话独占租约（.active.lock 文件锁）已删除：同一会话允许在多窗口、多分屏乃至跨进程
// （双实例守护）同时打开，不再以「其他进程占用」拒绝任何一次打开；并发写安全由追加式日志
// 与同守护进程内的单 Worker 登记挂接保证（见 ziagent-server 打开登记层）。
