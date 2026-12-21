//! User consent to extend a budget is independent of permission approvals.
use super::*;
use kiana_session::panel_commands::execute_work;

#[tokio::test]
async fn spent_work_asks_for_a_decision_and_stops_new_delegations() {
    common::run(run_budget()).await;
}
async fn run_budget() {
    let state = tempfile::tempdir().unwrap();
    let h = create_harness(options(state.path())).await;
    let s = &h.session;
    s.set_permission_mode(PermissionMode::Workspace);
    let engine = s.work_engine();
    engine.open_pm_home().unwrap();
    let task = |target: Option<i64>| {
        let mut args = json!({"description":"Inspect one file","subagent_type":"general-purpose","prompt":"Inspect one file.","acceptance_criteria":["file:notes.txt exists"]});
        if let Some(id) = target {
            args["work_id"] = json!(id);
        }
        call("task", args)
    };
    ask(
        &h,
        "check one file",
        vec![task(None), faux_text_response("needs correction")],
    )
    .await;
    let list = engine.list().await.unwrap();
    assert_eq!(list.len(), 1);
    let header = &list[0];
    let id = header.work_id;
    let data = serde_json::to_value(&header.control).unwrap();
    let m = &data["management"];
    assert_eq!(m["riskRegister"].as_array().unwrap().len(), 3);
    assert!(m["workerTurns"].as_u64().unwrap() >= 1, "{data}");
    let revise = |turns| format!("set-budget {} {turns} 30000", id.0);
    assert!(execute_work(s, &revise(0)).await.is_err());
    let notice = execute_work(s, &revise(1)).await.unwrap();
    assert!(
        notice.contains("已暂停") && notice.contains("已触发"),
        "{notice}"
    );
    engine.open_pm_home().unwrap();
    ask(
        &h,
        "retry the same check",
        vec![task(Some(id.0)), task(None)],
    )
    .await;
    let calls = results(&h, "task");
    assert!(
        calls.iter().any(|(err, text)| *err
            && text.contains("请询问用户")
            && text.contains("/work set-budget")),
        "{calls:?}"
    );
    let list = engine.list().await.unwrap();
    assert_eq!(list.len(), 1, "{calls:?}");
    assert_eq!(list[0].runs.len(), 1, "{calls:?}");
    let approved = execute_work(s, &revise(20)).await.unwrap();
    assert!(!approved.contains("已暂停"), "{approved}");
    ask(
        &h,
        "resume with the original checks",
        vec![task(Some(id.0)), faux_text_response("retry")],
    )
    .await;
    assert_eq!(
        engine.status(id).await.unwrap().runs.len(),
        2,
        "{:?}",
        results(&h, "task")
    );
    h.cleanup();
}
