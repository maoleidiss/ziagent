//! Exercise the real agent tool, scheduler, hooks and session store against an offline model.
use super::*;
use crate::compaction::{self, CompactionPreferences, CompactionState};
use crate::test_utils::{open_live, text_turn};
use std::time::{Duration, Instant};
use ziagent_core::completion::Usage;
use ziagent_core::message::{ToolCall, ToolFunction, ToolName};
use ziagent_core::test_utils::{MockCompletionModel, MockStreamEvent};

fn call(rt: &Runtime, root: Entity, seq: u64) -> StatefulCall {
    StatefulCall {
        agent: root,
        agent_id: rt.store.get::<AgentId>(root).unwrap().clone(),
        effect_id: EffectId::from_raw(seq),
        parent: None,
        tool_call: ToolCall::from_wire(
            seq.to_string(),
            ToolFunction::new(ToolName::new("agent").unwrap(), json!({})),
        ),
        in_reply: None,
        execution_ref: None,
    }
}

fn spawn(rt: &mut Runtime, root: Entity, mut params: Value) -> Entity {
    params["action"] = json!("spawn");
    params["task"] = json!({"goal": "verify shared hooks"});
    let req = call(rt, root, 111);
    let args = serde_json::from_value(params).unwrap();
    let res = handle_spawn(rt, &req, &args).unwrap().unwrap();
    find(rt, res["agent_id"].as_str().unwrap()).unwrap()
}

fn finish_child(rt: &mut Runtime, child: Entity) {
    let until = Instant::now() + Duration::from_secs(6);
    while is_target_active(rt, child) {
        assert!(Instant::now() < until, "agent stalled: {}", view(rt, child));
        rt.step().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    maintain(rt);
}

fn acknowledge(rt: &mut Runtime, child: Entity) {
    let task = rt.store.get::<AgentTask>(child).unwrap();
    let caller = find(rt, &task.parent).unwrap();
    consume_waited_handoffs(rt, caller, &[WaitTarget {entity:Some(child), agent_id:id(rt, child), previous:None, initially_active:false}]);
    maintain(rt);
}

fn usage(tokens: u64) -> MockStreamEvent {
    MockStreamEvent::final_response(Usage::default().input_tokens(tokens))
}

#[test]
fn long_workers_compact_during_tool_loop_then_report_once() {
    for life in ["temporary", "session", "fork", "bot"] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("input.txt"), "source marker").unwrap();
        let model = MockCompletionModel::from_stream_turns([
            vec![
                MockStreamEvent::tool_call(
                    "rd",
                    "read",
                    json!({"path":"input.txt", "intent_summary":"读取样例"}),
                ),
                usage(99_000),
            ],
            text_turn(r#"{"goal_contract":"compressed marker"}"#),
            text_turn("worker complete"),
        ]);
        let mut s = open_live(dir.path(), model.clone());
        let rt = s.harness.rt_mut();
        let root = s.agent;
        rt.store.insert(
            root,
            CompactionPreferences {
                context_limit: Some(100_000),
                summary_percent: Some(80),
                ..Default::default()
            },
        );
        let mut params = json!({"lifetime":life});
        if life == "bot" {
            rt.store.resource_mut::<AgentEnvironment>().bot_dir = dir.path().join("bots");
            let folder = bot_folder_in_rt(rt, "project", "worker").unwrap();
            publish_bot_profile(&folder, &BotProfile {schema_version:3,profile:"general".into(),..Default::default()}, false).unwrap();
            params["bot_name"] = json!("worker");
        }
        let child = spawn(rt, root, params);
        assert_eq!(compaction::effective_input_limit(rt, child), Some(100_000));
        assert_eq!(compaction::effective_options(rt, child).summary_percent, 80);
        let names = |e| {
            rt.tools
                .offered(&rt.store, e)
                .0
                .iter()
                .map(|t| t.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(root), names(child));
        finish_child(rt, child);
        let requests = model.requests();
        assert_eq!(
            requests.len(),
            3,
            "{life}: {:?}",
            rt.store.get::<CompactionState>(child)
        );
        assert_eq!(rt.store.get::<CompactionState>(child).unwrap().summaries, 1);
        let resumed = serde_json::to_string(&requests[2].chat_history).unwrap();
        assert!(resumed.contains("compressed marker") && resumed.contains("source marker"));
        let task = rt.store.get::<AgentTask>(child).unwrap();
        assert_eq!(task.report, "worker complete");
        assert_eq!(task.handoffs.len(), 1);
        acknowledge(rt, child);
        assert_eq!(rt.live_agents().contains(&child), matches!(life, "session" | "bot"));
        assert!(!compaction::busy_for(rt, None));
    }
}

#[test]
fn long_session_stays_hot_after_completion_and_reuses_same_entity() {
    let dir = tempfile::tempdir().unwrap();
    let model = MockCompletionModel::from_stream_turns([
        text_turn("last result"),
        text_turn("next result"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    let rt = s.harness.rt_mut();
    let child = spawn(rt, s.agent, json!({"lifetime":"session","handle":"one"}));
    let task = rt.store.get_mut::<AgentTask>(child).unwrap();
    task.active_since -= 3600;
    task.created_at -= 3600;
    finish_child(rt, child);
    acknowledge(rt, child);
    assert!(rt.live_agents().contains(&child));
    let req = call(rt, s.agent, 222);
    let args =
        serde_json::from_value(json!({"action":"followup","agent_id":"@one","text":"continue"}))
            .unwrap();
    let followup = handle_control(rt, &req, &args).unwrap().unwrap();
    assert_eq!(followup["agent_id"], id(rt, child));
    finish_child(rt, child);
    assert!(
        serde_json::to_string(&model.requests()[1].chat_history)
            .unwrap()
            .contains("last result")
    );
    assert_eq!(
        rt.store.get::<AgentTask>(child).unwrap().report,
        "next result"
    );
}

#[test]
fn wait_distinguishes_settled_failures_from_pending_or_successful_workers() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_live(dir.path(), MockCompletionModel::from_stream_turns([text_turn("ok")]));
    let rt = s.harness.rt_mut();
    let req = call(rt, s.agent, 118);
    let mut archive = ArchivedAgents::default();
    for status in ["completed", "cancelled", "failed", "interrupted"] {
        archive.0.insert(status.to_owned(), json!({"agent_id":status, "task":{"status":status}}));
    }
    rt.store.insert(s.agent, archive);
    let wait = serde_json::from_value(json!({"action":"wait","agent_ids":[
        "completed","cancelled","failed","interrupted","failed"
    ]})).unwrap();
    let out = handle_wait(rt, &req, &wait).unwrap().unwrap();
    assert_eq!(out["completed"], json!(["completed","cancelled","failed","interrupted"]));
    assert_eq!(out["unsuccessful"], json!(["cancelled","failed","interrupted"]));
    assert_eq!(out["all_done"], true);
    let single = serde_json::from_value(json!({"action":"wait","agent_id":"failed"})).unwrap();
    assert_eq!(handle_wait(rt, &req, &single).unwrap().unwrap()["timed_out"], false);
}

#[test]
fn delegated_worker_cannot_replace_or_remove_root_plan() {
    let dir = tempfile::tempdir().unwrap();
    let model = MockCompletionModel::from_stream_turns([
        vec![MockStreamEvent::tool_call("set", "todo", json!({"intent_summary":"记录工作步骤", "action":"set", "items":[{"title":"worker"}]})), usage(40)],
        vec![MockStreamEvent::tool_call("del", "todo", json!({"intent_summary":"清理工作步骤", "action":"update", "remove":["root-step"]})), usage(40)],
        text_turn("worker complete"),
    ]);
    let mut s = open_live(dir.path(), model.clone());
    let rt = s.harness.rt_mut();
    let root = s.agent;
    let mut plan = crate::todo::TodoList::default();
    plan.title = "root plan".into();
    plan.revision = 7;
    rt.store.insert(root, plan);
    let child = spawn(rt, root, json!({"lifetime":"session"}));
    finish_child(rt, child);
    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    let history = serde_json::to_string(&requests[2].chat_history).unwrap();
    assert!(history.contains("not set") && history.contains("without removing steps"));
    assert_eq!(rt.store.get::<crate::todo::TodoList>(root).unwrap().revision, 7);
}

#[test]
fn mixed_batch_keeps_successful_ids_and_reports_only_failed_shards() {
    let dir = tempfile::tempdir().unwrap();
    let model = MockCompletionModel::from_stream_turns([text_turn("a"), text_turn("b")]);
    let mut s = open_live(dir.path(), model);
    let rt = s.harness.rt_mut();
    let req = call(rt, s.agent, 117);
    let args = serde_json::from_value(json!({"action":"spawn","batch_tasks":[
        {"goal":"first", "handle":"alpha"}, {"goal":"collision", "handle":"alpha"},
        {"goal":"last", "handle":"beta"}
    ]})).unwrap();
    let result = handle_spawn(rt, &req, &args).unwrap().unwrap();
    assert_eq!(result["count"], 2);
    assert_eq!(result["spawned"][1]["shard"], 3);
    assert_eq!(result["spawned"][0]["handle"], "@alpha");
    assert!(result["spawned"][0].get("task").is_none());
    assert!(result["spawned"][0].get("items").is_none());
    assert_eq!(result["failed"][0]["shard"], 2);
    assert!(result["failed"][0]["error"].as_str().unwrap().contains("taken"));
    let ids: Vec<_> = result["spawned"].as_array().unwrap().iter()
        .map(|v| v["agent_id"].as_str().unwrap()).collect();
    assert_ne!(ids[0], ids[1]);
    let poll = serde_json::from_value(json!({"action":"wait","agent_id":ids[0],"wait_ms":0})).unwrap();
    assert_eq!(handle_wait(rt, &req, &poll).unwrap().unwrap()["timed_out"], true);
    let wait = serde_json::from_value(json!({"action":"wait","agent_ids":ids,"wait_ms":0})).unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        rt.step().unwrap();
        maintain(rt);
        let out = handle_wait(rt, &req, &wait).unwrap().unwrap();
        if out["all_done"] == true {
            assert_eq!(out["completed"], json!(ids));
            break;
        }
        assert!(Instant::now() < until, "wait stalled: {out}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn bot_spawn_binds_existing_project_identity_without_implicit_creation() {
    let dir = tempfile::tempdir().unwrap();
    let model = MockCompletionModel::from_stream_turns([text_turn("done")]);
    let mut s = open_live(dir.path(), model);
    let rt = s.harness.rt_mut();
    rt.store.resource_mut::<AgentEnvironment>().bot_dir = dir.path().join("bots");
    let params = json!({"action":"spawn","task":{"goal":"test"},"lifetime":"bot","bot_scope":"project","bot_name":"sample"});
    let args: AgentArgs = serde_json::from_value(params.clone()).unwrap();
    let req = call(rt, s.agent, 111);
    let folder = bot_folder_in_rt(rt, "project", "sample").unwrap();
    assert_eq!(args.lifetime.as_deref(), Some("bot"));
    assert!(!folder.exists(), "unexpected Bot path: {folder:?}");
    let missing = handle_spawn(rt, &req, &args);
    assert!(missing.is_err(), "unexpected result: {missing:?}");
    assert!(!folder.exists());
    publish_bot_profile(
        &folder,
        &BotProfile {
            schema_version: 3,
            profile: "general".into(),
            context_limit: Some(125_000),
            ..Default::default()
        },
        false,
    )
    .unwrap();
    let child = spawn(rt, s.agent, params);
    assert_eq!(rt.store.get::<BotIdentity>(child).unwrap().name, "sample");
    assert_eq!(compaction::effective_input_limit(rt, child), Some(125_000));
    assert!(
        serde_json::from_value::<AgentArgs>(json!({"action":"status","bot_name":"sample"}))
            .is_err()
    );
}
