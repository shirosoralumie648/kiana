//! 紧凑 JSON 逐项写出。栈只保存尚未走完的容器，宽数组无需为每项另存任务。

use super::{format_js_number, is_array_index, ordered_entries, write_js_quote};
use serde_json::{Map, Value};

enum Frame<'a> {
    Array(std::slice::Iter<'a, Value>),
    Object(serde_json::map::Iter<'a>),
    Reordered(std::vec::IntoIter<(&'a String, &'a Value)>),
}

impl<'a> Frame<'a> {
    fn object(map: &'a Map<String, Value>) -> Self {
        // 通常工具和消息只有普通键。所有键都已按 JS 顺序排列时直接借用。
        let mut previous = None;
        let mut saw_name = false;
        for key in map.keys() {
            if matches!(key.as_bytes().first(), Some(b'0'..=b'9'))
                && let Some(i) = is_array_index(key)
            {
                if saw_name || previous.is_some_and(|before| i < before) {
                    return Self::Reordered(ordered_entries(map).into_iter());
                }
                previous = Some(i);
            } else {
                saw_name = true;
            }
        }
        Self::Object(map.iter())
    }

    fn next(&mut self, out: &mut String, first: bool) -> Option<&'a Value> {
        let (key, value) = match self {
            Self::Array(items) => (None, items.next()?),
            Self::Object(fields) => {
                let (key, value) = fields.next()?;
                (Some(key), value)
            }
            Self::Reordered(fields) => {
                let (key, value) = fields.next()?;
                (Some(key), value)
            }
        };
        if !first {
            out.push(',');
        }
        if let Some(key) = key {
            write_js_quote(out, key);
            out.push(':');
        }
        Some(value)
    }
}

pub(super) fn write_value(mut value: &Value, out: &mut String) {
    let mut stack = Vec::new();
    loop {
        let mut first = false;
        match value {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&format_js_number(n.as_f64().unwrap_or(f64::NAN))),
            Value::String(text) => write_js_quote(out, text),
            Value::Array(items) => {
                out.push('[');
                stack.push(Frame::Array(items.iter()));
                first = true;
            }
            Value::Object(map) => {
                out.push('{');
                stack.push(Frame::object(map));
                first = true;
            }
        }
        loop {
            let Some(parent) = stack.last_mut() else {
                return;
            };
            if let Some(next) = parent.next(out, first) {
                value = next;
                break;
            }
            out.push(if matches!(parent, Frame::Array(_)) {
                ']'
            } else {
                '}'
            });
            stack.pop();
            first = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_object::stringify;
    use serde_json::json;

    #[test]
    fn ordered_arguments_do_not_need_a_second_buffer() {
        for object in [
            json!({}),
            json!({"path": "read-160.txt", "line": 7}),
            json!({"0": 1, "12": 2, "4294967294": 3, "01": 4, "4294967295": 5}),
        ] {
            let fields = object.as_object().expect("object");
            assert!(matches!(Frame::object(fields), Frame::Object(_)));
        }
    }

    #[test]
    fn reorders_late_indices_and_resumes_every_parent() {
        let input = json!({
            "tail": [{}, [], [null, false, {"10": 1e-7, "2": -0.0}], true],
            "02": {"x\"": "\t\n中", "0": []},
            "4294967295": {},
            "4294967294": 2,
            "3": 1
        });
        assert_eq!(
            stringify(&input),
            r#"{"3":1,"4294967294":2,"tail":[{},[],[null,false,{"2":0,"10":1e-7}],true],"02":{"0":[],"x\"":"\t\n中"},"4294967295":{}}"#
        );
    }

    #[test]
    fn deeply_nested_arrays_and_objects_close_in_order() {
        let mut value = Value::Bool(false);
        for _ in 0..10_000 {
            value = Value::Array(vec![Value::Object(Map::from_iter([("k".into(), value)]))]);
        }
        let actual = stringify(&value);
        // Drop each layer independently. Value's destructor itself is recursive.
        while let Value::Array(mut items) = value {
            let Value::Object(mut fields) = items.pop().expect("one field") else {
                panic!("expected object");
            };
            value = fields.remove("k").expect("nested value");
        }
        let prefix = r#"[{"k":"#.repeat(10_000);
        let suffix = "}]".repeat(10_000);
        assert_eq!(actual, format!("{prefix}false{suffix}"));
    }

    #[test]
    fn wide_tool_history_writes_each_message_in_order() {
        let messages = (0..4096)
            .map(|id| json!({"role":"tool","id":id,"content":"a\nb"}))
            .collect();
        let expected = (0..4096)
            .map(|id| format!(r#"{{"role":"tool","id":{id},"content":"a\nb"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(stringify(&Value::Array(messages)), format!("[{expected}]"));
    }
}
