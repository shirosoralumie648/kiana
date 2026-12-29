use super::check::{
    add_at, cancel_at, check_at, poll_at, poll_replies, reschedule_at, set_prefer_at,
    trigger_candidates,
};
use super::commands::command_at;
use super::display::{format_notice, format_report};
use super::source::parse_source_bytes;
use super::*;
use serde_json::json;

fn ts(day: u32, hour: u32, minute: u32) -> i64 {
    FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2042, 3, day, hour, minute, 0)
        .single()
        .unwrap()
        .timestamp()
}

fn zone_ts(offset_hours: i32, day: u32, hour: u32, minute: u32) -> i64 {
    FixedOffset::east_opt(offset_hours * 3600)
        .unwrap()
        .with_ymd_and_hms(2042, 3, day, hour, minute, 0)
        .single()
        .unwrap()
        .timestamp()
}

fn iso(day: u32, hour: u32, minute: u32) -> String {
    format!("2042-03-{day:02}T{hour:02}:{minute:02}:00+08:00")
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn snapshot(
    account: &str,
    thread: Option<&str>,
    synced: Option<&str>,
    complete: bool,
    error: Option<&str>,
    messages: Vec<Value>,
) -> Value {
    json!({
        "schema_version": 1,
        "account": account,
        "thread_id": thread,
        "subject": "合同",
        "synced_until": synced,
        "complete": complete,
        "error": error,
        "messages": messages,
    })
}

fn msg(id: &str, from: &str, thread: &str, sent: &str, snippet: &str, to: &[&str]) -> Value {
    json!({
        "id": id,
        "thread_id": thread,
        "from": from,
        "to": to,
        "subject": "合同",
        "snippet": snippet,
        "sent_at": sent,
    })
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, kiana_json::stringify_native(value)).unwrap();
}

fn sync_line(account: &str, thread: &str, synced: Option<&str>, complete: bool) -> Value {
    json!({
        "kind": "sync",
        "schema_version": 1,
        "account": account,
        "thread_id": thread,
        "subject": "合同",
        "synced_until": synced,
        "complete": complete,
    })
}

fn msg_line(id: &str, from: &str, thread: &str, sent: &str, snippet: &str, to: &[&str]) -> Value {
    json!({
        "kind": "message",
        "id": id,
        "thread_id": thread,
        "from": from,
        "to": to,
        "subject": "合同",
        "snippet": snippet,
        "sent_at": sent,
    })
}

fn write_lines(path: &Path, lines: &[Value]) {
    let body = lines
        .iter()
        .map(kiana_json::stringify_native)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(path, body).unwrap();
}

fn add_wait(
    root: &Path,
    source: &Path,
    thread: &str,
    from: &str,
    deadline: &str,
    now: i64,
) -> ReplyWait {
    add_at(
        root,
        NewWait {
            account: "me@example.com".into(),
            thread_id: thread.into(),
            from: from.into(),
            deadline_local: deadline.into(),
            timezone: "+08:00".into(),
            source: path_str(source),
            text: "等回复".into(),
        },
        now,
    )
    .unwrap()
}

fn read_wait(root: &Path, id: u32) -> ReplyWait {
    Waits::read(root)
        .unwrap()
        .waits
        .into_iter()
        .find(|wait| wait.id == id)
        .unwrap()
}

fn poll(root: &Path, owner: &str, day: u32, hour: u32, minute: u32) -> Vec<ReplyWaitNotice> {
    poll_at(root, owner, || ts(day, hour, minute)).unwrap()
}

#[test]
fn late_sync_is_inconclusive_then_corrects_by_source_time() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 16, 55)),
            true,
            None,
            Vec::new(),
        ),
    );
    let wait = add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    assert_eq!(wait.id, 1);

    // 17:00 时来源只同步到 16:55，不能由收件箱没更新推断对方没回。
    assert!(poll(root, &owner, 6, 17, 0).is_empty());
    let report = check_at(root, 1, ts(6, 17, 0)).unwrap();
    assert!(report.checked);
    assert!(report.notice.is_none());
    let text = format_report(&report);
    assert!(text.contains("暂时无法确认，最后成功检查于 2042-03-06 16:55"));
    assert!(text.contains("未覆盖截止时间 2042-03-06 17:00"));
    assert!(text.contains("按打扰偏好稍后复查"));
    assert!(!text.contains("确认无回复"));
    let listed = list(root).unwrap();
    assert!(listed.contains("暂时无法确认，最后成功检查于 2042-03-06 16:55"));
    assert!(!listed.contains("确认无回复"));
    assert!(!listed.contains("已提醒一次"));

    // 改成立即通知后，无法确认只提醒一次。
    assert!(
        command_at(root, &["prefer", "notify"], ts(6, 17, 0))
            .unwrap()
            .contains("无法确认时立即通知")
    );
    let notified = check_at(root, 1, ts(6, 17, 1)).unwrap();
    let notice = notified.notice.as_ref().unwrap();
    assert_eq!(notice.kind, ReplyNoticeKind::Inconclusive);
    let notice_text = format_notice(notice);
    assert!(notice_text.contains("暂时无法确认，最后成功检查于 2042-03-06 16:55"));
    assert!(format_report(&notified).contains("已按打扰偏好通知"));
    let saved = read_wait(root, 1);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert_eq!(saved.next_check_at, Some(ts(6, 17, 6)));
    assert_eq!(
        saved.reminder.as_ref().unwrap().kind,
        ReplyNoticeKind::Inconclusive
    );
    assert_eq!(
        saved.reminder.as_ref().unwrap().status,
        ReplyNoticeStatus::Claimed
    );
    let again = check_at(root, 1, ts(6, 17, 2)).unwrap();
    assert!(again.notice.is_none());
    assert!(format_report(&again).contains("已保留此前的提醒，本次不重复打扰"));

    // 17:05 同步补齐，按来源时间 16:58 结案，旧提醒标明已更正。
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![msg(
                "m1",
                "alice@example.com",
                "T1",
                &iso(6, 16, 58),
                "收到，稍后确认",
                &["me@example.com"],
            )],
        ),
    );
    let resolved = check_at(root, 1, ts(6, 17, 5)).unwrap();
    assert!(resolved.checked);
    assert!(resolved.notice.is_none());
    let text = format_report(&resolved);
    assert!(text.contains("已结案"));
    assert!(text.contains("来源时间 2042-03-06T16:58:00+08:00"));
    assert!(text.contains("安静结束"));
    assert!(text.contains("按来源时间结案，旧提醒已更正或撤销"));
    assert!(text.contains("回查：:work agenda wait check 1"));
    let saved = read_wait(root, 1);
    assert_eq!(saved.status, ReplyWaitStatus::Answered);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::Answered));
    let evidence = saved.evidence.as_ref().unwrap();
    assert_eq!(evidence.message_id, "m1");
    assert_eq!(evidence.from, "alice@example.com");
    assert_eq!(evidence.sent_at, "2042-03-06T16:58:00+08:00");
    assert_eq!(evidence.sent_at_unix, ts(6, 16, 58));
    assert!(!evidence.late);
    let reminder = saved.reminder.as_ref().unwrap();
    assert_eq!(reminder.kind, ReplyNoticeKind::Inconclusive);
    assert_eq!(reminder.status, ReplyNoticeStatus::Corrected);
    assert_eq!(reminder.corrected_at, Some(ts(6, 17, 5)));
    let correction = saved.correction.as_ref().unwrap();
    assert_eq!(correction.previous, ReplyWaitOutcome::Inconclusive);
    assert_eq!(correction.current, ReplyWaitOutcome::Answered);
    assert_eq!(
        correction.sent_at.as_deref(),
        Some("2042-03-06T16:58:00+08:00")
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("已回复"));
    assert!(listed.contains("旧提醒已标明已更正"));
    assert!(listed.contains("更正：按来源时间结案，旧提醒已更正或撤销"));
    assert!(poll(root, &owner, 6, 17, 6).is_empty());
    assert!(
        command_at(root, &["check", "1"], ts(6, 17, 6))
            .unwrap()
            .contains("已结案：收到")
    );
}

#[test]
fn a_running_desk_reports_a_missing_reply_once_without_a_manual_check() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    write_json(
        &source,
        &json!({
            "schema_version": 1, "account": "me@example.com", "thread_id": "T1", "subject": "合同",
            "synced_until": "2020-03-06T17:00:00+08:00", "complete": true, "error": null,
            "messages": []
        }),
    );
    let before = ts(6, 16, 0) - 22 * 366 * 86_400;
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2020-03-06 17:00",
        before,
    );

    let lines = poll_replies(root, &owner).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("alice@example.com 到截止时间还没回信") && lines[0].contains("合同"),
        "{lines:?}"
    );
    assert!(poll_replies(root, &owner).unwrap().is_empty());
}

#[test]
fn no_reply_reminds_once_across_restart_and_concurrency_then_late_reply_updates_same_record() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "m0",
                "me@example.com",
                "T1",
                &iso(6, 16, 50),
                "请确认合同",
                &["alice@example.com"],
            )],
        ),
    );
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );

    // 未到截止时间不读取来源。
    assert!(poll(root, &owner, 6, 16, 59).is_empty());
    assert_eq!(read_wait(root, 1).last_checked_at, None);

    // 两个定时唤醒并发（模拟重启后重入），只产生一个有效提醒。
    let observed = std::thread::scope(|scope| {
        let threads = [0, 1].map(|_| scope.spawn(|| poll(root, &owner, 6, 17, 0)));
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    let notices: Vec<ReplyWaitNotice> = observed.into_iter().flatten().collect();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, 1);
    assert_eq!(notices[0].kind, ReplyNoticeKind::NoReply);
    assert_eq!(notices[0].subject.as_deref(), Some("合同"));
    assert_eq!(
        notices[0].thread_last.as_deref(),
        Some("2042-03-06 16:50 me@example.com（m0）「请确认合同」")
    );
    let notice_text = format_notice(&notices[0]);
    assert!(notice_text.contains("已确认无回复，附原线程"));
    assert!(notice_text.contains("主题 合同"));
    assert!(notice_text.contains("最后消息 2042-03-06 16:50 me@example.com（m0）「请确认合同」"));
    let listed = list(root).unwrap();
    assert!(listed.contains("已提醒无回复"));
    assert!(listed.contains("已提醒一次，原线程 T1（主题 合同，最后消息 2042-03-06 16:50 me@example.com（m0）「请确认合同」）"));

    // 重启后和迟到事件都不能重复提醒。
    let saved = read_wait(root, 1);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::NoReply));
    assert_eq!(
        saved.reminder.as_ref().unwrap().kind,
        ReplyNoticeKind::NoReply
    );
    assert_eq!(
        saved.reminder.as_ref().unwrap().status,
        ReplyNoticeStatus::Claimed
    );
    assert_eq!(saved.reminder.as_ref().unwrap().revision, saved.revision);
    assert!(poll(root, &owner, 6, 17, 1).is_empty());
    assert!(
        trigger_candidates(root, &owner, &[(1, saved.revision)], ts(6, 17, 1))
            .unwrap()
            .is_empty()
    );
    assert_eq!(read_wait(root, 1).status, ReplyWaitStatus::Waiting);

    // 17:05 才真正回复：更新同一条记录，原提醒已更正，不产生新提醒。
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![
                msg(
                    "m0",
                    "me@example.com",
                    "T1",
                    &iso(6, 16, 50),
                    "请确认合同",
                    &["alice@example.com"],
                ),
                msg(
                    "m2",
                    "alice@example.com",
                    "T1",
                    &iso(6, 17, 5),
                    "好的，确认",
                    &["me@example.com"],
                ),
            ],
        ),
    );
    let revision = saved.revision;
    let outcomes = std::thread::scope(|scope| {
        let poller = scope.spawn(|| poll(root, &owner, 6, 17, 5));
        let trigger = scope
            .spawn(|| trigger_candidates(root, &owner, &[(1, revision)], ts(6, 17, 5)).unwrap());
        let checker = scope.spawn(|| check_at(root, 1, ts(6, 17, 5)).unwrap());
        (
            poller.join().unwrap(),
            trigger.join().unwrap(),
            checker.join().unwrap(),
        )
    });
    assert!(outcomes.0.is_empty());
    assert!(outcomes.1.is_empty());
    assert!(outcomes.2.notice.is_none());
    let answered = read_wait(root, 1);
    assert_eq!(answered.status, ReplyWaitStatus::Answered);
    assert_eq!(answered.outcome, Some(ReplyWaitOutcome::Answered));
    let evidence = answered.evidence.as_ref().unwrap();
    assert_eq!(evidence.message_id, "m2");
    assert_eq!(evidence.from, "alice@example.com");
    assert_eq!(evidence.sent_at, "2042-03-06T17:05:00+08:00");
    assert_eq!(evidence.sent_at_unix, ts(6, 17, 5));
    assert!(evidence.late);
    let reminder = answered.reminder.as_ref().unwrap();
    assert_eq!(reminder.kind, ReplyNoticeKind::NoReply);
    assert_eq!(reminder.status, ReplyNoticeStatus::Corrected);
    assert_eq!(reminder.corrected_at, Some(ts(6, 17, 5)));
    let correction = answered.correction.as_ref().unwrap();
    assert_eq!(correction.previous, ReplyWaitOutcome::NoReply);
    assert_eq!(correction.current, ReplyWaitOutcome::Answered);
    assert_eq!(
        correction.note.as_deref(),
        Some("迟到回复：已更新同一条记录，原提醒已更正")
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("已回复"));
    assert!(listed.contains("晚于截止时间"));
    assert!(listed.contains("旧提醒已标明已更正"));
    assert!(listed.contains("迟到回复：已更新同一条记录，原提醒已更正"));
    assert_eq!(Waits::read(root).unwrap().waits.len(), 1);
    assert!(poll(root, &owner, 6, 17, 6).is_empty());
}

#[test]
fn strict_matching_ignores_same_name_other_thread_own_followup_and_old_mail() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    let mut other_account = msg(
        "other-account",
        "alice@example.com",
        "T1",
        &iso(6, 16, 58),
        "别的账号",
        &["other@example.com"],
    );
    other_account["account"] = json!("other@example.com");
    let mut messages = vec![
        msg(
            "other-name",
            "Alice <alice@other.com>",
            "T1",
            &iso(6, 16, 58),
            "同名不同地址",
            &["me@example.com"],
        ),
        msg(
            "other-thread",
            "alice@example.com",
            "T2",
            &iso(6, 16, 58),
            "同地址别的线程",
            &["me@example.com"],
        ),
        msg(
            "self",
            "me@example.com",
            "T1",
            &iso(6, 16, 59),
            "我自己跟进",
            &["alice@example.com"],
        ),
        msg(
            "before-since",
            "alice@example.com",
            "T1",
            &iso(6, 16, 30),
            "等待之前",
            &["me@example.com"],
        ),
        msg(
            "other-recipient",
            "alice@example.com",
            "T1",
            &iso(6, 16, 58),
            "发给别人",
            &["bob@example.com"],
        ),
        other_account,
        msg(
            "t2-latest",
            "bob@example.com",
            "T2",
            &iso(6, 17, 0),
            "别的线程最新",
            &["me@example.com"],
        ),
    ];
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            messages.clone(),
        ),
    );
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, ReplyNoticeKind::NoReply);
    let last = notices[0].thread_last.as_deref().unwrap();
    assert!(last.contains("16:59") && last.contains("我自己跟进"));
    assert!(!last.contains("别的线程最新"));
    assert_eq!(read_wait(root, 1).outcome, Some(ReplyWaitOutcome::NoReply));

    // 只有地址、线程、时间都符合条件的回复才能关闭原等待。
    messages.push(msg(
        "good",
        "alice@example.com",
        "T1",
        &iso(6, 16, 58),
        "真实回复",
        &["me@example.com"],
    ));
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            messages,
        ),
    );
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    let answered = read_wait(root, 1);
    assert_eq!(answered.status, ReplyWaitStatus::Answered);
    let evidence = answered.evidence.as_ref().unwrap();
    assert_eq!(evidence.message_id, "good");
    assert_eq!(evidence.sent_at, "2042-03-06T16:58:00+08:00");
    assert!(!evidence.late);
    assert_eq!(
        answered.reminder.as_ref().unwrap().status,
        ReplyNoticeStatus::Corrected
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("已回复"));
    assert!(listed.contains("消息 good"));
}

#[test]
fn cancel_and_reschedule_revoke_old_reminders_and_fence_old_triggers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source_cancel = root.join("cancel.json");
    let source_change = root.join("change.json");
    for (path, thread) in [(&source_cancel, "T2"), (&source_change, "T3")] {
        write_json(
            path,
            &snapshot(
                "me@example.com",
                Some(thread),
                Some(&iso(6, 17, 0)),
                true,
                None,
                Vec::new(),
            ),
        );
    }
    let cancelled_id = add_wait(
        root,
        &source_cancel,
        "T2",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    )
    .id;
    let changed_id = add_wait(
        root,
        &source_change,
        "T3",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    )
    .id;
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 2);
    assert!(
        notices
            .iter()
            .all(|notice| notice.kind == ReplyNoticeKind::NoReply)
    );
    let old_cancel_rev = read_wait(root, cancelled_id).revision;
    let old_change_rev = read_wait(root, changed_id).revision;

    // 取消后旧提醒撤销，旧触发不能重新激活。
    let cancelled = cancel_at(root, cancelled_id).unwrap();
    assert_eq!(cancelled.status, ReplyWaitStatus::Cancelled);
    assert!(cancelled.revision > old_cancel_rev);
    let reminder = cancelled.reminder.as_ref().unwrap();
    assert_eq!(reminder.status, ReplyNoticeStatus::Revoked);
    assert_eq!(reminder.reason.as_deref(), Some("已取消"));
    assert!(
        trigger_candidates(
            root,
            &owner,
            &[(cancelled_id, old_cancel_rev)],
            ts(6, 17, 1)
        )
        .unwrap()
        .is_empty()
    );
    let saved = read_wait(root, cancelled_id);
    assert_eq!(saved.status, ReplyWaitStatus::Cancelled);
    assert_eq!(saved.revision, cancelled.revision);
    assert_eq!(saved.outcome, None);
    assert!(cancel_at(root, cancelled_id).is_err());
    assert!(
        reschedule_at(
            root,
            cancelled_id,
            "2042-03-06 19:00",
            "+08:00",
            ts(6, 17, 2)
        )
        .is_err()
    );

    // 改期后旧提醒撤销，旧版本触发在旧时间也不能生效。
    let changed =
        reschedule_at(root, changed_id, "2042-03-06 18:00", "+08:00", ts(6, 17, 1)).unwrap();
    assert_eq!(changed.status, ReplyWaitStatus::Waiting);
    assert_eq!(changed.deadline_local, "2042-03-06 18:00");
    assert_eq!(changed.deadline_at, ts(6, 18, 0));
    assert!(changed.revision > old_change_rev);
    assert_eq!(changed.outcome, None);
    let reminder = changed.reminder.as_ref().unwrap();
    assert_eq!(reminder.status, ReplyNoticeStatus::Revoked);
    assert_eq!(reminder.reason.as_deref(), Some("已改期"));
    assert!(
        trigger_candidates(root, &owner, &[(changed_id, old_change_rev)], ts(6, 17, 30))
            .unwrap()
            .is_empty()
    );
    let saved = read_wait(root, changed_id);
    assert_eq!(saved.status, ReplyWaitStatus::Waiting);
    assert_eq!(saved.revision, changed.revision);
    assert_eq!(saved.deadline_at, ts(6, 18, 0));
    assert_eq!(saved.outcome, None);
    assert_eq!(saved.last_checked_at, None);
    assert!(poll(root, &owner, 6, 17, 30).is_empty());
    assert_eq!(read_wait(root, changed_id).last_checked_at, None);

    // 已取消的等待即使来源出现匹配回复也不会重开；改期后的等待到新时间才提醒一次。
    write_json(
        &source_cancel,
        &snapshot(
            "me@example.com",
            Some("T2"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![msg(
                "late-cancel",
                "alice@example.com",
                "T2",
                &iso(6, 17, 5),
                "回复",
                &["me@example.com"],
            )],
        ),
    );
    write_json(
        &source_change,
        &snapshot(
            "me@example.com",
            Some("T3"),
            Some(&iso(6, 18, 0)),
            true,
            None,
            Vec::new(),
        ),
    );
    let notices = poll(root, &owner, 6, 18, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, changed_id);
    assert_eq!(notices[0].kind, ReplyNoticeKind::NoReply);
    assert_eq!(
        read_wait(root, cancelled_id).status,
        ReplyWaitStatus::Cancelled
    );
    let saved = read_wait(root, changed_id);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::NoReply));
    assert_eq!(saved.reminder.as_ref().unwrap().revision, changed.revision);
    assert!(poll(root, &owner, 6, 18, 0).is_empty());
    let listed = list(root).unwrap();
    assert!(listed.contains("已取消"));
    assert!(listed.contains("旧提醒已撤销"));
    assert!(listed.contains("旧触发不会重新激活"));
    assert!(listed.contains("截止 2042-03-06 18:00（+08:00）"));
}

#[test]
fn pre_deadline_and_idle_checks_do_not_read_source_or_ask_model() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("missing.json");
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    assert!(poll(root, &owner, 6, 16, 59).is_empty());
    let saved = read_wait(root, 1);
    assert_eq!(saved.last_checked_at, None);
    assert_eq!(saved.next_check_at, None);
    assert_eq!(saved.outcome, None);
    let before = command_at(root, &["check", "1"], ts(6, 16, 59)).unwrap();
    assert!(before.contains("未到截止时间 2042-03-06 17:00（+08:00）"));
    assert!(before.contains("本次未读取来源，也不询问模型"));
    let saved = read_wait(root, 1);
    assert_eq!(saved.last_checked_at, None);
    assert_eq!(saved.outcome, None);

    // 到期时来源缺失：暂时无法确认，稍后复查，不读取不存在之外的任何数据。
    assert!(poll(root, &owner, 6, 17, 0).is_empty());
    let saved = read_wait(root, 1);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert_eq!(saved.last_checked_at, Some(ts(6, 17, 0)));
    assert_eq!(saved.next_check_at, Some(ts(6, 17, 5)));
    assert_eq!(
        saved.last_reason.as_deref(),
        Some("无法读取来源文件（不存在或不可读）")
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("暂时无法确认，最后成功检查于：尚无成功检查记录"));
    assert!(listed.contains("无法读取来源文件"));

    // 未到下次检查时间，即使来源已出现新回复也不读取。
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![msg(
                "late-reply",
                "alice@example.com",
                "T1",
                &iso(6, 16, 58),
                "已回复",
                &["me@example.com"],
            )],
        ),
    );
    assert!(poll(root, &owner, 6, 17, 1).is_empty());
    let saved = read_wait(root, 1);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert_eq!(saved.last_checked_at, Some(ts(6, 17, 0)));
    assert_eq!(saved.status, ReplyWaitStatus::Waiting);

    // 到 17:05 才重新读取来源并按来源时间结案。
    assert!(poll(root, &owner, 6, 17, 5).is_empty());
    let saved = read_wait(root, 1);
    assert_eq!(saved.status, ReplyWaitStatus::Answered);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::Answered));
    assert_eq!(saved.last_checked_at, Some(ts(6, 17, 5)));
    assert_eq!(saved.last_success_at, Some(ts(6, 17, 5)));
    assert_eq!(saved.evidence.as_ref().unwrap().message_id, "late-reply");
    assert!(!saved.evidence.as_ref().unwrap().late);
    assert_eq!(
        saved.correction.as_ref().unwrap().previous,
        ReplyWaitOutcome::Inconclusive
    );
    assert_eq!(
        saved.correction.as_ref().unwrap().current,
        ReplyWaitOutcome::Answered
    );
}

#[test]
fn source_failures_are_inconclusive_and_notify_preference_applies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let mut cases: Vec<(u32, String, String)> = Vec::new();
    let add_case = |thread: &str, source: &Path| -> u32 {
        add_wait(
            root,
            source,
            thread,
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id
    };
    let missing = root.join("missing.json");
    let id = add_case("T-missing", &missing);
    cases.push((
        id,
        "T-missing".into(),
        "无法读取来源文件（不存在或不可读）".into(),
    ));

    let dir = root.join("dir");
    fs::create_dir(&dir).unwrap();
    let id = add_case("T-dir", &dir);
    cases.push((id, "T-dir".into(), "来源不是普通文件".into()));

    let corrupt = root.join("corrupt.json");
    fs::write(&corrupt, b"{not json").unwrap();
    let id = add_case("T-corrupt", &corrupt);
    cases.push((id, "T-corrupt".into(), "来源格式无法识别".into()));

    let schema = root.join("schema.json");
    let mut bad_schema = snapshot(
        "me@example.com",
        Some("T-schema"),
        Some(&iso(6, 17, 0)),
        true,
        None,
        Vec::new(),
    );
    bad_schema["schema_version"] = json!(2);
    write_json(&schema, &bad_schema);
    let id = add_case("T-schema", &schema);
    cases.push((id, "T-schema".into(), "来源 schema_version 不支持".into()));

    let account = root.join("account.json");
    write_json(
        &account,
        &snapshot(
            "other@example.com",
            Some("T-account"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            Vec::new(),
        ),
    );
    let id = add_case("T-account", &account);
    cases.push((id, "T-account".into(), "来源账号与等待账号不一致".into()));

    let thread = root.join("thread.json");
    write_json(
        &thread,
        &snapshot(
            "me@example.com",
            Some("OTHER"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            Vec::new(),
        ),
    );
    let id = add_case("T-thread", &thread);
    cases.push((id, "T-thread".into(), "来源线程与等待线程不一致".into()));

    let incomplete = root.join("incomplete.json");
    write_json(
        &incomplete,
        &snapshot(
            "me@example.com",
            Some("T-incomplete"),
            Some(&iso(6, 17, 0)),
            false,
            None,
            Vec::new(),
        ),
    );
    let id = add_case("T-incomplete", &incomplete);
    cases.push((
        id,
        "T-incomplete".into(),
        "来源未完整同步，可能分页未读完".into(),
    ));

    for (thread, code, reason) in [
        ("T-auth", "auth_expired", "授权失效，无法确认"),
        ("T-offline", "offline", "网络不可用，无法确认"),
        ("T-pages", "pagination_incomplete", "分页未读完，无法确认"),
    ] {
        let path = root.join(format!("{thread}.json"));
        write_json(
            &path,
            &snapshot(
                "me@example.com",
                Some(thread),
                Some(&iso(6, 17, 0)),
                true,
                Some(code),
                Vec::new(),
            ),
        );
        let id = add_case(thread, &path);
        cases.push((id, thread.into(), reason.into()));
    }

    let old = root.join("old.json");
    write_json(
        &old,
        &snapshot(
            "me@example.com",
            Some("T-old"),
            Some(&iso(6, 16, 55)),
            true,
            None,
            Vec::new(),
        ),
    );
    let id = add_case("T-old", &old);
    cases.push((
        id,
        "T-old".into(),
        "来源只同步到 2042-03-06 16:55，未覆盖截止时间 2042-03-06 17:00".into(),
    ));

    let nosync = root.join("nosync.json");
    write_json(
        &nosync,
        &snapshot(
            "me@example.com",
            Some("T-nosync"),
            None,
            true,
            None,
            Vec::new(),
        ),
    );
    let id = add_case("T-nosync", &nosync);
    cases.push((id, "T-nosync".into(), "来源未提供同步截止时间".into()));

    let big = root.join("big.json");
    fs::write(&big, vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    let id = add_case("T-big", &big);
    cases.push((id, "T-big".into(), "来源文件超过 2 MiB 上限".into()));

    let utf8 = root.join("utf8.json");
    fs::write(&utf8, [0xff, 0xfe]).unwrap();
    let id = add_case("T-utf8", &utf8);
    cases.push((id, "T-utf8".into(), "来源不是有效的 UTF-8 文本".into()));

    let badmsg = root.join("badmsg.json");
    write_json(
        &badmsg,
        &snapshot(
            "me@example.com",
            Some("T-badmsg"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "bad",
                "not-an-address",
                "T-badmsg",
                &iso(6, 16, 50),
                "格式错误",
                &["me@example.com"],
            )],
        ),
    );
    let id = add_case("T-badmsg", &badmsg);
    cases.push((id, "T-badmsg".into(), "来源消息格式有误".into()));

    assert!(poll(root, &owner, 6, 17, 0).is_empty());
    for (id, thread, reason) in &cases {
        let saved = read_wait(root, *id);
        assert_eq!(saved.status, ReplyWaitStatus::Waiting, "{thread}");
        assert_eq!(
            saved.outcome,
            Some(ReplyWaitOutcome::Inconclusive),
            "{thread}"
        );
        assert_eq!(
            saved.last_reason.as_deref(),
            Some(reason.as_str()),
            "{thread}"
        );
        assert_eq!(saved.last_checked_at, Some(ts(6, 17, 0)), "{thread}");
        assert_eq!(saved.next_check_at, Some(ts(6, 17, 5)), "{thread}");
        assert!(saved.reminder.is_none(), "{thread}");
    }
    let old_id = cases
        .iter()
        .find(|(_, thread, _)| thread.as_str() == "T-old")
        .unwrap()
        .0;
    assert_eq!(
        read_wait(root, old_id).source_synced_until,
        Some(ts(6, 16, 55))
    );
    for (id, thread, _) in &cases {
        let id_text = id.to_string();
        let text = command_at(root, &["check", id_text.as_str()], ts(6, 17, 0)).unwrap();
        assert!(
            text.contains("暂时无法确认，最后成功检查于"),
            "{thread}: {text}"
        );
        assert!(!text.contains("确认无回复"), "{thread}: {text}");
    }

    // 立即通知偏好下每个等待只通知一次，之后复查不重复打扰。
    assert!(
        command_at(root, &["prefer", "notify"], ts(6, 17, 1))
            .unwrap()
            .contains("已设置为无法确认时立即通知")
    );
    let notices = poll(root, &owner, 6, 17, 5);
    assert_eq!(notices.len(), cases.len());
    for notice in &notices {
        assert_eq!(notice.kind, ReplyNoticeKind::Inconclusive);
        assert!(format_notice(notice).contains("暂时无法确认，最后成功检查于"));
    }
    let old_notice = notices.iter().find(|notice| notice.id == old_id).unwrap();
    assert_eq!(old_notice.last_verified_at, Some(ts(6, 16, 55)));
    assert!(poll(root, &owner, 6, 17, 6).is_empty());
    let first_id = cases[0].0;
    let repeat = check_at(root, first_id, ts(6, 17, 6)).unwrap();
    assert!(repeat.notice.is_none());
    let text = format_report(&repeat);
    assert!(text.contains("暂时无法确认，最后成功检查于"));
    assert!(text.contains("已保留此前的提醒，本次不重复打扰"));

    // 来源恢复完整覆盖后，从暂时无法确认更正为确认无回复，只提醒一次。
    let incomplete_id = cases
        .iter()
        .find(|(_, thread, _)| thread.as_str() == "T-incomplete")
        .unwrap()
        .0;
    write_json(
        &incomplete,
        &snapshot(
            "me@example.com",
            Some("T-incomplete"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            Vec::new(),
        ),
    );
    let notices = poll(root, &owner, 6, 17, 10);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, incomplete_id);
    assert_eq!(notices[0].kind, ReplyNoticeKind::NoReply);
    let saved = read_wait(root, incomplete_id);
    assert_eq!(saved.outcome, Some(ReplyWaitOutcome::NoReply));
    assert_eq!(
        saved.reminder.as_ref().unwrap().kind,
        ReplyNoticeKind::NoReply
    );
    assert_eq!(
        saved.reminder.as_ref().unwrap().status,
        ReplyNoticeStatus::Claimed
    );
    let correction = saved.correction.as_ref().unwrap();
    assert_eq!(correction.previous, ReplyWaitOutcome::Inconclusive);
    assert_eq!(correction.current, ReplyWaitOutcome::NoReply);
    assert_eq!(
        correction.note.as_deref(),
        Some("已从暂时无法确认更正为确认无回复，原提醒已更正")
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("更正：已从暂时无法确认更正为确认无回复，原提醒已更正"));
}

#[test]
fn jsonl_sources_use_last_sync_and_find_messages_after_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let j1 = root.join("j1.jsonl");
    write_lines(
        &j1,
        &[
            sync_line("me@example.com", "J1", Some(&iso(6, 17, 0)), true),
            msg_line(
                "m0",
                "me@example.com",
                "J1",
                &iso(6, 16, 50),
                "请回复",
                &["alice@example.com"],
            ),
        ],
    );
    let j2 = root.join("j2.jsonl");
    write_lines(
        &j2,
        &[sync_line(
            "me@example.com",
            "J2",
            Some(&iso(6, 17, 0)),
            false,
        )],
    );
    let j3 = root.join("j3.jsonl");
    write_lines(
        &j3,
        &[
            sync_line("me@example.com", "J3", Some(&iso(6, 16, 50)), false),
            sync_line("me@example.com", "J3", Some(&iso(6, 17, 0)), true),
        ],
    );
    let j4 = root.join("j4.jsonl");
    write_lines(
        &j4,
        &[
            sync_line("me@example.com", "J4", Some(&iso(6, 17, 0)), true),
            msg_line(
                "m4",
                "alice@example.com",
                "J4",
                &iso(6, 16, 58),
                "收到",
                &["me@example.com"],
            ),
        ],
    );
    let j5 = root.join("j5.jsonl");
    write_lines(
        &j5,
        &[msg_line(
            "m5",
            "me@example.com",
            "J5",
            &iso(6, 16, 50),
            "没有同步记录",
            &["alice@example.com"],
        )],
    );
    let ids = [
        add_wait(
            root,
            &j1,
            "J1",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id,
        add_wait(
            root,
            &j2,
            "J2",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id,
        add_wait(
            root,
            &j3,
            "J3",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id,
        add_wait(
            root,
            &j4,
            "J4",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id,
        add_wait(
            root,
            &j5,
            "J5",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        )
        .id,
    ];
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(
        notices.iter().map(|notice| notice.id).collect::<Vec<_>>(),
        vec![ids[0], ids[2]]
    );
    assert!(
        notices
            .iter()
            .all(|notice| notice.kind == ReplyNoticeKind::NoReply)
    );
    assert_eq!(notices[0].subject.as_deref(), Some("合同"));
    assert_eq!(
        notices[0].thread_last.as_deref(),
        Some("2042-03-06 16:50 me@example.com（m0）「请回复」")
    );
    let j2_wait = read_wait(root, ids[1]);
    assert_eq!(j2_wait.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert_eq!(
        j2_wait.last_reason.as_deref(),
        Some("来源未完整同步，可能分页未读完")
    );
    let j3_wait = read_wait(root, ids[2]);
    assert_eq!(j3_wait.outcome, Some(ReplyWaitOutcome::NoReply));
    assert_eq!(j3_wait.source_synced_until, Some(ts(6, 17, 0)));
    let j4_wait = read_wait(root, ids[3]);
    assert_eq!(j4_wait.status, ReplyWaitStatus::Answered);
    assert_eq!(j4_wait.evidence.as_ref().unwrap().message_id, "m4");
    assert_eq!(
        j4_wait.evidence.as_ref().unwrap().sent_at_unix,
        ts(6, 16, 58)
    );
    let j5_wait = read_wait(root, ids[4]);
    assert_eq!(j5_wait.outcome, Some(ReplyWaitOutcome::Inconclusive));
    assert_eq!(j5_wait.last_reason.as_deref(), Some("来源缺少同步记录"));

    let empty = parse_source_bytes(b"");
    assert!(!empty.parsed);
    assert_eq!(empty.reason.as_deref(), Some("来源格式无法识别"));
    let garbage = parse_source_bytes(b"not json");
    assert!(!garbage.parsed);
    assert_eq!(garbage.reason.as_deref(), Some("来源格式无法识别"));
    let unknown = parse_source_bytes(b"{\"kind\":\"weird\"}");
    assert!(!unknown.parsed);
    assert_eq!(unknown.reason.as_deref(), Some("来源格式无法识别"));
}

#[test]
fn commands_timezones_validation_and_persistence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("utc.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T-UTC"),
            Some("2042-03-06T09:00:00Z"),
            true,
            None,
            Vec::new(),
        ),
    );
    let source_path = path_str(&source);
    let help = command_at(root, &[], ts(6, 16, 0)).unwrap();
    assert!(help.contains("用法 :work agenda wait add"));
    assert!(help.contains("不接真实邮箱"));
    assert!(
        command_at(root, &["help"], ts(6, 16, 0))
            .unwrap()
            .contains("来源格式")
    );
    let bad = |args: &[&str]| command_at(root, args, ts(6, 16, 0)).unwrap_err();
    assert!(bad(&["bogus"]).contains("用法"));
    assert!(bad(&["add"]).contains("用法"));
    for timezone in ["Asia/Shanghai", "+25:00", "08:00", "+8:00", "+14:30"] {
        let err = bad(&[
            "add",
            "me@example.com",
            "T1",
            "alice@example.com",
            "2042-03-06",
            "17:00",
            timezone,
            source_path.as_str(),
        ]);
        assert!(err.contains("时区"), "{timezone}: {err}");
    }
    for (day, time, want) in [
        ("2042-03-06", "25:00", "截止时间"),
        ("2042-02-30", "17:00", "截止时间"),
        ("2042-03-06", "16:00", "之后的截止时间"),
    ] {
        let err = bad(&[
            "add",
            "me@example.com",
            "T1",
            "alice@example.com",
            day,
            time,
            "+08:00",
            source_path.as_str(),
        ]);
        assert!(err.contains(want), "{day} {time}: {err}");
    }
    let err = bad(&[
        "add",
        "me@example.com",
        "T1",
        "me@example.com",
        "2042-03-06",
        "17:00",
        "+08:00",
        source_path.as_str(),
    ]);
    assert!(err.contains("不同的账号和回复人地址"));
    let err = bad(&[
        "add",
        "me@example.com",
        "T1",
        "alice",
        "2042-03-06",
        "17:00",
        "+08:00",
        source_path.as_str(),
    ]);
    assert!(err.contains("不同的账号和回复人地址"));
    let err = bad(&[
        "add",
        "me@example.com",
        "",
        "alice@example.com",
        "2042-03-06",
        "17:00",
        "+08:00",
        source_path.as_str(),
    ]);
    assert!(err.contains("线程不能为空"));
    let err = bad(&[
        "add",
        "me@example.com",
        "T1",
        "alice@example.com",
        "2042-03-06",
        "17:00",
        "+08:00",
        source_path.as_str(),
        "",
    ]);
    assert!(err.contains("事项"));
    let err = bad(&[
        "add",
        "me@example.com",
        "T1",
        "alice@example.com",
        "2042-03-06",
        "17:00",
        "+08:00",
        "",
    ]);
    assert!(err.contains("来源路径不能为空"));
    assert!(bad(&["change", "99", "2042-03-06", "18:00", "+08:00"]).contains("未找到"));
    assert!(bad(&["cancel", "99"]).contains("未找到"));
    assert!(bad(&["check", "99"]).contains("未找到"));
    assert!(bad(&["check", "abc"]).contains("用法"));
    assert!(bad(&["prefer", "bogus"]).contains("用法"));

    let out = command_at(
        root,
        &[
            "add",
            "me@example.com",
            "T-UTC",
            "alice@example.com",
            "2042-03-06",
            "09:00",
            "UTC",
            source_path.as_str(),
        ],
        ts(6, 16, 0),
    )
    .unwrap();
    assert!(out.contains("已登记回信等待 #1"));
    assert!(out.contains("UTC"));
    assert!(out.contains("等 alice@example.com 的回复"));
    let utc_wait = read_wait(root, 1);
    assert_eq!(utc_wait.timezone, "UTC");
    assert_eq!(utc_wait.deadline_local, "2042-03-06 09:00");
    assert_eq!(utc_wait.deadline_at, ts(6, 17, 0));
    assert_eq!(utc_wait.since, ts(6, 16, 0));
    assert_eq!(utc_wait.text, "等 alice@example.com 的回复");

    let neg = root.join("neg.json");
    write_json(
        &neg,
        &snapshot(
            "me@example.com",
            Some("T-NEG"),
            Some("2042-03-06T18:00:00Z"),
            true,
            None,
            Vec::new(),
        ),
    );
    let neg_path = path_str(&neg);
    command_at(
        root,
        &[
            "add",
            "me@example.com",
            "T-NEG",
            "alice@example.com",
            "2042-03-06",
            "13:00",
            "-05:00",
            neg_path.as_str(),
        ],
        ts(6, 16, 0),
    )
    .unwrap();
    let neg_wait = read_wait(root, 2);
    assert_eq!(neg_wait.timezone, "-05:00");
    assert_eq!(neg_wait.deadline_local, "2042-03-06 13:00");
    assert_eq!(neg_wait.deadline_at, zone_ts(-5, 6, 13, 0));
    assert_eq!(neg_wait.deadline_at, ts(7, 2, 0));

    let agenda_text = super::super::command(root, &[]).unwrap();
    assert!(agenda_text.contains("回信等待 · 2 项"));
    assert!(agenda_text.contains("等 alice@example.com 的回复"));
    assert!(
        super::super::command(root, &["wait", "help"])
            .unwrap()
            .contains("用法 :work agenda wait add")
    );
    let listed = list(root).unwrap();
    assert!(listed.contains("#1  [等待中]"));
    assert!(listed.contains("截止 2042-03-06 09:00（UTC）"));
    assert!(listed.contains("截止 2042-03-06 13:00（-05:00）"));
    let before = command_at(root, &["check", "1"], ts(6, 16, 59)).unwrap();
    assert!(before.contains("未到截止时间 2042-03-06 09:00（UTC）"));
    assert!(before.contains("本次未读取来源"));
    assert_eq!(read_wait(root, 1).last_checked_at, None);
    assert!(poll(root, &owner, 6, 16, 59).is_empty());
    let notices = poll(root, &owner, 6, 17, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, 1);
    assert_eq!(notices[0].deadline_local, "2042-03-06 09:00");
    assert!(format_notice(&notices[0]).contains("截止 2042-03-06 09:00（UTC）"));

    let cancel_out = command_at(root, &["cancel", "1"], ts(6, 17, 1)).unwrap();
    assert!(cancel_out.contains("已取消回信等待 #1"));
    assert!(cancel_out.contains("旧提醒已撤销"));
    let cancelled = read_wait(root, 1);
    assert_eq!(cancelled.status, ReplyWaitStatus::Cancelled);
    assert_eq!(
        cancelled.reminder.as_ref().unwrap().status,
        ReplyNoticeStatus::Revoked
    );
    assert!(
        command_at(
            root,
            &["change", "1", "2042-03-06", "18:00", "UTC"],
            ts(6, 17, 2)
        )
        .unwrap_err()
        .contains("已结束")
    );
    let change_out = command_at(
        root,
        &["change", "2", "2042-03-06", "14:00", "-05:00"],
        ts(6, 17, 1),
    )
    .unwrap();
    assert!(change_out.contains("已将回信等待 #2 改期至 2042-03-06 14:00（-05:00）"));
    let changed = read_wait(root, 2);
    assert_eq!(changed.deadline_local, "2042-03-06 14:00");
    assert_eq!(changed.deadline_at, zone_ts(-5, 6, 14, 0));
    assert!(changed.revision > neg_wait.revision);

    assert!(
        command_at(root, &["prefer", "recheck"], ts(6, 17, 1))
            .unwrap()
            .contains("当前已经是无法确认时稍后复查，不立即打扰")
    );
    assert!(
        command_at(root, &["prefer", "notify"], ts(6, 17, 1))
            .unwrap()
            .contains("已设置为无法确认时立即通知")
    );
    assert!(
        command_at(root, &["prefer", "notify"], ts(6, 17, 1))
            .unwrap()
            .contains("当前已经是无法确认时立即通知")
    );
    assert!(!set_prefer_at(root, true).unwrap());

    let path = directory(root).join(FILE);
    let raw = fs::read(&path).unwrap();
    let value: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["profile"].as_str(), Some(owner.as_str()));
    assert_eq!(value["notify_inconclusive"].as_bool(), Some(true));
    assert_eq!(value["waits"].as_array().unwrap().len(), 2);
    assert!(value["version"].as_u64().unwrap() >= 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(poll_at(root, "stale-profile", || ts(6, 17, 0)).is_err());
    assert!(trigger_candidates(root, "stale-profile", &[], ts(6, 17, 0)).is_err());

    // 损坏的回信等待文件不会被覆盖。
    let other = tempfile::tempdir().unwrap();
    let root2 = other.path();
    let owner2 = prepare(root2).unwrap().profile_id;
    add_wait(
        root2,
        &root2.join("missing.json"),
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    let path2 = directory(root2).join(FILE);
    fs::write(&path2, b"{broken").unwrap();
    let before = fs::read(&path2).unwrap();
    assert_eq!(
        poll_at(root2, &owner2, || ts(6, 17, 0)).unwrap_err(),
        "回信等待文件损坏。"
    );
    let result = add_at(
        root2,
        NewWait {
            account: "me@example.com".into(),
            thread_id: "T2".into(),
            from: "alice@example.com".into(),
            deadline_local: "2042-03-06 17:00".into(),
            timezone: "+08:00".into(),
            source: path_str(&root2.join("x.json")),
            text: "等回复".into(),
        },
        ts(6, 16, 50),
    );
    assert_eq!(result.err().unwrap().as_str(), "回信等待文件损坏。");
    assert_eq!(fs::read(&path2).unwrap(), before);
}

#[test]
fn source_is_read_only_and_waits_do_not_leak_into_agenda_attachment() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("readonly.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 18, 0)),
            true,
            None,
            Vec::new(),
        ),
    );
    let before = fs::read(&source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o400)).unwrap();
    }
    add_at(
        root,
        NewWait {
            account: "me@example.com".into(),
            thread_id: "T1".into(),
            from: "alice@example.com".into(),
            deadline_local: "2042-03-06 18:00".into(),
            timezone: "+08:00".into(),
            source: path_str(&source),
            text: "秘密等待事项".into(),
        },
        ts(6, 17, 30),
    )
    .unwrap();
    let notices = poll(root, &owner, 6, 18, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, ReplyNoticeKind::NoReply);
    assert_eq!(fs::read(&source).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&source).unwrap().permissions().mode() & 0o777,
            0o400
        );
    }
    let attachment_text = attachment(root, "我的安排");
    assert!(!attachment_text.contains("秘密等待事项"));
    assert!(!attachment_text.contains("me@example.com"));
    assert!(!attachment_text.contains("alice@example.com"));
    assert!(!attachment_text.contains("T1"));
    assert!(list(root).unwrap().contains("秘密等待事项"));
    assert!(
        super::super::command(root, &[])
            .unwrap()
            .contains("秘密等待事项")
    );
}

#[test]
fn answered_wait_rechecks_late_arriving_earlier_reply() {
    for complete in [false, true] {
        for initial in 0..4 {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let owner = prepare(root).unwrap().profile_id;
            let source = root.join("thread.json");
            let a = msg(
                "A",
                "alice@example.com",
                "T1",
                &iso(6, 16, 55),
                "",
                &["me@example.com"],
            );
            let b = msg(
                "B",
                "alice@example.com",
                "T1",
                &iso(6, 17, 5),
                "",
                &["me@example.com"],
            );
            write_json(
                &source,
                &snapshot(
                    "me@example.com",
                    Some("T1"),
                    Some(&iso(6, 17, 0)),
                    complete,
                    None,
                    vec![],
                ),
            );
            add_wait(
                root,
                &source,
                "T1",
                "alice@example.com",
                "2042-03-06 17:00",
                ts(6, 16, 40),
            );
            poll(root, &owner, 6, 17, 0);
            let messages = match initial {
                0 => vec![b.clone()],
                1 => vec![a.clone()],
                2 => vec![a.clone(), b.clone()],
                _ => vec![b.clone(), a.clone()],
            };
            write_json(
                &source,
                &snapshot(
                    "me@example.com",
                    Some("T1"),
                    Some(&iso(6, 17, 5)),
                    complete,
                    None,
                    messages,
                ),
            );
            poll(root, &owner, 6, 17, 5);
            let before = read_wait(root, 1);
            assert_eq!(before.status, ReplyWaitStatus::Answered);
            if !complete && initial == 0 {
                assert!(list(root).unwrap().contains("待核"));
            }
            write_json(
                &source,
                &snapshot(
                    "me@example.com",
                    Some("T1"),
                    Some(&iso(6, 17, 10)),
                    true,
                    None,
                    vec![b, a],
                ),
            );
            let text = command_at(root, &["check", "1"], ts(6, 17, 10)).unwrap();
            assert!(text.contains("消息 A"));
            let after = read_wait(root, 1);
            assert_eq!(after.evidence.as_ref().unwrap().message_id, "A");
            assert!(!after.evidence.as_ref().unwrap().late);
            if initial == 0 {
                assert_eq!(after.prior_evidence.len(), 1);
                assert_eq!(after.prior_evidence[0].message_id, "B");
                assert!(text.contains("更正"));
            }
            assert!(poll(root, &owner, 6, 17, 15).is_empty());
            command_at(root, &["check", "1"], ts(6, 17, 16)).unwrap();
            assert_eq!(
                read_wait(root, 1).prior_evidence.len(),
                usize::from(initial == 0)
            );
        }
    }
}

#[test]
fn answered_recheck_preserves_evidence_when_source_breaks_and_cancelled_stays_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    let b = msg(
        "B",
        "alice@example.com",
        "T1",
        &iso(6, 17, 5),
        "",
        &["me@example.com"],
    );
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![b],
        ),
    );
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    poll(root, &owner, 6, 17, 5);
    fs::write(&source, "invalid").unwrap();
    let output = command_at(root, &["check", "1"], ts(6, 17, 10)).unwrap();
    assert!(output.contains("待核"));
    assert!(!output.contains("晚于截止时间"));
    assert_eq!(read_wait(root, 1).evidence.unwrap().message_id, "B");
    assert!(
        directory(root)
            .join("personal-reply-waits.v1.backup.json")
            .is_file()
    );
    let other = add_wait(
        root,
        &source,
        "T2",
        "alice@example.com",
        "2042-03-06 18:00",
        ts(6, 16, 40),
    );
    cancel_at(root, other.id).unwrap();
    let report = check_at(root, other.id, ts(6, 18, 5)).unwrap();
    assert!(!report.checked);
    assert_eq!(report.wait.status, ReplyWaitStatus::Cancelled);
}

#[test]
fn fractional_source_times_choose_earliest_and_compare_deadline_precisely() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    let earlier = msg(
        "earlier",
        "alice@example.com",
        "T1",
        "2042-03-06T17:00:00.100+08:00",
        "",
        &["me@example.com"],
    );
    let later = msg(
        "later",
        "alice@example.com",
        "T1",
        "2042-03-06T17:00:00.900+08:00",
        "",
        &["me@example.com"],
    );
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![later, earlier],
        ),
    );
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    poll(root, &owner, 6, 17, 5);
    let evidence = read_wait(root, 1).evidence.unwrap();
    assert_eq!(evidence.message_id, "earlier");
    assert!(evidence.late);
}

#[test]
fn migration_preserves_exact_v1_bytes_and_refuses_different_existing_backup() {
    for conflict in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let owner = prepare(root).unwrap().profile_id;
        let source = root.join("thread.json");
        let b = msg(
            "B",
            "alice@example.com",
            "T1",
            &iso(6, 17, 5),
            "",
            &["me@example.com"],
        );
        write_json(
            &source,
            &snapshot(
                "me@example.com",
                Some("T1"),
                Some(&iso(6, 17, 5)),
                true,
                None,
                vec![b],
            ),
        );
        add_wait(
            root,
            &source,
            "T1",
            "alice@example.com",
            "2042-03-06 17:00",
            ts(6, 16, 40),
        );
        poll(root, &owner, 6, 17, 5);
        let path = directory(root).join(FILE);
        let original = fs::read(&path).unwrap();
        let backup = directory(root).join("personal-reply-waits.v1.backup.json");
        if conflict {
            write_atomic(&backup, b"existing backup", AtomicWriteMode::Private).unwrap();
        }
        fs::write(&source, "invalid").unwrap();
        let result = check_at(root, 1, ts(6, 17, 10));
        if conflict {
            assert!(matches!(result, Err(ref error) if error.contains("内容不同")));
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read(&backup).unwrap(), b"existing backup");
        } else {
            assert!(result.is_ok());
            assert_eq!(fs::read(&backup).unwrap(), original);
            assert_eq!(Waits::read(root).unwrap().schema_version, 2);
        }
    }
}

#[test]
fn legacy_fractional_deadline_classification_is_migrated() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let source = root.join("thread.json");
    let b = msg(
        "B",
        "alice@example.com",
        "T1",
        &iso(6, 17, 0),
        "",
        &["me@example.com"],
    );
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T1"),
            Some(&iso(6, 17, 5)),
            true,
            None,
            vec![b],
        ),
    );
    add_wait(
        root,
        &source,
        "T1",
        "alice@example.com",
        "2042-03-06 17:00",
        ts(6, 16, 40),
    );
    poll(root, &owner, 6, 17, 5);
    let path = directory(root).join(FILE);
    let mut legacy: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    legacy["waits"][0]["evidence"]["sent_at"] = json!("2042-03-06T17:00:00.100+08:00");
    legacy["waits"][0]["evidence"]["late"] = json!(false);
    write_json(&path, &legacy);
    let original = fs::read(&path).unwrap();
    let migrated = Waits::read(root).unwrap();
    assert_eq!(migrated.schema_version, 2);
    assert!(migrated.waits[0].evidence.as_ref().unwrap().late);
    fs::write(&source, "invalid").unwrap();
    check_at(root, 1, ts(6, 17, 10)).unwrap();
    assert_eq!(
        fs::read(directory(root).join("personal-reply-waits.v1.backup.json")).unwrap(),
        original
    );
    assert_eq!(Waits::read(root).unwrap().schema_version, 2);
    assert!(read_wait(root, 1).evidence.unwrap().late);
}

mod archive_tests;

mod human_tests;

mod goals_tests;

mod version_tests;
