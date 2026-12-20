use super::*;
use ziagent_core::completion::message::{AssistantMessage, Opaque};
use ziagent_core::conversation::{Author, Conversation, Entry, TurnEnd};
use ziagent_memory::MemoryStore;

#[test]
fn hydrate_request_view_restores_offloaded_assistant_opaque() {
    let backing = Arc::new(MemoryStore::default());
    let mut store = EntityStore::default();
    store.insert_resource(SessionStore(backing));

    let agent = store.spawn();
    let large_text = "x".repeat(COLD_ARG_THRESHOLD + 512);
    let big_opaque = Opaque {
        item: serde_json::json!({"Text": large_text}),
        replay: true,
    };

    let mut conv = Conversation::new();
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
    conv.push(Entry::new(Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::Opaque(big_opaque),
    ]))).by(Author::agent("sub", None)));
    conv.end_turn(TurnEnd::Answered { answer: None });
    // Push recent turn so turn 1 falls outside keep_recent_turns = 1
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
    conv.push(Entry::new(Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::text("ok"),
    ]))).by(Author::agent("sub", None)));
    conv.end_turn(TurnEnd::Answered { answer: None });

    store.insert(agent, AgentConversation(conv));
    let freed = offload_cold_conversation(&mut store, agent, 1);
    assert!(freed >= COLD_ARG_THRESHOLD);

    let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
    match &*view.messages()[1] {
        Message::Assistant(a) => match &a.content[0] {
            AssistantContent::Opaque(o) => assert!(o.item.is_null()),
            other => panic!("expected opaque, got {other:?}"),
        },
        other => panic!("expected assistant, got {other:?}"),
    }

    hydrate_request_view(&store, agent, &mut view);
    match &*view.messages()[1] {
        Message::Assistant(a) => match &a.content[0] {
            AssistantContent::Opaque(o) => assert_eq!(o.item["Text"].as_str().unwrap().len(), COLD_ARG_THRESHOLD + 512),
            other => panic!("expected hydrated opaque, got {other:?}"),
        },
        other => panic!("expected assistant, got {other:?}"),
    }

    // 模拟压缩/回退移除了旧消息后，prune_stale_for_agent 必须回收已失效索引，防 999 轮泄漏
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);
    store.insert(agent, AgentConversation(Conversation::new()));
    prune_stale_for_agent(&mut store, agent);
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 0);
}

#[test]
fn cold_offload_then_system_reminder_splice_hydrates_opaque() {
    let dir = std::env::temp_dir().join(format!(
        "ziagent-cold-splice-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut rt = crate::Runtime::new();
    let backing: Arc<dyn ziagent_memory::Store> = Arc::new(MemoryStore::default());
    let _ = std::fs::remove_dir_all(&dir);
    rt.store.insert_resource(SessionStore(backing));

    let agent = rt.store.spawn();
    let big_sig = "sig_".repeat(COLD_ARG_THRESHOLD / 3);
    let opaque = Opaque {
        item: serde_json::json!({ "ziagent_sdk_part": { "ThoughtSignature": big_sig } }),
        replay: true,
    };
    let mut conv = Conversation::new();
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
    conv.push(
        Entry::new(Message::Assistant(AssistantMessage::new(vec![
            AssistantContent::Opaque(opaque),
        ])))
        .by(Author::agent("main", None)),
    );
    conv.end_turn(TurnEnd::Answered { answer: None });
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
    conv.push(
        Entry::new(Message::Assistant(AssistantMessage::new(vec![
            AssistantContent::text("ok"),
        ])))
        .by(Author::agent("main", None)),
    );
    conv.end_turn(TurnEnd::Answered { answer: None });
    rt.store.insert(agent, AgentConversation(conv));

    let freed = offload_cold_conversation(&mut rt.store, agent, 1);
    assert!(freed >= COLD_ARG_THRESHOLD);

    // 模拟追加动态 system-reminder 后再通过 hydrated_request_view 构造模型请求
    {
        let conv = rt.store.get_mut::<AgentConversation>(agent).unwrap();
        conv.0.push(
            Entry::new(Message::user("<system-reminder name=\"test\">x</system-reminder>"))
                .by(Author::plugin("system_reminder")),
        );
    }
    let view = rt.hydrated_request_view(agent).expect("hydrated view");
    match &*view.messages()[1] {
        Message::Assistant(a) => match &a.content[0] {
            AssistantContent::Opaque(o) => {
                assert!(!o.item.is_null(), "opaque must be hydrated before dispatch");
                assert!(o.item["ziagent_sdk_part"]["ThoughtSignature"].is_string());
            }
            other => panic!("expected opaque, got {other:?}"),
        },
        other => panic!("expected assistant, got {other:?}"),
    }
}

#[test]
fn cold_offloaded_base64_image_stores_decoded_bytes_and_hydrates() {
    use base64::Engine as _;
    let backing = Arc::new(MemoryStore::default());
    let mut store = EntityStore::default();
    store.insert_resource(SessionStore(backing.clone()));
    let agent = store.spawn();

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.resize(20 * 1024, 0xAB);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    assert!(b64.len() >= COLD_IMAGE_THRESHOLD);
    let img = Image {
        data: DocumentSourceKind::Base64(b64.clone()),
        media_type: Some(ziagent_core::message::ImageMediaType::PNG),
        detail: None,
        native: None,
    };

    let mut conv = Conversation::new();
    conv.open_turn();
    conv.push(Entry::new(Message::user("look")).by(Author::user()));
    conv.push(
        Entry::new(Message::User {
            content: vec![UserContent::ToolResult(ziagent_core::message::ToolResult {
                call: ziagent_core::message::CallId::from_wire("call_screenshot"),
                name: ziagent_core::message::ToolName::new("desktop_screenshot").unwrap(),
                content: vec![ToolResultContent::Image(img)],
                is_error: false,
            })],
        })
        .by(Author::user()),
    );
    conv.push(
        Entry::new(Message::Assistant(ziagent_core::message::AssistantMessage::new(vec![
            AssistantContent::text("ok"),
        ])))
        .by(Author::agent("main", None)),
    );
    conv.end_turn(TurnEnd::Answered { answer: None });
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
    conv.end_turn(TurnEnd::Answered { answer: None });
    let msg_id = conv.id(1).unwrap();

    store.insert(agent, AgentConversation(conv));
    let freed = offload_cold_conversation(&mut store, agent, 1);
    assert!(freed >= png.len(), "freed={freed} png={} b64={}", png.len(), b64.len());

    // 产物必须存解码后的原始字节而非 Base64 文本(此前存文本导致客户端占位图)。
    let art = store
        .resource::<ColdOffloadIndex>()
        .tool_image_artifact(agent, msg_id, 0, 0)
        .expect("cold image artifact")
        .clone();
    let stored = ziagent_memory::read_artifact(&*backing, &art).expect("read cold artifact");
    assert_eq!(stored, png);
    assert!(!looks_like_legacy_base64_text(&stored));

    // 水合必须原样还原原始 Base64。
    let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
    hydrate_request_view(&store, agent, &mut view);
    match &*view.messages()[1] {
        Message::User { content } => match &content[0] {
            UserContent::ToolResult(tr) => match &tr.content[0] {
                ToolResultContent::Image(restored) => {
                    assert_eq!(restored.data, DocumentSourceKind::Base64(b64))
                }
                other => panic!("expected image, got {other:?}"),
            },
            other => panic!("expected tool result, got {other:?}"),
        },
        other => panic!("expected user message, got {other:?}"),
    }
}

#[test]
fn cold_restore_accepts_legacy_base64_text_artifacts() {
    use base64::Engine as _;
    let backing = Arc::new(MemoryStore::default());
    let session_backing = SessionStore(backing.clone());
    let mut payload = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    payload.resize(1024, 7);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&payload);
    // 旧版产物:内容是 Base64 文本本身。
    let art = ziagent_memory::put_artifact(&*backing, b64.as_bytes(), "image/png").unwrap();
    let mut img = Image {
        data: DocumentSourceKind::Unknown,
        media_type: Some(ziagent_core::message::ImageMediaType::PNG),
        detail: None,
        native: None,
    };
    assert!(restore_image_field(&session_backing, &mut img, &art, false));
    assert_eq!(img.data, DocumentSourceKind::Base64(b64));
}

#[test]
fn prune_stale_for_live_agents_drops_dead_and_compacted_entries() {
    fn conv_with_big_opaque() -> Conversation {
        let large_text = "x".repeat(COLD_ARG_THRESHOLD + 512);
        let big_opaque = Opaque {
            item: serde_json::json!({"Text": large_text}),
            replay: true,
        };
        let mut conv = Conversation::new();
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
        conv.push(
            Entry::new(Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::Opaque(big_opaque),
            ])))
            .by(Author::agent("sub", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        conv.open_turn();
        conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
        conv.push(
            Entry::new(Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::text("ok"),
            ])))
            .by(Author::agent("sub", None)),
        );
        conv.end_turn(TurnEnd::Answered { answer: None });
        conv
    }

    let backing = Arc::new(MemoryStore::default());
    let mut store = EntityStore::default();
    store.insert_resource(SessionStore(backing));
    let a = store.spawn();
    let b = store.spawn();
    store.insert(a, AgentConversation(conv_with_big_opaque()));
    store.insert(b, AgentConversation(conv_with_big_opaque()));
    assert!(offload_cold_conversation(&mut store, a, 1) >= COLD_ARG_THRESHOLD);
    assert!(offload_cold_conversation(&mut store, b, 1) >= COLD_ARG_THRESHOLD);
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 2);

    // 两会话消息都存活：不修剪。
    assert_eq!(prune_stale_for_live_agents(&mut store), 0);
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 2);

    // b 模拟压缩后历史被整体替换：其条目回收，a 不受影响。
    store.insert(b, AgentConversation(Conversation::new()));
    assert_eq!(prune_stale_for_live_agents(&mut store), 1);
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);

    // a 实体直接销毁（未走 retire）：孤儿条目回收。
    assert!(store.despawn(a));
    assert_eq!(prune_stale_for_live_agents(&mut store), 1);
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 0);
}

#[test]
fn tool_text_between_2_and_4_kib_offloads_and_hydrates() {
    let text = "y".repeat(3 * 1024);
    assert!(text.len() >= COLD_TEXT_THRESHOLD && text.len() < 4 * 1024);
    let backing = Arc::new(MemoryStore::default());
    let mut store = EntityStore::default();
    store.insert_resource(SessionStore(backing));
    let agent = store.spawn();

    let mut conv = Conversation::new();
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 1")).by(Author::user()));
    conv.push(
        Entry::new(Message::User {
            content: vec![UserContent::ToolResult(ziagent_core::message::ToolResult {
                call: ziagent_core::message::CallId::from_wire("call_big_text"),
                name: ziagent_core::message::ToolName::new("big_tool").unwrap(),
                content: vec![ToolResultContent::Text(
                    ziagent_core::message::Text::new(text.clone()),
                )],
                is_error: false,
            })],
        })
        .by(Author::user()),
    );
    conv.push(
        Entry::new(Message::Assistant(AssistantMessage::new(vec![
            AssistantContent::text("ok"),
        ])))
        .by(Author::agent("main", None)),
    );
    conv.end_turn(TurnEnd::Answered { answer: None });
    conv.open_turn();
    conv.push(Entry::new(Message::user("turn 2")).by(Author::user()));
    conv.end_turn(TurnEnd::Answered { answer: None });
    store.insert(agent, AgentConversation(conv));

    let freed = offload_cold_conversation(&mut store, agent, 1);
    assert!(freed >= COLD_TEXT_THRESHOLD, "freed={freed}");
    assert_eq!(store.resource::<ColdOffloadIndex>().len(), 1);

    let view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
    match &*view.messages()[1] {
        Message::User { content } => match &content[0] {
            UserContent::ToolResult(tr) => match &tr.content[0] {
                ToolResultContent::Text(t) => {
                    assert!(is_cold_text_placeholder(&t.text), "got {}", t.text)
                }
                other => panic!("expected tool text, got {other:?}"),
            },
            other => panic!("expected tool result, got {other:?}"),
        },
        other => panic!("expected user message, got {other:?}"),
    }

    let mut bytes = 0;
    for _ in 0..3 {
        let mut view = store.get::<AgentConversation>(agent).unwrap().0.request_view();
        hydrate_request_view(&store, agent, &mut view);
        let Message::User { content } = &*view.messages()[1] else { panic!("missing tool turn") };
        let UserContent::ToolResult(tr) = &content[0] else { panic!("missing tool output") };
        let restored = tr.content[0].as_text().unwrap();
        assert_eq!(restored, text);
        bytes += restored.len();
    }
    let resident = store.get::<AgentConversation>(agent).unwrap();
    let Message::User { content } = &*resident.messages()[1] else { panic!("missing tool turn") };
    let UserContent::ToolResult(tr) = &content[0] else { panic!("missing tool output") };
    assert!(is_cold_text_placeholder(tr.content[0].as_text().unwrap()));
    eprintln!("cold tool: source={} offloaded={freed} hydrated={bytes}", text.len());
}
