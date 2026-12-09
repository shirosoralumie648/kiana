#![allow(
    clippy::await_holding_lock,
    reason = "Theme and keybindings are shared across tests"
)]

mod common;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use kiana_ai::providers::faux::{FauxCore, faux_assistant_message};
use kiana_ai::types::{Message, UserContent, UserContentBlock};
use kiana_config::settings::TuiMode;
use kiana_ext_api::ui::{
    AskUserPromptOption, AskUserPromptQuestion, AskUserRequest, ExtensionUIDialogOptions,
    PermissionCardChoice, PermissionCardRequest, WidgetContent,
};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_policy::PermissionMode;
use kiana_session::AgentSession;
use kiana_session::agent_session::{PlanStep, PlanStepStatus, SessionPlanState};
use kiana_session_core::session_manager::SessionEntry;
use kiana_tui::text::strip_terminal_sequences;
use serde_json::json;
use tokio_util::sync::CancellationToken;

static TEST_LOCK: Mutex<()> = Mutex::new(());
const SHIFT_TAB: &str = "\x1b[Z";
const ESC: &str = "\x1b";

fn initialize() -> MutexGuard<'static, ()> {
    let guard = common::lock(&TEST_LOCK);
    kiana_tui::theme::init_theme(Some("dark"), false);
    unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
    guard
}

struct Fixture {
    mode: InteractiveMode,
    faux: FauxCore,
    temp: tempfile::TempDir,
    _engine: common::TestEngine,
}

async fn fixture(plan_mode: &str, tracking: &str) -> Fixture {
    let host = common::runtime_host(common::RuntimeHostOptions {
        agent_settings: Some(json!({"planning": {"planMode": plan_mode, "tracking": tracking}})),
        ..Default::default()
    })
    .await;
    let mut mode = InteractiveMode::new(
        host.runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    );
    mode.init().await;
    Fixture {
        mode,
        faux: host.faux,
        temp: host.temp_dir,
        _engine: host.engine,
    }
}

fn permission_mode(session: &AgentSession) -> PermissionMode {
    session.permission_mode().expect("permission mode")
}

fn plan_steps() -> Vec<PlanStep> {
    [
        ("A", PlanStepStatus::Completed),
        ("B", PlanStepStatus::InProgress),
        ("C", PlanStepStatus::Pending),
    ]
    .into_iter()
    .map(|(step, status)| PlanStep {
        step: step.into(),
        status,
        active_form: None,
    })
    .collect()
}

fn last_plan_entry(session: &AgentSession) -> serde_json::Value {
    session
        .session_manager()
        .get_entries()
        .into_iter()
        .rev()
        .find_map(|entry| match entry {
            SessionEntry::Custom(custom) if custom.custom_type == "kiana.plan.state" => custom.data,
            _ => None,
        })
        .expect("persisted plan entry")
}

async fn shift_tab(mode: &mut InteractiveMode) {
    mode.test_ui_handle_input(SHIFT_TAB);
    common::yield_tasks(20).await;
}

#[tokio::test]
async fn hotkeys_lists_permission_cycle() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        fixture.mode.test_dispatch_submit("/hotkeys");
        let output = fixture.mode.chat_render_text();
        for (key, action) in [
            ("shift+tab", "Cycle permission mode"),
            ("alt+t", "Cycle thinking level"),
        ] {
            assert!(
                output
                    .lines()
                    .any(|line| line.to_ascii_lowercase().contains(key) && line.contains(action)),
                "{output}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn shift_tab_cycles_permission_modes() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        session.set_permission_mode(PermissionMode::Default);
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::AcceptEdits);
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::ReadOnly);
        assert!(session.plan_state().plan_mode);
        let entered = last_plan_entry(&session);
        assert_eq!(entered["planMode"], "approval");
        assert_eq!(entered["prePlanMode"], "accept-edits");
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::Default);
        assert!(!session.plan_state().plan_mode);
        let left = last_plan_entry(&session);
        assert_eq!(left["planId"], entered["planId"]);
        assert_eq!(left["approved"], false);
        assert_eq!(left["planMode"], "off");
        for initial in [
            PermissionMode::BypassPermissions,
            PermissionMode::Workspace,
            PermissionMode::ReadOnly,
        ] {
            session.set_permission_mode(initial);
            shift_tab(mode).await;
            assert_eq!(permission_mode(&session), PermissionMode::Default);
        }
    })
    .await;
}

#[tokio::test]
async fn shift_tab_off_is_two_state() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("off", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        session.set_permission_mode(PermissionMode::Default);
        for expected in [
            PermissionMode::AcceptEdits,
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
        ] {
            shift_tab(mode).await;
            assert_eq!(permission_mode(&session), expected);
            assert!(!session.plan_state().plan_mode);
            assert_eq!(session.plan_state().revision, 0);
        }
    })
    .await;
}

#[tokio::test]
async fn shift_tab_strict_requires_approval() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("strict", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        session.set_permission_mode(PermissionMode::AcceptEdits);
        shift_tab(mode).await;
        let plan = session.plan_state();
        shift_tab(mode).await;
        assert_eq!(session.plan_state(), plan);
        assert!(plan.plan_mode);
        assert_eq!(permission_mode(&session), PermissionMode::ReadOnly);
        assert!(
            mode.chat_render_text()
                .contains("Plan mode is strict; approve or keep planning")
        );
    })
    .await;
}

fn request() -> AskUserRequest {
    AskUserRequest {
        questions: vec![AskUserPromptQuestion {
            question: "Which plan?".into(),
            header: "Plan".into(),
            multi_select: false,
            options: ["A", "B"]
                .map(|label| AskUserPromptOption {
                    label: label.into(),
                    description: None,
                })
                .to_vec(),
        }],
    }
}

#[tokio::test]
async fn shift_tab_ignored_while_modal_open() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        session.set_permission_mode(PermissionMode::Default);
        let ui = mode.test_extension_ui_context();

        let ask = {
            let ui = ui.clone();
            tokio::task::spawn_local(async move { ui.ask_user(request(), None).await })
        };
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::Default);
        mode.test_ui_handle_input(ESC);
        assert!(ask.await.unwrap().is_err());
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        let card = tokio::task::spawn_local(async move {
            ui.permission_card(PermissionCardRequest {
                tool_name: "Bash".into(),
                args: json!({"command": "echo example"}),
                cwd: ".".into(),
                decision_reason: "Confirm shell use".into(),
                always_scopes: vec![],
                dangerous: false,
            })
            .await
        });
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::Default);
        mode.test_ui_handle_input(ESC);
        assert_eq!(
            card.await.unwrap(),
            Some(PermissionCardChoice::Reject {
                reason: Some("Approval was cancelled.".into()),
            })
        );
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        mode.test_dispatch_submit("/permissions");
        mode.test_ui_handle_input("m");
        let picker = strip_terminal_sequences(&mode.test_selector_render_text());
        for text in [
            "Select permission mode",
            "Shift+Tab · Cycle permission mode",
            "Alt+T · Cycle thinking level",
        ] {
            assert!(picker.contains(text), "{picker}");
        }
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::Default);
        mode.test_ui_handle_input(ESC);
        mode.test_ui_handle_input(ESC);
        common::wait_until(|| {
            !mode.test_has_active_selector()
                && !mode.test_selector_render_text().contains("Permissions")
        })
        .await;
        shift_tab(mode).await;
        assert_eq!(permission_mode(&session), PermissionMode::AcceptEdits);
    })
    .await;
}

#[tokio::test]
async fn todos_opens_plan_panel() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        mode.test_dispatch_submit("/todos\textra");
        assert!(!mode.test_has_active_selector());
        assert!(mode.chat_render_text().contains("Usage: /todos"));

        let session = mode.session();
        session.set_plan_state(SessionPlanState {
            steps: plan_steps(),
            ..Default::default()
        });
        for _ in 0..2 {
            mode.test_dispatch_submit("/todos");
            assert!(mode.test_has_active_selector());
            let panel = strip_terminal_sequences(&mode.test_selector_render_text());
            assert!(panel.contains("Plan (1/3)\n✓ A\n● B\n○ C"), "{panel}");
            mode.test_ui_handle_input(ESC);
            common::wait_until(|| !mode.test_has_active_selector()).await;
            common::wait_until(|| mode.test_editor_slot_is_focused()).await;
        }
    })
    .await;
}

#[tokio::test]
async fn todo_panel_updates_in_place_and_coexists_with_extension_widgets() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        let ui = mode.test_extension_ui_context();
        ui.set_widget(
            "todo_panel",
            Some(WidgetContent::Lines(vec!["Extension widget".into()])),
            None,
        );
        common::wait_until(|| mode.test_widget_text().contains("Extension widget")).await;

        let mut state = session.plan_state();
        state.steps = plan_steps();
        session.set_plan_state(state);
        assert!(
            session
                .save_plan_content_edit(None, "First plan".into())
                .unwrap()
        );
        common::wait_until(|| mode.test_widget_text().contains("Plan (1/3)")).await;
        let address = mode.test_todo_panel_address().unwrap();
        assert!(mode.test_widget_text().contains("Extension widget"));

        let mut state = session.plan_state();
        state.steps[1].status = PlanStepStatus::Completed;
        session.set_plan_state(state);
        assert!(
            session
                .save_plan_content_edit(None, "Revised plan".into())
                .unwrap()
        );
        common::wait_until(|| mode.test_widget_text().contains("Plan (2/3)")).await;
        assert_eq!(mode.test_todo_panel_address(), Some(address));
        assert_eq!(mode.test_widget_text().matches("Plan (").count(), 1);
        assert_eq!(mode.test_dialog_count(), 0);
        assert!(!mode.chat_render_text().contains("kiana.plan.state"));
        assert!(!mode.chat_render_text().contains("Revised plan"));

        ui.set_widget("todo_panel", None, None);
        common::wait_until(|| !mode.test_widget_text().contains("Extension widget")).await;
        assert_eq!(mode.test_todo_panel_address(), Some(address));
        ui.set_widget(
            "todo_panel",
            Some(WidgetContent::Lines(vec!["Another widget".into()])),
            None,
        );
        let mut state = session.plan_state();
        state.steps.clear();
        session.set_plan_state(state);
        assert!(
            session
                .save_plan_content_edit(None, "Cleared steps".into())
                .unwrap()
        );
        common::wait_until(|| {
            mode.test_todo_panel_address().is_none()
                && mode.test_widget_text().contains("Another widget")
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn todo_panel_hides_when_planning_or_tracking_is_off() {
    let _guard = initialize();
    common::run_local(async {
        for (plan_mode, tracking) in [("off", "update_plan"), ("approval", "off")] {
            let mut fixture = fixture(plan_mode, tracking).await;
            let mode = &mut fixture.mode;
            let session = mode.session();
            session.set_plan_state(SessionPlanState {
                steps: plan_steps(),
                ..Default::default()
            });
            assert!(
                session
                    .save_plan_content_edit(None, "Stored plan".into())
                    .unwrap()
            );
            common::yield_tasks(30).await;
            assert!(
                mode.test_todo_panel_address().is_none(),
                "{plan_mode}, {tracking}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn plan_subcommands() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        session.set_permission_mode(PermissionMode::Workspace);
        for (command, expected) in [
            ("/plan status", "No plan for this session."),
            ("/plan foo", "Usage: /plan [prompt|status|edit|approve|off]"),
            ("/plan approve", "Not in plan mode."),
            ("/plan off", "Not in plan mode."),
        ] {
            mode.test_clear_chat();
            mode.test_dispatch_submit(command);
            assert!(
                mode.chat_render_text().contains(expected),
                "{command}: {}",
                mode.chat_render_text()
            );
            assert!(!session.plan_state().plan_mode);
        }
        mode.test_dispatch_submit("/plan");
        let plan = session.plan_state();
        assert!(plan.plan_mode);
        assert_eq!(plan.pre_plan_mode, Some(PermissionMode::Workspace));
        assert_eq!(permission_mode(&session), PermissionMode::ReadOnly);

        mode.test_clear_chat();
        mode.test_dispatch_submit("/plan approve");
        assert!(mode.chat_render_text().contains("No plan to approve."));

        session.set_plan_state(SessionPlanState {
            steps: plan_steps(),
            ..plan
        });
        let expected = [
            "Plan mode: approval".into(),
            format!("planId: {}", session.plan_state().plan_id.unwrap()),
            "revision: 1".into(),
            "steps: 1/3 completed".into(),
            "approved: false".into(),
            "file: (none)".into(),
        ];
        for command in ["/plan", "/plan status"] {
            mode.test_clear_chat();
            mode.test_dispatch_submit(command);
            let rendered = mode.chat_render_text();
            for line in &expected {
                assert!(
                    rendered.lines().any(|actual| actual.trim() == line),
                    "{rendered}"
                );
            }
        }

        mode.test_dispatch_submit("/plan off");
        assert!(!session.plan_state().plan_mode);
        assert_eq!(permission_mode(&session), PermissionMode::Workspace);
        mode.test_dispatch_submit("/plan");
        mode.test_dispatch_submit("/plan approve");
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        mode.test_ui_handle_input("\x1b[A");
        mode.test_ui_handle_input("\r");
        common::wait_until(|| session.plan_state().approved).await;
        assert!(!session.plan_state().plan_mode);
        assert_eq!(fixture.faux.state().call_count(), 0);

        session.set_plan_state(SessionPlanState {
            plan_mode: true,
            ..Default::default()
        });
        mode.test_clear_chat();
        mode.test_dispatch_submit("/plan status");
        let rendered = mode.chat_render_text();
        assert!(rendered.contains("Plan mode: approval"), "{rendered}");
        assert!(rendered.contains("planId: (none)"), "{rendered}");
    })
    .await;
}

#[tokio::test]
async fn plan_prompt_submits_exact_text_once() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        fixture.faux.set_responses(vec![
            faux_assistant_message("A possible plan", Default::default()).into(),
        ]);
        let before = fixture.faux.state().call_count();
        let prompt = "edit the existing design";
        mode.test_dispatch_submit(&format!("/plan {prompt}"));
        assert!(session.plan_state().plan_mode);
        common::wait_until(|| {
            !session.is_streaming() && fixture.faux.state().call_count() > before
        })
        .await;
        assert_eq!(fixture.faux.state().call_count(), before + 1);
        let users: Vec<_> = session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                kiana_agent_core::types::AgentMessage::Standard(Message::User(user)) => {
                    Some(user.content)
                }
                _ => None,
            })
            .collect();
        let [UserContent::Blocks(blocks)] = users.as_slice() else {
            panic!("expected one user message, got {users:?}");
        };
        let [UserContentBlock::Text(text)] = blocks.as_slice() else {
            panic!("expected one text block, got {blocks:?}");
        };
        assert_eq!(text.text, prompt);
    })
    .await;
}

#[tokio::test]
async fn plan_edit_opens_editor_with_plan_path() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let session = mode.session();
        let path = fixture.temp.path().join("plan with spaces.md");
        let capture = fixture.temp.path().join("capture with spaces.json");
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-external-editor.mjs");
        let node = std::env::var("NODE").unwrap_or_else(|_| "node".into());
        mode.settings_manager()
            .set_external_editor_command(Some(format!(
                r#""{node}" "{}" "{}""#,
                script.display(),
                capture.display()
            )));
        std::fs::write(&path, "original\n").unwrap();
        let stored_path = format!("local://{}", path.display());
        assert!(
            session
                .save_plan_content_edit(Some(stored_path), "original\n".into())
                .unwrap()
        );
        let revision = session.plan_state().revision;

        mode.test_dispatch_submit("/plan edit");
        tokio::time::timeout(Duration::from_secs(5), async {
            while session.plan_state().revision == revision {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{}", mode.chat_render_text()));
        let captured = kiana_json::parse(&std::fs::read_to_string(&capture).unwrap()).unwrap();
        assert_eq!(captured["filePath"], path.to_string_lossy().as_ref());
        assert_eq!(captured["content"], "original\n");
        assert_eq!(session.plan_state().content.as_deref(), Some("edited\n"));
        assert_eq!(session.plan_state().revision, revision + 1);

        mode.test_clear_chat();
        mode.test_dispatch_submit("/plan open");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !mode.chat_render_text().contains("Opened plan in editor") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(session.plan_state().revision, revision + 1);
        std::fs::remove_file(&path).unwrap();
        mode.test_dispatch_submit("/plan status");
        assert!(mode.chat_render_text().contains("(missing)"));
    })
    .await;
}

#[tokio::test]
async fn ask_user_dialog_closes_on_cancel() {
    let _guard = initialize();
    common::run_local(async {
        let mut fixture = fixture("approval", "update_plan").await;
        let mode = &mut fixture.mode;
        let ui = mode.test_extension_ui_context();
        let signal = CancellationToken::new();
        let options = ExtensionUIDialogOptions {
            signal: Some(signal.clone()),
            timeout: None,
        };
        let ask =
            tokio::task::spawn_local(async move { ui.ask_user(request(), Some(options)).await });
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        signal.cancel();
        assert_eq!(
            ask.await.unwrap(),
            Err("User declined to answer questions".into())
        );
        common::wait_until(|| mode.test_dialog_count() == 0).await;
        assert_eq!(mode.test_ask_user_request_count(), 0);
        assert!(mode.test_editor_slot_is_focused());
    })
    .await;
}
