use super::*;

#[test]
fn descriptors_follow_the_token_declaration_order() {
    assert_eq!(THEME_TOKENS.len(), ThemeToken::ALL.len());
    assert_eq!(THEME_COLOR_NAMES.len(), 78);
    for (index, token) in ThemeToken::ALL.iter().enumerate() {
        let descriptor = THEME_TOKENS[index];
        assert_eq!(descriptor.slot, token.slot(), "slot of {token}");
        assert_eq!(THEME_COLOR_NAMES[index], token.as_str());
        assert_eq!(ThemeToken::from_str(token.as_str()), Some(*token));
        assert_eq!(token.is_cockpit(), (56..64).contains(&index), "{token}");
        assert_eq!(token.is_radiance(), (64..78).contains(&index), "{token}");
        assert_eq!(token.is_extension(), index >= 56, "{token}");
    }
}

#[test]
fn fallbacks_are_known_and_in_the_same_slot() {
    // TS: `defineThemeTokens()` —— 同样的两条不变量，同样的错误文案。
    for (index, (token, descriptor)) in ThemeToken::ALL.iter().zip(THEME_TOKENS.iter()).enumerate()
    {
        let Some(fallback) = descriptor.fallback else {
            assert!(index < 56, "extension token {token} must have a fallback");
            continue;
        };
        assert!(
            ThemeToken::ALL.contains(&fallback),
            "Theme token {token} has unknown fallback {fallback}"
        );
        assert_eq!(
            fallback.slot(),
            descriptor.slot,
            "Theme token {token} has fallback {fallback} in a different color slot"
        );
        if index >= 56 {
            assert!(
                (fallback as usize) < 56,
                "extension token {token} fallback {fallback} must lie in 0..56"
            );
            assert!(
                THEME_TOKENS[fallback as usize].fallback.is_none(),
                "extension token {token} fallback {fallback} must be required"
            );
        }
    }
    let optional: Vec<&str> = ThemeToken::ALL
        .iter()
        .zip(THEME_TOKENS.iter())
        .take(56)
        .filter(|(_, descriptor)| descriptor.fallback.is_some())
        .map(|(token, _)| token.as_str())
        .collect();
    assert_eq!(
        optional,
        vec![
            "scrollbarTrack",
            "scrollbarThumb",
            "searchMatchBg",
            "searchMatchText",
            "thinkingMax"
        ]
    );
}

#[test]
fn theme_color_and_bg_partition_every_token() {
    assert_eq!(ThemeColor::ALL.len(), 64);
    assert_eq!(ThemeBg::ALL.len(), 14);
    assert_eq!(ThemeColor::ALL.len() + ThemeBg::ALL.len(), 78);
    for token in ThemeToken::ALL {
        match token.slot() {
            Slot::Foreground => {
                let color = ThemeColor::from_token(token).expect("foreground token");
                assert_eq!(color.token(), token);
                assert_eq!(color.as_str(), token.as_str());
                assert_eq!(ThemeBg::from_token(token), None);
            }
            Slot::Background => {
                let bg = ThemeBg::from_token(token).expect("background token");
                assert_eq!(bg.token(), token);
                assert_eq!(bg.as_str(), token.as_str());
                assert_eq!(ThemeColor::from_token(token), None);
            }
        }
    }
    // Names in the wrong slot are rejected.
    assert_eq!(ThemeColor::from_str("userMessageBg"), None);
    assert_eq!(ThemeBg::from_str("accent"), None);
    assert_eq!(ThemeColor::from_str("notAToken"), None);
}
