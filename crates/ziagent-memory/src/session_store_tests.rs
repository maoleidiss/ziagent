use std::sync::Arc;

use ziagent_core::completion::Message;
use ziagent_core::conversation::{Change, Conversation};

use crate::format::LogLines;
use crate::{Files, LogRecord, LogWriteError, MemoryStore, Repair, SavedAgent, Session, SessionError, Store, Writer, as_of, history, load, save};

fn append_raw(store: &dyn Store, log: &str, bytes: &[u8]) -> Result<(), LogWriteError> {
    store.append_log(log, store.read_log(log).map_or(0, |b| b.len() as u64), bytes)
}

#[test]
fn torn_tail_quarantine_lenient_read_and_as_of_rewind() {
    let ll = LogLines::parse(b"{\"a\":1}\n{\"b\":".to_vec());
    assert_eq!((ll.len(), ll.tail()), (8, b"{\"b\":".as_slice()));

    let st_torn = Arc::new(MemoryStore::default());
    save(&*st_torn, "main", &mut Conversation::from_messages([Message::user("hello")])).unwrap();
    let tail = br#"{"seq":2,"n":"#;
    append_raw(&*st_torn, "main", tail).unwrap();
    assert!(matches!(Session::read(&*st_torn).unwrap().repairs.as_slice(), [Repair::TornTail { cut: 13, set_aside: None, .. }]));
    let (w2, rep2) = Writer::open(st_torn.clone()).unwrap();
    let part_name = format!("recovered/main-{}.part", ziagent_core::tool::content_hash(tail).0);
    assert!(matches!(rep2.repairs.as_slice(), [Repair::TornTail { set_aside: Some(f), .. }] if *f == part_name) && st_torn.read_file(&part_name).unwrap() == tail);
    w2.start();
    let mut c_next = rep2.agents.into_iter().next().unwrap().conversation;
    c_next.push(Message::assistant("hi"));
    w2.save("main", &mut c_next);
    w2.flush().unwrap();
    assert_eq!(load(&*st_torn, "main").unwrap(), c_next);

    // Lenient read isolates corrupt sibling log while preserving healthy logs.
    let st_len = MemoryStore::default();
    save(&st_len, "main", &mut Conversation::from_messages([Message::user("a")])).unwrap();
    append_raw(&st_len, "main", b"{\"seq\":2,\"n\":2,\"t\":0,\"type\":\"mystery\"}\n").unwrap();
    save(&st_len, "other", &mut Conversation::from_messages([Message::user("c")])).unwrap();
    assert!(matches!(Session::read(&st_len), Err(SessionError::Record { log, .. }) if log == "main"));
    let (ok_sess, bad_logs) = Session::read_lenient(&st_len).unwrap();
    assert_eq!(
        (ok_sess.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), bad_logs.iter().map(|l| l.log.as_str()).collect::<Vec<_>>()),
        (vec!["other"], vec!["main"])
    );

    // history() + as_of() rewinds to exact sequence before message push.
    let st_hist = MemoryStore::default();
    let mut s_hist = Session::default();
    s_hist.agents.push(SavedAgent {
        id: "main".into(),
        conversation: Conversation::from_messages([Message::user("one"), Message::assistant("two")]),
        ..Default::default()
    });
    s_hist.save(&st_hist).unwrap();
    let three = s_hist.agent_mut("main").unwrap().conversation.push(Message::user("three"));
    s_hist.save(&st_hist).unwrap();
    let made = history(&st_hist, "main")
        .unwrap()
        .into_iter()
        .find_map(|(stamp, rec)| match rec {
            LogRecord::Change(rc) => matches!(&rc.change, Change::Push { entries } if entries.iter().any(|e| e.id == Some(three))).then_some(stamp.n),
            _ => None,
        })
        .unwrap();
    assert_eq!(as_of(&st_hist, "main", made).unwrap().messages(), [Message::user("one"), Message::assistant("two")].map(Arc::new));
}

#[test]
fn snapshot_and_reset_fast_forward_match_full_fold() {
    let st = Arc::new(MemoryStore::default());
    let mut conv = Conversation::from_messages([Message::user("seed")]);
    save(&*st, "main", &mut conv).unwrap();
    for i in 0..600 {
        conv.push(Message::user(format!("m{i}")));
        save(&*st, "main", &mut conv).unwrap();
    }
    let (w, _) = Writer::open(st.clone()).unwrap();
    w.start();
    w.save_value("main", "k", Some(serde_json::json!(1)), false);
    w.flush().unwrap();
    drop(w);
    // 整表替换产生重置行，其后继续追加（换表须走 Writer：自由 save 对不续接的会话报错）。
    let mut conv2 = Conversation::from_messages([Message::user("after-reset"), Message::assistant("ok")]);
    {
        let (w, _) = Writer::open(st.clone()).unwrap();
        w.start();
        w.save("main", &mut conv2);
        w.flush().unwrap();
    }
    for i in 0..20 {
        conv2.push(Message::user(format!("t{i}")));
        let (w, _) = Writer::open(st.clone()).unwrap();
        w.start();
        w.save("main", &mut conv2);
        w.flush().unwrap();
    }
    let (w, _) = Writer::open(st.clone()).unwrap();
    w.start();
    w.save_value("main", "k", Some(serde_json::json!(2)), false);
    w.flush().unwrap();
    drop(w);

    // 无快照基线（重置快进路径）。
    let baseline = Session::read(&*st).unwrap();
    assert_eq!(baseline.agents.len(), 1);
    assert_eq!(baseline.agents[0].conversation.messages().len(), 22);
    assert_eq!(baseline.agents[0].saved["k"], serde_json::json!(2));

    // Writer 打开落快照；追加尾部后走快照种子 + 尾重放。
    let (w2, sess2) = Writer::open(st.clone()).unwrap();
    assert!(st.read_file("snapshots/main.snap").is_ok());
    w2.start();
    let mut c2 = sess2.agents.into_iter().next().unwrap().conversation;
    c2.push(Message::user("tail"));
    w2.save("main", &mut c2);
    w2.flush().unwrap();
    drop(w2);
    let snapped = Session::read(&*st).unwrap();
    assert_eq!(snapped.agents[0].conversation.messages().len(), 23);
    assert_eq!(snapped.agents[0].saved["k"], serde_json::json!(2));
    assert_eq!(snapped.agents[0].conversation.revision(), baseline.agents[0].conversation.revision() + 1);

    // 删除快照后全量/快进结果须与快照结果逐项一致。
    st.remove_file("snapshots/main.snap").unwrap();
    let full = Session::read(&*st).unwrap();
    assert_eq!(full.agents, snapped.agents);

    // 损坏快照回落全量折叠。
    st.write_file("snapshots/main.snap", b"garbage").unwrap();
    let healed = Session::read(&*st).unwrap();
    assert_eq!(healed.agents, snapped.agents);

    // 篡改前缀字节：哈希不符必须废弃快照并按被篡改的日志全量折叠。
    let (w3, _) = Writer::open(st.clone()).unwrap();
    drop(w3);
    let mut bytes = st.read_log("main").unwrap();
    let at = bytes.windows(4).position(|w| w == b"tail").unwrap();
    bytes[at + 3] = b'x';
    let len = bytes.len() as u64;
    st.replace_log("main", len, &bytes).unwrap();
    let tampered_seeded = Session::read(&*st).unwrap();
    st.remove_file("snapshots/main.snap").unwrap();
    let tampered_full = Session::read(&*st).unwrap();
    assert_eq!(tampered_seeded.agents, tampered_full.agents);
    assert_ne!(tampered_seeded.agents, snapped.agents);
}

#[test]
fn collect_garbage_removes_only_unreferenced_blobs() {
    let st = Arc::new(MemoryStore::default());
    let mut conv = Conversation::from_messages([Message::user("see blob:keep.bin for details")]);
    save(&*st, "main", &mut conv).unwrap();
    st.write_file("blobs/keep.bin", b"k").unwrap();
    st.write_file("blobs/drop.bin", b"d").unwrap();
    assert_eq!(crate::collect_garbage(&*st).unwrap(), 1);
    assert!(st.read_file("blobs/keep.bin").is_ok());
    assert!(st.read_file("blobs/drop.bin").is_err());
}
