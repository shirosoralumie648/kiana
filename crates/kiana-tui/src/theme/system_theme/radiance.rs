//! Derive Radiance colors from the system palette.

use super::*;

/// Maps the 14 Radiance tokens cleanly from the solved terminal palette without disturbing
/// the 56-token legacy solver or forcing a solid full-screen canvas repaint.
pub(super) fn insert_system_radiance_tokens(
    result: &mut IndexMap<ThemeToken, ThemeColorValue>,
    solved: &HashMap<Option<ThemeToken>, RgbColor>,
    background: RgbColor,
) {
    let copy_token = |source: ThemeToken, map: &IndexMap<ThemeToken, ThemeColorValue>| {
        map.get(&source)
            .cloned()
            .unwrap_or_else(|| ThemeColorValue::Str(String::new()))
    };

    let surface_bg = copy_token(ThemeToken::ToolPendingBg, result);
    let surface_muted_bg = copy_token(ThemeToken::UserMessageBg, result);
    let brand_tint_bg = copy_token(ThemeToken::SelectedBg, result);
    let brand = copy_token(ThemeToken::MdLink, result);
    let sky = copy_token(ThemeToken::SyntaxVariable, result);
    let agent = copy_token(ThemeToken::Accent, result);
    let secondary = copy_token(ThemeToken::Muted, result);
    let border_interactive = copy_token(ThemeToken::BorderAccent, result);
    let gradient_start = copy_token(ThemeToken::Accent, result);
    let gradient_mid1 = copy_token(ThemeToken::MdLink, result);
    let gradient_mid2 = copy_token(ThemeToken::SyntaxVariable, result);
    let gradient_end = copy_token(ThemeToken::Success, result);

    let brand_rgb = solved
        .get(&Some(ThemeToken::MdLink))
        .or_else(|| solved.get(&Some(ThemeToken::Accent)))
        .copied();
    let on_brand = match brand_rgb {
        Some(brand_color) => {
            let white = RgbColor {
                r: 255,
                g: 255,
                b: 255,
            };
            let black = RgbColor { r: 0, g: 0, b: 0 };
            let chosen = if wcag_contrast(background, brand_color) >= TEXT_MINIMUM_WCAG_CONTRAST {
                background
            } else if wcag_contrast(white, brand_color) >= wcag_contrast(black, brand_color) {
                white
            } else {
                black
            };
            ThemeColorValue::Str(hex_of(chosen))
        }
        None => ThemeColorValue::Str(String::new()),
    };

    // Keep the viewport canvas bound to the terminal's native background (`""` -> SGR 49).
    result.insert(
        ThemeToken::RadianceCanvasBg,
        ThemeColorValue::Str(String::new()),
    );
    result.insert(ThemeToken::RadianceSurfaceBg, surface_bg);
    result.insert(ThemeToken::RadianceSurfaceMutedBg, surface_muted_bg);
    result.insert(ThemeToken::RadianceBrandTintBg, brand_tint_bg);
    result.insert(ThemeToken::RadianceBrand, brand);
    result.insert(ThemeToken::RadianceSky, sky);
    result.insert(ThemeToken::RadianceAgent, agent);
    result.insert(ThemeToken::RadianceTextSecondary, secondary);
    result.insert(ThemeToken::RadianceBorderInteractive, border_interactive);
    result.insert(ThemeToken::RadianceOnBrand, on_brand);
    result.insert(ThemeToken::RadianceGradientStart, gradient_start);
    result.insert(ThemeToken::RadianceGradientMid1, gradient_mid1);
    result.insert(ThemeToken::RadianceGradientMid2, gradient_mid2);
    result.insert(ThemeToken::RadianceGradientEnd, gradient_end);
}
