//! `system-theme.test.ts` 的逐条移植（两个 describe）。
//!
//! 另外用 `tests/fixtures/theme_golden.json`（由 TS 参照实现生成）逐字节校验 56 个 token：
//! system 主题是**数值**拟合，测试里的阈值断言看不出 ulp 级偏差，黄金文件可以。

use crate::theme_common;

use kiana_tui::theme::{
    SystemThemeInput, THEME_TOKENS, ThemeBg, ThemeColorValue, ThemeStyle, ThemeToken,
    generate_system_theme_colors, get_available_themes, get_resolved_theme_colors,
    get_theme_by_name, get_theme_export_colors, set_terminal_colors, wcag_contrast,
};
use kiana_tui::{
    RgbColor, TerminalColorScheme, TerminalColors, color_to_oklch, color_to_rgb, parse_color,
    rgb_color,
};
use serde_json::Value;
use theme_common::{EnvGuard, color_environment, lock, reset_theme_state};

fn rgb(hex: &str) -> RgbColor {
    color_to_rgb(parse_color(hex).expect("valid hex color"))
}

fn to_color(value: RgbColor) -> kiana_tui::Color {
    rgb_color(f64::from(value.r), f64::from(value.g), f64::from(value.b))
}

fn lightness(color: RgbColor) -> f64 {
    color_to_oklch(to_color(color)).l
}

fn hue(color: RgbColor) -> f64 {
    color_to_oklch(to_color(color)).h
}

fn chroma(color: RgbColor) -> f64 {
    color_to_oklch(to_color(color)).c
}

fn dracula() -> SystemThemeInput {
    let palette = [
        "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
        "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
    ]
    .iter()
    .map(|hex| rgb(hex))
    .collect();
    SystemThemeInput {
        background: Some(rgb("#282a36")),
        foreground: Some(rgb("#f8f8f2")),
        palette: Some(palette),
        ..SystemThemeInput::default()
    }
}

fn frappe() -> SystemThemeInput {
    let palette = [
        "#51576d", "#e78284", "#a6d189", "#e5c890", "#8caaee", "#f4b8e4", "#81c8be", "#b5bfe2",
        "#626880", "#e67172", "#8ec772", "#d9ba73", "#7b9ef0", "#f2a4db", "#5abfb5", "#a5adce",
    ]
    .iter()
    .map(|hex| rgb(hex))
    .collect();
    SystemThemeInput {
        background: Some(rgb("#303446")),
        foreground: Some(rgb("#c6d0f5")),
        palette: Some(palette),
        ..SystemThemeInput::default()
    }
}

/// Dark with a palette, light with an unreadable foreground, background only, and mid-gray.
fn terminals() -> Vec<(&'static str, SystemThemeInput)> {
    vec![
        ("dracula", dracula()),
        (
            "solarizedLight",
            SystemThemeInput {
                background: Some(rgb("#fdf6e3")),
                foreground: Some(rgb("#657b83")),
                ..SystemThemeInput::default()
            },
        ),
        (
            "backgroundOnly",
            SystemThemeInput {
                background: Some(rgb("#1e1e1e")),
                ..SystemThemeInput::default()
            },
        ),
        (
            "midGray",
            SystemThemeInput {
                background: Some(rgb("#808080")),
                foreground: Some(rgb("#ffffff")),
                ..SystemThemeInput::default()
            },
        ),
    ]
}

const PANELS: [ThemeToken; 5] = [
    ThemeToken::UserMessageBg,
    ThemeToken::ToolPendingBg,
    ThemeToken::ToolSuccessBg,
    ThemeToken::ToolErrorBg,
    ThemeToken::SelectedBg,
];

fn resolved(input: &SystemThemeInput, token: ThemeToken) -> RgbColor {
    let generated = generate_system_theme_colors(input);
    match generated.colors.get(&token).expect("token present") {
        ThemeColorValue::Str(value) if value.is_empty() => {
            if PANELS.contains(&token) {
                input.background.expect("background")
            } else {
                input.foreground.expect("foreground")
            }
        }
        ThemeColorValue::Str(value) => rgb(value),
        ThemeColorValue::Index(index) => {
            panic!("unexpected palette index {index} for {token}")
        }
    }
}

fn to_terminal_colors(input: &SystemThemeInput) -> TerminalColors {
    TerminalColors {
        foreground: input.foreground,
        background: input.background,
        palette: input.palette.clone(),
    }
}

#[test]
fn keeps_body_text_readable_wcag_4_5_1_on_the_background_and_its_panels() {
    let _guard = lock();
    reset_theme_state();
    for (name, input) in terminals() {
        let text = resolved(&input, ThemeToken::Text);
        for surface in [
            input.background.expect("background"),
            resolved(&input, ThemeToken::SelectedBg),
        ] {
            let contrast = wcag_contrast(text, surface);
            assert!(contrast >= 4.5, "{name}: {contrast}");
        }
        let contrast = wcag_contrast(
            resolved(&input, ThemeToken::ToolTitle),
            resolved(&input, ThemeToken::ToolErrorBg),
        );
        assert!(contrast >= 4.5, "{name}: {contrast}");
    }
}

#[test]
fn checks_each_body_surface_before_reusing_terminal_foreground_after_relaxation() {
    let surfaces = [
        (ThemeToken::Text, &[ThemeToken::SelectedBg][..]),
        (
            ThemeToken::UserMessageText,
            &[ThemeToken::UserMessageBg][..],
        ),
        (
            ThemeToken::ToolTitle,
            &[
                ThemeToken::ToolPendingBg,
                ThemeToken::ToolSuccessBg,
                ThemeToken::ToolErrorBg,
            ][..],
        ),
    ];
    for (background, foreground) in [("#6e6e6e", "#f0f0f0"), ("#757575", "#ffffff")] {
        let input = SystemThemeInput {
            background: Some(rgb(background)),
            foreground: Some(rgb(foreground)),
            ..SystemThemeInput::default()
        };
        assert!(wcag_contrast(rgb(background), resolved(&input, ThemeToken::Text)) >= 4.5);
        for (token, panels) in surfaces {
            let text = resolved(&input, token);
            for &panel in panels {
                let contrast = wcag_contrast(text, resolved(&input, panel));
                assert!(
                    contrast >= 4.5,
                    "{background} {foreground} {token} on {panel}: {contrast}"
                );
            }
        }
    }
}

#[test]
fn orders_foreground_roles_by_contrast_and_keeps_panels_close_to_the_background() {
    let _guard = lock();
    reset_theme_state();
    for (name, input) in terminals() {
        let background = lightness(input.background.expect("background"));
        let offset = |token: ThemeToken| lightness(resolved(&input, token)) - background;
        // On mid-gray the levels collapse to the strongest reachable color.
        if name != "midGray" {
            assert!(
                offset(ThemeToken::Text).abs() > offset(ThemeToken::Muted).abs(),
                "{name}"
            );
            assert!(
                offset(ThemeToken::Muted).abs() > offset(ThemeToken::Dim).abs(),
                "{name}"
            );
        }
        let lighter =
            generate_system_theme_colors(&input).appearance == Some(TerminalColorScheme::Dark);
        for panel in PANELS {
            let contrast = wcag_contrast(
                resolved(&input, panel),
                input.background.expect("background"),
            );
            assert!(contrast < 2.0, "{name} {panel}: {contrast}");
            assert_eq!(offset(panel) > 0.0, lighter, "{name} {panel}");
        }
    }
}

#[test]
fn uses_the_terminal_foreground_and_palette_hues() {
    let _guard = lock();
    reset_theme_state();
    let dracula = dracula();
    assert_eq!(
        generate_system_theme_colors(&dracula)
            .colors
            .get(&ThemeToken::Text),
        Some(&ThemeColorValue::Str(String::new()))
    );
    // Solarized's foreground is below 4.5:1 on its own background, so text is darkened.
    let solarized = &terminals()[1].1;
    assert_ne!(
        generate_system_theme_colors(solarized)
            .colors
            .get(&ThemeToken::Text),
        Some(&ThemeColorValue::Str(String::new()))
    );
    let error_hue = hue(resolved(&dracula, ThemeToken::Error));
    let palette_hue = hue(dracula.palette.as_ref().expect("palette")[1]);
    assert!((error_hue - palette_hue).abs() < 8.0);
}

// https://github.com/earendil-works/kiana/issues/10255
#[test]
fn keeps_pastel_palette_colors_pastel_at_other_lightnesses() {
    let _guard = lock();
    reset_theme_state();
    let frappe = frappe();
    let pink = frappe.palette.as_ref().expect("palette")[5];
    let accent = resolved(&frappe, ThemeToken::Accent);
    // The accent is darker than the pink, but must not gain chroma (it was 2x before the cap).
    assert!(lightness(accent) < lightness(pink) - 0.05);
    assert!(chroma(accent) <= chroma(pink) * 1.03);
    for panel in [ThemeToken::UserMessageBg, ThemeToken::CustomMessageBg] {
        assert!(chroma(resolved(&frappe, panel)) <= 0.1, "{panel}");
    }
}

#[test]
fn renders_grayscale_at_zero_saturation() {
    let _guard = lock();
    reset_theme_state();
    let input = SystemThemeInput {
        saturation: Some(0.0),
        ..dracula()
    };
    let colors = generate_system_theme_colors(&input).colors;
    let error = match colors.get(&ThemeToken::Error).expect("error") {
        ThemeColorValue::Str(value) => parse_color(value).expect("hex color"),
        ThemeColorValue::Index(index) => parse_color(&format!("#{index}")).expect("hex"),
    };
    assert!(color_to_oklch(error).c < 0.005);
}

#[test]
fn falls_back_to_palette_indices_and_faint_text_without_a_background() {
    let _guard = lock();
    reset_theme_state();
    let generated = generate_system_theme_colors(&SystemThemeInput {
        appearance_hint: Some(TerminalColorScheme::Light),
        ..SystemThemeInput::default()
    });
    assert_eq!(generated.appearance, Some(TerminalColorScheme::Light));
    assert_eq!(
        generated.colors.get(&ThemeToken::Error),
        Some(&ThemeColorValue::Index(1))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::Text),
        Some(&ThemeColorValue::Str(String::new()))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::UserMessageBg),
        Some(&ThemeColorValue::Str(String::new()))
    );
    assert!(generated.dim.contains(&kiana_tui::theme::ThemeColor::Muted));
    assert_eq!(
        generate_system_theme_colors(&SystemThemeInput {
            saturation: Some(0.0),
            ..SystemThemeInput::default()
        })
        .colors
        .get(&ThemeToken::Error),
        Some(&ThemeColorValue::Str(String::new()))
    );
}

#[test]
fn is_listed_first_has_no_export_colors_and_is_generated_from_the_terminal_colors() {
    let _guard = lock();
    let _color_environment = color_environment();
    reset_theme_state();
    assert_eq!(get_available_themes()[0], "system");
    assert_eq!(
        get_theme_export_colors(Some("system")),
        kiana_tui::theme::ThemeExportColors::default()
    );

    set_terminal_colors(&to_terminal_colors(&dracula()));
    let theme = get_theme_by_name("system").expect("system theme");
    assert_eq!(theme.appearance(), TerminalColorScheme::Dark);
    assert_eq!(
        theme.get_fg_ansi(kiana_tui::theme::ThemeColor::Text),
        "\x1b[39m"
    );
    assert!(
        theme
            .get_fg_ansi(kiana_tui::theme::ThemeColor::Error)
            .starts_with("\x1b[38;")
    );
}

#[test]
fn renders_faint_tokens_with_sgr_2_and_closes_it() {
    let _guard = lock();
    let _color_environment = color_environment();
    reset_theme_state();
    let theme = get_theme_by_name("system").expect("system theme");
    assert_eq!(
        theme.fg(kiana_tui::theme::ThemeColor::Muted, "x"),
        "\x1b[39m\x1b[2mx\x1b[22;39m"
    );
    let style = kiana_tui::theme::ThemeStyle {
        fg: Some(kiana_tui::theme::ThemeFg::Token(
            kiana_tui::theme::ThemeColor::Muted,
        )),
        ..kiana_tui::theme::ThemeStyle::default()
    };
    assert_eq!(
        theme.style("x", &style).expect("style"),
        "\x1b[39m\x1b[2mx\x1b[22m\x1b[39m"
    );
}

#[test]
fn reverses_only_the_selection_and_search_backgrounds_without_terminal_background() {
    let _guard = lock();
    let _color_environment = color_environment();
    reset_theme_state();
    let theme = get_theme_by_name("system").expect("system theme");

    for background in [ThemeBg::SelectedBg, ThemeBg::SearchMatchBg] {
        let styled = theme.bg(background, "match");
        assert!(styled.contains("\x1b[7m"));
        assert!(styled.contains("\x1b[27m"));
        assert_eq!(
            theme.try_bg(background, "match").expect("background"),
            styled
        );
        assert_eq!(
            theme
                .bg_named(background.as_str(), "match")
                .expect("background"),
            styled,
        );
        for style in [
            ThemeStyle::new().bg(background),
            ThemeStyle::new().bg(background.as_str()),
        ] {
            let styled = theme.style("match", &style).expect("style");
            assert!(styled.contains("\x1b[7m"));
            assert!(styled.contains("\x1b[27m"));
        }
        assert!(!theme.get_bg_ansi(background).contains("\x1b[7m"));
    }
    assert!(
        !theme
            .bg(ThemeBg::UserMessageBg, "panel")
            .contains("\x1b[7m")
    );

    set_terminal_colors(&to_terminal_colors(&dracula()));
    let theme = get_theme_by_name("system").expect("system theme with terminal background");
    for background in [ThemeBg::SelectedBg, ThemeBg::SearchMatchBg] {
        assert!(!theme.bg(background, "match").contains("\x1b[7m"));
        assert!(theme.get_bg_ansi(background).starts_with("\x1b[48;"));
    }
}

#[test]
fn keeps_reverse_selection_visible_under_no_color() {
    let _guard = lock();
    let _color_environment = color_environment();
    let _no_color = EnvGuard::set("NO_COLOR", "1");
    reset_theme_state();
    for background in [None, Some(rgb("#ffffff"))] {
        set_terminal_colors(&TerminalColors {
            background,
            ..TerminalColors::default()
        });
        let theme = get_theme_by_name("system").expect("system theme");
        for token in [ThemeBg::SelectedBg, ThemeBg::SearchMatchBg] {
            assert_eq!(theme.bg(token, "match"), "\x1b[7mmatch\x1b[27m");
        }
        assert_eq!(theme.bg(ThemeBg::UserMessageBg, "panel"), "panel");
    }
}

/// 与 TS 参照实现（`tests/fixtures/theme_golden.json`）逐字节比较。
#[test]
fn matches_the_reference_implementation() {
    let _guard = lock();
    reset_theme_state();
    let golden: Value = serde_json::from_str(include_str!("fixtures/theme_golden.json"))
        .expect("golden fixture parses");

    let inputs = [
        ("dracula", dracula()),
        (
            "solarizedLight",
            SystemThemeInput {
                background: Some(rgb("#fdf6e3")),
                foreground: Some(rgb("#657b83")),
                ..SystemThemeInput::default()
            },
        ),
        (
            "backgroundOnly",
            SystemThemeInput {
                background: Some(rgb("#1e1e1e")),
                ..SystemThemeInput::default()
            },
        ),
        (
            "midGray",
            SystemThemeInput {
                background: Some(rgb("#808080")),
                foreground: Some(rgb("#ffffff")),
                ..SystemThemeInput::default()
            },
        ),
        ("frappe", frappe()),
        (
            "grayscale",
            SystemThemeInput {
                saturation: Some(0.0),
                ..dracula()
            },
        ),
        (
            "noColorsLight",
            SystemThemeInput {
                appearance_hint: Some(TerminalColorScheme::Light),
                ..SystemThemeInput::default()
            },
        ),
        (
            "noColors",
            SystemThemeInput {
                saturation: Some(0.0),
                ..SystemThemeInput::default()
            },
        ),
    ];

    for (name, input) in inputs {
        let generated = generate_system_theme_colors(&input);
        let expected = &golden[name];
        let expected_colors = expected["colors"].as_object().expect("colors object");
        assert_eq!(expected_colors.len(), 56, "{name}");
        for (token_name, expected_value) in expected_colors {
            let token = ThemeToken::from_str(token_name).expect("known token");
            let actual = generated.colors.get(&token).expect("token present");
            match (expected_value, actual) {
                (Value::String(expected), ThemeColorValue::Str(actual)) => {
                    assert_eq!(actual, expected, "{name} {token_name}");
                }
                (Value::Number(expected), ThemeColorValue::Index(actual)) => {
                    assert_eq!(
                        u64::from(*actual),
                        expected.as_u64().expect("palette index"),
                        "{name} {token_name}"
                    );
                }
                _ => {
                    panic!("{name} {token_name}: kind mismatch ({expected_value:?} vs {actual:?})")
                }
            }
        }
        let expected_dim: Vec<String> = expected["dim"]
            .as_array()
            .expect("dim array")
            .iter()
            .map(|value| value.as_str().expect("dim token").to_string())
            .collect();
        let actual_dim: Vec<String> = generated
            .dim
            .iter()
            .map(|color| color.as_str().to_string())
            .collect();
        assert_eq!(actual_dim, expected_dim, "{name} dim");
        let expected_appearance = match expected["appearance"].as_str() {
            Some("dark") => Some(TerminalColorScheme::Dark),
            Some("light") => Some(TerminalColorScheme::Light),
            _ => None,
        };
        assert_eq!(
            generated.appearance, expected_appearance,
            "{name} appearance"
        );
    }

    // 内置主题的解析颜色（`getResolvedThemeColors`）与导出颜色。
    set_terminal_colors(&TerminalColors::default());
    theme_common::reset_theme_state();
    for theme_name in ["dark", "light"] {
        let mut actual = get_resolved_theme_colors(Some(theme_name)).expect("resolved colors");
        let expected = golden[&format!("{theme_name}Resolved")]
            .as_object()
            .expect("resolved object");
        for (token, descriptor) in ThemeToken::ALL[56..].iter().zip(&THEME_TOKENS[56..]) {
            let added = actual.shift_remove(token.as_str()).expect("cockpit token");
            let fallback = descriptor.fallback.expect("optional cockpit token");
            assert_eq!(added, actual[fallback.as_str()], "{theme_name} {token}");
        }
        assert_eq!(actual.len(), expected.len(), "{theme_name}");
        let actual_json = Value::Object(
            actual
                .iter()
                .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                .collect(),
        );
        assert_eq!(
            &actual_json,
            &Value::Object(expected.clone()),
            "{theme_name}"
        );
    }
    for theme_name in ["dark", "light"] {
        let actual = get_theme_export_colors(Some(theme_name));
        let expected = golden[&format!("{theme_name}Export")]
            .as_object()
            .expect("export object");
        for key in ["pageBg", "cardBg", "infoBg"] {
            let expected_value = expected[key].as_str().map(str::to_string);
            let actual_value = match key {
                "pageBg" => actual.page_bg.clone(),
                "cardBg" => actual.card_bg.clone(),
                _ => actual.info_bg.clone(),
            };
            assert_eq!(actual_value, expected_value, "{theme_name} {key}");
        }
    }
    assert_eq!(
        get_theme_export_colors(Some("system")),
        kiana_tui::theme::ThemeExportColors::default()
    );
}

#[test]
fn defaults_nan_saturation_and_clamps_infinity_with_or_without_a_background() {
    for input in [dracula(), SystemThemeInput::default()] {
        let colored = |saturation: Option<f64>| {
            generate_system_theme_colors(&SystemThemeInput {
                saturation,
                ..input.clone()
            })
            .colors
        };
        assert_eq!(colored(Some(f64::NAN)), colored(None));
        assert_eq!(colored(Some(f64::INFINITY)), colored(Some(1.0)));
        assert_eq!(colored(Some(f64::NEG_INFINITY)), colored(Some(0.0)));
    }
}
