use super::*;

#[test]
fn command_position_distinguishes_work_from_values_prompts_and_files() {
    let index = |words: &[&str]| {
        first_command_word(&words.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(
        index(&["--max-turns", "5", "work", "link", "gallery"]),
        Some(2)
    );
    assert_eq!(index(&["--model", "work", "work", "--web"]), Some(2));
    assert_eq!(index(&["--mode=text", "work", "-p", "hello"]), Some(1));
    for words in [
        &["--app", "work", "-p", "work"][..],
        &["--model", "work"],
        &["--session-dir", "work"],
        &["--extension-name", "work"],
        &["--max-turns", "5", "--", "work"],
        &["-p", "--offline", "work"],
        &["--print", "hello", "work"],
        &["@file", "work"],
    ] {
        assert_eq!(index(words), None, "{words:?}");
    }
}

#[test]
fn settings_stdin_policy_matrix() {
    for (is_terminal, prompt_from_stdin, expected) in [
        (false, false, None),
        (
            false,
            true,
            Some("--settings - cannot share stdin with the prompt"),
        ),
        (true, false, Some("cannot read --settings from a terminal")),
        (true, true, Some("cannot read --settings from a terminal")),
    ] {
        assert_eq!(
            settings_stdin_policy(is_terminal, prompt_from_stdin)
                .err()
                .map(|error| error.to_string())
                .as_deref(),
            expected
        );
    }
}

#[test]
fn acp_alias_matches_explicit_mode_and_rejects_conflicts() {
    let parse =
        |args: &[&str]| parse_args(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>());
    let alias = parse(&["--acp"]);
    let explicit = parse(&["--mode", "acp"]);
    assert_eq!(alias.mode, explicit.mode);
    assert!(alias.diagnostics.is_empty());
    assert!(parse(&["--acp", "--mode=acp"]).diagnostics.is_empty());
    for args in [["--acp", "--mode=json"], ["--mode=text", "--acp"]] {
        assert!(!parse(&args).diagnostics.is_empty());
    }
}
