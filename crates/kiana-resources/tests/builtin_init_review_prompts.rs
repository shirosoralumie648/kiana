use kiana_resources::prompts::{
    builtin_prompt_templates_for_dir, expand_prompt_template, init_prompt_for_dir, review_prompt,
};

#[test]
fn init_previews_a_new_agents_file_and_expands_arguments() {
    let repo = tempfile::tempdir().unwrap();
    let prompt = init_prompt_for_dir(repo.path(), "关注测试");
    for expected in [
        "draft an AGENTS.md",
        "AGENTS.override.md takes priority over AGENTS.md",
        "**Commands**",
        "**Architecture**",
        "**Conventions**",
        "关注测试",
    ] {
        assert!(prompt.contains(expected), "missing {expected:?}");
    }
    assert!(!prompt.contains("$ARGUMENTS"));
    assert!(!prompt.contains("CLAUDE.md"));
    assert_eq!(std::fs::read_dir(repo.path()).unwrap().count(), 0);
    let templates = builtin_prompt_templates_for_dir(repo.path());
    assert_eq!(expand_prompt_template("/init 关注测试", &templates), prompt);
}

#[test]
fn existing_agents_file_changes_the_prompt_without_editing_it() {
    let repo = tempfile::tempdir().unwrap();
    let new_prompt = init_prompt_for_dir(repo.path(), "");
    let file = repo.path().join("AGENTS.md");
    std::fs::write(&file, "existing notes\n").unwrap();
    std::fs::write(repo.path().join("AGENTS.override.md"), "local notes\n").unwrap();

    let prompt = init_prompt_for_dir(repo.path(), "");
    assert_ne!(prompt, new_prompt);
    assert!(prompt.contains("improve the existing AGENTS.md"));
    assert!(!prompt.contains("overwrite"));
    assert!(!prompt.contains("recreate"));
    assert!(!prompt.contains("draft an AGENTS.md"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "existing notes\n");

    let templates = builtin_prompt_templates_for_dir(repo.path());
    assert_eq!(expand_prompt_template("/init", &templates), prompt);
}

#[test]
fn review_chooses_read_only_commands_for_the_selected_scope() {
    let repo = tempfile::tempdir().unwrap();
    let templates = builtin_prompt_templates_for_dir(repo.path());
    let list = expand_prompt_template("/review", &templates);
    let selected = expand_prompt_template("/review 123", &templates);
    assert!(list.contains("gh pr list"));
    assert!(!list.contains("gh pr view"));
    assert!(selected.contains("gh pr view 123"));
    assert!(selected.contains("gh pr diff 123"));
    for prompt in [list, selected] {
        assert!(prompt.contains("git diff"));
        assert!(prompt.contains("**Summary**"));
        assert!(prompt.contains("**Findings**"));
        assert!(prompt.contains("**Tests and residual risks**"));
        assert!(!prompt.contains("$ARGUMENTS"));
    }
    assert!(
        templates
            .iter()
            .all(|template| template.source_info.source == "builtin")
    );
}

#[test]
fn review_arguments_are_literal_and_user_templates_take_precedence() {
    let repo = tempfile::tempdir().unwrap();
    let mut templates = builtin_prompt_templates_for_dir(repo.path());
    let literal = r#"12 34 "quotes" $(echo hello) $1"#;
    let input = format!("/review {literal}");
    let prompt = expand_prompt_template(&input, &templates);
    assert_eq!(prompt, review_prompt(literal));
    assert!(prompt.ends_with(&format!("{literal}\n")));
    assert!(prompt.contains("gh pr view <selector>"));
    assert!(!prompt.contains("gh pr view 12"));

    let mut user = templates[1].clone();
    user.source_info.source = "local".into();
    user.file_path = "review.md".into();
    user.content = "User review: $1".into();
    templates.insert(0, user);
    assert_eq!(
        expand_prompt_template("/review 123", &templates),
        "User review: 123"
    );
}
