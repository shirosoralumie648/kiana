use super::kitty::*;
use super::legacy::{LegacyModifierKey, function_key_sequences};

// =============================================================================
// 键标识符
// =============================================================================

/// 键标识符，例如 `"escape"`、`"ctrl+c"`、`"ctrl+shift+p"`（TS `KeyId`）。
///
/// TS 的 `KeyId` 是字符串字面量联合；Rust 侧同样用字符串，因为修饰符顺序任意且运行时
/// 也可能来自用户配置（`KeybindingsConfig`）。[`Key`] 提供常用键的**常量**。
pub type KeyId = String;

/// 构造键标识符的辅助对象（TS `Key`）。
///
/// `Key::ctrl("c")` / `Key::ctrl_shift("p")` 返回与 TS 相同的字符串；Rust 没有模板字符串，
/// 所以返回 `String`（调用方需要 `&'static str` 时用 [`KEY`] 里的常量）。
///
/// 常量给出的是**规范的键标识符字符串**，可直接写进 `KeybindingsConfig`。
/// `Key::ESC` / `Key::RETURN` 分别是 `"escape"` / `"enter"` 的别名：两者经 `parse_key_id`
/// 映射到同一个哨兵字符，所以匹配行为完全相同，但 [`parse_key`](super::parse_key) 只会输出
/// `"escape"` / `"enter"`。符号键常量的值就是符号本身（例如 [`Key::PLUS`] 是 `"+"`），
/// 因此 `Key::ctrl("+")` 得到 `"ctrl++"`；`parse_key_id` 专门允许键名部分恰为单个 `+`。
///
/// 这些构造函数只拼接字符串，不校验 `key` 是否合法；非法标识符会由 [`matches_key`](super::matches_key) 一侧
/// 的 `parse_key_id` 拒绝（结果为 `false`）。
pub struct Key;

impl Key {
    // 特殊键
    /// Escape 键（`"escape"`）；[`parse_key`](super::parse_key) 对单字节 ESC 输出这个标识符。
    pub const ESCAPE: &'static str = "escape";
    /// `"esc"`：Escape 的别名，与 `"escape"` 映射到同一哨兵字符。
    pub const ESC: &'static str = "esc";
    /// Enter 键（`"enter"`）；`\r`、Kitty 未激活时的 `\n`、小键盘 Enter 都归一到这里。
    pub const ENTER: &'static str = "enter";
    /// `"return"`：Enter 的别名，与 `"enter"` 等价。
    pub const RETURN: &'static str = "return";
    /// Tab 键（`"tab"`）；Shift+Tab 的 legacy 序列是 CSI `Z`。
    pub const TAB: &'static str = "tab";
    /// 空格键（`"space"`）；legacy Ctrl+Space 是 NUL 字节 `"\x00"`。
    pub const SPACE: &'static str = "space";
    /// 退格键（`"backspace"`）；legacy 的 0x7f/0x08 歧义见 `matches_raw_backspace`。
    pub const BACKSPACE: &'static str = "backspace";
    /// Delete 键（`"delete"`）。
    pub const DELETE: &'static str = "delete";
    /// Insert 键（`"insert"`）。
    pub const INSERT: &'static str = "insert";
    /// Clear 键（`"clear"`）；只有 legacy 序列与 shift/ctrl 修饰序列，没有 CSI-u 路径。
    pub const CLEAR: &'static str = "clear";
    /// Home 键（`"home"`）。
    pub const HOME: &'static str = "home";
    /// End 键（`"end"`）。
    pub const END: &'static str = "end";
    /// PageUp 键；规范拼写是驼峰 `"pageUp"`（匹配时 `parse_key_id` 先转小写，故 `"pageup"` 也可）。
    pub const PAGE_UP: &'static str = "pageUp";
    /// PageDown 键；规范拼写是驼峰 `"pageDown"`。
    pub const PAGE_DOWN: &'static str = "pageDown";
    /// 方向上键（`"up"`）。
    pub const UP: &'static str = "up";
    /// 方向下键（`"down"`）。
    pub const DOWN: &'static str = "down";
    /// 方向左键（`"left"`）。
    pub const LEFT: &'static str = "left";
    /// 方向右键（`"right"`）。
    pub const RIGHT: &'static str = "right";
    /// 功能键 F1（`"f1"`）；只支持无修饰的 legacy 序列。
    pub const F1: &'static str = "f1";
    /// 功能键 F2（`"f2"`）；只支持无修饰的 legacy 序列。
    pub const F2: &'static str = "f2";
    /// 功能键 F3（`"f3"`）；只支持无修饰的 legacy 序列。
    pub const F3: &'static str = "f3";
    /// 功能键 F4（`"f4"`）；只支持无修饰的 legacy 序列。
    pub const F4: &'static str = "f4";
    /// 功能键 F5（`"f5"`）；只支持无修饰的 legacy 序列。
    pub const F5: &'static str = "f5";
    /// 功能键 F6（`"f6"`）；只支持无修饰的 legacy 序列。
    pub const F6: &'static str = "f6";
    /// 功能键 F7（`"f7"`）；只支持无修饰的 legacy 序列。
    pub const F7: &'static str = "f7";
    /// 功能键 F8（`"f8"`）；只支持无修饰的 legacy 序列。
    pub const F8: &'static str = "f8";
    /// 功能键 F9（`"f9"`）；只支持无修饰的 legacy 序列。
    pub const F9: &'static str = "f9";
    /// 功能键 F10（`"f10"`）；只支持无修饰的 legacy 序列。
    pub const F10: &'static str = "f10";
    /// 功能键 F11（`"f11"`）；只支持无修饰的 legacy 序列。
    pub const F11: &'static str = "f11";
    /// 功能键 F12（`"f12"`）；只支持无修饰的 legacy 序列。
    pub const F12: &'static str = "f12";

    // 符号键（名称 → 字面量）
    // 值就是该键产生的字符，直接作为键标识符使用。
    /// 反引号键。
    pub const BACKTICK: &'static str = "`";
    /// 连字符/减号 `-`；物理上与 `_` 同键，legacy Ctrl 形式都映射到 0x1f。
    pub const HYPHEN: &'static str = "-";
    /// 等号 `=`；Shift 下的 `+` 通过 shifted key 或逻辑匹配消费隐含 Shift。
    pub const EQUALS: &'static str = "=";
    /// 左方括号 `[`；legacy Ctrl+[ 的字节与 ESC 相同（0x1b）。
    pub const LEFT_BRACKET: &'static str = "[";
    /// 右方括号 `]`；legacy Ctrl+] 是 0x1d。
    pub const RIGHT_BRACKET: &'static str = "]";
    /// 反斜杠 `\`；legacy Ctrl+\ 是 0x1c。
    pub const BACKSLASH: &'static str = "\\";
    /// 分号 `;`。
    pub const SEMICOLON: &'static str = ";";
    /// 单引号 `'`。
    pub const QUOTE: &'static str = "'";
    /// 逗号 `,`。
    pub const COMMA: &'static str = ",";
    /// 句点 `.`。
    pub const PERIOD: &'static str = ".";
    /// 斜杠 `/`；不在 `raw_ctrl_char` 的映射表里，Ctrl+/ 只能由 CSI-u/modifyOtherKeys 匹配。
    pub const SLASH: &'static str = "/";
    /// 感叹号 `!`。
    pub const EXCLAMATION: &'static str = "!";
    /// at 符号 `@`。
    pub const AT: &'static str = "@";
    /// 井号 `#`。
    pub const HASH: &'static str = "#";
    /// 美元符 `$`。
    pub const DOLLAR: &'static str = "$";
    /// 百分号 `%`。
    pub const PERCENT: &'static str = "%";
    /// 脱字符 `^`。
    pub const CARET: &'static str = "^";
    /// 和号 `&`。
    pub const AMPERSAND: &'static str = "&";
    /// 星号 `*`。
    pub const ASTERISK: &'static str = "*";
    /// 左圆括号 `(`。
    pub const LEFT_PAREN: &'static str = "(";
    /// 右圆括号 `)`。
    pub const RIGHT_PAREN: &'static str = ")";
    /// 下划线 `_`；与 `-` 同键，legacy Ctrl 形式均为 0x1f。
    pub const UNDERSCORE: &'static str = "_";
    /// 加号 `+`；`+` 在键标识符里是修饰符分隔符，但 `parse_key_id` 允许键名部分恰为单个 `+`。
    pub const PLUS: &'static str = "+";
    /// 竖线 `|`。
    pub const PIPE: &'static str = "|";
    /// 波浪号 `~`。
    pub const TILDE: &'static str = "~";
    /// 左花括号 `{`。
    pub const LEFT_BRACE: &'static str = "{";
    /// 右花括号 `}`。
    pub const RIGHT_BRACE: &'static str = "}";
    /// 冒号 `:`。
    pub const COLON: &'static str = ":";
    /// 小于号 `<`。
    pub const LESS_THAN: &'static str = "<";
    /// 大于号 `>`。
    pub const GREATER_THAN: &'static str = ">";
    /// 问号 `?`。
    pub const QUESTION: &'static str = "?";

    /// `ctrl(k)`。
    pub fn ctrl(key: &str) -> String {
        format!("ctrl+{key}")
    }

    /// `shift(k)`。
    pub fn shift(key: &str) -> String {
        format!("shift+{key}")
    }

    /// `alt(k)`。
    pub fn alt(key: &str) -> String {
        format!("alt+{key}")
    }

    /// `super(k)`。
    pub fn super_key(key: &str) -> String {
        format!("super+{key}")
    }

    /// `ctrlShift(k)`。
    pub fn ctrl_shift(key: &str) -> String {
        format!("ctrl+shift+{key}")
    }

    /// `shiftCtrl(k)`。
    pub fn shift_ctrl(key: &str) -> String {
        format!("shift+ctrl+{key}")
    }

    /// `ctrlAlt(k)`。
    pub fn ctrl_alt(key: &str) -> String {
        format!("ctrl+alt+{key}")
    }

    /// `altCtrl(k)`。
    pub fn alt_ctrl(key: &str) -> String {
        format!("alt+ctrl+{key}")
    }

    /// `shiftAlt(k)`。
    pub fn shift_alt(key: &str) -> String {
        format!("shift+alt+{key}")
    }

    /// `altShift(k)`。
    pub fn alt_shift(key: &str) -> String {
        format!("alt+shift+{key}")
    }

    /// `ctrlSuper(k)`。
    pub fn ctrl_super(key: &str) -> String {
        format!("ctrl+super+{key}")
    }

    /// `superCtrl(k)`。
    pub fn super_ctrl(key: &str) -> String {
        format!("super+ctrl+{key}")
    }

    /// `shiftSuper(k)`。
    pub fn shift_super(key: &str) -> String {
        format!("shift+super+{key}")
    }

    /// `superShift(k)`。
    pub fn super_shift(key: &str) -> String {
        format!("super+shift+{key}")
    }

    /// `altSuper(k)`。
    pub fn alt_super(key: &str) -> String {
        format!("alt+super+{key}")
    }

    /// `superAlt(k)`。
    pub fn super_alt(key: &str) -> String {
        format!("super+alt+{key}")
    }

    /// `ctrlShiftAlt(k)`。
    pub fn ctrl_shift_alt(key: &str) -> String {
        format!("ctrl+shift+alt+{key}")
    }

    /// `ctrlShiftSuper(k)`。
    pub fn ctrl_shift_super(key: &str) -> String {
        format!("ctrl+shift+super+{key}")
    }
}

/// [`Key`] 的别名值（TS 的 `Key` 既是命名空间又是对象；Rust 侧用常量 `KEY` 表达值形态）。
///
/// `Key` 是零大小类型，`KEY` 只是为了保留 TS 的“类型 + 值”两种形态；Rust 中仍通过
/// `Key::ESCAPE` 这样的类型路径访问常量。目前仓库内没有使用 `KEY` 的调用点。
pub const KEY: Key = Key;

// =============================================================================
// 常量
// =============================================================================

/// 31 个符号键（TS `SYMBOL_KEYS`）。
///
/// 用途有两个：`is_symbol_key` 判断“这个字符是不是符号键”；Kitty 的
/// shifted key 逻辑用它确认终端上报的移位码点是一个可识别的符号。内容必须与 [`Key`] 的
/// 符号常量保持一致。
pub(crate) const SYMBOL_KEYS: [char; 31] = [
    '`', '-', '=', '[', ']', '\\', ';', '\'', ',', '.', '/', '!', '@', '#', '$', '%', '^', '&',
    '*', '(', ')', '_', '+', '|', '~', '{', '}', ':', '<', '>', '?',
];

/// 20 个移位后产生的符号（TS `SHIFTED_SYMBOL_KEYS`）。
///
/// 它是 `SYMBOL_KEYS` 的子集。只用于 modifyOtherKeys 的“逻辑匹配”：该协议直接上报码点，
/// 没有单独的 shifted key 字段，因此要以“这个码点是不是 Shift 产生的符号”来判断并消费
/// Shift 位。
pub(crate) const SHIFTED_SYMBOL_KEYS: [char; 20] = [
    '~', '!', '@', '#', '$', '%', '^', '&', '*', '(', ')', '_', '+', '|', '{', '}', ':', '<', '>',
    '?',
];

/// `MODIFIER_NAMES`（注意顺序：shift、alt、ctrl、super）。
///
/// `parse_key_id` 按这个顺序逐个尝试剥离修饰符前缀；四个名字互不为前缀，所以顺序不影响
/// 能否解析，只影响同一位置的扫描次序。
pub(crate) const MODIFIER_NAMES: [&str; 4] = ["shift", "alt", "ctrl", "super"];

// 修饰符位掩码，与 Kitty / modifyOtherKeys 的约定一致（协议上报的是“掩码 + 1”）。
// 测试锁定了映射关系：`\x1b[107;9u` = super+k、`\x1b[107;13u` = ctrl+super+k。
pub(crate) const MODIFIER_SHIFT: u32 = 1;
pub(crate) const MODIFIER_ALT: u32 = 2;
pub(crate) const MODIFIER_CTRL: u32 = 4;
pub(crate) const MODIFIER_SUPER: u32 = 8;
/// 键标识符拆解结果：基键（字符或哨兵）加四个布尔修饰符。
///
/// 用布尔而不是位掩码，是因为解析阶段要检测“同一修饰符重复出现”；掩码会丢掉这个信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ParsedKeyId {
    pub(super) key: char,
    ctrl: bool,
    shift: bool,
    alt: bool,
    super_modifier: bool,
}

impl ParsedKeyId {
    /// 合并成与 Kitty 协议一致的修饰符位掩码。
    pub(super) fn modifier(self) -> u32 {
        let mut modifier = 0u32;
        if self.shift {
            modifier |= MODIFIER_SHIFT;
        }
        if self.alt {
            modifier |= MODIFIER_ALT;
        }
        if self.ctrl {
            modifier |= MODIFIER_CTRL;
        }
        if self.super_modifier {
            modifier |= MODIFIER_SUPER;
        }
        modifier
    }
}

/// TS 版本用 `key.toLowerCase()` 后逐个剥离修饰符前缀；`key` 可能是多字符的特殊键名，
/// 也可能是单个字符（字母/数字/符号）。Rust 侧把「单个字符」与「特殊键名」分开：
/// 特殊键名经 [`single_char`] 映射到哨兵字符（TS 侧由类型系统保证只出现合法名字）。
///
/// 解析规则：
/// - 整个标识符先转小写，所以 `Ctrl+Shift+P` 与 `ctrl+shift+p` 等价；
/// - 每轮只剥离一个 `shift+` / `alt+` / `ctrl+` / `super+` 前缀，顺序任意；
/// - 同一修饰符出现两次（`ctrl+ctrl+c`）视为非法，返回 `None`；
/// - 剩余部分必须非空：要么是单个 ASCII 字母/数字/符号（转小写后判断），要么是特殊键名；
///   含 `+` 的多字符剩余部分非法，但单独一个 `+` 合法（对应 `ctrl++`）。
///
/// 返回 `None` 表示这个标识符永远无法匹配任何输入；[`matches_key`](super::matches_key) 直接把它当 false。
pub(super) fn parse_key_id(key_id: &str) -> Option<ParsedKeyId> {
    // TS 的 `toLowerCase()` 对 `pageUp` 得到 `pageup`，对 `PageUp` 亦然。
    let mut key: String = key_id.to_lowercase();
    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut super_modifier = false;
    let mut seen: Vec<&str> = Vec::new();
    loop {
        let mut matched = None;
        for name in MODIFIER_NAMES {
            if let Some(rest) = key.strip_prefix(name)
                && let Some(rest) = rest.strip_prefix('+')
            {
                matched = Some((name, rest.to_string()));
                break;
            }
        }
        let Some((name, rest)) = matched else {
            break;
        };
        if seen.contains(&name) {
            return None;
        }
        seen.push(name);
        match name {
            "ctrl" => ctrl = true,
            "shift" => shift = true,
            "alt" => alt = true,
            "super" => super_modifier = true,
            _ => unreachable!("MODIFIER_NAMES only has those four"),
        }
        key = rest;
    }
    if key.is_empty() {
        return None;
    }
    if key.contains('+') && key != "+" {
        return None;
    }

    // 单字符键（TS 的 Letter/Digit/SymbolKey）或特殊键名。
    let key_char = single_char(&key)?;
    if !is_valid_single_character_key(key_char) && special_key_codepoint(key_char).is_none() {
        return None;
    }
    Some(ParsedKeyId {
        key: key_char,
        ctrl,
        shift,
        alt,
        super_modifier,
    })
}

pub(crate) fn is_valid_key_id(key_id: &str) -> bool {
    parse_key_id(key_id).is_some_and(|key| {
        let modifier = key.modifier();
        match key.key {
            SENTINEL_CLEAR => matches!(modifier, 0 | MODIFIER_SHIFT | MODIFIER_CTRL),
            base if is_escape_key(base) || function_key_sequences(base).is_some() => modifier == 0,
            _ => true,
        }
    })
}

#[doc(hidden)]
pub fn format_key_hint(key: &str) -> String {
    key.split('+')
        .map(|part| {
            if cfg!(target_os = "macos") && part.eq_ignore_ascii_case("alt") {
                return "Option".to_string();
            }
            if part.eq_ignore_ascii_case("escape") {
                return "Esc".to_string();
            }
            let mut chars = part.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            let mut result = String::new();
            result.extend(first.to_uppercase());
            result.push_str(chars.as_str());
            result
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// 把标识符的键名部分还原成 `char`：单字符直接取；特殊键名映射到内部的哨兵字符。
///
/// 哨兵字符使用 Unicode 私用区，绝不与真实按键字符冲突。
///
/// 这里的键名必须是**小写**（`parse_key_id` 已统一转小写），所以表里写的是 `"pageup"`
/// 而不是 `"pageUp"`。单字符输入会原样返回，是否合法由调用方再用
/// `is_valid_single_character_key` 判断。
fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let first = chars.next()?;
    if chars.next().is_none() {
        return Some(first);
    }
    // 特殊键名 → 哨兵字符。
    Some(match key {
        "escape" | "esc" => SENTINEL_ESCAPE,
        "enter" | "return" => SENTINEL_ENTER,
        "tab" => SENTINEL_TAB,
        "space" => SENTINEL_SPACE,
        "backspace" => SENTINEL_BACKSPACE,
        "delete" => SENTINEL_DELETE,
        "insert" => SENTINEL_INSERT,
        "clear" => SENTINEL_CLEAR,
        "home" => SENTINEL_HOME,
        "end" => SENTINEL_END,
        "pageup" => SENTINEL_PAGE_UP,
        "pagedown" => SENTINEL_PAGE_DOWN,
        "up" => SENTINEL_UP,
        "down" => SENTINEL_DOWN,
        "left" => SENTINEL_LEFT,
        "right" => SENTINEL_RIGHT,
        "f1" => SENTINEL_F1,
        "f2" => SENTINEL_F2,
        "f3" => SENTINEL_F3,
        "f4" => SENTINEL_F4,
        "f5" => SENTINEL_F5,
        "f6" => SENTINEL_F6,
        "f7" => SENTINEL_F7,
        "f8" => SENTINEL_F8,
        "f9" => SENTINEL_F9,
        "f10" => SENTINEL_F10,
        "f11" => SENTINEL_F11,
        "f12" => SENTINEL_F12,
        _ => return None,
    })
}

// 哨兵字符：每个特殊键一个，位于 Unicode 私用区（U+10FF00 起），按上表顺序编号。
// 它们只在键标识符解析内部流转，不会出现在终端输入里，也不应作为公共 API 的字符返回。
pub(super) const SENTINEL_ESCAPE: char = '\u{10FF00}';
pub(super) const SENTINEL_ENTER: char = '\u{10FF01}';
pub(super) const SENTINEL_TAB: char = '\u{10FF02}';
pub(super) const SENTINEL_SPACE: char = '\u{10FF03}';
pub(super) const SENTINEL_BACKSPACE: char = '\u{10FF04}';
pub(super) const SENTINEL_DELETE: char = '\u{10FF05}';
pub(super) const SENTINEL_INSERT: char = '\u{10FF06}';
pub(super) const SENTINEL_CLEAR: char = '\u{10FF07}';
pub(super) const SENTINEL_HOME: char = '\u{10FF08}';
pub(super) const SENTINEL_END: char = '\u{10FF09}';
pub(super) const SENTINEL_PAGE_UP: char = '\u{10FF0A}';
pub(super) const SENTINEL_PAGE_DOWN: char = '\u{10FF0B}';
pub(super) const SENTINEL_UP: char = '\u{10FF0C}';
pub(super) const SENTINEL_DOWN: char = '\u{10FF0D}';
pub(super) const SENTINEL_LEFT: char = '\u{10FF0E}';
pub(super) const SENTINEL_RIGHT: char = '\u{10FF0F}';
pub(super) const SENTINEL_F1: char = '\u{10FF10}';
pub(super) const SENTINEL_F2: char = '\u{10FF11}';
pub(super) const SENTINEL_F3: char = '\u{10FF12}';
pub(super) const SENTINEL_F4: char = '\u{10FF13}';
pub(super) const SENTINEL_F5: char = '\u{10FF14}';
pub(super) const SENTINEL_F6: char = '\u{10FF15}';
pub(super) const SENTINEL_F7: char = '\u{10FF16}';
pub(super) const SENTINEL_F8: char = '\u{10FF17}';
pub(super) const SENTINEL_F9: char = '\u{10FF18}';
pub(super) const SENTINEL_F10: char = '\u{10FF19}';
pub(super) const SENTINEL_F11: char = '\u{10FF1A}';
pub(super) const SENTINEL_F12: char = '\u{10FF1B}';

/// 是否是特殊的哨兵键（`escape`/`enter`/方向键/功能键等）。
///
/// 只用于 `parse_key_id` 的合法性判断（`is_none()`）。功能键返回 `Some(0)` 只是占位：
/// 真实的匹配序列由 `function_key_sequences` 提供，码点值不参与比较。
fn special_key_codepoint(key: char) -> Option<i32> {
    if is_escape_key(key) {
        return Some(CODEPOINT_ESCAPE);
    }
    if is_enter_key(key) {
        return Some(CODEPOINT_ENTER);
    }
    if key == SENTINEL_TAB {
        return Some(CODEPOINT_TAB);
    }
    if key == SENTINEL_SPACE {
        return Some(CODEPOINT_SPACE);
    }
    if key == SENTINEL_BACKSPACE {
        return Some(CODEPOINT_BACKSPACE);
    }
    if function_key_sequences(key).is_some() {
        return Some(0);
    }
    sentinel_to_pair(key).map(|(codepoint, _)| codepoint)
}

/// TS `BaseKey` 中单字符的合法集合：字母 a-z、数字 0-9、31 个符号。
pub(super) fn is_valid_single_character_key(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit() || is_symbol_key(ch)
}

pub(super) fn is_escape_key(key: char) -> bool {
    key == SENTINEL_ESCAPE
}

pub(super) fn is_enter_key(key: char) -> bool {
    key == SENTINEL_ENTER
}

/// 哨兵字符 →（逻辑码点, legacy 变体表索引）。
///
/// 只覆盖方向键、编辑键与 `clear`；escape/enter/tab/space/backspace 与功能键在
/// `matches_key` 里各有专门分支。`clear` 的码点是 0，仅作占位，实际匹配只用
/// `LegacyModifierKey::Clear` 查表。
pub(super) fn sentinel_to_pair(key: char) -> Option<(i32, Option<LegacyModifierKey>)> {
    Some(match key {
        SENTINEL_INSERT => (FUNCTIONAL_INSERT, Some(LegacyModifierKey::Insert)),
        SENTINEL_DELETE => (FUNCTIONAL_DELETE, Some(LegacyModifierKey::Delete)),
        SENTINEL_HOME => (FUNCTIONAL_HOME, Some(LegacyModifierKey::Home)),
        SENTINEL_END => (FUNCTIONAL_END, Some(LegacyModifierKey::End)),
        SENTINEL_PAGE_UP => (FUNCTIONAL_PAGE_UP, Some(LegacyModifierKey::PageUp)),
        SENTINEL_PAGE_DOWN => (FUNCTIONAL_PAGE_DOWN, Some(LegacyModifierKey::PageDown)),
        SENTINEL_UP => (ARROW_UP, Some(LegacyModifierKey::Up)),
        SENTINEL_DOWN => (ARROW_DOWN, Some(LegacyModifierKey::Down)),
        SENTINEL_LEFT => (ARROW_LEFT, Some(LegacyModifierKey::Left)),
        SENTINEL_RIGHT => (ARROW_RIGHT, Some(LegacyModifierKey::Right)),
        SENTINEL_CLEAR => (0, Some(LegacyModifierKey::Clear)),
        _ => return None,
    })
}
