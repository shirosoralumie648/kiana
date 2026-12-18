use super::*;
use crate::workflow::{AgentInvocation, CommandInvocation, CommandOutput};
use std::cell::Cell;

#[derive(Default)]
pub(super) struct TestHost {
    saw_cancel: Cell<bool>,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for TestHost {
    async fn agent(&self, inv: AgentInvocation) -> Result<Value, String> {
        Ok(json!({ "role": inv.role }))
    }
    async fn command(&self, _: CommandInvocation) -> Result<CommandOutput, String> {
        unreachable!()
    }
    async fn command_with_cancel(
        &self,
        _: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandOutput, String> {
        cancel.cancelled().await;
        self.saw_cancel.set(true);
        Err(CANCELLED_MESSAGE.into())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_gate_decision_cannot_follow_the_cursor_or_survive_replay() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(dir.path());
    let def = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: double-gate\nentry: first\nnodes:\n  - {id: first, type: human_gate, prompt: accept, next: second}\n  - {id: second, type: human_gate, prompt: accept}\n",
    ).unwrap();
    let run = WorkflowRun::new(
        def,
        "two",
        Value::Null,
        vec![],
        store,
        Rc::new(TestHost::default()),
    )
    .unwrap();
    assert_eq!(run.snapshot().unwrap().status, WorkflowStatus::Ready);
    assert_eq!(run.status(), WorkflowStatus::Ready);
    run.run_until_blocked().await.unwrap();
    let first = run.snapshot().unwrap().gate_target.unwrap();
    let approve = GateDecision::Approve { output: None };
    run.decide_gate_at_async(&first, approve.clone())
        .await
        .unwrap();
    run.run_until_blocked().await.unwrap();
    let snapshot = run.snapshot().unwrap();
    assert_eq!(snapshot.completed, ["first"]);
    let second = snapshot.gate_target.unwrap();
    assert!(
        run.decide_gate_at_async(&first, approve.clone())
            .await
            .is_err()
    );
    run.replay_node("second").unwrap();
    run.run_until_blocked().await.unwrap();
    let replay = run.snapshot().unwrap().gate_target.unwrap();
    assert_ne!(second, replay);
    assert!(
        run.decide_gate_at_async(&second, approve.clone())
            .await
            .is_err()
    );
    run.decide_gate_at_async(&replay, approve).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn patch_live_and_patch_and_approve_survive_reload() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(dir.path());
    let host = Rc::new(TestHost::default());
    let base = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: durable-patch\nentry: first\nnodes:\n  - {id: first, type: agent, role: scout, next: gate}\n  - {id: gate, type: human_gate, prompt: \"ok?\", next: tail}\n  - {id: tail, type: agent, role: builder}\n",
    )
    .unwrap();
    let run = WorkflowRun::new(
        base.clone(),
        "r1",
        Value::Null,
        vec![],
        store.clone(),
        host.clone(),
    )
    .unwrap();
    assert!(matches!(
        run.run_until_blocked().await.unwrap(),
        WorkflowStatus::AwaitingHuman(_)
    ));
    let rev = run
        .patch_live(&[GraphEdit::InsertAfter {
            after: "gate".into(),
            node: json!({"id": "audit", "type": "agent", "role": "reviewer"}),
        }])
        .unwrap();
    assert_eq!(rev, 2);
    // Reload from original base definition at revision 1: patched DAG + rev 2 must restore.
    let reloaded = WorkflowRun::new(
        base.clone(),
        "r1",
        Value::Null,
        vec![],
        store.clone(),
        host.clone(),
    )
    .unwrap();
    assert_eq!(reloaded.graph_revision(), 2);
    assert!(
        reloaded.definition().as_value()["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == "audit")
    );
    assert!(matches!(
        reloaded.run_until_blocked().await.unwrap(),
        WorkflowStatus::AwaitingHuman(_)
    ));
    reloaded
        .decide_gate(GateDecision::PatchAndApprove {
            edits: vec![GraphEdit::Remove {
                node_id: "tail".into(),
            }],
            output: Some(json!({"approved": true})),
        })
        .unwrap();
    let reloaded2 = WorkflowRun::new(base, "r1", Value::Null, vec![], store, host).unwrap();
    assert_eq!(reloaded2.graph_revision(), 3);
    assert!(matches!(
        reloaded2.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { outcome: Outcome::Passed, output } if output == json!({"role": "reviewer"})
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_token_propagates_to_command_host() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowCheckpointStore::new(dir.path());
    let host = Rc::new(TestHost::default());
    let def = WorkflowDefinition::from_yaml(
        "schema_version: 1\nid: cancel-wf\nentry: cmd\nnodes:\n  - {id: cmd, type: command, argv: [echo, hi]}\n",
    )
    .unwrap();
    let run = WorkflowRun::new(def, "r-cancel", Value::Null, vec![], store, host.clone()).unwrap();
    let token = CancellationToken::new();
    let trigger = token.clone();
    let (status, ()) = tokio::join!(run.run_until_blocked_with_cancel(&token), async move {
        tokio::task::yield_now().await;
        trigger.cancel();
    });
    assert!(host.saw_cancel.get());
    assert!(matches!(
        status.unwrap(),
        WorkflowStatus::Failed { node_id, message } if node_id == "cmd" && message.contains("cancelled")
    ));
}
