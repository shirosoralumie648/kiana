use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use futures::future::LocalBoxFuture;
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_policy::PermissionMode;
use kiana_session::fleet::registry::RoleRegistry;
use kiana_session::fleet::{
    AgentId, AgentPatch, AgentStatus, AuditKind, CancelPolicy, ExecCell, Fleet, FleetAuthority,
    FleetContext, FleetError, FleetExecutor, FleetMessage, FleetProgress, FleetRead, FleetReceipt,
    HandoffSnapshot, MessageAnchor, MessageDeliveryState, MessageKind, PatchOutcome, SpawnRequest,
    TaskSpec,
};
use kiana_session::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterDeliverable, RoleCharterOverrides,
};
use kiana_session::subagent::{
    CanonicalToolId, IsolationMode, IsolationOptions, ToolPermissionSet,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::LocalSet;

#[derive(Debug)]
enum Observation {
    Config(AgentId, String, String),
    Message(FleetMessage),
    Handoff(Box<HandoffSnapshot>),
}

struct TestExecutor(UnboundedSender<Observation>);

impl FleetExecutor for TestExecutor {
    fn run(&self, context: FleetContext) -> LocalBoxFuture<'_, Result<FleetRead, FleetError>> {
        Box::pin(async move {
            if let Some(handoff) = context.handoff() {
                let content = fs::read_to_string(context.cwd().join("src/owned.txt"))?;
                assert_eq!(content, "isolated edit");
                self.0
                    .send(Observation::Handoff(Box::new(handoff)))
                    .unwrap();
                return Ok(FleetRead::default());
            }
            if context.task() == "edit" {
                fs::write(context.cwd().join("src/owned.txt"), "isolated edit")?;
            }
            context.report(FleetProgress {
                current_tool: Some("read".into()),
                added_tokens: 3,
                added_cost_usd: 0.01,
                read: Some(FleetRead {
                    receipt: Some(FleetReceipt {
                        conclusion: "Submitted".into(),
                        evidence_refs: vec!["src/owned.txt:1".into()],
                        version_anchor: Some("candidate".into()),
                        unknowns_and_risks: Vec::new(),
                    }),
                    latest_exec: Some(ExecCell {
                        tool: "read".into(),
                        summary: "Read candidate file".into(),
                        exit_code: Some(0),
                    }),
                    thinking_card: Some("Check scope before handoff".into()),
                    diff_summary: Some("1 file changed".into()),
                    output: Some(serde_json::json!({
                        "ready": true,
                        "charter": context.configuration().charter_prompt,
                    })),
                    ..FleetRead::default()
                }),
                ..FleetProgress::default()
            })?;
            let mut revision = 0;
            loop {
                if revision != context.revision() {
                    revision = context.revision();
                    let config = context.configuration();
                    self.0
                        .send(Observation::Config(
                            context.agent_id(),
                            config.model,
                            config.thinking,
                        ))
                        .unwrap();
                }
                tokio::select! {
                    _ = context.revision_changed(revision) => {},
                    message = context.next_message() => {
                        if let Some(message) = message {
                            self.0.send(Observation::Message(message)).unwrap();
                        }
                    }
                }
            }
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn maw_06_fan_out_steer_patch_handoff_cancel_and_shared_tasks() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            let lead = fleet
                .spawn(writer("lead", "coordinate", "src/**", None))
                .await
                .unwrap();
            assert_configuration(&mut observations, lead, "lead/model", "high").await;
            let agents = spawn_fan_out(&fleet, lead).await;
            collect_startups(&mut observations, &agents).await;

            let paths = assert_fleet_tree(&fleet, lead, &agents);
            let read = fleet.read(agents[0]).unwrap();
            assert!(
                read.output.unwrap()["charter"]
                    .as_str()
                    .unwrap()
                    .contains("Update the isolated fixture")
            );
            verify_tasks(&fleet, &agents);
            steer_and_patch(&fleet, &mut observations, agents[0]).await;

            let successor = fleet
                .handoff(agents[0], SpawnRequest::new("reviewer", "inspect handoff"))
                .await
                .unwrap();
            let Observation::Handoff(handoff) = next(&mut observations).await else {
                panic!("reviewer did not receive handoff context")
            };
            assert_eq!(handoff.predecessor, agents[0]);
            assert_eq!(handoff.task, "edit");
            assert!(handoff.worktree_head.is_some());
            assert!(handoff.file_versions["src/owned.txt"].starts_with("sha256:"));
            assert_eq!(handoff.context.receipt.unwrap().conclusion, "Submitted");
            assert_eq!(handoff.context.latest_exec.unwrap().tool, "read");
            assert_eq!(
                handoff.context.diff_summary.as_deref(),
                Some("1 file changed")
            );
            assert_eq!(
                fleet.inspect(agents[0]).unwrap().status,
                AgentStatus::HandedOff
            );
            assert_eq!(
                fleet.wait(successor).await.unwrap().worktree.as_deref(),
                Some(paths[0].as_path())
            );

            fleet
                .cancel(agents[1], CancelPolicy::Cleanup)
                .await
                .unwrap();
            fleet.cancel(agents[2], CancelPolicy::Retain).await.unwrap();
            assert_eq!(
                fleet.inspect(agents[1]).unwrap().status,
                AgentStatus::Cancelled
            );
            assert_eq!(
                fleet.inspect(agents[2]).unwrap().status,
                AgentStatus::Cancelled
            );
            assert!(!paths[1].exists());
            assert!(paths[2].exists());
            assert_eq!(
                fs::read_to_string(workspace.join("src/owned.txt")).unwrap(),
                "base"
            );
            assert_eq!(
                fs::read_to_string(paths[2].join("src/owned.txt")).unwrap(),
                "base"
            );
            assert!(
                fleet
                    .audit()
                    .iter()
                    .any(|event| event.kind == AuditKind::Handoff)
            );
            fleet
                .cancel(successor, CancelPolicy::Cleanup)
                .await
                .unwrap();
            fleet
                .cancel(agents[2], CancelPolicy::Cleanup)
                .await
                .unwrap();
            fleet.cancel(lead, CancelPolicy::Retain).await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_05_role_changes_apply_to_new_and_idle_fleet_agents() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            let id = fleet
                .spawn(SpawnRequest::new("lead", "coordinate"))
                .await
                .unwrap();
            assert_configuration(&mut observations, id, "lead/model", "high").await;
            fleet.pause(id).await.unwrap();
            write_role(&workspace, "lead", "reloaded/model", "xhigh");
            let role_path = workspace.join(".kiana/agents/lead.md");
            let role = fs::read_to_string(&role_path).unwrap();
            fs::write(
                role_path,
                role.replace("isolation: shared", "isolation: worktree"),
            )
            .unwrap();
            fleet.resume(id).unwrap();
            assert_configuration(&mut observations, id, "reloaded/model", "xhigh").await;
            assert_eq!(fleet.inspect(id).unwrap().agent_revision, 2);
            assert!(fleet.inspect(id).unwrap().worktree.is_some());
            let fresh = fleet
                .spawn(SpawnRequest::new("lead", "new work"))
                .await
                .unwrap();
            assert_configuration(&mut observations, fresh, "reloaded/model", "xhigh").await;
            fleet.pause(id).await.unwrap();
            fleet.set_workspace_trusted(false);
            assert!(matches!(fleet.resume(id), Err(FleetError::UnknownRole(_))));
            fleet.cancel(id, CancelPolicy::Cleanup).await.unwrap();
            fleet.cancel(fresh, CancelPolicy::Cleanup).await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_06_durable_pause_restores_mail_tasks_and_worktree() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            let durable = temp.path().join("durable");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            fleet.attach_durable(&durable, "maw-06").unwrap();
            let id = fleet
                .spawn(writer("builder", "edit", "src/**", None))
                .await
                .unwrap();
            assert_configuration(&mut observations, id, "root/model", "high").await;
            let worktree = fleet.inspect(id).unwrap().worktree.unwrap();
            fleet
                .tasks()
                .create(task("edit", &[], "src/owned.txt"))
                .unwrap();
            fleet.claim_task("edit", id).unwrap();
            fleet.pause(id).await.unwrap();
            let message_id = fleet.send(None, id, "keep working", Vec::new()).unwrap();
            let (reopened, mut restored) = new_fleet(temp.path(), &workspace);
            assert!(reopened.attach_durable(&durable, "maw-06").is_err());
            drop(fleet);

            reopened.attach_durable(&durable, "maw-06").unwrap();
            let recovered = reopened.inspect(id).unwrap();
            assert_eq!(recovered.status, AgentStatus::Paused);
            assert_eq!(recovered.worktree.as_deref(), Some(worktree.as_path()));
            assert_eq!(recovered.tokens, 3);
            assert_eq!(reopened.tasks().list()[0].owner, Some(id));
            reopened.resume(id).unwrap();
            assert_configuration(&mut restored, id, "root/model", "high").await;
            let Observation::Message(observed) = next(&mut restored).await else {
                panic!("saved fleet message did not survive recovery")
            };
            assert_eq!(observed.id, message_id);
            reopened.cancel(id, CancelPolicy::Cleanup).await.unwrap();
            assert!(!worktree.exists());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn maw_06_conflicting_batch_and_bounded_mailbox() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            let agents = fleet
                .spawn_many(vec![
                    writer("lead", "coordinate", "src/**", None),
                    writer("specialist", "inspect", "src/owned.txt", None),
                ])
                .await
                .unwrap();
            collect_startups(&mut observations, &agents).await;
            for &id in &agents {
                assert!(fleet.inspect(id).unwrap().worktree.is_some());
            }
            for hop in 1..=8 {
                let from = agents[(hop - 1) % 2];
                let to = agents[hop % 2];
                let id = fleet.send(Some(from), to, "forward", Vec::new()).unwrap();
                let Observation::Message(message) = next(&mut observations).await else {
                    panic!("peer did not receive its forwarded message")
                };
                assert_eq!(message.id, id);
                assert_eq!(usize::from(message.hop), hop);
            }
            assert!(matches!(
                fleet.send(Some(agents[0]), agents[1], "forward", Vec::new()),
                Err(FleetError::HopLimit),
            ));
            fleet.pause(agents[1]).await.unwrap();
            for _ in 0..32 {
                fleet.send(None, agents[1], "queue", Vec::new()).unwrap();
            }
            assert!(matches!(
                fleet.send(None, agents[1], "queue", Vec::new()),
                Err(FleetError::MailboxFull)
            ));
            for id in agents {
                fleet.cancel(id, CancelPolicy::Cleanup).await.unwrap();
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_message_delivery_reports_waiting_full_and_terminal() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            let lead = fleet
                .spawn(writer("lead", "coordinate", "src/**", None))
                .await
                .unwrap();
            assert_configuration(&mut observations, lead, "lead/model", "high").await;
            fleet.pause(lead).await.unwrap();

            let first = fleet.send_tracked(None, lead, "first", Vec::new()).unwrap();
            let second = fleet
                .steer_tracked(None, lead, "second", Vec::new())
                .unwrap();
            let third = fleet.send_tracked(None, lead, "third", Vec::new()).unwrap();
            assert_eq!(first.state, MessageDeliveryState::Queued);
            assert_eq!(first.kind, MessageKind::Send);
            assert_eq!(first.to, lead);
            assert_eq!(first.from, None);
            assert!(first.queued_at_ms.is_some());
            assert!(first.agent_queued_at_ms.is_none());
            assert!(first.sent_at_ms.is_none());
            assert!(first.request_turn.is_none());
            assert!(first.reply.is_none());
            assert_eq!(second.state, MessageDeliveryState::Queued);
            assert_eq!(second.kind, MessageKind::Steer);
            assert!(first.sequence < second.sequence);
            assert!(second.sequence < third.sequence);
            assert_eq!(
                fleet.message_delivery(first.message_id).unwrap().message_id,
                first.message_id
            );
            assert_eq!(fleet.message_deliveries(Some(lead)).len(), 3);
            let waiting = fleet.message_waiting(lead).unwrap();
            assert_eq!(
                (waiting.waiting, waiting.queued, waiting.agent_queued),
                (3, 3, 0)
            );
            assert_eq!(waiting.oldest_queued_at_ms, first.queued_at_ms);
            assert!(waiting.oldest_waiting_ms.is_some());

            for index in 0..29 {
                fleet
                    .send(None, lead, format!("queue {index}"), Vec::new())
                    .unwrap();
            }
            let full = fleet
                .send_tracked(None, lead, "overflow tracked", Vec::new())
                .unwrap();
            assert_eq!(full.state, MessageDeliveryState::MailboxFull);
            assert_eq!(full.kind, MessageKind::Send);
            assert!(full.queued_at_ms.is_none());
            assert!(full.agent_queued_at_ms.is_none());
            assert!(full.sent_at_ms.is_none());
            assert_eq!(
                fleet.message_delivery(full.message_id).unwrap().state,
                MessageDeliveryState::MailboxFull
            );
            let full_steer = fleet
                .steer_tracked(None, lead, "overflow steer", Vec::new())
                .unwrap();
            assert_eq!(full_steer.state, MessageDeliveryState::MailboxFull);
            assert_eq!(full_steer.kind, MessageKind::Steer);
            assert!(matches!(
                fleet.send(None, lead, "overflow legacy", Vec::new()),
                Err(FleetError::MailboxFull)
            ));
            assert!(matches!(
                fleet.steer(None, lead, "overflow legacy steer", Vec::new()),
                Err(FleetError::MailboxFull)
            ));
            assert_eq!(fleet.message_waiting(lead).unwrap().waiting, 32);
            assert_eq!(fleet.message_deliveries(Some(lead)).len(), 36);
            assert_eq!(fleet.message_deliveries(None).len(), 36);
            assert!(matches!(
                fleet.message_delivery(uuid::Uuid::new_v4()),
                Err(FleetError::Invalid(_))
            ));
            assert!(matches!(
                fleet.message_waiting(AgentId::new_v4()),
                Err(FleetError::UnknownAgent(_))
            ));

            fleet.cancel(lead, CancelPolicy::Cleanup).await.unwrap();
            for id in [first.message_id, second.message_id, third.message_id] {
                let status = fleet.message_delivery(id).unwrap();
                assert_eq!(status.state, MessageDeliveryState::AgentEnded);
                assert!(status.sent_at_ms.is_none());
                assert!(status.reply.is_none());
            }
            assert_eq!(
                fleet.message_delivery(full.message_id).unwrap().state,
                MessageDeliveryState::MailboxFull
            );
            let waiting = fleet.message_waiting(lead).unwrap();
            assert_eq!(
                (waiting.waiting, waiting.queued, waiting.agent_queued),
                (0, 0, 0)
            );
            assert!(waiting.oldest_queued_at_ms.is_none());
            assert!(waiting.oldest_waiting_ms.is_none());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_durable_restore_deduplicates_mail_and_keeps_order() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            let durable = temp.path().join("durable");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            fleet.attach_durable(&durable, "maw-delivery").unwrap();
            let id = fleet
                .spawn(writer("lead", "coordinate", "src/**", None))
                .await
                .unwrap();
            assert_configuration(&mut observations, id, "lead/model", "high").await;
            fleet.pause(id).await.unwrap();
            let ids: Vec<uuid::Uuid> = ["first", "second", "third"]
                .into_iter()
                .map(|text| {
                    fleet
                        .send_tracked(None, id, text, Vec::new())
                        .unwrap()
                        .message_id
                })
                .collect();

            let store = WorkflowCheckpointStore::new(durable.join("fleet"));
            let record = store.load("maw-delivery", "fleet-state").unwrap().unwrap();
            let mut artifact = record.artifact.clone();
            let duplicate = artifact["agents"][0]["mailbox"].as_array().unwrap()[1].clone();
            artifact["agents"][0]["mailbox"]
                .as_array_mut()
                .unwrap()
                .push(duplicate);
            store
                .save(
                    "maw-delivery",
                    "fleet-state",
                    record.graph_revision,
                    &artifact,
                )
                .unwrap();
            drop(fleet);

            let (reopened, mut restored) = new_fleet(temp.path(), &workspace);
            reopened.attach_durable(&durable, "maw-delivery").unwrap();
            assert_eq!(reopened.inspect(id).unwrap().status, AgentStatus::Paused);
            let deliveries = reopened.message_deliveries(Some(id));
            assert_eq!(deliveries.len(), 3);
            let restored_ids: Vec<_> = deliveries.iter().map(|status| status.message_id).collect();
            assert_eq!(restored_ids, ids);
            assert!(
                deliveries
                    .iter()
                    .all(|status| status.state == MessageDeliveryState::Queued)
            );
            let waiting = reopened.message_waiting(id).unwrap();
            assert_eq!(
                (waiting.waiting, waiting.queued, waiting.agent_queued),
                (3, 3, 0)
            );
            assert!(waiting.oldest_queued_at_ms.is_some());

            reopened.resume(id).unwrap();
            assert_configuration(&mut restored, id, "lead/model", "high").await;
            for expected in &ids {
                let Observation::Message(message) = next(&mut restored).await else {
                    panic!("restored message was not delivered")
                };
                assert_eq!(message.id, *expected);
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(100), restored.recv())
                    .await
                    .is_err()
            );
            reopened.cancel(id, CancelPolicy::Cleanup).await.unwrap();
            assert!(
                reopened
                    .message_deliveries(Some(id))
                    .iter()
                    .all(|status| status.state == MessageDeliveryState::AgentEnded)
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_v1_checkpoint_rebuilds_delivery_status_from_mailbox() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("repo");
            let durable = temp.path().join("durable");
            create_repo(&workspace);
            let (fleet, mut observations) = new_fleet(temp.path(), &workspace);
            fleet.attach_durable(&durable, "maw-v1").unwrap();
            let id = fleet
                .spawn(writer("lead", "coordinate", "src/**", None))
                .await
                .unwrap();
            assert_configuration(&mut observations, id, "lead/model", "high").await;
            fleet.pause(id).await.unwrap();
            let ids: Vec<uuid::Uuid> = ["alpha", "beta"]
                .into_iter()
                .map(|text| {
                    fleet
                        .send_tracked(None, id, text, Vec::new())
                        .unwrap()
                        .message_id
                })
                .collect();

            let store = WorkflowCheckpointStore::new(durable.join("fleet"));
            let record = store.load("maw-v1", "fleet-state").unwrap().unwrap();
            let mut artifact = record.artifact.clone();
            let object = artifact.as_object_mut().unwrap();
            object.insert("version".into(), serde_json::json!(1));
            object.remove("deliveries");
            store
                .save("maw-v1", "fleet-state", record.graph_revision, &artifact)
                .unwrap();
            drop(fleet);

            let (reopened, mut restored) = new_fleet(temp.path(), &workspace);
            reopened.attach_durable(&durable, "maw-v1").unwrap();
            let deliveries = reopened.message_deliveries(Some(id));
            assert_eq!(deliveries.len(), 2);
            let restored_ids: Vec<_> = deliveries.iter().map(|status| status.message_id).collect();
            assert_eq!(restored_ids, ids);
            assert!(
                deliveries
                    .iter()
                    .all(|status| status.state == MessageDeliveryState::Queued
                        && status.queued_at_ms.is_some())
            );
            let waiting = reopened.message_waiting(id).unwrap();
            assert_eq!(
                (waiting.waiting, waiting.queued, waiting.agent_queued),
                (2, 2, 0)
            );
            assert!(waiting.oldest_queued_at_ms.is_some());

            reopened.resume(id).unwrap();
            assert_configuration(&mut restored, id, "lead/model", "high").await;
            for expected in &ids {
                let Observation::Message(message) = next(&mut restored).await else {
                    panic!("v1 mailbox message was not delivered")
                };
                assert_eq!(message.id, *expected);
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(100), restored.recv())
                    .await
                    .is_err()
            );
            reopened.cancel(id, CancelPolicy::Cleanup).await.unwrap();
        })
        .await;
}

fn new_fleet(root: &Path, workspace: &Path) -> (Fleet, UnboundedReceiver<Observation>) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    write_role(workspace, "lead", "lead/model", "high");
    write_role(workspace, "specialist", "specialist/model", "medium");
    let authority = FleetAuthority {
        issuer: "test-lead".into(),
        model: "root/model".into(),
        thinking: "high".into(),
        rules: RoleCharterAuthority {
            tools: ToolPermissionSet::from_ids(
                [
                    "read",
                    "grep",
                    "find",
                    "ls",
                    "edit",
                    "write",
                    "apply_patch",
                    "bash",
                ]
                .into_iter()
                .map(CanonicalToolId::parse),
            ),
            write_scope: vec!["src/**".into()],
            permission_mode: PermissionMode::Workspace,
            max_turns: Some(10),
            max_tokens: Some(1000),
            max_budget_usd: Some(2.0),
            verification_checks: BTreeSet::new(),
        },
    };
    let fleet = Fleet::with_options(
        RoleRegistry::new(workspace, root.join("user-agents"), true),
        workspace,
        authority,
        Rc::new(TestExecutor(sender)),
        IsolationOptions {
            state_dir: Some(root.join("isolation")),
            ..IsolationOptions::default()
        },
    );
    (fleet, receiver)
}

fn write_role(root: &Path, role: &str, model: &str, thinking: &str) {
    let dir = root.join(".kiana/agents");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{role}.md")), format!(
        "---\nid: {role}\nmodel: {model}\nthinking: {thinking}\nisolation: shared\npermission_mode: workspace\ntools: [read, grep, find, ls, edit, write, apply_patch, bash]\n---\nRun the assigned scoped task.\n"
    )).unwrap();
}

async fn spawn_fan_out(fleet: &Fleet, lead: AgentId) -> Vec<AgentId> {
    let mut builder = writer("builder", "edit", "src/**", Some(lead));
    builder.overrides.model = Some("builder/model".into());
    builder.charter = Some(builder_charter(lead));
    let mut scout = SpawnRequest::new("scout", "inspect");
    scout.parent_id = Some(lead);
    scout.isolation = Some(IsolationMode::Worktree);
    scout.overrides.model = Some("scout/model".into());
    let specialist = writer("specialist", "inspect", "src/**", Some(lead));
    fleet
        .spawn_many(vec![builder, scout, specialist])
        .await
        .unwrap()
}

fn builder_charter(lead: AgentId) -> RoleCharter {
    RoleCharter {
        charter_id: "af-s2-build".into(),
        issued_by: lead.to_string(),
        base_template: "builder".into(),
        domain_expertise: "Rust integration".into(),
        mission: "Update the isolated fixture".into(),
        project_standards: Vec::new(),
        watch_outs: Vec::new(),
        frozen_interfaces: Vec::new(),
        deliverable_and_checks: RoleCharterDeliverable::default(),
        overrides: RoleCharterOverrides {
            tools: Some(vec!["read".into(), "write".into()]),
            max_tokens: Some(900),
            ..RoleCharterOverrides::default()
        },
    }
}

fn writer(role: &str, task: &str, scope: &str, parent_id: Option<AgentId>) -> SpawnRequest {
    let mut request = SpawnRequest::new(role, task);
    request.parent_id = parent_id;
    request.overrides.write_scope = Some(vec![scope.into()]);
    request
}

fn assert_fleet_tree(fleet: &Fleet, lead: AgentId, ids: &[AgentId]) -> Vec<std::path::PathBuf> {
    let roots = fleet.list();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].agent.agent_id, lead);
    assert_eq!(roots[0].children.len(), 3);
    let paths = ids
        .iter()
        .map(|&id| {
            let node = fleet.inspect(id).unwrap();
            assert_eq!(node.parent_id, Some(lead));
            assert_eq!(node.status, AgentStatus::Running);
            assert_eq!(node.tokens, 3);
            assert_eq!(node.current_tool.as_deref(), Some("read"));
            assert_eq!(node.cost_usd, 0.01);
            node.worktree.unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(paths.iter().collect::<BTreeSet<_>>().len(), 3);
    assert_eq!(fleet.inspect(ids[0]).unwrap().model, "builder/model");
    assert_eq!(fleet.inspect(ids[1]).unwrap().model, "scout/model");
    assert_eq!(fleet.inspect(ids[2]).unwrap().model, "specialist/model");
    assert_eq!(fleet.inspect(ids[2]).unwrap().effective_thinking, "medium");
    paths
}

fn verify_tasks(fleet: &Fleet, agents: &[AgentId]) {
    let board = fleet.tasks();
    board.create(task("write", &[], "src/owned.txt")).unwrap();
    board.create(task("overlap", &[], "src/**")).unwrap();
    board
        .create(task("dependent", &["write"], "src/owned.txt"))
        .unwrap();
    assert!(
        board
            .update(task("write", &["dependent"], "src/owned.txt"))
            .is_err()
    );
    assert!(fleet.claim_task("dependent", agents[0]).is_err());
    assert!(fleet.claim_task("write", agents[1]).is_err());
    board.claim("write", agents[0]).unwrap();
    assert!(fleet.claim_task("write", agents[2]).is_err());
    assert!(fleet.claim_task("overlap", agents[2]).is_err());
    board
        .update_note("write", agents[0], "editing".into())
        .unwrap();
    board.complete("write", agents[0], "ready".into()).unwrap();
    fleet.claim_task("dependent", agents[2]).unwrap();
    assert!(
        board
            .list()
            .iter()
            .any(|task| task.completed && task.note.as_deref() == Some("ready"))
    );
}

fn task(id: &str, depends_on: &[&str], scope: &str) -> TaskSpec {
    TaskSpec {
        id: id.into(),
        description: "Scoped task".into(),
        depends_on: depends_on.iter().map(|id| (*id).into()).collect(),
        write_scope: vec![scope.into()],
    }
}

async fn steer_and_patch(
    fleet: &Fleet,
    receiver: &mut UnboundedReceiver<Observation>,
    id: AgentId,
) {
    let anchor = MessageAnchor {
        path: "src/owned.txt".into(),
        line: 1,
    };
    let message = fleet
        .steer(None, id, "check line one", vec![anchor.clone()])
        .unwrap();
    let Observation::Message(observed) = next(receiver).await else {
        panic!("steer message did not reach active executor")
    };
    assert_eq!(observed.id, message);
    assert_eq!(observed.anchors, [anchor]);
    assert!(
        fleet
            .audit()
            .iter()
            .any(|event| event.message.as_ref() == Some(&observed))
    );
    let patch = AgentPatch {
        model: Some("switched/model".into()),
        thinking: Some("ultra".into()),
        write_scope: Some(vec!["src/owned.txt".into()]),
        additional_constraints: vec!["Be concise".into()],
        ..AgentPatch::default()
    };
    assert_eq!(fleet.patch(id, patch).unwrap(), PatchOutcome::Applied(2));
    assert_configuration(receiver, id, "switched/model", "ultra").await;
    let patch = AgentPatch {
        write_scope: Some(vec!["src/**".into()]),
        ..AgentPatch::default()
    };
    let PatchOutcome::NeedsApproval(approval) = fleet.patch(id, patch.clone()).unwrap() else {
        panic!("widened scope bypassed approval")
    };
    assert!(fleet.inspect(id).unwrap().needs_approval);
    assert_eq!(fleet.inspect(id).unwrap().agent_revision, 2);
    assert_eq!(fleet.resolve_patch(id, approval, false).unwrap(), None);
    assert!(!fleet.inspect(id).unwrap().needs_approval);
    let PatchOutcome::NeedsApproval(approval) = fleet.patch(id, patch).unwrap() else {
        panic!("widened scope bypassed approval")
    };
    assert_eq!(fleet.resolve_patch(id, approval, true).unwrap(), Some(3));
    assert_configuration(receiver, id, "switched/model", "ultra").await;
    let outside = AgentPatch {
        write_scope: Some(vec!["**".into()]),
        ..AgentPatch::default()
    };
    assert!(matches!(
        fleet.patch(id, outside),
        Err(FleetError::Permission(_))
    ));
}

async fn collect_startups(receiver: &mut UnboundedReceiver<Observation>, ids: &[AgentId]) {
    let mut observed = BTreeSet::new();
    for _ in ids {
        let Observation::Config(id, _, _) = next(receiver).await else {
            panic!("an agent did not start")
        };
        observed.insert(id);
    }
    assert_eq!(observed, ids.iter().copied().collect());
}

async fn assert_configuration(
    receiver: &mut UnboundedReceiver<Observation>,
    id: AgentId,
    model: &str,
    thinking: &str,
) {
    let Observation::Config(agent, model_value, thinking_value) = next(receiver).await else {
        panic!("agent did not observe new configuration")
    };
    assert_eq!(
        (agent, model_value.as_str(), thinking_value.as_str()),
        (id, model, thinking)
    );
}

async fn next(receiver: &mut UnboundedReceiver<Observation>) -> Observation {
    tokio::time::timeout(std::time::Duration::from_secs(5), receiver.recv())
        .await
        .expect("executor observation timed out")
        .expect("executor closed")
}

fn create_repo(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/owned.txt"), "base").unwrap();
    for args in [
        &["init", "-q"][..],
        &["add", "src/owned.txt"],
        &[
            "-c",
            "user.name=Fleet Test",
            "-c",
            "user.email=fleet@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
