use std::collections::BTreeSet;

use kiana_policy::hooks::{HookEvent, HooksConfig};
use serde_json::Value;

const GUIDE: &str = include_str!("../../../docs/hooks.md");

#[test]
fn docs_event_matrix_matches_hook_event_all() {
    let table = GUIDE
        .split_once("## 事件矩阵\n")
        .expect("hooks event matrix heading")
        .1
        .split("\n## ")
        .next()
        .expect("hooks event matrix section");
    let mut first_columns = table.lines().filter_map(|line| {
        line.strip_prefix('|')?
            .split_once('|')
            .map(|(column, _)| column.trim())
    });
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
            let settings: Value = kiana_json::parse(json).expect("valid example JSON");
            let hooks = settings.get("hooks").expect("example has a hooks object");
            HooksConfig::from_value_strict(hooks).expect("valid hooks configuration")
        })
        .collect();
    let quick_start = examples.first().expect("quick-start example");
    let group = quick_start
        .event_groups(HookEvent::PreToolUse)
        .first()
        .expect("quick-start PreToolUse group");
    let matcher = group.matcher.as_ref().expect("quick-start matcher");
    assert!(matcher.matches(Some("edit")));
    assert!(matcher.matches(Some("write")));
    assert!(!matcher.matches(Some("read")));
}
