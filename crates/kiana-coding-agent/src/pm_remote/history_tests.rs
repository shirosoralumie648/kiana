use super::*;

#[test]
fn history_requires_version_and_filters_each_kind_by_project() {
    let h = json!({"version":1,"outcomes":[{"project":"p","passed":false},{"project":"q","passed":true}],
        "retainedManualAcceptances":[{"project":"p"}],"retainedUnknownChecks":[{"project":"q"}],"unscoredRetainedReceipts":[{"project":"p"}]});
    let got = project_history(&h, "p").unwrap();
    assert_eq!(got["outcomes"].as_array().unwrap().len(), 1);
    assert_eq!(
        got["retainedManualAcceptances"].as_array().unwrap().len(),
        1
    );
    assert!(got["retainedUnknownChecks"].as_array().unwrap().is_empty());
    assert_eq!(got["unscoredRetainedReceipts"].as_array().unwrap().len(), 1);
    assert!(project_history(&json!({"tickets":[]}), "p").is_none());
}
