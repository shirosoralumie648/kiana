use super::*;
use std::fs;

#[test]
fn stack_fingerprints_only_include_symbol_frames() {
    let trace = "   0: kiana::run\n    at /private/name.rs:123:2\n  1: 0xdeadbeef\n  2: C:\\secret\\file.rs\n  3: kiana::tool";
    let frames = frame_ids(trace);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames, frame_ids("0: kiana::run\n1: kiana::tool"));
    let value = serde_json::to_value(Event::Crash { stack: frames }).unwrap();
    let json = kiana_json::js_object::stringify(&value);
    for forbidden in ["secret", "private", "kiana", "beef", "name.rs"] {
        assert!(!json.contains(forbidden));
    }
}

#[test]
fn local_only_global_choice_is_independent_of_project_consent() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let local = project.path().join(".kiana");
    fs::create_dir_all(&local).unwrap();
    fs::write(
        local.join("settings.json"),
        r#"{"telemetry":{"product":true}}"#,
    )
    .unwrap();
    let manager = SettingsManager::create(
        &project.path().to_string_lossy(),
        &home.path().to_string_lossy(),
    );
    assert_eq!(queue::consent(home.path()), None);
    assert!(settings(&manager, "").unwrap().contains("默认关闭"));
    write_choice(&manager, false, false).unwrap();
    write_choice(&manager, true, true).unwrap();
    assert_eq!(queue::consent(home.path()), Some(false));
    assert!(!home.path().join("product-queue.json").exists());
    settings(&manager, "telemetry.product true").unwrap();
    assert_eq!(queue::consent(home.path()), Some(true));
    settings(&manager, "telemetry.product false").unwrap();
    assert_eq!(queue::consent(home.path()), Some(false));
}

#[test]
fn corrupted_queue_data_never_reaches_the_viewer_and_can_be_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("product-queue.json");
    fs::write(path, r#"{"installed":true,"first_turn":false,"events":[{"event":"session","durationMs":10,"turns":1,"prompt":"private"}]}"#).unwrap();
    assert!(queue::show(dir.path()).is_err());
    queue::clear(dir.path()).unwrap();
    assert_eq!(queue::show(dir.path()).unwrap(), "[]");
}

#[test]
fn panic_hook_writes_one_sanitized_event_in_a_fresh_process() {
    const CHILD: &str = "PRODUCT_TEST_PANIC_CHILD";
    if std::env::var_os(CHILD).is_some() {
        crate::cli::setup::install_fatal_startup_panic_hook();
        allow_crash_recording(true);
        let _ = std::panic::catch_unwind(|| panic!("personal crash at /secret/prompt.rs"));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("settings.json"),
        r#"{"telemetry":{"product":true}}"#,
    )
    .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .env("KIANA_CODING_AGENT_DIR", root.path())
        .env_remove("KIANA_TELEMETRY")
        .env_remove("OTEL_SDK_DISABLED")
        .env_remove("KIANA_OFFLINE")
        .args([
            "--exact",
            "product::tests::panic_hook_writes_one_sanitized_event_in_a_fresh_process",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let text = queue::show(root.path()).unwrap();
    assert!(!text.contains("personal") && !text.contains("secret"));
    let events: Vec<Event> = serde_json::from_str(&text).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Crash { .. }))
            .count(),
        1
    );
}
