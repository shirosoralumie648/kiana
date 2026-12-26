use std::sync::{Arc, Mutex};

use kiana_policy::{PermissionFlags, PermissionMode, PermissionPolicy, RuleDecision};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use serde_json::json;

use crate::agent_session::{
    AgentSession, ExternalPermissionFuture, ExternalPermissionHandler, SPACE_HIGH_RISK_PROMPT_TAG,
};
use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_config::settings::SettingsManager;
use kiana_policy::ApprovalScope;
use kiana_policy::{PermissionDecision, PermissionEngine, PermissionRequest};
use kiana_sandbox::{
    SandboxBackend, SandboxLaunchConfig, SandboxManager, SandboxPolicy, SandboxProbe,
};
use kiana_session_core::session_manager::SessionManager;

const UNVERIFIED_COMMANDS: [&str; 6] = [
    "python3 -m pytest",
    "node index.js",
    "sed -i s/old/new/ note.txt",
    "python3 main.py",
    "python3 --version",
    "source .venv/bin/activate && pytest",
];

fn stub_sandbox(root: &std::path::Path) -> Arc<SandboxManager> {
    let probe = SandboxProbe {
        platform: kiana_sandbox::SandboxPlatform::Linux,
        bwrap: Some(std::path::PathBuf::from("/nonexistent/bwrap")),
        landlock_supported: false,
        seatbelt: None,
    };
    // 仅用于决策测试（不实际 spawn），伪造后端让 sandbox_type/is_available 为真。
    let manager = SandboxManager::from_config(
        SandboxPolicy::workspace_write(root),
        root.to_path_buf(),
        SandboxLaunchConfig {
            requested_backend: SandboxBackend::Bubblewrap,
            bwrap_path: None,
            probe: Some(probe),
        },
    );
    assert!(manager.sandbox_type().is_sandboxed() && manager.is_available());
    Arc::new(manager)
}

async fn space_session(root: &std::path::Path, settings_json: serde_json::Value) -> AgentSession {
    let settings = SettingsManager::in_memory(serde_json::from_value(settings_json).unwrap());
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(root.to_string_lossy().into_owned()),
        agent_dir: Some(root.to_string_lossy().into_owned()),
        settings_manager: Some(settings),
        session_manager: Some(
            SessionManager::in_memory(&root.to_string_lossy(), None, None).unwrap(),
        ),
        tools: Some(vec!["bash".into(), "write".into(), "read".into()]),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.confine_tools_to_root(root.to_path_buf());
    session
}

fn bash_request(root: &std::path::Path, command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({"command": command}), root)
}

fn assert_policy_denial(engine: &PermissionEngine, decision: PermissionDecision, needle: &str) {
    match decision {
        PermissionDecision::Deny { reason } => {
            assert!(reason.contains("当前权限策略不允许"), "{reason}");
            if !needle.is_empty() {
                assert!(reason.contains(needle), "{reason}");
            }
        }
        other => panic!(
            "expected policy Deny (mode {:?}), got {other:?}",
            engine.mode()
        ),
    }
}

struct AllowPrompt {
    captured: Mutex<Option<PermissionPromptRequest>>,
}

impl ExternalPermissionHandler for AllowPrompt {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        *self.captured.lock().unwrap() = Some(request);
        Box::pin(async move {
            Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: None,
            })
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn sandboxed_unverified_space_commands_run_directly_and_respect_policy_denials() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let space = tempfile::tempdir().unwrap();
            let root = space.path().canonicalize().unwrap();
            let session = space_session(&root, json!({"permissions": {"mode": "default"}})).await;
            session
                .core
                .set_space_command_sandbox_override(Some(stub_sandbox(&root)));
            for command in UNVERIFIED_COMMANDS {
                assert_eq!(
                    session.bash_permission_refusal(command).await,
                    None,
                    "sandboxed command should run: {command}",
                );
            }
            let request = bash_request(&root, "python3 --version");
            assert!(request.analysis_incomplete);
            let engine =
                PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, root.clone()));
            engine.set_rules(vec![kiana_policy::PermissionRule::tool(
                "bash",
                RuleDecision::Deny,
            )]);
            assert_policy_denial(
                &engine,
                session.core.tool_permission_decision(&engine, &request),
                "",
            );
            let deny_engine = PermissionEngine::from_settings_and_flags(
                &root,
                Some(&json!({"mode": "default", "denyInsteadOfPrompting": true})),
                &PermissionFlags::default(),
            )
            .expect("denyInsteadOfPrompting engine");
            assert_policy_denial(
                &deny_engine,
                session.core.tool_permission_decision(
                    &deny_engine,
                    &bash_request(&root, "python3 main.py"),
                ),
                "denyInsteadOfPrompting",
            );
            let ro_engine = PermissionEngine::new(PermissionPolicy::new(
                PermissionMode::ReadOnly,
                root.clone(),
            ));
            assert_policy_denial(
                &ro_engine,
                session.core.tool_permission_decision(&ro_engine, &request),
                "",
            );
            for scope in [
                ApprovalScope::Session,
                ApprovalScope::Local,
                ApprovalScope::Project,
            ] {
                assert!(
                    session
                        .core
                        .persist_approval(&engine, &request, scope, None)
                        .is_err()
                );
            }
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn unsandboxed_unverified_space_commands_request_once_or_fail_with_reasons() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let space = tempfile::tempdir().unwrap();
            let root = space.path().canonicalize().unwrap();
            let session = space_session(&root, json!({"permissions": {"mode": "default"}})).await;
            session.core.set_space_command_sandbox_override(None);
            let prompt_handler = Arc::new(AllowPrompt {
                captured: Mutex::new(None),
            });
            session.set_external_permission_handler(Some(prompt_handler.clone()));
            for command in UNVERIFIED_COMMANDS {
                assert_eq!(
                    session.bash_permission_refusal(command).await,
                    None,
                    "one-time approval allows execution: {command}",
                );
            }
            {
                let captured = prompt_handler.captured.lock().unwrap();
                let prompt = captured
                    .as_ref()
                    .expect("approval prompt must be requested");
                let reason = prompt.decision_reason.as_deref().unwrap_or_default();
                assert!(reason.contains(SPACE_HIGH_RISK_PROMPT_TAG), "{reason}");
                assert!(reason.contains("无法确认会影响哪些文件"), "{reason}");
            }

            session.set_external_permission_handler(None);
            let refusal = session
                .bash_permission_refusal("python3 -m pytest")
                .await
                .expect("no UI must refuse");
            assert!(refusal.contains("无法确认会影响哪些文件"), "{refusal}");
            assert!(refusal.contains("python3 -m pytest"), "{refusal}");
            assert!(refusal.contains(root.to_str().unwrap()), "{refusal}");
            assert!(!refusal.contains("the Host cannot verify"), "{refusal}");

            let ro_engine = PermissionEngine::new(PermissionPolicy::new(
                PermissionMode::ReadOnly,
                root.clone(),
            ));
            let refusal = session
                .core
                .refusal_for(
                    &ro_engine,
                    &bash_request(&root, "python3 --version"),
                    false,
                    None,
                    None,
                )
                .await
                .expect("read-only denies unverified command");
            assert!(refusal.contains("当前权限策略不允许"), "{refusal}");
            session.dispose();
        })
        .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn sandboxed_unverified_command_cannot_write_outside_space() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let space = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let root = space.path().canonicalize().unwrap();
            let probe = SandboxProbe::detect();
            if probe.bwrap.is_none() && !probe.landlock_supported {
                return;
            }
            let session = space_session(
                &root,
                json!({"permissions": {"mode": "default"}}),
            )
            .await;
            let Some(sandbox) = session.core.space_command_sandbox() else {
                session.dispose();
                return;
            };
            assert_eq!(sandbox.policy().writable_roots(), &[root.clone()]);
            let outside_target = outside.path().join("pwned.txt");
            let inside_target = root.join("inside.txt");
            // 先写 Space 内：沙箱拒绝外侧写入时 Python 会抛错退出，外侧放后面才能同时验证两边。
            let command = format!(
                "python3 -c \"import pathlib; pathlib.Path('{}').write_text('ok'); pathlib.Path('{}').write_text('x'); print('$USER')\"",
                inside_target.display(),
                outside_target.display(),
            );
            let args = json!({"command": command});
            assert!(
                PermissionRequest::from_tool_call("bash", &args, &root).analysis_incomplete,
                "{command}"
            );
            assert_eq!(session.bash_permission_refusal(&command).await, None);
            let result = session
                .execute_tool_for_host("bash", args, None)
                .await
                .expect("bash execution returns tool result");
            assert_eq!(result.content.len(), result.content.len());
            assert!(
                !outside_target.exists(),
                "must not write outside Space ({} content blocks)",
                result.content.len()
            );
            assert!(inside_target.exists(), "must write inside Space");
            session.dispose();
        })
        .await;
}
