use super::*;

#[test]
fn all_registration_orders_preserve_required_schema_after_each_reload() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        prepare(root).unwrap();
        let source = root.join("source.json");
        let mut highest = 1;
        for kind in order {
            let mode = if kind == 2 { "add-human" } else { "add" };
            let thread = format!("T{kind}");
            let result = command_at(
                root,
                &[
                    mode,
                    "me@example.com",
                    &thread,
                    "other@example.com",
                    "2042-03-06",
                    "17:00",
                    "+08:00",
                    source.to_str().unwrap(),
                ],
                ts(6, 10, 0),
            )
            .unwrap();
            assert!(result.contains("已登记"));
            let id = Waits::read(root)
                .unwrap()
                .waits
                .iter()
                .find(|w| w.thread_id == thread)
                .unwrap()
                .id;
            if kind == 1 {
                command_at(
                    root,
                    &["goal", "add", &id.to_string(), "报价"],
                    ts(6, 10, 0),
                )
                .unwrap();
                highest = 4;
            } else if kind == 2 {
                highest = highest.max(3);
            }
            assert_eq!(Waits::read(root).unwrap().schema_version, highest);
        }
    }
}

#[test]
fn v3_regression_is_read_and_backed_up_without_losing_goals() {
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
    command_at(
        root,
        &["goal", "add", &wait.id.to_string(), "报价"],
        ts(6, 10, 0),
    )
    .unwrap();
    let file = directory(root).join(FILE);
    let mut value: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    value["schema_version"] = json!(3);
    write_json(&file, &value);
    let old = fs::read(&file).unwrap();
    assert_eq!(Waits::read(root).unwrap().schema_version, 4);
    command_at(
        root,
        &["goal", "done", &wait.id.to_string(), "1"],
        ts(6, 11, 0),
    )
    .unwrap();
    assert_eq!(
        fs::read(directory(root).join("personal-reply-waits.v3.regressed.backup.json")).unwrap(),
        old
    );
    let loaded = Waits::read(root).unwrap();
    assert_eq!(loaded.schema_version, 4);
    assert!(loaded.waits[0].goals[0].confirmed());
}

#[test]
fn corrupt_waits_are_isolated_from_agenda_and_never_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::super::command(root, &["add", "-", "普通待办"]).unwrap();
    let file = directory(root).join(FILE);
    fs::write(&file, b"{broken").unwrap();
    let output = super::super::super::command(root, &[]).unwrap();
    assert!(output.contains("普通待办"));
    assert!(output.contains("personal-reply-waits.json"));
    super::super::super::command(root, &["add", "-", "另一待办"]).unwrap();
    assert!(command_at(root, &["cancel", "1"], ts(6, 10, 0)).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{broken");
}

#[test]
fn human_confirmation_after_goals_keeps_v4_on_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    let source = root.join("source.json");
    write_json(
        &source,
        &snapshot(
            "me@example.com",
            Some("T2"),
            Some(&iso(6, 17, 0)),
            true,
            None,
            vec![msg(
                "unknown",
                "other@example.com",
                "T2",
                &iso(6, 16, 40),
                "收到",
                &["me@example.com"],
            )],
        ),
    );
    let first = add_wait(
        root,
        &source,
        "T1",
        "other@example.com",
        "2042-03-06 17:00",
        ts(6, 10, 0),
    );
    command_at(
        root,
        &["goal", "add", &first.id.to_string(), "报价"],
        ts(6, 10, 0),
    )
    .unwrap();
    assert_eq!(Waits::read(root).unwrap().schema_version, 4);
    command_at(
        root,
        &[
            "add-human",
            "me@example.com",
            "T2",
            "other@example.com",
            "2042-03-06",
            "17:00",
            "+08:00",
            source.to_str().unwrap(),
        ],
        ts(6, 10, 0),
    )
    .unwrap();
    let human = Waits::read(root)
        .unwrap()
        .waits
        .iter()
        .find(|w| w.thread_id == "T2")
        .unwrap()
        .id;
    check_at(root, human, ts(6, 17, 0)).unwrap();
    assert_eq!(Waits::read(root).unwrap().schema_version, 4);
    command_at(root, &["confirm", &human.to_string()], ts(6, 17, 1)).unwrap();
    let data = Waits::read(root).unwrap();
    assert_eq!(data.schema_version, 4);
    assert_eq!(
        data.waits.iter().find(|w| w.id == human).unwrap().status,
        ReplyWaitStatus::Answered
    );
}

#[test]
fn wrong_versions_and_structural_corruption_are_not_repaired_or_overwritten() {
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
    command_at(
        root,
        &["goal", "add", &wait.id.to_string(), "报价"],
        ts(6, 10, 0),
    )
    .unwrap();
    let file = directory(root).join(FILE);
    let valid: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for mutation in 0..3 {
        let mut bad = valid.clone();
        match mutation {
            0 => bad["schema_version"] = json!(2),
            1 => bad["schema_version"] = json!(99),
            _ => {
                bad["schema_version"] = json!(3);
                bad["waits"][0]["id"] = json!(0);
            }
        }
        write_json(&file, &bad);
        let before = fs::read(&file).unwrap();
        assert!(Waits::read(root).is_err());
        assert!(command_at(root, &["cancel", &wait.id.to_string()], ts(6, 11, 0)).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
    }
}
