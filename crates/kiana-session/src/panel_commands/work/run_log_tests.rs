use super::*;

#[test]
fn commands_preserve_json_spaces_and_reject_mutation_in_strict_headless() {
    use super::super::super::work_headless_policy;
    use crate::command_registry::HeadlessPolicy;

    let input = r#"run-annotate 123 4 {"explanation":"download dependency then retry"}"#;
    assert_eq!(
        remainder(input, 3),
        r#"{"explanation":"download dependency then retry"}"#
    );
    assert_eq!(
        work_headless_policy(input),
        Some(HeadlessPolicy::Unsupported)
    );
    for command in [
        "run-log 123",
        "run-original 123 r1 1",
        "run-compare 123 {}",
        "rework-brief 123",
    ] {
        assert_eq!(work_headless_policy(command), Some(HeadlessPolicy::Text));
    }
    assert!(rev(Some(&"manual")).is_err());
    assert_eq!(rev(Some(&"2")).unwrap(), Some(2));
}
