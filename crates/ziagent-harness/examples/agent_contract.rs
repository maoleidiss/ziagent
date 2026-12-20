//! 离线导出实际注册的模型指令与工具定义，不请求模型、不执行工具。
use ziagent_core::catalog::Connector;
use ziagent_harness::{Harness, HarnessConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace = std::env::args().nth(1).ok_or("缺少工作目录")?;
    let session_dir = std::env::args().nth(2).ok_or("缺少检查用临时会话目录")?;
    let mut harness = Harness::open(
        HarnessConfig {
            workspace: workspace.into(),
            session_dir: session_dir.into(),
        },
        Connector::default(),
    )?;
    let prompt = ziagent_harness::live::system_prompt(harness.workspace());
    let rt = harness.rt();
    let mut registry: Vec<_> = rt
        .tools
        .all_enabled()
        .map(|tool| {
            serde_json::json!({
                "definition": *tool.def,
                "metadata": tool.metadata,
                "deferred": tool.deferred.as_ref().map(|d| serde_json::json!({"capability": d.capability, "version": d.version}))
            })
        })
        .collect();
    registry.sort_by_key(|r| {
        r["definition"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    });
    let mut tools: Vec<_> = rt
        .tools
        .all_enabled()
        .map(|tool| (*tool.def).clone())
        .collect();
    tools.sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "base_prompt_version": ziagent_harness::prompts::BASE_PROMPT_VERSION,
            "system_prompt": prompt, "tools": tools,
            "registry_revision": rt.tools.revision,
            "registry": registry,
            "builtin_deferred_tools": ziagent_harness::prompts::builtin_deferred_tools(),
            "worker_prompt": ziagent_harness::agents::WORKER_PROMPT,
            "worker_system_prompt": ziagent_harness::prompts::worker_system_prompt(harness.workspace()),
            "compaction": ziagent_harness::compaction::contract(),
            "strategies":ziagent_harness::strategies::contract(),
            "builtin_profiles": ziagent_harness::agents::PROFILES.into_iter().map(|(name,prompt)|serde_json::json!({"name":name,"prompt":prompt})).collect::<Vec<_>>(),
            "project_context_role": "frozen bounded user attachments; 16 KiB total/4 KiB per entry; memories by path; explicit refresh",
            "resident_tools": rt.tools.all_enabled().filter(|t| t.deferred.is_none()).map(|t| &t.name).collect::<Vec<_>>(),
            "request_layout": "resident tool names frozen; deferred calls via tool_search/ptc; stable system; history; transient overlay",
        }))?
    );
    harness.shutdown()?;
    Ok(())
}
