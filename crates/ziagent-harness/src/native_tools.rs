use crate::capabilities::{Capabilities, CapabilityDescriptor};
use ziagent_core::tool::Touches;
use ziagent_runtime::prelude::*;

pub fn install(rt: &mut Runtime) {
    crate::evidence::install(rt);
    crate::project_memory::install(rt);
    crate::bot_evolve::install(rt);
    crate::web_tools::install(rt);
    crate::vcs_tool::install(rt);
    crate::image_gen::install(rt);
    crate::desktop_screenshot::install(rt);
    crate::self_wake::install(rt);
    crate::probe::install(rt);
    for (name, description) in [
        (
            "artifact",
            "Fetch authorized tool artifacts, handoff reports, and recall raw pre-compaction session history logs.",
        ),
        (
            "verify",
            "Run deterministic verification checks against job exit codes and file SHA-256 hashes. For file_hash without `expected_hash` the status is `observed` (measured only, not a pass).",
        ),
        (
            "memory",
            "Recall or save governed project knowledge, Bot memories, and user preferences (supports direct audited commit and BM25 multi-scope recall).",
        ),
        (
            "evolve",
            "Autonomous Bot self-evolution: inspect status, refine own SOUL.md/role_prompt/constraints/memories with rollback safety, create & hot-activate executable PTC/adapter/verifier skills, record feedback, or prune stale skills.",
        ),
        (
            "probe",
            "Read-only self-state probe: current mode, context usage/status/tree, token totals, subagent and bot views, recent session events.",
        ),
    ] {
        rt.store
            .resource_mut::<Capabilities>()
            .register_native(
                CapabilityDescriptor {
                    name: name.into(),
                    kind: "native".into(),
                    description: description.into(),
                    source: "ziagent.builtin".into(),
                },
                name.into(),
            );
    }
}

pub(crate) fn options(name: &str, scope: Touches) -> ToolOptions {
    let read_only = matches!(scope, Touches::Reads(_));
    ToolOptions {
        dynamic: true,
        footprint: Some(scope),
        metadata: Some(ToolMetadata {
            source: format!("capability:{name}"),
            version: "1".into(),
            side_effect_scope: if read_only { "read" } else { "write" }.into(),
            read_only,
            concurrency_safe: read_only,
            ..Default::default()
        }),
        deferred: Some(DeferredTool {
            capability: name.into(),
            version: "1".into(),
            load_hint: None,
        }),
        ..Default::default()
    }
}
