//! Regression tests for terminal capabilities.

use super::*;

fn env_reader<'a>(vars: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Option<OsString> + 'a {
    move |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    }
}

fn policy(vars: &[(&str, &str)]) -> ColorPolicy {
    resolve_color_policy_from_env(env_reader(vars))
}

#[test]
fn color_policy_matches_canonical_tui_precedence() {
    // Unset environment defers to auto detection.
    assert_eq!(policy(&[]), ColorPolicy::Auto);
    assert!(policy(&[]).allows_color());
    assert!(policy(&[]).allows_color_for_tty(true));
    assert!(!policy(&[]).allows_color_for_tty(false));

    // Empty NO_COLOR does not disable color (no-color.org).
    assert_eq!(
        policy(&[("NO_COLOR", ""), ("TERM", "xterm-256color")]),
        ColorPolicy::Auto
    );
    assert!(policy(&[("NO_COLOR", ""), ("TERM", "xterm-256color")]).allows_color());

    // Any non-empty NO_COLOR disables color (even "0").
    for value in ["1", "0", "true", "anything"] {
        assert_eq!(
            policy(&[("NO_COLOR", value), ("COLORTERM", "truecolor")]),
            ColorPolicy::Disabled,
            "NO_COLOR={value}"
        );
        assert!(!policy(&[("NO_COLOR", value)]).allows_color());
        assert!(!policy(&[("NO_COLOR", value)]).allows_color_for_tty(true));
    }

    // FORCE_COLOR="0" or "false" (case-insensitive) disables color.
    for disabled in ["0", "false", "FALSE", "False"] {
        assert_eq!(
            policy(&[("FORCE_COLOR", disabled), ("COLORTERM", "truecolor")]),
            ColorPolicy::Disabled,
            "FORCE_COLOR={disabled}"
        );
        assert!(!policy(&[("FORCE_COLOR", disabled)]).allows_color());
        assert!(!policy(&[("FORCE_COLOR", disabled)]).allows_color_for_tty(true));
    }

    // Empty FORCE_COLOR falls through to NO_COLOR and TERM=dumb.
    assert_eq!(
        policy(&[("FORCE_COLOR", ""), ("NO_COLOR", "1")]),
        ColorPolicy::Disabled
    );
    assert_eq!(
        policy(&[("FORCE_COLOR", ""), ("TERM", "dumb")]),
        ColorPolicy::Disabled
    );
    assert_eq!(
        policy(&[("FORCE_COLOR", ""), ("TERM", "xterm-256color")]),
        ColorPolicy::Auto
    );

    // Non-empty FORCE_COLOR (other than 0/false) enables color and overrides NO_COLOR/TERM=dumb.
    let huge = "9".repeat(400);
    for enabled in ["1", "2", "3", "true", "yes", huge.as_str()] {
        let resolved = policy(&[
            ("FORCE_COLOR", enabled),
            ("NO_COLOR", "1"),
            ("TERM", "dumb"),
        ]);
        assert_eq!(resolved, ColorPolicy::Enabled, "FORCE_COLOR={enabled}");
        assert!(resolved.allows_color());
        assert!(resolved.allows_color_for_tty(false));
        assert!(resolved.allows_color_for_tty(true));
    }

    // TERM=dumb (case-insensitive) disables color unless overridden by FORCE_COLOR.
    for term in ["dumb", "DUMB", "Dumb"] {
        assert_eq!(
            policy(&[("TERM", term), ("COLORTERM", "truecolor")]),
            ColorPolicy::Disabled,
            "TERM={term}"
        );
    }
}

#[test]
fn cli_color_honors_no_color_force_color_argv_and_tty() {
    let no_args: [&str; 0] = [];
    let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

    // Non-empty NO_COLOR disables color even on a TTY or in CI.
    assert!(!cli_color_enabled_from(
        args(&no_args),
        env_reader(&[
            ("NO_COLOR", "1"),
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TF_BUILD", "1"),
            ("AGENT_NAME", "agent"),
        ]),
        true,
    ));

    // Empty NO_COLOR does not disable color on a capable TTY.
    assert!(cli_color_enabled_from(
        args(&no_args),
        env_reader(&[("NO_COLOR", ""), ("TERM", "xterm-256color")]),
        true,
    ));

    // FORCE_COLOR overrides NO_COLOR, TERM=dumb, non-TTY, and --no-color.
    let huge = "9".repeat(400);
    assert!(cli_color_enabled_from(
        args(&["kiana", "--no-color"]),
        env_reader(&[
            ("FORCE_COLOR", huge.as_str()),
            ("NO_COLOR", "1"),
            ("TERM", "dumb"),
        ]),
        false,
    ));

    // FORCE_COLOR=0/false disables color even with --color on a TTY.
    assert!(!cli_color_enabled_from(
        args(&["kiana", "--color"]),
        env_reader(&[("FORCE_COLOR", "FALSE"), ("TERM", "xterm-256color")]),
        true,
    ));

    // Empty FORCE_COLOR falls through to NO_COLOR.
    assert!(!cli_color_enabled_from(
        args(&no_args),
        env_reader(&[
            ("FORCE_COLOR", ""),
            ("NO_COLOR", "1"),
            ("TERM", "xterm-256color"),
        ]),
        true,
    ));

    // Explicit CLI flags before `--` override NO_COLOR / TTY; flags after `--` are ignored.
    assert!(cli_color_enabled_from(
        args(&["kiana", "--color"]),
        env_reader(&[("NO_COLOR", "1")]),
        false,
    ));
    assert!(!cli_color_enabled_from(
        args(&["kiana", "--no-color"]),
        env_reader(&[("TERM", "xterm-256color")]),
        true,
    ));
    assert!(cli_color_enabled_from(
        args(&["kiana", "--", "--no-color"]),
        env_reader(&[("TERM", "xterm-256color")]),
        true,
    ));

    // Piped stdout without FORCE_COLOR or --color disables color.
    assert!(!cli_color_enabled_from(
        args(&no_args),
        env_reader(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]),
        false,
    ));

    // Lossy decoding of non-UTF-8 argv entries preserves subsequent `--no-color`.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let raw_args = vec![
            OsString::from("kiana"),
            OsString::from_vec(vec![0xff, 0xfe, b'-']),
            OsString::from("--no-color"),
        ];
        assert!(!cli_color_enabled_from(
            raw_args,
            env_reader(&[("TERM", "xterm-256color")]),
            true,
        ));
    }
}
