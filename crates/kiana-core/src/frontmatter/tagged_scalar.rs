use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Number, Value};

/// Node `Buffer.from(str, 'base64')` 的宽松解码：忽略非法字符，`=` 结束。
pub(super) fn decode_base64_node(text: &str) -> Vec<u8> {
    let mut output = Vec::new();
    let mut bits: u32 = 0;
    let mut bit_count: u32 = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        bit_count += 6;
        if bit_count >= 8 {
            bit_count -= 8;
            output.push(((bits >> bit_count) & 0xff) as u8);
        }
    }
    output
}

/// Node `Buffer` 的 `JSON.stringify` 视图：`{"type":"Buffer","data":[...]}`。
pub(super) fn buffer_value(data: &[u8]) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String("Buffer".to_string()));
    map.insert(
        "data".to_string(),
        Value::Array(
            data.iter()
                .map(|byte| Value::Number(Number::from(*byte)))
                .collect(),
        ),
    );
    Value::Object(map)
}

static TIMESTAMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:t|T|[ \t]+)([0-9]{1,2}):([0-9]{1,2}):([0-9]{1,2}(\.[0-9]+)?)(?:[ \t]*(Z|[-+][012]?[0-9](?::[0-9]{2})?))?)?$",
    )
    .expect("valid timestamp regex")
});

/// `yaml` 包 `!!timestamp` 的 resolve → JS `Date.toISOString()`。
pub(super) fn parse_timestamp(text: &str) -> Option<String> {
    let captures = TIMESTAMP_RE.captures(text)?;
    let year: i64 = captures.get(1)?.as_str().parse().ok()?;
    // Date.UTC 把 0..=99 的年份解释为 1900..1999。
    let year = if (0..=99).contains(&year) {
        1900 + year
    } else {
        year
    };
    let month: i64 = captures.get(2)?.as_str().parse().ok()?;
    let day: i64 = captures.get(3)?.as_str().parse().ok()?;
    let hour: f64 = captures
        .get(4)
        .map(|m| m.as_str().parse::<f64>().unwrap_or(0.0))
        .unwrap_or(0.0);
    let minute: f64 = captures
        .get(5)
        .map(|m| m.as_str().parse::<f64>().unwrap_or(0.0))
        .unwrap_or(0.0);
    let second: f64 = captures
        .get(6)
        .map(|m| m.as_str().parse::<f64>().unwrap_or(0.0))
        .unwrap_or(0.0);
    // yaml 的 timestamp resolve 把整段秒（含小数）交给 `Date.UTC`，而 `Date.UTC` 对
    // 秒参数做 ToIntegerOrInfinity（向零截断）；小数只通过 `millisec`（捕获组 7）进入。
    // 旧实现把 `second * 1000` 和小数各算一次（`.999` 会进位到下一秒）。
    let second = second.trunc();
    let millisec: f64 = captures
        .get(7)
        .map(|m| {
            let mut fraction = m.as_str().to_string();
            fraction.push_str("00");
            fraction
                .chars()
                .skip(1)
                .take(3)
                .collect::<String>()
                .parse::<f64>()
                .unwrap_or(0.0)
        })
        .unwrap_or(0.0);

    let month_index = month - 1;
    let normalized_year = year + month_index.div_euclid(12);
    let normalized_month = month_index.rem_euclid(12) + 1;
    let first = chrono::NaiveDate::from_ymd_opt(
        i32::try_from(normalized_year).ok()?,
        u32::try_from(normalized_month).ok()?,
        1,
    )?;
    let epoch = chrono::NaiveDate::from_ymd_opt(1970, 1, 1)?;
    let days = first.signed_duration_since(epoch).num_days() as f64 + (day - 1) as f64;
    let mut total_ms =
        days * 86_400_000.0 + hour * 3_600_000.0 + minute * 60_000.0 + second * 1000.0 + millisec;

    if let Some(zone) = captures.get(8) {
        let zone = zone.as_str();
        if zone != "Z" {
            let (sign, body) = match zone.chars().next()? {
                '-' => (-1.0, &zone[1..]),
                '+' => (1.0, &zone[1..]),
                _ => (1.0, zone),
            };
            let offset: f64 = body
                .split(':')
                .map(|part| part.parse::<f64>().unwrap_or(0.0))
                .fold(0.0, |accumulator, part| accumulator * 60.0 + part);
            let mut offset = sign * offset;
            if offset.abs() < 30.0 {
                offset *= 60.0;
            }
            total_ms -= 60_000.0 * offset;
        }
    }

    // TimeClip：向零取整。
    let millis = total_ms.trunc() as i64;
    let timestamp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)?;
    Some(timestamp.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}
