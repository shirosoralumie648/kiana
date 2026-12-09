use kiana_tui::theme::{
    ThemeSource, ThemeToken, get_theme_by_name, get_theme_export_colors, list_available_themes,
    wcag_contrast,
};
use kiana_tui::{TerminalColorScheme, color_to_hex, color_to_rgb, parse_color};

const CURATED_NAMES: &[&str] = &[
    "islands-dark",
    "islands-light",
    "catppuccin",
    "tokyonight",
    "github-dark",
    "nord",
    "daltonized-dark",
    "high-contrast",
];

#[test]
fn curated_themes_are_selectable_builtins_with_a_complete_palette() {
    let available = list_available_themes(&[]);
    assert!(available.diagnostics.is_empty());
    for &name in CURATED_NAMES {
        let choice = available
            .themes
            .iter()
            .find(|choice| choice.name == name)
            .unwrap_or_else(|| panic!("missing built-in theme {name}"));
        assert_eq!(choice.source, ThemeSource::Builtin);

        let theme = choice.resolve(None).expect("built-in theme resolves");
        assert_eq!(theme.name(), Some(name));
        assert!(theme.source_path().is_none());
        assert_eq!(theme.colors().len(), ThemeToken::ALL.len());
        let appearance = if name == "islands-light" {
            TerminalColorScheme::Light
        } else {
            TerminalColorScheme::Dark
        };
        assert_eq!(theme.appearance(), appearance, "{name}");
    }
}

#[test]
fn curated_palettes_keep_core_text_readable_on_its_surfaces() {
    use ThemeToken::*;

    let tool_surfaces = [ToolPendingBg, ToolSuccessBg, ToolErrorBg];
    let pairs: &[(ThemeToken, &[ThemeToken])] = &[
        (Text, &[SelectedBg, IslandBg, PulseBg, DecisionBg]),
        (Muted, &[SelectedBg]),
        (Dim, &[SelectedBg]),
        (ThinkingText, &[IslandBg]),
        (UserMessageText, &[UserMessageBg]),
        (CustomMessageText, &[CustomMessageBg]),
        (CustomMessageLabel, &[CustomMessageBg]),
        (SearchMatchText, &[SearchMatchBg]),
        (ToolTitle, &tool_surfaces),
        (ToolOutput, &tool_surfaces),
        (MdHeading, &[UserMessageBg, IslandBg]),
        (DecisionAccent, &[DecisionBg]),
        (ExecCellMuted, &[IslandBg]),
        (VerifyPassed, &[IslandBg, PulseBg]),
        (VerifyPending, &[IslandBg, PulseBg]),
        (StaleBadge, &[IslandBg, PulseBg]),
        (ToolDiffAdded, &tool_surfaces),
        (ToolDiffRemoved, &tool_surfaces),
    ];

    for &name in CURATED_NAMES {
        let theme = get_theme_by_name(name).expect("built-in theme loads");
        let palette = theme.colors();
        let rgb = |token| color_to_rgb(palette[&token]);
        let export = get_theme_export_colors(Some(name));
        let page = color_to_rgb(
            parse_color(export.page_bg.as_deref().expect("page background"))
                .expect("valid page background"),
        );
        let minimum = if name == "high-contrast" { 7.0 } else { 4.5 };

        for role in [Text, Muted, Dim, ThinkingText] {
            let contrast = wcag_contrast(rgb(role), page);
            assert!(contrast >= minimum, "{name} {role} on pageBg: {contrast}");
        }
        for &(role, surfaces) in pairs {
            for &surface in surfaces {
                let contrast = wcag_contrast(rgb(role), rgb(surface));
                assert!(
                    contrast >= minimum,
                    "{name} {role} on {surface}: {contrast}"
                );
            }
        }
    }
}

#[test]
fn islands_preserve_the_canvas_island_and_focus_colors() {
    for (name, canvas, island, border, focus) in [
        ("islands-dark", "#191a1c", "#1e1f22", "#2e3035", "#3574f0"),
        ("islands-light", "#eceef2", "#ffffff", "#dfe2e8", "#2f65e0"),
    ] {
        let colors = get_theme_by_name(name)
            .expect("built-in theme loads")
            .colors();
        assert_eq!(color_to_hex(colors[&ThemeToken::PulseBg]), canvas);
        assert_eq!(color_to_hex(colors[&ThemeToken::IslandBg]), island);
        assert_eq!(color_to_hex(colors[&ThemeToken::Border]), border);
        assert_eq!(color_to_hex(colors[&ThemeToken::BorderAccent]), focus);
    }
}

#[test]
fn daltonized_diff_colors_use_blue_and_orange_with_distinct_luminance() {
    let colors = get_theme_by_name("daltonized-dark")
        .expect("built-in theme loads")
        .colors();
    let added = color_to_rgb(colors[&ThemeToken::ToolDiffAdded]);
    let removed = color_to_rgb(colors[&ThemeToken::ToolDiffRemoved]);
    assert!(added.b > added.g && added.g > added.r);
    assert!(removed.r > removed.g && removed.g > removed.b);
    assert!(wcag_contrast(added, removed) >= 1.5);
}
