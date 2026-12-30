use super::schedule::{CompiledSchedule, ScheduleSpec};

#[test]
fn timestamps_validate_fractional_seconds_in_both_input_shapes() {
    let accepted = [
        "2026-11-07T09:30:00Z",
        "2026-11-07T09:30:00.123Z",
        "2026-11-07T09:30:00.123+08:00",
        "2026-11-07 09:30",
        "2024-02-29T23:59:59-23:59",
        "2026-11-07T09:30:00+23:59",
    ];
    for timestamp in accepted {
        let text = CompiledSchedule::from_spec(&ScheduleSpec::Text(timestamp.to_string()), "UTC")
            .unwrap_or_else(|error| panic!("text {timestamp}: {error}"));
        let object = CompiledSchedule::from_spec(&ScheduleSpec::at(timestamp), "UTC")
            .unwrap_or_else(|error| panic!("object {timestamp}: {error}"));
        assert_eq!(text, object, "shape changed timestamp {timestamp}");
    }

    let CompiledSchedule::OneShot { at } =
        CompiledSchedule::from_spec(&ScheduleSpec::at("2026-11-07T09:30:00.123Z"), "UTC")
            .expect("fractional seconds schedule")
    else {
        panic!("expected one-shot schedule");
    };
    assert_eq!(
        super::time::format_iso8601(at),
        "2026-11-07T09:30:00Z",
        "display precision matches the actual second-resolution slot"
    );

    for timestamp in [
        "2026-11-07T09:30:00+24:00",
        "2026-11-07T09:30:00-24:00",
        "2026-11-07T09:30:00.garbageZ",
        "2026-11-07T09:30:00.Z",
        "2026-11-07T09:30.5Z",
        "2026-11-07T09:30:00.1.2Z",
        "2026-11-07T09:30:00.1:2Z",
    ] {
        assert!(
            CompiledSchedule::from_spec(&ScheduleSpec::Text(timestamp.to_string()), "UTC").is_err(),
            "text accepted {timestamp}"
        );
        assert!(
            CompiledSchedule::from_spec(&ScheduleSpec::at(timestamp), "UTC").is_err(),
            "object accepted {timestamp}"
        );
    }
}
