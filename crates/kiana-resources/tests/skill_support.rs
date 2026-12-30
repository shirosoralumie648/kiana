//! 技能写法支持情况：20 个常见写法 fixture，断言每种不会生效的写法都被报出来。

use std::path::Path;

use kiana_resources::skills::{
    LoadSkillsFromDirOptions, SkillLintIssueKind, SkillSupportContext, SkillSupportReport,
    analyze_skill_definition, analyze_skill_file, lint_skill_dir, load_skill_definitions_from_dir,
    load_skills_from_dir, normalize_skill_effort,
};

fn write_skill(root: &Path, name: &str, frontmatter: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: Fixture skill {name}\n{frontmatter}---\n\nDo the thing.\n"
        ),
    )
    .unwrap();
}

/// 20 个 fixture 技能：覆盖 clean、fork、model/effort、hooks、allowed-tools、
/// argument-hint、arguments、paths、requires、布尔开关、report-basis、未知字段与无效组合。
fn fixtures() -> Vec<(&'static str, &'static str, &'static [&'static str])> {
    vec![
        ("clean-inline", "", &[]),
        ("fork-default", "context: fork\n", &[]),
        (
            "fork-agent-ok",
            "context: fork\nagent: general-purpose\nmodel: gpt-x\neffort: x-high\n",
            &[],
        ),
        (
            "fork-agent-missing",
            "context: fork\nagent: ghost\n",
            &["agent"],
        ),
        (
            "inline-agent",
            "context: inline\nagent: general-purpose\n",
            &["agent"],
        ),
        ("model-missing", "model: ghost-model\n", &["model"]),
        ("model-bad-type", "model: 123\n", &["model"]),
        ("effort-unknown", "effort: turbo\n", &["effort"]),
        ("context-invalid", "context: parallel\n", &["context"]),
        (
            "hooks-unapproved",
            "hooks:\n  PostToolUse:\n    - matcher: Bash\n      hooks:\n        - type: command\n          command: echo checked\n",
            &["hooks"],
        ),
        (
            "hooks-unknown-event",
            "hooks:\n  NotARealEvent:\n    - matcher: Bash\n      hooks:\n        - type: command\n          command: echo checked\n",
            &["hooks"],
        ),
        ("hooks-bad-shape", "hooks:\n  - echo checked\n", &["hooks"]),
        (
            "hooks-approved",
            "hooks:\n  PreToolUse:\n    - matcher: Bash\n      hooks:\n        - type: command\n          command: echo checked\n",
            &[],
        ),
        (
            "allowed-tools-mixed",
            "allowed-tools:\n  - \"Bash(git status)\"\n  - \"approved: x\"\n",
            &["allowed-tools"],
        ),
        (
            "allowed-tools-bad-type",
            "allowed-tools:\n  a: b\n",
            &["allowed-tools"],
        ),
        (
            "argument-hint-only",
            "argument-hint: \"<topic>\"\n",
            &["argument-hint"],
        ),
        (
            "arguments-mixed",
            "arguments:\n  - topic\n  - 42\n  - name: \"\"\n    required: true\n  - name: style\n    required: \"yes\"\n    extra: 1\n",
            &["arguments"],
        ),
        (
            "paths-mixed",
            "paths:\n  - src/**\n  - \"[\"\n  - 7\n",
            &["paths"],
        ),
        (
            "requires-mixed",
            "requires:\n  mcp:\n    - docs\n  mystery:\n    - x\n  tools: 5\n",
            &["requires"],
        ),
        (
            "flags-and-report-basis",
            "user-invocable: \"no\"\ndisable-model-invocation: \"yes\"\nversion: 2\narguments: topic\nreport-basis:\n  tool: orders\nauthor: me\n",
            &[
                "user-invocable",
                "disable-model-invocation",
                "version",
                "arguments",
                "report-basis",
            ],
        ),
    ]
}

fn context_for<'a>(
    name: &str,
    models: &'a [String],
    agents: &'a [String],
) -> SkillSupportContext<'a> {
    SkillSupportContext {
        available_models: Some(models),
        available_agents: Some(agents),
        hooks_approved: Some(name != "hooks-unapproved"),
    }
}

#[test]
fn every_unsupported_frontmatter_form_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let specs = fixtures();
    assert_eq!(specs.len(), 20, "fixture 数量固定为 20");
    for (name, frontmatter, _) in &specs {
        write_skill(&root, name, frontmatter);
    }
    let models = vec!["gpt-x".to_string(), "other-model".to_string()];
    let agents = vec!["general-purpose".to_string(), "explore".to_string()];

    for (name, _, expected_fields) in &specs {
        let path = root.join(name).join("SKILL.md");
        let context = context_for(name, &models, &agents);
        let report = analyze_skill_file(&path, &context);
        let mut fields: Vec<&str> = Vec::new();
        for issue in &report.issues {
            if !fields.contains(&issue.field.as_str()) {
                fields.push(issue.field.as_str());
            }
        }
        assert_eq!(fields, *expected_fields, "skill {name}: {report:#?}");
        if expected_fields.is_empty() {
            assert!(report.is_clean(), "skill {name}: {report:#?}");
            assert!(report.summary().is_none(), "skill {name}: {report:#?}");
        } else {
            assert!(report.summary().is_some(), "skill {name}: {report:#?}");
            assert!(
                !report.detail_lines().is_empty(),
                "skill {name}: {report:#?}"
            );
        }
        for field in *expected_fields {
            assert!(
                report.issues.iter().any(|issue| issue.field == *field),
                "skill {name} 缺少 {field} 的报告：{report:#?}"
            );
        }
    }

    // 具体消息里要带上用户能据此行动的信息。
    let fork_missing = analyze_skill_file(
        &root.join("fork-agent-missing/SKILL.md"),
        &context_for("fork-agent-missing", &models, &agents),
    );
    let message = &fork_missing.issues[0].message;
    assert!(message.contains("ghost"), "{message}");
    assert!(message.contains("general-purpose"), "{message}");
    assert!(message.contains("explore"), "{message}");

    let model_missing = analyze_skill_file(
        &root.join("model-missing/SKILL.md"),
        &context_for("model-missing", &models, &agents),
    );
    let message = &model_missing.issues[0].message;
    assert!(message.contains("ghost-model"), "{message}");
    assert!(message.contains("gpt-x"), "{message}");

    let effort_unknown = analyze_skill_file(
        &root.join("effort-unknown/SKILL.md"),
        &context_for("effort-unknown", &models, &agents),
    );
    let message = &effort_unknown.issues[0].message;
    assert!(message.contains("turbo"), "{message}");
    assert!(message.contains("xhigh"), "{message}");

    let hooks_unapproved = analyze_skill_file(
        &root.join("hooks-unapproved/SKILL.md"),
        &context_for("hooks-unapproved", &models, &agents),
    );
    assert!(hooks_unapproved.issues[0].message.contains("同意"));

    // fork 未指定 agent 时说明会用默认助手；已同意的 hooks 说明只在技能期间运行。
    let fork_default = analyze_skill_file(
        &root.join("fork-default/SKILL.md"),
        &context_for("fork-default", &models, &agents),
    );
    assert!(
        fork_default
            .notes
            .iter()
            .any(|note| note.contains("general-purpose")),
        "{fork_default:#?}"
    );
    let hooks_approved = analyze_skill_file(
        &root.join("hooks-approved/SKILL.md"),
        &context_for("hooks-approved", &models, &agents),
    );
    assert!(
        hooks_approved
            .notes
            .iter()
            .any(|note| note.contains("技能执行期间")),
        "{hooks_approved:#?}"
    );

    // 未知字段 author 保留在 ignored_fields 里，不当作错误，但也不算悄悄忽略。
    let unknown = analyze_skill_file(
        &root.join("flags-and-report-basis/SKILL.md"),
        &context_for("flags-and-report-basis", &models, &agents),
    );
    assert_eq!(unknown.ignored_fields, vec!["author".to_string()]);
    assert!(
        unknown.notes.iter().any(|note| note.contains("author")),
        "{unknown:#?}"
    );
    assert!(
        unknown
            .detail_lines()
            .iter()
            .any(|line| line.contains("author")),
        "{unknown:#?}"
    );
}

#[test]
fn loaded_definitions_report_the_same_static_issues() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    for (name, frontmatter, _) in fixtures() {
        write_skill(&root, name, frontmatter);
    }
    let loaded = load_skills_from_dir(LoadSkillsFromDirOptions {
        dir: root.to_string_lossy().to_string(),
        source: "path".to_string(),
    });
    assert_eq!(loaded.skills.len(), 20, "{:#?}", loaded.diagnostics);
    assert!(
        loaded.diagnostics.is_empty(),
        "未知字段与非法写法不影响加载：{:#?}",
        loaded.diagnostics
    );

    let definitions = load_skill_definitions_from_dir(LoadSkillsFromDirOptions {
        dir: root.to_string_lossy().to_string(),
        source: "path".to_string(),
    });
    assert_eq!(definitions.definitions.len(), 20);
    let models = vec!["gpt-x".to_string(), "other-model".to_string()];
    let agents = vec!["general-purpose".to_string(), "explore".to_string()];
    for definition in &definitions.definitions {
        let context = context_for(definition.name(), &models, &agents);
        let expected = fixtures()
            .into_iter()
            .find(|(name, _, _)| *name == definition.name())
            .map(|(_, _, fields)| fields.to_vec())
            .unwrap_or_default();
        let report = analyze_skill_definition(definition, &context);
        let mut fields: Vec<&str> = Vec::new();
        for issue in &report.issues {
            if !fields.contains(&issue.field.as_str()) {
                fields.push(issue.field.as_str());
            }
        }
        assert_eq!(fields, expected, "skill {}: {report:#?}", definition.name());
    }
}

#[test]
fn lint_reports_unsupported_fields_but_not_unknown_fields() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    for (name, frontmatter, _) in fixtures() {
        write_skill(&root, name, frontmatter);
    }

    let lint = |name: &str| lint_skill_dir(&root.join(name));

    // 静态 lint 不知道当前可用模型，model 是否存在留给 /skills 面板和会话侧检查。
    let model_missing = lint("model-missing");
    assert!(
        model_missing
            .iter()
            .all(|issue| issue.kind != SkillLintIssueKind::UnsupportedField),
        "{model_missing:#?}"
    );
    let effort = lint("effort-unknown");
    assert!(
        effort
            .iter()
            .any(|issue| issue.kind == SkillLintIssueKind::UnsupportedField
                && issue.message.contains("turbo")),
        "{effort:#?}"
    );
    let hint = lint("argument-hint-only");
    assert_eq!(hint.len(), 1, "{hint:#?}");
    assert_eq!(hint[0].kind, SkillLintIssueKind::UnsupportedField);

    let flags = lint("flags-and-report-basis");
    let messages: Vec<_> = flags
        .iter()
        .filter(|issue| issue.kind == SkillLintIssueKind::UnsupportedField)
        .map(|issue| issue.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("report-basis")),
        "{flags:#?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("user-invocable")),
        "{flags:#?}"
    );
    assert!(
        messages.iter().all(|message| !message.contains("author")),
        "未知字段不能变成 lint 错误：{flags:#?}"
    );

    // 干净技能与 hooks（只是等待批准，不是写法错误）不报 lint 问题。
    assert!(lint("clean-inline").is_empty());
    assert!(lint("fork-agent-ok").is_empty());
    assert!(lint("hooks-unapproved").is_empty());
    assert!(lint("hooks-approved").is_empty());
}

#[test]
fn normalize_skill_effort_maps_known_values_and_rejects_unknown() {
    for (raw, expected) in [
        ("off", "off"),
        ("OFF", "off"),
        ("minimal", "minimal"),
        ("min", "minimal"),
        ("low", "low"),
        ("medium", "medium"),
        ("med", "medium"),
        ("high", "high"),
        ("xhigh", "xhigh"),
        ("x-high", "xhigh"),
        ("max", "max"),
        (" High ", "high"),
    ] {
        assert_eq!(normalize_skill_effort(raw), Some(expected), "{raw}");
    }
    for raw in ["", "turbo", "0", "none", "very-high"] {
        assert_eq!(normalize_skill_effort(raw), None, "{raw}");
    }
}

#[test]
fn report_summary_lists_unknown_fields_without_issues() {
    let report = SkillSupportReport {
        issues: Vec::new(),
        notes: vec!["未知字段 `author` 会被忽略，不会生效".to_string()],
        ignored_fields: vec!["author".to_string()],
    };
    assert!(report.is_clean());
    assert_eq!(
        report.summary().as_deref(),
        Some("未知字段 author（已忽略）")
    );
    assert_eq!(
        report.detail_lines(),
        vec!["未知字段 `author` 会被忽略，不会生效".to_string()]
    );
}
