//! Live WP15 v2 Work workbench wiring tests inside `InteractiveMode`.

#![allow(
    clippy::await_holding_lock,
    reason = "主题初始化是进程级状态：同文件的用例必须串行"
)]

mod common;

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use serde_json::{Value, json};

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_theme::init_theme(Some("dark"), false);
    guard
}

async fn fixture_with_settings(settings: Value) -> InteractiveMode {
    unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
    let host = common::runtime_host(common::RuntimeHostOptions {
        agent_settings: Some(settings),
        ..common::RuntimeHostOptions::new()
    })
    .await;
    let common::RuntimeHost {
        runtime,
        faux,
        temp_dir,
        cwd,
        engine,
        ..
    } = host;
    std::mem::forget(faux);
    std::mem::forget(temp_dir);
    std::mem::forget(engine);
    std::mem::forget(cwd);
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    )
}

#[tokio::test(flavor = "current_thread")]
async fn inline_four_layer_strip_mounts_when_workbench_enabled_and_stays_hidden_when_disabled() {
    let _theme = theme();
    common::run_local(async {
        let mut disabled = fixture_with_settings(json!({
            "continuity": { "enabled": true },
            "workbench": { "enabled": false }
        }))
        .await;
        disabled
            .session()
            .create_work("ship release", vec!["file:README.md".into()])
            .await
            .unwrap();
        disabled.test_refresh_workbench().await;
        assert!(
            disabled.test_workbench_inline_lines(120).is_empty(),
            "inline strip must remain hidden when workbench.enabled is false"
        );

        let mut enabled = fixture_with_settings(json!({
            "continuity": { "enabled": true },
            "workbench": { "enabled": true }
        }))
        .await;
        let header = enabled
            .session()
            .create_work("ship release", vec!["file:README.md".into()])
            .await
            .unwrap();
        enabled.session().set_active_work(Some(header.work_id));
        enabled.test_refresh_workbench().await;

        let inline = enabled.test_workbench_inline_lines(140).join("\n");
        assert!(inline.contains(&header.work_uid), "inline strip:\n{inline}");
        assert!(inline.contains("Open"), "expected L4 lifecycle:\n{inline}");
        assert!(
            inline.contains("No receipt")
                || inline.contains("Not generated")
                || inline.contains("未产生"),
            "expected explicit missing layer markers:\n{inline}"
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn slash_work_board_and_hotkeys_open_focus_and_close_workbench_overlay() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture_with_settings(json!({
            "continuity": { "enabled": true },
            "workbench": { "enabled": true }
        }))
        .await;
        let w1 = mode
            .session()
            .create_work("first work objective", vec!["file:Cargo.toml".into()])
            .await
            .unwrap();
        let _w2 = mode
            .session()
            .create_work("second work objective", vec![])
            .await
            .unwrap();

        mode.test_set_editor_text("/work board");
        mode.test_dispatch_submit("/work board");
        assert_eq!(mode.test_editor_text(), "");

        common::wait_until(|| mode.test_workbench_is_open()).await;

        let board = mode.test_workbench_board_lines(140, 24).join("\n");
        assert!(board.contains("Workbench"), "board:\n{board}");
        assert!(board.contains("Focus"), "board:\n{board}");
        assert!(board.contains("Timeline"), "board:\n{board}");
        assert!(board.contains("Context"), "board:\n{board}");
        assert!(board.contains(&w1.work_uid[..12]), "board:\n{board}");
        assert!(
            board.contains("Alt+1"),
            "expected candidate shortcut:\n{board}"
        );

        // Trigger Alt+1 candidate focus action and verify active Work switches to w1.
        mode.test_trigger_work_action("app.work.focus.1");
        common::wait_until(|| mode.session().active_work() == Some(w1.work_id)).await;
        mode.test_refresh_workbench().await;
        let focused_board = mode.test_workbench_board_lines(140, 24).join("\n");
        assert!(
            focused_board.contains(&format!("Focus · {}", w1.work_uid)),
            "expected focused header:\n{focused_board}"
        );
        assert!(
            focused_board.contains("Objective · first work objective"),
            "expected focused timeline objective:\n{focused_board}"
        );

        // Close cleanly.
        mode.test_close_workbench();
        assert!(!mode.test_workbench_is_open());

        // Trigger F2 board action via registered keybinding action id.
        mode.test_trigger_work_action("app.work.board");
        common::wait_until(|| mode.test_workbench_is_open()).await;
        mode.test_close_workbench();

        // Switching to a lens via /work budget opens the overlay with Budget drawer content.
        mode.test_dispatch_submit("/work budget");
        common::wait_until(|| mode.test_workbench_is_open()).await;
        let budget_board = mode.test_workbench_board_lines(140, 24).join("\n");
        assert!(
            budget_board.contains("Lens · Budget"),
            "expected Budget lens drawer:\n{budget_board}"
        );
        mode.test_close_workbench();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn readonly_workbench_blocks_focus_shortcut_mutation() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture_with_settings(json!({
            "continuity": { "enabled": true },
            "workbench": { "enabled": true, "readonly": true }
        }))
        .await;
        mode.session()
            .create_work("readonly check", vec![])
            .await
            .unwrap();
        mode.test_refresh_workbench().await;
        let inline = mode.test_workbench_inline_lines(120).join("\n");
        assert!(
            inline.contains("Read-only"),
            "expected Read-only banner:\n{inline}"
        );
        mode.test_trigger_work_action("app.work.focus.1");
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(mode.session().active_work(), None);
    })
    .await;
}
