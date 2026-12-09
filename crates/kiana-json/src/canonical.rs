//! 规范与原生 JSON 写出，共用显式栈、字符串转义和浮点格式化。

use std::{fmt::Write, iter::Enumerate, slice, vec};

use serde_json::{Map, Number, Value, map};

use crate::{js_num::write_js_number, js_object::newline, js_string::write_js_quote};

/// 按原始属性名的 UTF-8 字典序写出 JSON，所有层级的对象采用相同键序。
/// `i64` 和 `u64` 整数按精确十进制写出，数组保持元素顺序。
/// 此键序与 Python `sort_keys=True` 一致。
pub fn stringify_canonical_lexical(value: &Value) -> String {
    stringify(value, Mode::Lexical, "")
}

/// 按原始属性名的 UTF-16 码元序写出 JSON，所有层级的对象采用相同键序。
/// 数字采用 ECMAScript 双精度格式，以保持 Chord 历史指纹的输入字节一致。
pub fn stringify_canonical_utf16(value: &Value) -> String {
    stringify(value, Mode::Utf16, "")
}

/// 按 `Value` 中的对象键序写出 JSON，并保留 `i64` 和 `u64` 整数的精度。
/// 浮点数使用 ECMAScript 文本格式，包括将 `-0.0` 写为 `0`。
pub fn stringify_native(value: &Value) -> String {
    stringify(value, Mode::Native, "")
}

/// 按 [`stringify_native`] 的键序和数字规则格式化，保留 `i64` 和 `u64` 整数精度。
/// 每层最多缩进 10 个空格，缩进为 0 时输出紧凑 JSON。
pub fn stringify_native_pretty(value: &Value, indent: usize) -> String {
    stringify(value, Mode::Native, &" ".repeat(indent.min(10)))
}

#[derive(Clone, Copy)]
enum Mode {
    Lexical,
    Utf16,
    Native,
}

type Entry<'a> = (&'a String, &'a Value);

enum ObjectEntries<'a> {
    Native(map::Iter<'a>),
    Sorted(vec::IntoIter<Entry<'a>>),
}

impl<'a> ObjectEntries<'a> {
    fn new(map: &'a Map<String, Value>, mode: Mode) -> Self {
        if map.len() <= 1 || matches!(mode, Mode::Native) {
            return Self::Native(map.iter());
        }

        let mut entries: Vec<_> = map.iter().collect();
        if matches!(mode, Mode::Utf16) {
            entries.sort_unstable_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
        } else {
            entries.sort_unstable_by_key(|(key, _)| *key);
        }
        Self::Sorted(entries.into_iter())
    }
}

impl<'a> Iterator for ObjectEntries<'a> {
    type Item = Entry<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Native(entries) => entries.next(),
            Self::Sorted(entries) => entries.next(),
        }
    }
}

enum Frame<'a> {
    Array(Enumerate<slice::Iter<'a, Value>>),
    Object(Enumerate<ObjectEntries<'a>>),
}

impl<'a> Frame<'a> {
    fn write_next(&mut self, out: &mut String, pad: &str, depth: usize) -> Option<&'a Value> {
        let closer = match self {
            Self::Array(items) => {
                if let Some((index, value)) = items.next() {
                    write_item_prefix(out, index, pad, depth);
                    return Some(value);
                }
                ']'
            }
            Self::Object(entries) => {
                if let Some((index, (key, value))) = entries.next() {
                    write_item_prefix(out, index, pad, depth);
                    write_js_quote(out, key);
                    out.push(':');
                    if !pad.is_empty() {
                        out.push(' ');
                    }
                    return Some(value);
                }
                '}'
            }
        };
        if !pad.is_empty() {
            newline(out, pad, depth - 1);
        }
        out.push(closer);
        None
    }
}

fn stringify(value: &Value, mode: Mode, pad: &str) -> String {
    let mut out = String::new();
    let mut stack = Vec::new();
    write_value(&mut out, &mut stack, value, mode);
    while let Some((frame, parents)) = stack.split_last_mut() {
        if let Some(value) = frame.write_next(&mut out, pad, parents.len() + 1) {
            write_value(&mut out, &mut stack, value, mode);
        } else {
            stack.pop();
        }
    }
    out
}

fn write_value<'a>(out: &mut String, stack: &mut Vec<Frame<'a>>, value: &'a Value, mode: Mode) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => write_number(out, number, mode),
        Value::String(text) => write_js_quote(out, text),
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        Value::Array(items) => {
            out.push('[');
            stack.push(Frame::Array(items.iter().enumerate()));
        }
        Value::Object(map) => {
            out.push('{');
            stack.push(Frame::Object(ObjectEntries::new(map, mode).enumerate()));
        }
    }
}

fn write_item_prefix(out: &mut String, index: usize, pad: &str, depth: usize) {
    if index > 0 {
        out.push(',');
    }
    if !pad.is_empty() {
        newline(out, pad, depth);
    }
}

fn write_number(out: &mut String, number: &Number, mode: Mode) {
    if !matches!(mode, Mode::Utf16) {
        if let Some(value) = number.as_i64() {
            let _ = write!(out, "{value}");
            return;
        }
        if let Some(value) = number.as_u64() {
            let _ = write!(out, "{value}");
            return;
        }
    }
    write_js_number(out, number.as_f64().unwrap_or(f64::NAN));
}
