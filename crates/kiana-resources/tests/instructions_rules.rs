//! 通过资源重载入口验证按路径规则的发现、匹配、信任门、诊断与导入边界。

use crate::resource_loader_support;

use std::path::Path;

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_resources::diagnostics::DiagnosticKind;
use kiana_resources::loader::instructions::{
    InstructionOrigin, InstructionsResult, RuleOrigin, list_rules, validate_rule_pattern,
};
use resource_loader_support::{TestDirs, new_loader, write_file};
use serde_json::json;

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn raw_path(path: &Path) -> String {
    let path = path_string(path);
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path
    }
}

fn paths(result: &InstructionsResult) -> Vec<&str> {
    result.files.iter().map(|file| file.path.as_str()).collect()
}

fn settings(dirs: &TestDirs, config: serde_json::Value) {
    write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions": config})),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conditional_rules_load_only_for_matching_paths_and_eager_rules_join_root() {
    let dirs = TestDirs::new();
    let agents = write_file(&dirs.cwd, "AGENTS.md", "project instructions");
    let eager = write_file(
        &dirs.cwd,
        ".kiana/rules/eager.md",
        "always apply to this project",
    );
    let migrations = write_file(
        &dirs.cwd,
        ".kiana/rules/migrations.md",
        "---\npaths:\n  - \"migrations/**\"\n---\nuse reversible migrations",
    );
    let claude = write_file(
        &dirs.cwd,
        ".claude/rules/frontend.md",
        "---\npaths: \"src/**/*.{ts,tsx}\"\n---\nfrontend rule",
    );
    let global = write_file(
        &dirs.agent_dir,
        "rules/rust.md",
        "---\npaths: \"**/*.rs\"\n---\nglobal rust rule",
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");

    let root = loader.get_instructions();
    assert_eq!(paths(&root), [raw_path(&agents), raw_path(&eager)]);
    assert_eq!(root.files[1].origin, InstructionOrigin::Rule);
    assert!(root.files.iter().all(|file| file.rule_trigger.is_none()));
    assert!(root.diagnostics.is_empty(), "{:?}", root.diagnostics);

    // 无关路径不加载任何条件规则。
    assert_eq!(
        loader.load_path_rules(&[dirs.project("README.md")]),
        InstructionsResult::default()
    );
    assert_eq!(
        loader.load_path_rules(&[dirs.project("docs/guide.md")]),
        InstructionsResult::default()
    );

    // 新建的迁移文件尚不存在，也要在写入前按路径匹配。
    let new_migration = dirs.project("migrations/2026_add_users.sql");
    let matched = loader.load_path_rules(&[new_migration]);
    assert_eq!(paths(&matched), [raw_path(&migrations)]);
    assert_eq!(matched.files[0].origin, InstructionOrigin::Rule);
    assert_eq!(
        matched.files[0].rule_trigger.as_deref(),
        Some("migrations/2026_add_users.sql")
    );
    assert!(matched.diagnostics.is_empty(), "{:?}", matched.diagnostics);

    // `.claude/rules/` 下的规则不用改格式就能按 `paths` 匹配。
    let matched = loader.load_path_rules(&[dirs.project("src/app.tsx")]);
    assert_eq!(paths(&matched), [raw_path(&claude)]);
    assert_eq!(matched.files[0].origin, InstructionOrigin::Rule);
    assert_eq!(
        matched.files[0].rule_trigger.as_deref(),
        Some("src/app.tsx")
    );

    // 全局规则来源是 user-rule，按同样规则匹配。
    let matched = loader.load_path_rules(&[dirs.project("src/lib.rs")]);
    assert_eq!(paths(&matched), [raw_path(&global)]);
    assert_eq!(matched.files[0].origin, InstructionOrigin::UserRule);
    assert_eq!(matched.files[0].rule_trigger.as_deref(), Some("src/lib.rs"));
}

#[tokio::test(flavor = "current_thread")]
async fn claude_rules_directory_works_without_conversion() {
    let dirs = TestDirs::new();
    let rule = write_file(
        &dirs.cwd,
        ".claude/rules/database.md",
        "---\npaths:\n  - \"migrations/**\"\n---\ndatabase conventions",
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let matched = loader.load_path_rules(&[dirs.project("migrations/001.sql")]);
    assert_eq!(paths(&matched), [raw_path(&rule)]);
    assert_eq!(matched.files[0].origin, InstructionOrigin::Rule);
}

#[tokio::test(flavor = "current_thread")]
async fn untrusted_project_skips_project_rules_but_keeps_user_rules() {
    let dirs = TestDirs::new();
    let user_rule = write_file(
        &dirs.agent_dir,
        "rules/user.md",
        "---\npaths: \"**/*.rs\"\n---\nuser rule",
    );
    let project_rule = write_file(
        &dirs.cwd,
        ".kiana/rules/project.md",
        "---\npaths: \"**/*.rs\"\n---\nproject rule",
    );
    write_file(
        &dirs.cwd,
        ".claude/rules/claude.md",
        "---\npaths: \"**/*.rs\"\n---\nclaude rule",
    );
    let manager = SettingsManager::create_with_options(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let loader = new_loader(&dirs, |options| options.settings_manager = Some(manager));
    loader.reload(None).await.expect("reload");

    let root = loader.get_instructions();
    assert!(root.files.is_empty());
    let skipped: Vec<_> = root
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic
                .message
                .starts_with("Project rules skipped because the project is not trusted: ")
        })
        .collect();
    assert_eq!(skipped.len(), 2, "{:?}", root.diagnostics);
    assert!(skipped.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::Warning
            && diagnostic.message.ends_with(&raw_path(&project_rule))
            && diagnostic.path.as_deref() == Some(raw_path(&project_rule).as_str())
    }));

    let matched = loader.load_path_rules(&[dirs.project("src/lib.rs")]);
    assert_eq!(paths(&matched), [raw_path(&user_rule)]);
    assert_eq!(matched.files[0].origin, InstructionOrigin::UserRule);
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_rule_frontmatter_and_patterns_report_file_and_line() {
    let dirs = TestDirs::new();
    let bad_pattern = write_file(
        &dirs.cwd,
        ".kiana/rules/bad-pattern.md",
        "---\npaths:\n  - \"migrations/**\"\n  - \"[\"\n---\nstill loads for valid patterns",
    );
    let bad_type = write_file(
        &dirs.cwd,
        ".kiana/rules/bad-type.md",
        "---\npaths: 42\n---\nnever loads",
    );
    let bad_frontmatter = write_file(
        &dirs.cwd,
        ".kiana/rules/bad-frontmatter.md",
        "---\npaths: [\n---\nnever loads",
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");

    let root = loader.get_instructions();
    assert!(root.files.is_empty());
    let pattern_diagnostic = root
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.message.starts_with(&format!(
                "Invalid rule path pattern \"[\" in {}",
                raw_path(&bad_pattern)
            ))
        })
        .expect("invalid pattern diagnostic");
    assert_eq!(pattern_diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(
        pattern_diagnostic.path.as_deref(),
        Some(raw_path(&bad_pattern).as_str())
    );
    assert!(
        pattern_diagnostic.message.contains(" at line 4:"),
        "{}",
        pattern_diagnostic.message
    );

    let type_diagnostic = root
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.path.as_deref() == Some(raw_path(&bad_type).as_str()))
        .expect("invalid paths value diagnostic");
    assert_eq!(
        type_diagnostic.message,
        format!(
            "Invalid rule paths value in {} at line 2: expected a string or a list of strings",
            raw_path(&bad_type)
        )
    );

    let frontmatter_diagnostic = root
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.path.as_deref() == Some(raw_path(&bad_frontmatter).as_str()))
        .expect("invalid frontmatter diagnostic");
    assert!(
        frontmatter_diagnostic.message.starts_with(&format!(
            "Invalid rule frontmatter in {}: ",
            raw_path(&bad_frontmatter)
        )),
        "{}",
        frontmatter_diagnostic.message
    );
    assert!(
        frontmatter_diagnostic.message.contains("at line ")
            && frontmatter_diagnostic.message.contains("column"),
        "{}",
        frontmatter_diagnostic.message
    );

    // 同一规则里合法的 pattern 仍然生效。
    let matched = loader.load_path_rules(&[dirs.project("migrations/001.sql")]);
    assert_eq!(paths(&matched), [raw_path(&bad_pattern)]);
    assert_eq!(
        matched.files[0].rule_trigger.as_deref(),
        Some("migrations/001.sql")
    );
    assert_eq!(
        loader.load_path_rules(&[dirs.project("src/lib.rs")]),
        InstructionsResult::default()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn rule_imports_stay_within_allowed_roots() {
    let dirs = TestDirs::new();
    let outside = write_file(dirs.temp.path(), "outside.md", "outside project");
    let inside = write_file(&dirs.cwd, "docs/note.md", "inside note");
    let rule = write_file(
        &dirs.cwd,
        ".kiana/rules/imports.md",
        "---\npaths: \"src/**\"\n---\n@../../docs/note.md\n@../../../outside.md\n",
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let matched = loader.load_path_rules(&[dirs.project("src/lib.rs")]);
    assert_eq!(
        paths(&matched),
        [raw_path(&rule), raw_path(&inside)],
        "{:?}",
        matched.diagnostics
    );
    assert_eq!(matched.files[1].origin, InstructionOrigin::Import);
    assert_eq!(
        matched.files[1].import_parent.as_deref(),
        Some(raw_path(&rule).as_str())
    );
    let diagnostic = matched
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.message.starts_with(&format!(
                "Import ../../../outside.md in {}",
                raw_path(&rule)
            ))
        })
        .expect("outside import diagnostic");
    assert_eq!(
        diagnostic.message,
        format!(
            "Import ../../../outside.md in {} rejected: outside allowed roots",
            raw_path(&rule)
        )
    );
    assert!(
        !matched
            .files
            .iter()
            .any(|file| file.path == raw_path(&outside))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn excludes_and_disabled_instructions_skip_rules() {
    let dirs = TestDirs::new();
    write_file(
        &dirs.cwd,
        ".kiana/rules/skip.md",
        "---\npaths: \"src/**\"\n---\nskipped",
    );
    write_file(&dirs.cwd, ".kiana/rules/skip-eager.md", "skipped eager");
    write_file(
        &dirs.agent_dir,
        "rules/global.md",
        "---\npaths: \"src/**\"\n---\nglobal",
    );
    settings(
        &dirs,
        json!({"exclude": [".kiana/rules/skip.md", ".kiana/rules/skip-eager.md"]}),
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    assert!(loader.get_instructions().files.is_empty());
    let matched = loader.load_path_rules(&[dirs.project("src/lib.rs")]);
    assert_eq!(paths(&matched).len(), 1);
    assert!(matched.files[0].path.ends_with("rules/global.md"));

    for (config, no_context_files) in [
        (json!({"enabled": false}), false),
        (json!({"enabled": false}), true),
        (json!({"enabled": true}), true),
    ] {
        settings(&dirs, config);
        let loader = new_loader(&dirs, |options| {
            options.no_context_files = no_context_files;
        });
        loader.reload(None).await.expect("reload");
        assert_eq!(
            loader.load_path_rules(&[dirs.project("src/lib.rs")]),
            InstructionsResult::default()
        );
    }
}

fn rules_manager(dirs: &TestDirs, project_trusted: bool) -> SettingsManager {
    SettingsManager::create_with_options(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    )
}

#[test]
fn list_rules_lists_eager_and_path_rules_with_origin_patterns_and_bytes() {
    let dirs = TestDirs::new();
    let agents = write_file(&dirs.cwd, "AGENTS.md", "project instructions");
    let eager = write_file(&dirs.cwd, ".kiana/rules/eager.md", "always apply");
    let migrations_text =
        "---\npaths:\n  - \"migrations/**\"\n  - \"db/*.sql\"\n---\nuse reversible migrations";
    let migrations = write_file(&dirs.cwd, ".kiana/rules/migrations.md", migrations_text);
    let claude_text = "---\npaths: \"src/**/*.{ts,tsx}\"\n---\nfrontend rule";
    let claude = write_file(&dirs.cwd, ".claude/rules/frontend.md", claude_text);
    let global_text = "---\npaths: \"**/*.rs\"\n---\nglobal rust rule";
    let global = write_file(&dirs.agent_dir, "rules/rust.md", global_text);

    let manager = rules_manager(&dirs, true);
    let (rules, diagnostics) = list_rules(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        &manager,
    );
    assert!(diagnostics.is_empty(), "{:?}", diagnostics);
    assert_eq!(rules.len(), 5);

    let by_path = |path: &Path| {
        rules
            .iter()
            .find(|rule| rule.path == raw_path(path))
            .unwrap_or_else(|| panic!("missing rule for {}", raw_path(path)))
    };
    let agents_rule = by_path(&agents);
    assert_eq!(agents_rule.origin, RuleOrigin::Project);
    assert!(agents_rule.eager);
    assert!(agents_rule.patterns.is_empty());
    assert_eq!(agents_rule.bytes, "project instructions".len());

    let eager_rule = by_path(&eager);
    assert_eq!(eager_rule.origin, RuleOrigin::Project);
    assert!(eager_rule.eager);
    assert!(eager_rule.patterns.is_empty());
    assert_eq!(eager_rule.bytes, "always apply".len());

    let migrations_rule = by_path(&migrations);
    assert_eq!(migrations_rule.origin, RuleOrigin::Project);
    assert!(!migrations_rule.eager);
    assert_eq!(migrations_rule.patterns, ["migrations/**", "db/*.sql"]);
    assert_eq!(migrations_rule.bytes, migrations_text.len());

    let claude_rule = by_path(&claude);
    assert_eq!(claude_rule.origin, RuleOrigin::Claude);
    assert!(!claude_rule.eager);
    assert_eq!(claude_rule.patterns, ["src/**/*.{ts,tsx}"]);
    assert_eq!(claude_rule.bytes, claude_text.len());

    let global_rule = by_path(&global);
    assert_eq!(global_rule.origin, RuleOrigin::Global);
    assert!(!global_rule.eager);
    assert_eq!(global_rule.patterns, ["**/*.rs"]);
    assert_eq!(global_rule.bytes, global_text.len());
}

#[test]
fn list_rules_untrusted_lists_only_global_rules_and_reports_skipped_projects() {
    let dirs = TestDirs::new();
    let global = write_file(
        &dirs.agent_dir,
        "rules/global.md",
        "---\npaths: \"**/*.rs\"\n---\nglobal",
    );
    write_file(
        &dirs.cwd,
        ".kiana/rules/project.md",
        "---\npaths: \"**/*.rs\"\n---\nproject",
    );
    write_file(&dirs.cwd, "AGENTS.md", "project instructions");

    let manager = rules_manager(&dirs, false);
    let (rules, diagnostics) = list_rules(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        &manager,
    );
    assert_eq!(rules.len(), 1, "{:?}", rules);
    assert_eq!(rules[0].path, raw_path(&global));
    assert_eq!(rules[0].origin, RuleOrigin::Global);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .starts_with("Project rules skipped because the project is not trusted: ")
    }));
}

#[test]
fn list_rules_reports_invalid_patterns_with_file_and_line_and_keeps_raw_patterns() {
    let dirs = TestDirs::new();
    let bad_pattern = write_file(
        &dirs.cwd,
        ".kiana/rules/bad-pattern.md",
        "---\npaths:\n  - \"migrations/**\"\n  - \"[\"\n---\nstill loads for valid patterns",
    );
    let manager = rules_manager(&dirs, true);
    let (rules, diagnostics) = list_rules(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        &manager,
    );
    let rule = rules
        .iter()
        .find(|rule| rule.path == raw_path(&bad_pattern))
        .expect("rule with a valid pattern is still listed");
    assert_eq!(rule.patterns, ["migrations/**", "["]);
    assert!(!rule.eager);

    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.message.starts_with(&format!(
                "Invalid rule path pattern \"[\" in {}",
                raw_path(&bad_pattern)
            ))
        })
        .expect("invalid pattern diagnostic");
    assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(
        diagnostic.path.as_deref(),
        Some(raw_path(&bad_pattern).as_str())
    );
    assert!(diagnostic.message.contains(" at line 4:"));
}

#[test]
fn list_rules_is_empty_when_instructions_are_disabled() {
    let dirs = TestDirs::new();
    write_file(&dirs.cwd, ".kiana/rules/eager.md", "always apply");
    settings(&dirs, json!({"enabled": false}));
    let manager = rules_manager(&dirs, true);
    let (rules, diagnostics) = list_rules(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        &manager,
    );
    assert!(rules.is_empty(), "{:?}", rules);
    assert!(diagnostics.is_empty(), "{:?}", diagnostics);
}

#[test]
fn validate_rule_pattern_accepts_globs_and_rejects_bad_patterns() {
    assert_eq!(validate_rule_pattern("src/**/*.ts"), Ok(()));
    assert!(validate_rule_pattern("[").is_err());
    assert!(validate_rule_pattern("   ").is_err());
}
