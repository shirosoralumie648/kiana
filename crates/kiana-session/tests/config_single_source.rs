//! 使用临时的配置文件验证会话沿用 `SettingsManager` 的层栈与合并结果。
#![allow(clippy::arc_with_non_send_sync)]

use crate::session_support;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, LayerLoadMode};
use kiana_config::settings::{
    ConfigLayersError, ConfigPaths, Settings, SettingsManager, SettingsManagerCreateOptions,
};
use kiana_policy::PermissionMode;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::agent_session::session_config_diagnostics;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

use session_support::{empty_loader, install_engine, run};

fn config_paths(root: &Path) -> ConfigPaths {
    ConfigPaths {
        system_dir: root.join("system"),
        managed_settings: root.join("managed-settings.json"),
        enterprise_settings: root.join("enterprise-settings.json"),
        user_settings: root.join("user-settings.json"),
    }
}

#[tokio::test]
async fn legacy_session_without_settings_version_creates_session() {
    run(async {
        let _engine = install_engine();
        let temp = tempfile::tempdir().expect("temp dir");
        let cwd = temp.path().to_str().expect("project path");
        let agent_dir = temp.path().join("agent");
        fs::create_dir(&agent_dir).expect("agent dir");
        let agent_dir = agent_dir.to_str().expect("agent path");
        let paths = config_paths(temp.path());
        let original = br#"{"theme":"dark","permissions":{"mode":"read-only"}}"#;
        fs::write(&paths.user_settings, original).expect("unversioned user settings");
        let manager =
            SettingsManager::create_with_config_paths(cwd, agent_dir, Default::default(), &paths);
        let resource_loader = empty_loader(cwd, agent_dir, &manager).await;
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_owned()),
            agent_dir: Some(agent_dir.to_owned()),
            model: Some(
                kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5").expect("model"),
            ),
            settings_manager: Some(manager),
            session_manager: Some(SessionManager::in_memory(cwd, None, None).expect("session")),
            resource_loader: Some(resource_loader),
            ..Default::default()
        })
        .await
        .expect("create session with unversioned settings")
        .session;

        assert_eq!(session.permission_mode(), Some(PermissionMode::ReadOnly));
        assert_eq!(
            session.settings_config_origin("theme"),
            Some(ConfigLayerSource::User)
        );
        assert_eq!(
            fs::read(&paths.user_settings).expect("read user settings"),
            original
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn session_config_is_the_manager_resolution() {
    run(async {
        let _engine = install_engine();
        let temp = tempfile::tempdir().expect("temp dir");
        let cwd = temp.path().join("project");
        let agent_dir = temp.path().join("agent");
        fs::create_dir_all(cwd.join(".kiana")).expect("project settings dir");
        fs::create_dir_all(&agent_dir).expect("agent dir");

        let paths = config_paths(temp.path());
        let local_path = cwd.join(".kiana/settings.local.json");
        fs::write(&paths.user_settings, r#"{"theme":"a"}"#).expect("user settings");
        fs::write(
            &local_path,
            r#"{"theme":"b","permissions":{"mode":"read-only"}}"#,
        )
        .expect("local settings");
        fs::write(&paths.managed_settings, r#"{"defaultModel":"m"}"#).expect("managed settings");

        let cwd = cwd.to_string_lossy().into_owned();
        let agent_dir = agent_dir.to_string_lossy().into_owned();
        let manager = SettingsManager::create_with_config_paths(
            &cwd,
            &agent_dir,
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &paths,
        );
        let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.clone(),
            agent_dir: agent_dir.clone(),
            settings_manager: Some(manager.clone()),
            no_extensions: true,
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        }));
        loader.reload(None).await.expect("reload resources");

        let create_session = || {
            create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(agent_dir.clone()),
                model: Some(
                    kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5").expect("model"),
                ),
                settings_manager: Some(manager.clone()),
                session_manager: Some(
                    SessionManager::in_memory(&cwd, None, None).expect("session"),
                ),
                resource_loader: Some(loader.clone()),
                ..Default::default()
            })
        };
        let session = create_session().await.expect("create session").session;
        let resolved = manager.resolved();
        assert_eq!(
            session.settings_config_fingerprint(),
            resolved.fingerprint()
        );
        assert_eq!(
            session.settings_config_origin("theme"),
            Some(ConfigLayerSource::Local)
        );
        assert_eq!(
            session.permission_mode().map(PermissionMode::as_str),
            resolved.value()["permissions"]["mode"].as_str()
        );
        assert_eq!(session.permission_mode(), Some(PermissionMode::ReadOnly));
        assert_eq!(resolved.value()["defaultModel"], "m");
        assert_eq!(
            session.settings_config_origin("defaultModel"),
            Some(ConfigLayerSource::Managed)
        );
        session.dispose();

        // 修改磁盘文件后保留已加载的 manager，验证新会话仍使用其中的权限设置。
        fs::write(
            &local_path,
            r#"{"theme":"b","permissions":{"mode":"workspace"}}"#,
        )
        .expect("update local settings on disk");
        manager.set_cli_overrides(json!({"theme":"c"}));
        let session = create_session().await.expect("create session").session;
        let resolved = manager.resolved();
        assert_eq!(
            session.settings_config_fingerprint(),
            resolved.fingerprint()
        );
        assert_eq!(
            session.settings_config_origin("theme"),
            Some(ConfigLayerSource::CliFlag)
        );
        assert_eq!(session.permission_mode(), Some(PermissionMode::ReadOnly));
        session.dispose();

        manager.apply_overrides(Settings {
            theme: Some("light".to_string()),
            ..Default::default()
        });
        let session = create_session().await.expect("create session").session;
        assert_eq!(
            session.settings_config_fingerprint(),
            manager.resolved().fingerprint()
        );
        assert_eq!(
            session.settings_config_origin("theme"),
            Some(ConfigLayerSource::CliFlag)
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn session_diagnostics_keep_manager_layer_load_errors() {
    let temp = tempfile::tempdir().expect("temp dir");
    let cwd = temp.path().to_string_lossy();
    let paths = config_paths(temp.path());
    fs::write(&paths.managed_settings, "{\"defaultModel\":").expect("invalid managed settings");
    let expected = ConfigLayer::load_file(
        ConfigLayerSource::Managed,
        &paths.managed_settings,
        LayerLoadMode::Strict,
    )
    .expect_err("parse error")
    .to_string();
    let manager = SettingsManager::create_with_config_paths(&cwd, &cwd, Default::default(), &paths);

    let diagnostics = session_config_diagnostics(&manager, &cwd);
    assert!(diagnostics.contains(&expected));
    assert!(
        manager
            .drain_errors()
            .iter()
            .any(|error| error.message() == expected.as_str())
    );
    assert_eq!(session_config_diagnostics(&manager, &cwd), diagnostics);

    fs::write(&paths.managed_settings, r#"{"defaultModel":"m"}"#).expect("repair managed settings");
    assert_eq!(session_config_diagnostics(&manager, &cwd), diagnostics);
    manager.reload().await;
    assert!(!session_config_diagnostics(&manager, &cwd).contains(&expected));
    assert_eq!(manager.resolved().value()["defaultModel"], "m");
}

#[tokio::test]
async fn policy_version_too_new_fails_session_creation() {
    run(async {
        let _engine = install_engine();
        let temp = tempfile::tempdir().expect("temp dir");
        let cwd = temp.path().to_string_lossy();
        let paths = config_paths(temp.path());
        let policy = br#"{"settingsVersion":2,"unknownPolicySetting":true}"#;
        fs::write(&paths.managed_settings, policy).expect("managed settings");
        let manager =
            SettingsManager::create_with_config_paths(&cwd, &cwd, Default::default(), &paths);
        let expected = ConfigLayersError::PolicyVersionTooNew {
            path: paths.managed_settings.clone(),
            found: 2,
            supported: 1,
        };
        assert_eq!(manager.resolve_error(), Some(expected.clone()));

        manager.set_cli_overrides(json!({"theme":"light"}));
        let Err(error) = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into_owned()),
            settings_manager: Some(manager),
            ..Default::default()
        })
        .await
        else {
            panic!("session creation must reject a newer policy version");
        };
        assert_eq!(error.to_string(), expected.to_string());
        assert_eq!(
            fs::read(&paths.managed_settings).expect("read managed settings"),
            policy
        );
    })
    .await;
}
