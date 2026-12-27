//! WP05-S6 的后台并发设置与诊断验收。
//!
//! 使用 `cargo nextest run -p kiana-session --test background_limits` 独立运行每个用例，
//! 进程级并发上限由 `OnceLock` 保存。

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{HarnessOptions, create_harness, faux_text_response, run, settings_from_json};
use kiana_config::settings::{
    BackgroundModelSetting, BackgroundSettings, DiagnosticKind, SettingsManager,
};
use kiana_session::background::{
    BackgroundDiagnostic, BackgroundTaskHandle, BackgroundTaskManager, BackgroundTaskSpec,
    BackgroundTaskStatus, TaskOutcome, effective_background_concurrency, resolve_background_limits,
};
use kiana_session::continuity::{ContinuityOptions, ContinuityRuntime};
use serde_json::json;
use tokio::sync::{Semaphore, oneshot};

#[test]
fn resolve_matrix() {
    let env_warning = |raw: &str| BackgroundDiagnostic {
        kind: DiagnosticKind::Warning,
        message: format!(
            "Invalid KIANA_BACKGROUND_CONCURRENCY=\"{raw}\" (expected positive integer); ignored"
        ),
    };
    let settings_warning = || BackgroundDiagnostic {
        kind: DiagnosticKind::Warning,
        message: "background.maxConcurrency must be an integer between 1 and 4294967295"
            .to_string(),
    };
    for (settings, env, limit, diagnostics) in [
        (None, None, 8, vec![]),
        (None, Some("2"), 2, vec![]),
        (None, Some("abc"), 8, vec![env_warning("abc")]),
        (None, Some("0"), 8, vec![env_warning("0")]),
        (Some(2), None, 2, vec![]),
        (Some(2), Some("5"), 2, vec![]),
        (Some(5), Some("2"), 2, vec![]),
        (Some(2), Some("abc"), 2, vec![env_warning("abc")]),
        (Some(0), None, 8, vec![settings_warning()]),
        (Some(0), Some("2"), 2, vec![settings_warning()]),
        (
            Some(0),
            Some("abc"),
            8,
            vec![settings_warning(), env_warning("abc")],
        ),
        (None, Some(" 7 "), 7, vec![]),
    ] {
        assert_eq!(
            resolve_background_limits(settings, env),
            (limit, diagnostics),
            "settings={settings:?}, env={env:?}"
        );
    }
    assert_eq!(
        resolve_background_limits(None, Some(" abc ")),
        (8, vec![env_warning(" abc ")])
    );
    let beyond_max_permits = (Semaphore::MAX_PERMITS + 1).to_string();
    assert_eq!(
        resolve_background_limits(None, Some(&beyond_max_permits)),
        (8, vec![env_warning(&beyond_max_permits)])
    );
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

async fn record_status(
    manager: &BackgroundTaskManager,
    task_id: &str,
) -> Option<BackgroundTaskStatus> {
    manager
        .task(task_id)
        .await
        .expect("task record")
        .map(|record| record.status)
}

async fn start_blocked_task(
    manager: &Arc<BackgroundTaskManager>,
    session_id: &str,
    name: &'static str,
    started: Arc<AtomicBool>,
) -> (BackgroundTaskHandle, oneshot::Sender<()>) {
    let (release, wait) = oneshot::channel();
    let task = manager
        .start(
            BackgroundTaskSpec::new(session_id, "turn-1", "agent").with_description(name),
            move |_context| async move {
                started.store(true, Ordering::SeqCst);
                wait.await.expect("release worker");
                TaskOutcome::completed(name)
            },
        )
        .await
        .expect("start task");
    (task, release)
}

#[tokio::test(flavor = "current_thread")]
async fn settings_drives_semaphore() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let options = ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: true,
            work: false,
            acceptance: false,
            ..ContinuityOptions::new(state_dir.path())
        };
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "background": {"maxConcurrency": 2}
            }))),
            continuity: Some(options),
            ..Default::default()
        })
        .await;
        assert_eq!(effective_background_concurrency(), 2);
        let manager = harness
            .session
            .background_task_manager()
            .expect("manager")
            .clone();
        let session_id = harness.session.session_id();

        let first_started = Arc::new(AtomicBool::new(false));
        let second_started = Arc::new(AtomicBool::new(false));
        let third_started = Arc::new(AtomicBool::new(false));
        let (first, release_first) =
            start_blocked_task(&manager, &session_id, "first", Arc::clone(&first_started)).await;
        let (second, release_second) =
            start_blocked_task(&manager, &session_id, "second", Arc::clone(&second_started)).await;
        let (third, release_third) =
            start_blocked_task(&manager, &session_id, "third", Arc::clone(&third_started)).await;

        assert_eq!(
            record_status(&manager, &third.task_id).await,
            Some(BackgroundTaskStatus::Queued)
        );
        assert!(!third_started.load(Ordering::SeqCst));
        wait_until("first two workers to start", || {
            first_started.load(Ordering::SeqCst) && second_started.load(Ordering::SeqCst)
        })
        .await;

        release_first.send(()).expect("release first");
        wait_until("third worker to start", || {
            third_started.load(Ordering::SeqCst)
        })
        .await;
        assert_eq!(
            record_status(&manager, &third.task_id).await,
            Some(BackgroundTaskStatus::Running)
        );
        release_second.send(()).expect("release second");
        release_third.send(()).expect("release third");
        wait_until("three notifications", || {
            harness.session.pending_background_notifications() == 3
        })
        .await;

        // 父会话下一轮消费通知，核对每条通知对应的任务 ID。
        harness.set_responses(vec![faux_text_response("noted")]);
        harness
            .session
            .prompt("continue".to_string(), Default::default())
            .await
            .expect("consume background notifications");
        let messages = serde_json::to_value(harness.session.messages()).expect("messages");
        let notifications: Vec<_> = messages
            .as_array()
            .expect("message array")
            .iter()
            .filter(|message| message["customType"] == "kiana.background-task")
            .map(|message| &message["details"])
            .collect();
        assert_eq!(notifications.len(), 3, "{notifications:?}");
        for task in [first, second, third] {
            assert_eq!(
                notifications
                    .iter()
                    .filter(|details| details["taskId"].as_str() == Some(task.task_id.as_str()))
                    .count(),
                1,
                "{notifications:?}"
            );
        }
        assert_eq!(harness.session.pending_background_notifications(), 0);
        harness.cleanup();
    })
    .await;
}

#[test]
fn process_pool_conflict_diagnostic() {
    let temp = tempfile::tempdir().expect("temp");
    let options = |name, background, limit| ContinuityOptions {
        execution: false,
        checkpoints: false,
        background,
        work: false,
        acceptance: false,
        background_max_concurrency: Some(limit),
        ..ContinuityOptions::new(temp.path().join(name))
    };

    let disabled = ContinuityRuntime::new(options("disabled", false, 1));
    assert!(disabled.background_manager().is_none());
    assert!(disabled.diagnostics().is_empty());

    let first = ContinuityRuntime::new(options("first", true, 2));
    assert!(first.diagnostics().is_empty());
    assert_eq!(effective_background_concurrency(), 2);

    let second = ContinuityRuntime::new(options("second", true, 5));
    assert_eq!(
        second.diagnostics(),
        vec![
            "background.maxConcurrency ignored: process pool already initialized to 2".to_string()
        ]
    );
    assert_eq!(effective_background_concurrency(), 2);
}

#[test]
fn background_settings_parse_and_validate() {
    let defaults = BackgroundSettings {
        max_concurrency: 8,
        model: BackgroundModelSetting::Auto,
        retention_ms: 604_800_000,
    };
    let manager = SettingsManager::in_memory(settings_from_json(json!({})));
    assert_eq!(
        manager.get_background_settings_with_diagnostics(),
        (defaults.clone(), vec![])
    );
    for (background, needle) in [
        (json!({"maxConcurrency": 0}), "background.maxConcurrency"),
        (json!({"maxConcurrency": -1}), "background.maxConcurrency"),
        (json!({"maxConcurrency": "3"}), "background.maxConcurrency"),
        (json!({"maxConcurrency": 3.5}), "background.maxConcurrency"),
        (
            json!({"maxConcurrency": 4_294_967_296_u64}),
            "background.maxConcurrency",
        ),
        (json!({"model": ""}), "background.model"),
        (json!({"model": 7}), "background.model"),
        (json!({"retentionMs": -1}), "background.retentionMs"),
        (json!({"retentionMs": "7d"}), "background.retentionMs"),
        (json!({"bogus": 1}), "background.bogus"),
        (json!(true), "background must be an object"),
    ] {
        let manager =
            SettingsManager::in_memory(settings_from_json(json!({"background": background})));
        let (settings, diagnostics) = manager.get_background_settings_with_diagnostics();
        assert_eq!(settings, defaults);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].kind, DiagnosticKind::Warning);
        assert!(diagnostics[0].message.contains(needle), "{diagnostics:?}");
    }

    let manager = SettingsManager::in_memory(settings_from_json(json!({
        "background": {"maxConcurrency": 2, "model": "off", "retentionMs": 0}
    })));
    assert_eq!(
        manager.get_background_settings_with_diagnostics(),
        (
            BackgroundSettings {
                max_concurrency: 2,
                model: BackgroundModelSetting::Off,
                retention_ms: 0,
            },
            vec![]
        )
    );
}
