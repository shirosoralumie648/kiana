//! 导出 CSS 主题变量与背景色推导。

use indexmap::IndexMap;

use crate::export::ansi_to_html::js_number_to_string;

use super::ExportError;
use super::html::DerivedExportColors;

/// Ordered CSS colors and optional background overrides for HTML export.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportThemeColors {
    /// Theme colors in CSS declaration order.
    pub tokens: IndexMap<String, String>,
    /// Page background override.
    pub page_bg: Option<String>,
    /// Session card background override.
    pub card_bg: Option<String>,
    /// Information panel background override.
    pub info_bg: Option<String>,
}

/// Resolves an optional theme name to colors without involving HTML rendering.
pub type ExportThemeResolver = fn(Option<&str>) -> Result<ExportThemeColors, ExportError>;

/// RGB 通道值（TS 的 `number`；`rgb()` 里可以出现超过 255 的数字）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rgb {
    pub(super) r: f64,
    pub(super) g: f64,
    pub(super) b: f64,
}

/// JS `\s`（`RegExp` 空白字符集合）。
fn is_js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000d}'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// TS `parseColor`：只接受 `#RRGGBB` 与 `rgb(r,g,b)`（允许空白），其余返回 `None`。
///
/// 不支持 alpha、`oklch()` 或命名颜色。
pub(super) fn parse_color(color: &str) -> Option<Rgb> {
    let bytes = color.as_bytes();
    if bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        let r = u8::from_str_radix(&color[1..3], 16).ok()?;
        let g = u8::from_str_radix(&color[3..5], 16).ok()?;
        let b = u8::from_str_radix(&color[5..7], 16).ok()?;
        return Some(Rgb {
            r: f64::from(r),
            g: f64::from(g),
            b: f64::from(b),
        });
    }
    parse_rgb_function(color)
}

/// `^rgb\s*\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\)$` 的手写解析器。
fn parse_rgb_function(color: &str) -> Option<Rgb> {
    let mut rest = color.strip_prefix("rgb")?;
    rest = skip_js_whitespace(rest);
    rest = rest.strip_prefix('(')?;
    rest = skip_js_whitespace(rest);
    let (r, after) = take_digits(rest)?;
    rest = skip_js_whitespace(after);
    rest = rest.strip_prefix(',')?;
    rest = skip_js_whitespace(rest);
    let (g, after) = take_digits(rest)?;
    rest = skip_js_whitespace(after);
    rest = rest.strip_prefix(',')?;
    rest = skip_js_whitespace(rest);
    let (b, after) = take_digits(rest)?;
    rest = skip_js_whitespace(after);
    rest = rest.strip_prefix(')')?;
    if !rest.is_empty() {
        return None;
    }
    Some(Rgb {
        r: parse_digits_as_number(r),
        g: parse_digits_as_number(g),
        b: parse_digits_as_number(b),
    })
}

fn skip_js_whitespace(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

fn take_digits(text: &str) -> Option<(&str, &str)> {
    let length = text
        .char_indices()
        .take_while(|(_, character)| character.is_ascii_digit())
        .count();
    if length == 0 {
        return None;
    }
    // `\d` 是 ASCII，按字节切分安全。
    Some((&text[..length], &text[length..]))
}

/// `Number.parseInt(digits, 10)`：超长数字串按 f64 舍入（可能得到 `inf`）。
fn parse_digits_as_number(digits: &str) -> f64 {
    digits.parse::<f64>().unwrap_or(0.0)
}

/// TS `getLuminance`：相对亮度（0-1，越大越亮）。
fn get_luminance(r: f64, g: f64, b: f64) -> f64 {
    fn to_linear(channel: f64) -> f64 {
        let s = channel / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * to_linear(r) + 0.7152 * to_linear(g) + 0.0722 * to_linear(b)
}

/// TS `adjustBrightness`：解析失败原样返回；否则每通道
/// `min(255, max(0, round(c * factor)))`，输出 `rgb(r, g, b)`（逗号后一个空格）。
pub(super) fn adjust_brightness(color: &str, factor: f64) -> String {
    let Some(parsed) = parse_color(color) else {
        return color.to_string();
    };
    let adjust = |channel: f64| (channel * factor).round().clamp(0.0, 255.0);
    format!(
        "rgb({}, {}, {})",
        js_number_to_string(adjust(parsed.r)),
        js_number_to_string(adjust(parsed.g)),
        js_number_to_string(adjust(parsed.b)),
    )
}

/// TS `deriveExportColors`：从一个底色（通常是 `userMessageBg`）推导导出背景色。
pub(super) fn derive_export_colors(base_color: &str) -> DerivedExportColors {
    let Some(parsed) = parse_color(base_color) else {
        return DerivedExportColors {
            page_bg: "rgb(24, 24, 30)".to_string(),
            card_bg: "rgb(30, 30, 36)".to_string(),
            info_bg: "rgb(60, 55, 40)".to_string(),
        };
    };

    let luminance = get_luminance(parsed.r, parsed.g, parsed.b);
    let is_light = luminance > 0.5;

    if is_light {
        DerivedExportColors {
            page_bg: adjust_brightness(base_color, 0.96),
            card_bg: base_color.to_string(),
            info_bg: format!(
                "rgb({}, {}, {})",
                js_number_to_string((parsed.r + 10.0).min(255.0)),
                js_number_to_string((parsed.g + 5.0).min(255.0)),
                js_number_to_string((parsed.b - 20.0).max(0.0)),
            ),
        }
    } else {
        DerivedExportColors {
            page_bg: adjust_brightness(base_color, 0.7),
            card_bg: adjust_brightness(base_color, 0.85),
            info_bg: format!(
                "rgb({}, {}, {})",
                js_number_to_string((parsed.r + 20.0).min(255.0)),
                js_number_to_string((parsed.g + 15.0).min(255.0)),
                js_number_to_string(parsed.b),
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorComponent {
    Number,
    Percent,
    Angle,
    Missing,
}

fn color_component(value: &str) -> Option<ColorComponent> {
    if value.eq_ignore_ascii_case("none") {
        return Some(ColorComponent::Missing);
    }
    let end = value
        .bytes()
        .take_while(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E')
        })
        .count();
    let (number, unit) = value.split_at(end);
    let mantissa = number.split(['e', 'E']).next()?;
    if mantissa.ends_with('.') || !number.parse::<f64>().ok()?.is_finite() {
        return None;
    }
    match unit {
        "" => Some(ColorComponent::Number),
        "%" => Some(ColorComponent::Percent),
        unit if ["deg", "grad", "rad", "turn"]
            .iter()
            .any(|angle| unit.eq_ignore_ascii_case(angle)) =>
        {
            Some(ColorComponent::Angle)
        }
        _ => None,
    }
}

fn legacy_color(name: &str, arguments: &str) -> bool {
    use ColorComponent::{Angle, Number, Percent};

    let mut components = arguments
        .split(',')
        .map(|component| color_component(component.trim_ascii()));
    let first = components.next().flatten();
    let second = components.next().flatten();
    let third = components.next().flatten();
    let channels = match name {
        "rgb" | "rgba" => matches!(
            (first, second, third),
            (Some(Number), Some(Number), Some(Number))
                | (Some(Percent), Some(Percent), Some(Percent))
        ),
        "hsl" | "hsla" => {
            matches!(first, Some(Number | Angle))
                && second == Some(Percent)
                && third == Some(Percent)
        }
        _ => false,
    };
    channels
        && matches!(components.next(), None | Some(Some(Number | Percent)))
        && components.next().is_none()
}

fn modern_color(name: &str, arguments: &str) -> bool {
    use ColorComponent::{Angle, Missing, Number, Percent};

    let (channels, alpha) = arguments
        .split_once('/')
        .map_or((arguments, None), |(channels, alpha)| {
            (channels, Some(alpha))
        });
    if !alpha.is_none_or(|alpha| {
        matches!(
            color_component(alpha.trim_ascii()),
            Some(Number | Percent | Missing)
        )
    }) {
        return false;
    }
    let hue_index = match name {
        "rgb" | "rgba" => None,
        "hsl" | "hsla" => Some(0),
        "oklch" => Some(2),
        _ => return false,
    };
    let mut components = channels.split_ascii_whitespace();
    (0..3).all(|index| {
        let component = components.next().and_then(color_component);
        if Some(index) == hue_index {
            matches!(component, Some(Number | Angle | Missing))
        } else {
            matches!(component, Some(Number | Percent | Missing))
        }
    }) && components.next().is_none()
}

/// Match complete CSS color literals before placing them inside the HTML style element.
/// Only fixed function names and numeric components with approved units are accepted.
fn css_color(value: &str) -> Option<&str> {
    let value = value.trim_ascii();
    if let Some(hex) = value.strip_prefix('#') {
        return (matches!(hex.len(), 3 | 4 | 6 | 8)
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(value);
    }
    let (name, tail) = value.split_once('(')?;
    let arguments = tail.strip_suffix(')')?;
    let name = name.to_ascii_lowercase();
    let valid = if arguments.contains(',') {
        legacy_color(&name, arguments)
    } else {
        modern_color(&name, arguments)
    };
    valid.then_some(value)
}

/// Resolve the validated token declarations and the backgrounds shared by CSS placeholders.
pub(super) fn export_theme(theme: ExportThemeColors) -> (String, DerivedExportColors) {
    let base = theme
        .tokens
        .get("userMessageBg")
        .and_then(|color| css_color(color))
        .unwrap_or("#343541");
    let foreground = theme
        .tokens
        .get("text")
        .and_then(|color| css_color(color))
        .unwrap_or("#d7dae0");
    let derived = derive_export_colors(base);
    let mut lines: Vec<String> = Vec::with_capacity(theme.tokens.len() + 3);
    for (key, value) in &theme.tokens {
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            continue;
        }
        let fallback = if key.ends_with("Bg") {
            &derived.card_bg
        } else {
            foreground
        };
        let value = css_color(value).unwrap_or(fallback);
        lines.push(format!("--{key}: {value};"));
    }

    let pick = |explicit: Option<String>, fallback: String| {
        explicit
            .as_deref()
            .and_then(css_color)
            .map(str::to_owned)
            .unwrap_or(fallback)
    };
    let backgrounds = DerivedExportColors {
        page_bg: pick(theme.page_bg, derived.page_bg),
        card_bg: pick(theme.card_bg, derived.card_bg),
        info_bg: pick(theme.info_bg, derived.info_bg),
    };
    lines.push(format!("--exportPageBg: {};", backgrounds.page_bg));
    lines.push(format!("--exportCardBg: {};", backgrounds.card_bg));
    lines.push(format!("--exportInfoBg: {};", backgrounds.info_bg));

    (lines.join("\n      "), backgrounds)
}

#[cfg(test)]
mod tests {
    use super::css_color;

    #[test]
    fn allows_only_complete_color_literals() {
        for value in [
            "#123",
            "#1a2B",
            "#112233",
            "#12ABCDEF",
            "rgb(1, 2, 3)",
            "rgba(1%, 2%, 3%, .5)",
            "RGB(1% 5 2e2 / 50%)",
            "hsl(42, 50%, 60%)",
            "hsla(-42deg, 50%, 60%, .25)",
            "hsla(.12TURN 50% 60% / 75%)",
            "oklch(75% +.2 0.1rad / none)",
        ] {
            assert_eq!(css_color(value), Some(value));
        }

        for value in [
            "red;}</style><script>alert(1)</script>",
            "url(https://evil.example)",
            "red",
            "#12345",
            "#12zz",
            "rgb(1 2)",
            "rgba(1%, 2, 3%, .5)",
            "rgb(1 2 3 / )",
            "rgb(1. 2 3)",
            "rgb(1 2 3 4)",
            "rgb(1 2 3 / 4 / 5)",
            "rgb(1 /* unexpected */ 2 3)",
            "rgb(1 2 expression(3))",
            "rgb(1 2 3);@import 'bad'",
            "rgb(1 2 3\\)",
            "rgb(1 2 \"3\")",
            "hsl(1%, 2%, 3%)",
            "oklch(0.5, 0.2, 25)",
            "oklch(80% 0.2 30)</style>",
        ] {
            assert_eq!(css_color(value), None, "{value}");
        }
    }
}
