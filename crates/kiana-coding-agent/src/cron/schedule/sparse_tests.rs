use super::*;

fn at(text: &str) -> i64 {
    parse_iso8601(text).expect("timestamp")
}

#[test]
fn sparse_cron_search_and_impossible_dates() {
    let leap = parse_cron("0 9 29 2 *").expect("leap");
    for (start, expected) in [
        ("2026-01-01T00:00:00Z", "2028-02-29T09:00:00Z"),
        ("2028-02-29T09:00:00Z", "2032-02-29T09:00:00Z"),
        ("2096-02-29T09:00:00Z", "2104-02-29T09:00:00Z"),
    ] {
        assert_eq!(
            leap.next_after(at(start), FixedOffset::utc()),
            Some(at(expected))
        );
    }
    assert!(
        parse_cron("0 9 31 2 *")
            .unwrap_err()
            .to_string()
            .contains("cannot occur")
    );
    // Restricted DOW provides another way to match under DOM OR DOW.
    assert!(
        parse_cron("0 9 31 2 1")
            .unwrap()
            .next_after(at("2026-01-01T00:00:00Z"), FixedOffset::utc())
            .is_some()
    );
    for (expr, start, expected) in [
        ("0 9 1 1 *", "2026-01-01T09:00:00Z", "2027-01-01T09:00:00Z"),
        ("0 9 * * *", "2026-01-01T09:00:00Z", "2026-01-02T09:00:00Z"),
    ] {
        assert_eq!(
            parse_cron(expr)
                .unwrap()
                .next_after(at(start), FixedOffset::utc()),
            Some(at(expected))
        );
    }
    let offset = FixedOffset::from_minutes(8 * 60).unwrap();
    assert_eq!(
        leap.next_after(at("2026-01-01T00:00:00Z"), offset),
        Some(at("2028-02-29T01:00:00Z"))
    );
    assert_eq!(leap.next_after(i64::MAX, FixedOffset::utc()), None);
}

#[test]
fn cron_next_run_respects_fields() {
    let expression = parse_cron("*/15 * * * *").expect("cron");
    let start = at("2026-11-07T10:07:30Z");
    let next = expression
        .next_after(start, FixedOffset::utc())
        .expect("next");
    assert_eq!(next, at("2026-11-07T10:15:00Z"));
}
