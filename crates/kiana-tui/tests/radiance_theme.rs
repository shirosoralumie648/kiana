use crate::theme_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kiana_json::{parse, stringify};
use kiana_tui::theme::{
    AURORA_JSON, DARK_JSON, DAYLIGHT_JSON, LIGHT_JSON, RADIANCE_PRISM_STOPS, Slot,
    SystemThemeInput, THEME, THEME_COLOR_NAMES, THEME_TOKENS, TerminalColorMode, ThemeBg,
    ThemeColor, ThemeColorValue, ThemeSource, ThemeToken, current_theme, current_theme_name,
    generate_system_theme_colors, get_available_themes, get_theme_by_name, get_theme_export_colors,
    is_light_theme, list_available_themes, load_theme_from_path, on_theme_change,
    resolve_theme_setting, set_terminal_colors, set_theme, validate_theme_json, wcag_contrast,
};
use kiana_tui::{
    RgbColor, TerminalColorScheme, TerminalColors, color_to_hex, color_to_oklch, color_to_rgb,
    parse_color,
};
use theme_common::{
    EnvGuard, color_environment, install_default_validator, lock, reset_theme_state, set_truecolor,
    write_theme_file,
};

const EXPECTED_LEGACY_NAMES: [&str; 56] = [
    "accent",
    "border",
    "borderAccent",
    "borderMuted",
    "success",
    "error",
    "warning",
    "muted",
    "dim",
    "text",
    "thinkingText",
    "scrollbarTrack",
    "scrollbarThumb",
    "selectedBg",
    "searchMatchBg",
    "searchMatchText",
    "userMessageBg",
    "userMessageText",
    "customMessageBg",
    "customMessageText",
    "customMessageLabel",
    "toolPendingBg",
    "toolSuccessBg",
    "toolErrorBg",
    "toolTitle",
    "toolOutput",
    "mdHeading",
    "mdLink",
    "mdLinkUrl",
    "mdCode",
    "mdCodeBlock",
    "mdCodeBlockBorder",
    "mdQuote",
    "mdQuoteBorder",
    "mdHr",
    "mdListBullet",
    "toolDiffAdded",
    "toolDiffRemoved",
    "toolDiffContext",
    "syntaxComment",
    "syntaxKeyword",
    "syntaxFunction",
    "syntaxVariable",
    "syntaxString",
    "syntaxNumber",
    "syntaxType",
    "syntaxOperator",
    "syntaxPunctuation",
    "thinkingOff",
    "thinkingMinimal",
    "thinkingLow",
    "thinkingMedium",
    "thinkingHigh",
    "thinkingXhigh",
    "thinkingMax",
    "bashMode",
];

const EXPECTED_COCKPIT_TOKENS: [(ThemeToken, &str, Slot, ThemeToken); 8] = [
    (
        ThemeToken::IslandBg,
        "islandBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::PulseBg,
        "pulseBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::DecisionAccent,
        "decisionAccent",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::DecisionBg,
        "decisionBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::ExecCellMuted,
        "execCellMuted",
        Slot::Foreground,
        ThemeToken::Muted,
    ),
    (
        ThemeToken::VerifyPassed,
        "verifyPassed",
        Slot::Foreground,
        ThemeToken::Success,
    ),
    (
        ThemeToken::VerifyPending,
        "verifyPending",
        Slot::Foreground,
        ThemeToken::Warning,
    ),
    (
        ThemeToken::StaleBadge,
        "staleBadge",
        Slot::Foreground,
        ThemeToken::Warning,
    ),
];

const EXPECTED_RADIANCE_TOKENS: [(ThemeToken, &str, Slot, ThemeToken); 14] = [
    (
        ThemeToken::RadianceCanvasBg,
        "radianceCanvasBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::RadianceSurfaceBg,
        "radianceSurfaceBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::RadianceSurfaceMutedBg,
        "radianceSurfaceMutedBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::RadianceBrandTintBg,
        "radianceBrandTintBg",
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::RadianceBrand,
        "radianceBrand",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceSky,
        "radianceSky",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceAgent,
        "radianceAgent",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceTextSecondary,
        "radianceTextSecondary",
        Slot::Foreground,
        ThemeToken::Muted,
    ),
    (
        ThemeToken::RadianceBorderInteractive,
        "radianceBorderInteractive",
        Slot::Foreground,
        ThemeToken::BorderAccent,
    ),
    (
        ThemeToken::RadianceOnBrand,
        "radianceOnBrand",
        Slot::Foreground,
        ThemeToken::Text,
    ),
    (
        ThemeToken::RadianceGradientStart,
        "radianceGradientStart",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceGradientMid1,
        "radianceGradientMid1",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceGradientMid2,
        "radianceGradientMid2",
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::RadianceGradientEnd,
        "radianceGradientEnd",
        Slot::Foreground,
        ThemeToken::Success,
    ),
];

fn rgb(hex: &str) -> RgbColor {
    color_to_rgb(parse_color(hex).expect("valid hex"))
}

fn wcag_ratio_independent(a: RgbColor, b: RgbColor) -> f64 {
    let linear = |channel: u8| {
        let srgb = f64::from(channel) / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = |c: RgbColor| 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b);
    let l1 = lum(a);
    let l2 = lum(b);
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

#[test]
fn radiance_tokens_append_after_frozen_64_token_prefix_with_same_slot_fallbacks() {
    assert_eq!(ThemeToken::ALL.len(), 78);
    assert_eq!(THEME_TOKENS.len(), 78);
    assert_eq!(THEME_COLOR_NAMES.len(), 78);
    assert_eq!(ThemeColor::ALL.len(), 64);
    assert_eq!(ThemeBg::ALL.len(), 14);
    assert_eq!(ThemeColor::ALL.len() + ThemeBg::ALL.len(), 78);

    // Indices 0..56: strictly frozen legacy prefix.
    for (index, expected_name) in EXPECTED_LEGACY_NAMES.iter().enumerate() {
        let token = ThemeToken::ALL[index];
        assert_eq!(token.as_str(), *expected_name, "legacy index {index}");
        assert!(!token.is_cockpit(), "legacy token {token}");
        assert!(!token.is_radiance(), "legacy token {token}");
        assert!(!token.is_extension(), "legacy token {token}");
    }

    // Indices 56..64: strictly frozen cockpit prefix.
    for (offset, (expected_token, expected_name, expected_slot, expected_fallback)) in
        EXPECTED_COCKPIT_TOKENS.into_iter().enumerate()
    {
        let index = 56 + offset;
        let token = ThemeToken::ALL[index];
        let descriptor = THEME_TOKENS[index];
        assert_eq!(token, expected_token, "cockpit index {index}");
        assert_eq!(token.as_str(), expected_name);
        assert_eq!(descriptor.slot, expected_slot);
        assert_eq!(descriptor.fallback, Some(expected_fallback));
        assert!(token.is_cockpit());
        assert!(!token.is_radiance());
        assert!(token.is_extension());
    }

    // Indices 64..78: appended 14 Radiance tokens with required same-slot fallbacks in 0..56.
    for (offset, (expected_token, expected_name, expected_slot, expected_fallback)) in
        EXPECTED_RADIANCE_TOKENS.into_iter().enumerate()
    {
        let index = 64 + offset;
        let token = ThemeToken::ALL[index];
        let descriptor = THEME_TOKENS[index];
        assert_eq!(token, expected_token, "radiance index {index}");
        assert_eq!(token.as_str(), expected_name);
        assert_eq!(ThemeToken::from_str(expected_name), Some(expected_token));
        assert_eq!(descriptor.slot, expected_slot);
        assert_eq!(descriptor.fallback, Some(expected_fallback));
        assert_eq!(expected_fallback.slot(), expected_slot);
        assert!(
            (expected_fallback as usize) < 56,
            "fallback for {token} must be in 0..56"
        );
        assert!(
            THEME_TOKENS[expected_fallback as usize].fallback.is_none(),
            "fallback for {token} must be required"
        );
        assert!(!token.is_cockpit());
        assert!(token.is_radiance());
        assert!(token.is_extension());
        assert_eq!(
            ThemeColor::from_token(token).is_some(),
            expected_slot == Slot::Foreground
        );
        assert_eq!(
            ThemeBg::from_token(token).is_some(),
            expected_slot == Slot::Background
        );
    }
}

#[test]
fn daylight_aurora_system_and_all_existing_builtins_load_cleanly() {
    let _guard = lock();
    let _env = color_environment();
    reset_theme_state();

    // Strict schema validation on both new Radiance JSON assets.
    for (name, raw_json, expected_scheme) in [
        ("daylight", DAYLIGHT_JSON, TerminalColorScheme::Light),
        ("aurora", AURORA_JSON, TerminalColorScheme::Dark),
    ] {
        let value = parse(raw_json).expect("embedded radiance json parses");
        let validated = validate_theme_json(name, &value).expect("embedded radiance json valid");
        assert_eq!(validated.name.as_deref(), Some(name));
        assert_eq!(validated.appearance, Some(expected_scheme));
        assert_eq!(validated.colors.len(), 78);
    }

    let available = list_available_themes(&[]);
    assert!(available.diagnostics.is_empty());
    assert_eq!(
        available.themes[..3]
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["dark", "light", "system"]
    );

    let all_builtins = [
        "daylight",
        "aurora",
        "system",
        "dark",
        "light",
        "islands-dark",
        "islands-light",
        "catppuccin",
        "tokyonight",
        "github-dark",
        "nord",
        "daltonized-dark",
        "high-contrast",
    ];
    assert_eq!(available.themes.len(), all_builtins.len());

    let listed_names = get_available_themes();
    assert_eq!(listed_names[0], "system");

    for name in all_builtins {
        let entry = available
            .themes
            .iter()
            .find(|choice| choice.name == name)
            .unwrap_or_else(|| panic!("missing builtin theme {name}"));
        assert_eq!(entry.source, ThemeSource::Builtin);
        assert!(listed_names.contains(&name.to_string()), "missing {name}");

        let resolved = entry.resolve(None).expect("builtin resolves");
        assert_eq!(resolved.name(), Some(name));
        assert_eq!(resolved.colors().len(), 78, "{name} should have 78 tokens");

        let by_name = get_theme_by_name(name).expect("get_theme_by_name loads builtin");
        assert_eq!(by_name.colors().len(), 78);
    }

    assert_eq!(is_light_theme(Some("daylight")), Ok(true));
    assert_eq!(is_light_theme(Some("aurora")), Ok(false));

    let daylight_export = get_theme_export_colors(Some("daylight"));
    assert_eq!(daylight_export.page_bg.as_deref(), Some("#F4F7FD"));
    assert_eq!(daylight_export.card_bg.as_deref(), Some("#FFFFFF"));
    assert_eq!(daylight_export.info_bg.as_deref(), Some("#E9F0FD"));

    let aurora_export = get_theme_export_colors(Some("aurora"));
    assert_eq!(aurora_export.page_bg.as_deref(), Some("#1C2740"));
    assert_eq!(aurora_export.card_bg.as_deref(), Some("#263650"));
    assert_eq!(aurora_export.info_bg.as_deref(), Some("#30415F"));

    reset_theme_state();
}

#[test]
fn legacy_56_token_custom_themes_load_with_zero_errors_via_fallbacks() {
    let _guard = lock();
    let temp = tempfile::tempdir().expect("temp agent dir");
    let _agent_dir = EnvGuard::set("KIANA_CODING_AGENT_DIR", temp.path());
    let theme_dir = temp.path().join("themes");
    std::fs::create_dir(&theme_dir).expect("themes dir");
    reset_theme_state();
    install_default_validator();

    for (name, base_json) in [
        ("legacy-56-dark", DARK_JSON),
        ("legacy-56-light", LIGHT_JSON),
    ] {
        let mut document = parse(base_json).expect("legacy json parses");
        document["name"] = serde_json::json!(name);
        let colors_obj = document["colors"].as_object().expect("colors map");
        assert_eq!(colors_obj.len(), 56);
        for (token, _, _, _) in EXPECTED_RADIANCE_TOKENS {
            assert!(colors_obj.get(token.as_str()).is_none());
        }

        validate_theme_json(name, &document).expect("legacy 56-token theme validates cleanly");
        write_theme_file(&theme_dir, &format!("{name}.json"), &stringify(&document));

        let result = set_theme(name, false);
        assert!(result.success, "{name}: {result:?}");
        let loaded = current_theme().expect("loaded legacy theme");
        assert_eq!(loaded.colors().len(), 78);

        // Every Radiance token resolves to its exact same-slot required fallback.
        for (token, _, _, fallback) in EXPECTED_RADIANCE_TOKENS {
            assert_eq!(
                loaded.color(token),
                loaded.color(fallback),
                "{name}: {token} should inherit fallback {fallback}"
            );
        }
    }

    // Explicit overrides of all 14 Radiance tokens validate and take precedence over fallbacks.
    let mut overridden = parse(DARK_JSON).expect("dark json parses");
    overridden["name"] = serde_json::json!("custom-radiance-overrides");
    overridden["vars"]["customRadiance"] = serde_json::json!("#2468AC");
    for (token, _, _, _) in EXPECTED_RADIANCE_TOKENS {
        overridden["colors"][token.as_str()] = serde_json::json!("customRadiance");
    }
    validate_theme_json("custom-radiance-overrides", &overridden)
        .expect("radiance overrides validate cleanly");
    write_theme_file(
        &theme_dir,
        "custom-radiance-overrides.json",
        &stringify(&overridden),
    );
    let result = set_theme("custom-radiance-overrides", false);
    assert!(result.success, "{result:?}");
    let theme = current_theme().expect("overridden theme");
    for (token, _, _, _) in EXPECTED_RADIANCE_TOKENS {
        assert_eq!(
            color_to_hex(theme.color(token).expect("token color")),
            "#2468ac",
            "{token}"
        );
    }

    // Extension fallbacks (cockpit + radiance) must not skew legacy appearance inference.
    let mut inferred = parse(DARK_JSON).expect("dark json parses");
    inferred
        .as_object_mut()
        .expect("object")
        .remove("appearance");
    for (name, value) in inferred["colors"].as_object_mut().expect("colors") {
        let token = ThemeToken::from_str(name).expect("legacy token");
        *value = serde_json::json!(match token {
            ThemeToken::SelectedBg => "#ffffff",
            token if token.is_background() => "#777777",
            _ => "#a0a0a0",
        });
    }
    let path = write_theme_file(temp.path(), "inferred-legacy.json", &stringify(&inferred));
    let loaded = load_theme_from_path(&path, None).expect("inferred theme loads");
    assert_eq!(loaded.appearance(), TerminalColorScheme::Dark);

    reset_theme_state();
}

#[test]
fn daylight_and_aurora_meet_wcag_aa_contrast_across_all_surfaces() {
    let _guard = lock();
    reset_theme_state();

    // --- Daylight ---
    let daylight = get_theme_by_name("daylight").expect("daylight loads");
    assert_eq!(daylight.appearance(), TerminalColorScheme::Light);
    let dl_colors = daylight.colors();
    let dl_hex = |token: ThemeToken| color_to_hex(dl_colors[&token]);
    let dl_rgb = |token: ThemeToken| color_to_rgb(dl_colors[&token]);

    // Exact frozen Daylight palette anchors from TUI_DESIGN_TOKENS.json.
    assert_eq!(dl_hex(ThemeToken::RadianceCanvasBg), "#f4f7fd");
    assert_eq!(dl_hex(ThemeToken::RadianceSurfaceBg), "#ffffff");
    assert_eq!(dl_hex(ThemeToken::RadianceSurfaceMutedBg), "#e9f0fd");
    assert_eq!(dl_hex(ThemeToken::RadianceBrandTintBg), "#dfe8fb");
    assert_eq!(dl_hex(ThemeToken::Text), "#34435d");
    assert_eq!(dl_hex(ThemeToken::Muted), "#5b6b84");
    assert_eq!(dl_hex(ThemeToken::RadianceTextSecondary), "#5b6b84");
    assert_eq!(dl_hex(ThemeToken::RadianceBrand), "#425cc5");
    assert_eq!(dl_hex(ThemeToken::RadianceSky), "#17689d");
    assert_eq!(dl_hex(ThemeToken::RadianceAgent), "#7445a8");
    assert_eq!(dl_hex(ThemeToken::Success), "#08766b");
    assert_eq!(dl_hex(ThemeToken::Warning), "#85550d");
    assert_eq!(dl_hex(ThemeToken::Error), "#a92d52");
    assert_eq!(dl_hex(ThemeToken::RadianceBorderInteractive), "#768baa");
    assert_eq!(dl_hex(ThemeToken::RadianceOnBrand), "#ffffff");

    let daylight_surfaces = [
        ("canvas", rgb("#F4F7FD")),
        ("surface", rgb("#FFFFFF")),
        ("surfaceMuted", rgb("#E9F0FD")),
    ];
    let text_and_semantic_tokens = [
        ThemeToken::Text,
        ThemeToken::UserMessageText,
        ThemeToken::CustomMessageText,
        ThemeToken::ToolTitle,
        ThemeToken::MdCodeBlock,
        ThemeToken::SyntaxOperator,
        ThemeToken::Muted,
        ThemeToken::Dim,
        ThemeToken::ThinkingText,
        ThemeToken::RadianceTextSecondary,
        ThemeToken::ExecCellMuted,
        ThemeToken::ToolOutput,
        ThemeToken::Accent,
        ThemeToken::RadianceBrand,
        ThemeToken::RadianceSky,
        ThemeToken::RadianceAgent,
        ThemeToken::Success,
        ThemeToken::VerifyPassed,
        ThemeToken::Warning,
        ThemeToken::VerifyPending,
        ThemeToken::StaleBadge,
        ThemeToken::Error,
        ThemeToken::DecisionAccent,
        ThemeToken::ToolDiffAdded,
        ThemeToken::ToolDiffRemoved,
        ThemeToken::MdHeading,
        ThemeToken::MdLink,
        ThemeToken::MdCode,
        ThemeToken::BashMode,
    ];

    for token in text_and_semantic_tokens {
        let fg = dl_rgb(token);
        for (surface_name, bg) in daylight_surfaces {
            let ratio = wcag_ratio_independent(fg, bg);
            assert!(
                (ratio - wcag_contrast(fg, bg)).abs() < 1e-9,
                "wcag_contrast helper matches independent formula"
            );
            assert!(
                ratio >= 4.5,
                "Daylight {token} ({}) on {surface_name}: {ratio:.2}:1 < 4.5:1",
                dl_hex(token)
            );
        }
    }

    // Interactive border >= 3.0:1 across all three Daylight surfaces.
    for (surface_name, bg) in daylight_surfaces {
        let ratio = wcag_ratio_independent(dl_rgb(ThemeToken::RadianceBorderInteractive), bg);
        assert!(
            ratio >= 3.0,
            "Daylight radianceBorderInteractive on {surface_name}: {ratio:.2}:1 < 3.0:1"
        );
    }

    // Daylight special component pairs (>= 4.5:1).
    let daylight_special_pairs = [
        (ThemeToken::RadianceOnBrand, ThemeToken::RadianceBrand),
        (ThemeToken::Text, ThemeToken::SelectedBg),
        (ThemeToken::RadianceBrand, ThemeToken::SelectedBg),
        (ThemeToken::RadianceSky, ThemeToken::ToolPendingBg),
        (ThemeToken::Success, ThemeToken::ToolSuccessBg),
        (ThemeToken::Error, ThemeToken::ToolErrorBg),
        (ThemeToken::Warning, ThemeToken::SearchMatchBg),
        (ThemeToken::SearchMatchText, ThemeToken::SearchMatchBg),
        (ThemeToken::RadianceAgent, ThemeToken::CustomMessageBg),
        (ThemeToken::CustomMessageLabel, ThemeToken::CustomMessageBg),
        (ThemeToken::DecisionAccent, ThemeToken::DecisionBg),
        (ThemeToken::ToolTitle, ThemeToken::ToolPendingBg),
        (ThemeToken::ToolTitle, ThemeToken::ToolSuccessBg),
        (ThemeToken::ToolTitle, ThemeToken::ToolErrorBg),
        (ThemeToken::ToolOutput, ThemeToken::ToolPendingBg),
        (ThemeToken::ToolOutput, ThemeToken::ToolSuccessBg),
        (ThemeToken::ToolOutput, ThemeToken::ToolErrorBg),
        (ThemeToken::UserMessageText, ThemeToken::UserMessageBg),
    ];
    for (fg_tok, bg_tok) in daylight_special_pairs {
        let ratio = wcag_ratio_independent(dl_rgb(fg_tok), dl_rgb(bg_tok));
        assert!(
            ratio >= 4.5,
            "Daylight {fg_tok} on {bg_tok}: {ratio:.2}:1 < 4.5:1"
        );
    }

    // --- Aurora ---
    let aurora = get_theme_by_name("aurora").expect("aurora loads");
    assert_eq!(aurora.appearance(), TerminalColorScheme::Dark);
    let au_colors = aurora.colors();
    let au_hex = |token: ThemeToken| color_to_hex(au_colors[&token]);
    let au_rgb = |token: ThemeToken| color_to_rgb(au_colors[&token]);

    // Exact frozen Aurora palette anchors from TUI_DESIGN_TOKENS.json.
    assert_eq!(au_hex(ThemeToken::RadianceCanvasBg), "#1c2740");
    assert_eq!(au_hex(ThemeToken::RadianceSurfaceBg), "#263650");
    assert_eq!(au_hex(ThemeToken::RadianceSurfaceMutedBg), "#30415f");
    assert_eq!(au_hex(ThemeToken::RadianceBrandTintBg), "#34476b");
    assert_eq!(au_hex(ThemeToken::Border), "#405574");
    assert_eq!(au_hex(ThemeToken::RadianceBorderInteractive), "#7990b3");
    assert_eq!(au_hex(ThemeToken::Text), "#e6eeff");
    assert_eq!(au_hex(ThemeToken::Muted), "#a5b4d0");
    assert_eq!(au_hex(ThemeToken::RadianceTextSecondary), "#a5b4d0");
    assert_eq!(au_hex(ThemeToken::RadianceBrand), "#a5b5ff");
    assert_eq!(au_hex(ThemeToken::RadianceSky), "#91cdff");
    assert_eq!(au_hex(ThemeToken::RadianceAgent), "#c6b0ff");
    assert_eq!(au_hex(ThemeToken::Success), "#76e8cc");
    assert_eq!(au_hex(ThemeToken::Warning), "#f8d894");
    assert_eq!(au_hex(ThemeToken::Error), "#ffafc3");
    assert_eq!(au_hex(ThemeToken::RadianceOnBrand), "#1c2740");

    let aurora_surfaces = [
        ("canvas", rgb("#1C2740")),
        ("surface", rgb("#263650")),
        ("surfaceMuted", rgb("#30415F")),
    ];

    for token in text_and_semantic_tokens {
        let fg = au_rgb(token);
        for (surface_name, bg) in aurora_surfaces {
            let ratio = wcag_ratio_independent(fg, bg);
            assert!(
                ratio >= 4.5,
                "Aurora {token} ({}) on {surface_name}: {ratio:.2}:1 < 4.5:1",
                au_hex(token)
            );
        }
    }

    for (surface_name, bg) in aurora_surfaces {
        let ratio = wcag_ratio_independent(au_rgb(ThemeToken::RadianceBorderInteractive), bg);
        assert!(
            ratio >= 3.0,
            "Aurora radianceBorderInteractive on {surface_name}: {ratio:.2}:1 < 3.0:1"
        );
    }

    for (fg_tok, bg_tok) in daylight_special_pairs {
        let ratio = wcag_ratio_independent(au_rgb(fg_tok), au_rgb(bg_tok));
        assert!(
            ratio >= 4.5,
            "Aurora {fg_tok} on {bg_tok}: {ratio:.2}:1 < 4.5:1"
        );
    }

    reset_theme_state();
}

#[test]
fn system_theme_maps_all_14_radiance_tokens_from_terminal_palette() {
    let _guard = lock();
    let _env = color_environment();
    reset_theme_state();

    let dracula_palette: Vec<RgbColor> = [
        "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
        "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
    ]
    .into_iter()
    .map(rgb)
    .collect();

    // Dark detected terminal palette.
    let dark_input = SystemThemeInput {
        background: Some(rgb("#282a36")),
        foreground: Some(rgb("#f8f8f2")),
        palette: Some(dracula_palette.clone()),
        ..SystemThemeInput::default()
    };
    let dark_generated = generate_system_theme_colors(&dark_input);
    assert_eq!(dark_generated.appearance, Some(TerminalColorScheme::Dark));
    for (token, _, _, _) in EXPECTED_RADIANCE_TOKENS {
        assert!(
            dark_generated.colors.contains_key(&token),
            "system dark missing {token}"
        );
    }
    // Canvas stays terminal default (`""`) so Main Screen background is not painted solid.
    assert_eq!(
        dark_generated.colors.get(&ThemeToken::RadianceCanvasBg),
        Some(&ThemeColorValue::Str(String::new()))
    );

    set_terminal_colors(&TerminalColors {
        foreground: dark_input.foreground,
        background: dark_input.background,
        palette: Some(dracula_palette),
    });
    let dark_system = get_theme_by_name("system").expect("dark system theme");
    assert_eq!(dark_system.colors().len(), 78);
    assert_eq!(
        dark_system.get_bg_ansi(ThemeBg::RadianceCanvasBg),
        "\x1b[49m"
    );
    let dark_on_brand = color_to_rgb(dark_system.color(ThemeToken::RadianceOnBrand).unwrap());
    let dark_brand = color_to_rgb(dark_system.color(ThemeToken::RadianceBrand).unwrap());
    assert!(
        wcag_contrast(dark_on_brand, dark_brand) >= 4.5,
        "system dark onBrand contrast: {:.2}",
        wcag_contrast(dark_on_brand, dark_brand)
    );

    // Light detected terminal palette.
    let light_input = SystemThemeInput {
        background: Some(rgb("#fdf6e3")),
        foreground: Some(rgb("#34435d")),
        ..SystemThemeInput::default()
    };
    set_terminal_colors(&TerminalColors {
        foreground: light_input.foreground,
        background: light_input.background,
        palette: None,
    });
    let light_system = get_theme_by_name("system").expect("light system theme");
    assert_eq!(light_system.appearance(), TerminalColorScheme::Light);
    assert_eq!(light_system.colors().len(), 78);
    let light_on_brand = color_to_rgb(light_system.color(ThemeToken::RadianceOnBrand).unwrap());
    let light_brand = color_to_rgb(light_system.color(ThemeToken::RadianceBrand).unwrap());
    assert!(
        wcag_contrast(light_on_brand, light_brand) >= 4.5,
        "system light onBrand contrast: {:.2}",
        wcag_contrast(light_on_brand, light_brand)
    );

    // Grayscale (pending OSC reply, saturation = 0.0) keeps Radiance foregrounds achromatic.
    let grayscale = generate_system_theme_colors(&SystemThemeInput {
        saturation: Some(0.0),
        ..dark_input
    });
    for token in [
        ThemeToken::RadianceBrand,
        ThemeToken::RadianceSky,
        ThemeToken::RadianceAgent,
        ThemeToken::RadianceGradientStart,
        ThemeToken::RadianceGradientEnd,
    ] {
        let ThemeColorValue::Str(hex) = &grayscale.colors[&token] else {
            panic!("expected hex in grayscale solved mode for {token}");
        };
        let color = parse_color(hex).expect("valid hex");
        assert!(
            color_to_oklch(color).c < 0.005,
            "expected achromatic grayscale for {token}, got {hex}"
        );
    }

    // Unknown terminal background (`background: None`): default terminal bg + SGR 2 dim on secondary.
    set_terminal_colors(&TerminalColors::default());
    let unknown_system = get_theme_by_name("system").expect("fallback system theme");
    assert_eq!(
        unknown_system.get_bg_ansi(ThemeBg::RadianceCanvasBg),
        "\x1b[49m"
    );
    assert_eq!(
        unknown_system.fg(ThemeColor::RadianceTextSecondary, "meta"),
        unknown_system.fg(ThemeColor::Muted, "meta")
    );
    assert!(
        unknown_system
            .bg(ThemeBg::RadianceBrandTintBg, "row")
            .contains("\x1b[7m")
    );
    assert!(
        !unknown_system
            .bg(ThemeBg::RadianceSurfaceBg, "card")
            .contains("\x1b[7m")
    );

    reset_theme_state();
}

#[test]
fn live_theme_switching_and_main_screen_default_background_safety() {
    let _guard = lock();
    let _env = color_environment();
    set_truecolor(true);
    reset_theme_state();

    let notifications = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&notifications);
    on_theme_change(Box::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));

    let sequence = [
        ("daylight", TerminalColorScheme::Light),
        ("aurora", TerminalColorScheme::Dark),
        ("system", TerminalColorScheme::Dark),
        ("dark", TerminalColorScheme::Dark),
        ("light", TerminalColorScheme::Light),
        ("daylight", TerminalColorScheme::Light),
    ];

    for (step, (name, expected_appearance)) in sequence.into_iter().enumerate() {
        let result = set_theme(name, false);
        assert!(result.success, "switch to {name} failed: {result:?}");
        assert_eq!(notifications.load(Ordering::SeqCst), step + 1);
        assert_eq!(current_theme_name().as_deref(), Some(name));
        let active = current_theme().expect("active theme");
        assert_eq!(active.name(), Some(name));
        assert_eq!(active.appearance(), expected_appearance);
        assert_eq!(THEME.appearance().expect("proxy"), expected_appearance);
        assert_eq!(
            is_light_theme(None),
            Ok(expected_appearance == TerminalColorScheme::Light)
        );

        // Foreground styling must never paint a background escape code (respects Main Screen bg).
        let styled_fg = active.fg(ThemeColor::Text, "hello");
        assert!(!styled_fg.contains("\x1b[48;"), "{name}: {styled_fg:?}");
        assert!(styled_fg.ends_with("\x1b[39m"), "{name}: {styled_fg:?}");

        // Background styling on surfaces is strictly span-scoped and resets with SGR 49.
        let styled_bg = active.bg(ThemeBg::RadianceSurfaceBg, "card");
        assert!(styled_bg.ends_with("\x1b[49m"), "{name}: {styled_bg:?}");
    }

    // Automatic light/dark pair supports `daylight/aurora`.
    assert_eq!(
        resolve_theme_setting(Some("daylight/aurora"), TerminalColorScheme::Light),
        Some("daylight".to_string())
    );
    assert_eq!(
        resolve_theme_setting(Some("daylight/aurora"), TerminalColorScheme::Dark),
        Some("aurora".to_string())
    );

    on_theme_change(Box::new(|| {}));
    reset_theme_state();
}

#[test]
fn truecolor_256_ansi16_and_nocolor_degradation_on_daylight_and_aurora() {
    let _guard = lock();
    let _env = color_environment();
    reset_theme_state();

    let truecolor_re = regex::Regex::new(r"^\x1b\[38;2;\d+;\d+;\d+m$").expect("regex");
    let truecolor_bg_re = regex::Regex::new(r"^\x1b\[48;2;\d+;\d+;\d+m$").expect("regex");
    let palette256_re = regex::Regex::new(r"^\x1b\[38;5;\d+m$").expect("regex");
    let palette256_bg_re = regex::Regex::new(r"^\x1b\[48;5;\d+m$").expect("regex");
    let ansi16_re = regex::Regex::new(r"^\x1b\[(?:3[0-7]|9[0-7])m$").expect("regex");
    let ansi16_bg_re = regex::Regex::new(r"^\x1b\[(?:4[0-7]|10[0-7])m$").expect("regex");

    for name in ["daylight", "aurora"] {
        // 1. TrueColor
        {
            let _term = EnvGuard::set("TERM", "xterm-256color");
            let _colorterm = EnvGuard::set("COLORTERM", "truecolor");
            let _no_color = EnvGuard::unset("NO_COLOR");
            let _force = EnvGuard::unset("FORCE_COLOR");
            set_truecolor(true);
            let theme = get_theme_by_name(name).expect("truecolor theme");
            assert_eq!(theme.terminal_color_mode(), TerminalColorMode::Truecolor);
            assert_eq!(theme.radiance_prism_stops(), RADIANCE_PRISM_STOPS);

            let fg = theme.get_fg_ansi(ThemeColor::RadianceBrand);
            let bg = theme.get_bg_ansi(ThemeBg::RadianceSurfaceBg);
            assert!(truecolor_re.is_match(&fg), "{name} truecolor fg: {fg:?}");
            assert!(truecolor_bg_re.is_match(&bg), "{name} truecolor bg: {bg:?}");

            let prism = theme.prism_gradient_fg("ABCD");
            assert!(prism.contains("\x1b[38;2;180;160;244mA"), "{prism:?}");
            assert!(prism.contains("\x1b[38;2;130;157;249mB"), "{prism:?}");
            assert!(prism.contains("\x1b[38;2;115;201;248mC"), "{prism:?}");
            assert!(prism.contains("\x1b[38;2;101;215;192mD"), "{prism:?}");
            assert!(prism.ends_with("\x1b[39m"), "{prism:?}");

            let single = theme.prism_gradient_fg_at(0.0, "★");
            assert_eq!(single, "\x1b[38;2;180;160;244m★\x1b[39m");
        }

        // 2. Palette256
        {
            let _term = EnvGuard::set("TERM", "xterm-256color");
            let _colorterm = EnvGuard::unset("COLORTERM");
            let _no_color = EnvGuard::unset("NO_COLOR");
            let _force = EnvGuard::unset("FORCE_COLOR");
            set_truecolor(false);
            let theme = get_theme_by_name(name).expect("256-color theme");
            assert_eq!(theme.terminal_color_mode(), TerminalColorMode::Palette256);

            let fg = theme.get_fg_ansi(ThemeColor::RadianceBrand);
            let bg = theme.get_bg_ansi(ThemeBg::RadianceSurfaceBg);
            assert!(palette256_re.is_match(&fg), "{name} 256 fg: {fg:?}");
            assert!(palette256_bg_re.is_match(&bg), "{name} 256 bg: {bg:?}");

            let prism = theme.prism_gradient_fg("RADIANCE");
            assert!(prism.contains("\x1b[38;5;"), "{prism:?}");
            assert!(!prism.contains("\x1b[38;2;"), "{prism:?}");
            assert!(prism.ends_with("\x1b[39m"), "{prism:?}");
        }

        // 3. Ansi16
        {
            let _term = EnvGuard::set("TERM", "xterm");
            let _colorterm = EnvGuard::unset("COLORTERM");
            let _no_color = EnvGuard::unset("NO_COLOR");
            let _force = EnvGuard::unset("FORCE_COLOR");
            set_truecolor(false);
            let theme = get_theme_by_name(name).expect("ansi16 theme");
            assert_eq!(theme.terminal_color_mode(), TerminalColorMode::Ansi16);

            let fg = theme.get_fg_ansi(ThemeColor::RadianceBrand);
            let bg = theme.get_bg_ansi(ThemeBg::RadianceSurfaceBg);
            assert!(ansi16_re.is_match(&fg), "{name} ansi16 fg: {fg:?}");
            assert!(ansi16_bg_re.is_match(&bg), "{name} ansi16 bg: {bg:?}");

            let prism = theme.prism_gradient_fg("RADIANCE");
            assert!(!prism.contains("\x1b[38;"), "{prism:?}");
            assert!(prism.contains("\x1b["), "{prism:?}");
            assert!(prism.ends_with("\x1b[39m"), "{prism:?}");
        }

        // 4. NoColor (`NO_COLOR=1` and `TERM=dumb`)
        for (term, no_color) in [("xterm-256color", "1"), ("dumb", "")] {
            let _term = EnvGuard::set("TERM", term);
            let _no_color = EnvGuard::set("NO_COLOR", no_color);
            let _force = EnvGuard::unset("FORCE_COLOR");
            set_truecolor(true);
            let theme = get_theme_by_name(name).expect("no-color theme");
            assert_eq!(theme.terminal_color_mode(), TerminalColorMode::NoColor);

            assert_eq!(theme.fg(ThemeColor::RadianceBrand, "Kiana"), "Kiana");
            assert_eq!(theme.bg(ThemeBg::RadianceCanvasBg, "canvas"), "canvas");
            assert_eq!(theme.bg(ThemeBg::RadianceSurfaceBg, "card"), "card");
            assert_eq!(theme.bg(ThemeBg::RadianceSurfaceMutedBg, "chip"), "chip");
            assert_eq!(
                theme.bg(ThemeBg::RadianceBrandTintBg, "focus"),
                "\x1b[7mfocus\x1b[27m"
            );
            assert_eq!(theme.prism_gradient_fg("KIANA RADIANCE"), "KIANA RADIANCE");
            assert_eq!(theme.prism_gradient_fg_at(0.5, "★"), "★");
        }
    }

    set_truecolor(true);
    reset_theme_state();
}
