use super::*;
use crate::integrations::commands::pr_checks::{
    CheckSource, CheckState, CheckVisibility, GitHubMergeState, ObservedCheck, RequiredCheck,
    RequiredChecks,
};

fn snapshot(head: &str, state: CheckState, source: CheckSource) -> PrCheckSnapshot {
    PrCheckSnapshot {
        repository: "owner/repo".into(),
        pull_request: 7,
        head_sha: head.into(),
        required: RequiredChecks::Known(vec![RequiredCheck {
            name: "ci".into(),
            app_id: None,
        }]),
        checks: vec![
            ObservedCheck {
                name: "ci".into(),
                source: CheckSource::GitHubActions,
                app_id: None,
                state,
                head_sha: head.into(),
            },
            ObservedCheck {
                name: "deploy".into(),
                source,
                app_id: None,
                state: CheckState::ActionRequired,
                head_sha: head.into(),
            },
        ],
        visibility: CheckVisibility::Complete,
        merge_state: GitHubMergeState::Blocked,
    }
}

#[test]
fn pending_event_recovers_and_dismissal_deduplicates_for_both_sources() {
    for source in [
        CheckSource::GitHubActions,
        CheckSource::OtherApp("external".into()),
    ] {
        let expected_source = match &source {
            CheckSource::GitHubActions => "GitHub Actions",
            CheckSource::OtherApp(_) => "其它应用（external）",
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let profile = prepare(root).unwrap();
        command(root, &["pr-watch", "owner/repo", "7"]).unwrap();
        let pending = snapshot("head1", CheckState::Pending, source.clone());
        with_store(root, Some(&profile.profile_id), true, |store| {
            let watch = store.watches.get_mut("owner/repo#7").unwrap();
            assert!(apply_observation(watch, &pending, &BTreeSet::new())?.is_none());
            Ok(())
        })
        .unwrap();
        let passed = snapshot("head1", CheckState::Passed, source);
        let notice = with_store(root, Some(&profile.profile_id), true, |store| {
            apply_observation(
                store.watches.get_mut("owner/repo#7").unwrap(),
                &passed,
                &BTreeSet::new(),
            )
        })
        .unwrap()
        .unwrap();
        assert!(notice.text.contains("deploy"));
        assert!(notice.text.contains(expected_source));
        let mut visible = BTreeSet::new();
        visible.insert(notice.event.clone());
        let still_visible = with_store(root, Some(&profile.profile_id), true, |store| {
            apply_observation(
                store.watches.get_mut("owner/repo#7").unwrap(),
                &passed,
                &visible,
            )
        })
        .unwrap()
        .unwrap();
        assert_eq!(still_visible.event, notice.event);
        // A crash after the file write and before UI delivery recovers the same event.
        let after_restart = with_store(root, Some(&profile.profile_id), true, |store| {
            apply_observation(
                store.watches.get_mut("owner/repo#7").unwrap(),
                &passed,
                &BTreeSet::new(),
            )
        })
        .unwrap()
        .unwrap();
        assert_eq!(after_restart.event, notice.event);
        let in_flight = with_store(root, Some(&profile.profile_id), false, |store| {
            Ok(store.watches["owner/repo#7"].clone())
        })
        .unwrap();
        dismiss(root, &profile.profile_id, &notice.event).unwrap();
        let stale = with_store(root, Some(&profile.profile_id), false, |store| {
            let mut current = store.watches["owner/repo#7"].clone();
            apply_checked(&mut current, &in_flight, &passed, &BTreeSet::new())
        });
        assert!(stale.is_err());
        let acknowledged = with_store(root, Some(&profile.profile_id), true, |store| {
            apply_observation(
                store.watches.get_mut("owner/repo#7").unwrap(),
                &passed,
                &BTreeSet::new(),
            )
        })
        .unwrap();
        assert!(acknowledged.is_none());
    }
}

#[test]
fn new_head_invalidates_notice_and_rewatch_has_new_generation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let profile = prepare(root).unwrap();
    command(root, &["pr-watch", "owner/repo", "7"]).unwrap();
    let old_generation = with_store(root, None, false, |store| {
        Ok(store.watches["owner/repo#7"].generation.clone())
    })
    .unwrap();
    let pending = snapshot("head1", CheckState::Pending, CheckSource::GitHubActions);
    let passed = snapshot("head1", CheckState::Passed, CheckSource::GitHubActions);
    let notice = with_store(root, Some(&profile.profile_id), true, |store| {
        let watch = store.watches.get_mut("owner/repo#7").unwrap();
        apply_observation(watch, &pending, &BTreeSet::new())?;
        Ok(apply_observation(watch, &passed, &BTreeSet::new())?.unwrap())
    })
    .unwrap();
    let next = snapshot("head2", CheckState::Pending, CheckSource::GitHubActions);
    let mut visible = BTreeSet::new();
    visible.insert(notice.event);
    with_store(root, Some(&profile.profile_id), true, |store| {
        let watch = store.watches.get_mut("owner/repo#7").unwrap();
        assert!(apply_observation(watch, &next, &visible)?.is_none());
        assert!(watch.notice.is_none());
        Ok(())
    })
    .unwrap();
    command(root, &["pr-unwatch", "owner/repo", "7"]).unwrap();
    command(root, &["pr-watch", "owner/repo", "7"]).unwrap();
    let new_generation = with_store(root, None, false, |store| {
        Ok(store.watches["owner/repo#7"].generation.clone())
    })
    .unwrap();
    assert_ne!(old_generation, new_generation);
    assert!(with_store(root, Some("different-owner"), false, |_| Ok(())).is_err());
}
#[test]
fn older_inflight_snapshot_cannot_replace_newer_head() {
    let mut watch = Watch {
        repository: "owner/repo".into(),
        number: 7,
        generation: "one".into(),
        revision: 0,
        state: CheckWatchState::default(),
        last_report: None,
        notice: None,
    };
    let old = snapshot("old", CheckState::Pending, CheckSource::GitHubActions);
    apply_observation(&mut watch, &old, &BTreeSet::new()).unwrap();
    let old_request = watch.clone();
    let new = snapshot("new", CheckState::Pending, CheckSource::GitHubActions);
    apply_observation(&mut watch, &new, &BTreeSet::new()).unwrap();
    let late = snapshot("old", CheckState::Passed, CheckSource::GitHubActions);
    assert!(apply_checked(&mut watch, &old_request, &late, &BTreeSet::new()).is_err());
    let current = snapshot("new", CheckState::Passed, CheckSource::GitHubActions);
    let notice = apply_observation(&mut watch, &current, &BTreeSet::new())
        .unwrap()
        .unwrap();
    assert!(notice.text.contains("提交 new"));
}

#[test]
fn authoritative_force_push_back_can_be_observed_again() {
    let mut watch = Watch {
        repository: "owner/repo".into(),
        number: 7,
        generation: "one".into(),
        revision: 0,
        state: CheckWatchState::default(),
        last_report: None,
        notice: None,
    };
    let old = snapshot("old", CheckState::Pending, CheckSource::GitHubActions);
    let new = snapshot("new", CheckState::Pending, CheckSource::GitHubActions);
    apply_observation(&mut watch, &old, &BTreeSet::new()).unwrap();
    apply_observation(&mut watch, &new, &BTreeSet::new()).unwrap();
    apply_observation(&mut watch, &old, &BTreeSet::new()).unwrap();
    let passed = snapshot("old", CheckState::Passed, CheckSource::GitHubActions);
    assert!(
        apply_observation(&mut watch, &passed, &BTreeSet::new())
            .unwrap()
            .is_some()
    );
}

#[test]
fn watch_list_explains_missing_expected_check() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let profile = prepare(root).unwrap();
    command(root, &["pr-watch", "owner/repo", "7"]).unwrap();
    let mut missing = snapshot("head1", CheckState::Passed, CheckSource::GitHubActions);
    missing.required = RequiredChecks::Known(vec![RequiredCheck {
        name: "lint".into(),
        app_id: None,
    }]);
    with_store(root, Some(&profile.profile_id), true, |store| {
        assert!(
            apply_observation(
                store.watches.get_mut("owner/repo#7").unwrap(),
                &missing,
                &BTreeSet::new()
            )?
            .is_none()
        );
        Ok(())
    })
    .unwrap();
    let text = command(root, &["pr-watches"]).unwrap();
    assert!(text.contains("可能已过时"));
    assert!(text.contains("预期检查还没出现：lint"));
}

#[test]
fn one_failed_watch_does_not_block_another() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let profile = prepare(root).unwrap();
    command(root, &["pr-watch", "owner/repo", "7"]).unwrap();
    command(root, &["pr-watch", "owner/repo", "8"]).unwrap();
    let watches = with_store(root, Some(&profile.profile_id), false, |store| {
        Ok(store.watches.clone())
    })
    .unwrap();
    let unavailable = record_snapshot(
        root,
        &profile.profile_id,
        "owner/repo#7",
        &watches["owner/repo#7"],
        Err("权限不足".into()),
    );
    assert!(unavailable.is_err());
    let mut pending = snapshot("head1", CheckState::Pending, CheckSource::GitHubActions);
    pending.pull_request = 8;
    assert!(
        record_snapshot(
            root,
            &profile.profile_id,
            "owner/repo#8",
            &watches["owner/repo#8"],
            Ok(pending)
        )
        .unwrap()
        .is_none()
    );
    let next = with_store(root, Some(&profile.profile_id), false, |store| {
        Ok(store.watches["owner/repo#8"].clone())
    })
    .unwrap();
    let mut passed = snapshot("head1", CheckState::Passed, CheckSource::GitHubActions);
    passed.pull_request = 8;
    assert!(
        record_snapshot(root, &profile.profile_id, "owner/repo#8", &next, Ok(passed))
            .unwrap()
            .is_some()
    );
}
