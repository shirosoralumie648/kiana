//! Only synthetic local entries and deterministic model responses.
use super::*;
use kiana_memory::{ExtractionOutcome, WriteBatch, WriteSource};

const TITLE: &str = "部署安排";
const KEY: &str = "deploy-session:1";
const OLD: &str = "工作日发布，先通知值班人";
const ADD: &str = "晚上不要发布";
const DROP: &str = "先通知值班人";

fn seed(f: &Fixture, body: &str) -> String {
    let mut draft = MemoryEntryDraft::new(TITLE, "项目发布方式", MemoryType::User, body);
    draft.source_key = Some(KEY.into());
    f.service
        .apply(WriteBatch::new().add(draft), WriteSource::Test)
        .unwrap()
        .applied[0]
        .id
        .clone()
}

fn amendment(add: &[&str], revoke: &[&str], key: bool) -> ConsolidationOperation {
    ConsolidationOperation::Amend {
        name: if key {
            "发布的安排".into()
        } else {
            TITLE.into()
        },
        source_key: key.then(|| KEY.to_owned()),
        add: add.iter().map(|s| s.to_string()).collect(),
        revoke: revoke.iter().map(|s| s.to_string()).collect(),
    }
}

async fn extract(
    f: &Fixture,
    session_no: u64,
    text: &str,
    provider: &dyn Phase2Consolidator,
) -> ExtractionOutcome {
    let mut candidate = session(
        &format!("session-{session_no}"),
        500_000 + session_no,
        false,
    );
    candidate.1.messages[0].text = text.to_owned();
    let source = StaticSource {
        sessions: vec![candidate],
    };
    let extractor = FixedExtractor {
        draft: ExtractionDraft::default(),
    };
    let job = ExtractionJob::new(
        &f.service,
        Arc::new(state_store(f)),
        &source,
        &extractor,
        provider,
        &f.config,
    );
    job.run_at(1_000_000 + session_no).await.unwrap()
}

fn fixed(operations: Vec<ConsolidationOperation>) -> FixedConsolidator {
    FixedConsolidator {
        plan: ConsolidationPlan {
            operations,
            synopsis: String::new(),
            carried_forward: 0,
        },
    }
}

#[tokio::test]
async fn update_by_name_then_by_source_preserves_independent_rules_and_consumes_replays() {
    let f = fixture(true);
    let id = seed(&f, OLD);
    let first = fixed(vec![amendment(&[ADD], &[], false)]);
    let outcome = extract(&f, 1, ADD, &first).await;
    assert_eq!(outcome.entries_written, 1, "{outcome:?}");
    let changed = f.service.store().read_entry(&id).unwrap();
    for fact in ["工作日发布", DROP, ADD] {
        assert!(changed.body.contains(fact));
    }
    assert_eq!(changed.source_key.as_deref(), Some(KEY));
    let cancel = fixed(vec![amendment(&[], &[DROP], true)]);
    let result = extract(&f, 2, "请撤销“先通知值班人”。", &cancel).await;
    assert_eq!(result.entries_written, 1, "{result:?}");
    let final_entry = f.service.store().read_entry(&id).unwrap();
    assert!(!final_entry.body.contains(DROP));
    assert!(final_entry.body.contains("工作日发布") && final_entry.body.contains(ADD));
    assert_eq!(final_entry.revision, changed.revision + 1);
    assert_eq!(final_entry.name, TITLE);
    assert_eq!(extract(&f, 1, ADD, &first).await.sessions_processed, 0);
    assert_eq!(
        extract(&f, 2, "请撤销“先通知值班人”。", &cancel)
            .await
            .sessions_processed,
        0
    );
    assert_eq!(f.service.store().read_entry(&id).unwrap(), final_entry);
}

#[tokio::test]
async fn unsupported_or_ambiguous_changes_do_not_overwrite_or_publish_a_synopsis() {
    let f = fixture(true);
    let id = seed(&f, OLD);
    let before = f.service.store().read_entry(&id).unwrap();
    let bad = [
        ("不要撤销先通知值班人", amendment(&[], &[DROP], false)),
        ("是否取消先通知值班人？", amendment(&[], &[DROP], false)),
        ("先通知值班人", amendment(&[], &[DROP], false)),
        ("撤销值班人", amendment(&[], &["值班人"], false)),
        ("继续", amendment(&[ADD], &[], false)),
        (
            ADD,
            ConsolidationOperation::Upsert(MemoryEntryDraft::new(
                TITLE,
                "partial",
                MemoryType::User,
                ADD,
            )),
        ),
    ];
    for (i, (text, change)) in bad.into_iter().enumerate() {
        let mut model = fixed(vec![change]);
        model.plan.synopsis = "UNCOMMITTED_SYNOPSIS".into();
        let r = extract(&f, i as u64 + 1, text, &model).await;
        assert_eq!(r.entries_written, 0);
        assert!(r.errors.iter().any(|s| s.contains("not merged")), "{r:?}");
        assert_eq!(f.service.store().read_entry(&id).unwrap(), before);
        assert!(!walk_text(&f.paths.root).contains("UNCOMMITTED_SYNOPSIS"));
    }
}

#[tokio::test]
async fn oversized_topics_and_duplicate_clauses_stay_untouched() {
    for body in ["x".repeat(13_000), format!("{DROP}。{DROP}")] {
        let f = fixture(true);
        let id = seed(&f, &body);
        let before = f.service.store().read_entry(&id).unwrap();
        let (text, change) = if body.starts_with('x') {
            (ADD, amendment(&[ADD], &[], false))
        } else {
            ("取消先通知值班人", amendment(&[], &[DROP], false))
        };
        let result = extract(&f, 1, text, &fixed(vec![change])).await;
        assert_eq!(result.entries_written, 0);
        assert_eq!(f.service.store().read_entry(&id).unwrap(), before);
    }
}

struct Concurrent<'a> {
    f: &'a Fixture,
    delete: bool,
}

#[async_trait]
impl Phase2Consolidator for Concurrent<'_> {
    async fn consolidate(
        &self,
        entries: &[kiana_memory::ManifestEntry],
        _: &ExtractionDraft,
    ) -> kiana_memory::MemoryResult<ConsolidationPlan> {
        assert_eq!(entries.len(), 1);
        let id = &entries[0].id;
        if self.delete {
            self.f
                .service
                .forget(id, "remove", 1_000_000, WriteSource::User)?;
        } else {
            let mut draft = self.f.service.store().read_entry(id)?.to_draft();
            draft.body = "人工修订".into();
            self.f
                .service
                .apply(WriteBatch::new().replace(id, draft), WriteSource::User)?;
        }
        Ok(fixed(vec![amendment(&[ADD], &[], false)]).plan)
    }
}

#[tokio::test]
async fn concurrent_edit_or_forget_wins_and_stale_draft_never_retries() {
    for delete in [false, true] {
        let f = fixture(true);
        let id = seed(&f, OLD);
        let model = Concurrent { f: &f, delete };
        let report = extract(&f, 1, ADD, &model).await;
        assert_eq!(report.entries_written, 0, "{report:?}");
        assert!(report.errors.iter().any(|s| s.contains("not merged")));
        assert_eq!(extract(&f, 1, ADD, &model).await.sessions_processed, 0);
        if delete {
            assert!(f.service.store().list_entries().unwrap().is_empty());
        } else {
            assert_eq!(f.service.store().read_entry(&id).unwrap().body, "人工修订");
        }
    }
}

#[tokio::test]
async fn newly_added_source_key_is_still_coalesced_within_the_batch() {
    let f = fixture(true);
    let mut first = MemoryEntryDraft::new("initial", "title", MemoryType::User, "a");
    first.source_key = Some(KEY.into());
    let mut second = first.clone();
    second.name = "updated".into();
    second.body = "b".into();
    let model = fixed(vec![
        ConsolidationOperation::Upsert(first),
        ConsolidationOperation::Upsert(second),
    ]);
    let result = extract(&f, 1, "test", &model).await;
    assert_eq!(result.entries_written, 2, "{result:?}");
    let entries = f.service.store().list_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].body, "b");
}

#[tokio::test]
async fn raw_replacement_removal_double_proposals_and_polarity_conflicts_are_not_authority() {
    let f = fixture(true);
    let id = seed(&f, "周五不要发布");
    let before = f.service.store().read_entry(&id).unwrap();
    let remove = ConsolidationOperation::Remove {
        id: id.clone(),
        reason: "complete".into(),
    };
    let amend = amendment(&[ADD], &[], false);
    for (i, (text, operations)) in [
        (ADD, vec![remove.clone()]),
        (ADD, vec![remove, amend.clone()]),
        (ADD, vec![amend.clone(), amend]),
        (
            "补充周五可以发布",
            vec![amendment(&["周五可以发布"], &[], false)],
        ),
        (
            "取消周五不要发布",
            vec![amendment(&["取消周五不要发布"], &[], false)],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = extract(&f, i as u64 + 1, text, &fixed(operations)).await;
        assert_eq!(r.entries_written, 0, "{r:?}");
        assert!(r.errors.iter().any(|s| s.contains("not merged")));
        assert_eq!(f.service.store().read_entry(&id).unwrap(), before);
    }
    let mut raw = before.to_draft();
    raw.body = "unqualified".into();
    assert!(matches!(
        f.service
            .apply(WriteBatch::new().replace(&id, raw), WriteSource::Extraction),
        Err(MemoryError::PinnedEntryChanged { .. })
    ));
}

#[tokio::test]
async fn ambiguous_subjects_need_a_literal_title_and_unrelated_topics_are_preserved() {
    let f = fixture(true);
    let id = seed(&f, OLD);
    let other = MemoryEntryDraft::new("饮食", "日程", MemoryType::User, "中午吃饭");
    f.service
        .apply(WriteBatch::new().add(other), WriteSource::Test)
        .unwrap();
    let model = fixed(vec![amendment(&[ADD], &[], false)]);
    let no_subject = extract(&f, 1, ADD, &model).await;
    assert_eq!(no_subject.entries_written, 0);
    let with_subject = extract(&f, 2, "部署安排：补充晚上不要发布", &model).await;
    assert_eq!(with_subject.entries_written, 1, "{with_subject:?}");
    assert!(
        f.service
            .store()
            .read_entry(&id)
            .unwrap()
            .body
            .contains(ADD)
    );
    let entries = f.service.store().list_entries().unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == "饮食" && entry.body.trim() == "中午吃饭")
    );
}

#[tokio::test]
async fn withdrawal_invalidates_both_prior_summary_and_untrusted_new_synopsis() {
    let f = fixture(true);
    let draft = MemoryEntryDraft::new(TITLE, "安排", MemoryType::User, OLD);
    let mut add = fixed(vec![ConsolidationOperation::Upsert(draft)]);
    add.plan.synopsis = DROP.into();
    assert_eq!(extract(&f, 1, OLD, &add).await.entries_written, 1);
    assert!(
        f.service
            .store()
            .read_summary()
            .unwrap()
            .unwrap()
            .contains(DROP)
    );
    let mut cancel = fixed(vec![amendment(&[], &[DROP], false)]);
    cancel.plan.synopsis = DROP.into();
    assert_eq!(
        extract(&f, 2, "撤销先通知值班人", &cancel)
            .await
            .entries_written,
        1
    );
    assert!(f.service.store().read_summary().unwrap().is_none());
    let entries = f.service.store().list_entries().unwrap();
    assert_eq!(entries[0].body.trim(), "工作日发布");
}
