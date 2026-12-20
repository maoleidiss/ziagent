use super::*;

#[test]
fn diff_view_o1_deltas_and_msgpack_roundtrip() {
    let mut v1 = View { ready: true, ..Default::default() };
    v1.session.session_id = "s-revs".into();
    v1.session.items = Arc::new(vec![
        DisplayItem::User { text: "q1".into(), text_artifact: None, sent_ms: Some(1_700_000_000_123), message_id: Some("m1".into()), client_id: None, attachments: Vec::new(), modes: Vec::new() },
        DisplayItem::Tool {
            call_id: "c1".into(), name: "read".into(), arguments: serde_json::json!({"path": "a.rs"}),
            result: None, text_artifact: None, is_error: false, changes: Vec::new(), attachments: Vec::new(), artifact: None,
            presentation: None, batch_id: None, self_healed: false, live_tail: None, ptc_steps: Vec::new(),
        },
    ]);
    v1.session.item_revs = Some(Arc::new(vec![101u64, 102u64]));
    v1.session.partial_text = "hel".into();

    let first = diff_view(None, &v1, 1).expect("initial snapshot");
    assert!(matches!(first, ViewPatch::Snapshot { seq: 1, .. }));
    assert_eq!(crate::msgpack::from_slice::<ViewPatch>(&crate::msgpack::to_vec(&first).unwrap()).unwrap(), first);
    assert!(diff_view(Some(&v1), &v1.clone(), 2).is_none());

    // Tail bump -> updated_last_item + MessagePack roundtrip
    let mut v2 = v1.clone();
    let mut items2 = (*v2.session.items).clone();
    if let DisplayItem::Tool { result, .. } = &mut items2[1] {
        *result = Some("ok".into());
    }
    v2.session.items = Arc::new(items2);
    v2.session.item_revs = Some(Arc::new(vec![101u64, 103u64]));
    v2.session.partial_text = "hello".into();
    let p2 = diff_view(Some(&v1), &v2, 3).expect("tail bump delta");
    assert_eq!(crate::msgpack::from_slice::<ViewPatch>(&crate::msgpack::to_vec(&p2).unwrap()).unwrap(), p2);
    assert!(matches!(p2, ViewPatch::Delta { ref delta } if delta.updated_last_item.is_some() && delta.appended_items.is_empty()));

    // Non-tail mutation -> full Snapshot
    let mut v3 = v2.clone();
    let mut items3 = (*v3.session.items).clone();
    items3[0] = DisplayItem::User { text: "summary".into(), text_artifact: None, sent_ms: None, message_id: Some("m0".into()), client_id: None, attachments: Vec::new(), modes: Vec::new() };
    v3.session.items = Arc::new(items3);
    v3.session.item_revs = Some(Arc::new(vec![205u64, 103u64]));
    assert!(matches!(diff_view(Some(&v2), &v3, 4), Some(ViewPatch::Snapshot { seq: 4, .. })));
}

#[test]
fn diff_long_text_suffix_first_boundaries() {
    let mut app: Option<String> = None;
    // 相等：不发任何字段。
    assert_eq!(diff_long_text("abc", "abc", &mut app), None);
    assert!(app.is_none());
    // 255B 增长：未达阈值，发送完整新值。
    let p255 = "a".repeat(255);
    let n255 = format!("{p255}b");
    assert_eq!(diff_long_text(&p255, &n255, &mut app), Some(n255.clone()));
    assert!(app.is_none());
    // 256B 纯后缀增长：只发后缀，不发整串。
    let p256 = "a".repeat(256);
    let n256 = format!("{p256}\u{4e2d}\u{1f600}");
    assert_eq!(diff_long_text(&p256, &n256, &mut app), None);
    assert_eq!(app.as_deref(), Some("\u{4e2d}\u{1f600}"));
    app = None;
    // 多字节旧串（86 汉字 = 258B）纯后缀增长，含组合字符后缀。
    let pc = "\u{6587}".repeat(86);
    let nc = format!("{pc}e\u{301}");
    assert_eq!(diff_long_text(&pc, &nc, &mut app), None);
    assert_eq!(app.as_deref(), Some("e\u{301}"));
    app = None;
    // 清空：发送完整空串。
    let p300 = "a".repeat(300);
    assert_eq!(diff_long_text(&p300, "", &mut app), Some(String::new()));
    assert!(app.is_none());
    // 等长修正：发送完整新值。
    let mut corr = p300.clone();
    corr.replace_range(299.., "b");
    assert_eq!(diff_long_text(&p300, &corr, &mut app), Some(corr.clone()));
    assert!(app.is_none());
    // 短串非前缀变化：发送完整新值。
    assert_eq!(diff_long_text("hello", "hellx", &mut app), Some("hellx".to_owned()));
}

#[test]
fn diff_view_long_partial_uses_append_without_full_field() {
    let mut v1 = View { ready: true, ..Default::default() };
    v1.session.session_id = "s-long".into();
    v1.session.partial_text = "a".repeat(300);
    v1.session.partial_reasoning_summary = "r".repeat(300);
    let mut v2 = v1.clone();
    v2.session.partial_text = format!("{}b", v1.session.partial_text);
    v2.session.partial_reasoning_summary = "short".into();
    let p = diff_view(Some(&v1), &v2, 7).expect("delta");
    match p {
        ViewPatch::Delta { delta } => {
            assert!(delta.partial_text.is_none(), "后缀增长不得携带整串字段");
            assert_eq!(delta.partial_text_append.as_deref(), Some("b"));
            assert_eq!(delta.partial_reasoning_summary.as_deref(), Some("short"));
            assert!(delta.partial_reasoning_append.is_none());
        }
        _ => panic!("expected delta"),
    }
}
