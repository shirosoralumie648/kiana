//! Compile color tokens to ANSI sequences and report malformed input.

use super::*;

/// 一个 token 的 ANSI 预计算（`addToken`）。
pub(super) fn add_token(
    token: ThemeToken,
    value: &ThemeColorValue,
    is_background: bool,
    mode: RenderColorMode,
    concrete_colors: &mut IndexMap<ThemeToken, Color>,
    concrete: &mut Vec<Color>,
    defaults: &mut Vec<ThemeToken>,
) -> Result<String, ThemeError> {
    if value.is_empty() {
        defaults.push(token);
        return Ok(mode.default_ansi(is_background).to_owned());
    }
    let color = match value {
        ThemeColorValue::Str(text) => parse_color(text).ok_or_else(|| {
            let reason = invalid_color_reason(text);
            ThemeError::new(format!("colors.{token}: invalid color {text:?}. {reason}"))
        })?,
        ThemeColorValue::Index(index) => indexed_color(*index),
    };
    concrete_colors.insert(token, color);
    // Keep extension colors (cockpit & radiance) and their fallback copies out of the legacy appearance heuristic.
    if !token.is_extension() {
        concrete.push(color);
    }
    Ok(mode.ansi(color, is_background))
}

/// `parseColor()` 失败时的逐字原因（TS 的 `oklchColor`/`okhslColor` 抛出具体文案）。
///
/// `crate::parse_color()` 对非法 OKLCH/OKHSL 只返回 `None`（冻结签名），但 TS 的主题
/// 构造器直接调用 `parseColor()`，作者会看到 `s must be between 0 and 1: 1.5` 之类的
/// 具体原因。这里用同一组正则**重新分类**失败原因（只做文本分类，不复算颜色）。
///
/// 正则与 kiana-tui `colors.rs` 的 `OKLCH_PATTERN`/`OKHSL_PATTERN` 相同（`\s` 用 JS 的 25 个
/// 空白码点；`i` 是 ASCII-only 的旧式语义，逐字母展开大小写类）。
fn invalid_color_reason(text: &str) -> String {
    const NUMBER: &str = r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?";
    const SPACE: &str = r"[\t\n\x{0B}\x{0C}\r \x{00A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
    static OKLCH: LazyLock<regex::Regex> = LazyLock::new(|| {
        let source = format!(
            r"^[oO][kK][lL][cC][hH]\({SPACE}*({NUMBER})(%)?{SPACE}+({NUMBER}){SPACE}+({NUMBER})(?:[dD][eE][gG])?{SPACE}*\)$"
        );
        regex::Regex::new(&source).expect("oklch failure pattern compiles")
    });
    static OKHSL: LazyLock<regex::Regex> = LazyLock::new(|| {
        let source = format!(
            r"^[oO][kK][hH][sS][lL]\({SPACE}*({NUMBER})(?:[dD][eE][gG])?{SPACE}+({NUMBER})(%)?{SPACE}+({NUMBER})(%)?{SPACE}*\)$"
        );
        regex::Regex::new(&source).expect("okhsl failure pattern compiles")
    });

    // `Number.parseFloat()` 在正则已限定的输入上与 Rust 的 `f64` 解析一致（含 1e999 → ∞）。
    let parse = |capture: &str| -> f64 { capture.parse::<f64>().unwrap_or(f64::NAN) };
    let percent = |capture: &regex::Captures<'_>, group: usize| -> f64 {
        if capture.get(group).is_some() {
            100.0
        } else {
            1.0
        }
    };

    if let Some(captures) = OKHSL.captures(text) {
        let hue = parse(&captures[1]);
        let saturation = parse(&captures[2]) / percent(&captures, 3);
        let lightness = parse(&captures[4]) / percent(&captures, 5);
        // TS: requireFinite(h), requireFinite(s), requireFinite(l)，再查 s/l 范围。
        if !hue.is_finite() {
            return "h must be finite".to_string();
        }
        if !saturation.is_finite() {
            return "s must be finite".to_string();
        }
        if !lightness.is_finite() {
            return "l must be finite".to_string();
        }
        if !(0.0..=1.0).contains(&saturation) {
            return format!(
                "s must be between 0 and 1: {}",
                crate::colors::format_number(saturation)
            );
        }
        if !(0.0..=1.0).contains(&lightness) {
            return format!(
                "l must be between 0 and 1: {}",
                crate::colors::format_number(lightness)
            );
        }
        return COLOR_FORMATS.to_string();
    }

    if let Some(captures) = OKLCH.captures(text) {
        let lightness = parse(&captures[1]) / percent(&captures, 2);
        let chroma = parse(&captures[3]);
        let hue = parse(&captures[4]);
        // TS: requireFinite(l), requireFinite(c), requireFinite(h)，再查 l 范围与 c 非负。
        if !lightness.is_finite() {
            return "l must be finite".to_string();
        }
        if !chroma.is_finite() {
            return "c must be finite".to_string();
        }
        if !hue.is_finite() {
            return "h must be finite".to_string();
        }
        if !(0.0..=1.0).contains(&lightness) {
            return format!(
                "l must be between 0 and 1: {}",
                crate::colors::format_number(lightness)
            );
        }
        if chroma < 0.0 {
            return format!(
                "c must not be negative: {}",
                crate::colors::format_number(chroma)
            );
        }
    }

    COLOR_FORMATS.to_string()
}
