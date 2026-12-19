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
async fn partial_header_is_not_a_clean_disconnect() {
    for len in 1..8 {
        let mut src = &[0u8; 8][..len];
        assert_eq!(read_tokio_frame(&mut src).await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    }
    let mut invalid = &b"ZIMP\xff\xff\xff\xff"[..];
    assert!(read_tokio_frame(&mut invalid).await.is_err());
}
