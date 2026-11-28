mod common;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run};
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{
    ConfigPaths, FingerprintExpectation, SettingsManager, SettingsManagerCreateOptions,
    SettingsScope,
};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_hooks::{HookAuditOutcome, HookEvent, HookSource, TrustHasher};
use serde_json::{Value, json};

const POLICY_LAYERS: [ConfigLayerSource; 3] = [
    ConfigLayerSource::System,
    ConfigLayerSource::Managed,
    ConfigLayerSource::Enterprise,
];
const NON_POLICY_LAYERS: [ConfigLayerSource; 3] = [
    ConfigLayerSource::User,
    ConfigLayerSource::Project,
    ConfigLayerSource::Local,
];
const NEW_EVENTS: [HookEvent; 4] = [
    HookEvent::SubagentStart,
    HookEvent::SubagentStop,
    HookEvent::PermissionRequest,
    HookEvent::Notification,
];

struct Fixture {
    root: tempfile::TempDir,
    paths: ConfigPaths,
    cwd: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let paths = ConfigPaths {
            system_dir: dir.join("system"),
            managed_settings: dir.join("managed.json"),
            enterprise_settings: dir.join("enterprise.json"),
            user_settings: dir.join("settings.json"),
        };
        let cwd = dir.join("project");
        Self { root, paths, cwd }
    }

    fn write(&self, source: ConfigLayerSource, value: Value) {
        let path = source.standard_path_with(&self.paths, &self.cwd).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, kiana_json::stringify(&value)).unwrap();
    }

    fn manager(&self, trusted: bool) -> SettingsManager {
        let cwd = self.cwd.to_str().unwrap();
        let agent_dir = self.root.path().to_str().unwrap();
        let store = ProjectTrustStore::new(agent_dir);
        store.set(cwd, Some(trusted)).unwrap();
        SettingsManager::create_with_config_paths(
            cwd,
            agent_dir,
            SettingsManagerCreateOptions {
                project_trusted: store.get(cwd).unwrap(),
            },
            &self.paths,
        )
    }

    async fn start(&self, trusted: bool) -> Harness {
        self.start_with_manager(self.manager(trusted)).await
    }

    async fn start_with_manager(&self, settings_manager: SettingsManager) -> Harness {
        let harness = create_harness(HarnessOptions {
            settings_manager: Some(settings_manager),
            ..Default::default()
        })
        .await;
        harness.session.run_session_start_hook("startup").await;
        harness
    }

    fn populate_layers(&self) {
        for source in POLICY_LAYERS.into_iter().chain(NON_POLICY_LAYERS) {
            self.write(
                source,
                start_hook(&command(&format!(": {}", source.as_str()))),
            );
        }
    }
}

fn command(value: &str) -> Value {
    json!({"type": "command", "command": value})
}

fn approval_hash(event: HookEvent, handler: &Value) -> String {
    TrustHasher::default().hash(event, None, handler).unwrap()
}

fn start_hook(handler: &Value) -> Value {
    json!({"hooks": {"SessionStart": [{"hooks": [handler]}]}})
}

fn event_hooks(events: &[HookEvent], command_text: &str) -> Value {
    let hooks = events
        .iter()
        .map(|event| {
            (
                event.as_str().to_owned(),
                json!([{"hooks": [command(command_text)]}]),
            )
        })
        .collect::<serde_json::Map<String, Value>>();
    json!({"hooks": hooks})
}

fn runs(harness: &Harness) -> Vec<(String, String)> {
    harness
        .session
        .hook_audit_records()
        .into_iter()
        .map(|record| {
            assert_eq!(record.event, HookEvent::SessionStart);
            assert_eq!(record.outcome, HookAuditOutcome::Success);
            (record.source.as_str().to_owned(), record.summary)
        })
        .collect()
}

fn pending(harness: &Harness) -> Vec<String> {
    harness
        .session
        .settings_config_diagnostics()
        .into_iter()
        .filter(|message| message.contains("pendingApproval"))
        .collect()
}

fn source_names(runs: &[(String, String)]) -> Vec<&str> {
    runs.iter().map(|(source, _)| source.as_str()).collect()
}

#[tokio::test]
async fn non_policy_disable_all_hooks_keeps_managed_running() {
    run(async {
        for source in NON_POLICY_LAYERS {
            let fixture = Fixture::new();
            fixture.populate_layers();
            let mut settings = start_hook(&command(": disabled"));
            settings["disableAllHooks"] = json!(true);
            fixture.write(source, settings);
            let harness = fixture.start(true).await;
            assert_eq!(
                harness.session.settings_config_origin("disableAllHooks"),
                Some(source)
            );
            assert_eq!(source_names(&runs(&harness)), ["managed"; 3]);
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn policy_disable_all_hooks_blocks_including_managed() {
    run(async {
        for source in POLICY_LAYERS {
            let fixture = Fixture::new();
            fixture.populate_layers();
            let mut settings = start_hook(&command(": disabled"));
            settings["disableAllHooks"] = json!(true);
            fixture.write(source, settings);
            let mut local = start_hook(&command(": local"));
            local["disableAllHooks"] = json!(false);
            fixture.write(ConfigLayerSource::Local, local);
            let harness = fixture.start(true).await;
            assert_eq!(
                harness.session.settings_config_origin("disableAllHooks"),
                Some(source)
            );
            assert!(runs(&harness).is_empty());
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn non_policy_disable_all_hooks_false_restores() {
    run(async {
        let fixture = Fixture::new();
        fixture.populate_layers();
        let manager = fixture.manager(true);
        for (disabled, expected) in [(true, 3), (false, 6)] {
            manager
                .set_value(
                    SettingsScope::Global,
                    "disableAllHooks",
                    json!(disabled),
                    &FingerprintExpectation::Any,
                )
                .unwrap();
            let harness = fixture.start_with_manager(manager.clone()).await;
            assert_eq!(runs(&harness).len(), expected);
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn managed_only_runs_all_policy_layers() {
    run(async {
        let fixture = Fixture::new();
        fixture.populate_layers();
        let mut settings = start_hook(&command(": managed"));
        settings["allowManagedHooksOnly"] = json!(true);
        fixture.write(ConfigLayerSource::Managed, settings);
        for trusted in [false, true] {
            let harness = fixture.start(trusted).await;
            let actual = runs(&harness);
            assert_eq!(source_names(&actual), ["managed"; 3]);
            assert_eq!(
                actual
                    .iter()
                    .map(|(_, command)| command.as_str())
                    .collect::<Vec<_>>(),
                [": system", ": managed", ": enterprise"]
            );
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn managed_runs_last_in_matching_order() {
    run(async {
        let fixture = Fixture::new();
        fixture.populate_layers();
        let harness = fixture.start(true).await;
        assert_eq!(
            source_names(&runs(&harness)),
            ["local", "project", "user", "managed", "managed", "managed"]
        );
        let audit = harness.session.hook_audit_records();
        assert!(matches!(audit[3].source, HookSource::Managed));
        assert_eq!(audit[3].source.priority(), 3);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn managed_hook_bypasses_content_approval() {
    run(async {
        let fixture = Fixture::new();
        fixture.write(
            ConfigLayerSource::User,
            json!({"hooksRequireApproval": true}),
        );
        fixture.write(
            ConfigLayerSource::Enterprise,
            start_hook(&command(": managed")),
        );
        let harness = fixture.start(false).await;
        assert_eq!(source_names(&runs(&harness)), ["managed"]);
        assert!(pending(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unapproved_hook_is_pending_and_does_not_run() {
    run(async {
        let fixture = Fixture::new();
        let handler = command(": project");
        let mut project = start_hook(&handler);
        project["hookTrust"] = json!([approval_hash(HookEvent::SessionStart, &handler)]);
        fixture.write(ConfigLayerSource::Project, project);
        fixture.write(
            ConfigLayerSource::Local,
            json!({"hookTrust": [
                approval_hash(HookEvent::SessionStart, &handler)
            ]}),
        );
        fixture.write(
            ConfigLayerSource::User,
            json!({"hooksRequireApproval": true}),
        );
        let harness = fixture.start(true).await;
        assert!(runs(&harness).is_empty());
        let messages = pending(&harness);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("project hook at hooks.SessionStart.0.hooks.0"));
        let resolved = harness.settings_manager.resolved();
        assert_eq!(
            resolved
                .diagnostics()
                .iter()
                .filter(|diagnostic| diagnostic.code == "hook_trust_in_project_layer_ignored")
                .count(),
            2
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn approved_hash_does_not_bypass_project_trust() {
    run(async {
        let fixture = Fixture::new();
        let handler = command(": project");
        fixture.write(ConfigLayerSource::Project, start_hook(&handler));
        fixture.write(
            ConfigLayerSource::User,
            json!({
                "hooksRequireApproval": true,
                "hookTrust": [approval_hash(HookEvent::SessionStart, &handler)]
            }),
        );
        let harness = fixture.start(false).await;
        assert!(runs(&harness).is_empty());
        assert!(pending(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn trusted_project_and_approved_hash_runs() {
    run(async {
        let fixture = Fixture::new();
        let handler = command(": shared");
        fixture.write(ConfigLayerSource::Project, start_hook(&handler));
        let mut user = start_hook(&handler);
        user["hooksRequireApproval"] = json!(true);
        user["hookTrust"] = json!([approval_hash(HookEvent::SessionStart, &handler)]);
        fixture.write(ConfigLayerSource::User, user);
        let harness = fixture.start(true).await;
        assert_eq!(source_names(&runs(&harness)), ["project", "user"]);
        assert!(pending(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn external_approval_reloads_into_the_running_session() {
    run(async {
        let fixture = Fixture::new();
        let handler = command(": project");
        fixture.write(ConfigLayerSource::Project, start_hook(&handler));
        fixture.write(
            ConfigLayerSource::User,
            json!({"hooksRequireApproval": true}),
        );
        let harness = fixture.start(true).await;
        assert_eq!(pending(&harness).len(), 1);
        assert!(runs(&harness).is_empty());

        // 内部写盘由 watcher 去重。这里模拟外部修改，验证重载后的注册表。
        fixture.write(
            ConfigLayerSource::User,
            json!({
                "hooksRequireApproval": true,
                "hookTrust": [approval_hash(HookEvent::SessionStart, &handler)],
            }),
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while harness.session.settings_config_origin("hookTrust")
                != Some(ConfigLayerSource::User)
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("watcher applies content approval to the running session");
        harness.session.run_session_start_hook("startup").await;
        assert_eq!(source_names(&runs(&harness)), ["project"]);
        assert!(pending(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn content_change_requires_reapproval() {
    run(async {
        let fixture = Fixture::new();
        let mut handler = command(": old");
        handler["once"] = json!(true);
        fixture.write(ConfigLayerSource::Project, start_hook(&handler));
        fixture.write(
            ConfigLayerSource::User,
            json!({"hooksRequireApproval": true}),
        );
        let manager = fixture.manager(true);
        let unapproved = fixture.start_with_manager(manager.clone()).await;
        assert!(runs(&unapproved).is_empty());
        assert_eq!(pending(&unapproved).len(), 1);
        unapproved.cleanup();

        manager
            .set_value(
                SettingsScope::Global,
                "hookTrust",
                json!([approval_hash(HookEvent::SessionStart, &handler)]),
                &FingerprintExpectation::Any,
            )
            .unwrap();
        for _ in 0..2 {
            let harness = fixture.start_with_manager(manager.clone()).await;
            harness.session.run_session_start_hook("startup").await;
            assert_eq!(source_names(&runs(&harness)), ["project"]);
            harness.cleanup();
        }

        handler["command"] = json!(": new");
        fixture.write(ConfigLayerSource::Project, start_hook(&handler));
        let harness = fixture.start(true).await;
        assert!(runs(&harness).is_empty());
        assert_eq!(pending(&harness).len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn disable_all_hooks_suppresses_new_events() {
    run(async {
        let fixture = Fixture::new();
        let mut user = event_hooks(&NEW_EVENTS, ": user");
        user["hooksRequireApproval"] = json!(true);
        fixture.write(ConfigLayerSource::User, user.clone());
        let enabled = fixture.start(true).await;
        let messages = pending(&enabled);
        assert_eq!(messages.len(), NEW_EVENTS.len());
        for event in NEW_EVENTS {
            assert!(
                messages
                    .iter()
                    .any(|message| message.contains(event.as_str()))
            );
        }
        enabled.cleanup();

        user["disableAllHooks"] = json!(true);
        fixture.write(ConfigLayerSource::User, user);
        let disabled = fixture.start(true).await;
        assert!(pending(&disabled).is_empty());
        assert!(runs(&disabled).is_empty());
        disabled.cleanup();
    })
    .await;
}

#[tokio::test]
async fn untrusted_project_new_events_do_not_run() {
    run(async {
        let fixture = Fixture::new();
        let mut user = event_hooks(&NEW_EVENTS, ": user");
        user["hooksRequireApproval"] = json!(true);
        fixture.write(ConfigLayerSource::User, user);
        fixture.write(
            ConfigLayerSource::Project,
            event_hooks(&NEW_EVENTS, ": project"),
        );
        fixture.write(
            ConfigLayerSource::Local,
            event_hooks(&NEW_EVENTS, ": local"),
        );
        let harness = fixture.start(false).await;
        let messages = pending(&harness);
        assert_eq!(messages.len(), NEW_EVENTS.len());
        assert!(messages.iter().all(|message| message.contains("user hook")));
        assert!(runs(&harness).is_empty());
        harness.cleanup();
    })
    .await;
}
