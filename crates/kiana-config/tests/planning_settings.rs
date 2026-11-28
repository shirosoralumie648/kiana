use std::fs;
use std::path::{Path, PathBuf};

use kiana_config::settings::schema::{Settings, SettingsInput, validate_settings_schema};
use kiana_config::settings::strict::{Severity, StrictDiagnosticKind};
use kiana_config::settings::{
    ConfigLayersError, ConfigPaths, PlanApprovalChoice, PlanApprovalSettings, PlanContextInject,
    PlanContextSettings, PlanMode, PlanTracking, SettingsManager, SettingsManagerCreateOptions,
};
use kiana_json::{parse, sort_js_keys, stringify};
use serde_json::{Value, json};

struct Fixture {
    dir: tempfile::TempDir,
    cwd: PathBuf,
    agent_dir: PathBuf,
    paths: ConfigPaths,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("workspace");
        let agent_dir = dir.path().join("agent");
        fs::create_dir_all(cwd.join(".kiana")).unwrap();
        fs::create_dir_all(&agent_dir).unwrap();
        let paths = ConfigPaths {
            system_dir: dir.path().join("system"),
            managed_settings: dir.path().join("managed.json"),
            enterprise_settings: dir.path().join("enterprise.json"),
            user_settings: agent_dir.join("settings.json"),
        };
        Self {
            dir,
            cwd,
            agent_dir,
            paths,
        }
    }

    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            self.cwd.to_str().unwrap(),
            self.agent_dir.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &self.paths,
        )
    }

    fn write_user(&self, value: Value) {
        write(&self.paths.user_settings, value);
    }
}

fn write(path: &Path, value: Value) {
    fs::write(path, stringify(&value)).unwrap();
}

#[test]
fn planning_defaults() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let planning = manager.get_planning_settings();
    assert_eq!(planning.plan_mode, PlanMode::Approval);
    assert_eq!(planning.tracking, PlanTracking::UpdatePlan);
    assert_eq!(planning.plans_directory, fixture.agent_dir.join("plans"));
    assert!(!planning.plans_directory.exists());
    assert_eq!(planning.max_in_progress, 1);
    assert!(planning.require_reconcile);
    assert_eq!(
        planning.context,
        PlanContextSettings {
            inject: PlanContextInject::Auto,
            max_steps: 20,
            include_completed: false
        }
    );
    assert_eq!(
        planning.approval,
        PlanApprovalSettings {
            ttl_seconds: 600,
            clear_context_on_accept: false,
            default_choice: PlanApprovalChoice::KeepPlanning,
        }
    );
    assert!(planning.read_only_shell.enabled);
    assert_eq!(
        planning.read_only_shell.allow,
        [
            "git status",
            "git diff",
            "git log",
            "git show",
            "git branch",
            "git rev-parse",
            "ls",
            "pwd",
            "cat",
            "head",
            "tail",
            "rg",
            "grep",
            "find",
            "sed -n",
            "wc",
            "file",
            "stat",
            "date",
        ]
    );
    assert_eq!(
        planning.read_only_shell.deny,
        [
            "rm",
            "rmdir",
            "mv",
            "cp",
            "dd",
            "tee",
            "truncate",
            "chmod",
            "chown",
            "kill",
            "pkill",
            "sudo",
            "git commit",
            "git push",
            "git checkout",
            "git reset",
            "git clean",
            "git stash",
            "npm",
            "pnpm",
            "yarn",
            "cargo build",
            "cargo run",
            "cargo test",
            "cargo check",
            "cargo install",
        ]
    );
    assert!(manager.resolved().diagnostics().is_empty());
}

#[test]
fn planning_render_is_byte_stable() {
    let fixture = Fixture::new();
    fs::write(
        &fixture.paths.user_settings,
        r#"{
        "planning": {
            "planMode": "strict",
            "readOnlyShell": {"enabled": true, "allow": ["git status"]},
            "plansDirectory": null,
            "context": {"maxSteps": 20.0, "inject": "always"},
            "approval": {"clearContextOnAccept": true, "ttlSeconds": 600}
        }
    }"#,
    )
    .unwrap();
    let first_load = fixture.manager();
    let resolved = first_load.resolved();
    assert!(resolved.diagnostics().is_empty());
    let raw = &resolved.value()["planning"];
    assert_eq!(raw["plansDirectory"], Value::Null);
    assert!(
        first_load
            .get_planning_settings()
            .approval
            .clear_context_on_accept
    );

    let render = |raw: &Value| stringify(&sort_js_keys(raw));
    let first = render(raw);
    let second = render(&fixture.manager().resolved().value()["planning"]);
    let expected = r#"{"planMode":"strict","readOnlyShell":{"enabled":true,"allow":["git status"]},"plansDirectory":null,"context":{"maxSteps":20,"inject":"always"},"approval":{"clearContextOnAccept":true,"ttlSeconds":600}}"#;
    assert_eq!(first, second);
    assert_eq!(first, render(&parse(expected).unwrap()));
    assert_eq!(first, expected);
    assert!(SettingsInput::known_keys().contains(&"planning"));
    assert!(Settings::known_keys().contains(&"planning"));

    let published = kiana_config::settings::schema_meta::generate_settings_schema();
    let properties = &published["properties"]["planning"]["properties"];
    assert_eq!(
        properties["plansDirectory"]["type"],
        json!(["string", "null"])
    );
    assert_eq!(properties["maxInProgress"]["minimum"], 1);
    assert_eq!(properties["maxInProgress"]["maximum"], 4);
    assert_eq!(
        properties["context"]["properties"]["maxSteps"]["maximum"],
        100
    );
    assert_eq!(
        properties["approval"]["properties"]["ttlSeconds"]["maximum"],
        86_400
    );
}

#[test]
fn planning_layers_merge_and_managed_lock() {
    let fixture = Fixture::new();
    write(
        &fixture.paths.managed_settings,
        json!({"planning": {
            "planMode": "strict", "tracking": "todo_write", "requireReconcile": false,
            "readOnlyShell": {"allow": ["git log", "git log"], "deny": ["rm"]}
        }}),
    );
    fixture.write_user(json!({"planning": {
        "planMode": "advisory", "tracking": "task_tools", "maxInProgress": 2,
        "readOnlyShell": {"allow": ["rg", "git log"], "deny": ["git push"]}
    }}));
    write(
        &fixture.cwd.join(".kiana/settings.json"),
        json!({"planning": {
            "tracking": "update_plan", "maxInProgress": 3, "context": {"maxSteps": 5},
            "readOnlyShell": {"allow": ["git diff"], "deny": ["rm", "npm"]}
        }}),
    );
    write(
        &fixture.cwd.join(".kiana/settings.local.json"),
        json!({"planning": {
            "planMode": "off", "maxInProgress": 4,
            "readOnlyShell": {"allow": ["rg", "git status"], "deny": ["git push", "cargo run"]}
        }}),
    );
    let manager = fixture.manager();
    let plan = manager.get_planning_settings();
    assert_eq!(plan.plan_mode, PlanMode::Strict);
    assert_eq!(plan.tracking, PlanTracking::UpdatePlan);
    assert_eq!(plan.max_in_progress, 4);
    assert!(!plan.require_reconcile);
    assert_eq!(plan.context.max_steps, 5);
    assert_eq!(
        plan.read_only_shell.allow,
        ["git log", "rg", "git diff", "git status"]
    );
    assert_eq!(
        plan.read_only_shell.deny,
        ["rm", "git push", "npm", "cargo run"]
    );
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["planning"]["planMode"], "strict");
    assert_eq!(
        resolved.origin("planning.planMode").unwrap().as_str(),
        "managed"
    );
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    for (diagnostic, source) in diagnostics.iter().zip(["user", "local"]) {
        assert_eq!(diagnostic.code, "planning.managed_locked");
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.key_path, "planning.planMode");
        assert!(diagnostic.message.contains(source));
    }

    write(
        &fixture.paths.managed_settings,
        json!({"planning": {"tracking": "todo_write"}}),
    );
    write(
        &fixture.cwd.join(".kiana/settings.local.json"),
        json!({"planning": {"planMode": "strict"}}),
    );
    let manager = fixture.manager();
    assert_eq!(manager.get_planning_settings().plan_mode, PlanMode::Strict);
    assert!(manager.resolved().diagnostics().is_empty());
}

#[test]
fn planning_invalid_values_fall_back_with_diagnostics() {
    let fixture = Fixture::new();
    let defaults = fixture.manager().get_planning_settings();
    for (planning, key, code) in [
        (
            json!({"planMode": "turbo"}),
            "planMode",
            "planning.invalid_value",
        ),
        (
            json!({"context": {"maxSteps": 0}}),
            "context.maxSteps",
            "planning.invalid_value",
        ),
        (
            json!({"approval": {"ttlSeconds": 10}}),
            "approval.ttlSeconds",
            "planning.invalid_value",
        ),
        (
            json!({"maxInProgress": 0}),
            "maxInProgress",
            "planning.invalid_value",
        ),
        (
            json!({"plansDirectory": "../outside"}),
            "plansDirectory",
            "planning.plans_directory_outside_workspace",
        ),
        (
            json!({"plansDirectory": "/etc/plans"}),
            "plansDirectory",
            "planning.plans_directory_outside_workspace",
        ),
        (json!({"foo": 1}), "foo", "planning.unknown_key"),
        (
            json!({"readOnlyShell": {"allow": [1, false]}}),
            "readOnlyShell.allow",
            "planning.invalid_value",
        ),
        (
            json!({"context": {"maxSteps": 1.5}}),
            "context.maxSteps",
            "planning.invalid_value",
        ),
        (
            json!({"approval": {"ttlSeconds": 86_401}}),
            "approval.ttlSeconds",
            "planning.invalid_value",
        ),
    ] {
        fixture.write_user(json!({"planning": planning}));
        let manager = fixture.manager();
        assert!(manager.resolve_error().is_none());
        assert_eq!(manager.get_planning_settings(), defaults, "{key}");
        let resolved = manager.resolved();
        let diagnostics = resolved.diagnostics();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.severity, Severity::Warning);
        let path = format!("planning.{key}");
        assert_eq!(diagnostic.key_path, path);
        assert!(diagnostic.message.contains(&path), "{diagnostic:?}");
        if key == "planMode" {
            assert!(
                diagnostic
                    .message
                    .contains(r#""off", "advisory", "approval", "strict""#)
            );
        }
    }
    assert!(validate_settings_schema(&json!({"planning": {"maxInProgress": 5}})).is_err());
    assert!(validate_settings_schema(&json!({"planning": {"maxInProgress": 4.0}})).is_ok());
}

#[tokio::test]
async fn planning_strict_schema_rejects_unknown_managed_key() {
    let fixture = Fixture::new();
    let raw = json!({"planning": {"context": {"typo": true}}});
    write(&fixture.paths.managed_settings, raw.clone());
    let manager = fixture.manager();
    let error = manager
        .resolve_error()
        .expect("managed planning schema must reject unknown keys");
    let ConfigLayersError::UnknownPolicyPlanningKey(diagnostic) = &error else {
        panic!("unexpected error: {error}");
    };
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.code, "planning.unknown_key");
    assert_eq!(diagnostic.file, fixture.paths.managed_settings);
    assert!(error.to_string().contains("planning.context.typo"));

    fs::remove_file(&fixture.paths.managed_settings).unwrap();
    fixture.write_user(raw);
    manager.reload().await;
    assert!(manager.resolve_error().is_none());
    let resolved = manager.resolved();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_eq!(resolved.diagnostics()[0].code, "planning.unknown_key");
    assert_eq!(resolved.diagnostics()[0].severity, Severity::Warning);
}

#[test]
fn planning_invalid_values_report_each_key_once_across_layers() {
    let fixture = Fixture::new();
    fixture.write_user(json!({"planning": {"context": {"maxSteps": -1}}}));
    write(
        &fixture.cwd.join(".kiana/settings.local.json"),
        json!({"planning": {"context": {"maxSteps": "invalid", "includeCompleted": true}}}),
    );
    let manager = fixture.manager();
    let context = manager.get_planning_settings().context;
    assert_eq!(context.max_steps, 20);
    assert!(context.include_completed);
    let resolved = manager.resolved();
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].key_path, "planning.context.maxSteps");
    assert_eq!(diagnostics[0].code, "planning.invalid_value");
}

#[test]
fn planning_plans_directory_accepts_workspace_and_agent_roots() {
    let fixture = Fixture::new();
    let extra = fixture.dir.path().join("extra");
    fs::create_dir(&extra).unwrap();
    for (directory, expected) in [
        ("nested/plans".into(), fixture.cwd.join("nested/plans")),
        (
            fixture.agent_dir.join("custom").display().to_string(),
            fixture.agent_dir.join("custom"),
        ),
        (
            extra.join("plans").display().to_string(),
            extra.join("plans"),
        ),
    ] {
        fixture.write_user(json!({
            "permissions": {"workspaceRoots": [extra]},
            "planning": {"plansDirectory": directory}
        }));
        let manager = fixture.manager();
        assert_eq!(manager.get_planning_settings().plans_directory, expected);
        assert!(manager.resolved().diagnostics().is_empty());
        assert!(!expected.exists());
    }

    fixture.write_user(json!({"planning": {"plansDirectory": "nested/plans"}}));
    write(
        &fixture.cwd.join(".kiana/settings.local.json"),
        json!({"planning": {"plansDirectory": null}}),
    );
    let manager = fixture.manager();
    assert_eq!(
        manager.get_planning_settings().plans_directory,
        fixture.agent_dir.join("plans")
    );
    assert!(manager.resolved().diagnostics().is_empty());
}

#[cfg(unix)]
#[test]
fn planning_plans_directory_rejects_symlink_escape() {
    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, fixture.cwd.join("outside-link")).unwrap();
    fixture.write_user(json!({"planning": {"plansDirectory": "outside-link/new/plans"}}));
    let manager = fixture.manager();
    assert_eq!(
        manager.get_planning_settings().plans_directory,
        fixture.agent_dir.join("plans")
    );
    let resolved = manager.resolved();
    assert_eq!(resolved.diagnostics().len(), 1);
    assert_eq!(
        resolved.diagnostics()[0].code,
        "planning.plans_directory_outside_workspace"
    );
}

#[test]
fn legacy_permission_mode_plan_maps_to_read_only_and_warns_once() {
    let fixture = Fixture::new();
    write(
        &fixture.paths.managed_settings,
        json!({"permissions": {"mode": "plan"}}),
    );
    fixture.write_user(json!({"permissions": {"mode": "plan"}}));
    let manager = fixture.manager();
    assert_eq!(
        manager.get_planning_settings().plan_mode,
        PlanMode::Approval
    );
    let resolved = manager.resolved();
    assert_eq!(resolved.value()["permissions"]["mode"], "read-only");
    assert_eq!(
        manager.get_global_settings().raw("permissions").unwrap()["mode"],
        "plan"
    );
    let diagnostics = resolved.diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].kind, StrictDiagnosticKind::DeprecatedKey);
    assert_eq!(diagnostics[0].severity, Severity::Warning);
    assert_eq!(
        diagnostics[0].message,
        r#"warning: permissions.mode "plan" is deprecated; use planning.planMode"#
    );
}

#[test]
fn legacy_permission_mode_plan_keeps_explicit_planning_and_plain_read_only_is_quiet() {
    let fixture = Fixture::new();
    fixture.write_user(json!({"permissions": {"mode": "plan"}, "planning": {"planMode": "off"}}));
    let manager = fixture.manager();
    assert_eq!(manager.get_planning_settings().plan_mode, PlanMode::Off);
    assert_eq!(
        manager.resolved().value()["permissions"]["mode"],
        "read-only"
    );
    for permissions in [json!({}), json!({"mode": "read-only"})] {
        fixture.write_user(json!({"permissions": permissions}));
        let manager = fixture.manager();
        assert_eq!(
            manager.get_planning_settings().plan_mode,
            PlanMode::Approval
        );
        assert!(manager.resolved().diagnostics().is_empty());
        assert!(manager.drain_errors().is_empty());
    }
}
