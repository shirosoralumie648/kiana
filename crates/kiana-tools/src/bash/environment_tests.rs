use super::*;

#[test]
fn settings_env_is_applied_after_scrub() {
    let name = "KIANA_TEST_BASH_API_KEY";
    let settings_env = IndexMap::from([(name.to_string(), "configured".to_string())]);
    assert!(is_sensitive_subprocess_env_name(name));
    let context = resolve_spawn_context(
        "true".to_string(),
        ".".to_string(),
        None,
        false,
        true,
        &settings_env,
        &crate::definition::missing_tool_context(),
    );
    assert_eq!(
        context.env.get(name).map(String::as_str),
        Some("configured")
    );
    assert!(!format!("{context:?}").contains("configured"));
}

#[test]
fn project_env_reserved_names_are_dropped() {
    let mut settings_env: IndexMap<String, String> = SESSION_ENV_NAMES
        .iter()
        .map(|name| (name.to_string(), "spoofed".to_string()))
        .collect();
    settings_env.insert("kiana_session_id".to_string(), "spoofed".to_string());
    settings_env.insert("E2E_MARK".to_string(), "project".to_string());
    let context = resolve_spawn_context(
        "true".to_string(),
        ".".to_string(),
        None,
        false,
        true,
        &settings_env,
        &crate::definition::missing_tool_context(),
    );
    for key in SESSION_ENV_NAMES {
        assert!(!context.env.contains_key(*key));
    }
    assert!(!context.env.contains_key("kiana_session_id"));
    assert_eq!(
        context.env.get("E2E_MARK").map(String::as_str),
        Some("project")
    );
}

#[test]
fn remote_environment_starts_with_explicit_settings() {
    let settings_env = IndexMap::from([("PROJECT_SETTING".to_owned(), "remote".to_owned())]);
    let context = resolve_spawn_context(
        "true".to_owned(),
        ".".to_owned(),
        None,
        false,
        false,
        &settings_env,
        &crate::definition::missing_tool_context(),
    );
    assert_eq!(context.env, settings_env);
}
