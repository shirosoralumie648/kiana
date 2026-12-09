//! ANSI style state, colors, and CSS declarations.

/// 标准 ANSI 调色板（0-15）。
///
/// 0-7 是常规色、8-15 是亮色；30-37 与 40-47 映射到 0-7，90-97 与 100-107 映射到
/// 8-15。十六进制字母大小写会进入导出产物，不要改成大写。
const ANSI_COLORS: [&str; 16] = [
    "#000000", // 0: black
    "#800000", // 1: red
    "#008000", // 2: green
    "#808000", // 3: yellow
    "#000080", // 4: blue
    "#800080", // 5: magenta
    "#008080", // 6: cyan
    "#c0c0c0", // 7: white
    "#808080", // 8: bright black
    "#ff0000", // 9: bright red
    "#00ff00", // 10: bright green
    "#ffff00", // 11: bright yellow
    "#0000ff", // 12: bright blue
    "#ff00ff", // 13: bright magenta
    "#00ffff", // 14: bright cyan
    "#ffffff", // 15: bright white
];

/// 当前文本样式。
#[derive(Debug, Clone, Default)]
pub(super) struct TextStyle {
    fg: Option<String>,
    bg: Option<String>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
}

impl TextStyle {
    pub(super) fn has_style(&self) -> bool {
        self.fg.is_some()
            || self.bg.is_some()
            || self.bold
            || self.dim
            || self.italic
            || self.underline
    }

    /// TS `styleToInlineCSS`：固定顺序、`;` 连接（无空格）。
    ///
    /// 属性顺序与分隔符都属于导出产物的一部分（测试逐字节比对），不要重排；
    /// `;` 之后也没有空格。
    pub(super) fn to_inline_css(&self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(6);
        if let Some(fg) = &self.fg {
            parts.push(format!("color:{fg}"));
        }
        if let Some(bg) = &self.bg {
            parts.push(format!("background-color:{bg}"));
        }
        if self.bold {
            parts.push("font-weight:bold".to_string());
        }
        if self.dim {
            parts.push("opacity:0.6".to_string());
        }
        if self.italic {
            parts.push("font-style:italic".to_string());
        }
        if self.underline {
            parts.push("text-decoration:underline".to_string());
        }
        parts.join(";")
    }

    fn reset(&mut self) {
        self.fg = None;
        self.bg = None;
        self.bold = false;
        self.dim = false;
        self.italic = false;
        self.underline = false;
    }
}

/// 把非负整数值格式化成 JS `String(value)` 的十进制文本。
///
/// 只服务于 ANSI 参数（`parseInt` 的结果）与主题颜色通道（`Math.round`/`Math.min`
/// 的结果）：负零、`NaN`、`Infinity` 与 `>= 1e21` 的指数写法按 ECMAScript
/// `Number::toString` 处理。
///
/// 两类调用点的输入都是**非负数值**：ANSI 参数只由十进制数字组成（可能大到
/// `>= 1e21`），主题通道是 `Math.round`/`min`/`max` 计算出的整数。因此不必覆盖 JS
/// 对 `1e-7` 这类小数使用的指数写法。使用 `Display` 而非 `Debug` 也是为了对齐：
/// 整数值输出 `5` 而不是 `5.0`，与 JS `String(5)` 相同。
pub(crate) fn js_number_to_string(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if value >= 1e21 {
        // Rust 的 `{:e}` 输出形如 `1.5e21`；JS 要求 `1.5e+21`。
        let formatted = format!("{value:e}");
        let (mantissa, exponent) = match formatted.split_once('e') {
            Some(parts) => parts,
            None => return formatted,
        };
        return format!("{mantissa}e+{exponent}");
    }
    format!("{value}")
}

/// 把非负整数 `f64` 格式化成小写十六进制（JS `Number.prototype.toString(16)`）。
///
/// `padStart(2, "0")` 只补零、从不截断，因此 256 色索引 999 的灰度 7678 输出 `1dfe`。
///
/// 只接受**整数值**：JS 的 `toString(16)` 对小数会产出小数位，而这里的 `{:x}` 与
/// 位运算只处理整数部分；当前调用点（256 色索引与灰度的整数运算）保证输入是整数。
/// `>= 2^53` 的值统一走位布局分支：按 IEEE-754 的尾数与指数展开，避免依赖 `as u64`
/// 对超出 `u64` 范围的值发生的饱和。
fn integral_to_hex(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    if value == 0.0 {
        return "0".to_string();
    }
    // 实际 256 色路径上的值都远小于 2^53；更大的整数用 f64 的精确位布局展开。
    if value < 9_007_199_254_740_992.0 {
        return format!("{:x}", value as u64);
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023;
    let mantissa = (bits & ((1_u64 << 52) - 1)) | (1_u64 << 52);
    let shift = exponent - 52;
    if shift < 0 {
        // 值仍然是整数且 < 2^53 的情形已被上面的分支覆盖。
        return format!("{:x}", value as u64);
    }
    let remainder = (shift % 4) as u32;
    let high = mantissa << remainder;
    let mut hex = format!("{high:x}");
    for _ in 0..(shift / 4) {
        hex.push('0');
    }
    hex
}

/// 左侧补零到至少 `width` 个字符（JS `padStart`，不截断）。
fn pad_start_zero(text: &str, width: usize) -> String {
    if text.len() >= width {
        return text.to_string();
    }
    let mut padded = String::with_capacity(width);
    for _ in 0..(width - text.len()) {
        padded.push('0');
    }
    padded.push_str(text);
    padded
}

/// TS `color256ToHex`：256 色索引 → 十六进制颜色。
///
/// 三段映射：0-15 固定调色板；16-231 是 6×6×6 颜色立方（每通道 `0` 或
/// `55 + 40*n`）；232-255 是 24 档灰度 `8 + 10*(index-232)`。`>= 256` 的索引
/// （例如 `38;5;999`）仍走灰度公式，`padStart` 不截断，会输出 4 位十六进制。
///
/// `index` 来自 `parse_sgr_params`，只可能是非负值（十进制数字串的解析结果）；
/// `get(...).unwrap_or("#000000")` 是无法到达的防御性分支。
fn color256_to_hex(index: f64) -> String {
    // 标准颜色（0-15）。
    if index < 16.0 {
        let slot = index as usize;
        return ANSI_COLORS.get(slot).unwrap_or(&"#000000").to_string();
    }
    // 颜色立方（16-231）：6x6x6 = 216 色。
    if index < 232.0 {
        let cube_index = index - 16.0;
        let r = (cube_index / 36.0).floor();
        let g = ((cube_index % 36.0) / 6.0).floor();
        let b = cube_index % 6.0;
        let to_component = |n: f64| if n == 0.0 { 0.0 } else { 55.0 + n * 40.0 };
        let to_hex = |n: f64| pad_start_zero(&integral_to_hex(to_component(n)), 2);
        return format!("#{}{}{}", to_hex(r), to_hex(g), to_hex(b));
    }
    // 灰度（232-255）：24 档。
    let gray = 8.0 + (index - 232.0) * 10.0;
    let gray_hex = pad_start_zero(&integral_to_hex(gray), 2);
    format!("#{gray_hex}{gray_hex}{gray_hex}")
}

/// TS `applySgrCode`：把一组 SGR 参数应用到样式上。
///
/// 按索引顺序消费参数：`38`/`48` 的扩展色会额外吃掉 2 个（`;5;N`）或 4 个
/// （`;2;R;G;B`）参数（循环末尾还会再 `i += 1`）。若后续参数不足或选择子不是 5/2，
/// 则**不改变样式**且只前进 1，剩余参数继续按独立 code 解释。
///
/// 颜色映射：前景 30-37 → 调色板 0-7、90-97 → 8-15；背景 40-47 → 0-7、
/// 100-107 → 8-15。`0` 重置全部；`1`/`2`/`3`/`4` 分别置 bold/dim/italic/underline；
/// `22` 同时清除 bold 与 dim；`23`/`24` 分别清除 italic/underline；`39`/`49` 分别只清除
/// 前景/背景；其余 code 忽略。
///
/// 参数用 `f64` 是为了保留 TS 的 number 语义；进入调色板分支前都先做区间检查，
/// `as usize` 的转换因此不会溢出。
pub(super) fn apply_sgr_code(params: &[f64], style: &mut TextStyle) {
    let mut i = 0;
    while i < params.len() {
        let code = params[i];

        if code == 0.0 {
            style.reset();
        } else if code == 1.0 {
            style.bold = true;
        } else if code == 2.0 {
            style.dim = true;
        } else if code == 3.0 {
            style.italic = true;
        } else if code == 4.0 {
            style.underline = true;
        } else if code == 22.0 {
            style.bold = false;
            style.dim = false;
        } else if code == 23.0 {
            style.italic = false;
        } else if code == 24.0 {
            style.underline = false;
        } else if (30.0..=37.0).contains(&code) {
            style.fg = Some(ANSI_COLORS[(code - 30.0) as usize].to_string());
        } else if code == 38.0 {
            // 扩展前景色：38;5;N 或 38;2;R;G;B；参数不足时不改变样式且只前进 1。
            if params.get(i + 1) == Some(&5.0) && params.len() > i + 2 {
                style.fg = Some(color256_to_hex(params[i + 2]));
                i += 2;
            } else if params.get(i + 1) == Some(&2.0) && params.len() > i + 4 {
                let r = js_number_to_string(params[i + 2]);
                let g = js_number_to_string(params[i + 3]);
                let b = js_number_to_string(params[i + 4]);
                style.fg = Some(format!("rgb({r},{g},{b})"));
                i += 4;
            }
        } else if code == 39.0 {
            style.fg = None;
        } else if (40.0..=47.0).contains(&code) {
            style.bg = Some(ANSI_COLORS[(code - 40.0) as usize].to_string());
        } else if code == 48.0 {
            // 扩展背景色，规则与 38 相同。
            if params.get(i + 1) == Some(&5.0) && params.len() > i + 2 {
                style.bg = Some(color256_to_hex(params[i + 2]));
                i += 2;
            } else if params.get(i + 1) == Some(&2.0) && params.len() > i + 4 {
                let r = js_number_to_string(params[i + 2]);
                let g = js_number_to_string(params[i + 3]);
                let b = js_number_to_string(params[i + 4]);
                style.bg = Some(format!("rgb({r},{g},{b})"));
                i += 4;
            }
        } else if code == 49.0 {
            style.bg = None;
        } else if (90.0..=97.0).contains(&code) {
            style.fg = Some(ANSI_COLORS[(code - 90.0 + 8.0) as usize].to_string());
        } else if (100.0..=107.0).contains(&code) {
            style.bg = Some(ANSI_COLORS[(code - 100.0 + 8.0) as usize].to_string());
        }
        // 其余 code 忽略。

        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::color256_to_hex;

    #[test]
    fn color256_matches_verified_vectors() {
        assert_eq!(color256_to_hex(0.0), "#000000");
        assert_eq!(color256_to_hex(196.0), "#ff0000");
        assert_eq!(color256_to_hex(255.0), "#eeeeee");
        assert_eq!(color256_to_hex(999.0), "#1dfe1dfe1dfe");
    }
}
