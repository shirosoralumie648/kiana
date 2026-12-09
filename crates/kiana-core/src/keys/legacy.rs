use super::key_id::*;

// 所以数组保存全部变体，匹配时做包含判断。凡是标注【逐字】的表，拼写都必须与真实终端的
// 按键序列一致，否则行为会漂移。
pub(super) const LEGACY_UP: [&str; 2] = ["\x1b[A", "\x1bOA"];
pub(super) const LEGACY_DOWN: [&str; 2] = ["\x1b[B", "\x1bOB"];
pub(super) const LEGACY_RIGHT: [&str; 2] = ["\x1b[C", "\x1bOC"];
pub(super) const LEGACY_LEFT: [&str; 2] = ["\x1b[D", "\x1bOD"];
pub(super) const LEGACY_HOME: [&str; 4] = ["\x1b[H", "\x1bOH", "\x1b[1~", "\x1b[7~"];
pub(super) const LEGACY_END: [&str; 4] = ["\x1b[F", "\x1bOF", "\x1b[4~", "\x1b[8~"];
pub(super) const LEGACY_INSERT: [&str; 1] = ["\x1b[2~"];
pub(super) const LEGACY_DELETE: [&str; 1] = ["\x1b[3~"];
pub(super) const LEGACY_PAGE_UP: [&str; 2] = ["\x1b[5~", "\x1b[[5~"];
pub(super) const LEGACY_PAGE_DOWN: [&str; 2] = ["\x1b[6~", "\x1b[[6~"];
pub(super) const LEGACY_CLEAR: [&str; 2] = ["\x1b[E", "\x1bOE"];
const LEGACY_F1: [&str; 3] = ["\x1bOP", "\x1b[11~", "\x1b[[A"];
const LEGACY_F2: [&str; 3] = ["\x1bOQ", "\x1b[12~", "\x1b[[B"];
const LEGACY_F3: [&str; 3] = ["\x1bOR", "\x1b[13~", "\x1b[[C"];
const LEGACY_F4: [&str; 3] = ["\x1bOS", "\x1b[14~", "\x1b[[D"];
const LEGACY_F5: [&str; 2] = ["\x1b[15~", "\x1b[[E"];
const LEGACY_F6: [&str; 1] = ["\x1b[17~"];
const LEGACY_F7: [&str; 1] = ["\x1b[18~"];
const LEGACY_F8: [&str; 1] = ["\x1b[19~"];
const LEGACY_F9: [&str; 1] = ["\x1b[20~"];
const LEGACY_F10: [&str; 1] = ["\x1b[21~"];
const LEGACY_F11: [&str; 1] = ["\x1b[23~"];
const LEGACY_F12: [&str; 1] = ["\x1b[24~"];

/// `LEGACY_SHIFT_SEQUENCES`。
const LEGACY_SHIFT_UP: [&str; 1] = ["\x1b[a"];
const LEGACY_SHIFT_DOWN: [&str; 1] = ["\x1b[b"];
const LEGACY_SHIFT_RIGHT: [&str; 1] = ["\x1b[c"];
const LEGACY_SHIFT_LEFT: [&str; 1] = ["\x1b[d"];
const LEGACY_SHIFT_CLEAR: [&str; 1] = ["\x1b[e"];
const LEGACY_SHIFT_INSERT: [&str; 1] = ["\x1b[2$"];
const LEGACY_SHIFT_DELETE: [&str; 1] = ["\x1b[3$"];
const LEGACY_SHIFT_PAGE_UP: [&str; 1] = ["\x1b[5$"];
const LEGACY_SHIFT_PAGE_DOWN: [&str; 1] = ["\x1b[6$"];
const LEGACY_SHIFT_HOME: [&str; 1] = ["\x1b[7$"];
const LEGACY_SHIFT_END: [&str; 1] = ["\x1b[8$"];

/// `LEGACY_CTRL_SEQUENCES`。
const LEGACY_CTRL_UP: [&str; 1] = ["\x1bOa"];
const LEGACY_CTRL_DOWN: [&str; 1] = ["\x1bOb"];
const LEGACY_CTRL_RIGHT: [&str; 1] = ["\x1bOc"];
const LEGACY_CTRL_LEFT: [&str; 1] = ["\x1bOd"];
const LEGACY_CTRL_CLEAR: [&str; 1] = ["\x1bOe"];
const LEGACY_CTRL_INSERT: [&str; 1] = ["\x1b[2^"];
const LEGACY_CTRL_DELETE: [&str; 1] = ["\x1b[3^"];
const LEGACY_CTRL_PAGE_UP: [&str; 1] = ["\x1b[5^"];
const LEGACY_CTRL_PAGE_DOWN: [&str; 1] = ["\x1b[6^"];
const LEGACY_CTRL_HOME: [&str; 1] = ["\x1b[7^"];
const LEGACY_CTRL_END: [&str; 1] = ["\x1b[8^"];

/// `LEGACY_SHIFT_SEQUENCES` 覆盖的键（TS `LegacyModifierKey`）。
///
/// 它只是下面两组“shift / ctrl 变体表”的索引：Alt 与无修饰的序列不走这两张表，所以枚举里
/// 没有 alt 变体。`clear` 虽在枚举中，但 `matches_key` 对它走单独分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LegacyModifierKey {
    Up,
    Down,
    Right,
    Left,
    Clear,
    Insert,
    Delete,
    PageUp,
    PageDown,
    Home,
    End,
}

impl LegacyModifierKey {
    fn shift_sequences(self) -> &'static [&'static str] {
        match self {
            LegacyModifierKey::Up => &LEGACY_SHIFT_UP,
            LegacyModifierKey::Down => &LEGACY_SHIFT_DOWN,
            LegacyModifierKey::Right => &LEGACY_SHIFT_RIGHT,
            LegacyModifierKey::Left => &LEGACY_SHIFT_LEFT,
            LegacyModifierKey::Clear => &LEGACY_SHIFT_CLEAR,
            LegacyModifierKey::Insert => &LEGACY_SHIFT_INSERT,
            LegacyModifierKey::Delete => &LEGACY_SHIFT_DELETE,
            LegacyModifierKey::PageUp => &LEGACY_SHIFT_PAGE_UP,
            LegacyModifierKey::PageDown => &LEGACY_SHIFT_PAGE_DOWN,
            LegacyModifierKey::Home => &LEGACY_SHIFT_HOME,
            LegacyModifierKey::End => &LEGACY_SHIFT_END,
        }
    }

    fn ctrl_sequences(self) -> &'static [&'static str] {
        match self {
            LegacyModifierKey::Up => &LEGACY_CTRL_UP,
            LegacyModifierKey::Down => &LEGACY_CTRL_DOWN,
            LegacyModifierKey::Right => &LEGACY_CTRL_RIGHT,
            LegacyModifierKey::Left => &LEGACY_CTRL_LEFT,
            LegacyModifierKey::Clear => &LEGACY_CTRL_CLEAR,
            LegacyModifierKey::Insert => &LEGACY_CTRL_INSERT,
            LegacyModifierKey::Delete => &LEGACY_CTRL_DELETE,
            LegacyModifierKey::PageUp => &LEGACY_CTRL_PAGE_UP,
            LegacyModifierKey::PageDown => &LEGACY_CTRL_PAGE_DOWN,
            LegacyModifierKey::Home => &LEGACY_CTRL_HOME,
            LegacyModifierKey::End => &LEGACY_CTRL_END,
        }
    }
}

/// `LEGACY_SEQUENCE_KEY_IDS`（**【逐字】**顺序即源码顺序）。
///
/// 只供 [`parse_key`] 的 legacy 识别使用；[`matches_key`] 走的是上面按键拆分的
/// `LEGACY_*` 数组，二者内容有重叠但用途不同。序列互不重复，所以首次命中即唯一命中。
const LEGACY_SEQUENCE_KEY_IDS: [(&str, &str); 57] = [
    ("\x1bOA", "up"),
    ("\x1bOB", "down"),
    ("\x1bOC", "right"),
    ("\x1bOD", "left"),
    ("\x1bOH", "home"),
    ("\x1bOF", "end"),
    ("\x1b[E", "clear"),
    ("\x1bOE", "clear"),
    ("\x1bOe", "ctrl+clear"),
    ("\x1b[e", "shift+clear"),
    ("\x1b[2~", "insert"),
    ("\x1b[2$", "shift+insert"),
    ("\x1b[2^", "ctrl+insert"),
    ("\x1b[3$", "shift+delete"),
    ("\x1b[3^", "ctrl+delete"),
    ("\x1b[[5~", "pageUp"),
    ("\x1b[[6~", "pageDown"),
    ("\x1b[a", "shift+up"),
    ("\x1b[b", "shift+down"),
    ("\x1b[c", "shift+right"),
    ("\x1b[d", "shift+left"),
    ("\x1bOa", "ctrl+up"),
    ("\x1bOb", "ctrl+down"),
    ("\x1bOc", "ctrl+right"),
    ("\x1bOd", "ctrl+left"),
    ("\x1b[5$", "shift+pageUp"),
    ("\x1b[6$", "shift+pageDown"),
    ("\x1b[7$", "shift+home"),
    ("\x1b[8$", "shift+end"),
    ("\x1b[5^", "ctrl+pageUp"),
    ("\x1b[6^", "ctrl+pageDown"),
    ("\x1b[7^", "ctrl+home"),
    ("\x1b[8^", "ctrl+end"),
    ("\x1bOP", "f1"),
    ("\x1bOQ", "f2"),
    ("\x1bOR", "f3"),
    ("\x1bOS", "f4"),
    ("\x1b[11~", "f1"),
    ("\x1b[12~", "f2"),
    ("\x1b[13~", "f3"),
    ("\x1b[14~", "f4"),
    ("\x1b[[A", "f1"),
    ("\x1b[[B", "f2"),
    ("\x1b[[C", "f3"),
    ("\x1b[[D", "f4"),
    ("\x1b[[E", "f5"),
    ("\x1b[15~", "f5"),
    ("\x1b[17~", "f6"),
    ("\x1b[18~", "f7"),
    ("\x1b[19~", "f8"),
    ("\x1b[20~", "f9"),
    ("\x1b[21~", "f10"),
    ("\x1b[23~", "f11"),
    ("\x1b[24~", "f12"),
    ("\x1bf", "alt+right"),
    ("\x1bp", "alt+up"),
    ("\x1bn", "alt+down"),
];

/// 在 `LEGACY_SEQUENCE_KEY_IDS` 里线性查找输入对应的键标识符。
pub(super) fn legacy_sequence_key_id(data: &str) -> Option<&'static str> {
    LEGACY_SEQUENCE_KEY_IDS
        .iter()
        .find(|(sequence, _)| *sequence == data)
        .map(|(_, id)| *id)
}

pub(super) fn matches_legacy_sequence(data: &str, sequences: &[&str]) -> bool {
    sequences.contains(&data)
}

/// 仅当修饰符**恰好**是 shift 或 ctrl 时，查 `key` 对应的变体表；其他值直接 false。
///
/// 这些是 rxvt 风格的 `\x1b[a` / `\x1bOa` 序列（见测试 `matches_rxvt_modifier_sequences`），
/// 与 CSI 数字形式（如 `\x1b[1;5D`）在不同分支处理。
pub(super) fn matches_legacy_modifier_sequence(
    data: &str,
    key: LegacyModifierKey,
    modifier: u32,
) -> bool {
    if modifier == MODIFIER_SHIFT {
        return matches_legacy_sequence(data, key.shift_sequences());
    }
    if modifier == MODIFIER_CTRL {
        return matches_legacy_sequence(data, key.ctrl_sequences());
    }
    false
}

// =============================================================================
// Kitty 协议解析

/// 是否是 Windows Terminal 会话：设置了 `WT_SESSION`，且 `SSH_CONNECTION`、`SSH_CLIENT`、
/// `SSH_TTY` 都未设置。
///
/// 这是判断原始 0x08 语义的启发式。每次调用都重新读取环境变量，不做缓存。
pub(super) fn is_windows_terminal_session() -> bool {
    env_is_set("WT_SESSION")
        && !env_is_set("SSH_CONNECTION")
        && !env_is_set("SSH_CLIENT")
        && !env_is_set("SSH_TTY")
}

/// `Boolean(process.env[name])`：空字符串为 false。
fn env_is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// 原始 0x08（BS）在 legacy 终端里有歧义。
///
/// - Windows Terminal 用它表示 Ctrl+Backspace；
/// - 某些 legacy 终端与 tmux 用它表示普通 Backspace。
///
/// 只要能拿到显式的 Kitty / CSI-u / modifyOtherKeys 序列就优先用它们；只有原始 BS 字节
/// 才走 Windows Terminal 的启发式。
///
/// 具体规则：`0x7f` 永远只按“无修饰的 Backspace”匹配；`0x08` 在 Windows Terminal 会话
/// 按 Ctrl+Backspace，其他环境按无修饰 Backspace。其他修饰符组合一律不匹配。
pub(super) fn matches_raw_backspace(data: &str, expected_modifier: u32) -> bool {
    if data == "\x7f" {
        return expected_modifier == 0;
    }
    if data != "\x08" {
        return false;
    }
    if is_windows_terminal_session() {
        expected_modifier == MODIFIER_CTRL
    } else {
        expected_modifier == 0
    }
}

// =============================================================================
// 通用键匹配
// =============================================================================

/// 取键对应的控制字符。
///
/// 使用通用公式 `code & 0x1f`（屏蔽到低 5 位）。适用于字母 a-z（1-26）、
/// 符号 `[\]_`（27、28、29、31）；`-` 与 `_` 是同一物理键，因此映射到 31。
///
/// 其他字符（数字、`/`、`;` 等）返回 `None`：本实现没有为它们的 Ctrl 组合定义 legacy
/// 控制字节，只能靠 CSI-u / modifyOtherKeys 识别。
pub(super) fn raw_ctrl_char(key: char) -> Option<char> {
    let lower = key.to_ascii_lowercase();
    let code = lower as u32;
    if (97..=122).contains(&code) || lower == '[' || lower == '\\' || lower == ']' || lower == '_' {
        return char::from_u32(code & 0x1f);
    }
    if lower == '-' {
        return char::from_u32(31);
    }
    None
}

pub(super) fn is_digit_key(key: char) -> bool {
    key.is_ascii_digit()
}

/// 比较 modifyOtherKeys 序列与“可打印字符 + 修饰符”，支持 Shift 符号的逻辑匹配。
/// 功能键哨兵 → 对应的 legacy 变体表；非功能键返回 `None`。
///
/// 这些表用于 `matches_key` 的功能键分支与 `special_key_codepoint` 的合法性判断；
/// `parse_key` 使用独立的 `LEGACY_SEQUENCE_KEY_IDS` 表（内容有重叠）识别 legacy 序列，
/// 不调用本函数。Kitty 的 CSI-u 路径没有功能键支持。
pub(super) fn function_key_sequences(key: char) -> Option<&'static [&'static str]> {
    Some(match key {
        SENTINEL_F1 => &LEGACY_F1,
        SENTINEL_F2 => &LEGACY_F2,
        SENTINEL_F3 => &LEGACY_F3,
        SENTINEL_F4 => &LEGACY_F4,
        SENTINEL_F5 => &LEGACY_F5,
        SENTINEL_F6 => &LEGACY_F6,
        SENTINEL_F7 => &LEGACY_F7,
        SENTINEL_F8 => &LEGACY_F8,
        SENTINEL_F9 => &LEGACY_F9,
        SENTINEL_F10 => &LEGACY_F10,
        SENTINEL_F11 => &LEGACY_F11,
        SENTINEL_F12 => &LEGACY_F12,
        _ => return None,
    })
}
