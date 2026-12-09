use std::cell::Cell;

use super::key_id::{MODIFIER_SHIFT, SYMBOL_KEYS};

/// Caps Lock + Num Lock。
///
/// Kitty 与 xterm 都用 64/128 表示这两个锁定位。它们不影响按键身份，但**并非所有比较
/// 路径**都会屏蔽：
///
/// - 会 `& !LOCK_MASK` 屏蔽：`matches_kitty_sequence`（含其逻辑匹配分支）、
///   `normalize_shifted_letter_identity_codepoint`、`format_key_name_with_modifiers`、
///   `decode_modify_other_keys_printable`；
/// - 不屏蔽：`matches_modify_other_keys` 直接做 `parsed.modifier == expected_modifier`；
///   `matches_printable_modify_other_keys` 的物理比较同样如此，其逻辑比较也只去掉 SHIFT
///   位、保留锁定位；`decode_kitty_printable` 只是把锁定位放进允许集合
///   `KITTY_PRINTABLE_ALLOWED_MODIFIERS`，并不清除它们。
///
/// 后果：带锁定位的 modifyOtherKeys 输入（例如 modifier 为 68 = ctrl|Caps Lock 的
/// `\x1b[27;69;99~`）不会匹配 `ctrl+c`；要屏蔽锁定位必须改走其它匹配路径或修改比较逻辑。
pub(super) const LOCK_MASK: u32 = 64 + 128;

// 内部统一码点约定：可打印字符用 Unicode 码点；方向键与编辑键用负数哨兵，
// 避免与任何真实字符码点冲突（kitty_functional_key_equivalent 会把协议码点折到这些值）。
pub(super) const CODEPOINT_ESCAPE: i32 = 27;
pub(super) const CODEPOINT_TAB: i32 = 9;
pub(super) const CODEPOINT_ENTER: i32 = 13;
pub(super) const CODEPOINT_SPACE: i32 = 32;
pub(super) const CODEPOINT_BACKSPACE: i32 = 127;
/// Numpad Enter (Kitty protocol)。
pub(super) const CODEPOINT_KP_ENTER: i32 = 57414;

pub(super) const ARROW_UP: i32 = -1;
pub(super) const ARROW_DOWN: i32 = -2;
pub(super) const ARROW_RIGHT: i32 = -3;
pub(super) const ARROW_LEFT: i32 = -4;

pub(super) const FUNCTIONAL_DELETE: i32 = -10;
pub(super) const FUNCTIONAL_INSERT: i32 = -11;
pub(super) const FUNCTIONAL_PAGE_UP: i32 = -12;
pub(super) const FUNCTIONAL_PAGE_DOWN: i32 = -13;
pub(super) const FUNCTIONAL_HOME: i32 = -14;
pub(super) const FUNCTIONAL_END: i32 = -15;

/// `KITTY_FUNCTIONAL_KEY_EQUIVALENTS`：Kitty codepoint → 逻辑等价码点。
///
/// 覆盖 Kitty 的小键盘区（57399–57408 → ASCII `0`–`9`）、运算符键与编辑键（57409–57426）。
/// 57414（KP_ENTER）没有映射：Enter 的匹配用 `CODEPOINT_KP_ENTER` 单独处理，本表只表达
/// “小键盘数字/符号/编辑键”。未覆盖的码点返回 `None`，调用方保留原码点。
fn kitty_functional_key_equivalent(codepoint: i32) -> Option<i32> {
    Some(match codepoint {
        57399..=57408 => 48 + (codepoint - 57399), // KP_0..KP_9
        57409 => 46,                               // KP_DECIMAL -> .
        57410 => 47,                               // KP_DIVIDE -> /
        57411 => 42,                               // KP_MULTIPLY -> *
        57412 => 45,                               // KP_SUBTRACT -> -
        57413 => 43,                               // KP_ADD -> +
        57415 => 61,                               // KP_EQUAL -> =
        57416 => 44,                               // KP_SEPARATOR -> ,
        57417 => ARROW_LEFT,
        57418 => ARROW_RIGHT,
        57419 => ARROW_UP,
        57420 => ARROW_DOWN,
        57421 => FUNCTIONAL_PAGE_UP,
        57422 => FUNCTIONAL_PAGE_DOWN,
        57423 => FUNCTIONAL_HOME,
        57424 => FUNCTIONAL_END,
        57425 => FUNCTIONAL_INSERT,
        57426 => FUNCTIONAL_DELETE,
        _ => return None,
    })
}

/// 若码点在 Kitty 的等价表中则换成逻辑码点，否则原样返回。
pub(super) fn normalize_kitty_functional_codepoint(codepoint: i32) -> i32 {
    kitty_functional_key_equivalent(codepoint).unwrap_or(codepoint)
}

/// 把“Shift 按下时上报的大写拉丁字母”折成小写，其余码点原样返回。
///
/// Kitty 在 Shift 按下时可能上报大写码点（`C` = 67），而键标识符里的基键总是小写
/// （`parse_key_id` 会先 `to_lowercase`），所以比较前需要统一身份。只处理 ASCII `A`–`Z`；
/// 锁定位在判断前被去掉，本函数只关心 SHIFT 位。
pub(super) fn normalize_shifted_letter_identity_codepoint(codepoint: i32, modifier: u32) -> i32 {
    let effective_modifier = modifier & !LOCK_MASK;
    if (effective_modifier & MODIFIER_SHIFT) != 0 && (65..=90).contains(&codepoint) {
        return codepoint + 32;
    }
    codepoint
}

pub(super) fn is_symbol_key(ch: char) -> bool {
    SYMBOL_KEYS.contains(&ch)
}

// TS 没有 `isShiftedSymbolKey`：`SHIFTED_SYMBOL_KEYS` 只作为集合常量直接传参
// （`getLogicalShiftedSymbolCandidate(..., SHIFTED_SYMBOL_KEYS)`），因此这里也不需要包装函数。

/// char → 码点（TS `charCodeAt`/`fromCharCode` 只在 BMP 内工作；这里用 `u32` 表示）。
pub(super) fn char_from_codepoint(codepoint: i32) -> Option<char> {
    if !(0..=0x10FFFF).contains(&codepoint) {
        return None;
    }
    char::from_u32(codepoint as u32)
}

fn codepoint_is(allowed: &[char], codepoint: i32) -> bool {
    char_from_codepoint(codepoint).is_some_and(|ch| allowed.contains(&ch))
}

/// `getLogicalShiftedSymbolCandidate(codepoint, modifier, allowed)`。
///
/// 当 Shift 按下、且终端上报的码点属于 `allowed` 中的符号时，返回
/// `(符号本身, 去掉 Shift 的修饰符)`；否则返回 `None`。这是“逻辑匹配”的关键：用户把
/// Shift 当作输入 `+` 的手段，而不是绑定里的修饰符。`allowed` 由调用方选择——
/// Kitty 路径用 `SYMBOL_KEYS`，modifyOtherKeys 路径用 `SHIFTED_SYMBOL_KEYS`。
pub(super) fn get_logical_shifted_symbol_candidate(
    codepoint: Option<i32>,
    modifier: u32,
    allowed: &[char],
) -> Option<(i32, u32)> {
    let codepoint = codepoint?;
    if (modifier & MODIFIER_SHIFT) == 0 {
        return None;
    }
    let normalized_codepoint = normalize_kitty_functional_codepoint(codepoint);
    if !codepoint_is(allowed, normalized_codepoint) {
        return None;
    }
    Some((normalized_codepoint, modifier & !MODIFIER_SHIFT))
}

// =============================================================================
// Legacy 序列

/// Kitty keyboard protocol（flag 2）的事件类型：1 = press、2 = repeat、3 = release。
///
/// flag 2 让终端在 CSI-u 序列的 `:` 后附加事件类型；未协商该 flag 时序列里没有这一组，
/// 解析结果一律按 [`KeyEventType::Press`] 处理（见 `event_type_from_i32`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEventType {
    /// 按下（协议值 1，也是缺省值）。
    Press,
    /// 按住不放产生的自动重复（协议值 2）。
    Repeat,
    /// 松开按键（协议值 3）。
    Release,
}

impl KeyEventType {
    /// TS 的字面量拼写。
    ///
    /// 三个值分别是 `"press"` / `"repeat"` / `"release"`。
    pub fn as_str(self) -> &'static str {
        match self {
            KeyEventType::Press => "press",
            KeyEventType::Repeat => "repeat",
            KeyEventType::Release => "release",
        }
    }
}

/// `parse_kitty_sequence` 的解析结果。
///
/// 码点沿用内部约定：方向键/编辑键是负数哨兵，可打印键与小键盘键仍是协议码点
/// （小键盘数字等还要经过 `normalize_kitty_functional_codepoint` 才与绑定一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ParsedKittySequence {
    pub codepoint: i32,
    /// Shift 按下时终端的移位码点。
    pub shifted_key: Option<i32>,
    /// 标准 PC-101 布局下的键（非拉丁布局时上报）。
    pub base_layout_key: Option<i32>,
    /// 修饰符位掩码，**已经减一**（Kitty 上报的是“掩码 + 1”）。可能仍含 Caps/Num Lock 位。
    pub modifier: u32,
    /// 事件类型；序列未携带时是 `Press`。
    pub event_type: KeyEventType,
}

thread_local! {
    /// TS `_lastEventType` 的移植：`parse_kitty_sequence` 每次成功解析都会写入。
    ///
    /// [`is_key_release`] 与 [`is_key_repeat`] 直接检查输入。
    static LAST_EVENT_TYPE: Cell<KeyEventType> = const { Cell::new(KeyEventType::Press) };
}

/// 判断一条输入序列是否为 Kitty 的“释放”事件（`isKeyRelease`）。
///
/// CSI-u 读取实际事件字段，其他键格式沿用事件标记嗅探。括号粘贴不参与判断。
pub fn is_key_release(data: &str) -> bool {
    if let Some(captures) = match_csi_u(data) {
        return captures.event == Some(3);
    }
    if data.contains("\x1b[200~") {
        return false;
    }
    [":3u", ":3~", ":3A", ":3B", ":3C", ":3D", ":3H", ":3F"]
        .iter()
        .any(|needle| data.contains(needle))
}

/// 判断一条输入序列是否为 Kitty 的“重复”事件（`isKeyRepeat`）。
///
/// CSI-u 读取实际事件字段，其他键格式沿用事件标记嗅探。括号粘贴不参与判断。
pub fn is_key_repeat(data: &str) -> bool {
    if let Some(captures) = match_csi_u(data) {
        return captures.event == Some(2);
    }
    if data.contains("\x1b[200~") {
        return false;
    }
    [":2u", ":2~", ":2A", ":2B", ":2C", ":2D", ":2H", ":2F"]
        .iter()
        .any(|needle| data.contains(needle))
}

/// CSI-u: `codepoint[:shifted[:base]][;mod[:event]][;text[:text...]]`.
pub(super) struct CsiUCaptures<'a> {
    pub(super) codepoint: i32,
    pub(super) shifted_key: Option<i32>,
    base_layout_key: Option<i32>,
    pub(super) modifier: u32,
    event: Option<i32>,
    pub(super) text: Option<&'a str>,
}

fn ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn protocol_number(text: &str) -> Option<i32> {
    if !ascii_digits(text) {
        return None;
    }
    text.parse().ok()
}

/// 协议修饰符为位掩码加一。0、溢出及其他不合法输入一律拒绝。
pub(super) fn protocol_modifier(text: &str) -> Option<u32> {
    if !ascii_digits(text) {
        return None;
    }
    text.parse::<u32>().ok()?.checked_sub(1)
}

pub(super) fn match_csi_u(data: &str) -> Option<CsiUCaptures<'_>> {
    let rest = data.strip_prefix("\x1b[")?.strip_suffix('u')?;
    let mut fields = rest.splitn(3, ';');
    let mut key = fields.next()?.splitn(3, ':');
    let codepoint = protocol_number(key.next()?)?;
    let shifted_key = match key.next() {
        Some(value) if !value.is_empty() => Some(protocol_number(value)?),
        _ => None,
    };
    let base_layout_key = match key.next() {
        Some(value) => Some(protocol_number(value)?),
        None => None,
    };
    let mut modifier_and_event = fields.next().unwrap_or("").splitn(2, ':');
    let modifier = match modifier_and_event.next()? {
        "" => 0,
        value => protocol_modifier(value)?,
    };
    let event = match modifier_and_event.next() {
        Some(value) => Some(protocol_number(value)?),
        None => None,
    };
    let text = match fields.next() {
        Some(value) if value.split(':').all(ascii_digits) => Some(value),
        Some("") | None => None,
        Some(_) => return None,
    };
    Some(CsiUCaptures {
        codepoint,
        shifted_key,
        base_layout_key,
        modifier,
        event,
        text,
    })
}

/// `parseKittySequence(data)`：依次尝试 4 个正则（**顺序不可变**）。
///
/// 四种格式按结尾字符区分：
/// 1. CSI-u：`\x1b[<cp>[:<shifted>[:<base>]][;<mod>[:<event>]][;<text>]u`；
/// 2. 带修饰方向键：`\x1b[1;<mod>[:<event>]A/B/C/D`；
/// 3. 功能键区：`\x1b[<num>[;<mod>][:<event>]~`，但只认 2/3/5/6/7/8；F 键不在这里解析，
///    留给 legacy 表；
/// 4. 带修饰 Home/End：`\x1b[1;<mod>[:<event>]H/F`。
///
/// 命中任一格式且键号可识别时才写 `LAST_EVENT_TYPE` 并返回；功能键区里未映射的键号
/// （例如 `\x1b[15~` 的 15）不返回，而是继续尝试后续 Home/End 匹配器，全部失败时返回
/// `None`。修饰符统一减一（协议的 1 表示无修饰），事件类型缺省为
/// [`KeyEventType::Press`]；返回 `None` 时调用方继续走 legacy 或 modifyOtherKeys 路径。
pub(super) fn parse_kitty_sequence(data: &str) -> Option<ParsedKittySequence> {
    if let Some(captures) = match_csi_u(data) {
        let event_type = event_type_from_i32(captures.event);
        LAST_EVENT_TYPE.with(|cell| cell.set(event_type));
        return Some(ParsedKittySequence {
            codepoint: captures.codepoint,
            shifted_key: captures.shifted_key,
            base_layout_key: captures.base_layout_key,
            modifier: captures.modifier,
            event_type,
        });
    }

    // 带修饰的方向键：`\x1b[1;<mod>A/B/C/D` 或 `\x1b[1;<mod>:<event>A/B/C/D`
    if let Some((mod_value, event, letter)) = match_arrow(data) {
        let event_type = event_type_from_i32(event);
        let codepoint = match letter {
            'A' => ARROW_UP,
            'B' => ARROW_DOWN,
            'C' => ARROW_RIGHT,
            'D' => ARROW_LEFT,
            _ => unreachable!("regex guarantees A/B/C/D"),
        };
        LAST_EVENT_TYPE.with(|cell| cell.set(event_type));
        return Some(ParsedKittySequence {
            codepoint,
            shifted_key: None,
            base_layout_key: None,
            modifier: mod_value,
            event_type,
        });
    }

    // 功能键：`\x1b[<num>~` / `\x1b[<num>;<mod>~` / `\x1b[<num>;<mod>:<event>~`
    if let Some((key_num, mod_value, event)) = match_functional(data) {
        let event_type = event_type_from_i32(event);
        // 只映射 2/3/5/6/7/8。其他数字（例如 15 = F5）得到 None，本分支不返回，
        // 继续尝试 Home/End 匹配器；F 键最终由 legacy 表处理。
        let codepoint = match key_num {
            2 => Some(FUNCTIONAL_INSERT),
            3 => Some(FUNCTIONAL_DELETE),
            5 => Some(FUNCTIONAL_PAGE_UP),
            6 => Some(FUNCTIONAL_PAGE_DOWN),
            7 => Some(FUNCTIONAL_HOME),
            8 => Some(FUNCTIONAL_END),
            _ => None,
        };
        if let Some(codepoint) = codepoint {
            LAST_EVENT_TYPE.with(|cell| cell.set(event_type));
            return Some(ParsedKittySequence {
                codepoint,
                shifted_key: None,
                base_layout_key: None,
                modifier: mod_value,
                event_type,
            });
        }
    }

    // 带修饰的 Home/End：`\x1b[1;<mod>H/F` 或 `\x1b[1;<mod>:<event>H/F`
    if let Some((mod_value, event, letter)) = match_home_end(data) {
        let event_type = event_type_from_i32(event);
        let codepoint = if letter == 'H' {
            FUNCTIONAL_HOME
        } else {
            FUNCTIONAL_END
        };
        LAST_EVENT_TYPE.with(|cell| cell.set(event_type));
        return Some(ParsedKittySequence {
            codepoint,
            shifted_key: None,
            base_layout_key: None,
            modifier: mod_value,
            event_type,
        });
    }

    None
}

/// 把协议的事件数字映射为枚举：2 → [`KeyEventType::Repeat`]、3 →
/// [`KeyEventType::Release`]，其余（包括缺省 `None` 与未知值）都按 Press 处理。
fn event_type_from_i32(event: Option<i32>) -> KeyEventType {
    match event {
        Some(2) => KeyEventType::Repeat,
        Some(3) => KeyEventType::Release,
        _ => KeyEventType::Press,
    }
}

/// `^\x1b\[1;(\d+)(?::(\d+))?([ABCD])$` → `(mod, event, letter)`。
///
/// 只接受固定首参 `1` 的形式 `\x1b[1;<mod>...`；这里的 `1` 是 CSI 的首个参数，
/// 不是修饰符值。
fn match_arrow(data: &str) -> Option<(u32, Option<i32>, char)> {
    let (mod_value, event, letter) = match_trailing_letter_sequence(data, "ABCD")?;
    Some((mod_value, event, letter))
}

/// `^\x1b\[1;(\d+)(?::(\d+))?([HF])$`。
fn match_home_end(data: &str) -> Option<(u32, Option<i32>, char)> {
    match_trailing_letter_sequence(data, "HF")
}

/// `match_arrow` 与 `match_home_end` 的共用实现：解析
/// `\x1b[1;<mod>[:<event>]<letter>`，`letter` 必须在 `letters` 中。
///
/// 修饰符与事件都要求非空且全为 ASCII 数字；`letter` 取最后一个字符，因此中间部分就是
/// `<mod>` 或 `<mod>:<event>`。
fn match_trailing_letter_sequence(data: &str, letters: &str) -> Option<(u32, Option<i32>, char)> {
    let rest = data.strip_prefix("\x1b[1;")?;
    let mut chars = rest.chars();
    let letter = chars.next_back()?;
    if !letters.contains(letter) {
        return None;
    }
    let middle = chars.as_str();
    // middle = `<mod>` 或 `<mod>:<event>`
    let (mod_text, event_text) = match middle.split_once(':') {
        Some((modifier, event)) => (modifier, Some(event)),
        None => (middle, None),
    };
    let mod_value = protocol_modifier(mod_text)?;
    let event = match event_text {
        Some(text) => Some(protocol_number(text)?),
        None => None,
    };
    Some((mod_value, event, letter))
}

/// `^\x1b\[(\d+)(?:;(\d+))?(?::(\d+))?~$` → `(keyNum, mod, event)`。
///
/// 正则的分组顺序是 `<num>[;<mod>][:<event>]`：`<event>` 可以**不带修饰符**直接跟在
/// `:` 后面（`\x1b[2:3~` = insert release，`keys.ts:634-653`），因此先切 `<event>`，
/// 再切 `<mod>`。
fn match_functional(data: &str) -> Option<(i32, u32, Option<i32>)> {
    let rest = data.strip_prefix("\x1b[")?.strip_suffix('~')?;
    let (key_and_mod, event_text) = match rest.split_once(':') {
        Some((key_and_mod, event)) => (key_and_mod, Some(event)),
        None => (rest, None),
    };
    let (key_text, mod_text) = match key_and_mod.split_once(';') {
        Some((key, modifier)) => (key, Some(modifier)),
        None => (key_and_mod, None),
    };
    let key_num = protocol_number(key_text)?;
    let modifier = match mod_text {
        Some(text) => protocol_modifier(text)?,
        None => 0,
    };
    let event = match event_text {
        Some(text) => Some(protocol_number(text)?),
        None => None,
    };
    Some((key_num, modifier, event))
}

/// 判断 `data` 是否表示“`expected_codepoint` + `expected_modifier`”这次按键。
///
/// 依次尝试三种等价性：
/// 1. **物理匹配**：屏蔽锁定位后修饰符相等，且规范化后的码点相等（小键盘码点先折叠，
///    Shift 上报的大写拉丁字母折成小写）；
/// 2. **逻辑匹配**：输入带 Shift 且终端给了 shifted key，而 shifted key 是符号时，把 Shift
///    视为“产生这个符号的手段”而非修饰符（见 `get_logical_shifted_symbol_candidate`）；
/// 3. **base layout 回退**：仅在两者修饰符相等，且已识别的码点不是拉丁字母或已知符号时，
///    用终端上报的 PC-101 键位匹配非拉丁布局（见下方注释）。
///
/// 第 3 步没有把数字列为“权威码点”，这一点与 `format_parsed_key` 不同：数字键也会参与
/// base layout 回退。返回值只表达是否匹配，不区分是哪一步命中的。
pub(super) fn matches_kitty_sequence(
    data: &str,
    expected_codepoint: i32,
    expected_modifier: u32,
) -> bool {
    let Some(parsed) = parse_kitty_sequence(data) else {
        return false;
    };
    let actual_mod = parsed.modifier & !LOCK_MASK;
    let expected_mod = expected_modifier & !LOCK_MASK;

    let normalized_codepoint = normalize_shifted_letter_identity_codepoint(
        normalize_kitty_functional_codepoint(parsed.codepoint),
        parsed.modifier,
    );
    let normalized_expected_codepoint = normalize_shifted_letter_identity_codepoint(
        normalize_kitty_functional_codepoint(expected_codepoint),
        expected_modifier,
    );

    // 物理匹配：主码点与所有上报的修饰符都一致。
    if actual_mod == expected_mod && normalized_codepoint == normalized_expected_codepoint {
        return true;
    }

    // 逻辑匹配：Kitty 把 `+` 这类符号上报为 Shift + 物理键 `=`。绑定写的是产出的符号，
    // 因此消费掉这个隐含的 Shift，同时保留 Ctrl、Alt、Super。物理写法 `shift+=` 仍由上面的
    // 分支匹配。
    if let Some((codepoint, modifier)) =
        get_logical_shifted_symbol_candidate(parsed.shifted_key, actual_mod, &SYMBOL_KEYS)
        && (modifier & !LOCK_MASK) == expected_mod
        && codepoint == normalize_kitty_functional_codepoint(expected_codepoint)
    {
        return true;
    }

    if actual_mod != expected_mod {
        return false;
    }

    // 备用匹配：非拉丁键盘布局时用 base layout key。
    // 这允许 Ctrl+С（西里尔）在终端上报标准 PC-101 布局键时匹配 Ctrl+c（拉丁）。
    //
    // 只有当码点**不是**已识别的拉丁字母（a-z）或符号（/, -, [, ; 等）时才回退到
    // base layout key：码点已识别时它是权威的，与物理键位无关。否则重映射布局（Dvorak、
    // Colemak、xremap 等）会误匹配（Ctrl+K 可能误中 Ctrl+V、Ctrl+/ 可能误中 Ctrl+[）。
    if parsed.base_layout_key == Some(expected_codepoint) {
        let cp = normalized_codepoint;
        let is_latin_letter = (97..=122).contains(&cp);
        let is_known_symbol = char_from_codepoint(cp).is_some_and(is_symbol_key);
        if !is_latin_letter && !is_known_symbol {
            return true;
        }
    }

    false
}
