use super::*;

fn rgb(hex: &str) -> RgbColor {
    color_to_rgb(crate::parse_color(hex).expect("valid hex"))
}

#[test]
fn wcag_contrast_matches_the_reference_values() {
    assert!((wcag_contrast(rgb("#000000"), rgb("#ffffff")) - 21.0).abs() < 1e-9);
    assert!((wcag_contrast(rgb("#ffffff"), rgb("#ffffff")) - 1.0).abs() < 1e-9);
    // #777777 与白色约 4.48:1（TS 参照实现给出 4.4783…）。
    let contrast = wcag_contrast(rgb("#777777"), rgb("#ffffff"));
    assert!((contrast - 4.478_089).abs() < 1e-3, "{contrast}");
}

#[test]
fn terminal_appearance_prefers_the_reported_foreground_direction() {
    let background = RgbColor {
        r: 118,
        g: 118,
        b: 118,
    };
    assert_eq!(
        terminal_appearance(background, None),
        TerminalColorScheme::Light
    );
    assert_eq!(
        terminal_appearance(
            background,
            Some(RgbColor {
                r: 255,
                g: 255,
                b: 255
            })
        ),
        TerminalColorScheme::Dark
    );
    // 中灰上白字达不到 4.5:1，退回对比度比较。
    let mid_gray = RgbColor {
        r: 128,
        g: 128,
        b: 128,
    };
    assert_eq!(
        terminal_appearance(
            mid_gray,
            Some(RgbColor {
                r: 255,
                g: 255,
                b: 255
            })
        ),
        TerminalColorScheme::Light
    );
}

#[test]
fn solve_order_is_a_depth_first_post_order() {
    let order = solve_order();
    assert_eq!(order.len(), 56);
    // 每个 surface 都在它自己的规则之前被 push；`scrollbarTrack` 在 `scrollbarThumb` 前。
    let track = order.iter().position(|t| *t == ThemeToken::ScrollbarTrack);
    let thumb = order.iter().position(|t| *t == ThemeToken::ScrollbarThumb);
    assert!(track < thumb);
    let background_panels: Vec<usize> = PANELS
        .iter()
        .map(|token| order.iter().position(|t| t == token).expect("panel solved"))
        .collect();
    let text = order
        .iter()
        .position(|t| *t == ThemeToken::Text)
        .expect("text");
    assert!(background_panels.iter().all(|index| *index < text));
    // All 56 legacy tokens participate in the solver.
    for token in &ThemeToken::ALL[..56] {
        assert!(order.contains(token), "{token} missing from SOLVE_ORDER");
    }
}

#[test]
fn indexed_colors_cover_the_legacy_tokens() {
    let generated = generate_system_theme_colors(&SystemThemeInput {
        appearance_hint: Some(TerminalColorScheme::Light),
        ..Default::default()
    });
    assert_eq!(generated.colors.len(), 70);
    assert_eq!(generated.appearance, Some(TerminalColorScheme::Light));
    assert_eq!(
        generated.colors.get(&ThemeToken::Error),
        Some(&ThemeColorValue::Index(1))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::UserMessageBg),
        Some(&ThemeColorValue::Str(String::new()))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::RadianceCanvasBg),
        Some(&ThemeColorValue::Str(String::new()))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::RadianceBrand),
        Some(&ThemeColorValue::Index(4))
    );
    assert_eq!(
        generated.colors.get(&ThemeToken::RadianceGradientEnd),
        Some(&ThemeColorValue::Index(2))
    );
    assert!(generated.dim.contains(&ThemeColor::Muted));
    assert!(!generated.dim.contains(&ThemeColor::Text));
    // 零饱和度：非中性 token 也退回终端默认色。
    let grayscale = generate_system_theme_colors(&SystemThemeInput {
        saturation: Some(0.0),
        ..Default::default()
    });
    assert_eq!(
        grayscale.colors.get(&ThemeToken::Error),
        Some(&ThemeColorValue::Str(String::new()))
    );
    assert_eq!(
        grayscale.colors.get(&ThemeToken::RadianceBrand),
        Some(&ThemeColorValue::Str(String::new()))
    );
    // 调色板长度不是 16 时按“没有调色板”处理。
    let short_palette = generate_system_theme_colors(&SystemThemeInput {
        background: Some(rgb("#1e1e1e")),
        palette: Some(vec![rgb("#000000")]),
        ..Default::default()
    });
    assert!(short_palette.colors.contains_key(&ThemeToken::Accent));
    assert!(
        short_palette
            .colors
            .contains_key(&ThemeToken::RadianceBrand)
    );
    assert_eq!(
        short_palette.colors.get(&ThemeToken::RadianceCanvasBg),
        Some(&ThemeColorValue::Str(String::new()))
    );
}
