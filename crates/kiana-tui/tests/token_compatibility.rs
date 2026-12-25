use crate::theme_common;

use kiana_json::{parse, stringify};
use kiana_tui::TerminalColorScheme;
use kiana_tui::theme::{
    DARK_JSON, LIGHT_JSON, Slot, THEME_TOKENS, Theme, ThemeBg, ThemeColor, ThemeToken,
    current_theme, get_theme_by_name, load_theme_from_path, set_theme, validate_theme_json,
};

const LEGACY_NAMES: [&str; 56] = [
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

const COCKPIT_FALLBACKS: [(ThemeToken, Slot, ThemeToken); 8] = [
    (
        ThemeToken::IslandBg,
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::PulseBg,
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::DecisionAccent,
        Slot::Foreground,
        ThemeToken::Accent,
    ),
    (
        ThemeToken::DecisionBg,
        Slot::Background,
        ThemeToken::SelectedBg,
    ),
    (
        ThemeToken::ExecCellMuted,
        Slot::Foreground,
        ThemeToken::Muted,
    ),
    (
        ThemeToken::VerifyPassed,
        Slot::Foreground,
        ThemeToken::Success,
    ),
    (
        ThemeToken::VerifyPending,
        Slot::Foreground,
        ThemeToken::Warning,
    ),
    (
        ThemeToken::StaleBadge,
        Slot::Foreground,
        ThemeToken::Warning,
    ),
];

#[test]
fn cockpit_tokens_follow_the_frozen_vocabulary_and_use_required_same_slot_fallbacks() {
    let legacy_len = LEGACY_NAMES.len();
    assert_eq!(
        ThemeToken::ALL[..legacy_len],
        LEGACY_NAMES.map(|name| {
            ThemeToken::from_str(name).expect("the legacy token is still recognized")
        })
    );
    let cockpit_tokens = COCKPIT_FALLBACKS.map(|(token, _, _)| token);
    assert_eq!(
        ThemeToken::ALL[legacy_len..legacy_len + cockpit_tokens.len()],
        cockpit_tokens
    );
    assert_eq!(
        cockpit_tokens.map(ThemeToken::as_str),
        [
            "islandBg",
            "pulseBg",
            "decisionAccent",
            "decisionBg",
            "execCellMuted",
            "verifyPassed",
            "verifyPending",
            "staleBadge"
        ]
    );
    for (offset, (token, slot, fallback)) in COCKPIT_FALLBACKS.into_iter().enumerate() {
        let descriptor = THEME_TOKENS[legacy_len + offset];
        assert_eq!(descriptor.slot, slot);
        assert_eq!(descriptor.fallback, Some(fallback));
        assert_eq!(fallback.slot(), slot);
        assert!(THEME_TOKENS[fallback as usize].fallback.is_none());
        assert_eq!(
            ThemeColor::from_token(token).is_some(),
            slot == Slot::Foreground
        );
        assert_eq!(
            ThemeBg::from_token(token).is_some(),
            slot == Slot::Background
        );
    }
}

fn assert_cockpit_fallbacks(theme: &Theme) {
    for (token, _, fallback) in COCKPIT_FALLBACKS {
        assert!(
            theme.color(fallback).is_some(),
            "missing fallback {fallback}"
        );
        assert_eq!(theme.color(token), theme.color(fallback), "{token}");
    }
}

#[test]
fn loads_legacy_custom_themes_and_honors_explicit_cockpit_overrides() {
    let _guard = theme_common::lock();
    let temp = tempfile::tempdir().expect("temporary agent directory");
    let _agent_dir = theme_common::EnvGuard::set("KIANA_CODING_AGENT_DIR", temp.path());
    let theme_dir = temp.path().join("themes");
    std::fs::create_dir(&theme_dir).expect("custom theme directory");
    theme_common::reset_theme_state();

    let system = get_theme_by_name("system").expect("system theme");
    assert_cockpit_fallbacks(&system);
    assert_eq!(
        system.fg(ThemeColor::ExecCellMuted, "summary"),
        system.fg(ThemeColor::Muted, "summary")
    );
    for (name, content) in [("legacy-dark", DARK_JSON), ("legacy-light", LIGHT_JSON)] {
        let mut document = parse(content).expect("legacy theme parses");
        document["name"] = serde_json::json!(name);
        for (token, _, _) in COCKPIT_FALLBACKS {
            assert!(document["colors"].get(token.as_str()).is_none());
        }
        validate_theme_json(name, &document).expect("legacy theme passes strict validation");
        let filename = format!("{name}.json");
        theme_common::write_theme_file(&theme_dir, &filename, &stringify(&document));

        let result = set_theme(name, false);
        assert!(result.success, "{result:?}");
        assert_cockpit_fallbacks(&current_theme().expect("legacy custom theme"));
    }

    let name = "legacy-with-overrides";
    let mut document = parse(DARK_JSON).expect("legacy theme parses");
    document["name"] = serde_json::json!(name);
    document["vars"]["cockpitColor"] = serde_json::json!("#123456");
    for (token, _, _) in COCKPIT_FALLBACKS {
        document["colors"][token.as_str()] = serde_json::json!("cockpitColor");
    }
    validate_theme_json(name, &document).expect("the schema accepts every cockpit key");
    theme_common::write_theme_file(
        &theme_dir,
        "legacy-with-overrides.json",
        &stringify(&document),
    );
    theme_common::install_default_validator();
    let result = set_theme(name, false);
    assert!(result.success, "{result:?}");
    let theme = current_theme().expect("custom theme with overrides");
    for (token, _, _) in COCKPIT_FALLBACKS {
        let color = theme.color(token).expect("explicit color resolved");
        assert_eq!(kiana_tui::color_to_hex(color), "#123456", "{token}");
    }
    theme_common::reset_theme_state();
}

#[test]
fn cockpit_fallbacks_do_not_change_legacy_appearance_inference() {
    let _guard = theme_common::lock();
    let temp = tempfile::tempdir().expect("temporary theme directory");
    let mut document = parse(DARK_JSON).expect("legacy theme parses");
    document
        .as_object_mut()
        .expect("theme object")
        .remove("appearance");
    let colors = document["colors"].as_object_mut().expect("theme colors");
    for (name, value) in colors {
        let token = ThemeToken::from_str(name).expect("legacy token");
        *value = serde_json::json!(match token {
            ThemeToken::SelectedBg => "#ffffff",
            token if token.is_background() => "#777777",
            _ => "#a0a0a0",
        });
    }
    let path = theme_common::write_theme_file(temp.path(), "inferred.json", &stringify(&document));
    let theme = load_theme_from_path(&path, None).expect("theme without a declared appearance");
    assert_eq!(theme.appearance(), TerminalColorScheme::Dark);
    assert_cockpit_fallbacks(&theme);
}
