use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_session::workflow::{
    AgentInvocation, CommandInvocation, CommandOutput, GateDecision, GraphEdit, NodePatch, Outcome,
    WorkflowDefinition, WorkflowHost, WorkflowRun, WorkflowStatus,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

const SIX_NODES: &str = r#"
schema_version: 1
id: release
entry: scout
inputs:
  type: object
  required: [snapshot, packages]
nodes:
  - id: scout
    type: agent
    role: scout
    inputs: {packages: "${inputs.packages}"}
    output_schema:
      type: object
      required: [packages]
    next: implement
  - id: implement
    type: fleet
    fan_out:
      items: "${incoming.packages}"
      as: package
      role: "${package.role}"
      model: "${package.model}"
      isolation: worktree
      inputs: {package: "${package}"}
    aggregate: all
    next: command
  - id: command
    type: command
    argv: [git, --version]
    snapshot: "${inputs.snapshot}"
    next: router
  - id: router
    type: router
    cases:
      - when: >-
          incoming.exit_code == 0 &&
          contains(incoming.stdout, "git version") &&
          length(nodes.implement.output) == 2
        next: gate
    default: {end: failed}
  - id: gate
    type: human_gate
    prompt: Confirm snapshot ${incoming.snapshot}.
    inputs:
      plan: "${nodes.scout.output}"
      check: "${incoming}"
    next: repair
  - id: repair
    type: loop
    max_iterations: 2
    body:
      - id: fix
        type: agent
        role: fixer
        inputs: {state: "${state}"}
        next: check
      - id: check
        type: command
        snapshot: "${incoming.snapshot}"
        argv: [check]
    until: state.exit_code == 0
    on_exhausted: failed
"#;

#[derive(Default)]
struct RecordingHost {
    agents: RefCell<Vec<AgentInvocation>>,
    commands: RefCell<Vec<CommandInvocation>>,
    reviews: Cell<usize>,
    repair_checks: Cell<usize>,
    cwd: PathBuf,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for RecordingHost {
    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.agents.borrow_mut().push(invocation.clone());
        match invocation.role.as_str() {
            "scout" => Ok(invocation.inputs),
            "builder" | "verifier" => Ok(invocation.inputs["package"].clone()),
            "reviewer" => {
                let times = self.reviews.get();
                self.reviews.set(times + 1);
                if times == 0 {
                    Err("manufactured review failure".into())
                } else {
                    Ok(invocation.inputs)
                }
            }
            "fixer" => Ok(json!({ "snapshot": invocation.inputs["state"]["snapshot"] })),
            role => Err(format!("unexpected role {role}")),
        }
    }

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String> {
        self.commands.borrow_mut().push(invocation.clone());
        if invocation.argv == ["git", "--version"] {
            return invocation.run_at(&self.cwd).await;
        }
        let check = self.repair_checks.get() + 1;
        self.repair_checks.set(check);
        Ok(CommandOutput {
            snapshot: invocation.snapshot,
            stdout: format!("repair check {check}"),
            stderr: String::new(),
            exit_code: Some(i32::from(check < 2)),
            receipt: json!({"check": check}),
        })
    }
}

fn inputs() -> Value {
    json!({
        "snapshot": "candidate-1",
        "packages": [
            { "role": "builder", "model": "test/large" },
            { "role": "verifier", "model": "test/compact" },
        ],
    })
}

fn reviewer() -> GraphEdit {
    GraphEdit::InsertAfter {
        after: "gate".to_owned(),
        node: json!({"id": "review", "type": "agent", "role": "reviewer"}),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn six_node_workflow_patches_at_gate_and_replays_from_cas() {
    tokio::task::LocalSet::new().run_until(async {
        let directory = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(directory.path().join("store"));
        let host = Rc::new(RecordingHost { cwd: directory.path().to_owned(), ..Default::default() });
        let definition = WorkflowDefinition::from_yaml(SIX_NODES).unwrap();
        assert_eq!(definition.as_value()["nodes"].as_array().unwrap().len(), 6);
        let scopes = vec!["crates/**".to_owned()];
        let run = WorkflowRun::new(definition, "release-123", inputs(), scopes.clone(), store.clone(), host.clone())
            .unwrap();
        let WorkflowStatus::AwaitingHuman(gate) = run.run_until_blocked().await.unwrap() else {
            panic!("expected a gate");
        };
        assert_eq!(gate.prompt, "Confirm snapshot candidate-1.");
        assert_eq!(gate.inputs["check"]["cost_usd"], 0);
        assert_eq!(gate.inputs["check"]["tokens"], 0);
        assert_eq!(gate.inputs["plan"]["packages"], inputs()["packages"]);

        assert_invalid_edits(&run);
        let revision = run.patch_live(&[
            reviewer(),
            GraphEdit::Update {
                node_id: "review".to_owned(),
                patch: NodePatch {
                    model: Some("test/strong".to_owned()),
                    thinking: Some("ultra".to_owned()),
                    prompt: Some("Review ${incoming.snapshot}".to_owned()),
                    write_scope: Some(vec!["crates/review/**".to_owned()]),
                },
            },
        ]).unwrap();
        assert_eq!(revision, 2);
        run.decide_gate(GateDecision::Approve { output: None }).unwrap();
        assert!(matches!(run.run_until_blocked().await.unwrap(),
            WorkflowStatus::Failed { node_id, message } if node_id == "review" && message.contains("manufactured")
        ));
        assert!(run.checkpoint("review").unwrap().is_none());
        let failed_status = run.status();
        let definition = run.definition();
        drop(run);
        let run = WorkflowRun::restore(
            definition, revision, "release-123", inputs(), scopes.clone(), store.clone(), host.clone(),
        ).unwrap();
        assert_eq!(run.status(), failed_status);
        assert_eq!(run.run_until_blocked().await.unwrap(), failed_status);
        let upstream = ["scout", "implement", "command", "router", "gate"];
        let hashes: Vec<_> = upstream.iter().map(|id| run.checkpoint(id).unwrap().unwrap().artifact_sha256).collect();
        run.replay_node("review").unwrap();
        assert!(matches!(run.run_until_blocked().await.unwrap(),
            WorkflowStatus::Finished { outcome: Outcome::Passed, output }
                if output["snapshot"] == "candidate-1" && output["exit_code"] == 0
        ));
        assert_replayed_only_review(&host);
        for (id, expected) in upstream.into_iter().zip(hashes) {
            assert_eq!(run.checkpoint(id).unwrap().unwrap().artifact_sha256, expected);
        }

        let restored = WorkflowRun::restore(
            run.definition(), revision, "release-123", inputs(), scopes, store, host.clone(),
        ).unwrap();
        assert_eq!(restored.run_until_blocked().await.unwrap(), run.status());
        assert_replayed_only_review(&host);
    }).await;
}

fn assert_invalid_edits(run: &WorkflowRun) {
    let mut cyclic = run.definition().as_value()["nodes"]
        .as_array()
        .unwrap()
        .clone();
    cyclic.last_mut().unwrap()["next"] = json!("scout");
    assert!(
        run.patch_live(&[GraphEdit::ReplaceGraph {
            entry: "scout".into(),
            nodes: cyclic,
        }])
        .unwrap_err()
        .to_string()
        .contains("cycle")
    );
    assert!(
        run.patch_live(&[
            reviewer(),
            GraphEdit::Update {
                node_id: "review".to_owned(),
                patch: NodePatch {
                    write_scope: Some(vec!["outside/**".to_owned()]),
                    ..Default::default()
                },
            },
        ])
        .unwrap_err()
        .to_string()
        .contains("authority")
    );
    let mut replaced = run.definition().as_value()["nodes"]
        .as_array()
        .unwrap()
        .clone();
    replaced.insert(
        0,
        json!({"id": "earlier", "type": "agent", "role": "scout", "next": "scout"}),
    );
    assert!(
        run.patch_live(&[GraphEdit::ReplaceGraph {
            entry: "earlier".into(),
            nodes: replaced,
        }])
        .unwrap_err()
        .to_string()
        .contains("entry")
    );
    assert_eq!(run.graph_revision(), 1);
    assert_eq!(
        run.definition().as_value()["nodes"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
}

fn assert_replayed_only_review(host: &RecordingHost) {
    let agents = host.agents.borrow();
    for role in ["scout", "builder", "verifier"] {
        assert_eq!(agents.iter().filter(|agent| agent.role == role).count(), 1);
    }
    let reviews: Vec<_> = agents
        .iter()
        .filter(|agent| agent.role == "reviewer")
        .collect();
    assert_eq!(reviews.len(), 2);
    assert!(reviews.iter().all(|agent| {
        agent.model.as_deref() == Some("test/strong")
            && agent.thinking.as_deref() == Some("ultra")
            && agent.prompt == "Review candidate-1"
            && agent.write_scope == ["crates/review/**"]
    }));
    let builds: Vec<_> = agents
        .iter()
        .filter(|agent| agent.role == "builder" || agent.role == "verifier")
        .collect();
    assert_eq!(builds[0].model.as_deref(), Some("test/large"));
    assert_eq!(builds[1].model.as_deref(), Some("test/compact"));
    assert_eq!(
        agents.iter().filter(|agent| agent.role == "fixer").count(),
        2
    );
    assert_eq!(
        host.commands
            .borrow()
            .iter()
            .filter(|command| command.argv == ["git", "--version"])
            .count(),
        1
    );
    assert_eq!(host.repair_checks.get(), 2);
}

#[test]
fn workflow_yaml_and_json_preserve_data_through_round_trip() {
    let anchored = r#"
---
schema_version: 1
id: anchored
entry: plan
schema: &candidate {type: object, required: [snapshot]}
nodes:
  - id: plan
    type: agent
    role: scout
    output_schema: *candidate
    next: approve
  - id: approve
    type: human_gate
    output_schema: *candidate
    prompt: >-
      Review this
      exact snapshot.
...
"#;
    let definition = WorkflowDefinition::from_yaml(anchored).unwrap();
    let document = definition.as_value();
    assert_eq!(document["nodes"][0]["output_schema"], document["schema"]);
    assert_eq!(
        document["nodes"][1]["prompt"],
        "Review this exact snapshot."
    );
    for yaml in [SIX_NODES, anchored] {
        let document = WorkflowDefinition::from_yaml(yaml).unwrap();
        let json = WorkflowDefinition::from_json(&document.to_json()).unwrap();
        let round_trip = WorkflowDefinition::from_yaml(&json.to_yaml()).unwrap();
        assert_eq!(document.as_value(), round_trip.as_value());
    }

    let large = WorkflowDefinition::from_json(
        r#"{"schema_version":1,"id":"sample","entry":"task","nodes":[{"id":"task","type":"agent","role":"scout"}],"annotation":18446744073709551615}"#,
    ).unwrap();
    let round_trip = WorkflowDefinition::from_yaml(&large.to_yaml()).unwrap();
    assert_eq!(round_trip.as_value()["annotation"], json!(u64::MAX));
}

struct PauseHost {
    started: Notify,
    release: Notify,
    invocations: RefCell<Vec<AgentInvocation>>,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for PauseHost {
    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        let first = self.invocations.borrow().is_empty();
        self.invocations.borrow_mut().push(invocation.clone());
        if first {
            self.started.notify_one();
            self.release.notified().await;
        }
        Ok(invocation.inputs)
    }

    async fn command(&self, _: CommandInvocation) -> Result<CommandOutput, String> {
        Err("test does not execute commands".to_owned())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn pause_drains_current_node_and_gate_can_return_then_patch_and_approve() {
    let directory = tempfile::tempdir().unwrap();
    let host = Rc::new(PauseHost {
        started: Notify::new(),
        release: Notify::new(),
        invocations: RefCell::default(),
    });
    let definition = WorkflowDefinition::from_yaml(
        r#"
schema_version: 1
id: approvals
entry: plan
nodes:
  - {id: plan, type: agent, role: scout, next: signoff}
  - {id: signoff, type: human_gate, next: build}
  - {id: build, type: agent, role: builder}
"#,
    )
    .unwrap();
    let run = WorkflowRun::new(
        definition,
        "pause",
        json!("initial"),
        Vec::new(),
        WorkflowCheckpointStore::new(directory.path()),
        host.clone(),
    )
    .unwrap();
    let (paused, ()) = tokio::join!(run.run_until_blocked(), async {
        host.started.notified().await;
        assert!(matches!(run.status(), WorkflowStatus::Running { node_id } if node_id == "plan"));
        run.pause_downstream();
        host.release.notify_one();
    });
    assert_eq!(paused.unwrap(), WorkflowStatus::Paused);
    assert!(run.checkpoint("plan").unwrap().is_some());
    assert!(run.checkpoint("signoff").unwrap().is_none());

    run.resume_downstream();
    assert!(matches!(
        run.run_until_blocked().await.unwrap(),
        WorkflowStatus::AwaitingHuman(_)
    ));
    run.decide_gate(GateDecision::ReturnTo {
        node_id: "plan".into(),
        comment: "recheck constraints".into(),
    })
    .unwrap();
    assert!(matches!(
        run.run_until_blocked().await.unwrap(),
        WorkflowStatus::AwaitingHuman(_)
    ));
    assert!(
        host.invocations.borrow()[1]
            .prompt
            .contains("recheck constraints")
    );

    run.decide_gate(GateDecision::PatchAndApprove {
        edits: vec![
            GraphEdit::InsertAfter {
                after: "signoff".into(),
                node: json!({ "id": "audit", "type": "agent", "role": "reviewer" }),
            },
            GraphEdit::Remove {
                node_id: "build".into(),
            },
        ],
        output: Some(json!({"approved": true})),
    })
    .unwrap();
    assert_eq!(run.graph_revision(), 2);
    assert!(matches!(run.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { outcome: Outcome::Passed, output } if output == json!({"approved": true})
    ));
    assert!(run.checkpoint("build").unwrap().is_none());
    assert_eq!(host.invocations.borrow()[2].role, "reviewer");
}

struct RetryHost {
    scouts: Cell<usize>,
    retry_started: Notify,
}

impl kiana_session::fleet::FleetExecutor for RetryHost {
    fn run(
        &self,
        context: kiana_session::fleet::FleetContext,
    ) -> futures::future::LocalBoxFuture<
        '_,
        Result<kiana_session::fleet::FleetRead, kiana_session::fleet::FleetError>,
    > {
        use kiana_session::fleet::{FleetError, FleetRead};

        Box::pin(async move {
            if context.configuration().role == "scout" {
                self.scouts.set(self.scouts.get() + 1);
                if self.scouts.get() == 1 {
                    return Err(FleetError::Invalid("retry this member".to_owned()));
                }
                self.retry_started.notify_one();
                std::future::pending().await
            } else {
                self.retry_started.notified().await;
                Ok(FleetRead {
                    output: Some(json!({"winner": "reviewer"})),
                    ..FleetRead::default()
                })
            }
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn first_pass_cancels_an_outstanding_fleet_retry() {
    use kiana_policy::PermissionMode;
    use kiana_session::fleet::{AgentStatus, Fleet, FleetAuthority, registry::RoleRegistry};
    use kiana_session::role_charter::RoleCharterAuthority;
    use kiana_session::subagent::{CanonicalToolId, ToolPermissionSet};
    use kiana_session::workflow::FleetWorkflowHost;

    tokio::task::LocalSet::new().run_until(async {
        let directory = tempfile::tempdir().unwrap();
        let fleet = Fleet::new(
            RoleRegistry::new(directory.path(), directory.path().join("roles"), true),
            directory.path(),
            FleetAuthority {
                issuer: "workflow-test".to_owned(), model: "test/model".to_owned(), thinking: "high".to_owned(),
                rules: RoleCharterAuthority {
                    tools: ToolPermissionSet::from_ids([CanonicalToolId::parse("read")]),
                    write_scope: Vec::new(), permission_mode: PermissionMode::ReadOnly,
                    max_turns: None, max_tokens: None, max_budget_usd: None,
                    verification_checks: Default::default(),
                },
            },
            Rc::new(RetryHost {scouts: Cell::new(0), retry_started: Notify::new()}),
        );
        let host = Rc::new(FleetWorkflowHost::new(
            fleet.clone(), None, |_| Err("command execution is not requested".into()),
        ));
        let definition = WorkflowDefinition::from_yaml(r#"
schema_version: 1
id: first-result
entry: gather
nodes:
  - id: gather
    type: fleet
    aggregate: first_pass
    fan_out:
      - {role: scout, retries: 1}
      - {role: reviewer}
"#).unwrap();
        let run = WorkflowRun::new(
            definition, "first-result", Value::Null, Vec::new(),
            WorkflowCheckpointStore::new(directory.path().join("cas")), host,
        ).unwrap();
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), run.run_until_blocked())
            .await.unwrap().unwrap();
        assert!(matches!(status, WorkflowStatus::Finished { outcome: Outcome::Passed, output } if output["winner"] == "reviewer"));
        let agents = fleet.list();
        assert_eq!(agents.len(), 3);
        assert_eq!(agents.iter().filter(|node| node.agent.status == AgentStatus::Cancelled).count(), 1);
        assert!(agents.iter().all(|node| node.agent.status.is_terminal()));
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn synthesizer_receives_all_fleet_results_in_declaration_order() {
    let directory = tempfile::tempdir().unwrap();
    let host = Rc::new(RecordingHost::default());
    let definition = WorkflowDefinition::from_yaml(
        r#"
schema_version: 1
id: summary
entry: gather
nodes:
  - id: gather
    type: fleet
    aggregate: synthesizer_agent
    fan_out:
      - {role: scout, inputs: {member: 1}}
      - {role: scout, inputs: {member: 2}}
    synthesizer_agent:
      role: scout
      inputs:
        members: "${incoming}"
        second: "${incoming.1.member}"
"#,
    )
    .unwrap();
    let run = WorkflowRun::new(
        definition,
        "summary",
        Value::Null,
        Vec::new(),
        WorkflowCheckpointStore::new(directory.path()),
        host.clone(),
    )
    .unwrap();
    let status = run.run_until_blocked().await.unwrap();
    assert!(
        matches!(status, WorkflowStatus::Finished { outcome: Outcome::Passed, output }
        if output == json!({"members": [{"member": 1}, {"member": 2}], "second": 2}))
    );
    assert_eq!(host.agents.borrow().len(), 3);
}

#[tokio::test(flavor = "current_thread")]
async fn loop_exhaustion_and_resolved_write_scope_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let host = Rc::new(RecordingHost::default());
    let store = WorkflowCheckpointStore::new(directory.path());
    let definition = WorkflowDefinition::from_yaml(
        r#"
schema_version: 1
id: bounded
entry: attempt
nodes:
  - id: attempt
    type: loop
    max_iterations: 1
    body:
      - {id: check, type: command, argv: [check]}
    until: state.exit_code == 0
    on_exhausted: failed
"#,
    )
    .unwrap();
    let run = WorkflowRun::new(
        definition,
        "exhausted",
        Value::Null,
        Vec::new(),
        store.clone(),
        host.clone(),
    )
    .unwrap();
    assert!(matches!(run.run_until_blocked().await.unwrap(),
        WorkflowStatus::Finished { outcome: Outcome::Failed, output } if output["exit_code"] == 1
    ));
    assert_eq!(host.repair_checks.get(), 1);

    let definition = WorkflowDefinition::from_yaml(
        r#"
schema_version: 1
id: authority
entry: plan
nodes:
  - {id: plan, type: agent, role: scout, next: build}
  - {id: build, type: agent, role: builder, write_scope: "${incoming.scope}"}
"#,
    )
    .unwrap();
    let run = WorkflowRun::new(
        definition,
        "denied",
        json!({"scope": ["outside/**"]}),
        vec!["crates/**".into()],
        store,
        host.clone(),
    )
    .unwrap();
    assert!(matches!(run.run_until_blocked().await.unwrap(),
        WorkflowStatus::Failed { node_id, message } if node_id == "build" && message.contains("authority")
    ));
    assert_eq!(host.agents.borrow().len(), 1);
}
