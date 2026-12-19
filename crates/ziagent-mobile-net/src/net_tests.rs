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
