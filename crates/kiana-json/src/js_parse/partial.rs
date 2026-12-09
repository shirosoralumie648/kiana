//! 基于 `partial-json@0.1.7`（MIT, © Muspi Merol）的部分 JSON 解析。
//!
//! 容器通过显式栈构建。允许容器不完整时，无法继续读取的帧返回已收集的内容。
//! 流式入口在字符串 token 内修复裸控制字符及非法转义，数字和转义的截断仅在
//! 当前 token 范围内进行。对象键按 JS 枚举顺序排列，并保留 "__proto__"。
//!
//! 非有限数在 Rust 中落为 [`serde_json::Value::Null`]。[`PartialKind`] 只标注顶层值，
//! 以便流式入口区分非有限数与 `null` 字面量。

use serde_json::Value;

use crate::js_num::is_js_whitespace;

use self::errors::PartialError;
use super::NumberMode;

/// `partial-json` 的 `Allow` 位掩码（`dist/options.js` 逐项对应）。
///
/// 每一位表示「该类型允许不完整」；判断统一写成 `allow & bit != 0`。例如
/// `allow::ALL & !allow::STR` 表示「其余类型仍可部分解析，但字符串必须完整」。
/// 位值是公开契约（fixture 与测试锁定），不要重排或合并。
pub mod allow {
    /// allow partial strings like `"hello \u12` to be parsed as `"hello "`
    pub const STR: u32 = 0b000000001;
    /// allow partial numbers like `123.` to be parsed as `123`
    pub const NUM: u32 = 0b000000010;
    /// allow partial arrays like `[1, 2,` to be parsed as `[1, 2]`
    pub const ARR: u32 = 0b000000100;
    /// allow partial objects like `{"a": 1, "b":` to be parsed as `{"a": 1}`
    pub const OBJ: u32 = 0b000001000;
    /// allow `nu` to be parsed as `null`
    pub const NULL: u32 = 0b000010000;
    /// allow `tr` to be parsed as `true`, and `fa` to be parsed as `false`
    pub const BOOL: u32 = 0b000100000;
    /// allow `Na` to be parsed as `NaN`
    pub const NAN: u32 = 0b001000000;
    /// allow `Inf` to be parsed as `Infinity`
    pub const INFINITY: u32 = 0b010000000;
    /// allow `-Inf` to be parsed as `-Infinity`
    pub const _INFINITY: u32 = 0b100000000;

    /// `INFINITY | _INFINITY`：允许 `Inf`/`-Inf` 这类不完整写法。
    pub const INF: u32 = INFINITY | _INFINITY;
    /// 所有特殊字面量的不完整形式：`null`/`true`/`false`/`NaN`/`±Infinity`。
    pub const SPECIAL: u32 = NULL | BOOL | INF | NAN;
    /// 所有原子类型：字符串、数字与特殊字面量（不含数组/对象）。
    pub const ATOM: u32 = STR | NUM | SPECIAL;
    /// 容器类型：数组与对象。
    pub const COLLECTION: u32 = ARR | OBJ;
    /// 全部类型（9 个位全开，数值 511）；`ALLOW_ALL` 是它的别名。
    pub const ALL: u32 = ATOM | COLLECTION;
}

/// `Allow.ALL`（`parseStreamingJson` 使用的默认值）。
///
/// 与 `allow::ALL` 是同一个常量（511）；测试直接断言其数值为 511。
pub use allow::ALL as ALLOW_ALL;

/// 错误分类（对应 TS 的三个异常类）。
///
pub mod errors;

/// 解析可能不完整的第一个 JSON 值。
///
/// 输入首尾按 ECMAScript 空白（含 BOM）裁剪，空输入返回
/// [`errors::PartialErrorKind::Plain`]。每类值是否允许不完整由 [`allow`] 位掩码决定。
/// 容器若遇错误且自身允许不完整，则返回已收集的内容。
///
/// 字符串、字面量和容器允许尾随内容。顶层数字会检查整个输入，仅在允许部分数字时
/// 尝试去掉不完整的小数或指数后缀。兼容消息保留裁剪后文本的零起点 UTF-16 游标，
/// 结构化位置采用原始输入中从 1 开始的行列。
pub fn parse(input: &str, allow: u32) -> Result<Value, PartialError> {
    parse_tagged(input, allow).map(|(value, _)| value)
}

/// 便捷入口，等价于 `parse(input, ALLOW_ALL)`。
pub fn parse_partial(input: &str) -> Result<Value, PartialError> {
    parse(input, ALLOW_ALL)
}

/// 解析可能不完整的第一个 JSON 值，保留原生整数和对象键的输入顺序。
///
/// `allow` 的用法与 [`parse`] 相同。完整 `i64` 和 `u64` 整数字面量按
/// [`super::parse_native`] 的规则解码。
pub fn parse_native(input: &str, allow: u32) -> Result<Value, PartialError> {
    parse_tagged_impl(input, allow, false, NumberMode::Native).map(|(value, _)| value)
}

/// 便捷入口，等价于 `parse_native(input, ALLOW_ALL)`。
pub fn parse_partial_native(input: &str) -> Result<Value, PartialError> {
    parse_native(input, ALLOW_ALL)
}

/// `partial-json` 结果的「JS 类型」补充：Rust 的 `Value` 无法区分 null 字面量与
/// 非有限数（`NaN`/`±Infinity` 都落为 `null`），但 TS 的 `result ?? {}` 只替换前者。
///
/// 只由 [`parse_tagged`]/[`parse_partial_tagged`] 返回；普通 [`parse`]/[`parse_partial`]
/// 的 `Value` 无法区分这两种情况，需要区分时必须改用带标注入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialKind {
    /// 普通 JSON 值（含 null 字面量）。
    Value,
    /// `NaN`/`Infinity`/`-Infinity`（Rust 侧落为 `Value::Null`，但 JS 是 number）。
    NonFiniteNumber,
}

/// 带类型标注的 `parse_partial`，可区分 `null` 与非有限数。
///
/// 等价于 `parse_tagged(input, ALLOW_ALL)`，错误语义与 [`parse_partial`] 相同。
pub fn parse_partial_tagged(input: &str) -> Result<(Value, PartialKind), PartialError> {
    parse_tagged(input, ALLOW_ALL)
}

/// 带类型标注的 `parse`。
///
/// 返回 `(value, kind)`，其中 `kind == PartialKind::NonFiniteNumber` 表示顶层结果在 JS
/// 里是非有限数（本实现存成 `Value::Null`）。判定条件是「整棵树出现过非有限数**且**
/// 顶层值为 null」，因此 `[Infinity]` 仍是 `Value`，`null` 字面量也不会被误判。
///
/// 裁剪、`allow` 语义与错误类型都与 [`parse`] 相同。
pub fn parse_tagged(input: &str, allow: u32) -> Result<(Value, PartialKind), PartialError> {
    parse_tagged_impl(input, allow, false, NumberMode::JavaScript)
}

/// 流式入口在容器回填之前修复字符串，并保留未闭合字符串内的尾部空白。
pub(super) fn parse_streaming_tagged(
    input: &str,
    mode: NumberMode,
) -> Result<(Value, PartialKind), PartialError> {
    parse_tagged_impl(input, ALLOW_ALL, true, mode)
}

fn parse_tagged_impl(
    input: &str,
    allow: u32,
    repair_strings: bool,
    mode: NumberMode,
) -> Result<(Value, PartialKind), PartialError> {
    let without_leading_whitespace = input.trim_start_matches(is_js_whitespace);
    let trimmed = without_leading_whitespace.trim_end_matches(is_js_whitespace);
    if trimmed.is_empty() {
        return Err(PartialError::empty_input(input));
    }
    let mut units: Vec<u16> = trimmed.encode_utf16().collect();
    let len = units.len();
    if repair_strings {
        units.extend(without_leading_whitespace[trimmed.len()..].encode_utf16());
    }
    let mut parser = Parser {
        units,
        len,
        index: 0,
        allow,
        non_finite: false,
        repair_strings,
        mode,
    };
    let value = parser.parse_any().map_err(|error| {
        let leading_len = input.len() - without_leading_whitespace.len();
        error.in_source(input, input[..leading_len].encode_utf16().count())
    })?;
    // `non_finite` 是整棵树上的记录，但只有**顶层**结果是非有限数时才会落成
    // `Value::Null` 且不是 JS 的 `null`（`[Infinity]` 是数组，不会被 `??` 替换）。
    let kind = if parser.non_finite && value.is_null() {
        PartialKind::NonFiniteNumber
    } else {
        PartialKind::Value
    };
    Ok((value, kind))
}

/// 容器种类（`parseObj` / `parseArr`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerKind {
    /// `{ ... }`。
    Object,
    /// `[ ... ]`。
    Array,
}

/// `parse_any` 的结果：原子值或「刚消费开括号、待压栈的容器」。
enum AnyEntry {
    /// 完整原子值，调用方可直接使用。
    Value(Value),
    /// 容器：开括号已消费，但内容尚未解析；调用方负责压入 `parse_container` 的栈。
    Container(ContainerKind),
}

/// 显式栈里的一个容器帧。
///
/// 帧只保存「构建中的容器 + 该层解析阶段」，不保存子帧的中间状态；子容器完成时通过
/// `FrameStep::Return` 把值交回父帧。这样任意深度的解析都只占用一个 `Vec<Frame>`，
/// 不消耗调用栈。
enum Frame {
    Object {
        /// 已解析的键值。
        obj: serde_json::Map<String, Value>,
        /// 已读到、等待值的键（`ObjState::Value` 时必为 `Some`，其余状态为 `None`）。
        key: Option<String>,
        /// 该对象当前的解析阶段。
        state: ObjState,
    },
    Array {
        /// 已收集的元素，顺序与输入一致。
        arr: Vec<Value>,
    },
}

impl Frame {
    /// 刚消费开括号时的初始帧：对象处于 `Open`（尚未跳过 `{` 后的空白），数组为空。
    fn new(kind: ContainerKind) -> Self {
        match kind {
            ContainerKind::Object => Frame::Object {
                obj: serde_json::Map::new(),
                key: None,
                state: ObjState::Open,
            },
            ContainerKind::Array => Frame::Array { arr: Vec::new() },
        }
    }
}

/// 对象帧的阶段：`Open` 是刚消费 `{`（TS 里 `parseObj` 的 `skipBlank()` 尚未执行），
/// `Key` 等待下一个键，`Value` 已读完键与冒号、等待值。
///
/// 转换：`Open -> Key -> Value -> Key -> ...`；`Key` 时读到 `}` 直接结束对象；
/// `Value` 时取值失败由 `frame_error` 决定返回部分对象还是收尾错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjState {
    /// 刚消费 `{`；下一次 `advance_frame` 会先 `skip_blank`，再转入 `Key`。
    Open,
    /// 等待下一个键（也可能紧接着 `}` 结束对象）。
    Key,
    /// 已读完键与冒号，等待 `parse_any_entry` 提供值。
    Value,
}

/// 栈顶容器的一步推进结果。
///
/// `advance_frame` 会产生任意一种；`WantValue` 由 `parse_container` 消费（取下一个值后
/// 用 `accept_value` 回填），其余两种交给 `deliver` 沿栈冒泡。
enum FrameStep {
    /// 容器已完整结束（含「部分完成」），把值交还父帧。
    Return(Value),
    /// 需要下一个值：主循环调用 `parse_any_entry` 后 `accept_value` 回填。
    WantValue,
    /// `Allow` 缺位：把该层的收尾错误向上抛。
    Fail(PartialError),
}

/// 一次解析的可变状态（对应 TS `_parseJSON` 闭包里的 `index` 与 `allow`）。
///
/// 所有读写都按 UTF-16 code unit 进行；`index` 只增不减。注意字面量分支会一次前进
/// 固定长度（3/4/5/8/9），游标可能越过输入末尾，因此每次读取都必须走
/// `char_at`/`current` 的 `Option` 边界检查。
struct Parser {
    /// UTF-16 输入，流式模式在字符串扫描时也会读取尾部空白。
    units: Vec<u16>,
    /// 截去尾部 ECMAScript 空白后的长度。
    len: usize,
    /// 当前游标（code unit 下标）；见结构体文档，可能暂时超过 `units.len()`。
    index: usize,
    /// 「允许部分解析」的位掩码快照，来自公开入口的 `allow` 参数。
    allow: u32,
    /// 结果里出现过 `NaN`/`±Infinity`（它们在 Rust 侧落为 null，但 JS 里是 number）。
    non_finite: bool,
    repair_strings: bool,
    mode: NumberMode,
}

impl Parser {
    fn len(&self) -> usize {
        self.len
    }

    fn char_at(&self, i: usize) -> Option<u16> {
        self.units[..self.len].get(i).copied()
    }

    /// `jsonString[index]`（越界为 `undefined`）。
    fn current(&self) -> Option<u16> {
        self.char_at(self.index)
    }

    /// `jsonString.substring(index, index + n) === prefix`。
    ///
    /// 调用点只传 JSON 关键字，因此 `prefix` 必须是 ASCII；实现逐字节转成 UTF-16
    /// code unit 比较，输入不足 `prefix` 长度时返回 `false`。
    fn starts_with_at(&self, prefix: &str) -> bool {
        for (i, b) in (self.index..).zip(prefix.bytes()) {
            if self.char_at(i) != Some(u16::from(b)) {
                return false;
            }
        }
        true
    }

    /// `prefix.startsWith(jsonString.substring(index))`，即剩余内容是前缀的前缀。
    ///
    /// 按 UTF-16 code unit 比较：经 `u as u8 as char` 折成 Latin-1 会把 U+016E 之类
    /// 截断成 `n`，从而误判成 `null` 的前缀。
    fn remaining_is_prefix_of(&self, literal: &str) -> bool {
        let remaining = &self.units[self.index.min(self.len())..self.len()];
        let target: Vec<u16> = literal.encode_utf16().collect();
        remaining.len() <= target.len() && target[..remaining.len()] == *remaining
    }

    /// 构造 `Partial` 错误，并在消息末尾追加当前游标的 ` at position N`。
    ///
    /// `index` 是 UTF-16 code unit 游标（不是行列号）；`Syntax` 种类不经过这里。
    fn mark_partial(&self, msg: &str) -> PartialError {
        PartialError::partial(format!("{msg} at position {}", self.index))
            .at_offset(self.index.min(self.units.len()))
    }

    /// 构造 `Malformed` 错误，追加 ` at position N`；消息通常以 `SyntaxError: ` 开头。
    fn throw_malformed(&self, msg: &str) -> PartialError {
        PartialError::malformed(format!("{msg} at position {}", self.index))
            .at_offset(self.index.min(self.units.len()))
    }

    /// 解析输入中的第一个值（模块的两个公开入口都在 `index == 0` 时调用它）。
    ///
    /// 原子值直接返回；容器交给 `parse_container`。容器结果返回前会做一次全树
    /// `reorder_in_place`，让对象键的迭代序等于 JS 枚举序；原子值不需要重排。
    /// 本函数只解析输入中的第一个值，不检查其后是否还有内容（部分解析的既有契约）。
    fn parse_any(&mut self) -> Result<Value, PartialError> {
        match self.parse_any_entry()? {
            AnyEntry::Value(value) => Ok(value),
            AnyEntry::Container(kind) => {
                let mut value = self.parse_container(kind)?;
                // TS 的 `parseObj` 构建的是普通 JS 对象：枚举序是「整数索引键升序 + 其余插入序」，
                // 每一层都如此（`Object.keys` / `Map` 迭代 / `JSON.stringify` 都按它）。
                // `serde_json` 的 `Map` 只保插入序，因此返回前就地重排（显式栈，任意深度）。
                if self.mode == NumberMode::JavaScript {
                    crate::js_object::reorder_in_place(&mut value);
                }
                Ok(value)
            }
        }
    }

    /// 扫描单个字符串 token，未闭合时只截掉当前 token 末尾不完整的转义。
    fn parse_str(&mut self) -> Result<Value, PartialError> {
        let start = self.index;
        self.index += 1;
        let mut last_escape = None;
        while let Some(&unit) = self.units.get(self.index) {
            match unit {
                0x22 => {
                    self.index += 1;
                    let token = self.slice(start, self.index);
                    return self.parse_string_token(&token).map_err(|err| {
                        let cause = PartialError::syntax_at(err, &token, start, self.index);
                        self.malformed_syntax(cause)
                    });
                }
                0x5c => {
                    last_escape = Some(self.index);
                    self.index += 1;
                    if self.index < self.units.len() {
                        self.index += 1;
                    }
                }
                _ => self.index += 1,
            }
        }

        if self.allow & allow::STR == 0 {
            return Err(self.mark_partial("Unterminated string literal"));
        }
        let end = last_escape
            .filter(|&at| incomplete_string_escape(&self.units[at..self.index]))
            .unwrap_or(self.index);
        let mut token = self.slice(start, end);
        token.push('"');
        self.parse_string_token(&token)
            .map_err(|err| PartialError::syntax_at(err, &token, start, end))
    }

    fn parse_string_token(&self, token: &str) -> Result<Value, super::ParseError> {
        if self.repair_strings {
            super::parse_with_repair(token)
        } else {
            super::parse(token)
        }
    }

    /// 将已识别的 token 转回 UTF-8。
    fn slice(&self, start: usize, end: usize) -> String {
        let len = self.units.len();
        String::from_utf16_lossy(&self.units[start.min(len)..end.min(len)])
    }

    /// `markPartialJSON("Expected '}' at end of object")`。
    fn expected_close_brace(&self) -> PartialError {
        self.mark_partial("Expected '}' at end of object")
    }

    fn malformed_syntax(&self, cause: PartialError) -> PartialError {
        self.throw_malformed(&format!("SyntaxError: {}", cause.message))
            .with_cause(cause)
    }

    // -- 容器：显式栈（TS 递归；Rust 固定栈在约 1.6 万层会 abort，见 ARCHITECTURE §8 第 33 条） --

    /// 取一个值：原子直接返回，容器返回 [`AnyEntry::Container`] 由调用方压栈。
    ///
    /// 与 TS `parseAny` 逐句对应；容器分支只消费开括号，帧的后续推进交给
    /// [`Self::advance_frame`]（TS 里 `parseObj`/`parseArr` 第一行的 `index++`）。
    ///
    /// 判定顺序固定：`"`、`{`、`[`，然后 `null`/`true`/`false`/`Infinity`/`-Infinity`/
    /// `NaN`，最后才是数字。关键字先做完整匹配，再按 `Allow` 做「剩余文本是关键字前缀」
    /// 的匹配；前缀匹配只要求剩余长度小于关键字长度（`-Infinity` 另要求剩余至少 2 个
    /// code unit），命中后游标一次前进关键字长度（可能越过输入末尾），交出的仍是完整值。
    ///
    /// 本函数自己先 `skip_blank`，调用方无需预跳空白；到输入末尾时报 `Partial`
    /// 「Unexpected end of input」。
    fn parse_any_entry(&mut self) -> Result<AnyEntry, PartialError> {
        self.skip_blank();
        if self.index >= self.len() {
            return Err(self.mark_partial("Unexpected end of input"));
        }
        match self.current() {
            Some(c) if c == u16::from(b'"') => return self.parse_str().map(AnyEntry::Value),
            Some(c) if c == u16::from(b'{') => {
                self.index += 1; // skip initial brace
                return Ok(AnyEntry::Container(ContainerKind::Object));
            }
            Some(c) if c == u16::from(b'[') => {
                self.index += 1; // skip initial bracket
                return Ok(AnyEntry::Container(ContainerKind::Array));
            }
            _ => {}
        }
        // 上方已检查过 index < len，这里可以安全相减。
        let remaining = self.len() - self.index;
        // 关键字短路：完整匹配优先；前缀匹配只在 Allow 位打开且剩余长度不足时生效。
        // null
        if self.starts_with_at("null")
            || (self.allow & allow::NULL != 0
                && remaining < 4
                && self.remaining_is_prefix_of("null"))
        {
            self.index += 4;
            return Ok(AnyEntry::Value(Value::Null));
        }
        if self.starts_with_at("true")
            || (self.allow & allow::BOOL != 0
                && remaining < 4
                && self.remaining_is_prefix_of("true"))
        {
            self.index += 4;
            return Ok(AnyEntry::Value(Value::Bool(true)));
        }
        if self.starts_with_at("false")
            || (self.allow & allow::BOOL != 0
                && remaining < 5
                && self.remaining_is_prefix_of("false"))
        {
            self.index += 5;
            return Ok(AnyEntry::Value(Value::Bool(false)));
        }
        if self.mode == NumberMode::JavaScript
            && let Some(value) = self.parse_non_finite(remaining)
        {
            return Ok(AnyEntry::Value(value));
        }
        self.parse_num().map(AnyEntry::Value)
    }

    fn parse_non_finite(&mut self, remaining: usize) -> Option<Value> {
        for (literal, flag, min_prefix_len) in [
            ("Infinity", allow::INFINITY, 1),
            ("-Infinity", allow::_INFINITY, 2),
            ("NaN", allow::NAN, 1),
        ] {
            if self.starts_with_at(literal)
                || (self.allow & flag != 0
                    && (min_prefix_len..literal.len()).contains(&remaining)
                    && self.remaining_is_prefix_of(literal))
            {
                self.index += literal.len();
                self.non_finite = true;
                return Some(Value::Null);
            }
        }
        None
    }

    /// 推进栈顶容器一步，对应 TS 里 `parseObj`/`parseArr` 的一次循环迭代。
    ///
    /// # 状态机（对象）
    /// `Open` 只在第一次迭代出现：先 `skip_blank`（TS 在循环前调一次），随后转为 `Key`。
    /// 之后每次迭代：
    /// 1. 当前是 `}`：消费并 `Return` 已完成对象；
    /// 2. `skip_blank` 后已到输入末尾且 `allow::OBJ` 打开：`Return` 部分对象；
    /// 3. 解析键（复用 `parse_str`）、跳过冒号，状态转 `Value`，返回 `WantValue`。
    ///
    /// 第 3 步的冒号是**无条件** `index += 1`（TS 同样不校验），因此 `{"a" 1}` 会把键后
    /// 第一个非空白字符 `1` 当作冒号吞掉，随后在 `}` 处取值失败，结果由 `frame_error`
    /// 决定（`Allow.OBJ` 打开时得到空对象）。
    ///
    /// # 数组
    /// 数组没有循环前的 `skip_blank`：当前是 `]` 就消费并 `Return`，否则 `WantValue`。
    /// 空白与逗号由 `accept_value` 统一处理。
    ///
    /// # 失败
    /// 键解析失败时，本函数直接调用 `frame_error`，由该层 `Allow` 位决定部分返回还是
    /// `Fail`；等待值时的失败由 `parse_container` 走同一个 `frame_error`。
    fn advance_frame(&mut self, frame: &mut Frame) -> FrameStep {
        match frame {
            Frame::Object { obj, key, state } => {
                if *state == ObjState::Open {
                    // TS: `parseObj` 在循环前先 `skipBlank()`。
                    self.skip_blank();
                    *state = ObjState::Key;
                }
                // TS: `while (jsonString[index] !== "}")`
                if self.current() == Some(u16::from(b'}')) {
                    self.index += 1; // skip final brace
                    return FrameStep::Return(Value::Object(std::mem::take(obj)));
                }
                self.skip_blank();
                if self.index >= self.len() && self.allow & allow::OBJ != 0 {
                    return FrameStep::Return(Value::Object(std::mem::take(obj)));
                }
                let parsed_key = match self.parse_str() {
                    Ok(Value::String(s)) => s,
                    // `JSON.parse` 一个带引号的子串永远是字符串；非字符串只可能是防御分支。
                    Ok(_) => String::new(),
                    Err(e) => return self.frame_error(frame, e),
                };
                self.skip_blank();
                // TS 同样不校验这一个字符确实是 ':'，直接吞掉。
                self.index += 1; // skip colon
                *key = Some(parsed_key);
                *state = ObjState::Value;
                FrameStep::WantValue
            }
            Frame::Array { arr } => {
                // TS: `while (jsonString[index] !== "]")`（数组没有循环前的 skipBlank）
                if self.current() == Some(u16::from(b']')) {
                    self.index += 1; // skip final bracket
                    return FrameStep::Return(Value::Array(std::mem::take(arr)));
                }
                FrameStep::WantValue
            }
        }
    }

    /// 把一个已完成的值交给栈顶容器（TS 的 `obj[key] = value` / `arr.push(value)`，随后
    /// `skipBlank(); if (jsonString[index] === ",") index++`）。
    ///
    /// 不变量：对象帧调用时必须处于 `Value` 状态且 `key` 为 `Some`（`expect` 的前提）；
    /// 返回后对象状态变回 `Key`，数组状态不变。逗号后的空白不在这里跳过，留给下一次
    /// `advance_frame`/`parse_any_entry` 处理（与 TS 的循环条件一致）。
    ///
    /// JS 语义细节：
    /// - 重复键走 `Map::insert`：值被覆盖、位置保持第一次插入的位置（JS 的
    ///   `obj[key] = value` 同样不改变已有键的枚举位置）；
    /// - `__proto__` 是普通键，和严格解析一致。
    fn accept_value(&mut self, frame: &mut Frame, value: Value) {
        match frame {
            Frame::Object { obj, key, state } => {
                let key = key.take().expect("key is pending when a value arrives");
                obj.insert(key, value);
                *state = ObjState::Key;
            }
            Frame::Array { arr } => arr.push(value),
        }
        self.skip_blank();
        if self.current() == Some(u16::from(b',')) {
            self.index += 1; // skip comma
        }
    }

    /// 帧内错误：`Allow` 命中时返回已收集的部分容器，否则转成该层的收尾错误。
    ///
    /// 保留 TS 的 `Expected '}'` / `Expected ']'` 兼容文本，同时暴露原始错误链。
    fn frame_error(&self, frame: &mut Frame, err: PartialError) -> FrameStep {
        match frame {
            Frame::Object { obj, .. } => {
                if self.allow & allow::OBJ != 0 {
                    FrameStep::Return(Value::Object(std::mem::take(obj)))
                } else {
                    FrameStep::Fail(self.expected_close_brace().with_cause(err))
                }
            }
            Frame::Array { arr } => {
                if self.allow & allow::ARR != 0 {
                    FrameStep::Return(Value::Array(std::mem::take(arr)))
                } else {
                    FrameStep::Fail(
                        self.mark_partial("Expected ']' at end of array")
                            .with_cause(err),
                    )
                }
            }
        }
    }

    /// 把 `Return`/`Fail` 冒泡到父帧；返回 `Some` 表示整棵树已有结果（完成或最终错误）。
    ///
    /// - `Return`：弹出当前帧。栈空则返回 `Some(value)`；否则用 `accept_value` 把值回填
    ///   父帧并返回 `None`，主循环继续推进父帧。
    /// - `Fail`：弹出当前帧。栈空则返回 `Err`；否则交给父帧的 `frame_error` 重新判断
    ///   （父层 `Allow` 打开时可能把子层错误降级为部分结果），循环直到栈空或出现 `Return`。
    ///
    /// `WantValue` 不会传给本函数（调用方只传 `Return`/`Fail`），故为 `unreachable!`。
    fn deliver(
        &mut self,
        stack: &mut Vec<Frame>,
        step: FrameStep,
    ) -> Result<Option<Value>, PartialError> {
        let mut step = step;
        loop {
            match step {
                FrameStep::Return(value) => {
                    stack.pop();
                    match stack.last_mut() {
                        None => return Ok(Some(value)),
                        Some(parent) => {
                            self.accept_value(parent, value);
                            return Ok(None);
                        }
                    }
                }
                FrameStep::Fail(err) => {
                    stack.pop();
                    match stack.last_mut() {
                        None => return Err(err),
                        Some(parent) => step = self.frame_error(parent, err),
                    }
                }
                FrameStep::WantValue => unreachable!("deliver only receives Return/Fail"),
            }
        }
    }

    /// `parseAny` 的完整实现（显式栈版）。
    ///
    /// 语义与 TS 的互相递归逐句对应：容器帧需要值时主循环取出下一个值再交还父帧；子容器
    /// 完成（或部分完成）后作为普通值回填；错误逐层经过父帧的 `catch`。
    ///
    /// 终止性：每次 `WantValue` 要么由 `parse_any_entry` 消费至少一个 code unit 后交出值/
    /// 压栈，要么以错误结束并交给 `frame_error` 决定「返回部分结果」或「抛错」；`Return`/
    /// `Fail` 只会弹栈或直接返回。栈深不超过输入的嵌套层数，因此循环必然结束。
    ///
    /// 解析循环使用显式栈并施加 `super::MAX_DEPTH = 512` 最大嵌套深度上限
    /// （超出即返回 `"JSON nesting limit exceeded"`），避免深层输入触发析构栈溢出。
    fn parse_container(&mut self, kind: ContainerKind) -> Result<Value, PartialError> {
        let mut stack: Vec<Frame> = vec![Frame::new(kind)];
        loop {
            let step = self.advance_frame(stack.last_mut().expect("frame exists"));
            match step {
                FrameStep::WantValue => match self.parse_any_entry() {
                    Ok(AnyEntry::Value(value)) => {
                        self.accept_value(stack.last_mut().expect("frame exists"), value);
                    }
                    Ok(AnyEntry::Container(_)) if stack.len() >= super::MAX_DEPTH => {
                        return Err(PartialError::malformed("JSON nesting limit exceeded")
                            .at_offset(self.index - 1));
                    }
                    Ok(AnyEntry::Container(kind)) => stack.push(Frame::new(kind)),
                    Err(err) => {
                        let step = self.frame_error(stack.last_mut().expect("frame exists"), err);
                        if let Some(done) = self.deliver(&mut stack, step)? {
                            return Ok(done);
                        }
                    }
                },
                other => {
                    if let Some(done) = self.deliver(&mut stack, other)? {
                        return Ok(done);
                    }
                }
            }
        }
    }

    /// 顶层数字检查整个输入，容器数字最多读取到逗号、收尾符或输入末尾。
    fn parse_num(&mut self) -> Result<Value, PartialError> {
        let start = self.index;
        let end = if start == 0 {
            self.len()
        } else {
            while self
                .current()
                .is_some_and(|c| !matches!(c, 0x2c | 0x5d | 0x7d))
            {
                self.index += 1;
            }
            if self.index == self.len() && self.allow & allow::NUM == 0 {
                return Err(self.mark_partial("Unterminated number literal"));
            }
            self.index
        };

        let token = self.slice(start, end);
        let parse = match self.mode {
            NumberMode::JavaScript => super::parse,
            NumberMode::Native => super::parse_native,
        };
        match parse(&token) {
            Ok(value) => {
                self.note_overflow(&token, &value);
                Ok(value)
            }
            Err(error) => {
                if token == "-" {
                    let err = if start == 0 {
                        self.throw_malformed("Not sure what '-' is")
                    } else {
                        self.mark_partial("Not sure what '-' is")
                    };
                    return Err(err.with_cause(PartialError::syntax_at(error, &token, start, end)));
                }
                if self.allow & allow::NUM != 0
                    && let Some(prefix) = recover_number_prefix(&token)
                    && let Ok(value) = parse(prefix)
                {
                    self.note_overflow(prefix, &value);
                    return Ok(value);
                }

                Err(self.malformed_syntax(PartialError::syntax_at(error, &token, start, end)))
            }
        }
    }

    /// 数字字面量溢出成 ±Infinity 时记一笔。
    ///
    /// 本地 `parse` 被迫把 `1e400` 落成 `Value::Null`（serde 存不下 Infinity），但 JS 里它是
    /// 非有限数、不是 `null`，`result ?? {}` 不会替换它。顶层判定见 [`parse_tagged`]。
    ///
    /// 只置位、不区分正负也不区分层级：`parse_tagged` 只关心「顶层值是否为非有限数」。
    fn note_overflow(&mut self, token: &str, value: &Value) {
        if value.is_null() && crate::js_num::parse_js_number(token).is_infinite() {
            self.non_finite = true;
        }
    }

    /// `" \n\r\t".includes(jsonString[index])`
    ///
    /// 只跳过 TS 源码写死的四个 ASCII 字符。ECMAScript 的其余空白（NBSP、U+2028、
    /// BOM 等）只在入口 `trim_js_whitespace` 处理；它们出现在值之间时会被当作普通
    /// 字符，进入数字/解析错误分支。这是 `partial-json@0.1.7` 的原始行为。
    fn skip_blank(&mut self) {
        while let Some(c) = self.current() {
            if c == u16::from(b' ')
                || c == u16::from(b'\n')
                || c == u16::from(b'\r')
                || c == u16::from(b'\t')
            {
                self.index += 1;
            } else {
                break;
            }
        }
    }
}

/// `escape` 从当前字符串 token 内最后一个未被转义的反斜杠开始。
fn incomplete_string_escape(escape: &[u16]) -> bool {
    match escape {
        [0x5c] => true,
        [0x5c, 0x75, digits @ ..] => {
            digits.len() < 4
                && digits
                    .iter()
                    .all(|&digit| super::hex_value(digit).is_some())
        }
        _ => false,
    }
}

fn recover_number_prefix(token: &str) -> Option<&str> {
    let token = token.trim_end_matches([' ', '\n', '\r', '\t']);
    if let Some(integer) = token.strip_suffix('.') {
        return integer
            .bytes()
            .enumerate()
            .all(|(index, byte)| byte.is_ascii_digit() || (index == 0 && byte == b'-'))
            .then_some(integer);
    }

    let (prefix, exponent) = token.rsplit_once(['e', 'E'])?;
    let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    // 已写完指数后再次出现指数（如 1e400e5）时，保留已有数值。
    (prefix.as_bytes().last().is_some_and(u8::is_ascii_digit)
        && digits.bytes().all(|byte| byte.is_ascii_digit()))
    .then_some(prefix)
}

#[cfg(test)]
mod tests {
    // 本文件的单元测试只覆盖两个最容易回归的入口行为：空串消息使用未裁剪原文、
    // 解析前会裁剪输入。逐条对照 `partial-json@0.1.7` fixture 的测试在
    // `crates/kiana-json/tests/partial_json.rs`。
    use super::*;

    #[test]
    fn empty_input_keeps_raw_text_in_message() {
        assert_eq!(parse_partial("").unwrap_err().message, " is empty");
        assert_eq!(parse_partial("   ").unwrap_err().message, "    is empty");
    }

    #[test]
    fn trims_before_parsing() {
        assert_eq!(
            crate::js_object::stringify(&parse_partial("  {\"a\":1}  ").unwrap()),
            "{\"a\":1}"
        );
    }
}
