use super::*;

#[test]
fn wait_only_skips_the_submitted_approval_instance() {
    let mut view = json!({"tickets":[{
        "taskId":"task","state":"running",
        "approvals":[{"requestId":"a","instanceId":"one"}],
        "pendingApprovals":[{"requestId":"a","instanceId":"one","decisionId":"d"}]
    }]});
    assert!(!done(&view, "task"));
    assert!(lines(&view).join("\n").contains("等待执行设备回报"));
    view["tickets"][0]["approvals"] =
        json!([{"requestId":"a","instanceId":"one"},{"requestId":"b","instanceId":"two"}]);
    assert!(done(&view, "task"));
    view["tickets"][0]["approvals"] = json!([{"requestId":"a","instanceId":"other"}]);
    assert!(done(&view, "task"));
    view["tickets"][0]["approvals"] = json!([{"requestId":"a"}]);
    assert!(done(&view, "task"));
    view["tickets"][0]["approvals"] = json!([]);
    view["tickets"][0]["pendingApprovals"] = json!([]);
    assert!(!done(&view, "task"));
    view["tickets"][0]["state"] = json!("accepted");
    assert!(done(&view, "task"));
}
