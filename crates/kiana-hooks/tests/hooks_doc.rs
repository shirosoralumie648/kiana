use std::collections::BTreeSet;

use kiana_hooks::HookEvent;

#[test]
fn docs_event_matrix_matches_hook_event_all() {
    let doc = include_str!("../../../docs/hooks.md");
    let table = doc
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
