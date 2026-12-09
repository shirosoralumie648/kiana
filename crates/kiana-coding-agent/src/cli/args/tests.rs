use super::*;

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
