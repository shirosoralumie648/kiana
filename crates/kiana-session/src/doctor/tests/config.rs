use super::*;
use crate::doctor::config_checks::sanitize_error_text;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::trust::manager::ProjectTrustStore;

#[test]
fn config_file_states_map_to_expected_statuses() {
    let path = Path::new("/tmp/settings.json");
    assert_eq!(
        evaluate_config_file("settings.global", path, &ConfigFileState::Missing).status,
        CheckStatus::Ok
    );
    assert_eq!(
        evaluate_config_file("settings.global", path, &ConfigFileState::Parsed).status,
        CheckStatus::Ok
    );
    for state in [
        ConfigFileState::Invalid("unexpected token".to_string()),
        ConfigFileState::Unreadable("permission denied".to_string()),
    ] {
        let check = evaluate_config_file("settings.global", path, &state);
        assert_eq!(check.status, CheckStatus::Fail);
        assert!(check.hint.is_some());
    }
}

#[tokio::test]
async fn models_states_report_provider_counts() {
    let p = Path::new("/tmp/models.json");
    assert!(evaluate_models(p, &ModelsState::Missing).status == CheckStatus::Ok);
    assert!(evaluate_models(p, &ModelsState::Loaded(0)).status == CheckStatus::Ok);
    let ok = evaluate_models(p, &ModelsState::Loaded(2));
    assert!(ok.status == CheckStatus::Ok && ok.detail.contains('2'));
    let bad = evaluate_models(p, &ModelsState::Invalid("err\nFile: /tmp/m.json".into()));
    assert!(bad.status == CheckStatus::Fail && !bad.detail.contains('\n') && bad.hint.is_some());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("models.json");
    assert_eq!(probe_models(&file).await, ModelsState::Missing);
    let map = "// jsonc\n{\"providers\":{\"openai\":{\"models\":{\"gpt-4o\":{\"mode\":\"override\",\"contextWindow\":64000},}},\"c\":{\"baseUrl\":\"https://a.test/v1\",\"api\":\"openai-completions\",\"models\":{\"m\":{\"mode\":\"define\"}}}}}";
    std::fs::write(&file, map).unwrap();
    assert_eq!(probe_models(&file).await, ModelsState::Loaded(2));
    let arr = "{\"providers\":{\"l\":{\"baseUrl\":\"https://a.test/v1\",\"api\":\"openai-completions\",\"models\":[{\"id\":\"m\"}]}}}";
    std::fs::write(&file, arr).unwrap();
    assert_eq!(probe_models(&file).await, ModelsState::Loaded(1));
    std::fs::write(&file, "{\"providers\":{\"bad\":{\"models\":\"x\"}}}").unwrap();
    assert!(matches!(probe_models(&file).await, ModelsState::Invalid(_)));
}

#[test]
fn json_syntax_errors_drop_the_excerpt_but_keep_the_position() {
    let raw = r#"Unexpected token 'x', "{"apiKey": "sk-secret"}" is not valid JSON in JSON at position 13 (line 1 column 14)"#;
    assert_eq!(
        sanitize_error_text(raw),
        "JSON syntax error: invalid JSON text at 13 (line 1 column 14)"
    );
    assert_eq!(
        sanitize_error_text("Unexpected end of JSON input"),
        "JSON syntax error: unexpected end of input"
    );
    assert_eq!(
        sanitize_error_text("Unexpected end of JSON input (line 3 column 1)"),
        "JSON syntax error: unexpected end of input (line 3 column 1)"
    );

    // 判定函数也负责兜底：即使调用方塞进来原始文案，也不会出现在报告里。
    let check = evaluate_config_file(
        "settings.global",
        Path::new("/tmp/settings.json"),
        &ConfigFileState::Invalid(raw.to_string()),
    );
    assert!(!check.detail.contains("sk-secret"));
    assert!(!check.detail.contains("apiKey"));
    assert!(
        check
            .detail
            .contains("invalid JSON text at 13 (line 1 column 14)")
    );
}

#[test]
fn migration_errors_do_not_echo_the_top_level_value() {
    let raw = "Cannot use 'in' operator to search for 'queueMode' in sk-secret";
    assert_eq!(
        sanitize_error_text(raw),
        "settings root is not a JSON object"
    );
    assert!(!sanitize_error_text(raw).contains("sk-secret"));
}

#[test]
fn serde_string_values_are_redacted_from_error_text() {
    let raw = r#"  - root: invalid type: string "sk-secret", expected u64"#;
    let sanitized = sanitize_error_text(raw);
    assert_eq!(
        sanitized,
        "  - root: invalid type: string \"…\", expected u64"
    );
    assert!(!sanitized.contains("sk-secret"));

    // schema 错误的字段路径与期望值是安全的，原样保留。
    let schema = "  - providers.openai.apiKey: must be string";
    assert_eq!(sanitize_error_text(schema), schema);
}

#[test]
fn auth_reports_configuration_without_any_values() {
    let path = Path::new("/tmp/auth.json");
    let configured = evaluate_auth(path, &AuthState::Configured(2));
    assert_eq!(configured.status, CheckStatus::Ok);
    assert!(configured.detail.contains('2'));
    assert!(!configured.detail.contains("sk-"));

    assert_eq!(
        evaluate_auth(path, &AuthState::Missing).status,
        CheckStatus::Ok
    );
    for state in [AuthState::Empty, AuthState::Configured(0)] {
        let check = evaluate_auth(path, &state);
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(check.hint.is_some());
    }

    let invalid = evaluate_auth(path, &AuthState::Invalid);
    assert_eq!(invalid.status, CheckStatus::Fail);
    assert!(invalid.hint.is_some());
}

#[test]
fn auth_probe_never_retains_secret_values() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("auth.json");

    assert_eq!(probe_auth(&path), AuthState::Missing);

    std::fs::write(&path, "{}").expect("write auth");
    assert_eq!(probe_auth(&path), AuthState::Configured(0));

    std::fs::write(
        &path,
        r#"{"anthropic":{"type":"api_key","key":"sk-doctor-secret"}}"#,
    )
    .expect("write auth");
    let state = probe_auth(&path);
    assert_eq!(state, AuthState::Configured(1));
    assert!(!format!("{state:?}").contains("sk-doctor-secret"));

    std::fs::write(&path, "   \n").expect("write auth");
    assert_eq!(probe_auth(&path), AuthState::Empty);

    std::fs::write(&path, "{not json").expect("write auth");
    assert_eq!(probe_auth(&path), AuthState::Invalid);

    std::fs::write(&path, "[]").expect("write auth");
    assert_eq!(probe_auth(&path), AuthState::Invalid);
}

#[test]
fn probe_settings_respects_trust() {
    let root = tempfile::tempdir().unwrap();
    let agent_dir = root.path().join("agent");
    let cwd = root.path().join("project");
    let project = cwd.join(".kiana");
    std::fs::create_dir(&agent_dir).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("settings.json"),
        r#"{"sandbox":{"backend":"seatbelt"}}"#,
    )
    .unwrap();
    std::fs::write(
        project.join("settings.local.json"),
        r#"{"sandbox":{"mode":"read-only"}}"#,
    )
    .unwrap();

    let trust = ProjectTrustStore::new(agent_dir.to_str().unwrap());
    for decision in [None, Some(false), Some(true)] {
        if decision.is_some() {
            trust.set(cwd.to_str().unwrap(), decision).unwrap();
        }
        let (probe, layers) = probe_settings_and_layers(&agent_dir, &cwd, Default::default());
        let merged = layers.resolve().unwrap();
        assert_eq!(probe.project_trusted, decision == Some(true));
        assert_eq!(
            merged.origin("sandbox.mode"),
            probe.project_trusted.then_some(ConfigLayerSource::Local)
        );
        assert_eq!(
            merged.origin("sandbox.backend"),
            probe.project_trusted.then_some(ConfigLayerSource::Project)
        );
    }
}

#[test]
fn settings_probe_matches_runtime_loading_semantics() {
    let root = tempfile::tempdir().expect("tempdir");
    let agent_dir = root.path().join("agent");
    let cwd = root.path().join("project");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::create_dir_all(cwd.join(".kiana")).expect("project dir");

    let empty = probe_settings(&agent_dir, &cwd);
    assert_eq!(empty.global, ConfigFileState::Missing);
    assert_eq!(empty.project, ConfigFileState::Missing);
    assert_eq!(empty.session_dir, None);

    std::fs::write(
        agent_dir.join("settings.json"),
        r#"{"sessionDir":"/tmp/kiana-doctor-sessions"}"#,
    )
    .expect("write settings");
    let valid = probe_settings(&agent_dir, &cwd);
    assert_eq!(valid.global, ConfigFileState::Parsed);
    assert_eq!(
        valid.session_dir.as_deref(),
        Some("/tmp/kiana-doctor-sessions")
    );

    std::fs::write(cwd.join(".kiana").join("settings.json"), "{broken")
        .expect("write project settings");
    let broken_project = probe_settings(&agent_dir, &cwd);
    assert_eq!(broken_project.global, ConfigFileState::Parsed);
    assert!(matches!(
        broken_project.project,
        ConfigFileState::Invalid(_)
    ));

    std::fs::write(agent_dir.join("settings.json"), "{broken").expect("write settings");
    let broken_global = probe_settings(&agent_dir, &cwd);
    assert!(matches!(broken_global.global, ConfigFileState::Invalid(_)));
}

#[tokio::test]
async fn probe_models_reports_line_for_broken_json_and_wrong_field() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("models.json");

    std::fs::write(&file, "{\n  \"providers\": {\n").unwrap();
    let ModelsState::Invalid(error) = probe_models(&file).await else {
        panic!("expected invalid models state");
    };
    assert!(
        error.contains("Failed to parse models.json: Expected property name or '}' in JSON at position 19 (line 3 column 1)"),
        "{error}"
    );
    assert!(
        error.contains(&format!("File: {}", file.display())),
        "{error}"
    );

    std::fs::write(
        &file,
        "{\n  \"providers\": {\n    \"bad\": {\"models\": \"x\"}\n  }\n}\n",
    )
    .unwrap();
    let ModelsState::Invalid(error) = probe_models(&file).await else {
        panic!("expected invalid models state");
    };
    assert!(error.contains("providers.bad.models"), "{error}");
    assert!(error.contains("(line 3 column "), "{error}");

    std::fs::write(
        &file,
        "{\n  \"providers\": {\n    \"bad\": {\n      \"api\": 42\n    }\n  }\n}\n",
    )
    .unwrap();
    let ModelsState::Invalid(error) = probe_models(&file).await else {
        panic!("expected invalid models state");
    };
    assert!(error.contains("providers.bad.api"), "{error}");
    assert!(error.contains("(line 4 column "), "{error}");
}

#[cfg(unix)]
#[test]
fn prettier_probe_distinguishes_local_links_from_external_targets() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("project");
    let bin = cwd.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("prettier");
    let target = cwd.join("node_modules/prettier.cjs");
    std::fs::File::create(cwd.join(".prettierrc.json")).unwrap();
    std::fs::File::create(&target).unwrap();
    symlink("../prettier.cjs", &tool).unwrap();
    let probe = || crate::doctor::health::prettier_check(&cwd);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(probe().is_none());
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(probe().is_some());
    let outside = root.path().join("external.cjs");
    std::fs::rename(&target, &outside).unwrap();
    symlink(outside, target).unwrap();
    assert!(probe().is_none());
}

#[test]
fn package_prettier_requires_top_level_object_in_bounded_json() {
    use std::io::Write;

    let root = tempfile::tempdir().unwrap();
    let manifest = root.path().join("package.json");
    let probe = || crate::doctor::health::package_prettier_config(root.path());
    for invalid in [
        r#"{"dependencies":{"prettier":"3"}}"#,
        r#"{"scripts":{"prettier":"prettier ."}}"#,
        r#"{"prettier":"../shared-config"}"#,
        r#"{"prettier":false}"#,
        r#"{"prettier":[]}"#,
        r#"{"prettier":{}"#,
    ] {
        std::fs::File::create(&manifest)
            .unwrap()
            .write_all(invalid.as_bytes())
            .unwrap();
        assert_eq!(probe(), None, "{invalid}");
    }
    let mut json = br#"{"prettier":{}}"#.to_vec();
    json.resize(MAX_CONFIG_BYTES as usize + 1, b' ');
    std::fs::File::create(&manifest)
        .unwrap()
        .write_all(&json)
        .unwrap();
    assert_eq!(probe(), None);
    std::fs::File::create(&manifest)
        .unwrap()
        .write_all(br#"{"prettier":{}}"#)
        .unwrap();
    assert_eq!(probe(), Some("package.json"));
}

#[cfg(unix)]
#[test]
fn package_prettier_ignores_links_and_pipes() {
    use std::io::Write;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let manifest = project.join("package.json");
    let outside = root.path().join("package.json");
    std::fs::File::create(&outside)
        .unwrap()
        .write_all(br#"{"prettier":{}}"#)
        .unwrap();
    let probe = || crate::doctor::health::package_prettier_config(&project);
    assert_eq!(probe(), None);
    symlink(outside, &manifest).unwrap();
    assert_eq!(probe(), None);
    std::fs::remove_file(&manifest).unwrap();
    let name = std::ffi::CString::new(manifest.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a live NUL-terminated path in this test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert_eq!(probe(), None);
}

#[test]
fn inactive_settings_check_is_ok_without_dead_settings() {
    let check = inactive_settings_check(&ConfigLayerView::empty());
    assert_eq!(check.name, CONFIG_INACTIVE_CHECK);
    assert_eq!(check.status, CheckStatus::Ok);
    assert_eq!(check.detail, "所检查的配置层中未发现已知无作用的设置");
    assert!(check.hint.is_none());
}

#[test]
fn inactive_settings_check_lists_dead_settings_with_sources_and_replacements() {
    let root = tempfile::tempdir().unwrap();
    let agent_dir = root.path().join("agent");
    let cwd = root.path().join("project");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::create_dir_all(cwd.join(".kiana")).unwrap();
    std::fs::write(
        agent_dir.join("settings.json"),
        r#"{"statusLine":{"type":"items"},"notifications":{"enabled":true}}"#,
    )
    .unwrap();
    std::fs::write(
        cwd.join(".kiana").join("settings.json"),
        r#"{"diff":{"wordLevel":true}}"#,
    )
    .unwrap();

    let layers = collect_config_layers_with_policy(&agent_dir, &cwd, Default::default());
    let ignored = collect_config_layers_with_policy(
        &agent_dir,
        &cwd,
        SettingsLoadPolicy {
            skip_user_project_local: true,
            read_only: true,
        },
    );
    assert!(
        ignored
            .inactive_settings()
            .iter()
            .all(|(source, _)| !matches!(
                source,
                ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
            ))
    );
    let check = inactive_settings_check(&layers);
    assert_eq!(check.name, CONFIG_INACTIVE_CHECK);
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check.detail.contains("statusLine.type (global)"),
        "{}",
        check.detail
    );
    assert!(
        check.detail.contains("notifications.enabled (global)"),
        "{}",
        check.detail
    );
    assert!(
        check.detail.contains("diff.wordLevel (project)"),
        "{}",
        check.detail
    );
    let hint = check.hint.as_deref().unwrap();
    assert!(hint.contains("确认后再手动修改"), "{hint}");
    assert!(
        hint.contains("`notifications.enabled` 请改用 `ui.notify`"),
        "{hint}"
    );
}
