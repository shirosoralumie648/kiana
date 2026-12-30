use super::*;
fn at(s: &str) -> i64 {
    instant(s).unwrap()
}
#[test]
fn shared_windows_deadlines_completion_and_stale_versions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::command(root, &["add", "2042-03-07", "报告"]).unwrap();
    super::super::command(root, &["add", "2042-03-07", "校对"]).unwrap();
    command(
        root,
        &[
            "estimate",
            "0",
            "2",
            "1",
            "180",
            "2042-03-07T18:00:00+08:00",
            "split",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "estimate",
            "1",
            "2",
            "2",
            "120",
            "2042-03-07T18:00:00+08:00",
            "split",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "window",
            "2",
            "2042-03-04T19:00:00+08:00",
            "2042-03-04T21:00:00+08:00",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "window",
            "3",
            "2042-03-06T19:00:00+08:00",
            "2042-03-06T21:00:00+08:00",
        ],
    )
    .unwrap();
    let data = Agenda::read(root).unwrap();
    let plan = Plan::read(root, &data.profile).unwrap();
    let text = report(&data, &plan, at("2042-03-04T00:00:00+08:00"));
    assert!(
        text.contains("累计需 300 分钟，已合并空档 240 分钟，缺 60 分钟"),
        "{text}"
    );
    assert!(command(root, &["windows-clear", "3"]).is_err());
    command(root, &["windows-clear", "4"]).unwrap();
    command(
        root,
        &[
            "window",
            "5",
            "2042-03-04T19:00:00+08:00",
            "2042-03-04T21:00:00+08:00",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "window",
            "6",
            "2042-03-06T19:00:00+08:00",
            "2042-03-06T20:00:00+08:00",
        ],
    )
    .unwrap();
    let plan = Plan::read(root, &data.profile).unwrap();
    assert!(report(&data, &plan, at("2042-03-04T00:00:00+08:00")).contains("缺 120 分钟"));
    super::super::command(root, &["done", "1"]).unwrap();
    let data = Agenda::read(root).unwrap();
    assert!(!report(&data, &plan, at("2042-03-04T00:00:00+08:00")).contains("#1 报告"));
    super::super::command(root, &["reopen", "1"]).unwrap();
    assert!(
        report(
            &Agenda::read(root).unwrap(),
            &plan,
            at("2042-03-04T00:00:00+08:00")
        )
        .contains("#1 报告")
    );
    assert!(
        command(
            root,
            &[
                "estimate",
                "7",
                "2",
                "1",
                "180",
                "2042-03-07T18:00:00+08:00",
                "split"
            ]
        )
        .is_err()
    );
}
#[test]
fn missing_machine_and_edited_tasks_are_not_mistaken_for_known_work() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::command(root, &["add", "2042-03-07", "本人"]).unwrap();
    super::super::command(root, &["add", "2042-03-07", "机器"]).unwrap();
    let data = Agenda::read(root).unwrap();
    let plan = Plan::read(root, &data.profile).unwrap();
    assert!(report(&data, &plan, at("2042-03-04T00:00:00+08:00")).contains("仅涵盖已知部分"));
    command(
        root,
        &[
            "estimate",
            "0",
            "2",
            "2",
            "120",
            "2042-03-07T18:00:00+08:00",
            "machine",
        ],
    )
    .unwrap();
    let plan = Plan::read(root, &data.profile).unwrap();
    let text = report(&data, &plan, at("2042-03-04T00:00:00+08:00"));
    assert!(text.contains("未计入本人的容量"));
    assert!(text.contains("未估时或未给截止"));
    super::super::command(root, &["change", "2", "2042-03-08", "机器"]).unwrap();
    let text = report(
        &Agenda::read(root).unwrap(),
        &plan,
        at("2042-03-04T00:00:00+08:00"),
    );
    assert!(text.contains("原估时须重新确认"));
}
#[test]
fn overlap_and_cutoff_do_not_double_count() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::command(root, &["add", "2042-03-07", "报告"]).unwrap();
    command(
        root,
        &[
            "estimate",
            "0",
            "1",
            "1",
            "300",
            "2042-03-07T18:00:00+08:00",
            "continuous",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "window",
            "1",
            "2042-03-07T15:30:00+08:00",
            "2042-03-07T17:30:00+08:00",
        ],
    )
    .unwrap();
    command(
        root,
        &[
            "window",
            "2",
            "2042-03-07T17:00:00+08:00",
            "2042-03-07T19:30:00+08:00",
        ],
    )
    .unwrap();
    let data = Agenda::read(root).unwrap();
    let plan = Plan::read(root, &data.profile).unwrap();
    let text = report(&data, &plan, at("2042-03-07T00:00:00+08:00"));
    assert!(text.contains("已合并空档 150 分钟，缺 150 分钟"), "{text}");
    assert!(text.contains("不能据此保证"));
    assert!(text.contains("2042-03-07T10:00:00+00:00"));
    assert!(!text.contains("2042-03-07T11:30:00+00:00"));
}

#[test]
fn detailed_windows_are_bounded_without_changing_capacity() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    prepare(root).unwrap();
    super::super::command(root, &["add", "2099-03-07", "报告"]).unwrap();
    command(
        root,
        &[
            "estimate",
            "0",
            "1",
            "1",
            "100",
            "2099-03-07T18:00:00+08:00",
            "split",
        ],
    )
    .unwrap();
    let data = Agenda::read(root).unwrap();
    let mut plan = Plan::read(root, &data.profile).unwrap();
    let base = at("2099-03-07T00:00:00+08:00");
    for i in 0..16 {
        let start = base + i * 120;
        plan.windows.push(Window {
            start: DateTime::<Utc>::from_timestamp(start, 0)
                .unwrap()
                .to_rfc3339(),
            end: DateTime::<Utc>::from_timestamp(start + 60, 0)
                .unwrap()
                .to_rfc3339(),
        });
    }
    let text = report(&data, &plan, base);
    assert_eq!(text.matches("计入空档").count(), 8);
    assert!(text.contains("省略 8 条"));
    assert!(text.contains("已合并空档 16 分钟，缺 84 分钟"));
}

#[test]
fn timestamps_have_a_bounded_minute_precision_form() {
    assert!(instant("2099-03-07T18:00:00+08:00").is_some());
    assert!(instant("2099-03-07T10:00:00Z").is_some());
    assert!(
        instant("2099-03-07T10:00:00.000000000000000000000000000000000000000000000Z").is_none()
    );
    assert!(instant("2099-03-07T10:00:01Z").is_none());
    assert!(instant("2099-03-07T10:00:00").is_none());
}
