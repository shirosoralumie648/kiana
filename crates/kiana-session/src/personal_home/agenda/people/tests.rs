use super::*;

#[test]
fn explicit_id_disambiguates_duplicate_text_and_aliases_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    super::command(root, &["add", "小林", "甲组·林岚"]).unwrap();
    super::command(root, &["add", "小林", "乙组·林远"]).unwrap();
    let ambiguous = super::command(root, &["find", "小林"]).unwrap();
    assert!(ambiguous.contains("选择编号") && ambiguous.contains("#1") && ambiguous.contains("#2"));
    assert!(!ambiguous.contains("事项 #"));
    super::command(root, &["add-item", "1", "2042-03-07", "问小林拿图"]).unwrap();
    super::command(root, &["add-item", "2", "2042-03-07", "问小林拿图"]).unwrap();
    assert!(super::command(root, &["add-item", "1", "2042-03-07", "问小林拿图"]).is_err());
    super::super::command(root, &["add", "2042-03-07", "问小林拿图"]).unwrap();
    assert!(super::super::command(root, &["add", "2042-03-07", "问小林拿图"]).is_err());
    let candidates = super::super::attachment(root, "我的待办 人物 小林");
    assert!(candidates.contains("ambiguous") && !candidates.contains("问小林拿图"));
    let chosen = super::super::attachment(root, "我的待办 人物 #1");
    assert!(
        chosen.contains("甲组·林岚")
            && chosen.contains("\"id\":3")
            && !chosen.contains("乙组·林远")
    );
    super::command(root, &["alias", "1", "岚姐"]).unwrap();
    let found = super::command(root, &["find", "岚姐"]).unwrap();
    assert!(found.contains("甲组·林岚") && found.contains("事项 #3") && !found.contains("事项 #4"));
    let attachment = super::super::attachment(root, "我的待办 人物 岚姐");
    assert!(
        attachment.contains("甲组·林岚")
            && attachment.contains("\"id\":3")
            && !attachment.contains("乙组·林远")
    );
    super::command(root, &["unalias", "1", "岚姐"]).unwrap();
    super::command(root, &["alias", "1", "兰姐"]).unwrap();
    assert!(
        super::command(root, &["find", "岚姐"])
            .unwrap()
            .contains("没有匹配")
    );
    assert!(
        super::command(root, &["find", "兰姐"])
            .unwrap()
            .contains("事项 #3")
    );
    assert_eq!(Agenda::read(root).unwrap().schema_version, 3);
    assert!(edit(root, AgendaEdit::Done { id: 3 }, Some((&owner, 0))).is_err());
    edit(root, AgendaEdit::Done { id: 3 }, None).unwrap();
    assert!(
        super::command(root, &["find", "兰姐"])
            .unwrap()
            .contains("事项 #3 已完成")
    );
    assert!(!super::super::attachment(root, "我的待办 人物 兰姐").contains("问小林拿图"));
    assert!(super::command(root, &["tag", "4", "off"]).is_err());
    super::command(root, &["tag", "5", "off"]).unwrap();
}

#[test]
fn old_agenda_upgrades_without_assigning_and_reminders_keep_v3() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    super::super::command(root, &["add", "2042-03-07", "原事项"]).unwrap();
    let old = Agenda::read(root).unwrap();
    assert_eq!(old.schema_version, 1);
    assert!(old.items[0].person.is_none());
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone
        .with_ymd_and_hms(2042, 3, 1, 10, 0, 0)
        .single()
        .unwrap();
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 1,
            local_time: "2042-03-07 09:00".into(),
        },
        Some((&owner, old.version)),
        || now,
    )
    .unwrap();
    assert_eq!(Agenda::read(root).unwrap().schema_version, 2);
    super::command(root, &["add", "林岚", "甲组"]).unwrap();
    let updated = Agenda::read(root).unwrap();
    assert_eq!(updated.schema_version, 3);
    assert!(updated.items[0].person.is_none() && updated.items[0].reminder.is_some());
    edit_at(
        root,
        AgendaEdit::SetReminder {
            id: 1,
            local_time: "2042-03-07 10:00".into(),
        },
        Some((&owner, updated.version)),
        || now,
    )
    .unwrap();
    let reloaded = Agenda::read(root).unwrap();
    assert_eq!(reloaded.schema_version, 3);
    assert!(reloaded.items[0].reminder.is_some());
}

#[test]
fn same_text_reminders_remain_distinct() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    super::command(root, &["add", "小林", "甲组"]).unwrap();
    super::command(root, &["add", "小林", "乙组"]).unwrap();
    super::command(root, &["add-item", "1", "2042-03-07", "拿图"]).unwrap();
    super::command(root, &["add-item", "2", "2042-03-07", "拿图"]).unwrap();
    let zone = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let now = zone
        .with_ymd_and_hms(2042, 3, 1, 10, 0, 0)
        .single()
        .unwrap();
    for id in [3, 4] {
        edit_at(
            root,
            AgendaEdit::SetReminder {
                id,
                local_time: "2042-03-07 09:00".into(),
            },
            None,
            || now,
        )
        .unwrap();
    }
    let at = zone
        .with_ymd_and_hms(2042, 3, 7, 9, 0, 0)
        .single()
        .unwrap()
        .timestamp();
    let notices = super::super::reminders::poll_at(root, &owner, || at).unwrap();
    assert_eq!(notices.iter().map(|n| n.id).collect::<Vec<_>>(), vec![3, 4]);
    assert!(
        super::super::reminders::poll_at(root, &owner, || at)
            .unwrap()
            .is_empty()
    );
}
