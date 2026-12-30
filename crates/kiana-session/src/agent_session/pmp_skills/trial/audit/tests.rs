//! Real host verifiers on both sides, no model or externally supplied verdict.
use super::*;

fn candidate() -> Version {
    let binding = Binding {
        provider: "offline".into(),
        endpoint: "a".repeat(64),
        model: "local-fixed".into(),
        release: "test".into(),
        detailed: true,
        tools: BTreeMap::new(),
        contract: "b".repeat(64),
        thinking: Some(crate::work_d2::EffectiveThinking::Low),
    };
    let mut board = Board::default();
    board.propose(Entry::Flow, vec![], &binding, None);
    board.versions.remove(0)
}

fn answer(steps: &[&str]) -> Answer {
    Answer {
        text: kiana_json::stringify_native(&json!({"steps":steps})),
        tokens: 4,
        billed: None,
    }
}

async fn replay(
    repo: &Repository,
    v: &Version,
    fixes: bool,
    changes: bool,
    interrupt: bool,
) -> Option<Score> {
    let mut tasks = cases(v.entry);
    if changes {
        tasks[0].prompt.push_str(" New input.");
    }
    let plan = Plan {
        baseline: "builtin".into(),
        revised: v.rule(),
        tasks,
        activated: vec![],
    };
    let mut library = bound_library(v, &plan.tasks, "previous-task").unwrap();
    let spec = Manifest::new(v, &plan, "low".into());
    let mut journal = Attempt::start(repo, spec).unwrap();
    let mut receipts = Vec::new();
    let mut pairs = Vec::new();
    for case in plan.tasks {
        let revised = answer(case.expected);
        let baseline = if fixes {
            answer(&["wrong"])
        } else {
            answer(case.expected)
        };
        let (next, record) = verify_pair(
            library,
            v.id,
            Pair {
                case,
                baseline,
                revised,
            },
        )
        .await
        .unwrap();
        receipts.push(format!(
            "{} · {} / {}",
            record.task, record.baseline.id, record.candidate.id
        ));
        pairs.push(record.result().unwrap());
        library = next;
        journal.pair(record).unwrap();
        if interrupt {
            return None;
        }
    }
    let (fixed, broken) = library.get(v.id).unwrap().comparisons();
    let score = Score {
        fixed,
        broken,
        tasks: receipts.len(),
        receipts,
        pairs,
        revision: v.revision(),
    };
    journal.finish(&score).unwrap();
    Some(score)
}

#[tokio::test]
async fn retries_changes_and_removed_versions_leave_independent_recomputable_attempts() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let mut v = candidate();
    let original = v.id;
    let zero = replay(&repo, &v, false, false, false).await.unwrap();
    assert_eq!((zero.fixed, zero.broken), (0, 0));
    assert!(replay(&repo, &v, true, false, true).await.is_none());
    let wins = replay(&repo, &v, true, false, false).await.unwrap();
    assert_eq!((wins.fixed, wins.broken), (3, 0));
    v.score = Some(wins);
    let mut board = Board::default();
    board.versions.push(v.clone());
    board.approve(v.id, &v.binding).unwrap();
    assert!(board.best(Entry::Flow, &v.binding).is_some());

    // A renamed submission with the same rule, a new suite and a changed rule.
    v.id += 1;
    replay(&repo, &v, false, false, false).await.unwrap();
    replay(&repo, &v, false, true, false).await.unwrap();
    v.binding.detailed = false;
    replay(&repo, &v, false, false, false).await.unwrap();
    let restored = Repository::fixture(tmp.path());
    assert!(!restored.exists());
    let text = report(&restored, None).unwrap();
    assert_eq!(text.matches("验算一致").count(), 5);
    assert_eq!(text.matches("同规则累计 5 次").count(), 5);
    assert_eq!(text.matches("同规则累计 1 次").count(), 1);
    assert_eq!(text.matches("已核验 1/3 对").count(), 1);
    assert!(text.contains("已中断") && text.contains("修好 3"));
    let sets: std::collections::BTreeSet<_> = text
        .lines()
        .filter_map(|s| s.split_once(" · 题集 ").map(|(_, id)| id))
        .collect();
    assert_eq!(sets.len(), 2);
    assert!(text.contains("档位 Low"));
    assert!(text.contains("思考 low") && text.contains("账单"));
    let one = report(&restored, Some(original)).unwrap();
    assert!(one.contains("3 次 · 按配对凭证"));
    assert!(!text.contains("wrong") && !text.contains("New input."));
}

#[tokio::test]
async fn refuses_to_replace_records_and_never_promotes_missing_or_mutated_receipts() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let v = candidate();
    replay(&repo, &v, true, false, false).await.unwrap();
    let journal = repo.journals().unwrap().pop().unwrap();
    let records = journal.records().unwrap();
    assert!(journal.append(0, &records[0]).is_err());
    assert!(journal.records().unwrap() == records);
    let mut record: Record = serde_json::from_value(records[1].clone()).unwrap();
    let Event::Pair { value } = &mut record.event else {
        panic!()
    };
    assert_eq!(outcome(&value.baseline), Ok(false));
    value.baseline.outcome = value.candidate.outcome.clone();
    assert!(outcome(&value.baseline).is_err());
    let other = repo.begin_journal().unwrap();
    other.append(1, &records[1]).unwrap();
    assert!(Replay::read(&other).is_err());
    assert!(report(&repo, None).unwrap().contains("缺失或损坏"));
}

#[test]
fn binding_serialization_keeps_unknown_tiers_unverified() {
    use crate::work_d2::EffectiveThinking;
    // 旧记录没有 thinking 字段：反序列化为 None 表示档位未知，不能当作已验证。
    let legacy = json!({
        "provider": "offline",
        "endpoint": "a".repeat(64),
        "model": "local-fixed",
        "release": "test",
        "detailed": true,
        "tools": {},
        "contract": "b".repeat(64),
    });
    let old: Binding = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(old.thinking, None);
    assert_eq!(old.verified_label(), "未知档位（未记录）");
    assert!(old.label().contains("档位未知（未记录）"));
    // 旧记录重新序列化不出现 thinking，摘要保持不变。
    let saved = serde_json::to_value(&old).unwrap();
    assert!(saved.get("thinking").is_none());
    assert_eq!(saved, legacy);

    // 新记录保留档位并能往返。
    let mut fresh = old.clone();
    fresh.thinking = Some(EffectiveThinking::Low);
    assert_eq!(fresh.verified_label(), "已在 Low 验证");
    assert!(fresh.label().contains("档位 Low"));
    let saved = serde_json::to_value(&fresh).unwrap();
    assert_eq!(saved["thinking"], json!("low"));
    let restored: Binding = serde_json::from_value(saved).unwrap();
    assert_eq!(restored, fresh);
    assert!(old.differs_only_in_thinking(&fresh));
    assert!(!fresh.differs_only_in_thinking(&fresh));
    let mut other_model = fresh.clone();
    other_model.model = "other".into();
    assert!(!other_model.differs_only_in_thinking(&fresh));
}

#[test]
fn audit_report_marks_legacy_manifest_tier_unknown_and_keeps_effort_and_cost() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let mut v = candidate();
    v.binding.thinking = None;
    let plan = Plan {
        baseline: "builtin".into(),
        revised: v.rule(),
        tasks: cases(v.entry),
        activated: vec![],
    };
    let journal = Attempt::start(&repo, Manifest::new(&v, &plan, "Low".into())).unwrap();
    journal.stop("模型请求未完成").unwrap();
    let text = report(&repo, None).unwrap();
    assert!(text.contains("档位未知（未记录）"));
    assert!(!text.contains("档位 Low"));
    assert!(text.contains("思考 Low") && text.contains("账单"));
}

#[test]
fn explicit_stop_is_visible_without_an_approval_score() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let v = candidate();
    let plan = Plan {
        baseline: "builtin".into(),
        revised: v.rule(),
        tasks: cases(v.entry),
        activated: vec![],
    };
    let journal = Attempt::start(&repo, Manifest::new(&v, &plan, "low".into())).unwrap();
    journal.stop("模型请求未完成").unwrap();
    let text = report(&repo, None).unwrap();
    assert!(text.contains("停止 · 模型请求未完成") && !text.contains("验算一致"));
    assert!(repo.read().unwrap().versions.is_empty());
}

#[test]
fn published_sequences_cannot_be_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Repository::fixture(dir.path()).begin_journal().unwrap();
    let first = json!({"id":"original"});
    journal.append(0, &first).unwrap();
    assert!(journal.append(0, &json!({"id":"replacement"})).is_err());
    assert_eq!(journal.records().unwrap(), [first]);
}

#[tokio::test]
async fn host_verified_retention_batch_requires_admission_and_exact_saved_results() {
    use super::super::super::{approve_candidate, attestation};

    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let mut v = candidate();
    let mut plan = super::super::retention_plan(&v, 2, &[1]).unwrap();
    plan.started = true;
    v.retention = Some(plan);

    // Each completed round runs the real host verifier and writes its audit.
    let first = replay(&repo, &v, true, false, false).await.unwrap();
    v.retention_runs.push(first.clone());
    v.score = Some(first);
    repo.update(|board| {
        board.versions.push(v.clone());
        Ok(())
    })
    .unwrap();
    assert!(!v.evaluated()); // A partial batch cannot be approved.
    assert!(approve_candidate(&repo, v.id, &v, &v.binding).is_err());

    let second = replay(&repo, &v, true, false, false).await.unwrap();
    v.retention_runs.push(second);
    assert!(v.evaluated());
    repo.update(|board| {
        *board.edit(v.id)? = v.clone();
        Ok(())
    })
    .unwrap();
    assert!(approve_candidate(&repo, v.id, &v, &v.binding).is_err());
    attestation::register(&repo, &v).unwrap();

    // Preserve the score's internal consistency while changing its evidence.
    let mut changed = v.clone();
    changed.retention_runs[0].pairs[0].receipt.push('!');
    changed.retention_runs[0].receipts[0].push('!');
    changed.score = Some(changed.retention_runs[0].clone());
    assert!(changed.evaluated());
    repo.update(|board| {
        *board.edit(v.id)? = changed.clone();
        Ok(())
    })
    .unwrap();
    assert!(approve_candidate(&repo, changed.id, &changed, &changed.binding).is_err());
    repo.update(|board| {
        *board.edit(v.id)? = v.clone();
        Ok(())
    })
    .unwrap();
    approve_candidate(&repo, v.id, &v, &v.binding).unwrap();
    assert_eq!(
        repo.read().unwrap().get(v.id).unwrap().status,
        Status::Approved
    );
    attestation::forget(&repo, v.id);
    assert_eq!(
        repo.read().unwrap().get(v.id).unwrap().status,
        Status::Review
    );
}

#[test]
fn required_holdouts_are_frozen_into_the_library_revision() {
    let v = candidate();
    let tasks = cases(v.entry);
    let mut library = bound_library(&v, &tasks, "previous-task").unwrap();
    let before = library.get(v.id).unwrap().evaluation_revision();
    let required = skill_task_id(&WorkUid(tasks[0].id.clone()));
    library.require_holdouts(v.id, [required]).unwrap();
    assert_ne!(before, library.get(v.id).unwrap().evaluation_revision());
    assert!(library.require_holdouts(v.id, [required]).is_err());
}

#[test]
fn historic_interrupted_attempt_blocks_retroactive_protection() {
    use super::super::super::{protect, replan};
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repository::fixture(tmp.path());
    let v = candidate();
    repo.update(|board| {
        assert!(board.propose(v.entry, v.origin.clone(), &v.binding, None));
        Ok(())
    })
    .unwrap();
    let plan = Plan {
        baseline: "builtin".into(),
        revised: v.rule(),
        tasks: cases(v.entry),
        activated: vec![],
    };
    Attempt::start(&repo, Manifest::new(&v, &plan, "low".into()))
        .unwrap()
        .stop("中断")
        .unwrap();
    let board = repo.read().unwrap();
    assert!(protect(&repo, &board, &v.binding, "1", "1", "1").is_err());
    assert!(repo.read().unwrap().get(v.id).unwrap().retention.is_none());
    replan(&repo, v.id, board.get(v.id).unwrap()).unwrap();
    let fresh = repo.read().unwrap();
    protect(&repo, &fresh, &v.binding, "2", "1", "1").unwrap();
    assert!(repo.read().unwrap().get(2).unwrap().retention.is_some());
}
