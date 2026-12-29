use super::*;

fn owner(pid: u32) -> SessionLeaseOwner {
    SessionLeaseOwner {
        pid,
        process_start_token: None,
        session_id: None,
        acquired_at: String::new(),
    }
}

#[tokio::test]
async fn selected_previous_replaced_before_open_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let path = temp.path().join("selected.jsonl");
    let header = format!(
        "{}\n",
        kiana_json::stringify_native(&serde_json::json!({
            "type": "session", "version": 3, "id": "selected",
            "timestamp": "2025-01-01T00:00:00Z", "cwd": dir
        }))
    );
    std::fs::write(&path, &header).unwrap();
    let sessions = SessionManager::list_selected(dir, Some(dir), None, None)
        .await
        .unwrap();
    let selected = sessions.first().expect("session listed");
    std::fs::rename(&path, temp.path().join("original.bak")).unwrap();
    std::fs::write(&path, &header).unwrap();
    let output = Output::capture();
    let settings = SettingsManager::in_memory(Default::default());
    assert!(
        open_selected_with_handoff(selected, dir, Some(dir), &settings, &output)
            .await
            .is_err()
    );
    assert!(!output.captured_stderr().is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), header);
}

#[tokio::test]
async fn continue_busy_notice_and_open_target_share_sorted_candidate() {
    use kiana_session_core::session_writer_lease::SessionWriterLease;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let a = temp.path().join("a.jsonl");
    let b = temp.path().join("b.jsonl");
    for (path, id, timestamp) in [(&a, "recent", 2000), (&b, "older", 1000)] {
        let header = format!(
            "{}\n",
            kiana_json::stringify_native(&serde_json::json!({
                "type": "session", "version": 4, "id": id,
                "timestamp": "2025-01-01T00:00:00Z", "cwd": dir
            }))
        );
        let message = format!(
            "{{\"type\":\"message\",\"id\":\"m\",\"message\":{{\"role\":\"user\",\"content\":\"{id}\",\"timestamp\":{timestamp}}}}}\n"
        );
        std::fs::write(path, format!("{header}{message}")).unwrap();
    }
    let settings = SettingsManager::in_memory(Default::default());
    let output = Output::capture();
    let lease = SessionWriterLease::acquire_for_session(&a, Some("recent")).unwrap();
    assert!(
        continue_with_handoff(dir, Some(dir), &settings, &output)
            .await
            .is_err()
    );
    assert!(output.captured_stderr().contains("recent"));
    drop(lease);
    let lease = SessionWriterLease::acquire_for_session(&b, Some("older")).unwrap();
    let sessions = SessionManager::list_selected(dir, Some(dir), None, None)
        .await
        .unwrap();
    let error = SessionManager::open_selected(&sessions[1], Some(dir), false)
        .err()
        .unwrap();
    assert!(error.is_session_busy());
    let output = Output::capture();
    let manager = continue_with_handoff(dir, Some(dir), &settings, &output)
        .await
        .unwrap();
    assert_eq!(manager.get_session_file(), a.to_str());
    assert!(output.captured_stderr().is_empty());
    drop(lease);
}

#[test]
fn owner_notice_states_the_other_window_without_exposing_a_path() {
    assert_eq!(owner_notice(None), "这个会话正在另一个窗口使用。");
    assert_eq!(
        owner_notice(Some(&owner(0))),
        "这个会话正在另一个窗口使用。"
    );
    let notice = owner_notice(Some(&owner(4321)));
    assert_eq!(notice, "这个会话正在另一个窗口使用（进程 4321）。");
    assert!(!notice.contains('/'));
    assert!(!notice.contains(".jsonl"));
}

#[test]
fn session_title_falls_back_and_strips_control_characters() {
    assert_eq!(sanitize_title("   "), "未命名对话");
    assert_eq!(sanitize_title(" 修复\t登录\n问题 "), "修复 登录 问题");
}
#[tokio::test]
async fn startup_takeover_prepares_read_only_without_requesting_release() {
    use kiana_session_core::session_writer_lease::{SessionWriterLease, takeover_requested};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let path = temp.path().join("startup.jsonl");
    let data = format!(
        "{{\"type\":\"session\",\"version\":4,\"id\":\"startup\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"{dir}\"}}\n{{\"type\":\"message\",\"id\":\"m\",\"message\":{{\"role\":\"user\",\"content\":\"hello\",\"timestamp\":1}}}}\n"
    );
    std::fs::write(&path, data).unwrap();
    let writer = SessionWriterLease::acquire_for_session(&path, Some("startup")).unwrap();
    let sessions = SessionManager::list_selected(dir, Some(dir), None, None)
        .await
        .unwrap();
    let selected = sessions.first().expect("listed session");
    for mut manager in [
        prepare_path_takeover(path.to_str().unwrap(), Some(dir)).unwrap(),
        prepare_selected_takeover(selected, Some(dir)).unwrap(),
    ] {
        assert!(manager.is_read_only());
        assert!(manager.take_startup_bound_takeover());
        assert!(!manager.take_startup_bound_takeover());
        assert!(
            !takeover_requested(&path),
            "startup must not request legacy release"
        );
        assert!(is_busy_with_owner(&path).is_some());
    }
    drop(writer);
}
#[tokio::test]
async fn startup_runtime_checks_model_before_requesting_release() {
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_writer_lease::{SessionWriterLease, takeover_requested};

    tokio::task::LocalSet::new().run_until(async {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let path = temp.path().join("startup-invalid.jsonl");
        let data = format!("{{\"type\":\"session\",\"version\":4,\"id\":\"startup-invalid\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":\"{dir}\"}}\n{{\"type\":\"model_change\",\"id\":\"model\",\"provider\":\"missing-provider\",\"modelId\":\"missing-model\"}}\n{{\"type\":\"message\",\"id\":\"m\",\"parentId\":\"model\",\"message\":{{\"role\":\"user\",\"content\":\"hello\",\"timestamp\":1}}}}\n");
        std::fs::write(&path, data).unwrap();
        let writer = SessionWriterLease::acquire_for_session(&path, Some("startup-invalid")).unwrap();
        let mut manager = prepare_path_takeover(path.to_str().unwrap(), Some(dir)).unwrap();
        let requested = manager.take_startup_bound_takeover();
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions { models_path: ModelsPathOption::Disabled, allow_model_network: false, refresh_on_create: Some(false), ..Default::default() }).await.unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(dir.into()), agent_dir: Some(dir.into()), model_runtime: Some(runtime),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            session_manager: Some(manager), skip_default_model_discovery: true,
            ..Default::default()
        }).await.unwrap().session;
        let error = finish_startup_takeover(&session, requested).await.expect_err("missing model");
        assert!(error.to_string().contains("接手模型不可用"), "{error}");
        assert!(session.is_read_only());
        assert!(!takeover_requested(&path));
        assert!(!session.with_session_manager_mut(|manager| manager.has_bound_takeover_request()).unwrap());
        assert!(is_busy_with_owner(&path).is_some());
        session.dispose();
        drop(writer);
    }).await;
}

#[tokio::test]
async fn legacy_path_open_migrates_once_without_confusing_own_lease_for_another_window() {
    use kiana_session_core::session_writer_lease::SessionWriterLease;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let path = temp.path().join("legacy.jsonl");
    let encoded_dir = kiana_json::stringify(&serde_json::json!(dir));
    let original = format!(
        "{{\"type\":\"session\",\"version\":3,\"id\":\"legacy\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":{encoded_dir}}}\n{{\"type\":\"message\",\"id\":\"m\",\"message\":{{\"role\":\"user\",\"content\":\"retained\",\"timestamp\":1}}}}\n"
    );
    std::fs::write(&path, &original).unwrap();
    let settings = SettingsManager::in_memory(Default::default());
    let output = Output::capture();
    let manager =
        open_path_with_handoff(path.to_str().unwrap(), dir, Some(dir), &settings, &output)
            .await
            .unwrap();
    assert!(output.captured_stderr().is_empty());
    let migrated = std::fs::read_to_string(&path).unwrap();
    assert!(migrated.contains("retained"));
    assert!(migrated.contains("\"version\":4"));
    let backup = std::fs::read_dir(temp.path())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("legacy.jsonl.bak-")
        })
        .unwrap();
    assert_eq!(std::fs::read_to_string(backup.path()).unwrap(), original);
    let second = Output::capture();
    assert!(
        open_path_with_handoff(path.to_str().unwrap(), dir, Some(dir), &settings, &second)
            .await
            .is_err()
    );
    assert!(second.captured_stderr().contains("正在另一个窗口使用"));
    drop(manager);
    let lease = SessionWriterLease::acquire(&path).unwrap();
    let third = Output::capture();
    assert!(
        open_path_with_handoff(path.to_str().unwrap(), dir, Some(dir), &settings, &third)
            .await
            .is_err()
    );
    assert!(third.captured_stderr().contains("正在另一个窗口使用"));
    drop(lease);
    let reopened = Output::capture();
    assert!(
        open_path_with_handoff(path.to_str().unwrap(), dir, Some(dir), &settings, &reopened)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn occupied_legacy_session_is_not_migrated_by_another_open_in_same_process() {
    use kiana_session_core::session_writer_lease::SessionWriterLease;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    let path = temp.path().join("busy-legacy.jsonl");
    let encoded_dir = kiana_json::stringify(&serde_json::json!(dir));
    let original = format!(
        "{{\"type\":\"session\",\"version\":3,\"id\":\"legacy\",\"timestamp\":\"2025-01-01T00:00:00Z\",\"cwd\":{encoded_dir}}}\n"
    );
    std::fs::write(&path, &original).unwrap();
    let lease = SessionWriterLease::acquire(&path).unwrap();
    let settings = SettingsManager::in_memory(Default::default());
    let output = Output::capture();
    assert!(
        open_path_with_handoff(path.to_str().unwrap(), dir, Some(dir), &settings, &output)
            .await
            .is_err()
    );
    assert!(output.captured_stderr().contains("正在另一个窗口使用"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    drop(lease);
}
