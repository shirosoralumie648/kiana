//! 提问对话框的渲染、键盘输入和交互队列契约。

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_config::settings::TuiMode;
use kiana_ext_api::ui::{
    AskUserPromptAnswer, AskUserPromptOption, AskUserPromptQuestion, AskUserRequest,
    ExtensionUIDialogOptions, ExtensionUiContext,
};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_interactive::render_core::modal::{
    AskUserAnswer, AskUserDialog, AskUserOption, AskUserQuestion, ModalKey,
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

fn single() -> AskUserQuestion {
    AskUserQuestion::Single {
        prompt: "Which approach should we use?".to_string(),
        options: vec![
            AskUserOption {
                label: "Local".to_string(),
                description: Some("Keep the changes in this project".to_string()),
            },
            AskUserOption::new("Shared"),
        ],
        allow_other: true,
    }
}

fn multi() -> AskUserQuestion {
    AskUserQuestion::Multi {
        prompt: "Which checks should we run?".to_string(),
        options: vec![AskUserOption::new("Lint"), AskUserOption::new("Tests")],
        allow_all: false,
        allow_other: true,
    }
}

#[test]
fn ask_user_single_with_other() {
    let mut dialog = AskUserDialog::new(vec![single(), multi()])
        .with_headers(vec!["Approach".to_string(), "Checks".to_string()]);
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("wp09_ask_user_single_with_other", dialog.render_lines(80).join("\n"));
    });

    for key in [
        ModalKey::Down,
        ModalKey::Down,
        ModalKey::Enter,
        ModalKey::Enter,
    ] {
        assert_eq!(dialog.handle_key(key), None);
    }
    assert_eq!(dialog.current(), 0);
    assert!(!dialog.is_finished());
    assert!(
        dialog
            .render_lines(80)
            .iter()
            .any(|line| line == "Please answer all questions")
    );

    for key in [
        ModalKey::Char('自'),
        ModalKey::Char('定'),
        ModalKey::Char('义'),
        ModalKey::Enter,
    ] {
        assert_eq!(dialog.handle_key(key), None);
    }
    assert_eq!(dialog.current(), 1);
    assert!(!dialog.is_finished());
    assert_eq!(dialog.render_lines(80)[0], "Question 2/2  [Checks]");

    assert_eq!(dialog.handle_key(ModalKey::Enter), None);
    assert_eq!(dialog.current(), 1);
    assert_eq!(
        dialog.render_lines(80).last().unwrap(),
        "Please answer all questions"
    );
    for key in [ModalKey::Down, ModalKey::Space] {
        assert_eq!(dialog.handle_key(key), None);
    }
    assert_eq!(
        dialog.handle_key(ModalKey::Enter),
        Some(vec![
            AskUserAnswer::Single {
                index: None,
                label: "Other".to_string(),
                other: Some("自定义".to_string()),
            },
            AskUserAnswer::Multi {
                indices: vec![1],
                labels: vec!["Tests".to_string()],
                other: None,
            },
        ])
    );
    assert!(dialog.is_finished());
}

#[test]
fn ask_user_multi_other() {
    let mut dialog = AskUserDialog::new(vec![multi(), single()])
        .with_headers(vec!["Checks".to_string(), "Approach".to_string()]);
    for key in [
        ModalKey::Down,
        ModalKey::Space,
        ModalKey::Up,
        ModalKey::Space,
        ModalKey::Char('o'),
        ModalKey::Char('自'),
        ModalKey::Char('定'),
        ModalKey::Char('义'),
    ] {
        assert_eq!(dialog.handle_key(key), None);
    }
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("wp09_ask_user_multi_other", dialog.render_lines(80).join("\n"));
    });

    assert_eq!(dialog.handle_key(ModalKey::Enter), None);
    assert!(!dialog.is_finished());
    assert_eq!(
        dialog.answers()[0],
        Some(AskUserAnswer::Multi {
            indices: vec![0, 1],
            labels: vec!["Lint".to_string(), "Tests".to_string()],
            other: Some("自定义".to_string()),
        })
    );
}

static THEME_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    mode: InteractiveMode,
    _engine: common::TestEngine,
    _temp_dir: tempfile::TempDir,
    _faux: kiana_ai::providers::faux::FauxCore,
}

async fn fixture() -> Fixture {
    kiana_theme::init_theme(Some("dark"), false);
    let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
    let mode = InteractiveMode::new(
        host.runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    );
    Fixture {
        mode,
        _engine: host.engine,
        _temp_dir: host.temp_dir,
        _faux: host.faux,
    }
}

fn ask(
    ui: &Arc<dyn ExtensionUiContext>,
    question: &str,
    opts: Option<ExtensionUIDialogOptions>,
) -> JoinHandle<Result<Vec<AskUserPromptAnswer>, String>> {
    let ui = Arc::clone(ui);
    let request = AskUserRequest {
        questions: vec![AskUserPromptQuestion {
            question: question.to_string(),
            header: "Choice".to_string(),
            multi_select: false,
            options: ["A", "B"]
                .into_iter()
                .map(|label| AskUserPromptOption {
                    label: label.to_string(),
                    description: None,
                })
                .collect(),
        }],
    };
    tokio::task::spawn_local(async move { ui.ask_user(request, opts).await })
}

async fn declined(call: JoinHandle<Result<Vec<AskUserPromptAnswer>, String>>) {
    let result = tokio::time::timeout(Duration::from_secs(1), call)
        .await
        .expect("ask-user call should finish")
        .unwrap();
    assert_eq!(result, Err("User declined to answer questions".to_string()));
}

#[tokio::test]
async fn ask_user_dialog_closes_on_cancel() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    common::run_local(async {
        let mut fixture = fixture().await;
        let mode = &mut fixture.mode;
        let ui = mode.test_extension_ui_context();
        let baseline = mode.test_dialog_count();
        let signal = CancellationToken::new();
        let cancelled = ask(
            &ui,
            "Cancel this",
            Some(ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: None,
            }),
        );
        common::wait_until(|| mode.test_dialog_count() == baseline + 1).await;
        signal.cancel();
        declined(cancelled).await;
        common::wait_until(|| mode.test_dialog_count() == baseline).await;
        assert_eq!(mode.test_ask_user_request_count(), 0);

        let escaped = ask(&ui, "Escape this", None);
        common::wait_until(|| mode.test_dialog_count() == baseline + 1).await;
        mode.test_send_to_top_dialog("\x1b");
        declined(escaped).await;
        common::wait_until(|| mode.test_dialog_count() == baseline).await;

        let answered = ask(&ui, "Answer this", None);
        common::wait_until(|| mode.test_dialog_count() == baseline + 1).await;
        assert!(mode.test_dialog_render(baseline).contains("Other"));
        for key in [
            "\x1b[B",
            "\x1b[B",
            "\r",
            "j",
            " ",
            "k",
            "\x7f",
            "\x1b[200~自定义\x1b[201~",
            "\r",
        ] {
            mode.test_send_to_top_dialog(key);
        }
        assert_eq!(
            answered.await.unwrap().unwrap(),
            vec![AskUserPromptAnswer {
                selected_indices: vec![],
                other: Some("j 自定义".to_string()),
            }]
        );
        common::wait_until(|| mode.test_dialog_count() == baseline).await;
    })
    .await;
}

#[tokio::test]
async fn ask_user_dialog_queues_concurrent_requests_in_order() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    common::run_local(async {
        let mut fixture = fixture().await;
        let mode = &mut fixture.mode;
        let first_ui = mode.test_extension_ui_context();
        let second_ui = mode.test_extension_ui_context();
        let first = ask(&first_ui, "First question", None);
        common::wait_until(|| mode.test_ask_user_request_count() == 1).await;

        let second = ask(&second_ui, "Second question", None);
        common::wait_until(|| mode.test_ask_user_request_count() == 2).await;
        assert_eq!(mode.test_dialog_count(), 1);
        let showing = mode.test_dialog_render(0);
        assert!(showing.contains("First question"));
        assert!(!showing.contains("Second question"));

        let signal = CancellationToken::new();
        let queued = ask(
            &first_ui,
            "Cancel while queued",
            Some(ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: None,
            }),
        );
        common::wait_until(|| mode.test_ask_user_request_count() == 3).await;
        signal.cancel();
        declined(queued).await;
        common::wait_until(|| mode.test_ask_user_request_count() == 2).await;
        assert!(mode.test_dialog_render(0).contains("First question"));

        mode.test_send_to_top_dialog("\r");
        assert_eq!(first.await.unwrap().unwrap()[0].selected_indices, vec![0]);
        assert_eq!(mode.test_ask_user_request_count(), 1);
        assert!(mode.test_dialog_render(0).contains("Second question"));
        mode.test_send_to_top_dialog("\x1b[B");
        mode.test_send_to_top_dialog("\r");
        assert_eq!(second.await.unwrap().unwrap()[0].selected_indices, vec![1]);
        common::wait_until(|| mode.test_dialog_count() == 0).await;
        assert_eq!(mode.test_ask_user_request_count(), 0);
    })
    .await;
}

#[tokio::test]
async fn ask_user_dialog_closes_when_caller_drops_or_ui_resets() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    common::run_local(async {
        let mut fixture = fixture().await;
        let mode = &mut fixture.mode;
        let ui = mode.test_extension_ui_context();
        let dropped = ask(&ui, "Dropped", None);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        dropped.abort();
        assert!(dropped.await.unwrap_err().is_cancelled());
        common::wait_until(|| mode.test_dialog_count() == 0).await;

        let reset = ask(&ui, "Reset", None);
        common::wait_until(|| mode.test_dialog_count() == 1).await;
        mode.test_reset_extension_ui();
        declined(reset).await;
        assert_eq!(mode.test_dialog_count(), 0);
    })
    .await;
}
