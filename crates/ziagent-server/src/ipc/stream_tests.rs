use super::*;
use std::time::Duration;
use tokio::time::timeout;

#[tokio::test]
async fn partial_writes_preserve_order_across_batches() {
    let (mut reader, writer) = tokio::io::duplex(5);
    let (tx, rx) = mpsc::channel(40);
    for i in 0..35 {
        tx.try_send(encode_frame(&json!({"index":i})).unwrap()).unwrap();
    }
    drop(tx);
    let job = tokio::spawn(drain_frames(writer, rx, Duration::from_secs(2)));
    for i in 0..35 {
        let bytes = read_tokio_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(msgpack::from_slice::<serde_json::Value>(&bytes).unwrap(), json!({"index":i}));
    }
    assert!(read_tokio_frame(&mut reader).await.unwrap().is_none());
    job.await.unwrap();
}

#[tokio::test]
async fn stalled_writer_closes_channel_and_releases_blocked_producer() {
    let (_held, writer) = tokio::io::duplex(1);
    let (tx, rx) = mpsc::channel(1);
    tx.try_send(vec![1; 32]).unwrap();
    let job = tokio::spawn(drain_frames(writer, rx, Duration::from_millis(25)));
    timeout(Duration::from_secs(2), tx.closed()).await.unwrap();
    assert!(tx.send(vec![2]).await.is_err());
    job.await.unwrap();
}

#[tokio::test]
async fn replaced_or_disconnected_subscriptions_cannot_activate_after_ack() {
    let counts = SessionSubCounts::default();
    let mut a = dispatch::SubTables::default();
    let mut b = dispatch::SubTables::default();
    let (sent, mut seen) = mpsc::unbounded_channel();
    let stream = |n| {
        let sent = sent.clone();
        async move { sent.send(n).unwrap() }
    };
    let old = a.begin(&counts, "s");
    let current = a.begin(&counts, "s");
    assert_eq!(sub_count(&counts, "s"), 1);
    let pending = b.begin(&counts, "s");
    a.finish(&counts, "s", old, Some(stream(old)));
    a.finish(&counts, "s", current, Some(stream(current)));
    assert_eq!(timeout(Duration::from_secs(1), seen.recv()).await.unwrap(), Some(current));
    // Closing A must still see the other window's pending subscription.
    assert_eq!(a.cancel(&counts, "s"), 1);
    b.disconnect(&counts);
    b.finish(&counts, "s", pending, Some(stream(pending)));
    drop(sent);
    assert_eq!(seen.recv().await, None);
    assert_eq!(sub_count(&counts, "s"), 0);
}

#[tokio::test]
async fn failed_or_superseded_subscription_releases_only_its_own_count() {
    let counts = SessionSubCounts::default();
    let mut table = dispatch::SubTables::default();
    let first = table.begin(&counts, "s");
    assert_eq!(table.cancel(&counts, "s"), 0);
    let current = table.begin(&counts, "s");
    table.finish(&counts, "s", first, None::<std::future::Ready<()>>);
    assert_eq!(sub_count(&counts, "s"), 1);
    table.finish(&counts, "s", current, None::<std::future::Ready<()>>);
    assert_eq!(sub_count(&counts, "s"), 0);
}

#[tokio::test]
async fn saturated_queue_samples_latest_view_before_first_snapshot() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(vec![]).unwrap();
    let view = |rev| Arc::new(View { ready: true, event_revision: rev, ..View::default() });
    let (publish, views) = watch::channel(view(1));
    let stream = stream_session_deltas("s".into(), views, tx, None);
    tokio::pin!(stream);
    // Poll up to the first backpressure wait, then publish while no queue slot is available.
    tokio::select! {
        biased;
        _ = &mut stream => panic!("subscription ended while blocked"),
        _ = std::future::ready(()) => {}
    }
    publish.send_replace(view(2));
    publish.send_replace(view(3));
    drop(publish);
    assert_eq!(rx.try_recv().unwrap(), Vec::<u8>::new());
    timeout(Duration::from_secs(1), stream).await.unwrap();
    let frame = rx.try_recv().unwrap();
    let msg = msgpack::from_slice::<serde_json::Value>(&frame[8..]).unwrap();
    assert_eq!(msg["patch"]["view"]["event_revision"], 3);
    assert_eq!(msg["patch"]["seq"], 1);
    assert_eq!(msg["patch"]["base_seq"], 1);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn window_advance_proves_prefix_but_replacement_invalidates_it() {
    let make = |len: usize, replaced: bool| {
        let mut v = View { ready: true, ..View::default() };
        v.session.session_id = "s".into();
        v.session.items = Arc::new((0..len).map(|i| DisplayItem::Assistant {
            text: format!("reply {i}"), text_artifact: None, phase: None,
            is_milestone: false, attachments: Vec::new(),
        }).collect());
        let mut revs = (1..=len as u64).collect::<Vec<_>>();
        if replaced { revs[0] = 999; }
        v.session.item_revs = Some(Arc::new(revs));
        v.session.total_items = len;
        Arc::new(v)
    };
    let (tx, mut rx) = mpsc::channel(1);
    let (publish, views) = watch::channel(make(180, false));
    let task = tokio::spawn(stream_session_deltas("s".into(), views, tx, Some(60)));
    for (len, replaced, offset, stable) in [(180, false, 120, false), (241, false, 121, true), (242, true, 122, false)] {
        if len != 180 { publish.send_replace(make(len, replaced)); }
        let frame = timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        let msg = msgpack::from_slice::<serde_json::Value>(&frame[8..]).unwrap();
        assert_eq!(msg["stable_history"], stable);
        assert_eq!(msg["patch"]["view"]["session"]["items_offset"], offset);
    }
    drop(publish);
    task.await.unwrap();
}

#[tokio::test]
async fn partial_header_is_not_a_clean_disconnect() {
    for len in 1..8 {
        let mut src = &[0u8; 8][..len];
        assert_eq!(read_tokio_frame(&mut src).await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    }
    let mut invalid = &b"ZIMP\xff\xff\xff\xff"[..];
    assert!(read_tokio_frame(&mut invalid).await.is_err());
}
