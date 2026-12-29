use super::*;

fn setup(root: &Path, source: &Path) -> (String, ReplyWait) {
    let owner = prepare(root).unwrap().profile_id;
    let wait = add_wait(
        root,
        source,
        "T",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    command_at(
        root,
        &["goal", "add", &wait.id.to_string(), "本次报价"],
        ts(6, 10, 0),
    )
    .unwrap();
    command_at(
        root,
        &["goal", "add", &wait.id.to_string(), "演示时间"],
        ts(6, 10, 0),
    )
    .unwrap();
    (owner, wait)
}

#[test]
fn received_reply_does_not_confirm_goals_and_only_pending_is_reminded() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source.json");
    let (owner, wait) = setup(root, &source);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "reply",
                "other@example.com",
                "T",
                &iso(6, 16, 45),
                "收到，明天发",
                &["me@example.com"],
            )],
        ),
    );
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "1"],
        ts(6, 16, 50),
    )
    .unwrap();
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    let notice = format_notice(&notices[0]);
    assert!(notice.contains("演示时间"));
    assert!(!notice.contains("本次报价"));
    assert!(notice.contains("原线程 T"));
    let data = Waits::read(root).unwrap();
    assert_eq!(data.schema_version, 4);
    assert_eq!(data.waits[0].status, ReplyWaitStatus::Waiting);
    assert_eq!(
        data.waits[0].goal_reply.as_ref().unwrap().message_id,
        "reply"
    );
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "2"],
        ts(6, 17, 6),
    )
    .unwrap();
    assert_eq!(read_wait(root, wait.id).status, ReplyWaitStatus::Completed);
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
}

#[test]
fn reopen_invalidates_stale_checks_and_preserves_user_history() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source.json");
    let (owner, wait) = setup(root, &source);
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "1"],
        ts(6, 11, 0),
    )
    .unwrap();
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "2"],
        ts(6, 11, 1),
    )
    .unwrap();
    let old_revision = read_wait(root, wait.id).revision;
    command_at(
        root,
        &["goal", "reopen", &wait.id.to_string(), "2"],
        ts(6, 11, 2),
    )
    .unwrap();
    assert!(
        trigger_candidates(root, &owner, &[(wait.id, old_revision)], ts(6, 17, 0))
            .unwrap()
            .is_empty()
    );
    let reopened = read_wait(root, wait.id);
    assert!(reopened.goals[0].confirmed());
    assert!(!reopened.goals[1].confirmed());
    assert_eq!(reopened.goals[1].events.len(), 2);
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    assert!(format_notice(&notices[0]).contains("演示时间"));
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
}

#[test]
fn unavailable_source_does_not_infer_completion_and_history_is_archivable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("missing.json");
    let (owner, wait) = setup(root, &source);
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    let notice = format_notice(&notices[0]);
    assert!(notice.contains("本次报价"));
    assert!(notice.contains("演示时间"));
    assert!(notice.contains("无法读取来源"));
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "1"],
        ts(6, 17, 1),
    )
    .unwrap();
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "2"],
        ts(6, 17, 6),
    )
    .unwrap();
    command_at(root, &["archive", &wait.id.to_string()], ts(6, 17, 7)).unwrap();
    let history = command_at(root, &["history", &wait.id.to_string()], ts(6, 17, 7)).unwrap();
    assert!(history.contains("用户确认"));
    assert!(history.contains("本次报价"));
    assert!(history.contains("演示时间"));
}

#[test]
fn adding_goals_migrates_v3_with_backup_and_invalid_commands_do_not_change_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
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
    .unwrap();
    let before = fs::read(directory(root).join(FILE)).unwrap();
    command_at(root, &["goal", "add", "1", "报价"], ts(6, 10, 0)).unwrap();
    assert_eq!(
        fs::read(directory(root).join("personal-reply-waits.v3.backup.json")).unwrap(),
        before
    );
    let current = fs::read(directory(root).join(FILE)).unwrap();
    assert!(command_at(root, &["goal", "done", "1", "99"], ts(6, 11, 0)).is_err());
    assert!(command_at(root, &["confirm", "1"], ts(6, 11, 0)).is_err());
    assert_eq!(fs::read(directory(root).join(FILE)).unwrap(), current);
}

#[test]
fn earlier_reply_corrects_evidence_without_marking_any_goal_done() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source.json");
    let (owner, wait) = setup(root, &source);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![msg(
                "late",
                "other@example.com",
                "T",
                &iso(6, 17, 5),
                "报价稍后",
                &["me@example.com"],
            )],
        ),
    );
    assert_eq!(poll(root, &owner, 6, 17, 5).len(), 1);
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 10)),
            true,
            None,
            vec![
                msg(
                    "early",
                    "other@example.com",
                    "T",
                    &iso(6, 16, 55),
                    "收到",
                    &["me@example.com"],
                ),
                msg(
                    "late",
                    "other@example.com",
                    "T",
                    &iso(6, 17, 5),
                    "报价稍后",
                    &["me@example.com"],
                ),
            ],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 10).is_empty());
    let saved = read_wait(root, wait.id);
    assert_eq!(saved.goal_reply.unwrap().message_id, "early");
    assert_eq!(saved.prior_evidence[0].message_id, "late");
    assert!(saved.goals.iter().all(|goal| !goal.confirmed()));
}

#[test]
fn goal_limit_and_cancelled_wait_keep_existing_state() {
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
    for n in 0..16 {
        command_at(
            root,
            &["goal", "add", &wait.id.to_string(), &format!("事项{n}")],
            ts(6, 10, 0),
        )
        .unwrap();
    }
    let before = fs::read(directory(root).join(FILE)).unwrap();
    assert!(
        command_at(
            root,
            &["goal", "add", &wait.id.to_string(), "超额"],
            ts(6, 10, 0)
        )
        .is_err()
    );
    assert_eq!(fs::read(directory(root).join(FILE)).unwrap(), before);
    cancel_at(root, wait.id).unwrap();
    assert!(
        command_at(
            root,
            &["goal", "done", &wait.id.to_string(), "1"],
            ts(6, 11, 0)
        )
        .is_err()
    );
    assert!(
        command_at(
            root,
            &["goal", "reopen", &wait.id.to_string(), "1"],
            ts(6, 11, 0)
        )
        .is_err()
    );
}

#[test]
fn archived_goal_actions_distinguish_finished_from_pending_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source.json");
    let (_, wait) = setup(root, &source);
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "1"],
        ts(6, 11, 0),
    )
    .unwrap();
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "2"],
        ts(6, 11, 1),
    )
    .unwrap();
    let live_path = directory(root).join(FILE);
    let live = fs::read(&live_path).unwrap();
    command_at(root, &["archive", &wait.id.to_string()], ts(6, 11, 2)).unwrap();
    let missing = command_at(
        root,
        &["goal", "reopen", &wait.id.to_string(), "2"],
        ts(6, 11, 3),
    )
    .unwrap_err();
    assert!(missing.contains("history"));
    assert!(!missing.contains("先重试"));
    write_atomic(&live_path, &live, AtomicWriteMode::Private).unwrap();
    let pending = command_at(
        root,
        &["goal", "reopen", &wait.id.to_string(), "2"],
        ts(6, 11, 4),
    )
    .unwrap_err();
    assert!(pending.contains("先重试"));
    command_at(root, &["archive", &wait.id.to_string()], ts(6, 11, 5)).unwrap();
}

#[test]
fn archived_human_confirm_distinguishes_finished_from_pending_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source.json");
    let owner = prepare(root).unwrap().profile_id;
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
    .unwrap();
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "unknown",
                "other@example.com",
                "T",
                &iso(6, 16, 40),
                "收到",
                &["me@example.com"],
            )],
        ),
    );
    assert_eq!(poll(root, &owner, 6, 17, 0).len(), 1);
    command_at(root, &["confirm", "1"], ts(6, 17, 1)).unwrap();
    let live_path = directory(root).join(FILE);
    let live = fs::read(&live_path).unwrap();
    command_at(root, &["archive", "1"], ts(6, 17, 2)).unwrap();
    assert!(
        command_at(root, &["confirm", "1"], ts(6, 17, 3))
            .unwrap_err()
            .contains("history")
    );
    write_atomic(&live_path, &live, AtomicWriteMode::Private).unwrap();
    assert!(
        command_at(root, &["confirm", "1"], ts(6, 17, 4))
            .unwrap_err()
            .contains("先重试")
    );
    command_at(root, &["archive", "1"], ts(6, 17, 5)).unwrap();
}
