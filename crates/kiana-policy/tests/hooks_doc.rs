use std::collections::BTreeSet;

use kiana_policy::hooks::{HookEvent, HooksConfig};

const GUIDE: &str = include_str!("../../../docs/wiki/user/hooks.md");

#[test]
fn docs_event_matrix_matches_hook_event_all() {
    let table = GUIDE
        .split_once("## 事件类型\n")
        .expect("hooks event matrix heading")
        .1;
    let mut first_columns = table
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .map(|line| line.split('|').nth(1).expect("first table column").trim());
    assert_eq!(first_columns.next(), Some("事件"));
    assert_eq!(first_columns.next(), Some("---"));
    let mut documented = BTreeSet::new();
    for column in first_columns {
        let name = column
            .strip_prefix('`')
            .and_then(|text| text.strip_suffix('`'))
            .expect("event name in first column");
        assert!(documented.insert(name), "duplicate event {name}");
    }
    let expected = HookEvent::ALL.into_iter().map(HookEvent::as_str).collect();
    assert_eq!(documented, expected);
}

#[test]
fn docs_configuration_examples_parse_and_quick_start_matches_real_tool_names() {
    let examples: Vec<_> = GUIDE
        .split("```json\n")
        .skip(1)
        .map(|section| {
            let (json, _) = section.split_once("\n```").expect("complete JSON fence");
            kiana_json::parse(json).expect("valid example JSON")
        })
        .filter_map(|example| {
            example.get("hooks").map(|hooks| {
                HooksConfig::from_value_strict(hooks).expect("valid hooks configuration")
            })
        })
        .collect();
    let [quick_start, remaining @ ..] = examples.as_slice() else {
        panic!("missing quick-start example");
    };
    let quick_start_matcher = quick_start
        .event_groups(HookEvent::PreToolUse)
        .first()
        .expect("quick-start PreToolUse group")
        .matcher
        .as_ref()
        .expect("quick-start matcher");
    assert!(quick_start_matcher.matches(Some("bash")));
    assert!(!quick_start_matcher.matches(Some("read")));
    assert!(
        remaining
            .iter()
            .flat_map(|config| config.event_groups(HookEvent::PreToolUse))
            .filter_map(|group| group.matcher.as_ref())
            .any(|matcher| matcher.matches(Some("edit"))
                && matcher.matches(Some("write"))
                && !matcher.matches(Some("read"))),
        "missing an Edit|Write matcher example"
    );
}
