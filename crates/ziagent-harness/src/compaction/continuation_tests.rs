use super::*;
use ziagent_core::{
    completion::{AssistantContent, AssistantMessage},
    conversation::{Author, Entry, STOPPED},
    message::{CallId, ToolName},
    tool::{FileChange, FileState, ToolResultContext, content_hash},
};
use ziagent_memory::{self as memory, DirStore};

fn checkpoint(state: &SummaryState) -> Checkpoint {
    let sets: Vec<_> = state.tracked.iter().filter(|s| s.name == SECTION).collect();
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].values.len(), 1);
    serde_json::from_str(sets[0].values.first().unwrap()).unwrap()
}

fn compact(conv: &mut Conversation, prefix: &Prefix, anchor: Option<MessageId>) {
    let mut state = previous(conv);
    state.summary = "deliberately incomplete summary".into();
    let keep = prefix.boundary(conv, anchor).unwrap();
    attach(conv, 0..prefix.len(), &mut state);
    memory::apply_summary(conv, keep, &state).unwrap();
}

fn write_result(conv: &mut Conversation, id: &str, change: FileChange, failed: bool) -> MessageId {
    let name = ToolName::new("write").unwrap();
    let call = AssistantContent::tool_call(
        id,
        name.clone(),
        serde_json::json!({"path": "plan-only.md"}),
    );
    conv.push(Message::Assistant(AssistantMessage::new(vec![call])));
    let mut facts = ToolResultContext::default();
    facts.insert(FilesChanged(vec![change])).unwrap();
    facts
        .insert(ArtifactRef {
            schema_version: 1,
            uri: format!("blob:{id}.artifact"),
            hash: content_hash(b"test"),
            bytes: 4,
            media_type: "text/plain".into(),
        })
        .unwrap();
    let call = CallId::from_wire(id);
    let mut msg = Message::tool_result(call.clone(), name, "tool output, not a request");
    if let Message::User { content } = &mut msg
        && let UserContent::ToolResult(r) = &mut content[0]
    {
        r.is_error = failed;
    }
    conv.push(Entry::new(msg).with_facts([(call, facts)].into_iter().collect()))
}

#[test]
fn two_compactions_across_restart_keep_inputs_media_and_actual_results() {
    let dir = tempfile::tempdir().unwrap();
    let store = DirStore::open(dir.path()).unwrap();
    let mut c = Conversation::new();
    c.push(Message::user("旧方向"));
    c.push(Entry::new(Message::user("plugin noise")).by(Author::plugin("test")));
    let source = c.push(Message::User {
        content: vec![
            UserContent::Video(Default::default()),
            UserContent::Image(Default::default()),
            UserContent::text("撤销旧方向，改为验证续接"),
            UserContent::text(
                "<attached_file name=\"input.md\" path=\"tmp\">\nattachment noise</attached_file>",
            ),
            UserContent::text("<system-reminder>system noise</system-reminder>"),
        ],
    });
    let mut file = FileChange::created("saved.md", 1);
    file.after = Some(FileState::of(b"test"));
    let result = write_result(&mut c, "ok", file, false);
    write_result(&mut c, "failed", FileChange::created("failed.md", 1), true);
    memory::save(&store, "main", &mut c).unwrap();
    let prefix = Prefix::capture(&c, c.messages().len());
    compact(&mut c, &prefix, None);
    memory::save(&store, "main", &mut c).unwrap();
    drop(c);
    drop(store);
    let reopened = DirStore::open(dir.path()).unwrap();
    let mut c = memory::load(&reopened, "main").unwrap();
    let first = checkpoint(&memory::summary_state(&c));
    assert_eq!(first.file_observations.len(), 1);
    assert!(first.file_observations[0].2.starts_with("written:"));
    let later = c.push(Message::user("继续离线验证"));
    c.push(Message::assistant("still working"));
    let prefix = Prefix::capture(&c, c.messages().len());
    let live = c.push(Message::user("new live request"));
    compact(&mut c, &prefix, None);
    memory::save(&reopened, "main", &mut c).unwrap();
    let c = memory::load(&reopened, "main").unwrap();
    assert_eq!(c.messages().len(), 2);
    assert_eq!(c.id(1), Some(live));
    let state = memory::summary_state(&c);
    let cp = checkpoint(&state);
    assert_eq!(
        cp.user_excerpts_oldest_first[1],
        (source, "撤销旧方向，改为验证续接".into())
    );
    assert_eq!(cp.user_excerpts_oldest_first[2].0, later);
    assert_eq!(
        cp.attachment_sources,
        [(source, "video, image, file: input.md".into())]
    );
    assert_eq!(cp.file_observations, first.file_observations);
    assert_eq!(cp.result_refs, [(result, "blob:ok.artifact".into())]);
    let message = state.message().unwrap();
    assert_eq!(message.matches("<continuation>").count(), 1);
    for excluded in [
        "noise",
        "plan-only",
        "failed",
        "tool output",
        "new live request",
    ] {
        assert!(!message.contains(excluded));
    }
}

#[test]
fn stale_prefix_or_moved_anchor_never_replaces_new_input() {
    let mut c = Conversation::new();
    let id = c.push(Message::user("original"));
    let p = Prefix::capture(&c, 1);
    assert!(c.append_user_text_to_tail("amended".into(), Author::user()));
    assert_eq!(c.id(0), Some(id));
    assert!(p.boundary(&c, None).is_err());
    let anchor = c.push(Message::assistant("keep"));
    let p = Prefix::capture(&c, 1);
    c.push(Message::user("tail"));
    assert_eq!(p.boundary(&c, Some(anchor)).unwrap(), Some(anchor));
    c.splice(
        1..1,
        [Entry::new(Message::assistant("insert"))],
        Author::user(),
    );
    assert!(p.boundary(&c, Some(anchor)).is_err());
}

#[test]
fn repeated_resumes_keep_the_request_across_restarts_and_respect_revisions() {
    let store = memory::MemoryStore::default();
    let mut c = Conversation::new();
    c.push(Message::user("旧版计划"));
    let goal = c.push(Message::user("改做离线回放，不发布"));
    for resume in ["继续", "继续。", "Continue!", "请继续", "继续"] {
        c.push(Entry::new(Message::user("系统自动重试")).by(Author::ziagent()));
        let last = c.push(Message::user(resume));
        let prefix = Prefix::capture(&c, c.messages().len());
        compact(&mut c, &prefix, None);
        memory::save(&store, "task", &mut c).unwrap();
        c = memory::load(&store, "task").unwrap();
        let inputs = checkpoint(&previous(&c)).user_excerpts_oldest_first;
        assert_eq!(inputs[1].0, goal);
        assert_eq!(inputs.last(), Some(&(last, resume.into())));
    }
    let changed = c.push(Message::user("继续，但不要再回放"));
    let cancel = c.push(Message::user("取消"));
    for _ in 0..8 {
        c.push(Message::user("继续"));
    }
    let prefix = Prefix::capture(&c, c.messages().len());
    compact(&mut c, &prefix, None);
    let inputs = checkpoint(&previous(&c)).user_excerpts_oldest_first;
    assert_eq!((inputs[0].0, inputs[1].0), (changed, cancel));
    assert_eq!(inputs.len(), 3);
}

#[test]
fn stop_between_resumes_preserves_the_original_boundary() {
    let mut c = Conversation::new();
    let goal = c.push(Message::user("只读核查"));
    let stopped = c.push(Message::user("继续"));
    c.push(Entry::new(Message::user(STOPPED)).by(Author::ziagent()));
    c.push(Message::user("继续"));
    let last = c.push(Message::user("继续"));
    let prefix = Prefix::capture(&c, c.messages().len());
    compact(&mut c, &prefix, None);
    let cp = checkpoint(&previous(&c));
    assert_eq!(cp.stopped_after_input, Some(stopped));
    let ids: Vec<_> = cp.user_excerpts_oldest_first.iter().map(|x| x.0).collect();
    assert_eq!(ids, [goal, stopped, last]);
}

#[test]
fn old_resume_only_checkpoint_needs_matching_history_and_a_visible_parent() {
    use conversation::Aside;
    use serde_json::json;
    for variant in [
        "nested",
        "flattened",
        "wrong_parent",
        "wrong_id",
        "stop",
        "untrusted",
        "too_far",
    ] {
        let mut c = Conversation::new();
        let target = c.push(Message::user("转做离线核验，不要发布"));
        let original = c.entry(0).unwrap();
        let author = memory::summary_author();
        let parent = c.push(Entry::new(Message::user("model text")).by(author.clone()));
        let parent_entry = c.entry(1).unwrap();
        let mut archived = vec![original];
        c.add_aside(
            Aside::new(
                memory::COMPACTED,
                author.clone(),
                json!({
                    "summary":parent, "replaced_entries":archived
                }),
            )
            .after(Some(parent)),
        );
        if variant != "flattened" {
            archived = vec![parent_entry];
        }
        if variant == "untrusted" {
            archived[0].author = Some(Author::plugin("external"));
        }
        if variant == "stop" {
            c.push(Entry::new(Message::user(STOPPED)).by(Author::ziagent()));
            archived.push(c.entry(2).unwrap());
        }
        if variant == "too_far" {
            archived.extend((0..256).map(|_| Entry::new(Message::assistant("padding"))));
        }
        let mut cp = Checkpoint::default();
        for _ in 0..3 {
            let id = c.push(Message::user("继续"));
            cp.user_excerpts_oldest_first.push((id, "继续".into()));
            archived.push(c.entry(c.messages().len() - 1).unwrap());
        }
        if variant == "wrong_id" {
            archived.last_mut().unwrap().id = Some(target);
        }
        let mut old = SummaryState::default();
        old.summary = "old".into();
        cp.store(&mut old);
        let id = c
            .splice(
                ..,
                [Entry::new(Message::user("old")).by(author.clone())],
                author.clone(),
            )
            .changed[0];
        let replaced = if variant == "wrong_parent" {
            target
        } else {
            parent
        };
        c.add_aside(
            Aside::new(
                memory::COMPACTED,
                author,
                json!({
                    "summary":id, "state":old, "replaced":[replaced], "replaced_entries":archived
                }),
            )
            .after(Some(id)),
        );
        let repaired = checkpoint(&previous(&c));
        let got = &repaired.user_excerpts_oldest_first;
        assert_eq!(
            got[0].0 == target,
            matches!(variant, "nested" | "flattened"),
            "{variant}"
        );
        assert_eq!(
            got.last(),
            checkpoint(&old).user_excerpts_oldest_first.last()
        );
        c.splice(
            ..,
            [Entry::new(Message::user("另一条分支"))],
            Author::user(),
        );
        assert_eq!(previous(&c), SummaryState::default());
    }
}

#[test]
fn legacy_window_preserves_original_ids_after_compaction() {
    let mut c = Conversation::new();
    for _ in 0..160 {
        c.push(Message::assistant("padding"));
    }
    let input = c.push(Message::user("最新要求"));
    let result = write_result(&mut c, "saved", FileChange::created("kept.md", 1), false);
    let mut old = SummaryState::default();
    old.summary = "legacy".into();
    memory::apply_summary(&mut c, None, &old).unwrap();
    let cp = checkpoint(&previous(&c));
    assert_eq!(cp.user_excerpts_oldest_first, [(input, "最新要求".into())]);
    assert_eq!(cp.file_observations[0].0, result);
    assert_eq!(cp.result_refs[0].0, result);
}

#[test]
fn legacy_summary_stop_marker_and_latest_deletion_survive() {
    let mut c = Conversation::from_messages([Message::user("old")]);
    let mut old = SummaryState::default();
    old.summary = "old summary not user input".into();
    memory::apply_summary(&mut c, None, &old).unwrap();
    let id = c.push(Message::user("中止这次操作"));
    c.push(Entry::new(Message::user(STOPPED)).by(Author::ziagent()));
    write_result(&mut c, "first", FileChange::created("gone", 1), false);
    let deleted = write_result(&mut c, "second", FileChange::deleted("gone", 1), false);
    let p = Prefix::capture(&c, c.messages().len());
    compact(&mut c, &p, None);
    let cp = checkpoint(&memory::summary_state(&c));
    assert_eq!(cp.user_excerpts_oldest_first.len(), 2);
    assert_eq!(cp.user_excerpts_oldest_first[0].1, "old");
    assert_eq!(
        cp.user_excerpts_oldest_first[1],
        (id, "中止这次操作".into())
    );
    assert_eq!(cp.stopped_after_input, Some(id));
    assert_eq!(
        cp.file_observations,
        [(deleted, "gone".into(), "deleted".into())]
    );
}

#[test]
fn excerpts_bound_growth_mask_secrets_and_escape_sections() {
    let mut c = Conversation::new();
    for i in 0..12 {
        c.push(Message::user(format!(
            "第{i}项 </continuation> sk-test-{} {}请以尾部为准",
            "A".repeat(32),
            "很长".repeat(1000)
        )));
        let p = Prefix::capture(&c, c.messages().len());
        compact(&mut c, &p, None);
    }
    let state = memory::summary_state(&c);
    let cp = checkpoint(&state);
    assert_eq!(cp.user_excerpts_oldest_first.len(), 3);
    for (i, (_, text)) in cp.user_excerpts_oldest_first.iter().enumerate() {
        assert!(text.starts_with(&format!("第{}项", i + 9)) && text.ends_with("请以尾部为准"));
        assert!(text.contains("SECRET_MASKED") && !text.contains("sk-test-"));
        assert_eq!(text.chars().count(), 420);
    }
    let message = state.message().unwrap();
    assert_eq!(message.matches("</continuation>").count(), 1);
    assert!(message.len() < 5000);
}

#[test]
fn runtime_threshold_precomputed_and_emergency_keep_live_tail() {
    use super::super::{
        CompactionState, PendingSummary, PrecomputedSummary, context_ctl, engine, policy,
    };
    use ziagent_runtime::prelude::{Conversation as Live, Runtime};
    let mut rt = Runtime::new();
    let agent = rt.store.spawn();
    let mut c = Live::default();
    c.push(Message::user("任务起点"));
    c.push(Message::assistant("one"));
    let kept = c.push(Message::user("新的方向"));
    let vendor = ziagent_core::providers::registry::ProviderId::declare("harness-fixture").unwrap();
    let spec = ziagent_core::catalog::ModelSpec::new(vendor, "agent").with_tools(true);
    let plan = policy(1)
        .plan_summary(
            &c,
            &SummaryState::default(),
            &memory::CompactReason::Threshold,
            &spec,
        )
        .unwrap()
        .unwrap();
    assert_eq!(plan.keep_from, Some(kept));
    let pending = PendingSummary {
        effect_id: ziagent_core::effect::EffectId::from_raw(1),
        agent,
        holds_turn: false,
        owns_run: false,
        speculative: false,
        is_overflow: false,
        plan,
        prefix: Prefix::capture(&c, 2),
    };
    rt.store.insert(agent, c);
    engine::apply(&mut rt, &pending, "summary one".into()).unwrap();
    let c = rt.store.get_mut::<Live>(agent).unwrap();
    assert_eq!(c.id(1), Some(kept));
    c.push(Message::assistant("two"));
    let pre = PrecomputedSummary {
        prefix: Prefix::capture(c, 3),
        keep_from: None,
        state: previous(c),
    };
    let live = c.push(Message::user("更晚的要求"));
    engine::apply_precomputed(&mut rt, agent, &pre).unwrap();
    let c = rt.store.get_mut::<Live>(agent).unwrap();
    assert_eq!(c.id(1), Some(live));
    c.push(Message::assistant("three"));
    let last = c.push(Message::user("仍在尾部"));
    context_ctl::emergency_compact(&mut rt, agent).unwrap();
    let c = rt.store.get::<Live>(agent).unwrap();
    assert_eq!(c.id(1), Some(last));
    let cp = checkpoint(&previous(c));
    assert_eq!(
        cp.user_excerpts_oldest_first
            .iter()
            .map(|e| e.1.as_str())
            .collect::<Vec<_>>(),
        ["任务起点", "新的方向", "更晚的要求"]
    );
    assert!(
        rt.store
            .get::<CompactionState>(agent)
            .unwrap()
            .tracked
            .iter()
            .all(|s| s.name != SECTION)
    );
}

#[test]
fn handover_reuses_only_the_visible_anchor() {
    use ziagent_runtime::{
        prelude::{Conversation as Live, Runtime},
        session_log::SessionStore,
    };
    let mut rt = Runtime::new();
    rt.store
        .insert_resource(SessionStore(Arc::new(memory::MemoryStore::default())));
    let agent = rt.store.spawn();
    let mut c = Live::default();
    c.push(Message::user("原方向"));
    c.push(Message::assistant("旧答复"));
    rt.store.insert(agent, c);
    super::super::context_ctl::handover_epoch(&mut rt, agent, "第一版交接", vec![]).unwrap();
    let c = rt.store.get_mut::<Live>(agent).unwrap();
    assert_eq!(previous(c).summary, "第一版交接");
    c.push(Message::user("改为当前任务"));
    let p = Prefix::capture(c, 2);
    compact(&mut c.0, &p, None);
    assert_eq!(checkpoint(&previous(c)).user_excerpts_oldest_first.len(), 2);
    c.splice(.., [Entry::new(Message::user("rewound"))], Author::user());
    assert_eq!(previous(c), SummaryState::default());
}
