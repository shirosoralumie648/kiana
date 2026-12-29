use super::*;

fn classified(id: &str, thread: &str, at: &str, kind: Option<&str>) -> Value {
    let mut value = msg(
        id,
        "other@example.com",
        thread,
        at,
        "消息",
        &["me@example.com"],
    );
    if let Some(kind) = kind {
        value["reply_kind"] = json!(kind);
    }
    value
}

fn add_human(root: &Path, source: &Path) -> String {
    command_at(
        root,
        &[
            "add-human",
            "me@example.com",
            "T",
            "other@example.com",
            "2042-03-06",
            "17:00",
            "+08:00",
            source.to_str().unwrap(),
        ],
        ts(6, 10, 0),
    )
    .unwrap()
}

#[test]
fn automatic_reply_is_a_clue_and_only_human_reply_closes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("auto", "T", &iso(6, 16, 41), Some("automatic"))],
        ),
    );
    assert!(add_human(root, &source).contains("显式分类"));
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    assert!(format_notice(&notices[0]).contains("无人工回复"));
    let wait = read_wait(root, 1);
    assert_eq!(wait.status, ReplyWaitStatus::Waiting);
    assert_eq!(wait.automatic_reply.unwrap().message_id, "auto");
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 10)),
            true,
            None,
            vec![
                classified("human", "T", &iso(6, 17, 6), Some("human")),
                classified("auto", "T", &iso(6, 16, 41), Some("automatic")),
            ],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
    let wait = read_wait(root, 1);
    assert_eq!(wait.status, ReplyWaitStatus::Answered);
    assert_eq!(wait.evidence.unwrap().message_id, "human");
    assert!(wait.automatic_reply.is_some());
    assert!(wait.correction.is_some());
}

#[test]
fn unknown_reply_requires_manual_confirmation_and_survives_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("unknown", "T", &iso(6, 16, 45), None)],
        ),
    );
    assert!(add_human(root, &source).contains("未分类"));
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    assert!(format_notice(&notices[0]).contains("暂不能确认是否为人工答复"));
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    assert_eq!(read_wait(root, 1).status, ReplyWaitStatus::Waiting);
    assert!(
        command_at(root, &["confirm", "1"], ts(6, 17, 6))
            .unwrap()
            .contains("不代表所等事项已完成")
    );
    assert!(read_wait(root, 1).manually_confirmed);
    command_at(root, &["archive", "1"], ts(6, 17, 7)).unwrap();
    let history = command_at(root, &["history", "1"], ts(6, 17, 7)).unwrap();
    assert!(history.contains("unknown"));
    assert!(history.contains("用户手动确认"));
}

#[test]
fn old_any_mode_and_unrelated_or_disconnected_sources_remain_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("auto", "T", &iso(6, 16, 41), Some("automatic"))],
        ),
    );
    let old = add_wait(
        root,
        &source,
        "T",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    check_at(root, old.id, ts(6, 17, 0)).unwrap();
    assert_eq!(read_wait(root, old.id).status, ReplyWaitStatus::Answered);
    assert_eq!(read_wait(root, old.id).evidence.unwrap().message_id, "auto");
    add_human(root, &source);
    assert_eq!(Waits::read(root).unwrap().schema_version, 3);
    assert!(
        directory(root)
            .join("personal-reply-waits.v1.backup.json")
            .exists()
    );
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            false,
            Some("offline"),
            vec![classified("other", "OTHER", &iso(6, 16, 50), Some("human"))],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 0).is_empty());
    let wait = read_wait(root, 3);
    assert_eq!(wait.status, ReplyWaitStatus::Waiting);
    assert_eq!(wait.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert!(command_at(root, &["confirm", "3"], ts(6, 17, 1)).is_err());
}

#[test]
fn later_unknown_corrects_no_reply_once_then_complete_reclassification_corrects_again() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![],
        ),
    );
    add_human(root, &source);
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![classified("msg", "T", &iso(6, 16, 45), None)],
        ),
    );
    let correction = poll(root, &owner, 6, 17, 5);
    assert_eq!(correction.len(), 1);
    assert!(format_notice(&correction[0]).contains("暂不能确认是否为人工答复"));
    assert_eq!(
        read_wait(root, 1).correction.unwrap().previous,
        ReplyWaitOutcome::NoReply
    );
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
    // An incomplete source cannot retract an earlier unknown clue.
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 15)),
            false,
            None,
            vec![classified("msg", "T", &iso(6, 16, 45), Some("automatic"))],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 15).is_empty());
    assert!(read_wait(root, 1).uncertain_reply.is_some());
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 20)),
            true,
            None,
            vec![classified("msg", "T", &iso(6, 16, 45), Some("automatic"))],
        ),
    );
    let corrected = poll(root, &owner, 6, 17, 20);
    assert_eq!(corrected.len(), 1);
    assert!(format_notice(&corrected[0]).contains("无人工回复"));
    let wait = read_wait(root, 1);
    assert!(wait.uncertain_reply.is_none());
    assert_eq!(wait.prior_uncertain[0].message_id, "msg");
    assert_eq!(wait.outcome, Some(ReplyWaitOutcome::NoReply));
    assert!(command_at(root, &["confirm", "1"], ts(6, 17, 21)).is_err());
    assert!(poll(root, &owner, 6, 17, 25).is_empty());
}

#[test]
fn reclassified_first_unknown_never_confirms_it_when_second_is_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("A", "T", &iso(6, 16, 40), None)],
        ),
    );
    add_human(root, &source);
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 5)),
            false,
            None,
            vec![
                classified("A", "T", &iso(6, 16, 40), Some("automatic")),
                classified("B", "T", &iso(6, 16, 45), None),
            ],
        ),
    );
    assert!(command_at(root, &["confirm", "1"], ts(6, 17, 1)).is_err());
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    assert_eq!(read_wait(root, 1).uncertain_reply.unwrap().message_id, "A");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 10)),
            true,
            None,
            vec![
                classified("A", "T", &iso(6, 16, 40), Some("automatic")),
                classified("B", "T", &iso(6, 16, 45), None),
            ],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
    let wait = read_wait(root, 1);
    assert_eq!(wait.prior_uncertain[0].message_id, "A");
    assert_eq!(wait.uncertain_reply.unwrap().message_id, "B");
    command_at(root, &["confirm", "1"], ts(6, 17, 11)).unwrap();
    assert_eq!(read_wait(root, 1).evidence.unwrap().message_id, "B");
}

#[test]
fn conflicting_classifications_of_same_message_never_close_human_wait() {
    for complete in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let owner = prepare(root).unwrap().profile_id;
        let source = root.join("source.json");
        write_json(
            &source,
            &snapshot(
                "me@example.com",
                Some("T"),
                Some(&iso(6, 17, 0)),
                complete,
                None,
                vec![
                    classified("same", "T", &iso(6, 16, 45), Some("human")),
                    classified("same", "T", &iso(6, 16, 45), Some("automatic")),
                ],
            ),
        );
        assert!(add_human(root, &source).contains("矛盾分类"));
        let notices = poll(root, &owner, 6, 17, 0);
        assert_eq!(notices.len(), 1);
        assert!(format_notice(&notices[0]).contains("暂不能确认"));
        assert_eq!(read_wait(root, 1).status, ReplyWaitStatus::Waiting);
        assert!(command_at(root, &["confirm", "1"], ts(6, 17, 1)).is_err());
    }
}

#[test]
fn conflicting_classification_is_reported_even_with_another_human_reply() {
    for reverse in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        prepare(root).unwrap();
        let source = root.join("source.json");
        let mut messages = vec![
            classified("other", "T", &iso(6, 16, 40), Some("human")),
            classified("same", "T", &iso(6, 16, 45), Some("human")),
            classified("same", "T", &iso(6, 16, 45), Some("automatic")),
        ];
        if reverse {
            messages.reverse();
        }
        write_json(
            &source,
            &snapshot(
                "me@example.com",
                Some("T"),
                Some(&iso(6, 17, 0)),
                true,
                None,
                messages,
            ),
        );
        assert!(add_human(root, &source).contains("矛盾分类"));
    }
}

#[test]
fn unrelated_classifications_do_not_conflict_with_many_human_replies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    let mut messages: Vec<_> = (0..2000)
        .map(|i| classified(&format!("id-{i}"), "T", &iso(6, 16, 40), Some("human")))
        .collect();
    messages.push(classified(
        "id-0",
        "other-thread",
        &iso(6, 16, 40),
        Some("automatic"),
    ));
    let mut wrong_account = classified("id-1", "T", &iso(6, 16, 40), Some("automatic"));
    wrong_account["account"] = json!("another@example.com");
    messages.push(wrong_account);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            messages,
        ),
    );
    assert!(add_human(root, &source).contains("显式分类"));
}

#[test]
fn equal_time_conflicts_choose_first_human_in_source_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    let at = iso(6, 16, 45);
    let messages = vec![
        classified("first", "T", &at, Some("human")),
        classified("second", "T", &at, Some("human")),
        classified("second", "T", &at, Some("automatic")),
        classified("first", "T", &at, Some("automatic")),
    ];
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            messages,
        ),
    );
    add_human(root, &source);
    let wait = read_wait(root, 1);
    let view = super::super::source::read_source(source.to_str().unwrap());
    assert_eq!(view.conflicting_human_id(&wait, None).unwrap().id, "first");
}

#[test]
fn manual_confirmation_rejects_changed_evidence_with_same_id() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("same", "T", &iso(6, 16, 40), None)],
        ),
    );
    add_human(root, &source);
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("same", "T", &iso(6, 16, 41), None)],
        ),
    );
    assert!(command_at(root, &["confirm", "1"], ts(6, 17, 1)).is_err());
    assert_eq!(read_wait(root, 1).status, ReplyWaitStatus::Waiting);
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    assert_eq!(
        read_wait(root, 1).prior_uncertain[0].sent_at,
        iso(6, 16, 40)
    );
    command_at(root, &["confirm", "1"], ts(6, 17, 6)).unwrap();
    assert_eq!(read_wait(root, 1).evidence.unwrap().sent_at, iso(6, 16, 41));
}

#[test]
fn unknown_reply_after_offline_notice_is_reported_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            false,
            Some("offline"),
            vec![],
        ),
    );
    add_human(root, &source);
    command_at(root, &["prefer", "notify"], ts(6, 10, 0)).unwrap();
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![classified("unknown", "T", &iso(6, 16, 40), None)],
        ),
    );
    let notices = poll(root, &owner, 6, 17, 5);
    assert_eq!(notices.len(), 1);
    assert!(format_notice(&notices[0]).contains("暂不能确认是否为人工答复"));
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
}

#[test]
fn manual_confirmation_rejects_offline_or_incomplete_snapshot_with_old_message() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("unknown", "T", &iso(6, 16, 40), None)],
        ),
    );
    add_human(root, &source);
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    for (complete, error) in [(false, None), (true, Some("offline"))] {
        write_json(
            &source,
            &snapshot(
                "me@example.com",
                Some("T"),
                Some(&iso(6, 17, 0)),
                complete,
                error,
                vec![classified("unknown", "T", &iso(6, 16, 40), None)],
            ),
        );
        assert!(command_at(root, &["confirm", "1"], ts(6, 17, 1)).is_err());
        assert_eq!(read_wait(root, 1).status, ReplyWaitStatus::Waiting);
    }
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![classified("unknown", "T", &iso(6, 16, 40), None)],
        ),
    );
    command_at(root, &["confirm", "1"], ts(6, 17, 1)).unwrap();
}
