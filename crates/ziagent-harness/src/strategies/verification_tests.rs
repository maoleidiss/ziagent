use super::*;
use crate::quality::project_quality_view;
use std::time::Instant;
use ziagent_core::message::{ToolCall, ToolFunction, ToolName};

fn setup() -> (Runtime, Entity) {
    let mut rt = Runtime::new();
    rt.store.init_resource::<AttemptGuard>();
    let agent = rt.store.spawn();
    ensure(&mut rt, agent);
    (rt, agent)
}

fn settle(rt: &mut Runtime, agent: Entity, name: &str, args: Value, output: ToolOutput, created_at: Instant) {
    let call = ToolCall::from_wire("call", ToolFunction::new(ToolName::new(name).unwrap(), args));
    let outcome = Ok(Answered::ToolResult { result: ToolResult::success(output) });
    let mut facts = ziagent_core::tool::ToolResultContext::default();
    if name == "edit" {
        use ziagent_core::tool::{FileChange, FileState};
        let change = FileChange::modified("lib.rs", 1, 0).with_after(FileState::of(b"data"));
        facts.insert(FilesChanged(vec![change])).unwrap();
    }
    observe(rt, &SettledEffect {
        agent,
        effect_id: EffectId::from_raw(1),
        is_model_call: false,
        is_turn_call: false,
        is_side_call: false,
        is_programmatic: name != "ptc",
        tool_call: Some(&call),
        connection: None,
        kind: None,
        outcome: &outcome,
        facts: Some(&facts),
        retry_verdict: None,
        stream_timing: None,
        execution_duration: None,
        timing: None,
        created_at,
    });
}

fn write(rt: &mut Runtime, agent: Entity) {
    settle(rt, agent, "edit", json!({"path":"lib.rs"}), ToolOutput::text("Edited"), Instant::now());
}

fn completed() -> Value {
    json!({"job":{"status":"completed","exit_code":0,"id":"j"}})
}

#[test]
fn only_fresh_completed_foreground_check_counts() {
    let (mut rt, agent) = setup();
    let before_write = Instant::now();
    write(&mut rt, agent);
    let cmd = json!({"command":"cargo test"});
    let ok = completed();
    settle(&mut rt, agent, "bash", cmd.clone(), ToolOutput::text(ok.to_string()), before_write);
    assert!(!project_quality_view(&rt, agent, &[], 0).verified);
    for (args, out) in [
        (cmd.clone(), json!({})),
        (cmd.clone(), json!({"job":{"id":"j","status":"completed"}})),
        (cmd.clone(), json!({"job":{"id":"j","status":"completed","exit_code":1}})),
        (cmd.clone(), json!({"job":{"id":"j","status":"failed","exit_code":0}})),
        (cmd.clone(), json!({"job":{"id":"j","status":"running"}})),
        (cmd.clone(), json!({"auto_backgrounded":true,"job":ok["job"]})),
        (json!({"command":"cargo test","background":true}), ok.clone()),
        (json!({"command":"cargo test","action":"read"}), ok.clone()),
        (json!({"command":"echo cargo check"}), ok.clone()),
        (json!({"command":"cat test.rs"}), ok.clone()),
        (json!({"command":"cargo test || true"}), ok.clone()),
    ] {
        settle(&mut rt, agent, "bash", args.clone(), ToolOutput::text(out.to_string()), Instant::now());
        assert!(!project_quality_view(&rt, agent, &[], 0).verified, "{args}: {out}");
    }
    settle(&mut rt, agent, "bash", cmd, ToolOutput::text(ok.to_string()), Instant::now());
    assert!(project_quality_view(&rt, agent, &[], 0).verified);
    write(&mut rt, agent);
    assert!(!project_quality_view(&rt, agent, &[], 0).verified);
    settle(&mut rt, agent, "bash", json!({"program":"cargo","args":["check","--offline"]}), ToolOutput::json(ok), Instant::now());
    assert_eq!(project_quality_view(&rt, agent, &[], 0).verification_passes, 2);
}

#[test]
fn script_text_and_counts_are_not_settled_subcalls() {
    let (mut rt, agent) = setup();
    settle(&mut rt, agent, "ptc", json!({"code":"// tools.edit({path:'test.rs'})"}), ToolOutput::json(json!({})), Instant::now());
    assert!(!rt.store.get::<StrategyState>(agent).unwrap().mutated_source_in_turn);
    write(&mut rt, agent);
    settle(&mut rt, agent, "ptc", json!({"code":"await tools.bashSafe({command:'cargo test'})"}), ToolOutput::json(json!({"script":{"tool_calls":{"bash":1}},"result":completed()})), Instant::now());
    assert!(!project_quality_view(&rt, agent, &[], 0).verified);
    settle(&mut rt, agent, "bash", json!({"command":"flutter test"}), ToolOutput::json(completed()), Instant::now());
    assert!(project_quality_view(&rt, agent, &[], 0).verified);
}

#[test]
fn background_job_needs_explicit_completed_check_after_last_edit() {
    let (mut rt, agent) = setup();
    write(&mut rt, agent);
    let pending = json!({"auto_backgrounded":true,"job":{"id":"j","status":"running"}});
    settle(&mut rt, agent, "bash", json!({"command":"go test ./..."}), ToolOutput::json(pending), Instant::now());
    assert!(!project_quality_view(&rt, agent, &[], 0).verified);
    let checks = json!([{"kind":"job_exit","status":"pass","job_id":"j","job_status":"completed","exit_code":0,"expected_code":0}]);
    let report = json!({"evidence_ref":"verify:test:1","checks":checks});
    for fresh in [true, false] {
        if !fresh {
            write(&mut rt, agent);
        }
        settle(&mut rt, agent, "verify", json!({"checks":checks}), ToolOutput::json(report.clone()), Instant::now());
        assert_eq!(project_quality_view(&rt, agent, &[], 0).verified, fresh);
    }
}

#[test]
fn verification_reminder_is_not_a_pass() {
    let (mut rt, agent) = setup();
    rt.store.get_mut::<StrategyState>(agent).unwrap().last_verified_turn = Some(1);
    crate::quality::record_verification_result(&mut rt, agent, false, true);
    let view = project_quality_view(&rt, agent, &[], 0);
    assert_eq!(view.verification_gates, 1);
    assert!(!view.verified);
}

#[test]
fn verify_requires_real_pass_and_coverage() {
    let (mut rt, agent) = setup();
    write(&mut rt, agent);
    let hash = content_hash(b"data").0;
    let file = json!({"kind":"file_hash","status":"pass","path":"lib.rs","observed_hash":hash,"expected_hash":hash});
    for checks in [
        json!([]),
        json!([{"kind":"file_hash","status":"observed","path":"lib.rs"}]),
        json!([{"kind":"job_exit","status":"pass","job_id":"old","exit_code":0,"expected_code":0,"job_status":"completed"}]),
        json!([file,{"status":"stale"}]),
        json!([{"kind":"file_hash","status":"pass","path":"lib.rs","observed_hash":hash,"expected_hash":"ffffffff"}]),
        json!([{"kind":"file_hash","status":"pass","path":"lib.rs","observed_hash":"f".repeat(64),"expected_hash":"f".repeat(64)}]),
        json!([{"kind":"file_hash","status":"pass","path":"other.rs","observed_hash":hash,"expected_hash":hash}]),
        json!([file]),
    ] {
        let pass = checks == json!([file]);
        settle(&mut rt, agent, "verify", json!({"checks":checks}), ToolOutput::json(json!({"evidence_ref":"verify:test:1","checks":checks})), Instant::now());
        assert_eq!(project_quality_view(&rt, agent, &[], 0).verified, pass, "{checks}");
    }
}
