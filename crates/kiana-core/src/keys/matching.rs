use super::is_kitty_protocol_active;
use super::key_id::*;
use super::kitty::*;
use super::legacy::*;

/// 匹配输入数据与键标识符（`matchesKey`）。
///
/// 支持的键标识符：`escape`、`tab`、`enter`、`backspace`、`delete`、`home`、`end`、`space`、
/// 方向键、`ctrl+c` 等修饰组合（修饰符顺序任意、可组合），以及单字母/数字/符号。
///
/// # 参数与返回
///
/// - `data`：一条**完整**的按键序列（见模块文档“输入粒度”）；空串或不完整序列返回 false。
/// - `key_id`：键标识符；大小写不敏感，修饰符顺序任意。
/// - 返回 `bool`；函数没有错误类型，“标识符无法解析”等同于“不匹配”。
///
/// # 失败模式
///
/// false 同时表示“这个键没被按下”和“这条编码本实现不支持”（例如带修饰的 F 键、
/// `ctrl+escape`）。若需要区分并展示按键本身，应由调用方改用 [`parse_key`](super::parse_key)。
pub fn matches_key(data: &str, key_id: &str) -> bool {
    let Some(parsed) = parse_key_id(key_id) else {
        return false;
    };
    let key = parsed.key;
    let modifier = parsed.modifier();
    // 单次调用内只取一次快照，后续分支都基于同一个值判断 legacy 的歧义语义。
    let kitty_active = is_kitty_protocol_active();

    if is_escape_key(key) {
        return matches_escape(data, modifier);
    }

    if key == SENTINEL_SPACE {
        return matches_space(data, modifier, kitty_active);
    }

    if key == SENTINEL_TAB {
        return matches_tab(data, modifier);
    }

    if is_enter_key(key) {
        return matches_enter(data, modifier, kitty_active);
    }

    if key == SENTINEL_BACKSPACE {
        return matches_backspace(data, modifier);
    }

    if let Some((codepoint, legacy_key)) = sentinel_to_pair(key) {
        return matches_navigation(data, key, modifier, kitty_active, codepoint, legacy_key);
    }

    if let Some(function_key) = function_key_sequences(key) {
        // 功能键只查 legacy 表（表中也包含 `\x1b[15~` 这类 `~` 形式）；没有按 Kitty
        // 修饰符解析的路径，因此任何修饰组合（shift+f1、ctrl+f5…）都不匹配。
        if modifier != 0 {
            return false;
        }
        return matches_legacy_sequence(data, function_key);
    }

    is_valid_single_character_key(key) && matches_character(data, key, modifier, kitty_active)
}

// Escape 只支持无修饰；ctrl+escape 等组合没有可匹配的编码，直接返回 false。
fn matches_escape(data: &str, modifier: u32) -> bool {
    if modifier != 0 {
        return false;
    }
    data == "\x1b"
        || matches_kitty_sequence(data, CODEPOINT_ESCAPE, 0)
        || matches_modify_other_keys(data, CODEPOINT_ESCAPE, 0)
}

// 未激活 Kitty 时，先接受两种 legacy 写法：ctrl+space = NUL，alt+space = ESC + 空格。
fn matches_space(data: &str, modifier: u32, kitty_active: bool) -> bool {
    if !kitty_active {
        if modifier == MODIFIER_CTRL && data == "\x00" {
            return true;
        }
        if modifier == MODIFIER_ALT && data == "\x1b " {
            return true;
        }
    }
    if modifier == 0 {
        return data == " "
            || matches_kitty_sequence(data, CODEPOINT_SPACE, 0)
            || matches_modify_other_keys(data, CODEPOINT_SPACE, 0);
    }
    matches_kitty_sequence(data, CODEPOINT_SPACE, modifier)
        || matches_modify_other_keys(data, CODEPOINT_SPACE, modifier)
}

// Shift+Tab 的 legacy 序列是 CSI Z。无修饰的 tab 这里只认 "\t" 与 Kitty 序列，
// 不再尝试 modifyOtherKeys（现状如此，改动会扩大可匹配的输入）。
fn matches_tab(data: &str, modifier: u32) -> bool {
    if modifier == MODIFIER_SHIFT {
        return data == "\x1b[Z"
            || matches_kitty_sequence(data, CODEPOINT_TAB, MODIFIER_SHIFT)
            || matches_modify_other_keys(data, CODEPOINT_TAB, MODIFIER_SHIFT);
    }
    if modifier == 0 {
        return data == "\t" || matches_kitty_sequence(data, CODEPOINT_TAB, 0);
    }
    matches_kitty_sequence(data, CODEPOINT_TAB, modifier)
        || matches_modify_other_keys(data, CODEPOINT_TAB, modifier)
}

// Enter 的来源很多：CSI-u 的 Enter/KP_Enter、modifyOtherKeys，以及含义随 Kitty 状态
// 变化的 \x1b\r 与 \n（见各分支注释）。
fn matches_enter(data: &str, modifier: u32, kitty_active: bool) -> bool {
    if modifier == MODIFIER_SHIFT {
        // CSI u 序列（标准 Kitty 协议）
        if matches_kitty_sequence(data, CODEPOINT_ENTER, MODIFIER_SHIFT)
            || matches_kitty_sequence(data, CODEPOINT_KP_ENTER, MODIFIER_SHIFT)
        {
            return true;
        }
        // xterm modifyOtherKeys（未启用 Kitty 协议时的回退）
        if matches_modify_other_keys(data, CODEPOINT_ENTER, MODIFIER_SHIFT) {
            return true;
        }
        // Kitty 协议激活时，legacy 序列是终端自定义映射：
        // \x1b\r = Kitty 的 "map shift+enter send_text all \e\r"
        // \n = Ghostty 的 "keybind = shift+enter=text:\n"
        if kitty_active {
            return data == "\x1b\r" || data == "\n";
        }
        return false;
    }
    if modifier == MODIFIER_ALT {
        if matches_kitty_sequence(data, CODEPOINT_ENTER, MODIFIER_ALT)
            || matches_kitty_sequence(data, CODEPOINT_KP_ENTER, MODIFIER_ALT)
        {
            return true;
        }
        if matches_modify_other_keys(data, CODEPOINT_ENTER, MODIFIER_ALT) {
            return true;
        }
        // \x1b\r 只在 legacy 模式（未启用 Kitty）下是 alt+enter
        if !kitty_active {
            return data == "\x1b\r";
        }
        return false;
    }
    if modifier == 0 {
        return data == "\r"
            || (!kitty_active && data == "\n")
            || data == "\x1bOM" // SS3 M（某些终端的小键盘 enter）
            || matches_kitty_sequence(data, CODEPOINT_ENTER, 0)
            || matches_kitty_sequence(data, CODEPOINT_KP_ENTER, 0);
    }
    matches_kitty_sequence(data, CODEPOINT_ENTER, modifier)
        || matches_kitty_sequence(data, CODEPOINT_KP_ENTER, modifier)
        || matches_modify_other_keys(data, CODEPOINT_ENTER, modifier)
}

fn matches_backspace(data: &str, modifier: u32) -> bool {
    // Alt+Backspace 的 legacy 形式：ESC 后跟 0x7f 或 0x08。
    if modifier == MODIFIER_ALT {
        if data == "\x1b\x7f" || data == "\x1b\u{8}" {
            return true;
        }
        return matches_kitty_sequence(data, CODEPOINT_BACKSPACE, MODIFIER_ALT)
            || matches_modify_other_keys(data, CODEPOINT_BACKSPACE, MODIFIER_ALT);
    }
    if modifier == MODIFIER_CTRL {
        // 原始 0x08 有歧义：Windows Terminal 上是 Ctrl+Backspace，其它终端上是普通
        // Backspace，同时还与 Ctrl+H 重叠。
        if matches_raw_backspace(data, MODIFIER_CTRL) {
            return true;
        }
        return matches_kitty_sequence(data, CODEPOINT_BACKSPACE, MODIFIER_CTRL)
            || matches_modify_other_keys(data, CODEPOINT_BACKSPACE, MODIFIER_CTRL);
    }
    if modifier == 0 {
        return matches_raw_backspace(data, 0)
            || matches_kitty_sequence(data, CODEPOINT_BACKSPACE, 0)
            || matches_modify_other_keys(data, CODEPOINT_BACKSPACE, 0);
    }
    matches_kitty_sequence(data, CODEPOINT_BACKSPACE, modifier)
        || matches_modify_other_keys(data, CODEPOINT_BACKSPACE, modifier)
}

fn matches_navigation(
    data: &str,
    key: char,
    modifier: u32,
    kitty_active: bool,
    codepoint: i32,
    legacy_key: Option<LegacyModifierKey>,
) -> bool {
    // insert / delete / home / end / pageUp / pageDown / 方向键 / clear 共用同一分支结构。
    // 其中 clear 单独处理；其余按键先试带修饰的 legacy 变体，再试无修饰的 legacy 序列，
    // 最后用 Kitty 序列兜底；左右方向键在 alt/ctrl 下另有额外的 CSI 写法（见下方分支）。
    // 无修饰路径不尝试 modifyOtherKeys（只有 legacy 与 Kitty 两种来源）。
    if key == SENTINEL_CLEAR {
        // 本实现没有为 clear 提供 Kitty 编码：无修饰查 LEGACY_CLEAR，有修饰只查
        // shift/ctrl 变体表，其他修饰组合一律不匹配。
        if modifier == 0 {
            return matches_legacy_sequence(data, &LEGACY_CLEAR);
        }
        return matches_legacy_modifier_sequence(
            data,
            legacy_key.expect("clear has a legacy key"),
            modifier,
        );
    }
    if let Some(legacy_key) = legacy_key
        && modifier != 0
        && matches_legacy_modifier_sequence(data, legacy_key, modifier)
    {
        return true;
    }
    if modifier == 0 {
        // 每个键的无修饰 legacy 变体表；CLEAR 已在上面返回，其余哨兵不会被 default 命中。
        let legacy = match key {
            SENTINEL_INSERT => &LEGACY_INSERT[..],
            SENTINEL_DELETE => &LEGACY_DELETE[..],
            SENTINEL_HOME => &LEGACY_HOME[..],
            SENTINEL_END => &LEGACY_END[..],
            SENTINEL_PAGE_UP => &LEGACY_PAGE_UP[..],
            SENTINEL_PAGE_DOWN => &LEGACY_PAGE_DOWN[..],
            SENTINEL_UP => &LEGACY_UP[..],
            SENTINEL_DOWN => &LEGACY_DOWN[..],
            SENTINEL_LEFT => &LEGACY_LEFT[..],
            SENTINEL_RIGHT => &LEGACY_RIGHT[..],
            _ => &[][..],
        };
        return matches_legacy_sequence(data, legacy) || matches_kitty_sequence(data, codepoint, 0);
    }
    // alt+方向键的额外 legacy 写法。
    if modifier == MODIFIER_ALT && key == SENTINEL_UP && data == "\x1bp" {
        return true;
    }
    if modifier == MODIFIER_ALT && key == SENTINEL_DOWN && data == "\x1bn" {
        return true;
    }
    if modifier == MODIFIER_ALT && key == SENTINEL_LEFT {
        return data == "\x1b[1;3D"
            || (!kitty_active && data == "\x1bB")
            || matches_kitty_sequence(data, codepoint, MODIFIER_ALT);
    }
    if modifier == MODIFIER_ALT && key == SENTINEL_RIGHT {
        return data == "\x1b[1;3C"
            || (!kitty_active && data == "\x1bF")
            || data == "\x1bf"
            || matches_kitty_sequence(data, codepoint, MODIFIER_ALT);
    }
    if modifier == MODIFIER_CTRL && key == SENTINEL_LEFT {
        return data == "\x1b[1;5D"
            || matches_legacy_modifier_sequence(data, LegacyModifierKey::Left, MODIFIER_CTRL)
            || matches_kitty_sequence(data, codepoint, MODIFIER_CTRL);
    }
    if modifier == MODIFIER_CTRL && key == SENTINEL_RIGHT {
        return data == "\x1b[1;5C"
            || matches_legacy_modifier_sequence(data, LegacyModifierKey::Right, MODIFIER_CTRL)
            || matches_kitty_sequence(data, codepoint, MODIFIER_CTRL);
    }
    matches_kitty_sequence(data, codepoint, modifier)
}

// 单字母/数字/符号键。
// - alt+字符、ctrl+alt+字符 的 ESC 前缀 legacy 形式只在 Kitty 未激活时尝试；
// - ctrl+字符 的控制字节、以及无修饰字符本身不依赖协议状态，始终直接比较；
// - 其余组合回退到 Kitty CSI-u 与 modifyOtherKeys。
fn matches_character(data: &str, key: char, modifier: u32, kitty_active: bool) -> bool {
    let codepoint = key as i32;
    let raw_ctrl = raw_ctrl_char(key);
    let is_letter = key.is_ascii_lowercase();
    let is_digit = is_digit_key(key);

    if modifier == MODIFIER_CTRL + MODIFIER_ALT
        && !kitty_active
        && let Some(raw_ctrl) = raw_ctrl
        && data == format!("\x1b{raw_ctrl}")
    {
        // Legacy：ctrl+alt+key 是 ESC 后跟控制字符。若该 legacy 形式不匹配，
        // 继续尝试，以便识别 tmux 的 CSI-u 与 modifyOtherKeys 序列。
        return true;
    }

    if modifier == MODIFIER_ALT
        && !kitty_active
        && (is_letter || is_digit || is_symbol_key(key))
        && data == format!("\x1b{key}")
    {
        return true;
    }

    // Ctrl：先试 legacy 控制字符，再试 Kitty 与 modifyOtherKeys 的 printable 版本。
    if modifier == MODIFIER_CTRL {
        if let Some(raw_ctrl) = raw_ctrl
            && data == raw_ctrl.to_string()
        {
            return true;
        }
        return matches_kitty_sequence(data, codepoint, MODIFIER_CTRL)
            || matches_printable_modify_other_keys(data, codepoint, MODIFIER_CTRL);
    }

    // Ctrl+Shift 没有可用的 legacy 控制字节，只能由协议序列匹配。
    if modifier == MODIFIER_SHIFT + MODIFIER_CTRL {
        return matches_kitty_sequence(data, codepoint, MODIFIER_SHIFT + MODIFIER_CTRL)
            || matches_printable_modify_other_keys(
                data,
                codepoint,
                MODIFIER_SHIFT + MODIFIER_CTRL,
            );
    }

    if modifier == MODIFIER_SHIFT {
        // Legacy：shift+字母 产生大写。
        if is_letter && data == key.to_ascii_uppercase().to_string() {
            return true;
        }
        return matches_kitty_sequence(data, codepoint, MODIFIER_SHIFT)
            || matches_printable_modify_other_keys(data, codepoint, MODIFIER_SHIFT);
    }

    // 其余修饰组合到这里只走 Kitty / modifyOtherKeys 协议序列；alt+字符 的 ESC 前缀
    // legacy 形式已在上方按 Kitty 状态尝试过。
    if modifier != 0 {
        return matches_kitty_sequence(data, codepoint, modifier)
            || matches_printable_modify_other_keys(data, codepoint, modifier);
    }

    // 同时检查原始字符与 Kitty 序列（release 事件需要）。
    data == key.to_string()
        || matches_kitty_sequence(data, codepoint, 0)
        || matches_printable_modify_other_keys(data, codepoint, 0)
}

/// xterm modifyOtherKeys 序列 `\x1b[27;<mod>;<codepoint>~` 的解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ParsedModifyOtherKeysSequence {
    /// 协议上报的键码点。
    pub codepoint: i32,
    /// 修饰符位掩码，**已经减一**。
    pub modifier: u32,
}

/// `^\x1b\[27;(\d+);(\d+)~$`（xterm modifyOtherKeys，CSI 27 ; modifiers ; keycode ~）。
///
/// 两个数字组都必须非空且全为 ASCII 数字；修饰符减一后存入结果（协议 1 = 无修饰）。
pub(super) fn parse_modify_other_keys_sequence(
    data: &str,
) -> Option<ParsedModifyOtherKeysSequence> {
    let rest = data.strip_prefix("\x1b[27;")?.strip_suffix('~')?;
    let (mod_text, codepoint_text) = rest.split_once(';')?;
    Some(ParsedModifyOtherKeysSequence {
        codepoint: protocol_number(codepoint_text)?,
        modifier: protocol_modifier(mod_text)?,
    })
}

/// 精确比较 modifyOtherKeys 的码点与修饰符。
///
/// 这里**不**屏蔽 `LOCK_MASK`，也**不**做 Shift 符号的逻辑匹配。Shift 符号逻辑匹配只在
/// 可打印字符的 `matches_printable_modify_other_keys` 中进行；与之不同，锁定位在**两个**
/// 函数里都没有被屏蔽——`matches_printable_modify_other_keys` 的物理比较同样直接比较
/// `parsed.modifier == expected_modifier`，其逻辑比较也只去掉 SHIFT 位。因此若输入序列的
/// 修饰符带有锁定位或隐含 Shift，本函数会因精确比较而不命中；这些位是否出现取决于终端。
fn matches_modify_other_keys(data: &str, expected_keycode: i32, expected_modifier: u32) -> bool {
    match parse_modify_other_keys_sequence(data) {
        Some(parsed) => {
            parsed.codepoint == expected_keycode && parsed.modifier == expected_modifier
        }
        None => false,
    }
}
/// 比较 modifyOtherKeys 序列与“可打印字符 + 修饰符”，支持 Shift 符号的逻辑匹配。
///
/// 先做物理比较：修饰符完全相等，且两侧都把“Shift 下的大写拉丁字母”折成小写后码点相同。
/// 再做逻辑比较：若输入带 Shift 且码点本身属于 `SHIFTED_SYMBOL_KEYS`（说明它就是 Shift
/// 产生的符号），消费 Shift 后与期望值比较。例如 `\x1b[27;2;43~`（Shift 上报 `+`）能匹配
/// 绑定 `+`（期望修饰符 0）；而 `\x1b[27;6;43~` 的 modifier 是 5（shift+ctrl），物理比较
/// 无法匹配期望修饰符 4 的 `ctrl++`，是由逻辑比较消费 Shift 后命中的。
/// 测试见 `matches_xterm_modify_other_keys_symbol_and_digit_combos`。
fn matches_printable_modify_other_keys(
    data: &str,
    expected_keycode: i32,
    expected_modifier: u32,
) -> bool {
    let Some(parsed) = parse_modify_other_keys_sequence(data) else {
        return false;
    };
    let physical_match = parsed.modifier == expected_modifier
        && normalize_shifted_letter_identity_codepoint(parsed.codepoint, parsed.modifier)
            == normalize_shifted_letter_identity_codepoint(expected_keycode, expected_modifier);
    if physical_match {
        return true;
    }
    match get_logical_shifted_symbol_candidate(
        Some(parsed.codepoint),
        parsed.modifier,
        &SHIFTED_SYMBOL_KEYS,
    ) {
        Some((codepoint, modifier)) => {
            modifier == expected_modifier && codepoint == expected_keycode
        }
        None => false,
    }
}
