//! `SettingsManager::update_project_permissions` 的选择性持久化。
//!
//! 第 1 周的「总是允许（项目）」写回只能改 `permissions` 一个键；磁盘上的其它字段与
//! 键序必须保留，否则会覆盖用户/外部工具的修改。

use std::path::PathBuf;
use std::sync::Arc;

use kiana_config::settings::permissions::append_permission_rule;
use kiana_config::settings::{
    FileSettingsStorage, SettingsManager, SettingsManagerCreateOptions, SettingsScope,
    SettingsStorage,
};
use kiana_json::js_object::stringify_pretty;
use kiana_policy::{
    PermissionEngine, PermissionFlags, PermissionRule, RuleDecision, parse_rule_spec,
};
use serde_json::{Value, json};

const TRUSTED_PROJECT: SettingsManagerCreateOptions = SettingsManagerCreateOptions {
    project_trusted: Some(true),
};

/// 项目 settings 文件加载失败（损坏 JSON）时，写回必须失败而不是「报告成功但没写」。
#[tokio::test]
async fn project_permission_writeback_fails_when_the_project_file_cannot_be_loaded() {
    let dir = tempfile::tempdir().expect("temp");
    let agent_dir = dir.path().join("agent");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::create_dir_all(project.join(".kiana")).expect("project config dir");
    let path = project.join(".kiana/settings.json");
    std::fs::write(&path, "{ not valid json").expect("seed corrupt project settings");

    let storage = Arc::new(FileSettingsStorage::new(
        &project.to_string_lossy(),
        &agent_dir.to_string_lossy(),
    ));
    let manager = SettingsManager::from_storage_with_options(storage.clone(), TRUSTED_PROJECT);

    let error = manager
        .update_project_permissions(|current| {
            let mut permissions = current.cloned().unwrap_or_else(|| json!({}));
            kiana_config::settings::permissions::append_rule_to_permissions(
                &mut permissions,
                &json!({"tool": "edit", "decision": "allow"}),
            )
            .expect("append rule");
            permissions
        })
        .expect_err("a corrupt project file must fail the writeback");
    assert!(
        error.message().contains("failed to load"),
        "unexpected error: {error}"
    );

    // 损坏的文件不能被覆盖。
    assert_eq!(
        std::fs::read_to_string(&path).expect("read project settings"),
        "{ not valid json"
    );
    // 内存里也不能出现这条规则（否则调用方会误以为已持久化）。
    assert!(manager.project_permissions().is_none());

    // 模拟重启：规则不存在，仍然需要重新批准。
    let restarted = SettingsManager::from_storage_with_options(storage, TRUSTED_PROJECT);
    assert!(restarted.project_permissions().is_none());
    assert!(!restarted.drain_errors().is_empty());
}

#[tokio::test]
async fn project_permission_writeback_preserves_other_fields_and_key_order() {
    let dir = tempfile::tempdir().expect("temp");
    let agent_dir = dir.path().join("agent");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::create_dir_all(project.join(".kiana")).expect("project config dir");
    let path = project.join(".kiana/settings.json");
    std::fs::write(
        &path,
        r#"{
  "theme": "dark",
  "permissions": {
    "mode": "default",
    "rules": [{"tool": "read", "decision": "allow"}]
  },
  "lastChangelogVersion": "1.0.0"
}"#,
    )
    .expect("seed project settings");

    let storage = Arc::new(FileSettingsStorage::new(
        &project.to_string_lossy(),
        &agent_dir.to_string_lossy(),
    ));
    let manager = SettingsManager::from_storage_with_options(storage, TRUSTED_PROJECT);
    manager
        .update_project_permissions(|current| {
            let mut permissions = current.cloned().unwrap_or_else(|| json!({}));
            kiana_config::settings::permissions::append_rule_to_permissions(
                &mut permissions,
                &json!({"command": ["git", "status"], "decision": "allow"}),
            )
            .expect("append rule");
            permissions
        })
        .expect("write project permissions");
    manager.flush().await;

    let text = std::fs::read_to_string(&path).expect("read project settings");
    let theme_index = text.find("\"theme\"").expect("theme");
    let permissions_index = text.find("\"permissions\"").expect("permissions");
    let changelog_index = text.find("\"lastChangelogVersion\"").expect("changelog");
    assert!(
        theme_index < permissions_index && permissions_index < changelog_index,
        "key order changed:\n{text}"
    );
    let value: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["permissions"]["mode"], json!("default"));
    assert_eq!(
        value["permissions"]["rules"]
            .as_array()
            .expect("rules")
            .len(),
        2
    );
    assert_eq!(
        manager.project_permissions().expect("project permissions")["rules"]
            .as_array()
            .expect("rules")
            .len(),
        2
    );

    // 额外确认 storage 的 project scope 与 manager 看到的是同一份文件（避免测试误用
    // global 作用域）。
    let mut seen = String::new();
    FileSettingsStorage::new(&project.to_string_lossy(), &agent_dir.to_string_lossy())
        .with_lock(SettingsScope::Project, &mut |current| {
            seen = current.unwrap_or_default().to_string();
            Ok(None)
        })
        .expect("read project scope");
    assert_eq!(seen, text);
}

/// `/permissions` 面板的 User 作用域：全局写回只改 `permissions`，保留其它键与键序。
#[tokio::test]
async fn global_permission_writeback_preserves_other_fields_and_key_order() {
    let dir = tempfile::tempdir().expect("temp");
    let agent_dir = dir.path().join("agent");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::create_dir_all(&project).expect("project");
    let global_path = agent_dir.join("settings.json");
    std::fs::write(
        &global_path,
        r#"{
  "theme": "dark",
  "permissions": {
    "mode": "read-only"
  },
  "lastChangelogVersion": "1.0.0"
}"#,
    )
    .expect("seed global settings");

    let storage = Arc::new(FileSettingsStorage::new(
        &project.to_string_lossy(),
        &agent_dir.to_string_lossy(),
    ));
    let manager = SettingsManager::from_storage(storage);
    manager
        .update_global_permissions(|current| {
            let mut permissions = current.cloned().unwrap_or_else(|| json!({}));
            permissions["rules"] = json!([{"tool": "read", "decision": "allow"}]);
            permissions
        })
        .expect("write global permissions");
    manager.flush().await;

    let text = std::fs::read_to_string(&global_path).expect("read global settings");
    let theme_index = text.find("\"theme\"").expect("theme");
    let permissions_index = text.find("\"permissions\"").expect("permissions");
    let changelog_index = text.find("\"lastChangelogVersion\"").expect("changelog");
    assert!(
        theme_index < permissions_index && permissions_index < changelog_index,
        "key order changed:\n{text}"
    );
    let value: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["permissions"]["mode"], json!("read-only"));
    assert_eq!(value["permissions"]["rules"][0]["tool"], json!("read"));
}

/// Local 作用域的读改写：`update_permissions_file` 只在有改动时写盘，并保留其它键。
#[test]
fn local_permission_update_preserves_other_fields_and_skips_noop_writes() {
    let dir = tempfile::tempdir().expect("temp");
    let path = dir.path().join("settings.local.json");
    std::fs::write(
        &path,
        r#"{
  "theme": "dark",
  "permissions": {
    "addDirs": ["/tmp/extra"]
  }
}"#,
    )
    .expect("seed local settings");

    let changed =
        kiana_config::settings::permissions::update_permissions_file(&path, |permissions| {
            let object = permissions.as_object_mut().expect("permissions object");
            object.insert("mode".to_string(), json!("accept-edits"));
            Ok(true)
        })
        .expect("update local permissions");
    assert!(changed);

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
    assert_eq!(value["theme"], json!("dark"));
    assert_eq!(value["permissions"]["mode"], json!("accept-edits"));
    assert_eq!(value["permissions"]["addDirs"][0], json!("/tmp/extra"));

    let before = std::fs::read_to_string(&path).expect("read");
    let changed =
        kiana_config::settings::permissions::update_permissions_file(&path, |_permissions| {
            Ok(false)
        })
        .expect("no-op update");
    assert!(!changed);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
}

#[tokio::test]
async fn committed_permissions_track_the_actual_file_write() {
    let dir = tempfile::tempdir().expect("temp");
    let agent = dir.path().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    let file = agent.join("settings.json");
    let initial = json!({"permissions": {"addDirs": ["old"]}, "theme": "dark"});
    std::fs::write(&file, initial.to_string()).unwrap();
    let manager = SettingsManager::create(&dir.path().to_string_lossy(), &agent.to_string_lossy());
    let expected = manager.get_global_settings().raw("permissions");
    let next = json!({"addDirs": ["new"]});

    let mut perms = std::fs::metadata(&file).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&file, perms).unwrap();
    assert!(
        manager
            .commit_permissions(SettingsScope::Global, expected.clone(), next.clone())
            .await
            .is_err()
    );
    assert_eq!(manager.get_global_settings().raw("permissions"), expected);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap(),
        initial
    );

    #[cfg(unix)]
    let perms = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::Permissions::from_mode(0o600)
    };
    #[cfg(not(unix))]
    let perms = {
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(false);
        perms
    };
    std::fs::set_permissions(&file, perms).unwrap();
    manager
        .commit_permissions(SettingsScope::Global, expected, next.clone())
        .await
        .unwrap();
    assert_eq!(
        manager.get_global_settings().raw("permissions"),
        Some(next.clone())
    );
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        persisted,
        json!({"settingsVersion": 1, "permissions": next, "theme": "dark"})
    );
}

#[tokio::test]
async fn first_settings_writer_merges_a_file_created_before_it_acquires_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    let file = agent.join("settings.json");
    let manager = SettingsManager::create(&dir.path().to_string_lossy(), &agent.to_string_lossy());
    let independent = r#"{"permissions":{"addDirs":["/outside"]}}"#;
    std::fs::write(&file, independent).unwrap();

    manager.set_theme("dark".to_string());
    assert!(
        manager.drain_errors()[0]
            .message()
            .contains("settings_conflict")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), independent);

    manager.reload().await;
    manager.set_theme("dark".to_string());
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(persisted["theme"], "dark");
    assert_eq!(persisted["permissions"], json!({"addDirs": ["/outside"]}));
}

#[cfg(unix)]
#[tokio::test]
async fn committed_global_permissions_preserve_existing_settings_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    let target = dir.path().join("linked-settings.json");
    std::fs::write(&target, r#"{"theme":"dark"}"#).unwrap();
    let link = agent.join("settings.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let manager = SettingsManager::create(&dir.path().to_string_lossy(), &agent.to_string_lossy());
    let next = json!({"addDirs": ["/outside"]});
    manager
        .commit_permissions(SettingsScope::Global, None, next.clone())
        .await
        .unwrap();
    assert_eq!(std::fs::read_link(link).unwrap(), target);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(target).unwrap()).unwrap();
    assert_eq!(
        persisted,
        json!({"settingsVersion": 1, "theme": "dark", "permissions": next})
    );
}

#[test]
fn glob_and_domain_rule_roundtrip() {
    let workspace = tempfile::tempdir().expect("workspace");
    let cwd = workspace.path();
    let flags = PermissionFlags::default();
    // 文本简写需要由 allow 数组提供决策，写回时则由对象携带显式 decision。
    let settings = json!({"allow": ["Read(./src/**)", "WebFetch(domain:example.com)"]});
    let engine = PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &flags)
        .expect("permission engine");
    let mut rules = engine.policy().rules;
    assert_eq!(rules.len(), 2);

    let glob_value = rules[0].to_settings_value();
    assert_eq!(
        glob_value.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["glob", "actions", "decision"]
    );
    assert_eq!(glob_value["glob"], "./src/**");
    assert_eq!(glob_value["actions"], json!(["read"]));
    assert_eq!(glob_value["decision"], "allow");
    assert_eq!(rules[0].display_text(), "glob:actions=read:./src/**");

    let domain_value = rules[1].to_settings_value();
    assert_eq!(
        domain_value.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["domain", "decision"]
    );
    assert_eq!(domain_value["domain"], "example.com");
    assert_eq!(domain_value["decision"], "allow");
    assert_eq!(rules[1].display_text(), "domain:example.com");

    let mut legacy_rules = [
        PermissionRule::tool("read", RuleDecision::Allow),
        PermissionRule::command(vec!["git".into(), "status".into()], RuleDecision::Allow),
        PermissionRule::PathPrefix {
            prefix: PathBuf::from("generated"),
            actions: None,
            decision: RuleDecision::Allow,
            reason: None,
        },
        PermissionRule::ExactArgv {
            argv: vec!["ls".into(), "-la".into()],
            decision: RuleDecision::Allow,
            reason: None,
        },
    ];
    let [tool_value, command_value, path_value, argv_value] = legacy_rules
        .each_ref()
        .map(PermissionRule::to_settings_value);
    assert_eq!(tool_value["tool"], "read");
    assert_eq!(command_value["command"], json!(["git", "status"]));
    assert_eq!(path_value["path"], "generated");
    assert_eq!(argv_value["argv"], json!(["ls", "-la"]));

    let path = cwd.join("settings.json");
    let values = [
        glob_value,
        domain_value,
        tool_value,
        command_value,
        path_value,
        argv_value,
    ];
    for (index, value) in values.iter().enumerate() {
        append_permission_rule(&path, value).expect("append rule");
        let text = std::fs::read_to_string(&path).expect("read settings");
        let expected = json!({"permissions": {"rules": &values[..=index]}});
        assert_eq!(text, stringify_pretty(&expected, 2));
    }

    let text = std::fs::read_to_string(&path).expect("read settings before duplicate");
    assert!(!text.ends_with('\n'));
    append_permission_rule(&path, &values[0]).expect("append duplicate glob rule");
    let reloaded_text = std::fs::read_to_string(&path).expect("read settings after duplicate");
    assert_eq!(reloaded_text, text);

    let reloaded: Value = serde_json::from_str(&reloaded_text).expect("settings JSON");
    let reloaded_engine =
        PermissionEngine::from_settings_and_flags(cwd, reloaded.get("permissions"), &flags)
            .expect("reloaded permission engine");
    // 旧路径前缀在引擎加载时相对于工作区根解析，磁盘上的值仍是相对路径。
    legacy_rules[2] = PermissionRule::path(cwd.join("generated"), RuleDecision::Allow);
    rules.extend(legacy_rules);
    assert_eq!(reloaded_engine.policy().rules, rules);

    for spec in ["Read(./src/**)", "WebFetch(domain:example.com)"] {
        let original = parse_rule_spec(spec, RuleDecision::Allow)
            .rule
            .expect("rule");
        let outcome = parse_rule_spec(&original.display_text(), RuleDecision::Allow);
        assert!(outcome.diagnostics.is_empty());
        assert_eq!(outcome.rule, Some(original));
    }
}

#[cfg(unix)]
#[test]
fn failed_write_leaves_original_intact() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = tempfile::tempdir().expect("workspace");
    let parent = workspace.path().join(".kiana");
    std::fs::create_dir(&parent).expect("settings directory");
    let path = parent.join("settings.local.json");
    let original = r#"{
  "theme": "dark",
  "permissions": {"rules": []}
}
"#;
    std::fs::write(&path, original).expect("seed local settings");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555))
        .expect("make settings directory read-only");

    // 有 DAC override 权限的进程可能仍能写入，先探测目录权限是否真的生效。
    let probe = std::fs::write(parent.join("probe"), b"probe");
    if probe.is_ok() {
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755))
            .expect("restore settings directory permissions");
        eprintln!("Skipping read-only directory check: write probe succeeded");
        return;
    }

    let result = append_permission_rule(&path, &json!({"tool": "read", "decision": "allow"}));
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755))
        .expect("restore settings directory permissions");
    assert_eq!(
        probe.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(result.is_err());
    assert_eq!(
        std::fs::read_to_string(&path).expect("read local settings"),
        original
    );
}
