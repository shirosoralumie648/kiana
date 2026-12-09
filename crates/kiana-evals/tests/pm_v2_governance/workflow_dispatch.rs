use std::cell::Cell;
use std::rc::Rc;

use kiana_evals::work_pm_v2::workflow_dispatch::start_workflow_with_commands;
use kiana_session::work_pm_v2::host_authority::WorkflowCheckpointStore;
use kiana_session::work_pm_v2::{WorkActor, WorkStrategy, WorkWorkflowRequest};
use kiana_session::workflow::{CommandOutput, WorkflowDefinition, WorkflowStatus};
use serde_json::{Value, json};

use super::fixture;

#[tokio::test(flavor = "current_thread")]
async fn experimental_executor_runs_commands_on_the_governed_workflow() {
    let (temporary, project, _, _) = fixture(WorkStrategy::Standard);
    let request = |run_id: &str| {
        WorkWorkflowRequest {
        definition: WorkflowDefinition::from_yaml(
            "schema_version: 1\nid: command-work\nentry: check\nnodes:\n  - {id: check, type: command, argv: [check-contract]}\n",
        )
        .unwrap(),
        run_id: run_id.into(),
        inputs: Value::Null,
        checkpoints: WorkflowCheckpointStore::new(temporary.path().join("checkpoints")),
        packages: vec![],
    }
    };

    let product = project
        .start_workflow(WorkActor::MasterPm, request("without-executor"))
        .unwrap();
    assert!(matches!(
        product.run_until_blocked().await.unwrap(),
        WorkflowStatus::Failed { node_id, message }
            if node_id == "check" && message.contains("no Work command executor was authorized")
    ));

    let calls = Rc::new(Cell::new(0));
    let executor_calls = calls.clone();
    let experiment = start_workflow_with_commands(
        &project,
        WorkActor::MasterPm,
        request("with-executor"),
        move |invocation| {
            assert_eq!(invocation.argv, ["check-contract"]);
            executor_calls.set(executor_calls.get() + 1);
            Box::pin(async move {
                Ok(CommandOutput {
                    snapshot: invocation.snapshot,
                    stdout: "contract valid".into(),
                    stderr: String::new(),
                    exit_code: Some(0),
                    receipt: json!({"fixture": true}),
                })
            })
        },
    )
    .unwrap();
    assert!(matches!(
        experiment.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { output, .. } if output["stdout"] == "contract valid"
    ));
    assert_eq!(calls.get(), 1);
}
