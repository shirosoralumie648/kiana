//! 权限引擎与 `AgentSession` 的集成测试。
//!
//! 覆盖 PORTING_PLAN 第 0/1 周：settings 的 `permissions.mode` 能启用权限层；
//! `read-only` 直接拒绝、`default` 无 UI 时 fail-closed、`bypass` 放行；运行期
//! `set_permission_mode` 立即生效；`Deny` 规则永远优先于 `bypass`；结构化审批
//! （AllowOnce / AllowAlways{Session|Local|Project} / Reject）与事件流。

use crate::common;

use common::*;
use indexmap::IndexMap;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{Message, StopReason};
use kiana_config::settings::schema::Settings;
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionRequest, PermissionRule,
    RuleDecision,
};
use kiana_session::agent_session::{
    AgentSessionEvent, ExecuteBashOptions, ExtensionBindings, PromptOptions,
    session_config_diagnostics,
};
use serde_json::json;

fn settings_with_permissions(permissions: serde_json::Value) -> Settings {
    let mut settings = Settings::default();
    settings
        .extra
        .insert("permissions".to_string(), permissions);
    settings
}

async fn create_local_approval_harness(
    permissions: serde_json::Value,
) -> (Harness, tempfile::TempDir) {
    let project = tempfile::tempdir().expect("settings project");
    let paths = ConfigPaths {
        system_dir: project.path().join("system"),
        managed_settings: project.path().join("managed-settings.json"),
        enterprise_settings: project.path().join("enterprise-settings.json"),
        user_settings: project.path().join("settings.json"),
    };
    std::fs::write(
        &paths.user_settings,
        kiana_json::js_object::stringify_pretty(&json!({"permissions": permissions}), 2),
    )
    .expect("write user settings");

    let cwd = project.path().to_string_lossy();
    let manager = SettingsManager::create_with_config_paths(
        &cwd,
        &cwd,
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
        &paths,
    );
    let harness = create_harness(HarnessOptions {
        settings_manager: Some(manager),
        ..Default::default()
    })
    .await;
    (harness, project)
}

/// settings 里的 `permissions.mode=read-only` 会让 `execute_bash` 直接拒绝。
#[tokio::test]
async fn execute_bash_is_denied_in_read_only_mode_from_settings() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "read-only"}))),
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::ReadOnly)
        );

        let error = harness
            .session
            .execute_bash("echo should-not-run".to_string(), None, None)
            .await
            .expect_err("read-only must reject execute_bash");
        assert!(
            error.to_string().contains("read-only"),
            "unexpected error: {error}"
        );
        harness.cleanup();
    })
    .await;
}

/// managed policy 风格 `permissions.defaultMode=read-only` 必须启用 read-only 引擎，
/// 而不是因为只识别 `mode` 而把整层权限检查关掉。
#[tokio::test]
async fn default_mode_setting_activates_a_read_only_engine() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(
                json!({"defaultMode": "read-only"}),
            )),
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::ReadOnly)
        );
        let error = harness
            .session
            .execute_bash("echo should-not-run".to_string(), None, None)
            .await
            .expect_err("defaultMode: read-only must reject execute_bash");
        assert!(
            error.to_string().contains("read-only"),
            "unexpected error: {error}"
        );
        harness.cleanup();
    })
    .await;
}

/// managed policy 的 `disableBypassPermissionsMode` 与 `mode: "off"` 同时出现时，
/// `off` 不能把整层权限检查关掉：引擎必须存在（default），managed deny 规则继续生效。
#[tokio::test]
async fn managed_disable_bypass_prevents_off_from_disabling_permissions() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({
                "mode": "off",
                "disableBypassPermissionsMode": true,
                "rules": [{"tool": "bash", "decision": "deny", "reason": "managed deny"}]
            }))),
            ..Default::default()
        })
        .await;
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::Default),
            "managed policy must keep an engine alive when user settings say off"
        );
        let error = harness
            .session
            .execute_bash("echo should-not-run".to_string(), None, None)
            .await
            .expect_err("managed deny must still reject execute_bash");
        assert!(
            error.to_string().contains("managed deny"),
            "unexpected error: {error}"
        );
        harness.cleanup();
    })
    .await;
}

/// `default` 模式在 print/headless（没有交互式 UI）下 fail-closed，而不是挂起。
#[tokio::test]
async fn execute_bash_default_mode_fails_closed_without_ui() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let error = harness
            .session
            .execute_bash("echo should-not-run".to_string(), None, None)
            .await
            .expect_err("default mode asks; without UI it must deny");
        assert!(
            error.to_string().contains("No interactive UI"),
            "unexpected error: {error}"
        );
        harness.cleanup();
    })
    .await;
}

/// `bypass` 模式放行，命令真的执行。
#[tokio::test]
async fn execute_bash_is_allowed_in_bypass_mode() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "bypass"}))),
            ..Default::default()
        })
        .await;
        let result = harness
            .session
            .execute_bash(
                "echo permissions-ok".to_string(),
                None,
                Some(ExecuteBashOptions::default()),
            )
            .await
            .expect("bypass must allow execute_bash");
        assert!(
            result.output.contains("permissions-ok"),
            "unexpected output: {}",
            result.output
        );
        harness.cleanup();
    })
    .await;
}

/// 运行期切换模式立即生效。
#[tokio::test]
async fn set_permission_mode_takes_effect_immediately() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "read-only"}))),
            ..Default::default()
        })
        .await;
        assert!(
            harness
                .session
                .execute_bash("echo nope".to_string(), None, None)
                .await
                .is_err()
        );

        harness
            .session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let result = harness
            .session
            .execute_bash("echo switched".to_string(), None, None)
            .await
            .expect("bypass after runtime switch");
        assert!(result.output.contains("switched"));
        harness.cleanup();
    })
    .await;
}

/// 运行期追加的 `Deny` 规则优先于 `bypass`，也优先于 settings 里的 Allow。
#[tokio::test]
async fn deny_rule_added_at_runtime_still_wins() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({
                "mode": "bypass",
                "rules": [{"tool": "bash", "decision": "allow"}]
            }))),
            ..Default::default()
        })
        .await;
        harness
            .session
            .add_permission_rules([PermissionRule::tool("bash", RuleDecision::Deny)]);
        let error = harness
            .session
            .execute_bash("echo blocked".to_string(), None, None)
            .await
            .expect_err("deny must win over bypass");
        assert!(
            error.to_string().contains("Permission denied"),
            "unexpected error: {error}"
        );
        harness.cleanup();
    })
    .await;
}

/// `set_permission_rules` 从「没有引擎」的状态也能创建引擎。
#[tokio::test]
async fn set_permission_rules_creates_engine_when_absent() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        // 默认没有 settings/env 时引擎可能不存在；显式设置规则后必须创建。
        harness
            .session
            .set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Deny)]);
        let error = harness
            .session
            .execute_bash("echo blocked".to_string(), None, None)
            .await
            .expect_err("deny rule must block execution");
        assert!(error.to_string().contains("Permission denied"));
        harness.cleanup();
    })
    .await;
}

// ---------------------------------------------------------------------------
// 第 1 周：结构化审批
// ---------------------------------------------------------------------------

/// `AllowOnce` 只放行本次，下一次同样的调用还会问。
#[tokio::test]
async fn allow_once_asks_again_on_the_next_identical_call() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(
            vec![Some("Allow once".to_string()), Some("Reject".to_string())],
            vec![Some("not this time".to_string())],
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;

        let first = harness
            .session
            .execute_bash("echo allow-once".to_string(), None, None)
            .await
            .expect("allow once must run the command");
        assert!(first.output.contains("allow-once"));

        let second = harness
            .session
            .execute_bash("echo allow-once".to_string(), None, None)
            .await
            .expect_err("a second identical call must ask again");
        assert!(
            second.to_string().contains("not this time"),
            "reject reason must reach the caller/model: {second}"
        );

        let requested = harness.events_of_type("permission_requested");
        assert_eq!(requested.len(), 2, "two asks = two requested events");
        let decided = harness.events_of_type("permission_decided");
        assert_eq!(decided.len(), 2);
        assert_eq!(harness.events_of_type("permission_denied").len(), 1);

        // 审批 UI 必须展示实际命令，而不是只显示 “default mode asks”。
        let titles = ui.select_titles.lock().unwrap().clone();
        assert_eq!(titles.len(), 2);
        assert!(
            titles[0].contains("bash") && titles[0].contains("echo allow-once"),
            "approval title must show the tool and command: {}",
            titles[0]
        );
        assert!(
            titles[1].contains("echo allow-once"),
            "second approval must also show the command: {}",
            titles[1]
        );
        harness.cleanup();
    })
    .await;
}

/// 显式 `permissions.ask` 规则命中时，「总是允许（本地）」必须真正生效：
/// 第二次相同的调用不再询问，且重启后规则仍然覆盖 Ask 规则。
#[tokio::test]
async fn always_allow_local_overrides_a_configured_ask_rule() {
    run(async {
        let (harness, project) = create_local_approval_harness(json!({
            "mode": "default",
            "ask": ["bash"]
        }))
        .await;
        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This machine (local)".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;

        harness
            .session
            .execute_bash("echo ask-rule".to_string(), None, None)
            .await
            .expect("first call is approved");
        // 第一次的 Ask 必须来自配置里的 Ask 规则（而不是模式默认），否则这个测试
        // 不能证明持久化批准覆盖了 Ask 规则。
        let first_title = ui.select_titles.lock().unwrap()[0].clone();
        assert!(
            first_title.contains("Ask rule matched"),
            "first prompt must come from the configured ask rule: {first_title}"
        );
        harness
            .session
            .execute_bash("echo ask-rule".to_string(), None, None)
            .await
            .expect("persisted local approval must override the configured ask rule");
        assert_eq!(
            ui.select_count(),
            2,
            "the second call must not ask again (only choice + scope on the first call)"
        );

        // 模拟重启：只用文件里的 permissions + 原始 Ask 规则构造引擎。
        let path = kiana_config::settings::permissions::local_settings_path(project.path());
        let permissions = kiana_config::settings::permissions::read_permissions_file(&path)
            .expect("read local settings")
            .expect("permissions written");
        let merged = kiana_config::settings::permissions::merge_permission_settings(
            Some(&json!({"mode": "default", "ask": ["bash"]})),
            Some(&permissions),
        );
        let engine = PermissionEngine::from_settings_and_flags(
            harness.temp_dir.path(),
            merged.as_ref(),
            &PermissionFlags::default(),
        )
        .expect("persisted approval enables the engine");
        let request = PermissionRequest::from_tool_call(
            "bash",
            &json!({"command": "echo ask-rule"}),
            harness.temp_dir.path(),
        );
        assert!(
            engine.evaluate(&request).is_allow(),
            "after restart the approved rule must still override the ask rule"
        );
        harness.cleanup();
    })
    .await;
}

/// `.git`/`.kiana` 安全确认：UI 不提供「总是允许」，且每次都必须重新询问。
#[tokio::test]
async fn protected_git_writes_always_prompt_and_never_offer_always_allow() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        std::fs::create_dir_all(harness.temp_dir.path().join(".git/hooks"))
            .expect("create .git/hooks");
        let ui = ScriptedUi::new(
            vec![
                Some("Allow once".to_string()),
                Some("Allow once".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;

        harness
            .session
            .execute_bash("echo x > .git/hooks/pre-commit".to_string(), None, None)
            .await
            .expect("allow once runs the protected write");
        harness
            .session
            .execute_bash("echo x > .git/hooks/pre-commit".to_string(), None, None)
            .await
            .expect("second allow once runs the protected write");

        assert_eq!(ui.select_count(), 2, "every protected write must ask again");
        let options = ui.select_options.lock().unwrap().clone();
        assert!(
            options
                .iter()
                .all(|options| !options.iter().any(|option| option == "Always allow")),
            "safety-check asks must not offer Always allow: {options:?}"
        );
        harness.cleanup();
    })
    .await;
}

/// 项目 settings 文件损坏时，「总是允许（项目）」必须 fail-closed：
/// 返回错误、发 permission_denied、不覆盖损坏文件，重启后也没有这条规则。
#[tokio::test]
async fn project_always_allow_fails_closed_when_project_settings_are_corrupt() {
    run(async {
        use std::sync::Arc;

        let project = tempfile::tempdir().expect("project dir");
        let agent = tempfile::tempdir().expect("agent dir");
        std::fs::create_dir_all(project.path().join(".kiana")).expect("project config dir");
        let project_path = project.path().join(".kiana/settings.json");
        std::fs::write(&project_path, "{ not valid json").expect("corrupt project settings");
        std::fs::write(
            agent.path().join("settings.json"),
            kiana_json::stringify_pretty(&json!({"permissions": {"mode": "default"}}), 2),
        )
        .expect("global settings");

        let storage: Arc<dyn kiana_config::settings::SettingsStorage> =
            Arc::new(kiana_config::settings::FileSettingsStorage::new(
                &project.path().to_string_lossy(),
                &agent.path().to_string_lossy(),
            ));
        let trusted = SettingsManagerCreateOptions {
            project_trusted: Some(true),
        };
        let manager = kiana_config::settings::SettingsManager::from_storage_with_options(
            Arc::clone(&storage),
            trusted,
        );
        let harness = create_harness(HarnessOptions {
            settings_manager: Some(manager),
            ..Default::default()
        })
        .await;

        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This project".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui),
                ..Default::default()
            })
            .await;

        let error = harness
            .session
            .execute_bash("echo project-corrupt".to_string(), None, None)
            .await
            .expect_err("project always-allow must fail when the file cannot be loaded");
        assert!(
            error.to_string().contains("failed to load"),
            "unexpected error: {error}"
        );
        assert_eq!(
            harness.events_of_type("permission_denied").len(),
            1,
            "the failed persistence must emit permission_denied"
        );
        assert_eq!(
            std::fs::read_to_string(&project_path).expect("read project settings"),
            "{ not valid json",
            "a file that failed to load must not be overwritten"
        );

        // 重启后规则不存在：新的 manager 仍然看不到 permissions，引擎重新询问。
        let restarted =
            kiana_config::settings::SettingsManager::from_storage_with_options(storage, trusted);
        assert!(restarted.project_permissions().is_none());
        let engine = PermissionEngine::from_settings_and_flags(
            project.path(),
            Some(&json!({"mode": "default"})),
            &PermissionFlags::default(),
        )
        .expect("engine");
        let request = PermissionRequest::from_tool_call(
            "bash",
            &json!({"command": "echo project-corrupt"}),
            harness.temp_dir.path(),
        );
        assert!(engine.evaluate(&request).is_ask());
        harness.cleanup();
    })
    .await;
}

/// `AllowAlways{Session}` 之后，同一命令不再询问。
#[tokio::test]
async fn allow_always_session_stops_further_prompts() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This session".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;

        harness
            .session
            .execute_bash("echo session-once".to_string(), None, None)
            .await
            .expect("first call approved");
        harness
            .session
            .execute_bash("echo session-once".to_string(), None, None)
            .await
            .expect("second call must not ask again");

        assert_eq!(
            ui.select_count(),
            2,
            "only the first call should open the two selectors (choice + scope)"
        );
        assert!(harness.session.permission_session_allow_count() > 0);
        harness
            .session
            .set_permission_mode(PermissionMode::ReadOnly);
        assert_eq!(harness.session.permission_session_allow_count(), 0);
        harness.cleanup();
    })
    .await;
}

/// `AllowAlways{Local}` 把规则写进项目本地 settings，重启后仍可匹配。
#[tokio::test]
async fn allow_always_local_persists_a_rule_to_local_settings() {
    run(async {
        let (harness, project) = create_local_approval_harness(json!({"mode": "default"})).await;
        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This machine (local)".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;
        harness
            .session
            .execute_bash("echo local-once".to_string(), None, None)
            .await
            .expect("local always-allow must run the command");

        let path = kiana_config::settings::permissions::local_settings_path(project.path());
        let permissions = kiana_config::settings::permissions::read_permissions_file(&path)
            .expect("read local settings")
            .expect("permissions written");
        let rules = permissions["rules"].as_array().expect("rules");
        assert_eq!(rules.len(), 1, "{permissions}");
        // 新规则建议只生成「已知 program + subcommand」前缀；`echo` 没有已知子命令，
        // 因此保存为精确命令（字符串 + `exact: true`）。
        assert_eq!(rules[0]["command"], json!("echo local-once"));
        assert_eq!(rules[0]["decision"], json!("allow"));

        // 模拟重启：只用文件里的 permissions 构造引擎，同一命令应直接 Allow。
        let merged = kiana_config::settings::permissions::merge_permission_settings(
            Some(&json!({"mode": "default"})),
            Some(&permissions),
        );
        let engine = PermissionEngine::from_settings_and_flags(
            harness.temp_dir.path(),
            merged.as_ref(),
            &PermissionFlags::default(),
        )
        .expect("persisted rules enable the engine");
        let request = PermissionRequest::from_tool_call(
            "bash",
            &json!({"command": "echo local-once"}),
            harness.temp_dir.path(),
        );
        assert!(engine.evaluate(&request).is_allow());

        assert_eq!(
            harness.events_of_type("permission_decided")[0].clone(),
            AgentSessionEvent::PermissionDecided {
                tool_name: "bash".to_string(),
                decision: "allow-always".to_string(),
                scope: Some("local".to_string()),
                reason: None,
                target: "echo local-once".to_string(),
                approval_id: None,
            }
        );
        harness.cleanup();
    })
    .await;
}

/// `AllowAlways{Project}` 写项目 settings（这里用 in-memory 存储验证调用链）。
#[tokio::test]
async fn allow_always_project_updates_project_settings() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This project".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;
        harness
            .session
            .execute_bash("echo project-once".to_string(), None, None)
            .await
            .expect("project always-allow must run the command");

        harness.settings_manager.flush().await;
        let permissions = harness
            .settings_manager
            .project_permissions()
            .expect("project permissions written");
        let rules = permissions["rules"].as_array().expect("rules");
        assert!(
            rules
                .iter()
                .any(|rule| rule["command"] == json!("echo project-once")),
            "{permissions}"
        );
        harness.cleanup();
    })
    .await;
}

/// 审计事件里的参数摘要会脱敏 secret。
#[tokio::test]
async fn permission_events_redact_secrets() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(vec![Some("Reject".to_string())], Vec::new());
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui),
                ..Default::default()
            })
            .await;
        let _ = harness
            .session
            .execute_bash("echo token=sk-super-secret".to_string(), None, None)
            .await;
        let requested = harness.events_of_type("permission_requested");
        assert_eq!(requested.len(), 1);
        let AgentSessionEvent::PermissionRequested {
            summary, reason, ..
        } = &requested[0]
        else {
            panic!("unexpected event: {:?}", requested[0]);
        };
        assert!(!summary.contains("sk-super-secret"), "{summary}");
        assert!(summary.contains("[redacted]"), "{summary}");
        assert!(!reason.contains("sk-super-secret"), "{reason}");
        harness.cleanup();
    })
    .await;
}

/// 模型发起的 `bash` 工具调用与 `execute_bash` 使用同一套审批。
#[tokio::test]
async fn bash_tool_call_uses_the_same_approval_flow() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(
            vec![
                Some("Always allow".to_string()),
                Some("This session".to_string()),
            ],
            Vec::new(),
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui),
                ..Default::default()
            })
            .await;
        let mut args = IndexMap::new();
        args.insert("command".to_string(), json!("echo tool-approved"));
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message(
                faux_tool_call("bash", args),
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            )),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("run it".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "bash");
        let text = get_message_text(&AgentMessage::Standard(Message::ToolResult(result)));
        assert!(text.contains("tool-approved"), "{text}");
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "the tool call must go through exactly one approval"
        );
        harness.cleanup();
    })
    .await;
}

// ---------------------------------------------------------------------------
// `--yes`：无头模式把 `Ask` 当作 Allow once
// ---------------------------------------------------------------------------

/// 模型发起一次指定工具调用的 faux 响应步骤。
fn tool_call_step(name: &str, args: IndexMap<String, serde_json::Value>) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, args),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

/// 模型视角看到的工具结果文本。
fn tool_result_text(harness: &Harness, name: &str) -> String {
    get_message_text(&AgentMessage::Standard(Message::ToolResult(
        get_tool_result(harness, name),
    )))
}

/// `--yes` 下无 UI 的 `Ask` 按 Allow once 处理：静态 bash 真的执行，并留下审计事件。
///
/// 审计通道复用人工审批：`permission_requested` + `permission_decided`
/// （`decision = "allow-once"`、reason 明确写着 `--yes`）。
#[tokio::test]
async fn yes_auto_approval_allows_static_bash_and_audits_the_decision() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        let result = harness
            .session
            .execute_bash(
                "echo auto-approved".to_string(),
                None,
                Some(ExecuteBashOptions::default()),
            )
            .await
            .expect("--yes must turn the no-UI Ask into Allow once");
        assert!(result.output.contains("auto-approved"), "{}", result.output);

        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "the ask must still be recorded before the automatic approval"
        );
        let decided = harness.events_of_type("permission_decided");
        assert_eq!(decided.len(), 1, "{decided:?}");
        let AgentSessionEvent::PermissionDecided {
            tool_name,
            decision,
            scope,
            reason,
            target,
            ..
        } = &decided[0]
        else {
            panic!("unexpected event: {:?}", decided[0]);
        };
        assert_eq!(tool_name.as_str(), "bash");
        assert_eq!(decision.as_str(), "allow-once");
        assert!(
            scope.is_none(),
            "an automatic Allow once must not claim a persistent scope"
        );
        assert!(
            reason
                .as_deref()
                .is_some_and(|reason| reason.contains("--yes")),
            "the audit reason must name --yes: {reason:?}"
        );
        assert!(target.contains("echo auto-approved"), "{target}");
        assert!(
            harness.events_of_type("permission_denied").is_empty(),
            "auto-approval must not emit permission_denied"
        );
        harness.cleanup();
    })
    .await;
}

/// Exercise the actual next built-in tool request. A menu change must not
/// depend on reopening a session or rebuilding a client-side registry.
#[tokio::test]
async fn switching_to_read_only_blocks_the_next_write_even_with_auto_approval() {
    run(async {
        let h = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "accept-edits"}))),
            ..Default::default()
        })
        .await;
        let path = h.temp_dir.path().join("do-not-create.txt");
        h.session.set_auto_approve_ask(true);
        h.session.set_permission_mode(PermissionMode::ReadOnly);
        let args = IndexMap::from([
            ("path".to_owned(), json!(path.to_string_lossy())),
            ("content".to_owned(), json!("should be blocked")),
        ]);
        h.set_responses(vec![
            tool_call_step("write", args),
            faux_text_response("stopped"),
        ]);
        h.session
            .prompt("write a file".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(!path.exists());
        let denied = h.events_of_type("permission_denied");
        assert!(
            matches!(denied.as_slice(),
                [AgentSessionEvent::PermissionDenied {tool_name, reason, ..}]
                if tool_name == "write" && reason.contains("read-only")
            ),
            "{denied:?}"
        );
        h.cleanup();
    })
    .await;
}

/// `--yes` 下工作区内的 `write` 工具调用可执行（模型发起，走完整 `before_tool_call`）。
#[tokio::test]
async fn yes_auto_approval_allows_workspace_write() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        let path = harness.temp_dir.path().join("auto-approved-write.txt");
        let mut args = IndexMap::new();
        args.insert(
            "path".to_string(),
            json!(path.to_string_lossy().to_string()),
        );
        args.insert("content".to_string(), json!("written with --yes"));
        harness.set_responses(vec![
            tool_call_step("write", args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("write the file".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(
            std::fs::read_to_string(&path).expect("write must create the file"),
            "written with --yes"
        );
        let decided = harness.events_of_type("permission_decided");
        assert_eq!(decided.len(), 1, "{decided:?}");
        assert!(
            matches!(
                &decided[0],
                AgentSessionEvent::PermissionDecided { tool_name, decision, .. }
                    if tool_name == "write" && decision.as_str() == "allow-once"
            ),
            "unexpected event: {:?}",
            decided[0]
        );
        harness.cleanup();
    })
    .await;
}

/// `--yes` 下先读后写的 `edit` 工具调用可执行；`read` 本身是 Allow，不产生审批事件。
#[tokio::test]
async fn yes_auto_approval_allows_workspace_edit_after_read() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        let path = harness.temp_dir.path().join("auto-approved-edit.txt");
        std::fs::write(&path, "alpha\n").expect("seed file");

        let mut read_args = IndexMap::new();
        read_args.insert(
            "path".to_string(),
            json!(path.to_string_lossy().to_string()),
        );
        let mut edit_args = IndexMap::new();
        edit_args.insert(
            "path".to_string(),
            json!(path.to_string_lossy().to_string()),
        );
        edit_args.insert(
            "edits".to_string(),
            json!([{"oldText": "alpha", "newText": "beta"}]),
        );
        harness.set_responses(vec![
            tool_call_step("read", read_args),
            tool_call_step("edit", edit_args),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("edit the file".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(
            std::fs::read_to_string(&path).expect("edit must rewrite the file"),
            "beta\n"
        );
        assert_eq!(
            harness.events_of_type("permission_requested").len(),
            1,
            "only the edit (Write) asks; read is Allow in default mode"
        );
        let decided = harness.events_of_type("permission_decided");
        assert_eq!(decided.len(), 1, "{decided:?}");
        assert!(
            matches!(
                &decided[0],
                AgentSessionEvent::PermissionDecided { tool_name, decision, .. }
                    if tool_name == "edit" && decision.as_str() == "allow-once"
            ),
            "unexpected event: {:?}",
            decided[0]
        );
        harness.cleanup();
    })
    .await;
}

/// 没开 `--yes` 时行为不变：无 UI 的 `Ask` 仍然 fail-closed，也不会有自动批准事件。
#[tokio::test]
async fn headless_ask_stays_fail_closed_without_auto_approval() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        // 显式关闭（也是默认值）：确认会话不会继承/残留自动批准状态。
        harness.session.set_auto_approve_ask(false);

        let error = harness
            .session
            .execute_bash("echo should-not-run".to_string(), None, None)
            .await
            .expect_err("without --yes the no-UI Ask must stay fail-closed");
        assert!(
            error.to_string().contains("No interactive UI"),
            "unexpected error: {error}"
        );
        assert!(
            harness.events_of_type("permission_decided").is_empty(),
            "fail-closed must not emit an approval decision"
        );
        assert_eq!(harness.events_of_type("permission_denied").len(), 1);
        harness.cleanup();
    })
    .await;
}

/// `--yes` 不放宽配置的 Deny 规则：`Deny` 在 Ask 回退之前就已经返回。
#[tokio::test]
async fn yes_auto_approval_does_not_release_a_configured_deny_rule() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({
                "mode": "default",
                "rules": [{"tool": "bash", "decision": "deny", "reason": "managed deny"}]
            }))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        let error = harness
            .session
            .execute_bash("echo blocked".to_string(), None, None)
            .await
            .expect_err("--yes must not release a deny rule");
        assert!(
            error.to_string().contains("managed deny"),
            "unexpected error: {error}"
        );
        assert!(
            harness.events_of_type("permission_decided").is_empty(),
            "a Deny decision must never be converted into Allow once"
        );
        assert_eq!(harness.events_of_type("permission_denied").len(), 1);
        harness.cleanup();
    })
    .await;
}

/// `--yes` 不放宽灾难性命令检查。用 PowerShell 等价写法（`C:\`）而不是
/// `rm -rf /`：即使将来这条断言回归、命令真的被执行，Linux 上也只是
/// `remove-item: command not found`，不会删除文件系统。
#[tokio::test]
async fn yes_auto_approval_does_not_release_catastrophic_command_denies() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        let error = harness
            .session
            .execute_bash("remove-item -Recurse -Force C:\\".to_string(), None, None)
            .await
            .expect_err("--yes must not release the catastrophic command check");
        assert!(
            error.to_string().contains("recursive force-delete"),
            "unexpected error: {error}"
        );
        assert!(
            harness.events_of_type("permission_decided").is_empty(),
            "a catastrophic Deny must never be converted into Allow once"
        );
        harness.cleanup();
    })
    .await;
}

/// 网络工具同样受规则约束：`--yes` 不会让 `tool:web_fetch` 的 Deny 失效。
///
/// 权限层没有独立的 `Network` 动作类别（`web_fetch` 按工具名规则匹配），因此
/// “网络规则”在 CLI/settings 里就是 `tool:web_fetch` 这类工具规则；同一条规则
/// 也通过 virtual operations 约束 shell 里的 `curl`/`wget`。
#[tokio::test]
async fn yes_auto_approval_does_not_release_a_network_tool_deny_rule() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({
                "mode": "default",
                "rules": [{
                    "tool": "web_fetch",
                    "decision": "deny",
                    "reason": "network denied by policy"
                }]
            }))),
            custom_tools: vec![simple_tool_definition(
                "web_fetch",
                "fixture network tool",
                None,
            )],
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);

        harness.set_responses(vec![
            tool_call_step("web_fetch", IndexMap::new()),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("fetch the page".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let text = tool_result_text(&harness, "web_fetch");
        assert!(text.contains("network denied by policy"), "{text}");
        assert!(
            harness.events_of_type("permission_decided").is_empty(),
            "--yes must not approve a tool the policy denies"
        );
        assert_eq!(harness.events_of_type("permission_denied").len(), 1);
        harness.cleanup();
    })
    .await;
}

/// 用户显式允许网络工具时（`tool:web_fetch` Allow 规则），即使没有 `--yes` 也放行；
/// 这说明 `--yes` 不是网络访问的开关——真正的开关是规则与权限模式。
#[tokio::test]
async fn network_tool_runs_when_the_user_explicitly_allows_it() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({
                "mode": "default",
                "rules": [{"tool": "web_fetch", "decision": "allow"}]
            }))),
            custom_tools: vec![simple_tool_definition(
                "web_fetch",
                "fixture network tool",
                None,
            )],
            ..Default::default()
        })
        .await;

        harness.set_responses(vec![
            tool_call_step("web_fetch", IndexMap::new()),
            faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("fetch the page".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert_eq!(tool_result_text(&harness, "web_fetch"), "ok");
        assert!(
            harness.events_of_type("permission_requested").is_empty(),
            "an Allow rule must not ask"
        );
        harness.cleanup();
    })
    .await;
}

/// `--yes` 只在“没有 UI 可问”时接管 Ask：绑定 UI 后必须仍然询问用户，
/// 用户拒绝就是拒绝（证明它不是全局 bypass）。
#[tokio::test]
async fn auto_approval_flag_never_bypasses_a_bound_ui() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        harness.session.set_auto_approve_ask(true);
        let ui = ScriptedUi::new(
            vec![Some("Reject".to_string())],
            vec![Some("ui said no".to_string())],
        );
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;

        let error = harness
            .session
            .execute_bash("echo ui-decides".to_string(), None, None)
            .await
            .expect_err("a bound UI must still be asked, and its rejection honored");
        assert!(
            error.to_string().contains("ui said no"),
            "unexpected error: {error}"
        );
        assert_eq!(ui.select_count(), 1, "the UI must be asked exactly once");
        let decided = harness.events_of_type("permission_decided");
        assert_eq!(decided.len(), 1, "{decided:?}");
        assert!(
            matches!(
                &decided[0],
                AgentSessionEvent::PermissionDecided { decision, .. }
                    if decision.as_str() == "reject"
            ),
            "unexpected event: {:?}",
            decided[0]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn malformed_permission_rule_is_reported() {
    run(async {
        let (harness, _project) =
            create_local_approval_harness(json!({"deny": ["Bash(git *"]})).await;
        let startup_diagnostics = session_config_diagnostics(
            &harness.settings_manager,
            &harness.temp_dir.path().to_string_lossy(),
        );
        let session_diagnostics = harness.session.settings_config_diagnostics();
        for diagnostics in [startup_diagnostics, session_diagnostics] {
            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.starts_with("permissions.deny.0: unbalanced-bracket: ")
                }),
                "{diagnostics:?}"
            );
        }
        harness.cleanup();
    })
    .await;
}

/// #420：修复后的参数先于审批；审批卡和事件显示实际执行的内容，结果标出修了什么。
#[tokio::test]
async fn approval_card_and_event_show_repaired_arguments() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_with_permissions(json!({"mode": "default"}))),
            ..Default::default()
        })
        .await;
        let ui = ScriptedUi::new(vec![Some("Allow once".to_string())], Vec::new());
        harness
            .session
            .bind_extensions(ExtensionBindings {
                ui_context: Some(ui.clone()),
                ..Default::default()
            })
            .await;
        std::fs::write(
            harness.temp_dir.path().join("note.txt"),
            "hello from note\n",
        )
        .unwrap();
        harness
            .session
            .set_permission_rules(vec![PermissionRule::tool("read", RuleDecision::Ask)]);

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("file_path".into(), json!("note.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt("Read note".into(), PromptOptions::default())
            .await
            .unwrap();

        let requested = harness.events_of_type("permission_requested");
        assert_eq!(requested.len(), 1);
        let AgentSessionEvent::PermissionRequested {
            summary, target, ..
        } = &requested[0]
        else {
            panic!("unexpected event: {:?}", requested[0]);
        };
        assert!(summary.contains(r#""path":"note.txt""#), "{summary}");
        assert!(!summary.contains("file_path"), "{summary}");
        assert!(target.ends_with("note.txt"), "{target}");

        let titles = ui.select_titles.lock().unwrap().clone();
        assert_eq!(titles.len(), 1);
        assert!(
            titles[0].contains("Path: note.txt"),
            "approval card must show the repaired path: {}",
            titles[0]
        );
        assert!(!titles[0].contains("file_path"), "{}", titles[0]);

        let result = get_tool_result(&harness, "read");
        assert!(!result.is_error, "{result:?}");
        let text = get_message_text(&AgentMessage::Standard(Message::ToolResult(result)));
        assert!(text.contains("hello from note"), "{text}");
        assert!(
            text.contains(
                "Note: arguments were repaired automatically (renamed 'file_path' to 'path')."
            ),
            "{text}"
        );
        harness.cleanup();
    })
    .await;
}
