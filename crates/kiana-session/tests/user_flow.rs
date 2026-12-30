//! `/flow` 的端到端验收：未信任拒绝、人工确认、失败后继续、跨会话可见、停止与示例流程。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{ExternalPermissionFuture, ExternalPermissionHandler};
use kiana_session::panel_commands::{execute_headless, execute_headless_with_cancel};
use kiana_session::workflow::{
    AgentInvocation, CommandInvocation, CommandOutput, GateDecision, Outcome, WorkflowDefinition,
    WorkflowHost, WorkflowRun, WorkflowStatus,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common;

fn write_workflow(harness: &common::Harness, name: &str, yaml: &str) {
    let directory = harness.temp_dir.path().join(".kiana/workflows");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(format!("{name}.yaml")), yaml).unwrap();
}

async fn flow(harness: &common::Harness, text: &str) -> Result<String, String> {
    execute_headless(&harness.session, text)
        .await
        .expect("flow is a panel command")
}

fn run_ids(harness: &common::Harness) -> Vec<String> {
    harness.session.work_engine().workflow_runs().unwrap()
}

struct FixtureApprover {
    commands: Vec<String>,
    requested: Mutex<Vec<String>>,
}

impl ExternalPermissionHandler for FixtureApprover {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        let command = request.input["command"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.requested.lock().unwrap().push(command.clone());
        let allowed = request.tool_name == "bash" && self.commands.contains(&command);
        Box::pin(async move {
            Ok(if allowed {
                PermissionPromptOutcome::Allow {
                    updated_input: None,
                    updated_permissions: Vec::new(),
                    tool_use_id: request.tool_use_id,
                }
            } else {
                PermissionPromptOutcome::Deny {
                    message: "unexpected fixture command".into(),
                    interrupt: false,
                    tool_use_id: request.tool_use_id,
                }
            })
        })
    }
}

fn ask_for_bash(harness: &common::Harness) {
    harness.session.set_permission_mode(PermissionMode::Default);
    harness
        .session
        .set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Ask)]);
}

fn approve_fixture_commands(harness: &common::Harness, scripts: &[&str]) -> Arc<FixtureApprover> {
    ask_for_bash(harness);
    let approver = Arc::new(FixtureApprover {
        commands: scripts
            .iter()
            .map(|script| format!("command -- 'sh' '-c' '{}'", script))
            .collect(),
        requested: Mutex::new(Vec::new()),
    });
    harness
        .session
        .set_external_permission_handler(Some(approver.clone()));
    approver
}

#[tokio::test]
async fn untrusted_project_refuses_flow_run_and_commands_do_not_run() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(
            &harness,
            "touch",
            r#"
schema_version: 1
id: touch
entry: touch
nodes:
  - id: touch
    type: command
    argv: [sh, -c, "echo ran > touched.txt"]
    end: passed
"#,
        );
        harness.settings_manager.set_project_trusted(false);

        let error = flow(&harness, "/flow run touch").await.unwrap_err();
        assert!(error.contains("未信任"), "{error}");
        let error = flow(&harness, "/flow run --yes touch").await.unwrap_err();
        assert!(error.contains("未信任"), "{error}");
        assert!(!harness.temp_dir.path().join("touched.txt").exists());
        assert!(run_ids(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

const GATE_FLOW: &str = r#"
schema_version: 1
id: gated
entry: draft
nodes:
  - id: draft
    type: agent
    role: writer
    prompt: 写一版
    next: review
  - id: review
    type: human_gate
    prompt: 请确认草稿
    next: publish
  - id: publish
    type: agent
    role: publisher
    prompt: 发布
    end: passed
"#;

struct GateHost {
    agents: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for GateHost {
    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.agents.borrow_mut().push(invocation.role);
        Ok(json!({"ok": true}))
    }

    async fn command(&self, _invocation: CommandInvocation) -> Result<CommandOutput, String> {
        Err("unexpected command".into())
    }
}

#[tokio::test]
async fn human_gate_blocks_without_auto_approval_under_a_fake_host() {
    common::run(async {
        let directory = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(directory.path().join("store"));
        let host = Rc::new(GateHost {
            agents: RefCell::new(Vec::new()),
        });
        let definition = WorkflowDefinition::from_yaml(GATE_FLOW).unwrap();
        let run = WorkflowRun::new(
            definition,
            "gated-1",
            json!({}),
            Vec::new(),
            store,
            host.clone(),
        )
        .unwrap();
        let status = run.run_until_blocked().await.unwrap();
        assert!(
            matches!(&status, WorkflowStatus::AwaitingHuman(gate) if gate.node_id == "review" && gate.prompt == "请确认草稿"),
            "{status:?}"
        );
        assert_eq!(host.agents.borrow().as_slice(), ["writer".to_string()]);
        for _ in 0..3 {
            let status = run.run_until_blocked().await.unwrap();
            assert!(matches!(status, WorkflowStatus::AwaitingHuman(_)), "{status:?}");
        }
        assert_eq!(host.agents.borrow().len(), 1, "gate 前不能自动批准或继续");
        run.decide_gate(GateDecision::Approve { output: None }).unwrap();
        let status = run.run_until_blocked().await.unwrap();
        assert!(
            matches!(status, WorkflowStatus::Finished { outcome: Outcome::Passed, .. }),
            "{status:?}"
        );
        assert_eq!(host.agents.borrow().len(), 2);
    })
    .await;
}

const CHAIN_FLOW: &str = r#"
schema_version: 1
id: chain
entry: step1
nodes:
  - {id: step1, type: agent, role: worker, prompt: step1, next: step2}
  - {id: step2, type: agent, role: worker, prompt: step2, next: step3}
  - {id: step3, type: agent, role: worker, prompt: step3, next: step4}
  - {id: step4, type: agent, role: worker, prompt: step4, next: step5}
  - {id: step5, type: agent, role: worker, prompt: step5, end: passed}
"#;

#[derive(Default)]
struct CountingHost {
    prompts: RefCell<Vec<String>>,
    fail_prompt: RefCell<Option<String>>,
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for CountingHost {
    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.prompts.borrow_mut().push(invocation.prompt.clone());
        if self.fail_prompt.borrow().as_deref() == Some(invocation.prompt.as_str()) {
            return Err("node failed on purpose".into());
        }
        Ok(json!({"ok": true}))
    }

    async fn command(&self, _invocation: CommandInvocation) -> Result<CommandOutput, String> {
        Err("unexpected command".into())
    }
}

#[tokio::test]
async fn replay_after_failure_only_reruns_the_failed_node_and_downstream() {
    common::run(async {
        let directory = tempfile::tempdir().unwrap();
        let store = WorkflowCheckpointStore::new(directory.path().join("store"));
        let host = Rc::new(CountingHost::default());
        *host.fail_prompt.borrow_mut() = Some("step4".to_string());
        let definition = WorkflowDefinition::from_yaml(CHAIN_FLOW).unwrap();
        let run = WorkflowRun::new(
            definition,
            "chain-1",
            json!({}),
            Vec::new(),
            store,
            host.clone(),
        )
        .unwrap();
        let status = run.run_until_blocked().await.unwrap();
        assert!(
            matches!(&status, WorkflowStatus::Failed { node_id, message } if node_id == "step4" && message.contains("node failed on purpose")),
            "{status:?}"
        );
        let count = |prompt: &str| {
            host.prompts
                .borrow()
                .iter()
                .filter(|seen| seen.as_str() == prompt)
                .count()
        };
        assert_eq!(
            (count("step1"), count("step2"), count("step3"), count("step4"), count("step5")),
            (1, 1, 1, 1, 0)
        );
        *host.fail_prompt.borrow_mut() = None;
        run.replay_node_async("step4").await.unwrap();
        let status = run.run_until_blocked().await.unwrap();
        assert!(
            matches!(status, WorkflowStatus::Finished { outcome: Outcome::Passed, .. }),
            "{status:?}"
        );
        assert_eq!(
            (count("step1"), count("step2"), count("step3"), count("step4"), count("step5")),
            (1, 1, 1, 2, 1)
        );
    })
    .await;
}

const RESUMABLE_FLOW: &str = r#"
schema_version: 1
id: resumable
entry: step1
nodes:
  - id: step1
    type: command
    argv: [sh, -c, "echo 1 >> counts.txt"]
    next: step2
  - id: step2
    type: command
    argv: [sh, -c, "echo 2 >> counts.txt"]
    next: step3
  - id: step3
    type: command
    argv: [sh, -c, "echo 3 >> counts.txt"]
    next: step4
  - id: step4
    type: command
    argv: [sh, -c, "if [ -f ok ]; then echo 4 >> counts.txt; else sleep 5; fi"]
    timeout_ms: 200
    next: step5
  - id: step5
    type: command
    argv: [sh, -c, "echo 5 >> counts.txt"]
    end: passed
"#;

#[tokio::test]
async fn flow_resume_requires_explicit_retry_for_a_possibly_dispatched_node() {
    check_explicit_retry("zh-CN", "可能已产生外部影响，请核对后再显式重跑").await;
}

#[tokio::test]
async fn flow_resume_requires_explicit_retry_in_english() {
    check_explicit_retry(
        "en",
        "may have caused external effects; reconcile before explicit replay",
    )
    .await;
}

async fn check_explicit_retry(locale: &str, guidance: &str) {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            settings: Some(common::settings_from_json(
                json!({"ui": {"locale": locale}}),
            )),
            ..Default::default()
        })
        .await;
        let approver = approve_fixture_commands(
            &harness,
            &[
                "echo 1 >> counts.txt",
                "echo 2 >> counts.txt",
                "echo 3 >> counts.txt",
                "if [ -f ok ]; then echo 4 >> counts.txt; else sleep 5; fi",
                "echo 5 >> counts.txt",
            ],
        );
        let root = harness.temp_dir.path().canonicalize().unwrap();
        write_workflow(&harness, "resumable", RESUMABLE_FLOW);

        let first = flow(&harness, "/flow run --yes resumable").await.unwrap();
        assert!(first.contains("在节点 step4 失败"), "{first}");
        assert!(
            first.contains("execution timed out after 200 ms"),
            "{first}"
        );
        let runs = run_ids(&harness);
        assert_eq!(runs.len(), 1);
        let run_id = runs[0].clone();
        assert!(
            first.contains(&format!("核对结果：/flow resume {run_id}\n")),
            "{first}"
        );
        assert!(first.contains(guidance), "{first}");
        assert!(
            first.contains(&format!("确认需要重新执行：/flow resume {run_id} --retry")),
            "{first}"
        );
        assert_eq!(approver.requested.lock().unwrap().len(), 4);
        assert_eq!(
            std::fs::read_to_string(root.join("counts.txt")).unwrap(),
            "1\n2\n3\n"
        );

        std::fs::write(root.join("ok"), "ready").unwrap();
        let blocked = flow(&harness, &format!("/flow resume {run_id}"))
            .await
            .unwrap();
        assert!(blocked.contains(guidance), "{blocked}");
        assert_eq!(blocked, first, "resume must preserve the failed operation");
        assert!(matches!(
            harness.session.work_engine().workflow_status(&run_id).unwrap(),
            WorkflowStatus::Failed { node_id, .. } if node_id == "step4"
        ));
        assert_eq!(approver.requested.lock().unwrap().len(), 4);
        assert_eq!(
            std::fs::read_to_string(root.join("counts.txt")).unwrap(),
            "1\n2\n3\n"
        );
        let resumed = flow(&harness, &format!("/flow resume {run_id} --retry"))
            .await
            .unwrap();
        assert!(resumed.contains("已结束"), "{resumed}");
        assert!(resumed.contains("通过"), "{resumed}");
        assert_eq!(
            std::fs::read_to_string(root.join("counts.txt")).unwrap(),
            "1\n2\n3\n4\n5\n"
        );
        assert_eq!(approver.requested.lock().unwrap().len(), 6);
        assert!(matches!(
            harness
                .session
                .work_engine()
                .workflow_status(&run_id)
                .unwrap(),
            WorkflowStatus::Finished {
                outcome: Outcome::Passed,
                ..
            }
        ));
        harness.cleanup();
    })
    .await;
}

const REOPEN_FLOW: &str = r#"
schema_version: 1
id: reopen
entry: gate
nodes:
  - id: gate
    type: human_gate
    prompt: 请确认继续
    next: work
  - id: work
    type: command
    argv: [sh, -c, "echo worked >> worked.txt"]
    end: passed
"#;

#[tokio::test]
async fn another_session_in_the_same_project_sees_and_approves_the_gate() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(&harness, "reopen", REOPEN_FLOW);
        let first = flow(&harness, "/flow run --yes reopen").await.unwrap();
        assert!(first.contains("停在人工确认"), "{first}");
        assert!(first.contains("节点 gate"), "{first}");
        assert!(first.contains("确认：请确认继续"), "{first}");
        let runs = run_ids(&harness);
        assert_eq!(runs.len(), 1);
        let run_id = runs[0].clone();
        let first_session = harness.session.session_id();

        harness.cleanup();
        let temp_dir = harness.temp_dir;
        let harness = common::create_harness(common::HarnessOptions {
            temp_dir: Some(temp_dir),
            ..Default::default()
        })
        .await;
        let approver = approve_fixture_commands(&harness, &["echo worked >> worked.txt"]);
        assert_ne!(harness.session.session_id(), first_session);

        let listed = flow(&harness, "/flow status").await.unwrap();
        assert!(listed.contains(&run_id), "{listed}");
        assert!(listed.contains("reopen"), "{listed}");
        assert!(listed.contains("等人工确认 · gate"), "{listed}");
        let detail = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(detail.contains("[>] gate · human_gate"), "{detail}");
        assert!(detail.contains("确认：请确认继续"), "{detail}");
        assert!(
            detail.contains(&format!("/flow approve {run_id}")),
            "{detail}"
        );

        let approved = flow(&harness, &format!("/flow approve {run_id}"))
            .await
            .unwrap();
        assert!(approved.contains("已结束"), "{approved}");
        assert!(approved.contains("通过"), "{approved}");
        assert_eq!(
            std::fs::read_to_string(harness.temp_dir.path().join("worked.txt")).unwrap(),
            "worked\n"
        );
        assert_eq!(approver.requested.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}

const REOPEN_FAIL_FLOW: &str = r#"
schema_version: 1
id: reopenfail
entry: step1
nodes:
  - id: step1
    type: command
    argv: [sh, -c, "echo 1 >> failcounts.txt"]
    next: step2
  - id: step2
    type: command
    argv: [sh, -c, "if [ -f ready ]; then echo 2 >> failcounts.txt; else sleep 5; fi"]
    timeout_ms: 200
    end: passed
"#;

#[tokio::test]
async fn another_session_in_the_same_project_resumes_a_failed_run() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let scripts = [
            "echo 1 >> failcounts.txt",
            "if [ -f ready ]; then echo 2 >> failcounts.txt; else sleep 5; fi",
        ];
        let first_approver = approve_fixture_commands(&harness, &scripts);
        write_workflow(&harness, "reopenfail", REOPEN_FAIL_FLOW);
        let first = flow(&harness, "/flow run --yes reopenfail").await.unwrap();
        assert!(first.contains("在节点 step2 失败"), "{first}");
        let runs = run_ids(&harness);
        assert_eq!(runs.len(), 1);
        let run_id = runs[0].clone();
        let first_session = harness.session.session_id();
        assert_eq!(first_approver.requested.lock().unwrap().len(), 2);

        harness.cleanup();
        let temp_dir = harness.temp_dir;
        let harness = common::create_harness(common::HarnessOptions {
            temp_dir: Some(temp_dir),
            ..Default::default()
        })
        .await;
        let second_approver = approve_fixture_commands(&harness, &scripts);
        assert_ne!(harness.session.session_id(), first_session);
        let root = harness.temp_dir.path().canonicalize().unwrap();

        let detail = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(detail.contains("在节点 step2 失败"), "{detail}");
        assert!(
            detail.contains(&format!("/flow resume {run_id}")),
            "{detail}"
        );

        std::fs::write(root.join("ready"), "yes").unwrap();
        write_workflow(
            &harness,
            "reopenfail",
            &REOPEN_FAIL_FLOW.replace("failcounts.txt", "edited.txt"),
        );
        let blocked = flow(&harness, &format!("/flow resume {run_id}"))
            .await
            .unwrap();
        assert!(blocked.contains("echo 1 >> failcounts.txt"), "{blocked}");
        assert_eq!(blocked, first, "resume must show the saved workflow");
        assert!(second_approver.requested.lock().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("failcounts.txt")).unwrap(),
            "1\n"
        );

        let resumed = flow(&harness, &format!("/flow resume {run_id} --retry"))
            .await
            .unwrap();
        assert!(
            resumed.starts_with(&format!("流程 {run_id} 已结束")),
            "{resumed}"
        );
        assert!(resumed.contains("已结束"), "{resumed}");
        assert!(resumed.contains("通过"), "{resumed}");
        assert_eq!(
            std::fs::read_to_string(root.join("failcounts.txt")).unwrap(),
            "1\n2\n"
        );
        assert_eq!(second_approver.requested.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn flow_yes_does_not_authorize_a_command_without_an_approver() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        ask_for_bash(&harness);
        write_workflow(&harness, "reopenfail", REOPEN_FAIL_FLOW);
        let result = flow(&harness, "/flow run --yes reopenfail").await.unwrap();
        assert!(result.contains("在节点 step1 失败"), "{result}");
        assert!(
            result.contains("No interactive UI is available to approve this action."),
            "{result}"
        );
        assert!(!harness.temp_dir.path().join("failcounts.txt").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn flow_fixture_approver_denies_a_different_command() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let approver = approve_fixture_commands(&harness, &["echo 2 >> failcounts.txt"]);
        write_workflow(&harness, "reopenfail", REOPEN_FAIL_FLOW);
        let result = flow(&harness, "/flow run --yes reopenfail").await.unwrap();
        assert!(result.contains("在节点 step1 失败"), "{result}");
        assert!(result.contains("unexpected fixture command"), "{result}");
        assert_eq!(approver.requested.lock().unwrap().len(), 1);
        assert!(!harness.temp_dir.path().join("failcounts.txt").exists());
        harness.cleanup();
    })
    .await;
}

const STOP_FLOW: &str = r#"
schema_version: 1
id: stopme
entry: gate
nodes:
  - id: gate
    type: human_gate
    prompt: 确认
    end: passed
"#;

#[tokio::test]
async fn flow_stop_works_and_finished_runs_cannot_be_stopped_or_resumed() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(&harness, "stopme", STOP_FLOW);

        let started = flow(&harness, "/flow run --yes stopme").await.unwrap();
        assert!(started.contains("停在人工确认"), "{started}");
        let runs = run_ids(&harness);
        assert_eq!(runs.len(), 1);
        let run_id = runs[0].clone();

        let stopped = flow(&harness, &format!("/flow stop {run_id}"))
            .await
            .unwrap();
        assert_eq!(stopped, format!("已停止流程 {run_id}。"));
        assert!(matches!(
            harness.session.work_engine().workflow_status(&run_id).unwrap(),
            WorkflowStatus::Failed { message, .. } if message.contains("cancelled")
        ));
        let after = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(after.contains("已取消"), "{after}");
        assert!(after.contains("这个流程已取消。"), "{after}");
        let resume_error = flow(&harness, &format!("/flow resume {run_id}"))
            .await
            .unwrap_err();
        assert!(resume_error.contains("cancelled"), "{resume_error}");

        let second = flow(&harness, "/flow run --yes stopme").await.unwrap();
        assert!(second.contains("停在人工确认"), "{second}");
        let runs = run_ids(&harness);
        let finished_id = runs
            .iter()
            .find(|id| **id != run_id)
            .expect("second run id")
            .clone();
        let approved = flow(&harness, &format!("/flow approve {finished_id}"))
            .await
            .unwrap();
        assert!(approved.contains("已结束"), "{approved}");
        let stop_error = flow(&harness, &format!("/flow stop {finished_id}"))
            .await
            .unwrap_err();
        assert!(stop_error.contains("已经结束，不能停止"), "{stop_error}");
        let resume_error = flow(&harness, &format!("/flow resume {finished_id}"))
            .await
            .unwrap_err();
        assert!(
            resume_error.contains("已经结束，不能继续"),
            "{resume_error}"
        );
        harness.cleanup();
    })
    .await;
}

#[test]
fn example_workflows_parse_and_release_has_a_human_gate() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/workflows");
    let mut kinds = std::collections::BTreeSet::new();
    for name in ["release", "fix-issue", "weekly-deps"] {
        let text = std::fs::read_to_string(directory.join(format!("{name}.yaml")))
            .unwrap_or_else(|error| panic!("read {name}.yaml: {error}"));
        let definition = WorkflowDefinition::from_yaml(&text).unwrap_or_else(|error| {
            panic!("parse {name}.yaml: {error:?}");
        });
        assert_eq!(definition.id(), name);
        for node in definition.as_value()["nodes"].as_array().unwrap() {
            kinds.insert(node["type"].as_str().unwrap().to_string());
        }
        if name == "release" {
            let nodes = definition.as_value()["nodes"].as_array().unwrap();
            assert!(
                nodes.iter().any(|node| node["type"] == "human_gate"),
                "release 示例要有一个人工确认节点"
            );
        }
    }
    for kind in ["command", "agent", "human_gate"] {
        assert!(
            kinds.contains(kind),
            "示例流程里要有 {kind} 节点：{kinds:?}"
        );
    }
}

const DEMO_FLOW: &str = r#"
schema_version: 1
id: demo
description: 演示流程
entry: draft
inputs:
  type: object
  required: [target]
  properties:
    target: {type: string}
nodes:
  - id: draft
    type: agent
    role: writer
    prompt: 写一版
    next: gate
  - id: gate
    type: human_gate
    prompt: 确认一下
    end: passed
"#;

const WAITER_FLOW: &str = r#"
schema_version: 1
id: waiter
description: 等确认
entry: gate
nodes:
  - id: gate
    type: human_gate
    prompt: 确认一下
    end: passed
"#;

#[tokio::test]
async fn flow_and_workflow_are_the_same_headless_command() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(&harness, "demo", DEMO_FLOW);
        assert_eq!(
            flow(&harness, "/flow preview demo").await.unwrap(),
            flow(&harness, "/workflow preview demo").await.unwrap()
        );
        assert_eq!(
            flow(&harness, "/flow list").await.unwrap(),
            flow(&harness, "/workflow list").await.unwrap()
        );
        assert_eq!(
            flow(&harness, "/flow").await.unwrap(),
            flow(&harness, "/workflow").await.unwrap()
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn list_preview_and_status_show_key_fields() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let empty = flow(&harness, "/flow list").await.unwrap();
        assert!(empty.contains("examples/workflows"), "{empty}");
        let no_runs = flow(&harness, "/flow status").await.unwrap();
        assert!(no_runs.contains("还没有运行过流程"), "{no_runs}");

        write_workflow(&harness, "demo", DEMO_FLOW);
        let listed = flow(&harness, "/flow list").await.unwrap();
        assert!(listed.contains("demo：演示流程（2 步）"), "{listed}");
        assert!(listed.contains("还没有运行过"), "{listed}");
        let preview = flow(&harness, "/flow preview demo").await.unwrap();
        assert!(preview.contains("流程 demo：演示流程"), "{preview}");
        assert!(preview.contains("输入：target"), "{preview}");
        assert!(preview.contains("步骤（2）："), "{preview}");
        assert!(
            preview.contains("1. draft · agent · Agent writer · 模型 继承 ← 入口"),
            "{preview}"
        );
        assert!(
            preview.contains("2. gate · human_gate · 人工确认：确认一下 ← draft"),
            "{preview}"
        );
        assert!(preview.contains("约 1 次模型调用、0 条命令"), "{preview}");
        let missing = flow(&harness, "/flow run demo").await.unwrap_err();
        assert!(missing.contains("缺少必填输入：target"), "{missing}");
        assert!(
            missing.contains("例如：/flow run --yes demo target=..."),
            "{missing}"
        );

        write_workflow(&harness, "waiter", WAITER_FLOW);
        let started = flow(&harness, "/flow run --yes waiter").await.unwrap();
        assert!(started.contains("停在人工确认"), "{started}");
        assert!(started.contains("节点 gate"), "{started}");
        assert!(started.contains("确认：确认一下"), "{started}");
        let runs = run_ids(&harness);
        assert_eq!(runs.len(), 1);
        let run_id = runs[0].clone();
        assert!(
            started.contains(&format!("/flow approve {run_id}")),
            "{started}"
        );
        let summary = flow(&harness, "/flow status").await.unwrap();
        assert!(summary.contains(&run_id), "{summary}");
        assert!(summary.contains("waiter"), "{summary}");
        assert!(summary.contains("等人工确认 · gate"), "{summary}");
        let detail = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(detail.contains("[>] gate · human_gate"), "{detail}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn flow_run_without_yes_only_previews_and_starts_nothing() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(&harness, "waiter", WAITER_FLOW);
        let preview = flow(&harness, "/flow run waiter").await.unwrap();
        assert!(preview.contains("还没开始"), "{preview}");
        assert!(preview.contains("/flow run --yes waiter"), "{preview}");
        assert!(run_ids(&harness).is_empty());
        let started = flow(&harness, "/flow run --yes waiter").await.unwrap();
        assert!(started.contains("停在人工确认"), "{started}");
        assert_eq!(run_ids(&harness).len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn list_preview_and_status_strip_control_sequences_from_project_yaml() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(
            &harness,
            "esc",
            r#"
schema_version: 1
id: esc
description: "\e[31m红色\e[0m"
entry: gate
nodes:
  - id: gate
    type: human_gate
    prompt: "\e[2J确认"
    end: passed
"#,
        );
        let listed = flow(&harness, "/flow list").await.unwrap();
        assert!(listed.contains("红色"), "{listed:?}");
        assert!(!listed.contains('\x1b'), "{listed:?}");
        let preview = flow(&harness, "/flow preview esc").await.unwrap();
        assert!(preview.contains("确认"), "{preview:?}");
        assert!(!preview.contains('\x1b'), "{preview:?}");
        let started = flow(&harness, "/flow run --yes esc").await.unwrap();
        assert!(started.contains("停在人工确认"), "{started:?}");
        let run_id = run_ids(&harness)[0].clone();
        let detail = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(!detail.contains('\x1b'), "{detail:?}");
        assert!(detail.contains("确认"), "{detail:?}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn flow_run_stops_when_the_cancel_token_fires() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(
            &harness,
            "cancelme",
            r#"
schema_version: 1
id: cancelme
entry: touch
nodes:
  - id: touch
    type: command
    argv: [sh, -c, "echo ran >> cancelled.txt"]
    end: passed
"#,
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result =
            execute_headless_with_cancel(&harness.session, "/flow run --yes cancelme", &cancel)
                .await
                .expect("flow is a panel command");
        let text = result.unwrap();
        assert!(text.contains("execution cancelled"), "{text}");
        assert!(!harness.temp_dir.path().join("cancelled.txt").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn flow_stop_with_unknown_run_id_marks_the_saved_run_cancelled() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        write_workflow(
            &harness,
            "cancelme",
            r#"
schema_version: 1
id: cancelme
entry: touch
nodes:
  - id: touch
    type: command
    argv: [sh, -c, "echo ran >> cancelled.txt"]
    end: passed
"#,
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        let text =
            execute_headless_with_cancel(&harness.session, "/flow run --yes cancelme", &cancel)
                .await
                .expect("flow is a panel command")
                .unwrap();
        assert!(text.contains("execution cancelled"), "{text}");
        let run_id = run_ids(&harness)[0].clone();
        let status = flow(&harness, &format!("/flow status {run_id}"))
            .await
            .unwrap();
        assert!(status.contains("已取消"), "{status}");
        let resume = flow(&harness, &format!("/flow resume {run_id}"))
            .await
            .unwrap_err();
        assert!(resume.contains("cancelled"), "{resume}");
        harness.cleanup();
    })
    .await;
}
