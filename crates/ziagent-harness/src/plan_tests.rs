use super::*;

fn graph(pairs: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    pairs
        .iter()
        .map(|(id, deps)| (id.to_string(), deps.iter().map(|s| s.to_string()).collect()))
        .collect()
}

#[test]
fn step_graph_accepts_dag_and_rejects_cycle_missing_self_dup() {
    assert!(validate_step_graph(&graph(&[("a", &[]), ("b", &["a"]), ("c", &["a"])])).is_ok());
    assert!(validate_step_graph(&graph(&[("a", &["b"]), ("b", &["a"])])).is_err());
    assert!(validate_step_graph(&graph(&[("a", &["ghost"])])).is_err());
    assert!(validate_step_graph(&graph(&[("a", &["a"])])).is_err());
    assert!(validate_step_graph(&graph(&[("a", &[]), ("a", &[])])).is_err());
}

fn minimal_args() -> PlanArgs {
    PlanArgs {
        action: Some(PlanAction::Commit),
        goal: Some("Ship the thing".into()),
        in_scope: None,
        out_of_scope: None,
        evidence: None,
        boundaries: None,
        assumptions: Some(vec![PlanAssumptionInput {
            id: None,
            text: "branch is unprotected".into(),
            status: None,
        }]),
        decisions: None,
        steps: Some(vec![PlanStepInput {
            id: "s1".into(),
            title: "Do the work".into(),
            rationale: "because".into(),
            depends_on: vec![],
            parallel_group: None,
            expected_changes: vec!["src/lib.rs".into()],
            acceptance_criteria: vec!["tests pass".into()],
            verification: vec!["cargo test".into()],
            kind: None,
            branches: vec![],
        }]),
        risks: None,
        success_criteria: None,
        attractors: None,
        candidates: None,
    }
}

#[test]
fn build_assigns_ids_hash_is_stable_and_goal_sensitive() {
    let dir = tempfile::tempdir().unwrap();
    let a = validate_and_build(&minimal_args(), dir.path(), 1, "plan-test").unwrap();
    let b = validate_and_build(&minimal_args(), dir.path(), 1, "plan-test").unwrap();
    assert_eq!(a.plan_hash, b.plan_hash);
    assert_eq!(a.assumptions[0].id, "ASM-1");
    assert_eq!(a.assumptions[0].status, "unresolved");
    let mut changed = minimal_args();
    changed.goal = Some("Ship the other thing".into());
    let c = validate_and_build(&changed, dir.path(), 1, "plan-test").unwrap();
    assert_ne!(a.plan_hash, c.plan_hash);
}

#[test]
fn build_rejects_boundary_conflict_and_missing_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = minimal_args();
    args.boundaries = Some(vec![
        PlanBoundaryInput {
            target: "src/lib.rs".into(),
            role: BoundaryRole::Editable,
            reason: String::new(),
        },
        PlanBoundaryInput {
            target: "src/lib.rs".into(),
            role: BoundaryRole::Protected,
            reason: String::new(),
        },
    ]);
    assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());

    let mut args = minimal_args();
    args.evidence = Some(vec![PlanEvidenceInput {
        path: "does/not/exist.rs".into(),
        ..Default::default()
    }]);
    assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
}

#[test]
fn build_hashes_existing_evidence_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
    let mut args = minimal_args();
    args.evidence = Some(vec![PlanEvidenceInput {
        path: "lib.rs".into(),
        symbol: Some("main".into()),
        claim: "entry point".into(),
        ..Default::default()
    }]);
    let a = validate_and_build(&args, dir.path(), 1, "p").unwrap();
    assert!(a.evidence[0].hash.as_deref().is_some_and(|h| h.len() == 64));
}

#[test]
fn derive_todo_maps_steps_and_origin_revision() {
    let dir = tempfile::tempdir().unwrap();
    let a = validate_and_build(&minimal_args(), dir.path(), 3, "plan-test").unwrap();
    let todo = derive_todo(&a, 7);
    assert_eq!(todo.revision, 8);
    assert_eq!(todo.origin_plan_revision, Some(3));
    assert_eq!(todo.phases.len(), 1);
    let step = &todo.phases[0].steps[0];
    assert_eq!(step.id, "s1");
    assert!(step.detail.contains("Acceptance: tests pass"), "{}", step.detail);
    assert_eq!(step.evidence, vec!["cargo test".to_string()]);
    assert!(!todo.require_before_execute);
}

#[test]
fn sticky_reminder_fires_once_per_interval() {
    assert!(!sticky_reminder_due(Some(10), None, 34));
    assert!(sticky_reminder_due(Some(10), None, 35));
    assert!(!sticky_reminder_due(Some(10), Some(35), 59));
    assert!(sticky_reminder_due(Some(10), Some(35), 60));
    assert!(!sticky_reminder_due(None, None, 10_000));
}

#[test]
fn exploration_requires_two_distinct_representation_branches() {
    let dir = tempfile::tempdir().unwrap();
    let branch = |thesis: &str, representation: Option<&str>| PlanBranchInput {
        thesis: thesis.to_string(),
        representation: representation.map(str::to_string),
        operator: None,
        typicality: None,
    };
    let mut one = minimal_args();
    one.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
    one.steps.as_mut().unwrap()[0].branches =
        vec![branch("spatial canvas", Some("3d scene"))];
    assert!(validate_and_build(&one, dir.path(), 1, "p").is_err());
    let mut dup = minimal_args();
    dup.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
    dup.steps.as_mut().unwrap()[0].branches = vec![
        branch("spatial canvas with camera timeline", Some("3d scene")),
        branch("spatial canvas with camera timeline", Some("2d canvas")),
    ];
    assert!(validate_and_build(&dup, dir.path(), 1, "p").is_err());
    let mut ok = minimal_args();
    ok.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
    ok.steps.as_mut().unwrap()[0].branches = vec![
        branch("conventional structured slides", None),
        branch(
            "single spatial scene, camera reveals chapters",
            Some("3d scene system"),
        ),
    ];
    let built = validate_and_build(&ok, dir.path(), 1, "p").unwrap();
    assert_eq!(built.steps[0].kind, StepKind::Exploration);
    assert_eq!(built.steps[0].branches.len(), 2);
}

#[test]
fn candidates_require_evidence_and_valid_branch() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = minimal_args();
    args.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
    args.steps.as_mut().unwrap()[0].branches = vec![
        PlanBranchInput {
            thesis: "alpha mechanism".into(),
            representation: Some("graph".into()),
            operator: None,
            typicality: None,
        },
        PlanBranchInput {
            thesis: "beta mechanism".into(),
            representation: None,
            operator: None,
            typicality: None,
        },
    ];
    args.candidates = Some(vec![CandidateInput {
        step_id: "s1".into(),
        branch_index: 0,
        thesis: String::new(),
        scores: None,
        verdict: Some(CandidateVerdict::Frontier),
        evidence_refs: vec![],
    }]);
    assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
    args.candidates.as_mut().unwrap()[0].evidence_refs = vec!["artifact://proto".into()];
    let built = validate_and_build(&args, dir.path(), 1, "p").unwrap();
    assert_eq!(built.candidates.len(), 1);
    assert_eq!(built.candidates[0].thesis, "alpha mechanism");
}

#[test]
fn derive_todo_expands_exploration_branches() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = minimal_args();
    args.steps.as_mut().unwrap()[0].kind = Some(StepKind::Exploration);
    args.steps.as_mut().unwrap()[0].branches = vec![
        PlanBranchInput {
            thesis: "alpha mechanism".into(),
            representation: Some("graph".into()),
            operator: Some("invert".into()),
            typicality: Some(0.4),
        },
        PlanBranchInput {
            thesis: "beta mechanism".into(),
            representation: None,
            operator: None,
            typicality: None,
        },
    ];
    let a = validate_and_build(&args, dir.path(), 2, "plan-test").unwrap();
    let todo = derive_todo(&a, 0);
    let ids: Vec<&str> = todo.phases[0].steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, vec!["s1.b1", "s1.b2"]);
    assert!(todo.phases[0].steps[0].detail.contains("Representation: graph"));
}

#[test]
fn overlay_text_is_phase_specific() {
    let mut sess = PlanSession {
        phase: PlanPhase::Draft,
        ..Default::default()
    };
    assert!(phase_overlay_text(Some(&sess)).contains("plan_commit"));
    let draft = phase_overlay_text(Some(&sess));
    assert!(draft.contains("1A 2B 3A"), "{draft}");
    assert!(draft.contains("at most 5"), "{draft}");
    assert!(!draft.contains("A./B./C./D."), "{draft}");
    assert!(!draft.contains("A-D decision"), "{draft}");
    assert!(draft.contains("never a D option"), "{draft}");
    assert!(draft.contains("Findings & evidence"), "{draft}");
    assert!(draft.contains("user's language"), "{draft}");
    assert!(draft.contains("目标与成功标准"), "{draft}");
    assert!(draft.contains("ask_user_question"), "{draft}");
    sess.phase = PlanPhase::Review;
    assert!(phase_overlay_text(Some(&sess)).contains("1A 2B 3A"));
    sess.phase = PlanPhase::Discover;
    assert!(phase_overlay_text(Some(&sess)).contains("Discover"));
    let fallback = phase_overlay_text(None);
    assert!(fallback.contains("advisory"));
    assert!(fallback.contains("1A 2B 3A"));
    assert!(fallback.contains("at most 5"), "{fallback}");
    assert!(!fallback.contains("A./B./C./D."), "{fallback}");
}

#[test]
fn build_rejects_over_five_decisions_and_unlocated_evidence() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
    let mut many = minimal_args();
    many.decisions = Some(
        (1..=6)
            .map(|i| PlanDecisionInput {
                id: None,
                text: format!("choice {i}"),
            })
            .collect(),
    );
    let err = validate_and_build(&many, dir.path(), 1, "p").unwrap_err();
    assert!(err.contains("at most 5"), "{err}");

    let mut bare = minimal_args();
    bare.evidence = Some(vec![PlanEvidenceInput {
        path: "lib.rs".into(),
        claim: "entry point".into(),
        ..Default::default()
    }]);
    assert!(validate_and_build(&bare, dir.path(), 1, "p").is_err());

    let mut no_claim = minimal_args();
    no_claim.evidence = Some(vec![PlanEvidenceInput {
        path: "lib.rs".into(),
        symbol: Some("main".into()),
        ..Default::default()
    }]);
    assert!(validate_and_build(&no_claim, dir.path(), 1, "p").is_err());
}

#[test]
fn build_rejects_step_without_acceptance_or_verification() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = minimal_args();
    args.steps.as_mut().unwrap()[0].acceptance_criteria = vec![];
    assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
    let mut args = minimal_args();
    args.steps.as_mut().unwrap()[0].verification = vec!["  ".into()];
    assert!(validate_and_build(&args, dir.path(), 1, "p").is_err());
}

#[test]
fn rendered_includes_evidence_decisions_risks_and_step_detail() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), b"fn main() {}\n").unwrap();
    let mut args = minimal_args();
    args.success_criteria = Some(vec!["users can approve in one reply".into()]);
    args.evidence = Some(vec![PlanEvidenceInput {
        path: "lib.rs".into(),
        symbol: Some("main".into()),
        claim: "entry point".into(),
        ..Default::default()
    }]);
    args.decisions = Some(vec![PlanDecisionInput {
        id: None,
        text: "pick rollout scope".into(),
    }]);
    args.risks = Some(vec!["rollback: revert the commit".into()]);
    let a = validate_and_build(&args, dir.path(), 1, "p").unwrap();
    let text = a.rendered();
    assert!(text.contains("Success criteria:"), "{text}");
    assert!(text.contains("Evidence:"), "{text}");
    assert!(text.contains("(main)"), "{text}");
    assert!(text.contains("Acceptance: tests pass"), "{text}");
    assert!(text.contains("Verification: cargo test"), "{text}");
    assert!(text.contains("Decisions needed:"), "{text}");
    assert!(text.contains("DEC-1 pick rollout scope"), "{text}");
    assert!(text.contains("Risks & mitigations:"), "{text}");
}

#[test]
fn rendered_headings_follow_goal_language() {
    let a = PlanArtifact {
        goal: "把计划标题改成本地语言".into(),
        success_criteria: vec!["看得懂".into()],
        risks: vec!["可能回退".into()],
        ..Default::default()
    };
    let text = a.rendered();
    assert!(text.contains("# 计划"), "{text}");
    assert!(text.contains("目标:"), "{text}");
    assert!(text.contains("成功标准:"), "{text}");
    assert!(text.contains("风险与规避:"), "{text}");
    assert!(!text.contains("Success criteria:"), "{text}");
    let en = PlanArtifact {
        goal: "localize plan headings".into(),
        success_criteria: vec!["readable".into()],
        ..Default::default()
    };
    let text = en.rendered();
    assert!(text.contains("# Plan"), "{text}");
    assert!(text.contains("Success criteria:"), "{text}");
}
