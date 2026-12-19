//! 内化探索账本：竞争假设、证据极性与冲突检测、分支归档（踏脚石）。
use super::*;

pub(super) fn handle_research_update(
    rt: &mut Runtime,
    agent: Entity,
    args: ResearchUpdateArgs,
) -> Result<Value, String> {
    let action = args.action.unwrap_or_else(|| {
        if args.query_view.is_some() {
            ResearchAction::Query
        } else if args.takeaway.is_some() {
            ResearchAction::ArchiveBranch
        } else if args.claim.is_some() || args.counterexample.is_some() {
            ResearchAction::LogEvidence
        } else {
            ResearchAction::NoteHypothesis
        }
    });
    match action {
        ResearchAction::Query => {
            let view = args.query_view.as_deref().unwrap_or("summary");
            query_epistemic(rt, agent, view)
        }
        ResearchAction::NoteHypothesis => {
            ensure(rt, agent);
            let mut candidate = {
                let s = rt.store.get::<StrategyState>(agent).unwrap();
                s.problem.clone()
            };
            let hid = args
                .hypothesis_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("h{}", candidate.hypotheses.len() + 1));
            if candidate.original.trim().is_empty()
                || candidate.original.trim() == "exploration task"
            {
                if let Some(orig) = args
                    .original
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| latest_user_prompt(rt, agent))
                {
                    candidate.original = orig;
                }
            }
            let apply_hyp = |h: &mut Hypothesis| {
                if let Some(v) = args.premise.clone() { h.premise = v; }
                if let Some(v) = args.prediction.clone() { h.prediction = v; }
                if let Some(v) = args.test.clone() { h.falsification_criteria = v; }
                if let Some(v) = args.status.clone() {
                    h.status = v.trim().to_ascii_lowercase();
                }
            };
            let existing = candidate.hypotheses.iter_mut().find_map(|item| match item {
                HypothesisItem::Structured(h) if h.id == hid => Some(h),
                _ => None,
            });
            let updated = if let Some(h) = existing {
                apply_hyp(h);
                h.clone()
            } else {
                let mut h = Hypothesis {
                    id: hid.clone(),
                    status: "active".into(),
                    ..Default::default()
                };
                apply_hyp(&mut h);
                candidate.hypotheses.push(HypothesisItem::Structured(h.clone()));
                h
            };
            candidate.version += 1;
            let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
            s.problem = candidate;
            s.revision += 1;
            let out = json!({
                "action": "note_hypothesis",
                "version": s.problem.version,
                "hypothesis": updated,
                "total_hypotheses": s.problem.hypotheses.len(),
            });
            refresh(rt);
            Ok(out)
        }
        ResearchAction::LogEvidence => {
            ensure(rt, agent);
            let mut candidate = {
                let s = rt.store.get::<StrategyState>(agent).unwrap();
                s.problem.clone()
            };
            let refs = args.references.unwrap_or_default();
            let label = args.label.unwrap_or(EvidenceLabel::Conjecture);
            let known = known_references(rt, agent);
            if !matches!(label, EvidenceLabel::Conjecture | EvidenceLabel::ReviewPending)
                && (refs.is_empty() || refs.iter().any(|r| !known.contains(r)))
            {
                return Err(
                    "evidence label requires verified tool/artifact/board references; self-reports cannot upgrade to proof/experiment"
                        .into(),
                );
            }
            let claim = args
                .claim
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .or_else(|| args.counterexample.as_deref().map(str::trim).filter(|v| !v.is_empty()))
                .ok_or("log_evidence requires claim or counterexample")?
                .to_owned();
            if candidate.original.trim().is_empty()
                || candidate.original.trim() == "exploration task"
            {
                if let Some(orig) = args
                    .original
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| latest_user_prompt(rt, agent))
                {
                    candidate.original = orig;
                }
            }
            let polarity = args.polarity.unwrap_or(
                if args
                    .counterexample
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
                {
                    EvidencePolarity::Refute
                } else {
                    EvidencePolarity::Support
                },
            );
            let target = args
                .target
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| args.hypothesis_id.clone().filter(|t| !t.trim().is_empty()));
            candidate.evidence.push(ResearchEvidence {
                claim: claim.clone(),
                label: label.clone(),
                references: refs.clone(),
                polarity,
                target: target.clone(),
            });
            if let Some(ce) = args.counterexample.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                candidate.counterexamples.push(ce.to_owned());
            }
            let refuting = candidate
                .evidence
                .iter()
                .filter(|e| e.polarity == EvidencePolarity::Refute)
                .count();
            candidate.version += 1;
            let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
            if polarity == EvidencePolarity::Support {
                s.reframe_required = false;
            } else if polarity == EvidencePolarity::Refute && refuting >= 3 {
                s.reframe_required = true;
            }
            s.problem = candidate;
            s.revision += 1;
            let out = json!({
                "action": "log_evidence",
                "version": s.problem.version,
                "evidence_count": s.problem.evidence.len(),
                "refuting_count": refuting,
                "reframe_required": s.reframe_required,
            });
            refresh(rt);
            Ok(out)
        }
        ResearchAction::ArchiveBranch => {
            ensure(rt, agent);
            if rt
                .store
                .get::<StrategyState>(agent)
                .is_none_or(|s| s.problem.hypotheses.is_empty())
            {
                return Err("no hypotheses in the exploration ledger yet; note one first".into());
            }
            let hid = args
                .hypothesis_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or("fold_branch requires hypothesis_id")?
                .to_owned();
            let takeaway = args
                .takeaway
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or("fold_branch requires non-empty takeaway")?
                .to_owned();
            // 将该分支的详细实验记录归档至 ArtifactStore（MLEvolver Context Folding）
            let archive_payload = {
                let s = rt.store.get::<StrategyState>(agent).unwrap();
                let hyps: Vec<&HypothesisItem> = s
                    .problem
                    .hypotheses
                    .iter()
                    .filter(|h| match h {
                        HypothesisItem::Structured(x) => x.id == hid,
                        HypothesisItem::Text(_) => false,
                    })
                    .collect();
                let related: Vec<&ResearchEvidence> = s
                    .problem
                    .evidence
                    .iter()
                    .filter(|e| e.target.as_deref() == Some(hid.as_str()))
                    .collect();
                json!({
                    "branch_id": hid,
                    "takeaway": takeaway,
                    "hypotheses": hyps,
                    "evidence": related,
                })
            };
            let artifact = rt
                .store
                .get_resource::<SessionStore>()
                .and_then(|store| {
                    let bytes = serde_json::to_vec_pretty(&archive_payload).ok()?;
                    ziagent_memory::put_artifact(store.0.as_ref(), &bytes, "application/json").ok()
                });
            let artifact_ref = artifact.as_ref().map(|r| r.uri.clone());
            let s = rt.store.get_mut::<StrategyState>(agent).unwrap();
            for item in &mut s.problem.hypotheses {
                if let HypothesisItem::Structured(h) = item
                    && h.id == hid
                {
                    h.status = "folded".into();
                }
            }
            let branch = FoldedBranch {
                branch_id: hid.clone(),
                takeaway,
                artifact_ref,
                artifact,
                folded_at: ziagent_core::now_ms(),
            };
            s.problem.folded_branches.insert(hid, branch.clone());
            s.problem.version += 1;
            s.revision += 1;
            refresh(rt);
            Ok(json!({ "action": "archive_branch", "branch": branch }))
        }
    }
}

pub(super) fn find_conflict_pairs(problem: &ResearchProblem) -> Vec<Value> {
    // 冲突由证据自动判定：同一目标同时存在支持与反驳证据（不再靠模型手动声明）。
    let mut by_target: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for e in &problem.evidence {
        if let Some(target) = &e.target {
            let entry = by_target.entry(target.clone()).or_insert((false, false));
            match e.polarity {
                EvidencePolarity::Support => entry.0 = true,
                EvidencePolarity::Refute => entry.1 = true,
                EvidencePolarity::Context => {}
            }
        }
    }
    by_target
        .into_iter()
        .filter(|(_, (supports, refutes))| *supports && *refutes)
        .map(|(target, _)| {
            json!({ "a": target, "b": target, "reason": "mixed_evidence_on_same_target" })
        })
        .collect()
}

pub(super) fn query_epistemic(rt: &Runtime, agent: Entity, view: &str) -> Result<Value, String> {
    let s = rt
        .store
        .get::<StrategyState>(agent)
        .ok_or("exploration ledger not initialized")?;
    let p = &s.problem;
    let conflicts = find_conflict_pairs(p);
    let frontier: Vec<Value> = p
        .hypotheses
        .iter()
        .filter_map(|item| match item {
            HypothesisItem::Structured(h) if !matches!(h.status.as_str(), "folded" | "refuted") => {
                let tested = p
                    .evidence
                    .iter()
                    .any(|e| e.target.as_deref() == Some(h.id.as_str()));
                Some(json!({
                    "id": h.id,
                    "premise": h.premise,
                    "prediction": h.prediction,
                    "status": h.status,
                    "falsification_criteria": h.falsification_criteria,
                    "tested": tested,
                }))
            }
            HypothesisItem::Text(t) => Some(json!({ "text": t, "tested": false })),
            _ => None,
        })
        .collect();
    let health = json!({
        "grounded_evidence": p.evidence.iter().any(|e| {
            !matches!(e.label, EvidenceLabel::Conjecture | EvidenceLabel::ReviewPending)
                && !e.references.is_empty()
        }),
        "has_falsification": !p.counterexamples.is_empty()
            || p.evidence.iter().any(|e| e.polarity == EvidencePolarity::Refute)
            || p.hypotheses.iter().any(|h| match h {
                HypothesisItem::Structured(x) => !x.falsification_criteria.trim().is_empty(),
                HypothesisItem::Text(_) => false,
            }),
    });
    match view {
        "conflicts" => Ok(json!({ "conflicts": conflicts })),
        "frontier" => Ok(json!({ "frontier": frontier, "reframe_required": s.reframe_required })),
        "folded" => Ok(json!({ "folded_branches": p.folded_branches })),
        _ => Ok(json!({
            "version": p.version,
            "original": p.original,
            "frontier": frontier,
            "conflicts": conflicts,
            "evidence_count": p.evidence.len(),
            "refuting_count": p
                .evidence
                .iter()
                .filter(|e| e.polarity == EvidencePolarity::Refute)
                .count(),
            "counterexamples": p.counterexamples,
            "folded_branches": p.folded_branches,
            "health": health,
            "reframe_required": s.reframe_required,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(target: &str, polarity: EvidencePolarity) -> ResearchEvidence {
        ResearchEvidence {
            claim: "c".into(),
            label: EvidenceLabel::Experiment,
            references: vec!["path:1".into()],
            polarity,
            target: Some(target.into()),
        }
    }

    #[test]
    fn conflicts_derive_from_mixed_polarity_same_target() {
        let p = ResearchProblem {
            original: "q".into(),
            evidence: vec![
                ev("h1", EvidencePolarity::Support),
                ev("h1", EvidencePolarity::Refute),
                ev("h2", EvidencePolarity::Support),
            ],
            ..Default::default()
        };
        let conflicts = find_conflict_pairs(&p);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0]["reason"], "mixed_evidence_on_same_target");
    }

    #[test]
    fn no_conflict_when_only_one_polarity() {
        let p = ResearchProblem {
            original: "q".into(),
            evidence: vec![ev("h1", EvidencePolarity::Support)],
            ..Default::default()
        };
        assert!(find_conflict_pairs(&p).is_empty());
    }
}
