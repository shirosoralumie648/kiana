use super::*;

#[test]
fn full_waits_archive_and_reopen_without_reusing_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    let mut ids = Vec::new();
    for n in 0..64 {
        let wait = add_wait(
            root,
            &source,
            &format!("T{n}"),
            "other@example.com",
            "2042-03-06 17:00",
            ts(6, 10, 0),
        );
        ids.push(wait.id);
    }
    let args = [
        "add",
        "me@example.com",
        "new",
        "other@example.com",
        "2042-03-07",
        "17:00",
        "+08:00",
        source.to_str().unwrap(),
    ];
    assert!(
        command_at(root, &args, ts(7, 10, 0))
            .unwrap_err()
            .contains("64 件未结束")
    );
    for id in &ids[..63] {
        cancel_at(root, *id).unwrap();
    }
    let preview = command_at(root, &["archive"], ts(7, 10, 0)).unwrap();
    assert!(preview.contains(&format!("#{}", ids[0])));
    assert!(!preview.contains(&format!("#{}  [", ids[63])));
    assert!(command_at(root, &["archive", &ids[63].to_string()], ts(7, 10, 0)).is_err());
    for id in &ids[..63] {
        command_at(root, &["archive", &id.to_string()], ts(7, 10, 0)).unwrap();
    }
    let added = command_at(root, &args, ts(7, 10, 0)).unwrap();
    assert!(added.contains("已登记"));
    let reopened = Waits::read(root).unwrap();
    assert_eq!(reopened.waits.len(), 2);
    assert!(reopened.waits.last().unwrap().id > *ids.last().unwrap());
    assert!(
        command_at(root, &["history", &ids[0].to_string()], ts(7, 10, 0))
            .unwrap()
            .contains("已取消")
    );
    assert!(
        trigger_candidates(root, &owner, &[(ids[0], ids[0])], ts(7, 17, 0))
            .unwrap()
            .is_empty()
    );
    assert_eq!(Waits::read(root).unwrap().waits.len(), 2);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T63"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            Vec::new(),
        ),
    );
    let remaining = Waits::read(root)
        .unwrap()
        .waits
        .into_iter()
        .find(|w| w.id == ids[63])
        .unwrap();
    assert_eq!(
        trigger_candidates(
            root,
            &owner,
            &[(remaining.id, remaining.revision)],
            ts(7, 17, 0)
        )
        .unwrap()
        .len(),
        1
    );
}

#[test]
fn answered_history_keeps_evidence_and_archive_failure_is_retryable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "answer-1",
                "other@example.com",
                "T",
                &iso(6, 16, 0),
                "报价",
                &["me@example.com"],
            )],
        ),
    );
    let wait = add_wait(
        root,
        &source,
        "T",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    check_at(root, wait.id, ts(6, 17, 0)).unwrap();
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "answer-early",
                "other@example.com",
                "T",
                &iso(6, 15, 0),
                "报价",
                &["me@example.com"],
            )],
        ),
    );
    check_at(root, wait.id, ts(6, 17, 1)).unwrap();
    let archive_path =
        directory(root).join(format!("personal-reply-wait-history-{}.json", wait.id));
    fs::write(&archive_path, b"conflict").unwrap();
    let id = wait.id.to_string();
    assert!(command_at(root, &["archive", &id], ts(6, 17, 0)).is_err());
    assert_eq!(Waits::read(root).unwrap().waits.len(), 1);
    fs::remove_file(archive_path).unwrap();
    command_at(root, &["archive", &id], ts(6, 17, 0)).unwrap();
    command_at(root, &["archive", &id], ts(6, 17, 0)).unwrap();
    assert!(
        command_at(root, &["history", &id], ts(6, 17, 0))
            .unwrap()
            .contains("answer-1")
    );
    assert!(
        command_at(root, &["history", &id], ts(6, 17, 1))
            .unwrap()
            .contains("answer-early")
    );
}

#[test]
fn all_answered_can_be_archived_and_new_wait_survives_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    for n in 0..64 {
        let thread = format!("R{n}");
        write_json(
            &source,
            &snapshot(
                "me@example.com",
                Some(&thread),
                Some(&iso(6, 17, 0)),
                true,
                None,
                vec![msg(
                    &format!("answer-{n}"),
                    "other@example.com",
                    &thread,
                    &iso(6, 16, 0),
                    "报价",
                    &["me@example.com"],
                )],
            ),
        );
        let wait = add_wait(
            root,
            &source,
            &thread,
            "other@example.com",
            "2042-03-06 17:00",
            ts(6, 10, 0),
        );
        check_at(root, wait.id, ts(6, 17, 0)).unwrap();
    }
    let ids: Vec<_> = Waits::read(root)
        .unwrap()
        .waits
        .iter()
        .map(|w| w.id)
        .collect();
    for id in &ids {
        command_at(root, &["archive", &id.to_string()], ts(7, 10, 0)).unwrap();
    }
    let wait = add_wait(
        root,
        &source,
        "new",
        "other@example.com",
        "2042-03-07 17:00",
        ts(7, 10, 0),
    );
    assert_eq!(Waits::read(root).unwrap().waits[0].id, wait.id);
    assert!(
        command_at(root, &["history", &ids[0].to_string()], ts(7, 10, 0))
            .unwrap()
            .contains("answer-0")
    );
}

#[test]
fn all_cancelled_can_be_archived_and_reopened() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    let mut ids = Vec::new();
    for n in 0..64 {
        let wait = add_wait(
            root,
            &source,
            &format!("T{n}"),
            "other@example.com",
            "2042-03-06 17:00",
            ts(6, 10, 0),
        );
        cancel_at(root, wait.id).unwrap();
        ids.push(wait.id);
    }
    for id in ids {
        command_at(root, &["archive", &id.to_string()], ts(7, 10, 0)).unwrap();
    }
    let wait = add_wait(
        root,
        &source,
        "new",
        "other@example.com",
        "2042-03-07 17:00",
        ts(7, 10, 0),
    );
    assert_eq!(Waits::read(root).unwrap().waits[0].id, wait.id);
}

#[test]
fn pending_archive_blocks_recheck_and_retries_without_losing_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "answer-late",
                "other@example.com",
                "T",
                &iso(6, 17, 5),
                "报价",
                &["me@example.com"],
            )],
        ),
    );
    let wait = add_wait(
        root,
        &source,
        "T",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    check_at(root, wait.id, ts(6, 17, 5)).unwrap();
    let live_path = directory(root).join(FILE);
    let before = fs::read(&live_path).unwrap();
    let id = wait.id.to_string();
    command_at(root, &["archive", &id], ts(6, 17, 5)).unwrap();
    // Simulate a failure before the live file replacement after history was written.
    write_atomic(&live_path, &before, AtomicWriteMode::Private).unwrap();
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "answer-early",
                "other@example.com",
                "T",
                &iso(6, 16, 55),
                "报价",
                &["me@example.com"],
            )],
        ),
    );
    assert!(
        command_at(root, &["check", &id], ts(6, 17, 10))
            .unwrap_err()
            .contains("先重试")
    );
    command_at(root, &["archive", &id], ts(6, 17, 10)).unwrap();
    assert!(
        command_at(root, &["check", &id], ts(6, 17, 10))
            .unwrap_err()
            .contains("history")
    );
    assert!(
        command_at(root, &["history", &id], ts(6, 17, 10))
            .unwrap()
            .contains("answer-late")
    );
}

#[test]
fn full_history_rejects_archive_and_keeps_live_record() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    let wait = add_wait(
        root,
        &source,
        "T",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    cancel_at(root, wait.id).unwrap();
    for n in 0..4096 {
        fs::write(
            directory(root).join(format!("personal-reply-wait-history-dummy-{n}")),
            b"",
        )
        .unwrap();
    }
    assert!(
        command_at(root, &["archive", &wait.id.to_string()], ts(6, 10, 0))
            .unwrap_err()
            .contains("4096")
    );
    assert_eq!(Waits::read(root).unwrap().waits.len(), 1);
}
