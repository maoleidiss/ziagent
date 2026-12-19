use crate::conversation::pairing::{NO_RESULT_PROVIDED, PairingError, repair, safe_start, validate};
use crate::conversation::{Aside, Author, Change, ChangeRecord, Conversation, Entry, Halt, MessageId, STOPPED};
use crate::message::{AssistantContent, AssistantMessage, CallId, Message, ToolCall, ToolFunction, ToolName, ToolResult, ToolResultContent, UserContent};

fn mid(n: u64) -> MessageId { serde_json::from_value(serde_json::json!(n)).unwrap() }
fn fold(changes: &[ChangeRecord]) -> Conversation {
    let mut c = Conversation::new();
    for ch in changes { c.apply(ch).expect("recorded change fits fold"); }
    c
}
fn tc(id: &str) -> ToolCall {
    ToolCall { id: CallId::from_wire(id), function: ToolFunction::new(ToolName::new("add").unwrap(), serde_json::json!({})), native: None }
}
fn call(id: &str) -> AssistantContent { AssistantContent::ToolCall(tc(id)) }
fn result(id: &str) -> UserContent {
    UserContent::ToolResult(ToolResult { is_error: false, call: CallId::from_wire(id), name: ToolName::new("add").unwrap(), content: vec![ToolResultContent::text("3")] })
}
fn results(ids: &[&str]) -> Message { Message::User { content: ids.iter().map(|i| result(i)).collect() } }
fn assistant(content: Vec<AssistantContent>) -> Message { Message::Assistant(AssistantMessage::new(content)) }

#[test]
fn conversation_outbox_fold_rollback_and_kept_halt() {
    let mut live = Conversation::from_messages([Message::user("hi"), Message::assistant("hey")]);
    live.push(Message::user("do it"));
    live.halt(Halt::Kept);
    let note = live.add_aside(Aside::new("note", Author::plugin("btw"), serde_json::json!({"text": "x"})).after(live.id(1)));
    let scratch = live.add_aside(Aside::new("scratch", Author::ziagent(), serde_json::Value::Null).unsaved());
    live.splice(0..1, [Entry::new(Message::user("summary"))], Author::plugin("compact"));
    let read: Vec<ChangeRecord> = live.unsaved().iter().map(|ch| serde_json::from_str(&serde_json::to_string(ch).unwrap()).unwrap()).collect();
    let folded = fold(&read);
    assert_eq!((&folded, folded.revision()), (&live, live.revision()));
    assert!(live.aside(scratch).is_some() && folded.aside(scratch).is_none());
    assert_eq!(folded.aside_position(folded.aside(note).unwrap()), 2);

    let mut wrong = folded.clone();
    assert!(wrong.apply(&ChangeRecord { change: Change::Splice { from: 0, to: 1, removed: vec![mid(99)], with: vec![] }, by: None, at: None }).is_err());
    assert_eq!(wrong, folded);

    let mut halted = Conversation::from_messages([Message::user("delete it all")]);
    assert!(halted.halt(Halt::Stopped) && !halted.awaits_model());
    halted.push(Message::user("never mind"));
    assert_eq!(halted.entries().nth(1).unwrap().message, &Message::user(STOPPED));

    let mut downgraded = Conversation::from_messages([Message::user("retry after failure")]);
    assert!(downgraded.halt(Halt::Stopped) && downgraded.keep_halted() && !downgraded.keep_halted());
    assert_eq!(downgraded.halted(), Some(Halt::Kept));
    downgraded.push(Message::user("."));
    assert_eq!(downgraded.entries().nth(1).unwrap().message, &Message::user("."));
}

#[test]
fn pairing_validation_repair_and_idempotence() {
    let repairs = |h: &[Message]| {
        let r = repair(h.to_vec()).repairs;
        assert_eq!(validate(h), r.first().cloned().map_or(Ok(()), Err));
        r
    };
    assert_eq!(repairs(&[assistant(vec![call("c1")]), Message::user("no")]), [PairingError::UnansweredToolCall { index: 0, call_id: CallId::from_wire("c1") }]);
    assert_eq!(repairs(&[Message::user("hi"), results(&["ghost"])]), [PairingError::OrphanToolResult { index: 1, call_id: CallId::from_wire("ghost") }]);

    let dup = assistant(vec![call("c1"), call("c1"), call("c2")]);
    assert!(repairs(&[Message::user("go"), dup.clone(), results(&["c2", "c1", "c1"])]).is_empty());
    let short = repair(vec![dup, results(&["c1", "c2"])]);
    assert!(serde_json::to_string(&short.messages[1]).unwrap().contains(NO_RESULT_PROVIDED));

    let win = vec![assistant(vec![call("c1")]), results(&["c1"]), Message::user("n"), results(&["c0"]), assistant(vec![call("c2")]), results(&["c2"])];
    assert_eq!((safe_start(&win, 0), safe_start(&win, 1), safe_start(&win, 4), safe_start(&win, 5)), (0, 4, 4, 6));

    let broken = vec![
        Message::user("q"), assistant(vec![call("c1"), call("c2")]),
        Message::User { content: vec![result("c2"), result("ghost")] },
        assistant(vec![AssistantContent::text("a")]),
        assistant(vec![AssistantContent::text("b"), call("c3")]),
    ];
    let closed = repair(broken).messages;
    assert_eq!(validate(&closed), Ok(()));
    assert_eq!(repair(closed.clone()).messages, closed);
}
