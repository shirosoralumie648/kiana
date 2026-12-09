//! ASCII 与国际化主机名校验，包括 Punycode 和 Bidi 规则。

use unicode_normalization::UnicodeNormalization;

/// `IsHostname`（IDNA 的 LABEL 校验，不含 Bidi）。
pub(super) fn is_hostname_format(text: &str) -> bool {
    let length = text.encode_utf16().count();
    if length == 0 || length > 253 {
        return false;
    }
    if text.ends_with('.') {
        return false;
    }
    text.split('.').all(is_hostname_label)
}

/// `IsHostname` 的单个标签：长度 1..=63，且是 punycode 标签或 ASCII LDH 标签。
fn is_hostname_label(label: &str) -> bool {
    let length = label.encode_utf16().count();
    if length == 0 || length > 63 {
        return false;
    }
    is_puny_label(label) || is_ascii_label(label)
}

/// `IsAsciiLabel`：不以 `-` 起止、不以 ACE 前缀开头、内容为 `[a-zA-Z0-9-]`。
fn is_ascii_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.is_empty() || bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
        return false;
    }
    // TS: `RE_RULE_NOT_RESERVED_ACE = /^(?!..--)/`。按**UTF-16 码元**比较第 3、4 个字符；
    // 这里用字节比较即可：多字节字符的第 2 个字节不可能是 `-`，且随后的 ASCII LDH 检查
    // 一定会拒绝非 ASCII 标签。绝不按字节切 `&str`（会在字符边界上 panic）。
    if bytes.len() >= 4 && bytes[2] == b'-' && bytes[3] == b'-' {
        return false;
    }
    bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

/// `IsPunyLabel`：`xn--` 前缀 + 可解码 + 解码后含非 ASCII + Unicode 标签规则。
fn is_puny_label(label: &str) -> bool {
    let lowercase = label.to_lowercase();
    if !lowercase.starts_with("xn--") {
        return false;
    }
    let Some(body) = lowercase.get(4..) else {
        return false;
    };
    // TS: `if (body.lastIndexOf("-") === 0) return false`——只有 `-` 本身或
    // `-` 是**最后一个**连字符（即 0 个基础字符）时才畸形。
    if body.rfind('-') == Some(0) {
        return false;
    }
    let Some(decoded) = punycode_decode(body) else {
        return false;
    };
    if decoded.is_ascii() {
        return false;
    }
    is_unicode_label(&decoded)
}

/// RFC 3492 的 punycode 解码。
fn punycode_decode(value: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    const INITIAL_BIAS: u32 = 72;
    const INITIAL_N: u32 = 128;

    fn adapt(mut delta: u32, num_points: u32, first_time: bool) -> u32 {
        delta = if first_time { delta / DAMP } else { delta >> 1 };
        delta += delta / num_points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) >> 1 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + ((BASE - TMIN + 1) * delta) / (delta + SKEW)
    }

    // TS 的字符串按 UTF-16 码元索引：`lastIndexOf('-')`、`charCodeAt(j)`、`slice` 全部是
    // 码元下标。这里统一在 `units`（UTF-16 码元）上操作，绝不混用字节下标。
    let units: Vec<u16> = value.encode_utf16().collect();
    let delim = units.iter().rposition(|unit| *unit == u16::from(b'-'));
    let mut output: Vec<u32> = Vec::new();
    let mut in_index;
    if let Some(delim) = delim {
        if delim > 0 {
            for unit in &units[..delim] {
                if *unit >= 128 {
                    return None;
                }
                output.push(*unit as u32);
            }
        }
        in_index = delim + 1;
    } else {
        in_index = 0;
    }
    let mut n = INITIAL_N;
    let mut i: u32 = 0;
    let mut bias = INITIAL_BIAS;
    while in_index < units.len() {
        let old_i = i;
        let mut w: u32 = 1;
        let mut k = BASE;
        loop {
            let unit = *units.get(in_index)? as u32;
            in_index += 1;
            // TS 的 A-Z 分支被注释掉了（`(no-spec-coverage)`），大写字母因此是非法 digit。
            let digit = match unit {
                0x30..=0x39 => unit - 0x30 + 26,
                0x61..=0x7A => unit - 0x61,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(w)?)?;
            let t = if k <= bias {
                TMIN
            } else if k >= bias + TMAX {
                TMAX
            } else {
                k - bias
            };
            if digit < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k += BASE;
        }
        let length = output.len() as u32 + 1;
        bias = adapt(i - old_i, length, old_i == 0);
        n = n.checked_add(i / length)?;
        i %= length;
        output.insert(i as usize, n);
        i += 1;
    }
    let mut text = String::new();
    for point in output {
        text.push(char::from_u32(point)?);
    }
    Some(text)
}

/// `IsUnicodeLabel`（Bidi 规则见 [`has_right_to_left`]）。
fn is_unicode_label(value: &str) -> bool {
    static NON_ASCII: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let non_ascii =
        NON_ASCII.get_or_init(|| regex::Regex::new(r"[^\x00-\x7F]").expect("non-ascii"));
    // RFC 5890 §2.3.2.1：A-label 不超过 63 个八位组。
    if non_ascii.is_match(value) {
        match punycode_encode(value) {
            Some(encoded) => {
                if encoded.len() + 4 > 63 {
                    return false;
                }
            }
            None => return false,
        }
    }
    if has_right_to_left(value) && !satisfies_bidi_rule(value) {
        return false;
    }
    let chars: Vec<char> = value.chars().collect();
    if chars.is_empty() {
        return false;
    }
    // RFC 5891 §4.2.3.2：不以 `-` 起止，第 3、4 个码点不同时为 `-`。
    if chars[0] == '-' || chars[chars.len() - 1] == '-' {
        return false;
    }
    if chars.len() >= 4 && chars[2] == '-' && chars[3] == '-' {
        return false;
    }
    if is_combining_mark_char(chars[0]) {
        return false;
    }
    let mut has_japanese = false;
    for (index, ch) in chars.iter().enumerate() {
        if is_rfc5892_disallowed(*ch) {
            return false;
        }
        if !is_permitted_category(*ch) {
            return false;
        }
        if is_japanese_script(*ch) {
            has_japanese = true;
        }
        let prev = index
            .checked_sub(1)
            .and_then(|prev| chars.get(prev))
            .copied();
        let next = chars.get(index + 1).copied();
        match *ch {
            // MIDDLE DOT（加泰罗尼亚语）：两侧必须是 `l`。
            '\u{00b7}' => {
                if prev != Some('l') || next != Some('l') {
                    return false;
                }
            }
            // 希腊语 KERAIA：后面必须是希腊字母。
            '\u{0375}' => {
                if next.is_none_or(|next| !is_greek_script(next)) {
                    return false;
                }
            }
            // 希伯来语 GERESH/GERSHAYIM：前面必须是希伯来字母。
            '\u{05f3}' | '\u{05f4}' => {
                if prev.is_none_or(|prev| !is_hebrew_script(prev)) {
                    return false;
                }
            }
            // ZWNJ：前面必须是非 ASCII 的 Virama。
            '\u{200c}' => {
                if prev.is_none_or(|prev| (prev as u32) < 0x0080 && !is_virama(prev)) {
                    return false;
                }
            }
            // ZWJ：前面必须是 Virama。
            '\u{200d}' if prev.is_none_or(|prev| !is_virama(prev)) => {
                return false;
            }
            _ => {}
        }
    }
    // RFC 5892 A.7：出现片假名中点时必须同时出现日文假名/汉字。
    if value.contains('\u{30fb}') && !has_japanese {
        return false;
    }
    true
}

/// RFC 3492 的 punycode 编码（只用于长度检查）。
fn punycode_encode(value: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    const INITIAL_BIAS: u32 = 72;
    const INITIAL_N: u32 = 128;

    fn adapt(mut delta: u32, num_points: u32, first_time: bool) -> u32 {
        delta = if first_time { delta / DAMP } else { delta >> 1 };
        delta += delta / num_points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) >> 1 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + ((BASE - TMIN + 1) * delta) / (delta + SKEW)
    }

    fn encode_digit(digit: u32) -> char {
        // 0..=25 -> a..=z，26..=35 -> 0..=9。
        if digit < 26 {
            char::from(b'a' + digit as u8)
        } else {
            char::from(b'0' + (digit - 26) as u8)
        }
    }

    let input: Vec<u32> = value.chars().map(|ch| ch as u32).collect();
    let mut output = String::new();
    for point in &input {
        if *point < 0x80 {
            output.push(char::from_u32(*point)?);
        }
    }
    let basic = output.len();
    let mut handled = basic;
    if basic > 0 {
        output.push('-');
    }
    let mut n = INITIAL_N;
    let mut delta: u32 = 0;
    let mut bias = INITIAL_BIAS;
    while handled < input.len() {
        let m = input.iter().copied().filter(|point| *point >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled as u32 + 1)?)?;
        n = m;
        for point in &input {
            if *point < n {
                delta = delta.checked_add(1)?;
            }
            if *point == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    output.push(encode_digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                output.push(encode_digit(q));
                bias = adapt(delta, handled as u32 + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(output)
}

fn is_combining_mark_char(ch: char) -> bool {
    let point = ch as u32;
    (0x0300..=0x036F).contains(&point)
        || (0x1AB0..=0x1AFF).contains(&point)
        || (0x1DC0..=0x1DFF).contains(&point)
        || (0xFE20..=0xFE2F).contains(&point)
        || (0x0900..=0x0903).contains(&point)
        || (0x093A..=0x094F).contains(&point)
        || (0x20D0..=0x20F0).contains(&point)
}

fn is_letter(ch: char) -> bool {
    ch.is_alphabetic()
}

fn is_decimal_number(ch: char) -> bool {
    ch.is_numeric() && ch.is_ascii_digit()
}

fn is_greek_script(ch: char) -> bool {
    (0x0370..=0x03FF).contains(&(ch as u32)) || (0x1F00..=0x1FFF).contains(&(ch as u32))
}

fn is_hebrew_script(ch: char) -> bool {
    (0x0590..=0x05FF).contains(&(ch as u32)) || (0xFB1D..=0xFB4F).contains(&(ch as u32))
}

fn is_japanese_script(ch: char) -> bool {
    let point = ch as u32;
    (0x3040..=0x309F).contains(&point)   // Hiragana
        || (0x30A0..=0x30FF).contains(&point) // Katakana
        || (0x4E00..=0x9FFF).contains(&point) // CJK Unified Ideographs
        || (0x3400..=0x4DBF).contains(&point)
        || (0xF900..=0xFAFF).contains(&point)
}

fn is_arabic_letter(ch: char) -> bool {
    let point = ch as u32;
    (0x0600..=0x06FF).contains(&point) || (0x0700..=0x074F).contains(&point)
}

fn is_rfc5892_disallowed(ch: char) -> bool {
    matches!(
        ch,
        '\u{0640}'
            | '\u{07fa}'
            | '\u{302e}'
            | '\u{302f}'
            | '\u{3031}'
            | '\u{3032}'
            | '\u{3033}'
            | '\u{3034}'
            | '\u{3035}'
            | '\u{303b}'
    )
}

fn is_virama(ch: char) -> bool {
    matches!(
        ch,
        '\u{094d}'
            | '\u{09cd}'
            | '\u{0a4d}'
            | '\u{0acd}'
            | '\u{0b4d}'
            | '\u{0bcd}'
            | '\u{0c4d}'
            | '\u{0ccd}'
            | '\u{0d3b}'
            | '\u{0d3c}'
            | '\u{0d4d}'
            | '\u{0dca}'
            | '\u{1b44}'
            | '\u{1baa}'
            | '\u{1bab}'
            | '\u{a9c0}'
            | '\u{11046}'
            | '\u{1107f}'
            | '\u{110b9}'
            | '\u{11133}'
            | '\u{11134}'
            | '\u{111c0}'
            | '\u{11235}'
            | '\u{1134d}'
            | '\u{11442}'
            | '\u{114c2}'
            | '\u{115bf}'
            | '\u{1163f}'
            | '\u{116b6}'
            | '\u{11c3f}'
            | '\u{11d44}'
            | '\u{11d45}'
    )
}

/// `RE_PERMITTED_CATEGORY`：字母 / 欧洲分隔符 / 通用分隔符 / 十进制数字 / 组合记号 /
/// CONTEXTO 例外 / PVALID 例外。
fn is_permitted_category(ch: char) -> bool {
    is_letter(ch)
        || matches!(ch, '-' | '+')
        || matches!(ch, '.' | ',' | ':' | '/')
        || is_decimal_number(ch)
        || is_combining_mark_char(ch)
        || matches!(
            ch,
            '\u{00b7}'
                | '\u{0375}'
                | '\u{05f3}'
                | '\u{05f4}'
                | '\u{200c}'
                | '\u{200d}'
                | '\u{30fb}'
        )
        || matches!(
            ch,
            '\u{00df}' | '\u{03c2}' | '\u{06fd}' | '\u{06fe}' | '\u{0f0b}' | '\u{3007}'
        )
}

/// RFC 5893 的 Bidi 类（只实现 typebox 用到的子集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BidiClass {
    L,
    R,
    Al,
    An,
    En,
    Nsm,
    On,
}

fn bidi_class(ch: char) -> BidiClass {
    if ch.is_ascii_digit() || (0x06F0..=0x06F9).contains(&(ch as u32)) {
        BidiClass::En
    } else if (0x0660..=0x0669).contains(&(ch as u32)) {
        BidiClass::An
    } else if is_combining_mark_char(ch) {
        BidiClass::Nsm
    } else if is_hebrew_script(ch) {
        BidiClass::R
    } else if is_arabic_letter(ch) {
        BidiClass::Al
    } else if is_letter(ch) {
        BidiClass::L
    } else {
        BidiClass::On
    }
}

/// `HasRightToLeftCharacters`。
fn has_right_to_left(value: &str) -> bool {
    value
        .chars()
        .any(|ch| matches!(bidi_class(ch), BidiClass::R | BidiClass::Al | BidiClass::An))
}

/// `SatisfiesBidiRule`。
fn satisfies_bidi_rule(value: &str) -> bool {
    let mut is_rtl = false;
    let mut is_first = true;
    let mut saw_en = false;
    let mut saw_an = false;
    for ch in value.chars() {
        let class = bidi_class(ch);
        if is_first {
            // 首字符必须是 L、R 或 AL。
            if !matches!(class, BidiClass::L | BidiClass::R | BidiClass::Al) {
                return false;
            }
            is_rtl = matches!(class, BidiClass::R | BidiClass::Al);
            is_first = false;
        }
        // 只允许该方向允许的类。
        let allowed = if is_rtl {
            matches!(
                class,
                BidiClass::R
                    | BidiClass::Al
                    | BidiClass::An
                    | BidiClass::En
                    | BidiClass::Nsm
                    | BidiClass::On
            )
        } else {
            matches!(
                class,
                BidiClass::L | BidiClass::En | BidiClass::Nsm | BidiClass::On
            )
        };
        if !allowed {
            return false;
        }
        match class {
            BidiClass::En => saw_en = true,
            BidiClass::An => saw_an = true,
            _ => {}
        }
    }
    !(is_rtl && saw_en && saw_an)
}

/// `IsIdnHostname`（`NormalizeHostname` + 标签校验 + Bidi 规则）。
pub(super) fn is_idn_hostname_format(text: &str) -> bool {
    if text.is_empty() || text.contains(' ') {
        return false;
    }
    let normalized = normalize_idn_hostname(text);
    // TS 的 `.length` 是 UTF-16 码元数。
    if normalized.encode_utf16().count() > 253 {
        return false;
    }
    let labels: Vec<&str> = normalized.split('.').collect();
    let has_bidi = labels.iter().any(|label| has_right_to_left(label));
    labels
        .iter()
        .all(|label| is_idn_label(label) && (!has_bidi || satisfies_bidi_rule(label)))
}

/// TS `NormalizeHostname`：全角映射 → NFC → 去掉 ignored 码点 → 全角句点映射为 `.`。
fn normalize_idn_hostname(text: &str) -> String {
    let fullwidth_mapped: String = text
        .chars()
        .map(|ch| {
            let point = ch as u32;
            // RE_FULLWIDTH_MAPPING：U+FF01..U+FF5E 映射回半角。
            if (0xFF01..=0xFF5E).contains(&point) {
                char::from_u32(point - 0xFEE0).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect();
    let normalized: String = fullwidth_mapped.nfc().collect();
    normalized
        .chars()
        .filter(|ch| {
            // RE_IGNORED_MAPPING
            !matches!(
                ch,
                '\u{00ad}'
                    | '\u{034f}'
                    | '\u{180b}'..='\u{180d}'
                    | '\u{200b}'
                    | '\u{fe00}'..='\u{fe0f}'
                    | '\u{e0100}'..='\u{e01ef}'
            )
        })
        .map(|ch| {
            // RE_FULL_STOP_MAPPING
            if matches!(ch, '\u{3002}' | '\u{ff0e}' | '\u{ff61}') {
                '.'
            } else {
                ch
            }
        })
        .collect()
}

/// `IsIdnHostname` 的单个标签：punycode 标签或 Unicode 标签。
fn is_idn_label(label: &str) -> bool {
    let length = label.encode_utf16().count();
    if length == 0 || length > 63 {
        return false;
    }
    is_puny_label(label) || is_unicode_label(label)
}
