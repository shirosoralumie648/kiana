use super::is_kitty_protocol_active;
use super::key_id::*;
use super::kitty::*;
use super::legacy::{is_windows_terminal_session, legacy_sequence_key_id};
use super::matching::parse_modify_other_keys_sequence;

/// 把键名与修饰符位格式化成规范键标识符；遇到不支持的修饰位返回 `None`。
///
/// 输出顺序固定为 shift、ctrl、alt、super（`format_parsed_key` 依赖它保证
/// [`parse_key`] 的确定性输出）。锁定位先被屏蔽；hyper/meta 等其余位（本实现没有对应
/// 语义）会让整个标识符无法表示，因此返回 `None` 而不是静默丢弃。
fn format_key_name_with_modifiers(key_name: &str, modifier: u32) -> Option<String> {
    let mut mods: Vec<&'static str> = Vec::new();
    let effective_mod = modifier & !LOCK_MASK;
    let supported_modifier_mask = MODIFIER_SHIFT | MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_SUPER;
    if (effective_mod & !supported_modifier_mask) != 0 {
        return None;
    }
    if effective_mod & MODIFIER_SHIFT != 0 {
        mods.push("shift");
    }
    if effective_mod & MODIFIER_CTRL != 0 {
        mods.push("ctrl");
    }
    if effective_mod & MODIFIER_ALT != 0 {
        mods.push("alt");
    }
    if effective_mod & MODIFIER_SUPER != 0 {
        mods.push("super");
    }
    if mods.is_empty() {
        Some(key_name.to_string())
    } else {
        Some(format!("{}+{}", mods.join("+"), key_name))
    }
}

/// 把解析出的码点与修饰符格式化成键标识符；无法表示时返回 `None`。
///
/// 步骤：
/// 1. 折叠小键盘功能码点，并把 Shift 上报的大写拉丁字母折成小写；
/// 2. 若码点不是拉丁字母/数字/已知符号，优先采用终端上报的 base layout key；
/// 3. 把特殊码点映射成 `escape` / `enter` / `pageUp` 等规范名字，普通字母数字符号转成
///    单字符；
/// 4. 交给 `format_key_name_with_modifiers` 按固定顺序拼接修饰符。
///
/// 与 `matches_kitty_sequence` 的差异：这里把数字也视为权威码点，不做 base layout 回退。
/// 无法识别的码点（例如码点 0）或含不支持的修饰位（例如 hyper）都会返回 `None`，
/// 宁可解析失败也不猜。
fn format_parsed_key(
    codepoint: i32,
    modifier: u32,
    base_layout_key: Option<i32>,
) -> Option<String> {
    let normalized_codepoint = normalize_kitty_functional_codepoint(codepoint);
    let identity_codepoint =
        normalize_shifted_letter_identity_codepoint(normalized_codepoint, modifier);

    // 只有当码点不是已识别的拉丁字母（a-z）、数字（0-9）或符号时才用 base layout key。
    // 这些情况下码点是权威的，与物理键位无关。
    // 注意匹配路径 `matches_kitty_sequence` 的同一判断**不包含数字**，两处行为不同。
    let is_latin_letter = (97..=122).contains(&identity_codepoint);
    let is_digit = (48..=57).contains(&identity_codepoint);
    let is_known_symbol = char_from_codepoint(identity_codepoint).is_some_and(is_symbol_key);
    let effective_codepoint = if is_latin_letter || is_digit || is_known_symbol {
        identity_codepoint
    } else {
        base_layout_key.unwrap_or(identity_codepoint)
    };

    // 特殊码点 → 规范键名；数字/小写字母/符号在末尾两个分支按字符输出。
    let key_name: String = if effective_codepoint == CODEPOINT_ESCAPE {
        "escape".into()
    } else if effective_codepoint == CODEPOINT_TAB {
        "tab".into()
    } else if effective_codepoint == CODEPOINT_ENTER || effective_codepoint == CODEPOINT_KP_ENTER {
        "enter".into()
    } else if effective_codepoint == CODEPOINT_SPACE {
        "space".into()
    } else if effective_codepoint == CODEPOINT_BACKSPACE {
        "backspace".into()
    } else if effective_codepoint == FUNCTIONAL_DELETE {
        "delete".into()
    } else if effective_codepoint == FUNCTIONAL_INSERT {
        "insert".into()
    } else if effective_codepoint == FUNCTIONAL_HOME {
        "home".into()
    } else if effective_codepoint == FUNCTIONAL_END {
        "end".into()
    } else if effective_codepoint == FUNCTIONAL_PAGE_UP {
        "pageUp".into()
    } else if effective_codepoint == FUNCTIONAL_PAGE_DOWN {
        "pageDown".into()
    } else if effective_codepoint == ARROW_UP {
        "up".into()
    } else if effective_codepoint == ARROW_DOWN {
        "down".into()
    } else if effective_codepoint == ARROW_LEFT {
        "left".into()
    } else if effective_codepoint == ARROW_RIGHT {
        "right".into()
    } else if (48..=57).contains(&effective_codepoint) || (97..=122).contains(&effective_codepoint)
    {
        // TS 是两条分支（`keys.ts:1284-1285`，数字 / 小写字母），体完全相同；合并成一条，
        // 语义不变（clippy `if_same_then_else`）。
        char_from_codepoint(effective_codepoint)?.to_string()
    } else if char_from_codepoint(effective_codepoint).is_some_and(is_symbol_key) {
        char_from_codepoint(effective_codepoint)?.to_string()
    } else {
        return None;
    };

    format_key_name_with_modifiers(&key_name, modifier)
}

/// 解析输入数据并返回键标识符（`parseKey`）。
///
/// 识别顺序固定：
/// 1. CSI-u（无论 Kitty 是否激活都先试）；
/// 2. xterm modifyOtherKeys；
/// 3. Kitty 激活时的歧义 legacy 字节（`\x1b\r` / `\n` → `shift+enter`）；
/// 4. `LEGACY_SEQUENCE_KEY_IDS` 表；
/// 5. 其余明确的 legacy 字节/序列；
/// 6. 单字节控制字符（Ctrl+字母）与可打印 ASCII。
///
/// 返回 `None` 表示这条输入没有可表达的键标识符（例如未知的多字节序列，或 Kitty 激活时
/// 按终端自定义映射解释的 `\x1ba`）。修饰符按 shift、ctrl、alt、super 的固定顺序输出，
/// 因此同一按键可能得到与配置文件写法不同但等价的字符串。
///
/// 注意：只识别**一条完整序列**；不消费剩余字符，也不负责拆包与超时。
pub fn parse_key(data: &str) -> Option<String> {
    // 两条显式协议路径都不依赖 Kitty 状态，所以即使协议未激活也会先尝试；
    // 未激活时它们仍按同样的规则解析 CSI 序列。
    if let Some(kitty) = parse_kitty_sequence(data) {
        let logical_shifted_symbol =
            get_logical_shifted_symbol_candidate(kitty.shifted_key, kitty.modifier, &SYMBOL_KEYS);
        return format_parsed_key(
            logical_shifted_symbol.map_or(kitty.codepoint, |(codepoint, _)| codepoint),
            logical_shifted_symbol.map_or(kitty.modifier, |(_, modifier)| modifier),
            kitty.base_layout_key,
        );
    }

    // modifyOtherKeys 没有 shifted key 字段，逻辑匹配只能用 SHIFTED_SYMBOL_KEYS 判断
    // “这个码点是不是 Shift 产生的符号”。
    if let Some(modify_other_keys) = parse_modify_other_keys_sequence(data) {
        let logical_shifted_symbol = get_logical_shifted_symbol_candidate(
            Some(modify_other_keys.codepoint),
            modify_other_keys.modifier,
            &SHIFTED_SYMBOL_KEYS,
        );
        return format_parsed_key(
            logical_shifted_symbol.map_or(modify_other_keys.codepoint, |(codepoint, _)| codepoint),
            logical_shifted_symbol.map_or(modify_other_keys.modifier, |(_, modifier)| modifier),
            None,
        );
    }

    parse_legacy_key(data, is_kitty_protocol_active())
}

fn parse_legacy_key(data: &str, kitty_active: bool) -> Option<String> {
    // 模式相关的 legacy 序列：Kitty 激活时，有歧义的序列按终端自定义映射解释：
    // - \x1b\r = shift+enter（Kitty 映射），不是 alt+enter
    // - \n = shift+enter（Ghostty 映射）
    if kitty_active && (data == "\x1b\r" || data == "\n") {
        return Some("shift+enter".into());
    }

    // 逐字表按 TS 顺序匹配；命中即返回，未命中再走下面的逐条判断。
    if let Some(id) = legacy_sequence_key_id(data) {
        return Some(id.to_string());
    }

    // Legacy 序列（Kitty 未激活时，或本就是无歧义的序列）。
    match data {
        "\x1b" => return Some("escape".into()),
        "\x1c" => return Some("ctrl+\\".into()),
        "\x1d" => return Some("ctrl+]".into()),
        "\x1f" => return Some("ctrl+-".into()),
        "\x1b\x1b" => return Some("ctrl+alt+[".into()),
        "\x1b\x1c" => return Some("ctrl+alt+\\".into()),
        "\x1b\x1d" => return Some("ctrl+alt+]".into()),
        "\x1b\x1f" => return Some("ctrl+alt+-".into()),
        "\t" => return Some("tab".into()),
        "\r" => return Some("enter".into()),
        "\x00" => return Some("ctrl+space".into()),
        " " => return Some("space".into()),
        "\x7f" => return Some("backspace".into()),
        "\x1b[Z" => return Some("shift+tab".into()),
        "\x1b\x7f" | "\x1b\u{8}" => return Some("alt+backspace".into()),
        _ => {}
    }
    if !kitty_active && data == "\n" {
        return Some("enter".into());
    }
    if data == "\x1bOM" {
        return Some("enter".into());
    }
    if data == "\x08" {
        return Some(if is_windows_terminal_session() {
            "ctrl+backspace".into()
        } else {
            "backspace".into()
        });
    }
    if !kitty_active && data == "\x1b\r" {
        return Some("alt+enter".into());
    }
    if !kitty_active && data == "\x1b " {
        return Some("alt+space".into());
    }
    if !kitty_active && data == "\x1bB" {
        return Some("alt+left".into());
    }
    if !kitty_active && data == "\x1bF" {
        return Some("alt+right".into());
    }
    // ESC + 单字节：1-26 是 Ctrl+Alt+字母（ESC 后跟控制字符）；小写字母/数字/符号是
    // Alt+字符（与 TS 的 `a-z` / `0-9` / `SYMBOL_KEYS` 判定一致）。大写字母等其余可打印
    // 字符不在这里识别，会继续落到后面的规则（最终通常返回 `None`）。
    if !kitty_active && data.len() == 2 && data.starts_with('\x1b') {
        let ch = data.chars().nth(1).expect("len 2");
        let code = ch as u32;
        if (1..=26).contains(&code) {
            return char::from_u32(code + 96).map(|ch| format!("ctrl+alt+{ch}"));
        }
        // Legacy alt+字母/数字/符号（ESC 后跟该键）。
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || is_symbol_key(ch) {
            return Some(format!("alt+{ch}"));
        }
    }

    // 无歧义的方向键/编辑键 legacy 序列（不在 `LEGACY_SEQUENCE_KEY_IDS` 表里的那些）。
    match data {
        "\x1b[A" => return Some("up".into()),
        "\x1b[B" => return Some("down".into()),
        "\x1b[C" => return Some("right".into()),
        "\x1b[D" => return Some("left".into()),
        "\x1b[H" | "\x1bOH" => return Some("home".into()),
        "\x1b[F" | "\x1bOF" => return Some("end".into()),
        "\x1b[3~" => return Some("delete".into()),
        "\x1b[5~" => return Some("pageUp".into()),
        "\x1b[6~" => return Some("pageDown".into()),
        _ => {}
    }

    // 原始 Ctrl+字母。
    // 单字节：1..=26 是 Ctrl+字母，32..=126 原样作为可打印字符；
    // 其余控制字节（DEL 等）已在上面处理，走到这里仍是单字节就返回 None。
    if data.chars().count() == 1 {
        let ch = data.chars().next().expect("len 1");
        let code = ch as u32;
        if (1..=26).contains(&code) {
            return char::from_u32(code + 96).map(|ch| format!("ctrl+{ch}"));
        }
        if (32..=126).contains(&code) {
            return Some(data.to_string());
        }
    }

    None
}

// =============================================================================
// Kitty CSI-u 可打印字符解码
// =============================================================================

/// 可打印字符允许的修饰位：Shift 与两个锁定位；其余位（Ctrl/Alt/Super/hyper…）一律拒绝。
///
/// 位掩码让 `decode_kitty_printable` 能一次性排除所有不支持的组合。
const KITTY_PRINTABLE_ALLOWED_MODIFIERS: u32 = MODIFIER_SHIFT | LOCK_MASK;

/// 把 Kitty CSI-u 解码为可打印文本，优先使用终端上报的关联文本。
///
/// 只接受无修饰或仅 Shift 的按键。调用方使用 [`is_key_release`](super::is_key_release) 过滤释放事件。
pub fn decode_kitty_printable(data: &str) -> Option<String> {
    let captures = match_csi_u(data)?;
    if captures.modifier & !KITTY_PRINTABLE_ALLOWED_MODIFIERS != 0 {
        return None;
    }
    if let Some(text) = captures.text {
        return text
            .split(':')
            .map(|value| char::from_u32(value.parse().ok()?).filter(|ch| !ch.is_control()))
            .collect();
    }

    let mut codepoint = captures.codepoint;
    if captures.modifier & MODIFIER_SHIFT != 0
        && let Some(shifted) = captures.shifted_key
    {
        codepoint = shifted;
    }
    printable_codepoint(normalize_kitty_functional_codepoint(codepoint))
}

fn printable_codepoint(codepoint: i32) -> Option<String> {
    let ch = char_from_code_point(u32::try_from(codepoint).ok()?)?;
    (!ch.is_control()).then(|| ch.to_string())
}

/// 从 modifyOtherKeys 序列解出可打印字符。
///
/// 先屏蔽锁定位，只接受无修饰或仅 Shift 的按键，并拒绝控制字符。
/// 该协议没有 shifted key 字段，所以直接使用上报的码点（测试里 `\x1b[27;2;69~`
/// 解出 `"E"`，`\x1b[27;2;196~` 解出 `"Ä"`）。
fn decode_modify_other_keys_printable(data: &str) -> Option<String> {
    let parsed = parse_modify_other_keys_sequence(data)?;
    let modifier = parsed.modifier & !LOCK_MASK;
    if (modifier & !MODIFIER_SHIFT) != 0 {
        return None;
    }
    printable_codepoint(parsed.codepoint)
}

/// TS `String.fromCodePoint(codepoint)` 的 Rust 等价物。
///
/// JS 接受代理区码点（0xD800–0xDFFF）并返回一个 UTF-16 码元；Rust 的 `char` 不能表示孤立
/// 代理。Node 把这个码元输出成 UTF-8 时得到 U+FFFD（EF BF BD），因此这里用 U+FFFD 代替，
/// 其余范围与 `char::from_u32` 相同（大于 0x10FFFF 仍返回 `None`）。
fn char_from_code_point(codepoint: u32) -> Option<char> {
    if (0xD800..=0xDFFF).contains(&codepoint) {
        return Some('\u{FFFD}');
    }
    char::from_u32(codepoint)
}

/// 解码可打印按键（`decodePrintableKey`）：先试 CSI-u，再试 xterm modifyOtherKeys。
///
/// 两种格式以结尾字符区分（`u` 与 `~`），不会同时匹配。解析与 Kitty 协议是否激活无关。
/// 返回 `None` 表示这不是一条可打印按键，调用方应回退到原始字符处理
/// （参见 `crate::components::editor` 的字符跳转分支）。
pub fn decode_printable_key(data: &str) -> Option<String> {
    decode_kitty_printable(data).or_else(|| decode_modify_other_keys_printable(data))
}

// 单元测试覆盖：CSI-u / modifyOtherKeys / legacy 三类输入的匹配与解析、Shift 符号的
// 逻辑匹配、base layout 回退，以及括号粘贴内容不被误判为 release/repeat。
// 更完整的 TS 用例移植（61 个 it）在 `tests/keys.rs`；那里也用互斥量串行化全局状态。
