use super::*;
use std::ffi::{CStr, CString};

#[tokio::test]
async fn event_hub_push_control_and_c_abi_safety() {
    let client = MobileNetClient::new();
    client.events.push_all(r#"{"type":"ping","id":1}"#);
    assert!(client.poll_event(0, 0).unwrap().contains("\"id\":1"));
    assert!(client.poll_event(1, 0).unwrap().contains("\"id\":1"));

    for _ in 0..16 { client.events.push_all(r#"{"type":"ping","k":1}"#); }
    client.events.push_all(r#"{"type":"delta","session_id":"s1","delta":{"seq":1,"seq_min":1,"partial_text_append":"A"}}"#);
    client.events.push_all(r#"{"type":"delta","session_id":"s1","delta":{"seq":2,"seq_min":2,"partial_text_append":"B","partial_reasoning_append":"R"}}"#);
    client.events.push_all(r#"{"type":"delta","session_id":"s1","delta":{"seq":4,"seq_min":4,"partial_text_append":"GAP"}}"#);
    let _ = client.poll_batch(1, 0, 16);
    let merged_batch = client.poll_batch(1, 0, 8);
    assert_eq!(merged_batch.len(), 2);
    let m0: Value = serde_json::from_str(&merged_batch[0]).unwrap();
    assert_eq!((m0["delta"]["seq_min"].as_u64(), m0["delta"]["seq"].as_u64(), m0["delta"]["partial_text_append"].as_str()), (Some(1), Some(2), Some("AB")));

    unsafe {
        ffi::zi_net_free_str(std::ptr::null_mut());
        assert_eq!(ffi::zi_net_configure(std::ptr::null()), -1);
    }
    let bad_qr = CString::new("{invalid").unwrap();
    let dev = CString::new("Pixel").unwrap();
    let pair_ptr = unsafe { ffi::zi_net_pair_qr(bad_qr.as_ptr(), dev.as_ptr()) };
    let pair_out = unsafe { CStr::from_ptr(pair_ptr) }.to_str().unwrap().to_owned();
    unsafe { ffi::zi_net_free_str(pair_ptr) };
    assert!(pair_out.contains("\"ok\":false"));

    let (m, p) = (CString::new("GET").unwrap(), CString::new("/health").unwrap());
    let mut out_len = 0usize;
    let rpc_ptr = unsafe { ffi::zi_net_rpc(m.as_ptr(), p.as_ptr(), std::ptr::null(), std::ptr::null(), 0, &mut out_len) };
    assert!(!rpc_ptr.is_null() && out_len >= 6);
    unsafe { ffi::zi_net_free_bytes(rpc_ptr, out_len); }
}

#[test]
fn inactive_batch_waits_for_timeout_and_foreground_snapshot() {
    let client = MobileNetClient::new_loopback_for_test();
    client.events.push_all("before");
    client.set_ui_active(false);
    client.events.push_all("background");
    assert!(client.poll_batch(1, 0, 32).is_empty());
    assert_eq!(client.poll_batch(0, 0, 32), ["before", "background"]);
    let start = Instant::now();
    assert!(client.poll_batch(1, 60, 32).is_empty());
    assert!(start.elapsed() >= Duration::from_millis(45));
    std::thread::scope(|s| {
        let reader = s.spawn(|| client.poll_batch(1, 5000, 32));
        std::thread::sleep(Duration::from_millis(30));
        client.set_ui_active(true);
        let batch = reader.join().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&batch[0]).unwrap()["type"], "telemetry");
        assert!(start.elapsed() < Duration::from_secs(3));
    });
}

#[tokio::test]
async fn resume_without_ui_snapshot_does_not_inherit_background_revision() {
    let client = MobileNetClient::new_loopback_for_test();
    *client.config.lock().await = Some(serde_json::from_value(json!({
        "peer_endpoint_id":"a", "device_token":"fixture"
    })).unwrap());
    client.subscribe_session_with_rev(Some("s".into()), Some(21)).await;
    let (tx, mut rx) = mpsc::channel(2);
    assert_eq!(client.prepare_push(0, &tx).await.unwrap().known_rev, Some(21));
    client.subscribe_session(Some("s".into())).await;
    assert!(rx.try_recv().unwrap()["known_rev"].is_null());
    assert_eq!(client.prepare_push(0, &tx).await.unwrap().known_rev, None);
}

#[tokio::test]
async fn push_eof_reuses_quic_and_backs_off_until_authenticated() {
    let (server, ..) = MobileNetClient::bind_endpoint(true, None).await.unwrap();
    let (phone, ..) = MobileNetClient::bind_endpoint(true, None).await.unwrap();
    let (outgoing, incoming) = tokio::join!(
        phone.connect(server.addr(), ZI_MOBILE_ALPN),
        async { server.accept().await.unwrap().await.unwrap() }
    );
    let conn = outgoing.unwrap();
    let client = Arc::new(MobileNetClient::new_loopback_for_test());
    let peer = server.id().to_string();
    *client.config.lock().await = Some(serde_json::from_value(json!({
        "peer_endpoint_id":peer, "device_token":"fixture"
    })).unwrap());
    client.conns.lock().await.insert(peer, conn.clone());
    *client.conn.lock().await = Some(conn.clone());
    let me = client.clone();
    let supervisor = tokio::spawn(async move { me.supervisor_loop().await });
    for min_wait in [0, 200, 430] {
        let start = Instant::now();
        let (mut send, _recv) = tokio::time::timeout(Duration::from_secs(3), incoming.accept_bi()).await.unwrap().unwrap();
        assert!(start.elapsed() >= Duration::from_millis(min_wait));
        assert!(!client.telemetry().state.eq("connected"));
        assert_eq!(client.conn.lock().await.as_ref().unwrap().stable_id(), conn.stable_id());
        if min_wait == 430 {
            ziagent_iroh_wire::write_len_prefixed_json(&mut send, &json!({"type":"hello"})).await.unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while client.telemetry().state != "connected" { tokio::task::yield_now().await; }
            }).await.unwrap();
            client.set_ui_active(false);
            client.set_ui_active(true);
            assert!(conn.close_reason().is_none());
        }
        send.finish().unwrap();
    }
    supervisor.abort();
    let _ = supervisor.await;
    client.disconnect().await;
}

#[test]
fn merge_direct_addrs_fresh_first_dedup_cap() {
    let merged = merge_direct_addrs(
        &["1.1.1.1:1".to_owned(), "2.2.2.2:2".to_owned()],
        &["2.2.2.2:2".to_owned(), " 3.3.3.3:3 ".to_owned(), String::new()],
    );
    assert_eq!(merged, vec!["2.2.2.2:2", "3.3.3.3:3", "1.1.1.1:1"]);
    let many: Vec<String> = (0..10).map(|i| format!("10.0.0.{i}:9")).collect();
    assert_eq!(merge_direct_addrs(&[], &many).len(), 6);
}

#[test]
fn coalesce_rejects_cross_epoch_deltas() {
    let prev = r#"{"type":"delta","session_id":"s1","delta":{"seq":1,"seq_min":1,"subscription_epoch":7,"partial_text_append":"A"}}"#;
    let next_other = r#"{"type":"delta","session_id":"s1","delta":{"seq":2,"seq_min":2,"subscription_epoch":8,"partial_text_append":"B"}}"#;
    let next_same = r#"{"type":"delta","session_id":"s1","delta":{"seq":2,"seq_min":2,"subscription_epoch":7,"partial_text_append":"B"}}"#;
    assert!(try_coalesce_delta_json(prev, next_other).is_none());
    let merged = try_coalesce_delta_json(prev, next_same).expect("same epoch must merge");
    let v: Value = serde_json::from_str(&merged).unwrap();
    assert_eq!(v["delta"]["partial_text_append"].as_str(), Some("AB"));
    assert_eq!(v["delta"]["subscription_epoch"].as_u64(), Some(7));
}

#[tokio::test]
async fn switching_hosts_drops_old_writer_and_restores_only_current_subscription() {
    let client = Arc::new(MobileNetClient::new_loopback_for_test());
    for id in ["a", "b"] {
        let cfg: LinkConfig = serde_json::from_value(serde_json::json!({
            "peer_endpoint_id":id, "device_token":"fixture", "session_id":"previous"
        })).unwrap();
        client.hosts.lock().await.insert(id.to_owned(), cfg);
    }
    client.switch_host("a", Some(" explicit ".into())).await.unwrap();
    assert_eq!(client.hosts.lock().await["a"].session_id.as_deref(), Some("explicit"));
    client.subscribe_session_with_rev(Some("new".into()), Some(8)).await;
    let (tx, mut rx) = mpsc::channel(1);
    *client.push_ctrl.lock().await = Some(tx);
    let generation = client.push_gen.load(Ordering::Acquire);
    client.events.push_all(r#"{"type":"session","session_id":"old-host"}"#);
    client.switch_host("b", None).await.unwrap();
    for slot in 0..2 {
        assert!(client.poll_batch(slot, 0, 64).iter().all(|v| !v.contains("old-host")));
    }
    let (stale, _) = mpsc::channel(24);
    assert!(client.prepare_push(generation, &stale).await.is_none());
    assert!(client.push_ctrl.lock().await.is_none());
    assert_ne!(client.push_gen.load(Ordering::Acquire), generation);
    assert!(matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)));
    client.switch_host("a", None).await.unwrap();
    assert_eq!(*client.subscribed_sessions.lock().await, ["new"]);
    client.unsubscribe_session_id("new").await;
    client.switch_host("b", None).await.unwrap();
    client.switch_host("a", None).await.unwrap();
    assert!(client.subscribed_sessions.lock().await.is_empty());
    assert!(client.settled_revs.lock().await.is_empty());
}

#[tokio::test]
async fn reconnect_replays_in_slot_order_before_live_controls() {
    let client = MobileNetClient::new_loopback_for_test();
    *client.config.lock().await = Some(serde_json::from_value(json!({
        "peer_endpoint_id":"a", "device_token":"fixture"
    })).unwrap());
    for i in 1..=9 {
        client.subscribe_session_with_rev(Some(format!("s{i}")), Some(i)).await;
    }
    client.subscribe_group("g".into()).await;
    let (tx, mut rx) = mpsc::channel(24);
    let auth = client.prepare_push(0, &tx).await.unwrap();
    // Nine subscriptions in eight slots evict s1. Auth occupies the oldest retained
    // slot, without changing which session the user selected.
    assert_eq!(auth.session_id.as_deref(), Some("s2"));
    assert_eq!(auth.known_rev, Some(2));
    assert_eq!(client.config.lock().await.as_ref().unwrap().session_id.as_deref(), Some("s9"));
    client.unsubscribe_session_id("s9").await;
    client.unsubscribe_group("g").await;
    client.apply_push_control(json!({"op":"ping", "ts":123})).await;
    for i in 3..=9 {
        assert_eq!(rx.try_recv().unwrap(), json!({
            "op":"subscribe_session", "session_id":format!("s{i}"), "known_rev":i
        }));
    }
    assert_eq!(rx.try_recv().unwrap(), json!({"op":"subscribe_group", "group_id":"g"}));
    assert_eq!(rx.try_recv().unwrap(), json!({"op":"unsubscribe_session", "session_id":"s9"}));
    assert_eq!(rx.try_recv().unwrap(), json!({"op":"unsubscribe_group", "group_id":"g"}));
    assert_eq!(rx.try_recv().unwrap(), json!({"op":"ping", "ts":123}));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn saturated_writer_is_invalidated_and_latest_state_replayed() {
    let client = MobileNetClient::new_loopback_for_test();
    *client.config.lock().await = Some(serde_json::from_value(json!({
        "peer_endpoint_id":"a", "device_token":"fixture"
    })).unwrap());
    let (tx, _rx) = mpsc::channel(1);
    client.prepare_push(0, &tx).await.unwrap();
    client.subscribe_session(Some("old".into())).await;
    tokio::time::timeout(Duration::from_secs(1), client.unsubscribe_session_id("old")).await.unwrap();
    assert!(client.push_ctrl.lock().await.is_none());
    client.subscribe_session(Some("new".into())).await;
    let (fresh, mut rx) = mpsc::channel(24);
    let auth = client.prepare_push(1, &fresh).await.unwrap();
    assert_eq!(auth.session_id.as_deref(), Some("new"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn coalesce_keeps_first_base_and_rejects_invalid_ranges() {
    let first = r#"{"type":"delta","session_id":"s","delta":{"seq":4,"seq_min":3,"base_seq":2}}"#;
    let next = r#"{"type":"delta","session_id":"s","delta":{"seq":5,"seq_min":5,"base_seq":4}}"#;
    let merged = try_coalesce_delta_json(first, next).unwrap();
    let frame: Value = serde_json::from_str(&merged).unwrap();
    assert_eq!(frame["delta"], json!({"seq":5,"seq_min":3,"base_seq":2}));
    assert!(try_coalesce_delta_json(first, &next.replace("base_seq\":4", "base_seq\":3")).is_none());
    assert!(try_coalesce_delta_json(first, &next.replace("seq\":5", "seq\":4")).is_none());
}
