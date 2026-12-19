use super::*;
use ziagent_core::{
    completion::{AssistantContent, AssistantMessage},
    message::ToolName,
};

fn batch(c: &mut Conversation, calls: &[(&str, &str, &str, bool)]) {
    let tools = calls
        .iter()
        .map(|&(id, name, path, _)| {
            AssistantContent::tool_call(
                id,
                ToolName::new(name).unwrap(),
                serde_json::json!({"path":path}),
            )
        })
        .collect();
    c.push(ChatMessage::Assistant(AssistantMessage::new(tools)));
    for &(id, name, _, failed) in calls {
        let mut result = ChatMessage::tool_result(
            CallId::from_wire(id),
            ToolName::new(name).unwrap(),
            "sk-test-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        );
        if let ChatMessage::User { content } = &mut result
            && let UserContent::ToolResult(r) = &mut content[0]
        {
            r.is_error = failed;
        }
        c.push(result);
    }
}

fn observed(c: &Conversation, outcome: &str) -> Option<ExperienceEntry> {
    let mut signals = TurnSignals::default();
    for entry in c.entries() {
        signals.observe(entry);
    }
    signals.experience(outcome, 1)
}

#[test]
fn sibling_results_never_recover_regardless_of_receipt_order() {
    let mut calls = [
        ("a", "edit", "app", true),
        ("b", "edit", "rc", false),
        ("c", "edit", "app", false),
    ];
    for _ in 0..2 {
        let mut c = Conversation::default();
        batch(&mut c, &calls);
        let e = observed(&c, "answered").unwrap();
        assert_eq!(e.pattern_key, "pitfall:edit");
        assert_eq!(e.reward, 0.0);
        assert!(e.recovery_sequence.is_empty() && e.skill_coverage.is_empty());
        assert!(!e.error_signatures[0].contains("sk-test-"));
        batch(&mut c, &calls);
        assert_eq!(observed(&c, "answered").unwrap().pattern_key, "pitfall:edit");
        calls.reverse();
    }
}

#[test]
fn only_subsequent_same_target_is_a_lead_and_a_new_failure_revokes_it() {
    let mut c = Conversation::default();
    batch(&mut c, &[("1", "edit", "app", true)]);
    batch(
        &mut c,
        &[("1", "read", "app", false), ("2", "edit", "rc", false)],
    );
    assert_eq!(
        observed(&c, "answered").unwrap().pattern_key,
        "pitfall:edit"
    );
    batch(&mut c, &[("1", "edit", "app", false)]);
    let candidate = observed(&c, "answered").unwrap();
    assert_eq!(candidate.pattern_key, "retry_candidate:edit:edit");
    assert_eq!(candidate.reward, 0.0);
    assert!(candidate.recovery_sequence.is_empty());
    assert!(candidate.summary.contains("待复验"));
    assert_eq!(observed(&c, "stopped").unwrap().pattern_key, "pitfall:edit");
    batch(&mut c, &[("1", "edit", "app", true)]);
    assert_eq!(
        observed(&c, "answered").unwrap().pattern_key,
        "pitfall:edit"
    );
}

#[test]
fn discovery_and_script_text_are_not_skill_contributions() {
    let mut c = Conversation::default();
    batch(
        &mut c,
        &[
            ("1", "tool_search", "tool", false),
            ("2", "artifact", "query", false),
            ("3", "probe", "session", false),
        ],
    );
    assert!(observed(&c, "answered").is_none());
    let name = ToolName::new("ptc").unwrap();
    for dry_run in [true, false] {
        let call = AssistantContent::tool_call(
            "p",
            name.clone(),
            serde_json::json!({"code":"// skills.example()", "dry_run":dry_run}),
        );
        c.push(ChatMessage::Assistant(AssistantMessage::new(vec![call])));
        c.push(ChatMessage::tool_result(
            CallId::from_wire("p"),
            name.clone(),
            "ok",
        ));
        let e = observed(&c, "answered");
        if dry_run {
            assert!(e.is_none());
        } else {
            let e = e.unwrap();
            assert_eq!(e.pattern_key, "workflow:ptc");
            assert!(e.skill_coverage.is_empty());
            assert_eq!(e.reward, 0.0);
        }
    }
}
