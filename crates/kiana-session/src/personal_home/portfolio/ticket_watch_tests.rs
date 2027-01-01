use super::*;

fn put(root: &Path, id: &str, revision: Option<u64>) {
    update(root, |state| {
        let row = state.tickets.iter_mut().find(|row| row.id == id).unwrap();
        let Some(revision) = revision else {
            // The real site report can invalidate the current checkout basis
            // while preserving an Accepted handoff and its activity history.
            row.site_check = Some(serde_json::from_value(serde_json::json!({
                "observedAtMs": 1, "status": "changed",
            })).unwrap());
            return Ok(());
        };
        row.state = State::Accepted;
        row.site_check = None;
        row.receipt = Some(serde_json::from_value(serde_json::json!({
            "workId": 1, "workUid": "source-work", "runId": "run-source",
            "lifecycle": "accepted", "evidence": 0, "phase": null,
            "progress": {"revision": revision, "workspaceRevision": "git:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "milestones": null, "escalated": false,
                "workerStatus": "success", "checks": null, "workerTokens": null, "toolCalls": null}
        })).unwrap());
        Ok(())
    }).unwrap();
}

fn fixture(root: &Path) -> (String, String, String, String) {
    for alias in ["upstream", "desk", "others"] {
        let project = root.join(alias);
        fs::create_dir(&project).unwrap();
        link(root, &project, alias).unwrap();
    }
    let checks = || vec!["Review the local receipt".to_owned()];
    let left = enqueue(root, "upstream", "Sales data", checks()).unwrap();
    let right = enqueue(root, "upstream", "Refund list", checks()).unwrap();
    let deps = || vec![left.clone(), right.clone()];
    let first = enqueue_after(root, "desk", "Monthly figures", checks(), deps()).unwrap();
    let second = enqueue_after(root, "desk", "Monthly appendix", checks(), deps()).unwrap();
    (left, right, first, second)
}

#[test]
fn waiting_reasons_follow_each_id_and_stay_local_to_the_selected_report() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (left, right, first, _) = fixture(root);
    watch_ticket(root, &first, true).unwrap();
    let brief = desk_summary(root, Some(&first), false).unwrap();
    assert!(brief.contains(&format!("{left} · 尚未接单")));
    assert!(!brief.contains("Sales data") && !brief.contains("Refund list"));
    put(root, &left, Some(1));
    put(root, &right, Some(1));
    assert!(
        !ticket_watch_command(root, &["watches"])
            .unwrap()
            .contains("查原工单")
    );
    put(root, &left, None);
    let watch = ticket_watch_command(root, &["watches"]).unwrap();
    assert!(watch.contains(&format!("{left} · 约定或版本已变更")));
    assert!(!watch.contains(&right));

    let mut state = projection::snapshot(root).unwrap();
    for (row, checks) in state.tickets.iter_mut().take(2).zip([
        crate::acceptance::AcceptanceStatus::Failed,
        crate::acceptance::AcceptanceStatus::Unverified,
    ]) {
        row.state = State::NeedsReview;
        row.site_check = None;
        row.receipt
            .as_mut()
            .unwrap()
            .progress
            .as_mut()
            .unwrap()
            .checks = Some(checks);
    }
    let ids = dependencies::waiting_for(&state, &state.tickets[2]);
    let mixed = waiting::explain(&state, &ids, false, waiting::View::List);
    assert!(mixed.contains(&format!("{left} · 检查失败")));
    assert!(mixed.contains(&format!("{right} · 检查未验证")));
    state.tickets[0].outdated = true;
    state.tickets[1].receipt = None;
    let refreshed = waiting::explain(&state, &ids, false, waiting::View::List);
    assert!(refreshed.contains(&format!("{left} · 约定或版本已变更")));
    assert!(refreshed.contains(&format!("{right} · 待核对")));
    assert!(!refreshed.contains("由你"));
}

#[test]
fn groups_last_acceptance_and_rechecks_stale_links_without_claiming() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (left, right, first, second) = fixture(root);
    ticket_watch_command(root, &["watch", &first]).unwrap();
    ticket_watch_command(root, &["watch", &second]).unwrap();
    assert!(
        ticket_watch_command(root, &["watches"])
            .unwrap()
            .contains("等待前置验收")
    );
    put(root, &left, Some(1));
    assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
    put(root, &right, Some(3));
    assert!(
        poll_ticket_unlocks(root, Some("others"))
            .unwrap()
            .is_empty()
    );
    let groups = poll_ticket_unlocks(root, Some("desk")).unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.unlocked.len(), 2);
    assert_eq!(
        group.prerequisites,
        [TicketAcceptedVersion {
            ticket: right,
            revision: 3
        }]
    );
    let notice = group.unlocked.iter().find(|row| row.id == first).unwrap();
    assert_eq!(notice.prerequisites.len(), 2);
    let visible = BTreeSet::from([notice.event.clone()]);
    let owner = projection::snapshot(root).unwrap().profile;
    assert!(refresh_ticket_unlocks(root, None, Some("other-profile"), &visible).is_err());
    let current = refresh_ticket_unlocks(root, None, Some(&owner), &visible).unwrap();
    assert_eq!(current[0].unlocked, [notice.clone()]);
    let repeated = refresh_ticket_unlocks(root, None, Some(&owner), &visible).unwrap();
    assert_eq!(repeated[0].unlocked, [notice.clone()]);
    let watched = ticket_watch_command(root, &["watches"]).unwrap();
    assert!(watched.contains("第 3 版") && watched.contains("第 1 版"));
    assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
    let preview = review_ticket_unlock(root, &first, &notice.event).unwrap();
    assert_eq!(preview.sources(), ["upstream"]);
    for row in &projection::snapshot(root).unwrap().tickets[2..] {
        assert_eq!(row.state, State::Queued);
        assert!(row.reserved_run_id.is_none());
    }
    put(root, &left, None);
    assert!(
        refresh_ticket_unlocks(root, None, Some(&owner), &visible)
            .unwrap()
            .is_empty()
    );
    // A successful empty revalidation withdraws the old entry. Supplying
    // the retained event again cannot make the stale event visible.
    assert!(
        refresh_ticket_unlocks(root, None, Some(&owner), &visible)
            .unwrap()
            .is_empty()
    );
    assert!(review_ticket_unlock(root, &first, &notice.event).is_err());
    put(root, &left, Some(1));
    assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
    put(root, &left, None);
    put(root, &left, Some(4));
    let next = poll_ticket_unlocks(root, None).unwrap();
    assert_eq!(
        next[0].prerequisites,
        [TicketAcceptedVersion {
            ticket: left,
            revision: 4
        }]
    );
    let update = next[0].unlocked.iter().find(|row| row.id == first).unwrap();
    assert_ne!(update.event, notice.event);
    assert!(review_ticket_unlock(root, &first, &notice.event).is_err());
    review_ticket_unlock(root, &first, &update.event).unwrap();
    cancel(root, &first).unwrap();
    assert!(review_ticket_unlock(root, &first, &update.event).is_err());
}

#[test]
fn watching_stock_ready_rows_is_quiet_and_unwatch_withdraws_pending_events() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (left, right, first, second) = fixture(root);
    put(root, &left, Some(1));
    put(root, &right, Some(1));
    watch_ticket(root, &first, true).unwrap();
    assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
    put(root, &right, None);
    watch_ticket(root, &second, true).unwrap();
    put(root, &right, Some(2));
    ticket_watch_command(root, &["unwatch", &second]).unwrap();
    let groups = poll_ticket_unlocks(root, None).unwrap();
    assert_eq!(groups[0].unlocked.len(), 1);
    assert_eq!(groups[0].unlocked[0].id, first);
    assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
}
