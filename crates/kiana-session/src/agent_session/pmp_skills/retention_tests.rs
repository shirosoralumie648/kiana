use super::*;

fn binding() -> Binding {
    serde_json::from_value(json!({
        "provider": "offline", "endpoint": "a".repeat(64), "model": "fixed",
        "release": "test", "detailed": true, "tools": {}, "contract": "b".repeat(64)
    }))
    .unwrap()
}

fn scored(v: &Version, results: [(bool, bool); 3]) -> Score {
    let pairs: Vec<_> = trial::case_rows(v.entry)
        .into_iter()
        .zip(results)
        .map(|((task, _, _), (baseline, candidate))| {
            let receipt = format!("{task} · base / candidate");
            board::PairResult {
                task,
                baseline,
                candidate,
                receipt,
            }
        })
        .collect();
    Score {
        fixed: pairs.iter().filter(|p| !p.baseline && p.candidate).count(),
        broken: pairs.iter().filter(|p| p.baseline && !p.candidate).count(),
        tasks: 3,
        revision: v.revision(),
        receipts: pairs.iter().map(|p| p.receipt.clone()).collect(),
        pairs,
    }
}

fn candidate(required: usize, rounds: u8, results: Vec<[(bool, bool); 3]>) -> Version {
    let mut board = Board::default();
    board.propose(Entry::Flow, vec![], &binding(), None);
    let mut v = board.versions.remove(0);
    let mut plan = trial::retention_plan(&v, rounds, &[required]).unwrap();
    plan.started = true;
    v.retention = Some(plan);
    v.retention_runs = results.into_iter().map(|r| scored(&v, r)).collect();
    v.score = v.retention_runs.first().cloned();
    v
}

#[test]
fn protected_loss_cannot_be_offset_and_retests_are_all_counted() {
    let results = [(false, true), (false, true), (true, false)];
    assert!(candidate(1, 1, vec![results]).evaluated());
    assert!(!candidate(3, 1, vec![results]).evaluated());
    assert!(!candidate(3, 1, vec![[(false, true), (false, true), (false, false)]]).evaluated());
    let second = [(true, false), (false, true), (false, true)];
    assert!(!candidate(1, 2, vec![results, second]).evaluated());
    assert!(!candidate(1, 2, vec![results]).evaluated());
}

#[test]
fn preview_distinguishes_missing_baseline_failure_and_regression() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let baseline = candidate(3, 1, vec![[(false, true), (false, true), (false, false)]]);
    assert!(diff(&baseline, &repo).contains("证据不足"));
    attestation::register(&repo, &baseline).unwrap();
    assert!(diff(&baseline, &repo).contains("基线未达标"));
    let regression = candidate(3, 1, vec![[(false, true), (false, true), (true, false)]]);
    attestation::register(&repo, &regression).unwrap();
    let display = diff(&regression, &repo);
    assert!(display.contains("候选退步") && display.contains("base / candidate"));
    assert!(!regression.evaluated());
}

#[test]
fn approval_requires_current_process_admission_and_exact_saved_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let v = candidate(1, 1, vec![[(false, true), (false, true), (true, false)]]);
    repo.update(|b| {
        b.versions.push(v.clone());
        Ok(())
    })
    .unwrap();
    assert!(require_retention_evidence(&repo, &v).is_err());
    assert!(
        approve_candidate(&repo, v.id, &v, &v.binding)
            .unwrap_err()
            .contains("证据不足")
    );
    assert_eq!(
        repo.read().unwrap().get(v.id).unwrap().status,
        Status::Candidate
    );
    // This is a pure scoring record, not a model call or a real authorization.
    attestation::register(&repo, &v).unwrap();
    assert!(require_retention_evidence(&repo, &v).is_ok());
    let mut changed = v.clone();
    changed.retention_runs[0].pairs[0].receipt.push('x');
    assert!(!attestation::verified(&repo, &changed));
    approve_candidate(&repo, v.id, &v, &v.binding).unwrap();
    assert_eq!(
        repo.read().unwrap().get(v.id).unwrap().status,
        Status::Approved
    );
    // Model a new process, whose in-memory admission table starts empty.
    attestation::forget(&repo, v.id);
    let loaded = repo.read().unwrap();
    let reviewed = loaded.get(v.id).unwrap();
    assert_eq!(reviewed.status, Status::Review);
    assert!(reviewed.review.as_deref().unwrap().contains("证据不足"));
    assert!(approve_candidate(&repo, v.id, reviewed, &v.binding).is_err());
}

#[test]
fn plan_is_fixed_before_running_and_replan_preserves_required_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let binding = binding();
    repo.update(|b| {
        assert!(b.propose(Entry::Flow, vec![], &binding, None));
        Ok(())
    })
    .unwrap();
    let board = repo.read().unwrap();
    assert_eq!(board.schema, None);
    protect(&repo, &board, &binding, "1", "2", "1,3").unwrap();
    assert_eq!(repo.read().unwrap().schema, Some(1));
    repo.update(|b| {
        b.edit(1)?.retention.as_mut().unwrap().started = true;
        Ok(())
    })
    .unwrap();
    let frozen = repo.read().unwrap();
    assert!(protect(&repo, &frozen, &binding, "1", "1", "2").is_err());
    replan(&repo, 1, frozen.get(1).unwrap()).unwrap();
    let next = repo.read().unwrap();
    let original = next.get(1).unwrap().retention.as_ref().unwrap();
    let new = next.get(2).unwrap().retention.as_ref().unwrap();
    assert_eq!(original.required, new.required);
    assert_eq!(original.cases, new.cases);
    assert_eq!(original.rounds, new.rounds);
    assert!(original.started && !new.started);
}

#[test]
fn legacy_ordinary_score_keeps_its_wire_shape_and_can_be_approved() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let mut board = Board::default();
    board.propose(Entry::Flow, vec![], &binding(), None);
    let mut v = board.versions.remove(0);
    v.score = Some(
        serde_json::from_value(json!({
            "fixed": 2, "broken": 1, "tasks": 3, "revision": v.revision(),
            "receipts": ["a", "b", "c"]
        }))
        .unwrap(),
    );
    let old = serde_json::to_value(&v).unwrap();
    assert!(old.get("retention").is_none() && old.get("retention_runs").is_none());
    assert!(old["score"].get("pairs").is_none());
    repo.update(|b| {
        b.versions.push(v.clone());
        Ok(())
    })
    .unwrap();
    approve_candidate(&repo, v.id, &v, &v.binding).unwrap();
    assert_eq!(
        repo.read().unwrap().get(v.id).unwrap().status,
        Status::Approved
    );
}

#[test]
fn schema_migration_rejects_unknown_and_unversioned_retention() {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacyBoard {
        #[serde(rename = "observations")]
        _observations: Vec<serde_json::Value>,
        #[serde(rename = "versions")]
        _versions: Vec<serde_json::Value>,
        #[serde(rename = "next")]
        _next: u64,
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let binding = binding();
    repo.update(|b| {
        b.propose(Entry::Flow, vec![], &binding, None);
        Ok(())
    })
    .unwrap();
    let old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.identity()).unwrap()).unwrap();
    assert!(serde_json::from_value::<LegacyBoard>(old).is_ok());
    let board = repo.read().unwrap();
    protect(&repo, &board, &binding, "1", "1", "1").unwrap();
    let upgraded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.identity()).unwrap()).unwrap();
    assert!(serde_json::from_value::<LegacyBoard>(upgraded.clone()).is_err());
    let mut unknown = upgraded.clone();
    unknown["schema"] = json!(2);
    std::fs::write(repo.identity(), kiana_json::stringify_native(&unknown)).unwrap();
    assert!(repo.read().is_err());
    let mut missing = upgraded;
    missing.as_object_mut().unwrap().remove("schema");
    std::fs::write(repo.identity(), kiana_json::stringify_native(&missing)).unwrap();
    assert!(repo.read().is_err());
}

#[test]
fn begun_unprotected_evaluation_cannot_gain_retroactive_protection() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let binding = binding();
    repo.update(|b| {
        b.propose(Entry::Flow, vec![], &binding, None);
        b.edit(1)?.trial_started = true;
        Ok(())
    })
    .unwrap();
    let board = repo.read().unwrap();
    assert_eq!(board.schema, Some(1));
    assert!(protect(&repo, &board, &binding, "1", "1", "1").is_err());
    replan(&repo, 1, board.get(1).unwrap()).unwrap();
    let fresh = repo.read().unwrap();
    assert!(!fresh.get(2).unwrap().trial_started);
    protect(&repo, &fresh, &binding, "2", "1", "1").unwrap();
}
