//! Replay the path tuples used in existing document logs.

use std::collections::HashMap;

use serde_json::json;

use super::format::corruption;
use crate::storage::{BoxError, JsonObject, JsonValue};

const RESERVED_KEYS: [&str; 3] = ["__proto__", "constructor", "prototype"];

pub(super) fn replay(mut root: JsonValue, operations: &[JsonValue]) -> Result<JsonValue, BoxError> {
    let mut interned = HashMap::new();
    let mut previous = None;
    for op in operations {
        let tuple = op.as_array().ok_or_else(invalid_operation)?;
        let verb = tuple
            .first()
            .and_then(JsonValue::as_str)
            .ok_or_else(invalid_operation)?;
        match (verb, &tuple[1..]) {
            ("r", [value]) => {
                root = value.clone();
                interned.clear();
                previous = None;
            }
            ("#", [id, path]) => {
                let id = path_id(id).ok_or_else(invalid_operation)?;
                interned.insert(id, validate_path(path)?);
            }
            (_, arguments) => {
                let arity = match verb {
                    "d" => 0,
                    "s" | "a" | "t" | "m" => 1,
                    "p" => 3,
                    _ => return Err(invalid_operation()),
                };
                let (path, payload) = match arguments.len() {
                    count if count == arity => (previous.ok_or_else(invalid_operation)?, arguments),
                    count if count == arity + 1 => {
                        let reference = &arguments[0];
                        let resolved = if let Some(id) = path_id(reference) {
                            *interned.get(&id).ok_or_else(invalid_operation)?
                        } else {
                            validate_path(reference)?
                        };
                        previous = Some(resolved);
                        (resolved, &arguments[1..])
                    }
                    _ => return Err(invalid_operation()),
                };
                apply(&mut root, verb, path, payload)?;
            }
        }
    }
    Ok(root)
}

fn invalid_operation() -> BoxError {
    corruption("Invalid document delta operation")
}

fn non_negative(value: &JsonValue) -> Option<f64> {
    let number = value.as_f64()?;
    (number.is_finite() && number >= 0.0 && number.fract() == 0.0).then_some(number)
}

fn path_id(value: &JsonValue) -> Option<u64> {
    let number = non_negative(value)?;
    // The wire IDs are JS numbers. In particular, negative zero names path zero.
    Some(if number == 0.0 { 0 } else { number.to_bits() })
}

fn validate_path(value: &JsonValue) -> Result<&[JsonValue], BoxError> {
    let path = value.as_array().ok_or_else(invalid_operation)?;
    if path.iter().all(|part| match part {
        JsonValue::String(key) => !RESERVED_KEYS.contains(&key.as_str()),
        _ => non_negative(part).is_some(),
    }) {
        Ok(path)
    } else {
        Err(invalid_operation())
    }
}

fn key(part: &JsonValue) -> std::borrow::Cow<'_, str> {
    if let Some(key) = part.as_str() {
        key.into()
    } else {
        kiana_json::js_num::format_js_number(part.as_f64().expect("validated path number")).into()
    }
}

fn index(value: &JsonValue) -> Result<usize, BoxError> {
    non_negative(value)
        .map(|number| number as usize)
        .ok_or_else(invalid_operation)
}

fn resolve<'a>(
    mut target: &'a mut JsonValue,
    path: &[JsonValue],
) -> Result<&'a mut JsonValue, BoxError> {
    for part in path {
        target = match target {
            JsonValue::Object(map) => map.get_mut(key(part).as_ref()),
            JsonValue::Array(items) => items.get_mut(index(part)?),
            _ => None,
        }
        .ok_or_else(invalid_operation)?;
    }
    Ok(target)
}

fn apply(
    root: &mut JsonValue,
    verb: &str,
    path: &[JsonValue],
    payload: &[JsonValue],
) -> Result<(), BoxError> {
    match (verb, payload) {
        ("p", [start, delete, values]) => {
            let JsonValue::Array(items) = resolve(root, path)? else {
                return Err(invalid_operation());
            };
            let start = index(start)?.min(items.len());
            let end = start.saturating_add(index(delete)?).min(items.len());
            let values = values.as_array().ok_or_else(invalid_operation)?;
            items.splice(start..end, values.iter().cloned());
        }
        ("m", [order]) => {
            let JsonValue::Array(items) = resolve(root, path)? else {
                return Err(invalid_operation());
            };
            permute(items, order)?;
        }
        ("s", [value]) => {
            let (part, parent) = path.split_last().ok_or_else(invalid_operation)?;
            match resolve(root, parent)? {
                JsonValue::Object(map) => {
                    map.insert(key(part).into_owned(), value.clone());
                }
                JsonValue::Array(items) => {
                    let position = index(part)?;
                    if position == items.len() {
                        items.push(value.clone());
                    } else {
                        *items.get_mut(position).ok_or_else(invalid_operation)? = value.clone();
                    }
                }
                _ => return Err(invalid_operation()),
            }
        }
        ("d", []) => {
            let (part, parent) = path.split_last().ok_or_else(invalid_operation)?;
            match resolve(root, parent)? {
                JsonValue::Object(map) => {
                    map.shift_remove(key(part).as_ref());
                }
                JsonValue::Array(items) => {
                    let position = index(part)?;
                    if position >= items.len() {
                        return Err(invalid_operation());
                    }
                    items.remove(position);
                }
                _ => return Err(invalid_operation()),
            }
        }
        ("a", [suffix]) => {
            string_target(root, path)?.push_str(suffix.as_str().ok_or_else(invalid_operation)?);
        }
        ("t", [count]) => {
            let text = string_target(root, path)?;
            let units: Vec<u16> = text.encode_utf16().collect();
            let start = index(count)?.min(units.len());
            *text = String::from_utf16_lossy(&units[start..]);
        }
        _ => return Err(invalid_operation()),
    }
    Ok(())
}

fn string_target<'a>(
    root: &'a mut JsonValue,
    path: &[JsonValue],
) -> Result<&'a mut String, BoxError> {
    if !path.is_empty()
        && let JsonValue::String(text) = resolve(root, path)?
    {
        return Ok(text);
    }
    Err(invalid_operation())
}

fn permute(items: &mut Vec<JsonValue>, order: &JsonValue) -> Result<(), BoxError> {
    let order = order.as_array().ok_or_else(invalid_operation)?;
    if order.len() != items.len() {
        return Err(invalid_operation());
    }
    let mut source: Vec<_> = std::mem::take(items).into_iter().map(Some).collect();
    for position in order {
        let value = source
            .get_mut(index(position)?)
            .and_then(Option::take)
            .ok_or_else(invalid_operation)?;
        items.push(value);
    }
    Ok(())
}

/// Encode changed leaves with the standard inline-path form. Reserved property
/// names can still be stored as plain data in a complete base.
pub(super) fn diff(previous: &JsonObject, next_value: &JsonObject) -> Option<Vec<JsonValue>> {
    let mut diff = Diff::default();
    diff.object(
        previous.keys(),
        |key| previous.get(key),
        next_value,
        |key| next_value.contains_key(key),
    )?;
    Some(diff.ops)
}

#[derive(Default)]
struct Diff {
    path: Vec<JsonValue>,
    ops: Vec<JsonValue>,
}

impl Diff {
    fn object<'a>(
        &mut self,
        previous_keys: impl Iterator<Item = &'a String>,
        previous: impl Fn(&str) -> Option<&'a JsonValue>,
        next_entries: impl IntoIterator<Item = (&'a String, &'a JsonValue)>,
        next_has: impl Fn(&str) -> bool,
    ) -> Option<()> {
        for key in previous_keys.filter(|key| !next_has(key)) {
            self.child(key, |diff| {
                diff.ops.push(json!(["d", diff.path]));
                Some(())
            })?;
        }
        for (key, next_value) in next_entries {
            let old_value = previous(key);
            if old_value != Some(next_value) {
                self.child(key, |diff| diff.value(old_value, next_value))?;
            }
        }
        Some(())
    }

    fn child(&mut self, key: &str, write: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        if RESERVED_KEYS.contains(&key) {
            return None;
        }
        self.path.push(JsonValue::String(key.to_owned()));
        let result = write(self);
        self.path.pop();
        result
    }

    fn value(&mut self, previous: Option<&JsonValue>, next_value: &JsonValue) -> Option<()> {
        match (previous, next_value) {
            (Some(JsonValue::Object(previous)), JsonValue::Object(next_value)) => self.object(
                previous.keys(),
                |key| previous.get(key),
                next_value,
                |key| next_value.contains_key(key),
            )?,
            (Some(JsonValue::Array(previous)), JsonValue::Array(next_value)) => {
                self.array(previous, next_value)?;
            }
            _ => self.ops.push(json!(["s", self.path, next_value])),
        }
        Some(())
    }

    fn array(&mut self, previous: &[JsonValue], next_value: &[JsonValue]) -> Option<()> {
        if previous.len() == next_value.len() {
            for (index, (old, new)) in previous.iter().zip(next_value).enumerate() {
                if old != new {
                    self.path.push(json!(index));
                    self.value(Some(old), new)?;
                    self.path.pop();
                }
            }
        } else {
            let prefix = previous
                .iter()
                .zip(next_value)
                .take_while(|(a, b)| a == b)
                .count();
            let previous = &previous[prefix..];
            let next_value = &next_value[prefix..];
            let suffix = previous
                .iter()
                .rev()
                .zip(next_value.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            self.ops.push(json!([
                "p",
                self.path,
                prefix,
                previous.len() - suffix,
                &next_value[..next_value.len() - suffix],
            ]));
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_interned_paths_short_forms_and_legacy_array_operations() {
        let old = json!({"items": [1, 2, 3], "text": "中🧪", "remove": 1});
        let wire = json!([
            ["#", 0, ["items"]],
            ["m", 0, [2, 0, 1]],
            ["p", 1, 1, ["new"]],
            ["d", ["remove"]],
            ["t", ["text"], 1],
            ["a", "tail"]
        ]);
        let actual = replay(old, wire.as_array().unwrap()).unwrap();
        assert_eq!(actual, json!({"items": [3, "new", 2], "text": "🧪tail"}));
    }
}
