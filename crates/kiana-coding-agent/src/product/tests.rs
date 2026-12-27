use super::*;
use std::fs;

#[test]
fn crash_frames_are_relative_offsets_without_paths() {
    let base = 0x7f00_0000_0000usize;
    let first = frame_from_address(base + 0x1234, base, base).unwrap();
    assert_eq!(
        first,
        frame_from_address(base + 0x1234, base, base).unwrap()
    );
    assert_ne!(
        first,
        frame_from_address(base + 0x1235, base, base).unwrap()
    );
    assert_eq!(first.as_offset(), 0x1234);
    assert_eq!(String::from(first), "0000000000001234");
    assert!(frame_from_address(base + 0x1234, base, base + 0x1000).is_none());
    assert!(frame_from_address(base + 0x1234, 0, 0).is_none());
    let value =
        serde_json::to_value(crash_event(Some("v0.2.0-abc-linux-x86_64"), vec![first])).unwrap();
    assert_eq!(value["buildId"], "v0.2.0-abc-linux-x86_64");
    let json = kiana_json::js_object::stringify(&value);
    for forbidden in ["secret", "private", "kiana", "name.rs", "/"] {
        assert!(!json.contains(forbidden));
    }
}

#[test]
fn crash_event_without_a_build_id_still_carries_offsets() {
    let stack = vec![FrameId::from_offset(0x1234)];
    let event = crash_event(None, stack.clone());
    assert_eq!(event, crash_event(None, stack.clone()));
    // 没注入 KIANA_BUILD_ID 的 dev 构建也没有 buildId，stack 仍是相对偏移，只是无法用符号包还原。
    let untagged = serde_json::to_value(&event).unwrap();
    assert!(untagged.get("buildId").is_none());
    assert_eq!(untagged["stack"][0], "0000000000001234");
    let tagged = serde_json::to_value(crash_event(Some("v0.2.0-abc-linux-x86_64"), stack)).unwrap();
    assert_eq!(tagged["buildId"], "v0.2.0-abc-linux-x86_64");
    assert_eq!(tagged["stack"][0], "0000000000001234");
    let filtered =
        serde_json::to_value(crash_event(Some("bad id"), vec![FrameId::from_offset(1)])).unwrap();
    assert!(filtered.get("buildId").is_none());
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
    let crashes: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e, Event::Crash { .. }))
        .collect();
    assert_eq!(crashes.len(), 1);
    let value = serde_json::to_value(crashes[0]).unwrap();
    let stack = value["stack"].as_array().unwrap();
    assert!(!stack.is_empty(), "测试进程里应能捕获到主模块帧");
    assert!(stack.len() <= MAX_STACK);
    for frame in stack {
        let frame = frame.as_str().unwrap();
        assert_eq!(frame.len(), 16);
        assert!(frame.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
