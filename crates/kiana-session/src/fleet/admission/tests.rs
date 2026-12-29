//! Native Fleet workflow retry coverage without a model transport.

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use crate::workflow::{FleetWorkflowHost, WorkflowDefinition, WorkflowRun, WorkflowStatus};

use super::*;

async fn session(root: &Path) -> crate::AgentSession {
    let cwd = root.to_str().unwrap();
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        refresh_on_create: Some(false),
        ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
            Default::default(),
        )))
    })
    .await
    .unwrap();
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(cwd.to_owned()),
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        no_tools: Some(NoTools::All),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

#[tokio::test(flavor = "current_thread")]
async fn native_workflow_retries_only_before_launch_under_admission_contention() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let session = session(temp.path()).await;
            let mut authority = session.work_engine().authority();
            // The worker terminates before model resolution or provider dispatch.
            authority.rules.max_turns = Some(0);
            let fleet = session.work_fleet(authority.clone());
            fleet.attach_durable(temp.path(), "workers").unwrap();
            let root = temp.path().to_owned();
            let host = Rc::new(FleetWorkflowHost::new(fleet.clone(), None, move |_| {
                Ok(root.clone())
            }));
            assert_eq!(host.preview_agent_retry("scout", None, &[]), Some(true));
            assert_eq!(host.preview_agent_retry("builder", None, &[]), Some(false));
            let definition = WorkflowDefinition::from_yaml(
                "schema_version: 1\nid: look\nentry: look\nnodes:\n  - {id: look, type: agent, role: scout, retries: 1, end: passed}\n",
            )
            .unwrap();
            let store = WorkflowCheckpointStore::new(temp.path().join("runs"));
            let open = |host: Rc<FleetWorkflowHost>| WorkflowRun::new(
                definition.clone(), "look-run", Value::Null, vec![], store.clone(), host,
            ).unwrap();
            let run = open(host.clone());

            let directory = temp.path().join("fleet").join("runs");
            fs::create_dir_all(&directory).unwrap();
            let manifest = hex::encode(Sha256::digest(b"workers"));
            let lock = OpenOptions::new().write(true).create_new(true)
                .open(directory.join(format!("{manifest}.lock"))).unwrap();
            lock.try_lock().unwrap();
            let (status, ()) = tokio::join!(biased; run.run_until_blocked(), async {
                assert!(fleet.0.durability.borrow().as_ref().unwrap().error.is_some());
                assert!(fleet.list().is_empty());
                drop(lock);
            });
            assert!(matches!(status.unwrap(), WorkflowStatus::Failed { message, .. }
                if !message.contains("external effects")));
            let activity = fleet.workflow_activity("look-run", None);
            assert_eq!(activity.total, 1);
            assert_eq!(activity.workers[0].status, AgentStatus::Failed);
            drop(run);
            drop(host);
            drop(fleet);
            let restored = session.work_fleet(authority);
            restored.attach_durable(temp.path(), "workers").unwrap();
            let root = temp.path().to_owned();
            let host = Rc::new(FleetWorkflowHost::new(restored.clone(), None, move |_| {
                Ok(root.clone())
            }));
            assert!(matches!(open(host).run_until_blocked().await.unwrap(), WorkflowStatus::Failed { .. }));
            assert_eq!(restored.workflow_activity("look-run", None).total, 1);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_output_retry_does_not_spend_the_same_allowance_twice() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let session = session(temp.path()).await;
            let mut authority = session.work_engine().authority();
            authority.rules.max_tokens = Some(5);
            let fleet = session.work_fleet(authority);
            let mut request = SpawnRequest::new("scout", "Return an object with the required key");
            request.workflow_output = Some(WorkflowOutputRetry {
                schema: json!({"type": "object", "required": ["ok"]}),
                remaining: 2,
            });
            let (role, prepared) = fleet.prepare(&request, true).unwrap();
            let entry = fleet
                .new_entry(request, role, prepared, IsolationMode::Shared)
                .unwrap();
            let context = FleetContext {
                generation: 0,
                cancel: CancellationToken::new(),
                fleet: Rc::downgrade(&fleet.0),
                entry: entry.clone(),
            };
            assert!(context.retry_workflow_output(Some(&json!("not json"))));
            assert!(!context.retry_workflow_output(Some(&json!({"ok": true}))));
            entry.state.borrow_mut().tokens = 5;
            assert!(!context.retry_workflow_output(Some(&Value::Null)));
            entry.state.borrow_mut().tokens = 4;
            assert!(context.retry_workflow_output(Some(&Value::Null)));
            assert!(!context.retry_workflow_output(Some(&Value::Null)));
            context.cancel_token().cancel();
            assert!(!context.retry_workflow_output(Some(&Value::Null)));
            session.dispose();
        })
        .await;
}
