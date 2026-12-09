mod common;

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use kiana_ai::providers::faux::faux_assistant_message;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions, TuiMode};
use kiana_interactive::components::hooks_dialog::HooksDialog;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use kiana_tui::tui::Component;
use serde_json::{Value, json};

static THEME_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct Layers {
    user: Value,
    project: Value,
    local: Value,
    system: Value,
    managed: Value,
    trusted: bool,
}

struct Fixture {
    host: common::RuntimeHost,
    session: AgentSession,
    paths: ConfigPaths,
}

impl Fixture {
    async fn new(layers: Layers) -> Self {
        let host = common::runtime_host(Default::default()).await;
        let paths = ConfigPaths {
            system_dir: Path::new(&host.agent_dir).join("system"),
            managed_settings: Path::new(&host.agent_dir).join("managed.json"),
            enterprise_settings: Path::new(&host.agent_dir).join("enterprise.json"),
            user_settings: Path::new(&host.agent_dir).join("settings.json"),
        };
        for (source, value) in [
            (ConfigLayerSource::User, layers.user),
            (ConfigLayerSource::Project, layers.project),
            (ConfigLayerSource::Local, layers.local),
            (ConfigLayerSource::System, layers.system),
            (ConfigLayerSource::Managed, layers.managed),
        ] {
            if value.is_object() {
                let file = source
                    .standard_path_with(&paths, Path::new(&host.cwd))
                    .unwrap();
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, pretty(&value)).unwrap();
            }
        }
        let settings = SettingsManager::create_with_config_paths(
            &host.cwd,
            &host.agent_dir,
            SettingsManagerCreateOptions {
                project_trusted: Some(layers.trusted),
            },
            &paths,
        );
        let services = host.runtime.services();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(host.cwd.clone()),
            agent_dir: Some(host.agent_dir.clone()),
            model: Some(host.model.clone()),
            model_runtime: Some(services.model_runtime),
            resource_loader: Some(services.resource_loader),
            settings_manager: Some(settings),
            session_manager: Some(SessionManager::in_memory(&host.cwd, None, None).unwrap()),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        Self {
            host,
            session,
            paths,
        }
    }

    fn dialog(&self) -> HooksDialog {
        HooksDialog::new(self.session.clone(), || {})
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.session.dispose();
        self.host.runtime.session().dispose();
    }
}

fn pretty(value: &Value) -> String {
    kiana_json::stringify_pretty(value, 2)
}

fn render(dialog: &HooksDialog) -> String {
    dialog.render_at(112, usize::MAX).join("\n")
}

fn full_layers() -> Layers {
    let managed_hooks = [
        "PreToolUse", "PostToolUse", "PostToolUseFailure", "PermissionDenied",
        "UserPromptSubmit", "SessionStart", "SessionEnd", "Stop", "PreCompact", "PostCompact",
        "ConfigChange", "SubagentStart", "SubagentStop", "PermissionRequest", "Notification",
    ].into_iter().map(|event| {
        (
            event.to_owned(),
            json!([{"hooks": [{"command": "echo managed", "statusMessage": "Running managed checks"}]}]),
        )
    }).collect::<serde_json::Map<_, _>>();
    Layers {
        trusted: false,
        user: json!({
            "disableAllHooks": true,
            "hooksRequireApproval": true,
            "hooks": {
                "PreToolUse": [{"matcher": "read", "hooks": [{"command": "echo disabled"}]}],
                "SessionStart": [{"hooks": [{"command": "echo pending"}]}],
            },
        }),
        project: json!({"hooks": {"PostToolUse": [{"matcher": "read", "hooks": [{"command": "echo untrusted"}]}]}}),
        local: json!({"hooks": {"SubagentStop": [{"hooks": [{"type": "command", "command": false}]}]}}),
        // System hooks are listed as managed without imposing managed-only policy.
        system: json!({"hooks": managed_hooks}),
        managed: Value::Null,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn hooks_dialog_lists_events_and_disabled_reasons() {
    common::run_local(async {
        let fixture = Fixture::new(full_layers()).await;
        let listing = fixture.session.hook_listing_snapshot();
        let hash = listing
            .events
            .iter()
            .flat_map(|(_, entries)| entries)
            .find(|entry| entry.payload.as_deref() == Some("echo disabled"))
            .and_then(|entry| entry.pending_approval_hash())
            .expect("configured hook requires approval");
        fixture.session.approve_hook_hash(hash).unwrap();
        let screen = render(&fixture.dialog());
        for reason in [
            "allHooksDisabled",
            "untrusted",
            "pendingApproval",
            "rejected",
        ] {
            assert_eq!(
                screen
                    .lines()
                    .filter(|line| line.contains(&format!("· {reason} ·")))
                    .count(),
                1,
                "{screen}"
            );
        }
        assert_eq!(
            screen.matches("· enabled ·").count(),
            fixture.session.hook_listing_snapshot().events.len()
        );
        insta::assert_snapshot!("hooks_dialog_lists_events_and_disabled_reasons", screen);

        for explicit_policy in [true, false] {
            let mut layers = full_layers();
            layers.managed = if explicit_policy {
                json!({"allowManagedHooksOnly": true})
            } else {
                std::mem::take(&mut layers.system)
            };
            let fixture = Fixture::new(layers).await;
            let screen = render(&fixture.dialog());
            assert!(screen.contains("Managed-only policy is active"));
            assert!(screen.contains("managed ·"));
            for source in ["local", "project", "user"] {
                assert!(!screen.contains(&format!("{source} ·")));
            }
            insta::assert_snapshot!("hooks_dialog_managed_only", screen);
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn hooks_dialog_policy_disable_all_is_readonly() {
    common::run_local(async {
        let mut layers = full_layers();
        layers.managed["disableAllHooks"] = json!(true);
        let fixture = Fixture::new(layers).await;
        let screen = render(&fixture.dialog());
        assert!(screen.contains("on (read-only · policy)"));
        let rows: usize = fixture
            .session
            .hook_listing_snapshot()
            .events
            .iter()
            .map(|(_, entries)| entries.len())
            .sum();
        assert_eq!(screen.matches("· allHooksDisabled ·").count(), rows);
        insta::assert_snapshot!("hooks_dialog_policy_disable_all", screen);
    })
    .await;
}

fn pending_layers() -> Layers {
    Layers {
        user: json!({"settingsVersion": 1, "hooksRequireApproval": true, "theme": "dark"}),
        project: json!({"hooks": {"UserPromptSubmit": [{"hooks": [{"command": "echo approved"}]}]}}),
        trusted: true,
        ..Default::default()
    }
}

fn select_pending(dialog: &mut HooksDialog) {
    for _ in 0..32 {
        if render(dialog)
            .lines()
            .any(|line| line.starts_with('>') && line.contains("· pendingApproval ·"))
        {
            dialog.handle_input("a");
            assert!(render(dialog).contains("Approve this exact hook content?"));
            return;
        }
        dialog.handle_input("\x1b[B");
    }
    panic!("pending hook was not selectable");
}

async fn prompt(fixture: &Fixture) {
    fixture.host.set_responses(vec![
        faux_assistant_message("done", Default::default()).into(),
    ]);
    fixture
        .session
        .prompt("continue".to_owned(), PromptOptions::default())
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn approve_writes_hook_trust_and_enables_hook() {
    common::run_local(async {
        let fixture = Fixture::new(pending_layers()).await;
        let project_path = ConfigLayerSource::Project
            .standard_path_with(&fixture.paths, Path::new(&fixture.host.cwd)).unwrap();
        let project_before = fs::read(&project_path).unwrap();
        let hash = fixture.session.hook_listing_snapshot().events.iter()
            .flat_map(|(_, entries)| entries)
            .find_map(|entry| entry.pending_approval_hash().map(str::to_owned)).unwrap();
        prompt(&fixture).await;
        assert!(fixture.session.hook_audit_records().is_empty());

        let mut dialog = fixture.dialog();
        select_pending(&mut dialog);
        assert!(fixture.session.settings_config_origin("hookTrust").is_none());
        dialog.handle_input("\r");

        assert_eq!(
            fs::read_to_string(&fixture.paths.user_settings).unwrap(),
            format!("{{\n  \"settingsVersion\": 1,\n  \"hooksRequireApproval\": true,\n  \"theme\": \"dark\",\n  \"hookTrust\": [\n    \"{hash}\"\n  ]\n}}"),
        );
        assert_eq!(fs::read(project_path).unwrap(), project_before);
        assert!(render(&dialog).contains("project · * · command · enabled · echo approved"));
        assert!(!fixture.session.settings_config_diagnostics().iter().any(|item| item.contains("pendingApproval")));

        prompt(&fixture).await;
        let runs = fixture.session.hook_audit_records();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].source.as_str(), "project");
        assert_eq!(runs[0].event.as_str(), "UserPromptSubmit");
        assert_eq!(runs[0].exit_code, Some(0));
    }).await;
}

#[tokio::test(flavor = "current_thread")]
#[allow(clippy::await_holding_lock, reason = "the TUI theme is process-wide")]
async fn toggle_disable_all_hooks_persists() {
    let _guard = THEME_LOCK.lock().unwrap();
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let hooks = json!({"SessionStart": [{"hooks": [{"command": "echo start"}]}]});
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(json!({"settingsVersion": 1, "hooks": hooks})),
            ..Default::default()
        })
        .await;
        let path = Path::new(&host.agent_dir).join("settings.json");
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );
        mode.init().await;
        let session = mode.session();
        let before = session.hook_audit_records().len();
        let mut expected = kiana_json::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        // InteractiveMode `/hooks` opens the read-only inspection panel (WP15-AC26).
        mode.test_set_editor_text("/hooks");
        mode.test_dispatch_submit("/hooks");
        assert!(mode.test_has_active_selector());
        assert_eq!(mode.test_editor_text(), "");
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(5).await;
        assert!(!mode.test_has_active_selector());

        // Direct `HooksDialog` still preserves the WP06 toggle-all-hooks persistence path.
        let mut dialog = HooksDialog::new(session.clone(), || {});
        assert!(
            dialog
                .render(100)
                .join("\n")
                .contains("Disable all hooks: off")
        );

        for disabled in [true, false] {
            dialog.handle_input("d");
            let label = if disabled { "on" } else { "off" };
            assert!(
                dialog
                    .render(100)
                    .join("\n")
                    .contains(&format!("Disable all hooks: {label}"))
            );
            expected["disableAllHooks"] = json!(disabled);
            assert_eq!(fs::read_to_string(&path).unwrap(), pretty(&expected));
            session.run_session_start_hook("startup").await;
            assert_eq!(
                session.hook_audit_records().len(),
                before + usize::from(!disabled)
            );
        }
        assert_eq!(mode.test_pending_user_input_count(), 0);
        mode.session().dispose();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn policy_toggle_is_readonly() {
    common::run_local(async {
        let fixture = Fixture::new(Layers {
            user: json!({"settingsVersion": 1, "disableAllHooks": false}),
            managed: json!({"disableAllHooks": true}),
            ..Default::default()
        })
        .await;
        let mut dialog = fixture.dialog();
        let before = [
            &fixture.paths.user_settings,
            &fixture.paths.managed_settings,
        ]
        .map(|path| {
            (
                fs::read(path).unwrap(),
                fs::metadata(path).unwrap().modified().unwrap(),
            )
        });
        dialog.handle_input("d");
        assert!(render(&dialog).contains("Error: Disable all hooks is read-only (policy)."));
        for (path, (bytes, modified)) in [
            &fixture.paths.user_settings,
            &fixture.paths.managed_settings,
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn write_failure_leaves_state_unchanged() {
    common::run_local(async {
        let fixture = Fixture::new(pending_layers()).await;
        let path = &fixture.paths.user_settings;
        let before = fs::read(path).unwrap();
        let permissions = fs::metadata(path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(path, read_only).unwrap();

        let mut dialog = fixture.dialog();
        dialog.handle_input("d");
        assert!(render(&dialog).contains("Error:"));
        assert!(render(&dialog).contains("Disable all hooks: off"));
        select_pending(&mut dialog);
        dialog.handle_input("\r");
        let screen = render(&dialog);
        assert!(screen.contains("Error:"));
        assert!(screen.contains("pendingApproval"));
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(!fixture.session.hook_listing_snapshot().disable_all_hooks);
        assert!(
            fixture
                .session
                .settings_config_origin("hookTrust")
                .is_none()
        );

        prompt(&fixture).await;
        assert!(fixture.session.hook_audit_records().is_empty());
        fs::set_permissions(path, permissions).unwrap();
    })
    .await;
}
