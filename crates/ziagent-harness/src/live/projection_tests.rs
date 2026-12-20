use super::*;
use ziagent_core::conversation::{Aside, Author, Entry, STOPPED};
use ziagent_core::message::{AssistantContent, AssistantMessage, MessagePhase, Origin, Reasoning};
use ziagent_runtime::session_log::SessionStore;

#[test]
fn sent_ms_tracks_only_original_user_entries() {
    let mut conv = Conversation::default();
    let summary = conv.dated(500, |c| c.push(Message::user("summary")));
    let mut first = Entry::new(Message::user("before"));
    first.made = Some(123);
    let record = ziagent_memory::Compacted {
        summary,
        replaced_entries: vec![first, Entry::new(Message::user("undated"))],
        ..Default::default()
    };
    conv.add_aside(Aside::new(ziagent_memory::COMPACTED, ziagent_memory::summary_author(), serde_json::json!(record)));
    conv.dated(789, |c| c.push(Message::user("after")));
    conv.push(Entry::new(Message::user(STOPPED)).by(Author::ziagent()));
    let items = project_tail_items(&conv, 10);
    assert_eq!(items.len(), 5);
    let wire = serde_json::json!(items);
    assert_eq!(wire[0]["sent_ms"], 123);
    assert_eq!(wire[2]["text"], "__ZIAGENT_COMPACTED__");
    assert_eq!(wire[3]["sent_ms"], 789);
    for index in [1, 2, 4] {
        assert!(wire[index].get("sent_ms").is_none());
    }
    assert_eq!(serde_json::from_value::<Vec<DisplayItem>>(wire).unwrap(), items);
}

#[test]
fn long_tool_result_can_be_loaded_without_replacing_the_deliverable() {
    use ziagent_core::message::{CallId, ToolName};
    let store = SessionStore(Arc::new(ziagent_memory::MemoryStore::default()));
    let mut conv = Conversation::default();
    let name = ToolName::new("bash").unwrap();
    let tool = AssistantContent::tool_call("c1", name.clone(), serde_json::json!({"command": "test"}));
    let output = serde_json::json!({"job":{"exit_code":0},"output":"line\n".repeat(800)}).to_string();
    conv.push(Message::Assistant(AssistantMessage::new(vec![tool])));
    conv.push(Message::tool_result(CallId::from_wire("c1"), name, &output));
    conv.extend((0..PROJECTION_KEEP_TAIL).map(|_| Message::assistant("recent")));
    let mut slot = None;
    sync_history_projection(&mut slot, &conv, None, Some(&store), "", None, &HashMap::new());
    let proj = slot.as_ref().unwrap();
    let DisplayItem::Tool { result: Some(preview), text_artifact: Some(r), artifact: None, .. } = &proj.items[0] else {
        panic!("missing separate tool text artifact");
    };
    assert!(preview.len() <= PROJECTION_RESULT_CAP);
    assert_eq!(ziagent_memory::read_artifact(&*store.0, r).unwrap(), output.as_bytes());
}

#[test]
fn old_public_text_is_recoverable_and_trimmed_once() {
    let store = SessionStore(Arc::new(ziagent_memory::MemoryStore::default()));
    let mut conv = Conversation::default();
    let summary = "文".repeat(3000);
    let reply = "答".repeat(4000);
    let message = AssistantMessage::new(vec![
        AssistantContent::Reasoning(Reasoning { text: "redacted".into(), redacted: true, ..Default::default() }),
        AssistantContent::reasoning(&summary),
        AssistantContent::text(&reply),
    ]).with_origin(Origin::new("openai_responses", "test", "test")).with_phase(MessagePhase::Commentary);
    conv.push(Message::Assistant(message));
    let short = "a".repeat(4096);
    conv.push(Message::assistant(&short));
    let mut slot = None;
    sync_history_projection(&mut slot, &conv, None, Some(&store), "", None, &HashMap::new());
    let recent = slot.as_ref().unwrap().items.clone();
    assert!(matches!(&recent[1], DisplayItem::Assistant { text, text_artifact: None, .. } if text == &reply));
    conv.extend((0..PROJECTION_KEEP_TAIL).map(|_| Message::assistant("recent")));
    sync_history_projection(&mut slot, &conv, None, Some(&store), "", None, &HashMap::new());
    let proj = slot.as_ref().unwrap();
    for (item, full) in proj.items.iter().zip([format!("{summary}\n"), reply]) {
        let (text, reference) = match item {
            DisplayItem::ReasoningSummary { text, text_artifact: Some(r), .. }
            | DisplayItem::Assistant { text, text_artifact: Some(r), is_milestone: true, .. } => (text, r),
            _ => panic!("missing public text artifact"),
        };
        assert_eq!(text, &full[..full.floor_char_boundary(PROJECTION_PUBLIC_CAP)]);
        assert_eq!(ziagent_memory::read_artifact(&*store.0, reference).unwrap(), full.as_bytes());
    }
    assert!(matches!(&proj.items[2], DisplayItem::Assistant { text, text_artifact: None, .. } if text == &short));
    let revs = proj.item_revs.clone();
    conv.push(Message::user("next"));
    sync_history_projection(&mut slot, &conv, None, Some(&store), "", None, &HashMap::new());
    assert_eq!(&slot.unwrap().item_revs[..revs.len()], revs.as_slice());
    let fallback = project_tail_items(&conv, usize::MAX);
    assert!(matches!(&fallback[0], DisplayItem::ReasoningSummary { text, text_artifact: None, .. }
        if text.len() <= PROJECTION_PUBLIC_CAP && text.ends_with('…')));
}

#[test]
fn compacted_history_expands_after_restart() {
    use ziagent_memory::DirStore;
    let dir = tempfile::tempdir().unwrap();
    let store = DirStore::open(dir.path()).unwrap();
    let mut c = Conversation::default();
    let first = format!("ORIGINAL_ONE{}中段{}END", "文".repeat(500), "字".repeat(500));
    c.push(Message::user(&first));
    c.push(Message::assistant("REPLY_ONE"));
    let second = c.push(Message::user("ORIGINAL_TWO"));
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    let mut st = ziagent_memory::SummaryState::default();
    st.summary = "SUMMARY_ONE".into();
    ziagent_memory::apply_summary(&mut c, Some(second), &st).unwrap();
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    let mut c = Conversation(ziagent_memory::load(&store, "main").unwrap());
    c.push(Message::user("AFTER_ONE"));
    let mut st2 = ziagent_memory::SummaryState::default();
    st2.summary = "SUMMARY_TWO".into();
    let latest_only: Vec<_> = (0..c.messages().len()).filter_map(|i| c.entry(i)).collect();
    let tail = c.push(Message::assistant("KEPT_REPLY"));
    ziagent_memory::apply_summary(&mut c, Some(tail), &st2).unwrap();
    c.extend((0..145).map(|_| Message::assistant("recent")));
    c.push(Message::user("LATEST"));
    assert_eq!(c.id(1), Some(tail));
    let live = project_tail_items(&c, usize::MAX);
    let backing = SessionStore(Arc::new(ziagent_memory::MemoryStore::default()));
    let mut slot = None;
    let cache = std::collections::BTreeMap::from([(c.id(0).unwrap(), latest_only)]);
    sync_history_projection(&mut slot, &c, None, Some(&backing), "main", Some(&cache), &HashMap::new());
    let projected = slot.unwrap();
    let DisplayItem::User { text, text_artifact: Some(reference), .. } = &projected.items[0] else {
        panic!("long input has no recoverable source");
    };
    assert!(text.len() <= PROJECTION_USER_CAP);
    assert_eq!(ziagent_memory::read_artifact(&*backing.0, reference).unwrap(), first.as_bytes());
    assert_eq!(projected.items.len(), live.len());
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    drop(store);
    let log = dir.path().join("logs").join("main.jsonl");
    let raw = std::fs::read_to_string(&log).unwrap();
    for token in ["ORIGINAL_ONE", "REPLY_ONE", "SUMMARY_ONE", "SUMMARY_TWO", "LATEST"] {
        assert!(raw.contains(token), "missing {token} in saved log");
    }
    let reopened = history_items(&log).unwrap();
    for items in [&live[..], &reopened[..]] {
        let texts: Vec<_> = items.iter().filter_map(|it| match it {
            DisplayItem::User { text, .. } | DisplayItem::Assistant { text, .. }
                if text != "__ZIAGENT_COMPACTED__" => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(texts.len(), 151);
        assert_eq!(&texts[..5], &[first.as_str(), "REPLY_ONE", "ORIGINAL_TWO", "AFTER_ONE", "KEPT_REPLY"]);
        assert_eq!(texts.last(), Some(&"LATEST"));
    }
}

#[test]
fn legacy_splice_expands_after_restart() {
    use ziagent_memory::DirStore;
    let dir = tempfile::tempdir().unwrap();
    let store = DirStore::open(dir.path()).unwrap();
    let mut c = Conversation::default();
    c.push(Message::user("ORIGINAL_ONE"));
    c.push(Message::assistant("REPLY_ONE"));
    c.push(Message::user("ORIGINAL_TWO"));
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    let summary = Entry::new(Message::user("LEGACY_SUMMARY")).by(ziagent_memory::summary_author());
    c.splice(..3, [summary], ziagent_memory::summary_author());
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    c.push(Message::user("AFTER_ONE"));
    ziagent_memory::save(&store, "main", &mut c).unwrap();
    drop(store);
    let log = dir.path().join("logs").join("main.jsonl");
    let items = history_items(&log).unwrap();
    let texts: Vec<String> = items.iter().map(|it| match it {
        DisplayItem::User { text, .. } => text.clone(),
        DisplayItem::Assistant { text, .. } => text.clone(),
        _ => String::new(),
    }).collect();
    assert!(texts.iter().any(|t| t.contains("ORIGINAL_ONE")), "missing ORIGINAL_ONE in {texts:?}");
    assert!(texts.iter().any(|t| t.contains("ORIGINAL_TWO")), "missing ORIGINAL_TWO in {texts:?}");
    assert!(texts.iter().any(|t| t.contains("AFTER_ONE")), "missing AFTER_ONE in {texts:?}");
}
