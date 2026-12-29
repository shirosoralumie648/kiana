use super::*;

fn timestamp(day: u32) -> i64 {
    chrono::FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2026, 4, day, 12, 0, 0)
        .single()
        .unwrap()
        .timestamp()
}
fn setup(rule: &str) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let owner = prepare(tmp.path()).unwrap().profile_id;
    super::super::command(tmp.path(), &["add", "2026-04-06", "核账"]).unwrap();
    command_at(tmp.path(), &["start", "1", rule, "+08:00"], timestamp(6)).unwrap();
    (tmp, owner)
}
fn run(root: &Path, args: &[&str], day: u32) -> Result<String, String> {
    command_at(root, args, timestamp(day))
}
fn current(root: &Path) -> Agenda {
    Agenda::read(root).unwrap()
}

#[test]
fn completion_uses_rule_and_rejects_the_same_occurrence_twice() {
    for (rule, expected) in [("fixed", "2026-04-13"), ("after7", "2026-04-15")] {
        let (tmp, _) = setup(rule);
        let root = tmp.path();
        assert_eq!(current(root).schema_version, 4);
        assert!(run(root, &["done", "1", "2"], 8).is_ok());
        let data = current(root);
        assert_eq!(data.items[0].due.as_deref(), Some(expected));
        assert_eq!(data.series[0].history.len(), 1);
        assert!(run(root, &["done", "1", "2"], 8).is_err());
        assert_eq!(current(root).series[0].history.len(), 1);
        assert!(edit(root, AgendaEdit::Done { id: 1 }, None).is_err());
    }
}

#[test]
fn move_previews_the_crossed_occurrence_and_keeps_the_original_weekday() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    let text = run(root, &["preview-move", "1", "2026-04-20", "once"], 8).unwrap();
    assert!(text.contains("2026-04-13") && text.contains("后继仍保留"));
    assert_eq!(current(root).items[0].due.as_deref(), Some("2026-04-06"));
    run(root, &["confirm", "1", "3"], 8).unwrap();
    assert!(run(root, &["confirm", "1", "3"], 8).is_err());
    run(root, &["done", "1", "4"], 20).unwrap();
    assert_eq!(current(root).items[0].due.as_deref(), Some("2026-04-13"));
}

#[test]
fn undo_requires_preview_and_rejects_changed_successor() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    let text = run(root, &["preview-undo", "1", "3"], 9).unwrap();
    assert!(
        text.contains("2026-04-06") && text.contains("2026-04-13") && text.contains("不恢复旧提醒")
    );
    run(root, &["confirm", "1", "4"], 9).unwrap();
    let data = current(root);
    assert_eq!(data.items[0].due.as_deref(), Some("2026-04-06"));
    assert!(data.items[0].reminder.is_none() && data.series[0].history[0].undone);
    assert!(run(root, &["confirm", "1", "4"], 9).is_err());
    let (other, _) = setup("fixed");
    let root = other.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    run(root, &["preview-move", "1", "2026-04-14", "once"], 9).unwrap();
    run(root, &["confirm", "1", "4"], 9).unwrap();
    assert!(run(root, &["preview-undo", "1", "3"], 9).is_err());
    assert_eq!(current(root).items[0].due.as_deref(), Some("2026-04-14"));
}

#[test]
fn after_completion_skip_requires_an_explicit_future_date() {
    let (tmp, _) = setup("after7");
    let root = tmp.path();
    assert!(run(root, &["preview-skip", "1"], 8).is_err());
    assert!(run(root, &["preview-skip", "1", "2026-04-08"], 8).is_err());
    run(root, &["preview-skip", "1", "2026-04-16"], 8).unwrap();
    run(root, &["confirm", "1", "3"], 8).unwrap();
    let data = current(root);
    assert_eq!(data.items[0].due.as_deref(), Some("2026-04-16"));
    assert_eq!(data.series[0].history[0].kind, "skipped");
    assert!(data.series[0].history[0].completed.is_none());
    assert!(run(root, &["preview-undo", "1", "4"], 8).is_err());
}

#[test]
fn editor_completion_and_undo_do_not_restore_old_reminders() {
    let (tmp, owner) = setup("fixed");
    let root = tmp.path();
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone.with_ymd_and_hms(2026, 4, 1, 9, 0, 0).single().unwrap();
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 1,
            local_time: "2026-04-06 09:00".into(),
        },
        Some((&owner, 2)),
        || now,
    )
    .unwrap();
    let done_at = zone
        .with_ymd_and_hms(2026, 4, 8, 12, 0, 0)
        .single()
        .unwrap();
    edit_at(root, AgendaEdit::Done { id: 1 }, Some((&owner, 3)), || {
        done_at
    })
    .unwrap();
    assert!(edit_at(root, AgendaEdit::Done { id: 1 }, None, || done_at).is_err());
    assert!(current(root).items[0].reminder.is_none());
    run(root, &["preview-undo", "1", "4"], 9).unwrap();
    run(root, &["confirm", "1", "5"], 9).unwrap();
    assert!(current(root).items[0].reminder.is_none());
    assert_eq!(current(root).items[0].due.as_deref(), Some("2026-04-06"));
}

#[test]
fn changing_successor_reminder_blocks_undo_without_erasing_it() {
    let (tmp, owner) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone.with_ymd_and_hms(2026, 4, 9, 9, 0, 0).single().unwrap();
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 1,
            local_time: "2026-04-13 09:00".into(),
        },
        Some((&owner, 3)),
        || now,
    )
    .unwrap();
    assert!(run(root, &["preview-undo", "1", "3"], 9).is_err());
    assert!(current(root).items[0].reminder.is_some());
}

#[test]
fn future_move_changes_weekday_and_end_prevents_old_completion() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    let preview = run(root, &["preview-move", "1", "2026-04-08", "future"], 6).unwrap();
    assert!(preview.contains("2026-04-15") && preview.contains("本次及以后"));
    run(root, &["confirm", "1", "3"], 6).unwrap();
    run(root, &["done", "1", "4"], 8).unwrap();
    assert_eq!(current(root).items[0].due.as_deref(), Some("2026-04-15"));
    run(root, &["end", "1", "5"], 9).unwrap();
    assert!(current(root).items[0].done);
    assert!(run(root, &["done", "1", "5"], 9).is_err());
    assert!(run(root, &["show", "1"], 9).unwrap().contains("已结束"));
}

#[test]
fn explicit_offsets_choose_the_completion_calendar_day() {
    let utc = DateTime::parse_from_rfc3339("2026-04-07T16:30:00Z")
        .unwrap()
        .timestamp();
    assert_eq!(
        local_day(utc, offset("+08:00").unwrap()).as_deref(),
        Some("2026-04-08")
    );
    assert_eq!(
        local_day(utc, offset("-05:00").unwrap()).as_deref(),
        Some("2026-04-07")
    );
    assert!(offset("Europe/Paris").is_none());
    assert!(offset("+24:00").is_none());
}

#[test]
fn v3_person_and_reminder_survive_v4_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::command(root, &["person", "add", "小林", "甲组"]).unwrap();
    super::super::command(root, &["person", "add-item", "1", "2026-04-06", "核账"]).unwrap();
    assert_eq!(current(root).schema_version, 3);
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone.with_ymd_and_hms(2026, 4, 1, 9, 0, 0).single().unwrap();
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 2,
            local_time: "2026-04-06 09:00".into(),
        },
        None,
        || now,
    )
    .unwrap();
    command_at(root, &["start", "2", "fixed", "+08:00"], timestamp(6)).unwrap();
    let data = current(root);
    assert_eq!(data.schema_version, 4);
    assert_eq!(data.items[0].person, Some(1));
    assert_eq!(data.people.len(), 1);
    assert!(data.items[0].reminder.is_some());
    assert_eq!(data.series.len(), 1);
}

#[test]
fn undo_preserves_a_skipped_or_completed_successor() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    run(root, &["preview-skip", "1"], 9).unwrap();
    run(root, &["confirm", "1", "4"], 9).unwrap();
    assert!(run(root, &["preview-undo", "1", "3"], 9).is_err());
    let data = current(root);
    assert_eq!(data.items[0].due.as_deref(), Some("2026-04-20"));
    assert_eq!(data.series[0].history[1].kind, "skipped");
    let (other, _) = setup("fixed");
    let root = other.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    run(root, &["done", "1", "3"], 9).unwrap();
    assert!(run(root, &["preview-undo", "1", "3"], 9).is_err());
    assert_eq!(current(root).series[0].history.len(), 2);
}

#[test]
fn changes_after_undo_preview_invalidate_confirmation() {
    let (tmp, owner) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    run(root, &["preview-undo", "1", "3"], 9).unwrap();
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone.with_ymd_and_hms(2026, 4, 9, 9, 0, 0).single().unwrap();
    edit_at(
        root,
        AgendaEdit::Change {
            id: 1,
            due: Some("2026-04-13".into()),
            text: "更新说明".into(),
        },
        Some((&owner, 4)),
        || now,
    )
    .unwrap();
    assert!(run(root, &["confirm", "1", "4"], 9).is_err());
    let data = current(root);
    assert_eq!(data.items[0].due.as_deref(), Some("2026-04-13"));
    assert_eq!(data.items[0].text, "更新说明");
}

#[test]
fn person_edits_after_series_creation_preserve_v4_and_series() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    super::super::command(root, &["person", "add", "小林", "甲组"]).unwrap();
    super::super::command(root, &["person", "alias", "3", "岚姐"]).unwrap();
    super::super::command(root, &["person", "tag", "1", "3"]).unwrap();
    let data = current(root);
    assert_eq!(data.schema_version, 4);
    assert_eq!(data.items[0].person, Some(3));
    assert_eq!(data.series.len(), 1);
    assert!(
        super::super::command(root, &["person", "find", "岚姐"])
            .unwrap()
            .contains("事项 #1")
    );
}

#[test]
fn stale_end_keeps_new_occurrence_and_its_reminder() {
    let (tmp, owner) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone.with_ymd_and_hms(2026, 4, 9, 9, 0, 0).single().unwrap();
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 1,
            local_time: "2026-04-13 09:00".into(),
        },
        Some((&owner, 3)),
        || now,
    )
    .unwrap();
    assert!(run(root, &["end", "1", "2"], 9).is_err());
    let data = current(root);
    assert!(data.series[0].active && !data.items[0].done && data.items[0].reminder.is_some());
    assert_eq!(data.items[0].due.as_deref(), Some("2026-04-13"));
    run(root, &["end", "1", "4"], 9).unwrap();
}

#[test]
fn ended_series_can_restart_with_history_then_be_deleted() {
    let (tmp, _) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    let ended = run(root, &["end", "1", "3"], 9).unwrap();
    assert!(ended.contains(":work agenda repeat show 1") && ended.contains("删除系列历史"));
    super::super::command(root, &["reopen", "1"]).unwrap();
    run(root, &["start", "1", "after7", "UTC"], 9).unwrap();
    let data = current(root);
    assert!(data.series[0].active);
    assert_eq!(data.series[0].history.len(), 1);
    assert!(run(root, &["show", "1"], 9).unwrap().contains("记录 #3"));
    assert!(
        run(root, &["start", "1", "fixed", "UTC"], 9)
            .unwrap_err()
            .contains("已经是重复事项")
    );
    run(root, &["end", "1", "6"], 9).unwrap();
    super::super::command(root, &["remove", "1"]).unwrap();
    let data = current(root);
    assert!(data.items.is_empty() && data.series.is_empty());
}

#[test]
fn active_removal_reports_current_revision_and_editor_preserves_state() {
    let (tmp, owner) = setup("fixed");
    let root = tmp.path();
    run(root, &["done", "1", "2"], 8).unwrap();
    let error = super::super::command(root, &["remove", "1"]).unwrap_err();
    assert!(error.contains(":work agenda repeat end 1 3"));
    let before = editor(root, &owner).unwrap();
    let error = edit(root, AgendaEdit::Remove { id: 1 }, Some((&owner, 3))).unwrap_err();
    assert!(error.contains(":work agenda repeat end 1 3"));
    assert_eq!(editor(root, &owner).unwrap(), before);
    run(root, &["end", "1", "3"], 9).unwrap();
    edit(root, AgendaEdit::Remove { id: 1 }, Some((&owner, 4))).unwrap();
    let after = editor(root, &owner).unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);
    assert_eq!(after["series"].as_array().unwrap().len(), 0);
}

#[test]
fn removing_ended_series_frees_item_and_series_capacity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    for n in 0..LIMIT {
        let text = format!("事项 {n}");
        super::super::command(root, &["add", "2026-04-06", &text]).unwrap();
        let id = current(root).version.to_string();
        run(root, &["start", &id, "fixed", "UTC"], 6).unwrap();
        let revision = current(root).version.to_string();
        run(root, &["end", &id, &revision], 6).unwrap();
    }
    assert_eq!(current(root).series.len(), LIMIT);
    super::super::command(root, &["reopen", "1"]).unwrap();
    run(root, &["start", "1", "after7", "UTC"], 6).unwrap();
    let revision = current(root).version.to_string();
    run(root, &["end", "1", &revision], 6).unwrap();
    assert!(super::super::command(root, &["add", "2026-04-06", "新的"]).is_err());
    super::super::command(root, &["remove", "1"]).unwrap();
    super::super::command(root, &["add", "2026-04-06", "新的"]).unwrap();
    let id = current(root).version.to_string();
    run(root, &["start", &id, "fixed", "UTC"], 6).unwrap();
    assert_eq!(current(root).series.len(), LIMIT);
}
