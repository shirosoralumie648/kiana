//! WP09 approval choices, keys, and modal lifecycle.

mod common;

use std::sync::Arc;
use std::time::Duration;

use kiana_config::settings::TuiMode;
use kiana_ext_api::ui::{
    AskUserPromptOption, AskUserPromptQuestion, AskUserRequest, ExtensionUIDialogOptions,
    ExtensionUiContext, PlanApprovalChoice, PlanApprovalRequest,
};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_interactive::render_core::modal::ModalKey;
use kiana_interactive::render_core::plan_approval::PlanApprovalDialog;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use PlanApprovalChoice::{AcceptAuto, AcceptManual, KeepPlanning};

fn request(strict: bool, default_choice: PlanApprovalChoice) -> PlanApprovalRequest {
    PlanApprovalRequest {
        strict,
        default_choice,
    }
}

#[test]
fn plan_approval_menu_approval() {
    let mut dialog = PlanApprovalDialog::new(request(false, KeepPlanning));
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("wp09_plan_approval_menu_approval", dialog.render_lines(80).join("\n"));
    });

    assert_eq!(dialog.handle_key(ModalKey::Enter), Some(KeepPlanning));
    assert_eq!(dialog.handle_key(ModalKey::Up), None);
    assert_eq!(dialog.handle_key(ModalKey::Enter), Some(AcceptManual));
    assert_eq!(dialog.handle_key(ModalKey::Up), None);
    assert_eq!(dialog.handle_key(ModalKey::Enter), Some(AcceptAuto));
    assert_eq!(dialog.handle_key(ModalKey::Escape), Some(KeepPlanning));

    let mut manual = PlanApprovalDialog::new(request(false, AcceptManual));
    assert_eq!(manual.handle_key(ModalKey::Enter), Some(AcceptManual));
    let mut auto = PlanApprovalDialog::new(request(false, AcceptAuto));
    assert_eq!(auto.handle_key(ModalKey::Enter), Some(AcceptAuto));
}

#[test]
fn plan_approval_menu_strict() {
    let mut dialog = PlanApprovalDialog::new(request(true, AcceptAuto));
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("wp09_plan_approval_menu_strict", dialog.render_lines(80).join("\n"));
    });

    assert_eq!(dialog.handle_key(ModalKey::Enter), Some(KeepPlanning));
    assert_eq!(dialog.handle_key(ModalKey::Up), None);
    assert_eq!(dialog.handle_key(ModalKey::Up), None);
    assert_eq!(dialog.handle_key(ModalKey::Enter), Some(AcceptManual));
    assert_eq!(dialog.handle_key(ModalKey::Escape), Some(KeepPlanning));
    let mut manual_default = PlanApprovalDialog::new(request(true, AcceptManual));
    assert_eq!(
        manual_default.handle_key(ModalKey::Enter),
        Some(KeepPlanning)
    );
}

fn approve(
    ui: &Arc<dyn ExtensionUiContext>,
    request: PlanApprovalRequest,
    opts: Option<ExtensionUIDialogOptions>,
) -> JoinHandle<Result<PlanApprovalChoice, String>> {
    let ui = Arc::clone(ui);
    tokio::task::spawn_local(async move { ui.plan_approval(request, opts).await })
}

async fn decision(call: JoinHandle<Result<PlanApprovalChoice, String>>) -> PlanApprovalChoice {
    tokio::time::timeout(Duration::from_secs(1), call)
        .await
        .expect("plan approval should finish")
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn plan_approval_menu_queues_and_fails_closed() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );
        mode.init().await;
        let ui = mode.test_extension_ui_context();
        let other_ui = Arc::clone(&ui);
        let question = tokio::task::spawn_local(async move {
            other_ui
                .ask_user(
                    AskUserRequest {
                        questions: vec![AskUserPromptQuestion {
                            question: "Existing question".to_string(),
                            header: "Choice".to_string(),
                            multi_select: false,
                            options: vec![
                                AskUserPromptOption {
                                    label: "A".to_string(),
                                    description: None,
                                },
                                AskUserPromptOption {
                                    label: "B".to_string(),
                                    description: None,
                                },
                            ],
                        }],
                    },
                    None,
                )
                .await
        });
        common::wait_until(|| mode.test_dialog_count() == 1).await;

        let first = approve(&ui, request(false, AcceptAuto), None);
        common::wait_until(|| mode.test_plan_approval_request_count() == 1).await;
        let second = approve(&ui, request(true, AcceptManual), None);
        common::wait_until(|| mode.test_plan_approval_request_count() == 2).await;
        assert_eq!(mode.test_dialog_count(), 2);
        assert!(mode.test_dialog_render(1).contains("Existing question"));

        let signal = CancellationToken::new();
        let queued = approve(
            &ui,
            request(false, AcceptManual),
            Some(ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: None,
            }),
        );
        common::wait_until(|| mode.test_plan_approval_request_count() == 3).await;
        signal.cancel();
        assert_eq!(decision(queued).await, KeepPlanning);
        common::wait_until(|| mode.test_plan_approval_request_count() == 2).await;

        assert!(
            mode.test_dialog_render(0)
                .contains("Yes, auto-accept edits")
        );
        mode.test_send_to_top_dialog("\x1b");
        assert_eq!(decision(first).await, KeepPlanning);
        assert_eq!(mode.test_plan_approval_request_count(), 1);
        assert!(
            !mode
                .test_dialog_render(0)
                .contains("Yes, auto-accept edits")
        );
        mode.test_ui_handle_input("\x1b[A");
        assert!(
            mode.test_dialog_render(0)
                .contains("› Yes, manually approve edits")
        );
        mode.test_ui_handle_input("\x03");
        assert_eq!(decision(second).await, KeepPlanning);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        assert!(!question.is_finished());
        assert!(mode.test_dialog_render(0).contains("Existing question"));
        mode.test_send_to_top_dialog("\r");
        let answers = tokio::time::timeout(Duration::from_secs(1), question)
            .await
            .expect("the suspended question should resume after approvals")
            .unwrap()
            .unwrap();
        assert_eq!(answers[0].selected_indices, vec![0]);
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        let timed_out = approve(
            &ui,
            request(false, AcceptAuto),
            Some(ExtensionUIDialogOptions {
                signal: None,
                timeout: Some(10.0),
            }),
        );
        assert_eq!(decision(timed_out).await, KeepPlanning);
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        let dropped = approve(&ui, request(false, AcceptAuto), None);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        dropped.abort();
        assert!(dropped.await.unwrap_err().is_cancelled());
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        let reset = approve(&ui, request(false, AcceptAuto), None);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        mode.test_reset_extension_ui();
        assert_eq!(decision(reset).await, KeepPlanning);
        assert_eq!(mode.test_dialog_count(), 0);

        let answered = approve(&ui, request(false, AcceptAuto), None);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        mode.test_send_to_top_dialog("\r");
        assert_eq!(decision(answered).await, AcceptAuto);
        common::wait_until(|| mode.test_dialog_count() == 0).await;
    })
    .await;
}
