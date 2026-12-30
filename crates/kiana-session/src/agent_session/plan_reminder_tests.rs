use super::*;
use crate::subagent::WorkId;
use crate::work_context::projection::scoped_history;
use crate::work_context::{
    ACTIVE_WORK_CUSTOM_TYPE, focus_marker_data, scope_projection_with_history,
};
use kiana_ai::types::{TextContent, UserMessage, UserRole};
use kiana_session_core::session_manager::SessionManager;

fn user(text: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![UserContentBlock::Text(TextContent {
            text: text.to_owned(),
            ..Default::default()
        })]),
        timestamp: 1,
    }))
}

#[test]
fn original_scoped_history_keeps_pause_across_projection_truncation_and_work_switch() {
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    for (work, id, text) in [(1, "a", "暂时搁置原计划"), (2, "b", "继续原计划")] {
        manager
            .append_custom_entry(
                ACTIVE_WORK_CUSTOM_TYPE,
                Some(focus_marker_data(Some(WorkId(work)))),
            )
            .unwrap();
        manager
            .append_custom_entry("kiana.plan.state", Some(serde_json::json!({"planId": id})))
            .unwrap();
        manager.append_message(user(text)).unwrap();
    }
    let history = manager.get_entries();
    let mut projection = manager.build_session_projection();
    projection.entries.clear();
    let scoped = scope_projection_with_history(&projection, &history, WorkId(1));
    let history = scoped_history(&history, &scoped);
    let plan = SessionPlanState {
        plan_id: Some("a".into()),
        ..Default::default()
    };
    assert_eq!(branch_relevance(&history, &plan, &[]), Relevance::Paused);
}

#[test]
fn without_a_plan_id_only_the_scoped_fallback_determines_relevance() {
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    manager.append_message(user("继续原计划")).unwrap();
    let plan = SessionPlanState::default();
    let fallback = [user("暂时搁置原计划")];
    assert_eq!(
        branch_relevance(&manager.get_branch(None), &plan, &fallback),
        Relevance::Paused
    );
    assert_eq!(branch_relevance(&[], &plan, &fallback), Relevance::Paused);
}

#[test]
fn followups_do_not_resume_a_paused_or_uncertain_plan() {
    assert_eq!(
        relevance(&[user("继续原计划"), user("下一步怎样？")], false),
        Relevance::Active
    );
    assert_eq!(
        relevance(&[user("暂时搁置原计划"), user("下一步怎样？")], false),
        Relevance::Paused
    );
    assert_eq!(
        relevance(&[user("新话题"), user("下一步怎样？")], false),
        Relevance::Unknown
    );
    assert_eq!(
        relevance(&[user("暂时搁置原计划"), user("继续原计划")], false),
        Relevance::Active
    );
}

#[test]
fn paused_plan_is_reconstructed_from_reopened_branch() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_string_lossy().into_owned();
    let mut manager = SessionManager::create(&cwd, Some(&cwd), None).unwrap();
    manager.append_message(user("Start the plan")).unwrap();
    manager
        .append_custom_entry("kiana.plan.state", Some(serde_json::json!({"planId": "p"})))
        .unwrap();
    manager.append_message(user("暂时搁置原计划")).unwrap();
    let path = manager.get_session_file().unwrap().to_owned();
    drop(manager);
    let manager = SessionManager::open(&path, None, None).unwrap();
    let plan = SessionPlanState {
        plan_id: Some("p".into()),
        ..Default::default()
    };
    assert_eq!(
        branch_relevance(&manager.get_branch(None), &plan, &[]),
        Relevance::Paused
    );
}

#[test]
fn paused_work_plan_survives_a_real_checkpoint_and_reopen() {
    use crate::work_context::{
        WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE, WorkContextCheckpoint, bind_work_checkpoint,
        checkpoint_v3_data, latest_work_checkpoint, scope_projection_with_history_for,
    };
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_string_lossy().into_owned();
    let mut manager = SessionManager::create(&cwd, Some(&cwd), None).unwrap();
    manager.append_message(user("start")).unwrap();
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(focus_marker_data(Some(WorkId(1)))),
        )
        .unwrap();
    manager
        .append_custom_entry("kiana.plan.state", Some(serde_json::json!({"planId": "a"})))
        .unwrap();
    let paused = manager.append_message(user("暂时搁置原计划")).unwrap();
    let checkpoint = WorkContextCheckpoint {
        work_uid: Some("uid-1".into()),
        work_id: "1".into(),
        summary: "summary".into(),
        covered_entry_ids: vec![paused.clone()],
        created_at_ms: 1,
        policy_version: 2,
    };
    let bound = bind_work_checkpoint(&checkpoint, None, &manager.get_entries()).unwrap();
    manager
        .append_custom_entry(
            WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
            Some(checkpoint_v3_data(&bound)),
        )
        .unwrap();
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(focus_marker_data(Some(WorkId(2)))),
        )
        .unwrap();
    manager.append_message(user("继续原计划")).unwrap();
    let path = manager.get_session_file().unwrap().to_owned();
    drop(manager);
    let manager = SessionManager::open(&path, None, None).unwrap();
    let history = manager.get_branch(None);
    assert!(latest_work_checkpoint(&history, WorkId(1), Some("uid-1")).is_some());
    let scope = scope_projection_with_history_for(
        &manager.build_session_projection(),
        &history,
        WorkId(1),
        Some("uid-1"),
    );
    assert!(!scope.included_entry_ids.contains(&paused));
    let history = scoped_history(&history, &scope);
    let plan = SessionPlanState {
        plan_id: Some("a".into()),
        ..Default::default()
    };
    assert_eq!(
        branch_relevance(&history, &plan, &scope.messages),
        Relevance::Paused
    );
}
