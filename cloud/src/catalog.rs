//! Deployment-supplied metadata and routing. Endpoints, secret binding names
//! and upstream credentials are never part of the published representation.
mod payload;
use crate::domain::{loopback, safe_label};
use kiana_protocol::hosted::{self, GEMINI, MESSAGES, OPENAI, RESPONSES};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub api: String,
    pub context_window: u32,
    pub max_tokens: u32,
    #[serde(default)]
    pub thinking_level_map: BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub images: bool,
    pub cost: Cost,
    pub endpoint: String,
    pub secret: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cost {
    input: f64,
    output: f64,
    #[serde(default)]
    cache_read: f64,
    #[serde(default)]
    cache_write: f64,
}

impl Model {
    fn valid(&self, local: bool) -> bool {
        let Ok(url) = Url::parse(&self.endpoint) else {
            return false;
        };
        let key = &self.secret;
        (url.scheme() == "https" || local && url.scheme() == "http" && loopback(&url))
            && !url.cannot_be_a_base()
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && key.starts_with("MODEL_KEY_")
            && key.len() > 10
            && key.len() <= 100
            && key
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
            && safe_label(&self.id, 180)
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
            && safe_label(&self.name, 120)
            && matches!(self.api.as_str(), OPENAI | MESSAGES | RESPONSES | GEMINI)
            && (self.api != GEMINI
                || (hosted::valid_gemini_id(&self.id)
                    && self.endpoint.ends_with(":generateContent")
                    && url
                        .path()
                        .rsplit_once("/models/")
                        .and_then(|(_, tail)| tail.strip_suffix(":generateContent"))
                        .is_some_and(hosted::valid_gemini_id)))
            && self.max_tokens > 0
            && self.max_tokens < self.context_window
            && self.thinking_level_map.iter().all(|(level, v)| {
                matches!(
                    level.as_str(),
                    "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                ) && v.as_ref().is_none_or(|s| safe_label(s, 32))
            })
            && [
                self.cost.input,
                self.cost.output,
                self.cost.cache_read,
                self.cost.cache_write,
            ]
            .iter()
            .all(|c| c.is_finite() && *c >= 0.)
    }

    pub fn catalog_entry(&self, origin: &str) -> Value {
        let base = hosted::base_url(origin, &self.api);
        let mut row = json!({
            "type":"chat","provider":"kiana","id":self.id,"name":self.name,"api":self.api,
            "baseUrl":base,"contextWindow":self.context_window,"maxTokens":self.max_tokens,
            "reasoning":!self.thinking_level_map.is_empty(),
            "input": if self.images{vec!["text","image"]}else{vec!["text"]},
            "cost":self.cost
        });
        if !self.thinking_level_map.is_empty() {
            row["thinkingLevelMap"] = json!(self.thinking_level_map);
        }
        row
    }
}

pub fn parse(settings: &str, local: bool) -> Option<Vec<Model>> {
    let list: Vec<Model> = serde_json::from_str(settings).ok()?;
    let mut ids = BTreeSet::new();
    if list.len() > 128
        || list
            .iter()
            .any(|model| !model.valid(local) || !ids.insert(&model.id))
    {
        return None;
    }
    Some(list)
}

/// Account for either JSON or SSE. The usage in a stream update is
/// cumulative. Using deltas would double-count a repeated final event.
/// Discard text as soon as a line has been examined.
#[derive(Default)]
pub struct Meter {
    pub input: u32,
    pub output: u32,
    pub observed: bool,
    buffer: Vec<u8>,
    skipping: bool,
}
impl Meter {
    fn update(&mut self) {
        let line = self.buffer.strip_prefix(b"data:").unwrap_or(&self.buffer);
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            let usage = value
                .get("usage")
                .or_else(|| value.pointer("/message/usage"))
                .or_else(|| value.pointer("/response/usage"))
                .unwrap_or(&value["usageMetadata"]);
            let read = |a: &str, b: &str| {
                usage
                    .get(a)
                    .or_else(|| usage.get(b))
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
            };
            if let Some(n) = read("input_tokens", "prompt_tokens")
                .or_else(|| read("promptTokenCount", "prompt_token_count"))
            {
                self.input = self.input.max(n);
                self.observed = true;
            }
            // Gemini reports thinking separately from candidate output. Both
            // counters are cumulative, including in a replayed final chunk.
            let candidates = read("candidatesTokenCount", "candidates_token_count");
            let thoughts = read("thoughtsTokenCount", "thoughts_token_count");
            if let Some(n) = read("output_tokens", "completion_tokens").or_else(|| {
                candidates.or(thoughts).map(|_| {
                    candidates
                        .unwrap_or_default()
                        .saturating_add(thoughts.unwrap_or_default())
                })
            }) {
                self.output = self.output.max(n);
                self.observed = true;
            }
        }
        self.buffer.clear();
    }
    pub fn feed(&mut self, bytes: &[u8], sse: bool) {
        const MAX: usize = 4 * 1024 * 1024;
        let mut part = |piece: &[u8], end: bool| {
            if !self.skipping && self.buffer.len() + piece.len() <= MAX {
                self.buffer.extend_from_slice(piece);
                if end {
                    self.update()
                }
            } else {
                self.buffer.clear();
                self.skipping = !end;
            }
        };
        if !sse {
            part(bytes, false);
            return;
        }
        for line in bytes.split_inclusive(|c| *c == b'\n') {
            part(line, line.ends_with(b"\n"))
        }
    }
    pub fn finish(&mut self) {
        if !self.buffer.is_empty() {
            self.update()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_publish_operator_secrets_or_accept_cross_origin_plain_http() {
        let mut m = json!({"id":"demo","name":"Demo","api":MESSAGES,"maxTokens":128,"contextWindow":4096,
            "cost":{"input":2,"output":4},"endpoint":"http://127.0.0.1:8989/v1/messages","secret":"MODEL_KEY_BACKEND"});
        let as_list = |v: &Value| json!([v]).to_string();
        assert!(parse(&as_list(&m), false).is_none());
        let row = parse(&as_list(&m), true).unwrap()[0].catalog_entry("https://worker.example");
        assert_eq!(row["baseUrl"], "https://worker.example");
        assert!(!row.to_string().contains("MODEL_KEY_"));
        assert!(!row.to_string().contains("8989"));
        m["endpoint"] = json!("https://example.org/v1/messages");
        assert!(parse(&as_list(&m), false).is_some());
        assert!(parse(&json!([m, m]).to_string(), false).is_none());
        m["secret"] = json!("GITHUB_CLIENT_SECRET");
        assert!(parse(&as_list(&m), false).is_none());
    }

    #[test]
    fn split_cumulative_usage_without_retaining_text() {
        let mut m = Meter::default();
        let s = "data: {\"message\":{\"usage\":{\"input_tokens\":8}}}\r\n\ndata: {\"usage\":{\"output_tokens\":2}}\ndata: {\"usage\":{\"output_tokens\":4}}";
        for b in s.as_bytes() {
            m.feed(&[*b], true)
        }
        m.finish();
        assert_eq!((m.input, m.output), (8, 4));
        assert!(m.observed && m.buffer.is_empty());
        let mut m = Meter::default();
        m.feed(
            b"{\n  \"usage\":{\"prompt_tokens\":4,\"completion_tokens\":7}}",
            false,
        );
        m.finish();
        assert_eq!((m.input, m.output), (4, 7));
    }
}
