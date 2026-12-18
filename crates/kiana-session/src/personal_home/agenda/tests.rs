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
