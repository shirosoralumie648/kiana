//! 在隔离目录中用真实会话、账本、审批 Broker 和 HTTP 分发器构造端到端夹具。

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::AgentSession;
use kiana_session::approval_broker::{
    ApprovalBinding, ApprovalRequestInput, fold_approvals, now_ms,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::subagent::{
    work::{
        RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkMode, WorkRecovery,
        WorkRequest,
    },
    work_store::WorkRecord,
};
use kiana_session_core::session_manager::SessionManager;
use kiana_session_core::work_protocol::hello::ClientPurpose;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::EventFeed;
use crate::daemon::{DaemonConfig, DaemonControlOptions, DaemonServer};
use crate::v3_control::{LiveAdapter, traits::SystemClock};

#[doc(hidden)]
pub struct DualClientFixture {
    pub data: Value,
    server: JoinHandle<io::Result<()>>,
    session: AgentSession,
}

impl Drop for DualClientFixture {
    fn drop(&mut self) {
        self.server.abort();
        self.session.dispose();
    }
}

impl DualClientFixture {
    /// 在当前 LocalSet 上启动真实回环服务。
    pub async fn start(workspace: &Path, rounds: u32) -> io::Result<Self> {
        let cwd = workspace
            .to_str()
            .ok_or_else(|| io::Error::other("fixture path must be UTF-8"))?;
        let agent_dir = workspace.join("agent").to_string_lossy().into_owned();
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .map_err(io::Error::other)?;
        let mut continuity = ContinuityOptions::new(workspace.join("state"));
        continuity.checkpoints = false;
        continuity.background = false;
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_owned()),
            agent_dir: Some(agent_dir),
            model_runtime: Some(model_runtime),
            session_manager: Some(
                SessionManager::create(cwd, Some(cwd), None).map_err(io::Error::other)?,
            ),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            continuity: Some(continuity),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .map_err(io::Error::other)?
        .session;
        // 先建立会话文件，后续审批请求与决定均追加到真实会话日志。
        session
            .with_session_manager_mut(|manager| {
                manager.append_message(AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text("Exercise local control-plane CAS".into()),
                    timestamp: now_ms() as i64,
                })))
            })
            .map_err(io::Error::other)?;
        let store = session
            .durable_work_store()
            .ok_or_else(|| io::Error::other("fixture Work store unavailable"))?;
        let broker = session.approval_broker();
        let mut cases = Vec::new();
        for epoch in 0..rounds {
            let acceptance = session
                .create_work(format!("Acceptance race {epoch}"), Vec::new())
                .await
                .map_err(io::Error::other)?;
            let approval = session
                .create_work(format!("Approval race {epoch}"), Vec::new())
                .await
                .map_err(io::Error::other)?;
            let run_id = RunId::new(format!("approval-{epoch}"));
            store
                .begin_run(WorkRecord::new(
                    WorkRequest {
                        protocol: WORK_PROTOCOL_VERSION,
                        work_id: approval.work_id,
                        run_id: run_id.clone(),
                        plan_id: None,
                        profile: "general-purpose".into(),
                        prompt: "Provision a pending approval".into(),
                        mode: WorkMode::Task,
                        approval: WorkApproval::Interactive,
                        recovery: WorkRecovery::Fail,
                        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
                        acceptance_criteria: Vec::new(),
                        workdir: None,
                        isolation: None,
                        depth: 1,
                        max_turns: None,
                        token_budget: None,
                        timeout_seconds: None,
                        max_calls: None,
                        read_only: true,
                        resumable: false,
                        profile_hash: None,
                    },
                    session.session_id(),
                    None,
                    None,
                    now_ms(),
                ))
                .await
                .map_err(io::Error::other)?;
            let input = ApprovalRequestInput {
                binding: ApprovalBinding {
                    work_uid: Some(approval.work_uid.clone()),
                    work_id: approval.work_id.0,
                    run_id: run_id.0,
                    profile_hash: None,
                },
                tool_call_id: format!("call-{epoch}"),
                tool: "fixture".into(),
                prompt: "Confirm the fixture action".into(),
                reason: "Exercise approval CAS".into(),
                args: json!({}),
                resource_scope: json!({}),
                permission_mode: "default".into(),
            };
            let broker = broker.clone();
            let task = tokio::task::spawn_local(async move { broker.request(input, None).await });
            let approval_id = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(view) =
                        fold_approvals(&session.session_manager().get_branch(None), now_ms())
                            .into_iter()
                            .find(|view| {
                                view.record.work_uid.as_deref() == Some(&approval.work_uid)
                            })
                    {
                        return Ok(view.record.approval_id);
                    }
                    if task.is_finished() {
                        return Err(io::Error::other(format!(
                            "failed to provision approval: {:?}",
                            task.await
                        )));
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await??;

            let focus = json!({"work_uid": acceptance.work_uid, "expected_focus_epoch": epoch});
            let submit = |role| {
                json!({
                    "work_uid": acceptance.work_uid,
                    "command": "acceptance.submit",
                    "expected_revision": acceptance.revision,
                    "payload": {},
                    "idempotency_key": format!("submit-{epoch}-{role}"),
                })
            };
            cases.push(json!({
                "focus.use": [&focus, &focus],
                "approval.decide": [
                    {"approval_id": approval_id, "decision_seq": 0, "decision": "allow_once"},
                    {"approval_id": approval_id, "decision_seq": 0, "decision": "deny"},
                ],
                "work.command": [submit("tui"), submit("desktop")],
            }));
        }

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let daemon = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
            .with_live_control(
                DaemonControlOptions {
                    serve_control: true,
                    ..Default::default()
                },
                Arc::new(SystemClock),
                LiveAdapter::new(session.clone()),
            );
        let data = json!({
            "endpoint": format!("http://{address}/rpc"),
            "tokens": {
                "tui": daemon.register_local_client(ClientPurpose::Tui),
                "desktop": daemon.register_local_client(ClientPurpose::Desktop),
            },
            "release_focus_between_rounds": true,
            "rounds": cases,
        });
        let server = tokio::spawn(daemon.serve(listener));
        Ok(Self {
            data,
            server,
            session,
        })
    }

    pub async fn stop(mut self) -> io::Result<()> {
        self.server.abort();
        match (&mut self.server).await {
            Err(error) if error.is_cancelled() => Ok(()),
            result => result?,
        }
    }
}
