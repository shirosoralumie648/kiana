use super::*;

fn add(due: &str, text: &str) -> AgendaEdit {
    AgendaEdit::Add {
        due: Some(due.into()),
        text: text.into(),
    }
}

#[test]
fn explicit_calendar_dates_and_prefixes_only() {
    let day = NaiveDate::from_ymd_opt(2028, 2, 28).unwrap();
    for (raw, want) in [
        ("今天", "2028-02-28"),
        ("明天", "2028-02-29"),
        ("2028-03-02", "2028-03-02"),
    ] {
        assert_eq!(date(Some(raw.into()), day).unwrap().as_deref(), Some(want));
    }
    for bad in [
        "0000-12-31",
        "2027-02-29",
        "2028-2-8",
        "昨天",
        "2-3",
        "2026-12-16 10:00",
    ] {
        assert!(date(Some(bad.into()), day).is_err());
    }
    for query in [
        "我的安排",
        "我的待办 明天",
        "请看看我的安排，今天",
        "My Agenda: today",
    ] {
        assert!(requested(query));
    }
    for query in [
        "讨论我的安排",
        "我的安排表项目",
        "派给 studio/album 我的待办",
        "my agendas",
    ] {
        assert!(!requested(query));
    }
}

#[test]
fn calendar_is_versioned_private_and_explicitly_reversible() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    assert_eq!(editor(root, &owner).unwrap()["version"], 0);
    assert!(!directory(root).join(FILE).exists());
    let id = edit(root, add("今天", "证件续期"), Some((&owner, 0))).unwrap();
    assert_eq!(id, 1);
    assert!(edit(root, add("今天", "证件续期"), None).is_err());
    assert!(edit(root, AgendaEdit::Remove { id }, Some((&owner, 0))).is_err());
    assert!(edit(root, AgendaEdit::Remove { id }, Some(("other", 1))).is_err());
    assert!(edit(root, add("今天", "bad\nline"), None).is_err());
    assert!(edit(root, add("明天", &"∞".repeat(172)), None).is_err());
    assert_eq!(editor(root, &owner).unwrap()["version"], 1);
    command(root, &["done", "1"]).unwrap();
    assert!(!attachment(root, "我的安排").contains("证件"));
    command(root, &["reopen", "1"]).unwrap();
    command(root, &["change", "1", "明天", "推迟续期"]).unwrap();
    assert!(!attachment(root, "我的安排 今天").contains("续期"));
    assert!(attachment(root, "我的安排 明天").contains("推迟续期"));
    assert!(!attachment(root, "我的安排 2026-02-31").contains("续期"));
    assert!(!command(root, &[]).unwrap().contains("证件"));
    command(root, &["remove", "1"]).unwrap();
    assert!(edit(root, AgendaEdit::Reopen { id }, None).is_err());
    assert!(
        !fs::read_to_string(directory(root).join(FILE))
            .unwrap()
            .contains("续期")
    );
    assert!(edit(root, add("-", "保管票据"), None).unwrap() > id);
    assert!(editor(root, "other").is_err());
    let other = tempfile::tempdir().unwrap();
    prepare(other.path()).unwrap();
    assert!(!command(other.path(), &[]).unwrap().contains("票据"));
    let path = directory(root).join(FILE);
    fs::write(&path, b"broken").unwrap();
    assert!(edit(root, add("today", "bad"), None).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"broken");
}

#[test]
fn pending_view_limits_escape_and_filter_before_truncating() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    edit(root, add("-", "no-date"), None).unwrap();
    for d in (1..=10).rev() {
        edit(
            root,
            add(&format!("2027-03-{d:02}"), &format!("item-{d:02} <tool>")),
            None,
        )
        .unwrap();
    }
    let general = attachment(root, "我的安排");
    assert!(general.contains("item-01 &lt;tool&gt;"));
    assert!(
        !general.contains("<tool>") && !general.contains("item-09") && !general.contains("no-date")
    );
    assert!(general.contains("\"omitted\":3"));
    let day = attachment(root, "我的安排 2027-03-10");
    assert!(day.contains("item-10") && !day.contains("item-01"));
}

#[test]
fn concurrent_editors_cannot_both_apply_version_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    std::thread::scope(|scope| {
        let handles = ["one", "two"].map(|text| {
            let owner = &owner;
            scope.spawn(move || edit(root, add("-", text), Some((owner, 0))))
        });
        let saved = handles
            .into_iter()
            .map(|j| j.join().unwrap())
            .filter(Result::is_ok)
            .count();
        assert_eq!(saved, 1);
    });
    assert_eq!(
        editor(root, &owner).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

fn clock(day: u32, hour: u32, minute: u32) -> DateTime<chrono::FixedOffset> {
    chrono::FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2042, 3, day, hour, minute, 0)
        .single()
        .unwrap()
}

fn edit_reminder(root: &Path, owner: &str, id: u32, local_time: &str) -> Result<u32, String> {
    let version = editor(root, owner)?["version"].as_u64().unwrap() as u32;
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id,
            local_time: local_time.into(),
        },
        Some((owner, version)),
        || clock(6, 22, 0),
    )
}

fn poll(root: &Path, owner: &str, day: u32, hour: u32, minute: u32) -> Vec<AgendaReminderNotice> {
    reminders::poll_at(root, owner, || clock(day, hour, minute).timestamp()).unwrap()
}

#[test]
fn explicit_reminders_migrate_legacy_data_and_reschedule_across_midnight() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let id = edit(root, add("2042-03-06", "取票"), None).unwrap();
    let quiet = edit(root, add("2042-03-07", "无需提醒"), None).unwrap();
    let path = directory(root).join(FILE);
    let legacy: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(legacy["schema_version"], 1);
    assert!(legacy["items"][0].get("reminder").is_none());
    assert!(poll(root, &owner, 6, 22, 0).is_empty());
    for invalid in [
        "2042-3-06 23:59",
        "2042-03-06 22:00",
        "2042-03-07 24:00",
        "2042-03-07T00:01",
    ] {
        assert!(
            edit_reminder(root, &owner, id, invalid).is_err(),
            "{invalid}"
        );
    }
    assert_eq!(
        legacy,
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()
    );
    edit_reminder(root, &owner, id, "2042-03-06 23:59").unwrap();
    let old = editor(root, &owner).unwrap()["items"][0]["reminder"]["revision"]
        .as_u64()
        .unwrap();
    edit_reminder(root, &owner, id, "2042-03-07 00:01").unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["schema_version"],
        2
    );
    edit(root, AgendaEdit::Done { id: quiet }, None).unwrap();
    assert!(poll(root, &owner, 6, 23, 59).is_empty());
    assert!(poll(root, &owner, 7, 0, 0).is_empty());
    assert!(reminders::poll_at(root, "stale-profile", || clock(7, 0, 1).timestamp()).is_err());
    let notice = poll(root, &owner, 7, 0, 1);
    assert_eq!(notice.len(), 1);
    assert_eq!(notice[0].id, id);
    assert!(u64::from(notice[0].revision) > old);
    assert_eq!(notice[0].local_time, "2042-03-07 00:01");
    assert_eq!(notice[0].status, AgendaReminderStatus::Claimed);
    assert!(poll(root, &owner, 7, 0, 1).is_empty());
    assert!(poll(root, &owner, 7, 0, 2).is_empty());
    assert!(!attachment(root, "我的安排").contains("reminder"));
    assert!(command(root, &[]).unwrap().contains("已认领提醒"));
}

#[test]
fn completed_rescheduled_removed_and_disabled_items_are_quiet() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let ids = ["completed", "rescheduled", "removed", "disabled", "other"]
        .map(|text| edit(root, add("2042-03-07", text), None).unwrap());
    for id in ids {
        edit_reminder(root, &owner, id, "2042-03-07 08:00").unwrap();
    }
    edit(root, AgendaEdit::Done { id: ids[0] }, None).unwrap();
    assert!(edit_reminder(root, &owner, ids[0], "2042-03-07 08:00").is_err());
    edit(root, AgendaEdit::Reopen { id: ids[0] }, None).unwrap();
    command(
        root,
        &["change", &ids[1].to_string(), "2042-03-08", "rescheduled"],
    )
    .unwrap();
    command(root, &["remove", &ids[2].to_string()]).unwrap();
    command(root, &["remind", &ids[3].to_string(), "off"]).unwrap();
    // Changing title only still displays the current text.
    command(
        root,
        &["change", &ids[4].to_string(), "2042-03-07", "edited"],
    )
    .unwrap();
    let notices = poll(root, &owner, 7, 8, 0);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, ids[4]);
    assert_eq!(notices[0].text, "edited");
    assert_eq!(notices[0].status, AgendaReminderStatus::Claimed);
    assert!(poll(root, &owner, 8, 8, 0).is_empty());
}

#[test]
fn changing_title_after_claim_keeps_the_claim_without_a_second_poll() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let id = edit(root, add("2042-03-07", "到北门取票"), None).unwrap();
    edit_reminder(root, &owner, id, "2042-03-07 08:00").unwrap();
    let claimed = poll(root, &owner, 7, 8, 0);
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].text, "到北门取票");
    assert_eq!(claimed[0].status, AgendaReminderStatus::Claimed);

    command(
        root,
        &["change", &id.to_string(), "2042-03-07", "到东门取票"],
    )
    .unwrap();
    assert!(poll(root, &owner, 7, 8, 1).is_empty());
    let view = editor(root, &owner).unwrap();
    assert_eq!(view["items"][0]["text"], "到东门取票");
    assert_eq!(view["items"][0]["reminder"]["status"], "claimed");
}

#[test]
fn restarts_persist_once_only_claims_and_missed_status() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let timely = edit(root, add("-", "within grace"), None).unwrap();
    let missed = edit(root, add("-", "past grace"), None).unwrap();
    edit_reminder(root, &owner, timely, "2042-03-07 08:01").unwrap();
    edit_reminder(root, &owner, missed, "2042-03-07 08:00").unwrap();
    let observed = std::thread::scope(|scope| {
        let concurrent = [0, 1].map(|_| scope.spawn(|| poll(root, &owner, 7, 8, 6)));
        concurrent
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        observed
            .iter()
            .map(|r| (r.id, r.status))
            .collect::<Vec<_>>(),
        [
            (missed, AgendaReminderStatus::Missed),
            (timely, AgendaReminderStatus::Claimed),
        ]
    );
    assert!(poll(root, &owner, 7, 8, 6).is_empty());
    assert!(poll(root, &owner, 7, 7, 59).is_empty()); // Clock rollback cannot reactivate a claim.
    assert!(
        command(root, &[])
            .unwrap()
            .contains("已错过 2042-03-07 08:00")
    );
}

#[test]
fn chinese_single_day_queries_filter_before_limit_and_exclude_done() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    for n in 0..8 {
        edit(root, add("2026-12-31", &format!("today-{n}")), None).unwrap();
    }
    let tomorrow_id = edit(root, add("2027-01-01", "带回执"), None).unwrap();
    for query in [
        "我的安排，明天要办什么",
        "我的安排，明天 要办什么",
        "我的安排，明天，要办什么",
    ] {
        let text = attachment_at(root, query, today);
        assert!(text.contains("\"date\":\"2027-01-01\""), "{text}");
        assert!(
            text.contains(&format!("\"id\":{tomorrow_id}")) && text.contains("带回执"),
            "{text}"
        );
        assert!(
            text.contains("\"omitted\":0") && !text.contains("today-"),
            "{text}"
        );
    }
    let yesterday = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
    let empty_today = attachment_at(root, "我的待办 今天有什么事", yesterday);
    assert!(empty_today.contains("\"pending\":[]") && empty_today.contains("\"omitted\":0"));
    edit(root, AgendaEdit::Done { id: tomorrow_id }, None).unwrap();
    let empty = attachment_at(root, "我的待办 明天要办什么", today);
    assert!(empty.contains("\"pending\":[]") && empty.contains("\"omitted\":0"));
    for n in 0..10 {
        edit(root, add("2027-01-01", &format!("next-{n}")), None).unwrap();
    }
    let text = attachment_at(root, "我的待办 明天要办什么", today);
    assert!(
        text.contains("\"omitted\":2") && !text.contains("带回执"),
        "{text}"
    );
}

#[test]
fn relative_day_parsing_respects_ambiguity_and_calendar_boundaries() {
    let year_end = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let leap_end = NaiveDate::from_ymd_opt(2028, 2, 29).unwrap();
    assert_eq!(
        query_date("我的安排 明天要办什么", year_end)
            .unwrap()
            .0
            .as_deref(),
        Some("2027-01-01")
    );
    assert_eq!(
        query_date("我的安排 明天要办什么", leap_end)
            .unwrap()
            .0
            .as_deref(),
        Some("2028-03-01")
    );
    for query in [
        "我的安排 明天以后",
        "我的安排 明天 之前",
        "我的安排 明天集团",
        "我的安排 明天，后天有什么事",
        "我的安排 今天 到明天",
        "我的安排 明天 和今天",
        "my agenda tomorrow and today",
        "my agenda 2027-01-01 through 2027-01-03",
    ] {
        assert_eq!(query_date(query, year_end), Ok((None, true)), "{query}");
    }
    assert_eq!(query_date("我的安排", year_end), Ok((None, false)));
}
