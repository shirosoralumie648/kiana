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
    #[serde(default)]
    pub structured_output: Option<bool>,
    pub cost: Cost,
    #[serde(default)]
    pub pricing: Pricing,
    pub endpoint: String,
    pub secret: String,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Pricing {
    #[default]
    Published,
    Unlisted,
    Free,
}

#[derive(Clone, Deserialize, Serialize)]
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
            && (self.pricing != Pricing::Free
                || (self.cost.input == 0.
                    && self.cost.output == 0.
                    && self.cost.cache_read == 0.
                    && self.cost.cache_write == 0.))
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

    #[cfg(target_arch = "wasm32")]
    pub fn reserve_cost_micros(&self) -> Option<u64> {
        if self.pricing == Pricing::Unlisted {
            return None;
        }
        let input = self
            .cost
            .input
            .max(self.cost.cache_read)
            .max(self.cost.cache_write);
        let reserve =
            f64::from(self.context_window) * input + f64::from(self.max_tokens) * self.cost.output;
        (reserve <= 9_007_199_254_740_991. && reserve.is_finite()).then_some(reserve.ceil() as u64)
    }

    pub fn can_plan(&self) -> bool {
        self.structured_output.unwrap_or(self.api == OPENAI)
    }

    pub fn catalog_entry(&self, origin: &str) -> Value {
        let base = hosted::base_url(origin, &self.api);
        let mut row = json!({
            "type":"chat","provider":"kiana","id":self.id,"name":self.name,"api":self.api,
            "baseUrl":base,"contextWindow":self.context_window,"maxTokens":self.max_tokens,
            "reasoning":!self.thinking_level_map.is_empty(), "structuredOutput":self.can_plan(),
            "input": if self.images{vec!["text","image"]}else{vec!["text"]},
            "cost":self.cost, "pricing":self.pricing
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
    pub cache_read: u32,
    pub cache_write: u32,
    pub reasoning: u32,
    pub output_started: bool,
    pub stream_error: bool,
    pub stream_terminal: bool,
    pub has_input: bool,
    pub has_output: bool,
    buffer: Vec<u8>,
    skipping: bool,
}
impl Meter {
    fn update(&mut self) {
        let line = self.buffer.strip_prefix(b"data:").unwrap_or(&self.buffer);
        if line.trim_ascii() == b"[DONE]" {
            self.stream_terminal = true;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            self.output_started |= has_output_text(&value);
            self.stream_error |= value.get("error").is_some_and(|error| !error.is_null())
                || matches!(
                    value["type"].as_str(),
                    Some("error" | "response.failed" | "response.incomplete")
                );
            self.stream_terminal |= matches!(
                value["type"].as_str(),
                Some("message_stop" | "response.completed")
            ) || value["candidates"].as_array().is_some_and(|candidates| {
                candidates
                    .iter()
                    .any(|item| item["finishReason"].is_string())
            });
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
                self.has_input = true;
            }
            let detail = |path: &str| {
                usage
                    .pointer(path)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
            };
            self.cache_read = self.cache_read.max(
                read("cache_read_input_tokens", "cachedContentTokenCount")
                    .or_else(|| read("cached_content_token_count", "cachedContentTokenCount"))
                    .or_else(|| detail("/prompt_tokens_details/cached_tokens"))
                    .or_else(|| detail("/input_tokens_details/cached_tokens"))
                    .unwrap_or_default(),
            );
            self.cache_write = self.cache_write.max(
                read("cache_creation_input_tokens", "cache_write_input_tokens").unwrap_or_default(),
            );
            // Gemini reports thinking separately from candidate output. Both
            // counters are cumulative, including in a replayed final chunk.
            let candidates = read("candidatesTokenCount", "candidates_token_count");
            let thoughts = read("thoughtsTokenCount", "thoughts_token_count");
            self.reasoning = self.reasoning.max(
                thoughts
                    .or_else(|| detail("/completion_tokens_details/reasoning_tokens"))
                    .or_else(|| detail("/output_tokens_details/reasoning_tokens"))
                    .unwrap_or_default(),
            );
            if let Some(n) = read("output_tokens", "completion_tokens").or_else(|| {
                candidates.or(thoughts).map(|_| {
                    candidates
                        .unwrap_or_default()
                        .saturating_add(thoughts.unwrap_or_default())
                })
            }) {
                self.output = self.output.max(n);
                self.observed = true;
                self.has_output = true;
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

fn has_output_text(value: &Value) -> bool {
    let nonempty = |value: &Value| value.as_str().is_some_and(|text| !text.is_empty());
    [
        "/delta/text",
        "/delta/thinking",
        "/content_block/text",
        "/delta",
        "/output_text",
    ]
    .iter()
    .any(|path| value.pointer(path).is_some_and(nonempty))
        || value["choices"].as_array().is_some_and(|choices| {
            choices.iter().any(|choice| {
                [
                    "/delta/content",
                    "/delta/reasoning_content",
                    "/message/content",
                    "/text",
                ]
                .iter()
                .any(|path| choice.pointer(path).is_some_and(nonempty))
            })
        })
        || value["candidates"].as_array().is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                candidate["content"]["parts"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| nonempty(&part["text"])))
            })
        })
}

impl Meter {
    pub fn billable_input(&self, api: &str) -> u32 {
        if api == MESSAGES {
            self.input
        } else {
            self.input
                .saturating_sub(self.cache_read)
                .saturating_sub(self.cache_write)
        }
    }

    pub fn cost_micros(&self, model: &Model) -> Option<u64> {
        if model.pricing == Pricing::Unlisted {
            return None;
        }
        if !self.has_input || !self.has_output {
            return None;
        }
        let cost = &model.cost;
        let total = f64::from(self.billable_input(&model.api)) * cost.input
            + f64::from(self.output) * cost.output
            + f64::from(self.cache_read) * cost.cache_read
            + f64::from(self.cache_write) * cost.cache_write;
        (total <= 9_007_199_254_740_991. && total.is_finite()).then_some(total.round() as u64)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_cached_input_and_reasoning_preserve_provider_costs() {
        let cases = [
            (
                OPENAI,
                "https://example.test/v1/chat/completions",
                json!({"usage":{"prompt_tokens":12,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":4},"completion_tokens_details":{"reasoning_tokens":2}}}),
                (8, 7, 4, 0, 2, 40),
            ),
            (
                MESSAGES,
                "https://example.test/v1/messages",
                json!({"usage":{"input_tokens":8,"output_tokens":7,"cache_read_input_tokens":4,"cache_creation_input_tokens":2}}),
                (8, 7, 4, 2, 0, 50),
            ),
            (
                RESPONSES,
                "https://example.test/v1/responses",
                json!({"type":"response.completed","response":{"usage":{"input_tokens":12,"output_tokens":7,"input_tokens_details":{"cached_tokens":4},"output_tokens_details":{"reasoning_tokens":2}}}}),
                (8, 7, 4, 0, 2, 40),
            ),
            (
                GEMINI,
                "https://example.test/v1beta/models/sample:generateContent",
                json!({"usageMetadata":{"promptTokenCount":12,"cachedContentTokenCount":4,"candidatesTokenCount":5,"thoughtsTokenCount":2}}),
                (8, 7, 4, 0, 2, 40),
            ),
        ];
        for (api, endpoint, fixture, expected) in cases {
            let definition = json!([{"id":"sample","name":"Sample","api":api,"maxTokens":128,
                "contextWindow":4096,"cost":{"input":2.0,"output":3.0,"cacheRead":0.75,"cacheWrite":5.0},
                "endpoint":endpoint,"secret":"MODEL_KEY_FIXTURE"}]);
            let models = parse(&kiana_json::stringify_native(&definition), false).unwrap();
            let model = &models[0];
            let line = kiana_json::stringify_native(&fixture);
            let mut meter = Meter::default();
            for fragment in format!("data: {line}\n").as_bytes().chunks(13) {
                meter.feed(fragment, true);
            }
            meter.finish();
            assert_eq!(
                (
                    meter.billable_input(api),
                    meter.output,
                    meter.cache_read,
                    meter.cache_write,
                    meter.reasoning,
                    meter.cost_micros(model).unwrap()
                ),
                expected,
                "{api}"
            );
            assert_eq!(Meter::default().cost_micros(model), None);
            let mut interrupted = Meter::default();
            interrupted.feed(b"data: {\"usage\":{\"input_tokens\":12", true);
            interrupted.finish();
            assert_eq!(interrupted.cost_micros(model), None);
        }
    }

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
