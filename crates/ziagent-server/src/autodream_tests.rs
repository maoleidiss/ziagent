use super::*;
use std::fs;
use ziagent_harness::evolution::{ExperienceEntry, record_experience};

const POLICY: AutoDreamPolicy = AutoDreamPolicy {
    min_interval_ms: 10,
    min_sessions: 1,
};

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("ziagent-dream-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let ws = Self(root);
        ws.add_session("first");
        // 不执行机器上可能配置的用户钩子，也不修改进程环境。
        fs::write(
            ws.0.join(".ziagent/hooks.local.json"),
            r#"{"disable_all_hooks":true}"#,
        )
        .unwrap();
        ws
    }

    fn add_session(&self, id: &str) {
        let logs = self.0.join(".ziagent/sessions").join(id).join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("session.jsonl"), "{}\n").unwrap();
    }

    fn run(&self, now: u64) -> AutoDreamOutcome {
        check_and_run_autodream_at(&self.0, &POLICY, now)
    }

    fn assert_failure(&self, stage: &str) {
        let outcome = self.run(20);
        assert!(!outcome.ran);
        assert_eq!(outcome.new_sessions_merged, 0);
        assert!(
            matches!(outcome.skipped, Some(DreamGateSkipReason::Failed { stage: actual, .. }) if actual == stage)
        );
        assert!(!lock_path(&self.0).exists());
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn production_ledger_uses_last_200_appends_then_deduplicates_and_redacts() {
    let ws = Workspace::new();
    let secret = format!("sk-test-{}", "x".repeat(30));
    for i in 0_u64..=200 {
        let entry = ExperienceEntry {
            id: i.to_string(),
            timestamp_ms: 1000 - i,
            pattern_key: format!("key-{}", i.min(199)),
            // 禁止重复模式触发草案写入；最后一条的摘要与嵌套字段都需脱敏。
            reward: -1.0,
            summary: if i == 200 {
                secret.clone()
            } else {
                "old".into()
            },
            error_signatures: if i == 200 {
                vec![secret.clone()]
            } else {
                vec![]
            },
            ..Default::default()
        };
        assert!(record_experience(&ws.0, &entry).unwrap().is_none());
    }
    assert!(ws.0.join(".ziagent/experience.jsonl").is_file());
    let outcome = ws.run(10);
    assert!(outcome.ran);
    assert_eq!(outcome.experience_patterns_found, 199);
    let raw = fs::read_to_string(digest_path(&ws.0)).unwrap();
    assert!(!raw.contains(&secret));
    let digest: Value = serde_json::from_str(&raw).unwrap();
    let patterns = digest["experience_patterns"].as_array().unwrap();
    assert_eq!(patterns.len(), 199);
    assert_eq!(patterns[0]["id"], "200");
    assert_eq!(patterns[1]["id"], "198");
    assert_eq!(patterns.last().unwrap()["id"], "1");
    assert!(
        patterns[0]["summary"]
            .as_str()
            .unwrap()
            .contains("SECRET_MASKED")
    );
    assert!(
        patterns[0]["error_signatures"][0]
            .as_str()
            .unwrap()
            .contains("SECRET_MASKED")
    );
    assert_eq!(load_state(&ws.0).unwrap().last_digest_items, 199);
}

#[test]
fn bad_or_unreadable_ledger_preserves_previous_digest_and_progress() {
    let ws = Workspace::new();
    assert!(ws.run(10).ran); // 尚无台账，允许整理空经验。
    let before = load_state(&ws.0).unwrap();
    let digest = fs::read(digest_path(&ws.0)).unwrap();
    ws.add_session("second");
    let ledger = ws.0.join(".ziagent/experience.jsonl");
    let valid = serde_json::to_string(&ExperienceEntry::default()).unwrap();
    fs::write(&ledger, format!("{valid}\n{{\"partial\":")).unwrap();
    ws.assert_failure("read_experiences");
    fs::remove_file(&ledger).unwrap();
    fs::create_dir(&ledger).unwrap();
    ws.assert_failure("read_experiences");
    assert_eq!(load_state(&ws.0).unwrap(), before);
    assert_eq!(fs::read(digest_path(&ws.0)).unwrap(), digest);
    fs::remove_dir(&ledger).unwrap();
    fs::write(ledger, valid).unwrap();
    let retry = ws.run(20);
    assert!(retry.ran);
    assert_eq!(retry.experience_patterns_found, 1);
    assert_eq!(retry.new_sessions_merged, 1);
    assert_eq!(load_state(&ws.0).unwrap().total_runs, 2);
}

#[test]
fn digest_rename_failure_does_not_consume_sessions() {
    let ws = Workspace::new();
    let digest = digest_path(&ws.0);
    fs::create_dir_all(&digest).unwrap();
    ws.assert_failure("publish_digest");
    assert!(!state_path(&ws.0).exists());
    assert!(!digest.with_extension("json.tmp").exists());
    fs::remove_dir(&digest).unwrap();
    assert!(ws.run(20).ran);
    assert_eq!(load_state(&ws.0).unwrap().total_runs, 1);
}

#[test]
fn state_publish_failure_retries_after_digest_without_double_counting() {
    let ws = Workspace::new();
    assert!(ws.run(10).ran);
    let before = load_state(&ws.0).unwrap();
    ws.add_session("second");
    let tmp = state_path(&ws.0).with_extension("json.tmp");
    fs::create_dir(&tmp).unwrap();
    ws.assert_failure("publish_state");
    assert_eq!(load_state(&ws.0).unwrap(), before);
    let digest: Value = serde_json::from_slice(&fs::read(digest_path(&ws.0)).unwrap()).unwrap();
    assert_eq!(digest["new_sessions_merged"], json!(["second"]));
    fs::remove_dir(&tmp).unwrap();
    fs::write(&tmp, "interrupted").unwrap();
    assert!(ws.run(20).ran);
    assert_eq!(load_state(&ws.0).unwrap().total_runs, 2);
    assert!(!ws.run(30).ran);
}

#[test]
fn lock_rechecks_gates_after_another_worker_commits() {
    let ws = Workspace::new();
    check_gates(&ws.0, &POLICY, 10).unwrap();
    let lock = try_acquire_lock(&ws.0, 10).unwrap();
    assert_eq!(ws.run(10).skipped, Some(DreamGateSkipReason::LockHeld));
    drop(lock);
    // 模拟另一进程在当前进程预检与拿锁之间完成提交。
    assert!(ws.run(10).ran);
    assert!(matches!(
        consolidate_after_preflight(&ws.0, &POLICY, 10),
        Err(DreamGateSkipReason::TimeGate { .. })
    ));
    assert!(matches!(
        consolidate_after_preflight(&ws.0, &POLICY, 20),
        Err(DreamGateSkipReason::SessionGate {
            new_sessions: 0,
            ..
        })
    ));
    assert_eq!(load_state(&ws.0).unwrap().total_runs, 1);
    assert!(!lock_path(&ws.0).exists());
}

#[test]
fn invalid_progress_is_not_treated_as_a_fresh_workspace() {
    let ws = Workspace::new();
    let state = state_path(&ws.0);
    fs::write(&state, "invalid").unwrap();
    ws.assert_failure("read_state");
    assert_eq!(fs::read_to_string(state).unwrap(), "invalid");
    assert!(!digest_path(&ws.0).exists());
}
