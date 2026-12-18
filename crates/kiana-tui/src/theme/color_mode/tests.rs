use super::*;

fn env_reader<'a>(vars: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Option<OsString> + 'a {
    move |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    }
}

fn from_env(vars: &[(&str, &str)]) -> TerminalColorMode {
    TerminalColorMode::from_env_reader(env_reader(vars))
}

#[test]
fn resolves_no_color_force_color_term_and_colorterm_precedence() {
    // Empty NO_COLOR does not disable color (no-color.org spec).
    assert_eq!(
        from_env(&[("NO_COLOR", ""), ("TERM", "xterm-256color")]),
        TerminalColorMode::Palette256
    );
    assert!(from_env(&[("NO_COLOR", ""), ("TERM", "xterm-256color")]).allows_color());

    // Any non-empty NO_COLOR disables color.
    assert_eq!(
        from_env(&[
            ("NO_COLOR", "1"),
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor")
        ]),
        TerminalColorMode::NoColor
    );
    assert!(!from_env(&[("NO_COLOR", "1")]).allows_color());
    assert_eq!(from_env(&[("NO_COLOR", "0")]), TerminalColorMode::NoColor);

    // FORCE_COLOR overrides NO_COLOR and honors explicit depth hints 1/2/3.
    assert_eq!(
        from_env(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]),
        TerminalColorMode::Ansi16
    );
    assert_eq!(
        from_env(&[("FORCE_COLOR", "2"), ("NO_COLOR", "1")]),
        TerminalColorMode::Palette256
    );
    assert_eq!(
        from_env(&[("FORCE_COLOR", "3"), ("NO_COLOR", "1")]),
        TerminalColorMode::Truecolor
    );
    assert!(from_env(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]).allows_color());

    // Non-numeric non-empty FORCE_COLOR overrides NO_COLOR/TERM=dumb with >= Ansi16.
    assert_eq!(
        from_env(&[("FORCE_COLOR", "true"), ("NO_COLOR", "1"), ("TERM", "dumb")]),
        TerminalColorMode::Ansi16
    );
    assert_eq!(
        from_env(&[
            ("FORCE_COLOR", "yes"),
            ("NO_COLOR", "1"),
            ("TERM", "xterm-256color")
        ]),
        TerminalColorMode::Palette256
    );
    assert_eq!(
        from_env(&[
            ("FORCE_COLOR", "true"),
            ("NO_COLOR", "1"),
            ("COLORTERM", "truecolor")
        ]),
        TerminalColorMode::Truecolor
    );

    // FORCE_COLOR="0" or "false" (case-insensitive) disables color.
    for disabled in ["0", "false", "FALSE", "False"] {
        assert_eq!(
            from_env(&[("FORCE_COLOR", disabled), ("COLORTERM", "truecolor")]),
            TerminalColorMode::NoColor,
            "FORCE_COLOR={disabled}"
        );
        assert!(!from_env(&[("FORCE_COLOR", disabled)]).allows_color());
    }

    // Empty FORCE_COLOR falls through to NO_COLOR.
    assert_eq!(
        from_env(&[("FORCE_COLOR", ""), ("NO_COLOR", "1")]),
        TerminalColorMode::NoColor
    );

    // TERM=dumb disables color unless overridden by FORCE_COLOR.
    assert_eq!(
        from_env(&[("TERM", "dumb"), ("COLORTERM", "truecolor")]),
        TerminalColorMode::NoColor
    );
    assert_eq!(
        from_env(&[("TERM", "DUMB"), ("COLORTERM", "truecolor")]),
        TerminalColorMode::NoColor
    );

    // COLORTERM=truecolor / 24bit yields Truecolor on modern terminals.
    assert_eq!(
        from_env(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]),
        TerminalColorMode::Truecolor
    );
    assert_eq!(
        from_env(&[("TERM", "xterm-256color"), ("COLORTERM", "24bit")]),
        TerminalColorMode::Truecolor
    );
}

#[test]
fn applies_tmux_screen_and_apple_terminal_caps_consistently() {
    assert_eq!(
        from_env(&[
            ("TERM", "tmux-256color"),
            ("TMUX", "/tmp/tmux"),
            ("COLORTERM", "truecolor")
        ]),
        TerminalColorMode::Palette256
    );
    assert_eq!(
        from_env(&[
            ("TERM", "screen"),
            ("TMUX", "/tmp/tmux"),
            ("COLORTERM", "truecolor")
        ]),
        TerminalColorMode::Ansi16
    );
    assert_eq!(
        from_env(&[
            ("TERM", "xterm-256color"),
            ("TERM_PROGRAM", "Apple_Terminal"),
            ("COLORTERM", "truecolor")
        ]),
        TerminalColorMode::Palette256
    );
    assert_eq!(
        TerminalColorMode::detect_from_env(
            TuiColorMode::Truecolor,
            env_reader(&[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "Apple_Terminal"),
                ("COLORTERM", "truecolor")
            ])
        ),
        TerminalColorMode::Palette256
    );
    assert_eq!(
        TerminalColorMode::detect_from_env(
            TuiColorMode::Truecolor,
            env_reader(&[("TERM", "xterm-256color")])
        ),
        TerminalColorMode::Truecolor
    );
    assert_eq!(
        TerminalColorMode::detect_from_env(
            TuiColorMode::Palette256,
            env_reader(&[("TERM", "xterm")])
        ),
        TerminalColorMode::Ansi16
    );
    assert_eq!(
        TerminalColorMode::detect_from_env(
            TuiColorMode::Palette256,
            env_reader(&[("TERM", "xterm"), ("COLORTERM", "truecolor")])
        ),
        TerminalColorMode::Ansi16
    );
}
