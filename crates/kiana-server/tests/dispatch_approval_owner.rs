//! Exercise the local approval discovery and owner query without a model.
use std::{fs, path::Path, time::Duration};

use kiana_config::{
    models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption},
    settings::SettingsManager,
};
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision};
use kiana_server::daemon::dispatch_approvals::{self, ApprovalPresence};
use kiana_session::{
    approval_broker::{ApprovalBinding, ApprovalOutcome, ApprovalRequestInput},
    personal_home::{
        self,
        portfolio::{self, approvals::ApprovalInbox},
    },
    sdk::{CreateAgentSessionOptions, create_agent_session},
    workspace_home::WorkspaceHome,
};
use serde_json::json;
use tokio::task::{JoinHandle, LocalSet};

fn running_ticket(root: &Path, ticket: &str, run: &str) {
    let path = personal_home::directory(root).join("portfolio.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let row = state["tickets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["id"] == ticket)
        .unwrap();
    row["state"] = json!("running");
    row["reservedRunId"] = json!(run);
    row["receipt"] = json!({"workId":1,"workUid":"fixture-work","runId":null,"lifecycle":"running","evidence":0,"phase":null});
    fs::write(path, kiana_json::stringify(&state)).unwrap();
}

fn request(
    session: &kiana_session::agent_session::AgentSession,
    run: &str,
    call: &str,
) -> JoinHandle<ApprovalOutcome> {
    let broker = session.approval_broker();
    let run = run.to_owned();
    let call = call.to_owned();
    tokio::task::spawn_local(async move {
        broker
            .request(
                ApprovalRequestInput {
                    binding: ApprovalBinding {
                        work_uid: Some("fixture-work".into()),
                        work_id: 1,
                        run_id: run,
                        profile_hash: None,
                    },
                    tool_call_id: call,
                    tool: "read".into(),
                    prompt: "Review file".into(),
                    reason: "Review".into(),
                    args: json!({"path":"fixture.txt"}),
                    resource_scope: json!({"paths":["fixture.txt"]}),
                    permission_mode: "default".into(),
                },
                None,
            )
            .await
    })
}

async fn cards(inbox: &ApprovalInbox, count: usize) -> Vec<WorkApproval> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cards = dispatch_approvals::pending(inbox).await;
            if cards.len() == count {
                return cards;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("owner did not publish approvals")
}

#[tokio::test]
async fn ticket_owner_queries_live_instances_through_inbox() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("http-daemon");
            let cwd = temp.path().join("project");
            fs::create_dir_all(&cwd).unwrap();
            let cwd = cwd.canonicalize().unwrap();
            let home = WorkspaceHome::prepare(&root, &cwd).unwrap();
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                models_path: ModelsPathOption::Disabled,
                allow_model_network: false,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_str().unwrap().into()),
                agent_dir: Some(temp.path().join("agent").to_str().unwrap().into()),
                model_runtime: Some(runtime),
                session_manager: Some(home.open(cwd.to_str().unwrap()).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(
                    serde_json::from_value(json!({"continuity":false})).unwrap(),
                )),
                memory_enabled_override: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            portfolio::link(&root, &cwd, "project").unwrap();
            let ticket = portfolio::enqueue(
                &root,
                "project",
                "Review fixture",
                vec!["file:fixture.txt exists".into()],
            )
            .unwrap();
            let run = format!("run-{}", uuid::Uuid::new_v4());
            running_ticket(&root, &ticket, &run);
            let inbox = ApprovalInbox::for_ticket(root.clone(), ticket.clone());
            let owner = dispatch_approvals::bind(&session, &ticket, None)
                .await
                .unwrap();
            let first = request(&session, &run, "first");
            let second = request(&session, &run, "second");
            let listed = cards(&inbox, 2).await;
            let a = listed[0].clone();
            let b = listed[1].clone();
            assert_ne!(a.request_id, b.request_id);
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &a).await,
                ApprovalPresence::Pending
            );
            let mut changed = a.clone();
            changed.summary.push('!');
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &changed).await,
                ApprovalPresence::NotPending
            );
            let mut missing_instance = a.clone();
            missing_instance.instance_id = None;
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &missing_instance).await,
                ApprovalPresence::Unknown
            );
            let (decision, query) = tokio::join!(
                dispatch_approvals::decide(&inbox, &a, WorkDecision::Once, None),
                dispatch_approvals::verify_pending(&inbox, &a)
            );
            decision.unwrap();
            assert!(matches!(
                query,
                ApprovalPresence::Pending | ApprovalPresence::NotPending
            ));
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &a).await,
                ApprovalPresence::NotPending
            );
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &b).await,
                ApprovalPresence::Pending
            );
            let old_port = inbox.endpoints()[0].port;
            let replacement = dispatch_approvals::bind(&session, &ticket, None)
                .await
                .unwrap();
            let third = request(&session, &run, "third");
            // Publication by a new owner must not be removed when the old owner exits.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if inbox
                        .endpoints()
                        .iter()
                        .any(|endpoint| endpoint.port != old_port)
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("replacement owner did not publish");
            drop(owner);
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &b).await,
                ApprovalPresence::Pending
            );
            let endpoint_path = personal_home::directory(&root)
                .join("approvals")
                .join(format!("{ticket}.json"));
            let endpoint_bytes = fs::read(&endpoint_path).unwrap();
            let mut broken: serde_json::Value = serde_json::from_slice(&endpoint_bytes).unwrap();
            let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            broken["port"] = json!(unused.local_addr().unwrap().port());
            fs::write(&endpoint_path, kiana_json::stringify(&broken)).unwrap();
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &b).await,
                ApprovalPresence::Unknown
            );
            fs::write(&endpoint_path, endpoint_bytes).unwrap();
            drop(unused);
            let mut expired = b.clone();
            expired.expires_at = 1;
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &expired).await,
                ApprovalPresence::NotPending
            );
            drop(replacement);
            assert_eq!(
                dispatch_approvals::verify_pending(&inbox, &b).await,
                ApprovalPresence::Unknown
            );
            first.abort();
            second.abort();
            third.abort();
        })
        .await;
}
