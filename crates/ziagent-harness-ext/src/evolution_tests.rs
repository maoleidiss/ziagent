use super::*;
use std::{fs, io::ErrorKind};

fn legacy_recovery() -> ExperienceEntry {
    ExperienceEntry {
        id: "sample".into(),
        pattern_key: "recover:edit:read+search".into(),
        failed_tools: vec!["edit".into()],
        succeeded_tools: vec!["read".into(), "search".into()],
        summary: "在 edit 受阻后通过 read、search 恢复并交付".into(),
        reward: 0.85,
        outcome: "answered".into(),
        ..Default::default()
    }
}

#[test]
fn workflow_draft_uses_unordered_tags_not_execution_steps() {
    let mut entry = ExperienceEntry {
        pattern_key: "workflow:edit+read+search".into(),
        succeeded_tools: vec!["edit".into(), "read".into(), "search".into()],
        ..Default::default()
    };
    let draft = render_experience_draft(&entry);
    entry.succeeded_tools.reverse();
    assert_eq!(draft, render_experience_draft(&entry));
    assert!(draft.contains("无序，仅作检索标签）：edit、read、search"));
    assert!(!draft.contains("历史有效路径"));
    assert!(!draft.contains("直接执行"));
}

#[test]
fn recovery_draft_never_replays_unverified_receipts_or_summary() {
    let mut entry = legacy_recovery();
    let draft = render_experience_draft(&entry);
    entry.recovery_sequence = vec!["search".into(), "read".into()];
    assert_eq!(draft, render_experience_draft(&entry));
    assert!(draft.contains("trigger_tools: \"edit\""));
    assert!(draft.contains("故障排查线索（未核实）"));
    assert!(!draft.contains("恢复并交付"));
    assert!(!draft.contains("走恢复序列"));
}

#[test]
fn duplicate_legacy_records_do_not_outvote_a_pitfall() {
    let mut entry = legacy_recovery();
    let mut copies = vec![entry.clone(), entry.clone()];
    entry.recovery_sequence.push("read".into());
    copies.push(entry);
    assert!(pitfall_hint(&copies, "edit").is_none());
    copies.insert(
        0,
        ExperienceEntry {
            pattern_key: "pitfall:edit".into(),
            failed_tools: vec!["edit".into()],
            error_signatures: vec!["read:unrelated".into(), "edit:missing target".into()],
            reward: -0.6,
            outcome: "failed".into(),
            ..Default::default()
        },
    );
    let caution = pitfall_hint(&copies, "edit").unwrap();
    assert!(caution.contains("edit:missing target"));
    assert!(!caution.contains("unrelated"));
    assert!(pitfall_hint(&copies, "read").is_none());
    copies.push(copies[0].clone());
    assert_eq!(pitfall_hint(&copies, "edit").unwrap(), caution);
}

#[test]
fn skill_hint_requires_consistent_non_trial_feedback() {
    let mut ledger = UtilityLedger::default();
    let mut record = upsert_ledger_record(
        &mut ledger,
        "sample",
        EvolutionArtifactKind::HarnessAdapter,
        "使用 read 恢复并交付",
        &["edit".into()],
        1,
        false,
    )
    .clone();
    for (exposures, helpful, hurt, ignored, probation, retired) in [
        (0, 0, 0, 0, false, false),
        (0, 1, 0, 0, false, false),
        (3, 0, 0, 3, false, false),
        (3, 2, 0, 0, true, false),
        (3, 2, 0, 0, false, true),
        (3, 2, 1, 0, false, false),
        (3, 4, 0, 0, false, false),
        (3, 2, 0, 2, false, false),
        (u64::MAX, u64::MAX, 0, 1, false, false),
    ] {
        let bad = UtilityRecord {
            exposures,
            helpful,
            hurt,
            ignored,
            probation,
            retired,
            ..record.clone()
        };
        ledger.records.insert(bad.id.clone(), bad);
        assert!(skill_hint(&ledger, "edit", 1).is_none(), "{ledger:?}");
    }
    record.exposures = 3;
    record.helpful = 2;
    ledger.records.insert(record.id.clone(), record);
    assert!(skill_hint(&ledger, "read", 1).is_none());
    let hint = skill_hint(&ledger, "edit", 1).unwrap();
    assert!(hint.contains("sample"));
    assert!(hint.contains("not a verified fix"));
    assert!(!hint.contains("恢复并交付"));
    assert!(!hint.contains("performed well"));
    ledger
        .records
        .get_mut("sample")
        .unwrap()
        .trigger_tools
        .clear();
    assert!(skill_hint(&ledger, "read", 1).is_none());
}

#[test]
fn checked_reader_shares_writer_path_and_fails_closed() {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!(
        "ziagent-experience-{}-{}",
        std::process::id(),
        ziagent_core::now_ms()
    ));
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let ws = &fixture.0;
    let path = ledger_path(ws);
    assert!(read_experiences_checked(ws).unwrap().is_empty());
    assert!(record_experience(ws, &legacy_recovery()).unwrap().is_none());
    let row = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("\n \t\r\n{row}")).unwrap();
    let entries = read_experiences_checked(ws).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, "sample");
    for bad in ["{", "{}"] {
        fs::write(&path, format!("{row}\n{bad}\n{row}")).unwrap();
        let error = read_experiences_checked(ws).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("line 3"));
        assert_eq!(read_experiences(ws).len(), 2);
    }
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(
        read_experiences_checked(ws).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_ne!(
        read_experiences_checked(ws).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(read_experiences(ws).is_empty());
}
