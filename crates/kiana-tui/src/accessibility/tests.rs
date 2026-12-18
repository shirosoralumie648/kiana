use super::*;

fn detect(vars: &[(&str, &str)]) -> AccessibilityCapabilities {
    AccessibilityCapabilities::from_env(|name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.into())
    })
}

#[test]
fn environment_preferences_resolve_color_precedence_and_accessibility() {
    assert_eq!(
        detect(&[("NO_COLOR", "")]),
        AccessibilityCapabilities::default()
    );
    assert_eq!(
        detect(&[("NO_COLOR", "0")]).color_policy,
        ColorPolicy::Disabled
    );
    assert_eq!(
        detect(&[("NO_COLOR", "1"), ("FORCE_COLOR", "1")]).color_policy,
        ColorPolicy::Enabled
    );
    assert_eq!(
        detect(&[("FORCE_COLOR", "0")]).color_policy,
        ColorPolicy::Disabled
    );
    assert!(detect(&[("KIANA_REDUCED_MOTION", "true")]).reduce_motion);
    assert!(detect(&[("PREFERS_REDUCED_MOTION", "1")]).reduce_motion);
    assert!(detect(&[("REDUCE_MOTION", "1")]).reduce_motion);
    assert!(!detect(&[("REDUCE_MOTION", "0")]).reduce_motion);
    assert!(!detect(&[("KIANA_REDUCED_MOTION", "off"), ("REDUCED_MOTION", "1")]).reduce_motion);
    let accessible = detect(&[("KIANA_ACCESSIBLE", "1")]);
    assert!(accessible.prefer_hardware_cursor && accessible.reduce_motion);
}

#[test]
fn color_filter_preserves_attributes_and_links() {
    let colored = "\x1b[1;38;2;0;1;2;4m中\x1b[48:5:42;91m\x1b]8;;https://example.com\x07文\x1b[0m";
    assert_eq!(
        RenderColorMode::Monochrome.filter_line(colored),
        "\x1b[1;4m中\x1b]8;;https://example.com\x07文\x1b[0m"
    );
    assert!(matches!(
        RenderColorMode::Unchanged.filter_line(colored),
        Cow::Borrowed(_)
    ));
}

#[test]
fn classic_terminal_profiles_cap_colors_even_with_a_truecolor_host() {
    use RenderColorMode::*;

    let cases = [
        ("xterm-kitty", "kitty", "", "truecolor", Unchanged),
        (
            "xterm-256color",
            "Apple_Terminal",
            "",
            "truecolor",
            Palette256,
        ),
        ("tmux-256color", "WezTerm", "/tmux", "truecolor", Palette256),
        ("screen", "WezTerm", "/tmux", "truecolor", Ansi16),
        ("screen", "Apple_Terminal", "/tmux", "truecolor", Ansi16),
        ("xterm-256color", "", "", "", Palette256),
        ("linux-16color", "", "", "truecolor", Ansi16),
        ("vt220", "", "", "", Ansi16),
        ("dumb", "", "", "truecolor", Monochrome),
    ];
    for (term, program, tmux, colorterm, expected) in cases {
        let mode = RenderColorMode::from_env(ColorPolicy::Auto, |name| {
            match name {
                "TERM" => Some(term),
                "TERM_PROGRAM" => Some(program),
                "TMUX" => Some(tmux),
                "COLORTERM" => Some(colorterm),
                _ => None,
            }
            .map(Into::into)
        });
        assert_eq!(mode, expected, "{term} {program}");
    }
}

#[test]
fn classic_color_output_quantizes_foreground_and_background_and_preserves_controls() {
    let line = concat!(
        "\x1b[?25l\x1b[1;38;2;255;0;0;48:2::0:0:255m中",
        "\x1b[4;38;5;46m文\x1b[7m字\x1b[27m\x1b[39;49m"
    );
    assert_eq!(
        RenderColorMode::Palette256.filter_line(line),
        "\x1b[?25l\x1b[1;38;5;196;48;5;21m中\x1b[4;38;5;46m文\x1b[7m字\x1b[27m\x1b[39;49m"
    );
    assert_eq!(
        RenderColorMode::Ansi16.filter_line(line),
        "\x1b[?25l\x1b[1;91;104m中\x1b[4;92m文\x1b[7m字\x1b[27m\x1b[39;49m"
    );
    assert_eq!(
        RenderColorMode::Monochrome.filter_line(line),
        "\x1b[?25l\x1b[1m中\x1b[4m文\x1b[7m字\x1b[27m"
    );
}

#[test]
fn color_policy_and_render_mode_stay_unified_across_force_color_and_dumb_term() {
    assert_eq!(
        detect(&[("FORCE_COLOR", "FALSE")]).color_policy,
        ColorPolicy::Disabled
    );
    assert_eq!(
        detect(&[("FORCE_COLOR", "false")]).color_policy,
        ColorPolicy::Disabled
    );
    assert_eq!(
        detect(&[("TERM", "dumb")]).color_policy,
        ColorPolicy::Disabled
    );
    assert!(!detect(&[("TERM", "dumb")]).allows_color());
    assert!(detect(&[("TERM", "dumb"), ("FORCE_COLOR", "1")]).allows_color());

    let reader = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    };

    assert_eq!(
        RenderColorMode::from_env(
            ColorPolicy::Enabled,
            reader(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")])
        ),
        RenderColorMode::Ansi16
    );
    assert_eq!(
        RenderColorMode::from_env(
            ColorPolicy::Enabled,
            reader(&[("FORCE_COLOR", "2"), ("NO_COLOR", "1")])
        ),
        RenderColorMode::Palette256
    );
    assert_eq!(
        RenderColorMode::from_env(
            ColorPolicy::Enabled,
            reader(&[("FORCE_COLOR", "3"), ("NO_COLOR", "1")])
        ),
        RenderColorMode::Unchanged
    );
    assert_eq!(
        RenderColorMode::from_env(
            ColorPolicy::Enabled,
            reader(&[("FORCE_COLOR", "true"), ("TERM", "dumb")])
        ),
        RenderColorMode::Ansi16
    );
}

#[test]
fn ascii_only_detection_and_thread_override() {
    assert!(!detect(&[]).ascii_only);
    assert!(detect(&[("KIANA_ASCII", "1")]).ascii_only);
    assert!(detect(&[("KIANA_ASCII", "true")]).ascii_only);
    assert!(detect(&[("KIANA_ASCII", "TRUE")]).ascii_only);
    assert!(!detect(&[("KIANA_ASCII", "0"), ("TERM", "dumb")]).ascii_only);
    assert!(!detect(&[("KIANA_ASCII", "false"), ("TERM", "dumb")]).ascii_only);
    assert!(detect(&[("TERM", "dumb")]).ascii_only);
    assert!(detect(&[("TERM", "DUMB")]).ascii_only);
    assert!(detect(&[("KIANA_ASCII", ""), ("TERM", "dumb")]).ascii_only);

    set_ascii_only_override(Some(true));
    assert!(is_ascii_only());
    assert!(AccessibilityCapabilities::detect().ascii_only);

    set_ascii_only_override(Some(false));
    assert!(!is_ascii_only());
    assert!(!AccessibilityCapabilities::detect().ascii_only);

    set_ascii_only_override(None);
}
