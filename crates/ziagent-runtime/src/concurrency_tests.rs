use super::*;
use serde_json::json;

#[test]
fn plan_batch_deps_penetrates_tool_search_call_verify() {
    let edit_args = json!({ "path": "sample.ts", "edits": [] });
    let verify_call_args = json!({
        "action": "call",
        "name": "verify",
        "arguments": {
            "checks": [{ "kind": "file_hash", "path": "sample.ts", "expected_hash": "abc" }]
        }
    });
    let edit_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("sample.ts")]));
    let ts_fp = Touches::Reads(Scope::Paths(vec![]));
    let deps = plan_batch_deps(&[
        BatchItem {
            name: "edit",
            args: &edit_args,
            footprint: &edit_fp,
            is_orchestrator: false,
        },
        BatchItem {
            name: "tool_search",
            args: &verify_call_args,
            footprint: &ts_fp,
            is_orchestrator: false,
        },
    ]);
    assert_eq!(deps[0], Vec::<usize>::new());
    assert_eq!(
        deps[1],
        vec![0],
        "tool_search(call, verify) must serialize after edit in the same batch"
    );

    let assessed = assess_tool_effects("tool_search", &verify_call_args, false);
    assert_ne!(assessed.effects, vec![ToolEffect::RuntimeControl]);
}

fn dep_item<'a>(name: &'a str, args: &'a Value, footprint: &'a Touches) -> BatchItem<'a> {
    BatchItem {
        name,
        args,
        footprint,
        is_orchestrator: false,
    }
}

#[test]
fn parallel_loads_gate_indirect_calls_but_not_file_reads() {
    let first = json!({"action":"load","name":"verify"});
    let next = json!({"action":"load","name":"artifact"});
    let call = json!({"action":"call","name":"verify","arguments":{}});
    let read = json!({"path":"doc"});
    let independent = Touches::Reads(Scope::Paths(vec![]));
    let deps = plan_batch_deps(&[
        dep_item("tool_search", &first, &independent),
        dep_item("tool_search", &next, &independent),
        dep_item("read", &read, &independent),
        dep_item("tool_search", &call, &independent),
        dep_item("ptc", &call, &independent),
    ]);
    assert_eq!(deps, vec![vec![], vec![], vec![], vec![0, 1], vec![0, 1]]);
}

#[test]
fn plan_batch_deps_write_file_then_read_dir_has_edge() {
    let write_args = json!({ "path": "src/a.rs" });
    let read_args = json!({ "path": "src" });
    let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
    let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src")]));
    let deps = plan_batch_deps(&[
        dep_item("write", &write_args, &write_fp),
        dep_item("read", &read_args, &read_fp),
    ]);
    assert_eq!(deps[0], Vec::<usize>::new());
    assert_eq!(deps[1], vec![0], "read of ancestor dir src must wait for write src/a.rs");
}

#[test]
fn plan_batch_deps_read_dir_then_write_file_has_edge() {
    let read_args = json!({ "path": "src" });
    let write_args = json!({ "path": "src/a.rs" });
    let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src")]));
    let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
    let deps = plan_batch_deps(&[
        dep_item("read", &read_args, &read_fp),
        dep_item("write", &write_args, &write_fp),
    ]);
    assert_eq!(deps[0], Vec::<usize>::new());
    assert_eq!(deps[1], vec![0], "write src/a.rs must wait for in-flight read of ancestor dir src");
}

#[test]
fn plan_batch_deps_write_dir_then_read_sibling_prefix_no_edge() {
    let write_args = json!({ "path": "src" });
    let read_args = json!({ "path": "src2" });
    let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src")]));
    let read_fp = Touches::Reads(Scope::Paths(vec![PathBuf::from("src2")]));
    let deps = plan_batch_deps(&[
        dep_item("write", &write_args, &write_fp),
        dep_item("read", &read_args, &read_fp),
    ]);
    assert_eq!(deps[0], Vec::<usize>::new());
    assert_eq!(deps[1], Vec::<usize>::new(), "src2 is not overlapped by src (component semantics)");
}

#[test]
fn plan_batch_deps_reads_any_then_write_file_has_edge() {
    let search_args = json!({ "pattern": "x" });
    let write_args = json!({ "path": "src/a.rs" });
    let search_fp = Touches::Reads(Scope::Anything);
    let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
    let deps = plan_batch_deps(&[
        dep_item("search", &search_args, &search_fp),
        dep_item("write", &write_args, &write_fp),
    ]);
    assert_eq!(deps[0], Vec::<usize>::new());
    assert_eq!(deps[1], vec![0], "ReadsAny (search without path) must serialize before a later file write");
}

#[test]
fn plan_batch_deps_mutates_any_depends_on_reads_and_clears_reads_any() {
    let search_args = json!({ "pattern": "x" });
    let bash_args = json!({ "command": "cargo test" });
    let write_args = json!({ "path": "src/a.rs" });
    let search_fp = Touches::Reads(Scope::Anything);
    let bash_fp = Touches::Writes(Scope::Anything);
    let write_fp = Touches::Writes(Scope::Paths(vec![PathBuf::from("src/a.rs")]));
    let deps = plan_batch_deps(&[
        dep_item("search", &search_args, &search_fp),
        dep_item("bash", &bash_args, &bash_fp),
        dep_item("write", &write_args, &write_fp),
    ]);
    assert_eq!(deps[1], vec![0], "MutatesAny must wait for prior ReadsAny");
    assert_eq!(deps[2], vec![1], "after MutatesAny clears ReadsAny, write depends only on the mutate");
}

#[test]
fn independent_reads_only_wait_for_real_conflicts_and_control_dependencies() {
    let empty = json!({});
    let spawn = json!({"action":"spawn"});
    let wait = json!({"action":"wait"});
    let fps: Vec<_> = (0..16).map(|i| Touches::Reads(Scope::Paths(vec![format!("src/{i}.rs").into()]))).collect();
    let write = Touches::Writes(Scope::Paths(vec!["src/5.rs".into()]));
    let mut items: Vec<_> = fps.iter().map(|fp| dep_item("read", &empty, fp)).collect();
    items.push(dep_item("edit", &empty, &write));
    items.push(dep_item("read", &empty, &fps[5]));
    items.push(dep_item("agent", &spawn, &Touches::Independent));
    items.push(dep_item("agent", &spawn, &Touches::Independent));
    items.push(dep_item("agent", &wait, &Touches::Independent));
    let deps = plan_batch_deps(&items);
    assert!(deps[..16].iter().all(Vec::is_empty));
    assert_eq!(deps[16], [5]);
    assert_eq!(deps[17], [16]);
    assert!(deps[18].is_empty() && deps[19].is_empty());
    assert_eq!(deps[20], [18, 19]);
}
