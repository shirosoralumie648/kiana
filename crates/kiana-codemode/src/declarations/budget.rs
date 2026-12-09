use serde_json::Value;

use super::DEFAULT_OUTPUT_SCHEMA_MAX_CHARS;

pub(super) struct RenderBudget {
    remaining: usize,
}

pub(super) struct WorkLimit;

pub(super) type RenderResult<T> = Result<T, WorkLimit>;

impl RenderBudget {
    pub(super) fn new(max_chars: Option<usize>) -> Self {
        // Intermediate strings can be copied at several levels of a recursive render.
        // Reserve work for those copies even for a very small final character limit.
        let remaining = max_chars
            .unwrap_or(DEFAULT_OUTPUT_SCHEMA_MAX_CHARS)
            .max(1024)
            .saturating_mul(16);
        Self { remaining }
    }

    pub(super) fn spend(&mut self, units: usize) -> RenderResult<()> {
        self.remaining = self.remaining.checked_sub(units).ok_or(WorkLimit)?;
        Ok(())
    }

    pub(super) fn literal(&mut self, value: &Value) -> RenderResult<String> {
        let size = literal_size(value, self.remaining).ok_or(WorkLimit)?;
        self.spend(size)?;
        Ok(kiana_json::js_object::stringify(value))
    }

    pub(super) fn quote(&mut self, text: &str) -> RenderResult<String> {
        let size = quoted_size(text, self.remaining).ok_or(WorkLimit)?;
        self.spend(size)?;
        Ok(kiana_json::js_string::js_quote(text))
    }
}

/// Measure the compact JS JSON text within a byte budget before allocating it.
pub(super) fn literal_size(value: &Value, limit: usize) -> Option<usize> {
    let mut remaining = limit;
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        let size = match value {
            Value::Null | Value::Bool(true) => 4,
            Value::Bool(false) => 5,
            Value::Number(number) => {
                kiana_json::format_js_number(number.as_f64().unwrap_or(f64::NAN)).len()
            }
            Value::String(text) => quoted_size(text, remaining)?,
            Value::Array(values) => {
                // Charge punctuation before growing the traversal stack. Each entry
                // pays for a comma or a bracket, even when its value is still pending.
                remaining = remaining.checked_sub(values.len().max(1).saturating_add(1))?;
                pending.extend(values);
                continue;
            }
            Value::Object(map) => {
                let punctuation = map.len().saturating_mul(2).saturating_add(1).max(2);
                remaining = remaining.checked_sub(punctuation)?;
                for (key, value) in map {
                    remaining -= quoted_size(key, remaining)?;
                    pending.push(value);
                }
                continue;
            }
        };
        remaining = remaining.checked_sub(size)?;
    }
    Some(limit - remaining)
}

fn quoted_size(text: &str, limit: usize) -> Option<usize> {
    let mut remaining = limit.checked_sub(text.len().saturating_add(2))?;
    for byte in text.bytes() {
        let escape_bytes = match byte {
            b'"' | b'\\' | b'\x08' | b'\x09' | b'\x0a' | b'\x0c' | b'\x0d' => 1,
            0..=31 => 5,
            _ => continue,
        };
        remaining = remaining.checked_sub(escape_bytes)?;
    }
    Some(limit - remaining)
}
