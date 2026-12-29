use std::fs;
use std::path::Path;

use kiana_config::settings::schema::{Settings, SettingsInput, validate_settings_schema};
use kiana_config::settings::strict::{
    StrictDiagnosticKind, parse_strict_settings, strict_settings_schema,
};
use kiana_config::settings::{
    ConfigPaths, GitSettings, IdeDiffTool, IdeSettings, ReviewEffort, ReviewSettings,
    SettingsManager, SettingsManagerCreateOptions,
};
use kiana_json::{parse, stringify};

#[test]
fn web_search_settings_match_the_effective_typed_snapshot() {
    use kiana_config::settings::SettingsScope;
    use kiana_config::settings::storage::{InMemorySettingsStorage, SettingsStorage};
    use std::sync::Arc;

    for (text, max_uses) in [
        (r#"{}"#, None),
        (r#"{"web":false}"#, None),
        (r#"{"web":{"search":null}}"#, None),
        (r#"{"web":{"search":{"maxUses":3}}}"#, Some(3)),
    ] {
        let storage = Arc::new(InMemorySettingsStorage::new());
        storage
            .with_lock(SettingsScope::Global, &mut |_| Ok(Some(text.into())))
            .unwrap();
        let manager = SettingsManager::from_storage(storage);
        let search = manager.get_web_search_settings();
        assert_eq!(search.as_ref().and_then(|search| search.max_uses), max_uses);
        assert_eq!(
            search,
            manager.get_settings().web.and_then(|web| web.search)
        );
    }
}

#[test]
fn wp20_settings_ide_git_review_defaults_merge_and_strict_validation() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    let agent_dir = dir.path().join("agent");
    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    fs::create_dir_all(&agent_dir).unwrap();
    let paths = ConfigPaths {
        system_dir: dir.path().join("system"),
        managed_settings: dir.path().join("managed.json"),
        enterprise_settings: dir.path().join("enterprise.json"),
        user_settings: agent_dir.join("settings.json"),
    };
    let manager = || {
        SettingsManager::create_with_config_paths(
            cwd.to_str().unwrap(),
            agent_dir.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &paths,
        )
    };
    let write = |path: &Path, text: &str| {
        fs::write(path, stringify(&parse(text).unwrap())).unwrap();
    };

    let empty = manager();
    let ide = empty.get_ide_settings();
    assert!(ide.auto_connect && ide.context_sharing.enabled && ide.diagnostics.enabled);
    assert_eq!(ide.initialize_timeout_ms, 30_000);
    assert_eq!(ide.diagnostics.max_summary_chars, 4_000);
    assert_eq!(ide.diff_tool, IdeDiffTool::Auto);
    let git = empty.get_git_settings();
    assert!(git.status_context.enabled);
    assert_eq!(git.status_context.max_chars, 2_000);
    assert_eq!(git.status_context.recent_commits, 5);
    assert_eq!(git.status_context.max_dirty_files, 20);
    assert_eq!(git.attribution.commit, None);
    assert_eq!(git.attribution.pr, None);
    assert_eq!(git.worktree.root, None);
    assert_eq!(git.worktree.branch_prefix, "kiana/");
    let review = empty.get_review_settings();
    assert_eq!(review.default_effort, ReviewEffort::Medium);
    assert_eq!(review.default_scope, "uncommitted");
    assert!(!review.gate.block_on_error);
    assert!(review.fix.enabled);

    let legacy = r#"{"theme":"dark"}"#;
    write(&paths.user_settings, legacy);
    let old = manager();
    assert_eq!(old.get_settings().theme.as_deref(), Some("dark"));
    assert_eq!(old.get_ide_settings(), IdeSettings::default());
    assert_eq!(old.get_git_settings(), GitSettings::default());
    assert_eq!(old.get_review_settings(), ReviewSettings::default());
    assert!(old.resolved().diagnostics().is_empty());

    write(
        &paths.user_settings,
        r#"{
          "ide":{"autoConnect":false,"diagnostics":{"enabled":false}},
          "git":{"statusContext":{"recentCommits":8},"attribution":{"commit":"Author","pr":"PR"}},
          "review":{"defaultEffort":"high","gate":{"blockOnError":true}}
        }"#,
    );
    write(
        &cwd.join(".kiana/settings.json"),
        r#"{
          "ide":{"diagnostics":{"maxSummaryChars":500},"diffTool":"native"},
          "git":{"statusContext":{"maxChars":500},"attribution":{"commit":null}},
          "review":{"fix":{"enabled":false}}
        }"#,
    );
    write(
        &paths.managed_settings,
        r#"{
          "ide":{"initializeTimeoutMs":900,"contextSharing":{"enabled":false}},
          "git":{"worktree":{"root":null,"branchPrefix":"managed/"}},
          "review":{"defaultScope":"base:main"}
        }"#,
    );
    let resolved = manager();
    assert!(resolved.resolved().diagnostics().is_empty());
    let ide = resolved.get_ide_settings();
    assert!(!ide.auto_connect && !ide.context_sharing.enabled && !ide.diagnostics.enabled);
    assert_eq!(ide.initialize_timeout_ms, 900);
    assert_eq!(ide.diagnostics.max_summary_chars, 500);
    assert_eq!(ide.diff_tool, IdeDiffTool::Native);
    let git = resolved.get_git_settings();
    assert_eq!(git.status_context.max_chars, 500);
    assert_eq!(git.status_context.recent_commits, 8);
    assert_eq!(git.status_context.max_dirty_files, 20);
    assert_eq!(git.attribution.commit, None);
    assert_eq!(git.attribution.pr.as_deref(), Some("PR"));
    let typed = resolved.get_settings().git.unwrap();
    assert_eq!(
        typed.attribution.unwrap().raw("commit"),
        Some(serde_json::Value::Null)
    );
    assert_eq!(git.worktree.branch_prefix, "managed/");
    let review = resolved.get_review_settings();
    assert_eq!(review.default_effort, ReviewEffort::High);
    assert_eq!(review.default_scope, "base:main");
    assert!(review.gate.block_on_error);
    assert!(!review.fix.enabled);

    for namespace in ["ide", "git", "review"] {
        assert!(SettingsInput::known_keys().contains(&namespace));
        assert!(Settings::known_keys().contains(&namespace));
    }
    let schema = strict_settings_schema();
    let text = r#"{
      "ide":{"initializeTimeoutMs":0,"diagnostics":{"maxSummaryChars":0},"diffTool":"external"},
      "git":{"statusContext":{"maxChars":"500","maxDirtyFiles":-1},"worktree":{"root":true}},
      "review":{"defaultEffort":"extreme","gate":{"blockOnError":1},"fix":{"typo":true}}
    }"#;
    let (value, diagnostics) =
        parse_strict_settings(&paths.managed_settings, text, &schema).unwrap();
    assert!(validate_settings_schema(&value).is_err());
    assert_eq!(diagnostics.len(), 9, "{diagnostics:?}");
    use StrictDiagnosticKind::{InvalidType, InvalidValue, UnknownField};
    for (key, kind) in [
        ("ide.initializeTimeoutMs", InvalidValue),
        ("ide.diagnostics.maxSummaryChars", InvalidValue),
        ("ide.diffTool", InvalidValue),
        ("git.statusContext.maxChars", InvalidType),
        ("git.statusContext.maxDirtyFiles", InvalidValue),
        ("git.worktree.root", InvalidType),
        ("review.defaultEffort", InvalidValue),
        ("review.gate.blockOnError", InvalidType),
        ("review.fix.typo", UnknownField),
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|entry| entry.key_path == key && entry.kind == kind),
            "missing diagnostic for {key}: {diagnostics:?}"
        );
    }
}
