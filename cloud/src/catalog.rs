//! Deployment-supplied metadata and routing. Endpoints, secret binding names
//! and upstream credentials are never part of the published representation.
mod payload;
use crate::domain::{loopback, safe_label};
use kiana_protocol::hosted::{self, GEMINI, MESSAGES, OPENAI, RESPONSES};
pub(crate) use payload::Reject;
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
    /// 模型是否支持服务商自带的联网搜索。没填每千次搜索价格时不能打开。
    #[serde(default)]
    pub web_search: bool,
    /// 每千次搜索的价格，单位为美元。
    #[serde(default)]
    pub search_cost_per_1000: Option<f64>,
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
                    && self.cost.cache_write == 0.
                    && self.search_cost_per_1000.is_none_or(|price| price == 0.)))
            && self
                .search_cost_per_1000
                .is_none_or(|price| price.is_finite() && price >= 0.)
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

    /// 已开启且有价格时返回每千次搜索的价格。
    pub fn search_price(&self) -> Option<f64> {
        if !self.web_search || self.pricing == Pricing::Unlisted {
            return None;
        }
        self.search_cost_per_1000
            .filter(|price| price.is_finite() && *price >= 0.)
    }

    pub fn search_available(&self) -> bool {
        self.search_price().is_some()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn reserve_cost_micros(&self, max_searches: u32) -> Option<u64> {
        if self.pricing == Pricing::Unlisted {
            return None;
        }
        let input = self
            .cost
            .input
            .max(self.cost.cache_read)
            .max(self.cost.cache_write);
        let tokens =
            f64::from(self.context_window) * input + f64::from(self.max_tokens) * self.cost.output;
        let searches = if max_searches == 0 {
            0.
        } else {
            f64::from(max_searches) * self.search_price()? * 1000.
        };
        let reserve = tokens + searches;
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
        row["webSearch"] = json!(self.search_available());
        if let Some(price) = self.search_price() {
            row["searchCostPer1000"] = json!(price);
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
    sse: bool,
    search_usage: Option<u32>,
    search_usage_certain: bool,
    search_pending: BTreeSet<u64>,
    search_completed: BTreeSet<u64>,
    search_failed: BTreeSet<u64>,
    gemini_queries: BTreeSet<u64>,
    gemini_chunks: BTreeSet<u64>,
    chat_citations: BTreeSet<u64>,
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
            self.observe_search_usage(&value, usage);
            self.observe_search(&value);
        }
        self.buffer.clear();
    }
    pub fn feed(&mut self, bytes: &[u8], sse: bool) {
        const MAX: usize = 4 * 1024 * 1024;
        self.sse = sse;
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
    fn observe_search_usage(&mut self, value: &Value, usage: &Value) {
        let read = |n: Option<u64>| n.and_then(|n| u32::try_from(n).ok());
        let anthropic = read(
            usage
                .pointer("/server_tool_use/web_search_requests")
                .and_then(Value::as_u64),
        );
        let responses = read(
            usage
                .pointer("/tool_usage/web_search/num_requests")
                .or_else(|| value.pointer("/tool_usage/web_search/num_requests"))
                .or_else(|| value.pointer("/response/usage/tool_usage/web_search/num_requests"))
                .and_then(Value::as_u64),
        );
        let final_event = !self.sse
            || matches!(
                value["type"].as_str(),
                Some("message_delta" | "message_stop" | "response.completed" | "response.done")
            );
        for count in [anthropic, responses].into_iter().flatten() {
            self.search_usage = Some(self.search_usage.map_or(count, |old| old.max(count)));
            if final_event {
                self.search_usage_certain = true;
            }
        }
    }

    fn observe_search(&mut self, value: &Value) {
        for path in ["/content", "/message/content"] {
            if let Some(items) = value.pointer(path).and_then(Value::as_array) {
                for item in items {
                    self.observe_block(item);
                }
            }
        }
        if let Some(block) = value.get("content_block") {
            self.observe_block(block);
        }
        for path in ["/output", "/response/output"] {
            if let Some(items) = value.pointer(path).and_then(Value::as_array) {
                for item in items {
                    self.observe_item(item, true);
                }
            }
        }
        match value["type"].as_str() {
            Some("response.output_item.added") => {
                if let Some(item) = value.get("item") {
                    self.observe_item(item, false);
                }
            }
            Some("response.output_item.done") => {
                if let Some(item) = value.get("item") {
                    self.observe_item(item, true);
                }
            }
            Some("response.web_search_call.in_progress" | "response.web_search_call.searching") => {
                if let Some(id) = value["item_id"].as_str() {
                    self.mark_search(id, SearchState::Pending);
                }
            }
            Some("response.web_search_call.completed") => {
                if let Some(id) = value["item_id"].as_str() {
                    self.mark_search(id, SearchState::Completed);
                }
            }
            Some("response.web_search_call.failed") => {
                if let Some(id) = value["item_id"].as_str() {
                    self.mark_search(id, SearchState::Failed);
                }
            }
            _ => {}
        }
        if let Some(candidates) = value["candidates"].as_array() {
            for candidate in candidates {
                let Some(meta) = candidate
                    .get("groundingMetadata")
                    .filter(|meta| meta.is_object())
                else {
                    continue;
                };
                if let Some(queries) = meta["webSearchQueries"].as_array() {
                    for query in queries {
                        if let Some(text) = query.as_str() {
                            self.gemini_queries.insert(hash_text(text));
                        }
                    }
                }
                if let Some(chunks) = meta["groundingChunks"].as_array() {
                    for chunk in chunks {
                        self.gemini_chunks.insert(hash_text(&chunk.to_string()));
                    }
                }
            }
        }
        if let Some(choices) = value["choices"].as_array() {
            for choice in choices {
                if let Some(annotations) = choice.pointer("/message/annotations") {
                    self.observe_annotations(annotations);
                }
                if let Some(annotations) = choice.pointer("/delta/annotations") {
                    self.observe_annotations(annotations);
                }
            }
        }
    }

    fn observe_block(&mut self, block: &Value) {
        match block["type"].as_str() {
            Some("server_tool_use") if block["name"].as_str() == Some("web_search") => {
                let key = search_key(block["id"].as_str(), block);
                if !self.search_completed.contains(&key) && !self.search_failed.contains(&key) {
                    self.search_pending.insert(key);
                }
            }
            Some("web_search_tool_result") => {
                let key = search_key(block["tool_use_id"].as_str(), block);
                let content = &block["content"];
                let error = block.get("is_error").and_then(Value::as_bool) == Some(true)
                    || content.get("type").and_then(Value::as_str)
                        == Some("web_search_tool_result_error")
                    || content.as_array().is_some_and(|items| {
                        items.iter().any(|item| {
                            item.get("type").and_then(Value::as_str)
                                == Some("web_search_tool_result_error")
                        })
                    });
                if error {
                    self.search_pending.remove(&key);
                    self.search_completed.remove(&key);
                    self.search_failed.insert(key);
                } else {
                    self.search_pending.remove(&key);
                    self.search_failed.remove(&key);
                    self.search_completed.insert(key);
                }
            }
            _ => {}
        }
    }

    fn observe_item(&mut self, item: &Value, done: bool) {
        if item["type"].as_str() != Some("web_search_call") {
            return;
        }
        let key = search_key(item["id"].as_str(), item);
        let status = item["status"].as_str();
        if matches!(status, Some("failed" | "incomplete")) {
            self.search_pending.remove(&key);
            self.search_completed.remove(&key);
            self.search_failed.insert(key);
        } else if status == Some("completed") || (status.is_none() && done) {
            self.search_pending.remove(&key);
            self.search_failed.remove(&key);
            self.search_completed.insert(key);
        } else {
            self.search_pending.insert(key);
        }
    }

    fn mark_search(&mut self, id: &str, state: SearchState) {
        let key = hash_text(&format!("id:{id}"));
        match state {
            SearchState::Pending => {
                if !self.search_completed.contains(&key) && !self.search_failed.contains(&key) {
                    self.search_pending.insert(key);
                }
            }
            SearchState::Completed => {
                self.search_pending.remove(&key);
                self.search_failed.remove(&key);
                self.search_completed.insert(key);
            }
            SearchState::Failed => {
                self.search_pending.remove(&key);
                self.search_completed.remove(&key);
                self.search_failed.insert(key);
            }
        }
    }

    fn observe_annotations(&mut self, annotations: &Value) {
        let Some(items) = annotations.as_array() else {
            return;
        };
        for item in items {
            let citation = item.get("url_citation").unwrap_or(item);
            if item["type"].as_str() == Some("url_citation") || item.get("url_citation").is_some() {
                let url = citation["url"].as_str().unwrap_or_default();
                let start = citation["start_index"].as_u64().unwrap_or_default();
                let end = citation["end_index"].as_u64().unwrap_or_default();
                self.chat_citations
                    .insert(hash_text(&format!("{url}|{start}|{end}")));
            }
        }
    }

    fn known_records(&self, api: &str) -> Option<u32> {
        let count = match api {
            MESSAGES | RESPONSES => self.search_completed.len(),
            GEMINI => {
                if !self.gemini_queries.is_empty() {
                    self.gemini_queries.len()
                } else if !self.gemini_chunks.is_empty() {
                    return None;
                } else {
                    0
                }
            }
            OPENAI => self.chat_citations.len(),
            _ => return None,
        };
        u32::try_from(count).ok()
    }

    pub fn search_uses(
        &self,
        model: &Model,
        requested: bool,
        outcome: SearchOutcome,
    ) -> Option<u32> {
        if !requested {
            return Some(0);
        }
        if self.search_usage_certain {
            return self.search_usage.or(Some(0));
        }
        if let Some(count) = self.search_usage.filter(|count| *count > 0) {
            return Some(count);
        }
        match outcome {
            SearchOutcome::Completed => {
                if !self.search_pending.is_empty() {
                    return None;
                }
                self.known_records(&model.api)
            }
            SearchOutcome::Aborted => {
                if !self.search_pending.is_empty() {
                    return None;
                }
                if model.api == GEMINI
                    && self.gemini_queries.is_empty()
                    && !self.gemini_chunks.is_empty()
                {
                    return None;
                }
                if !self.search_completed.is_empty()
                    || !self.gemini_queries.is_empty()
                    || !self.chat_citations.is_empty()
                {
                    return self.known_records(&model.api);
                }
                if !self.search_failed.is_empty() {
                    return Some(0);
                }
                None
            }
        }
    }

    pub fn search_cost_micros(&self, uses: u32, model: &Model) -> Option<u64> {
        if uses == 0 {
            return Some(0);
        }
        let price = model.search_price()?;
        let total = f64::from(uses) * price * 1000.;
        (total <= 9_007_199_254_740_991. && total.is_finite()).then_some(total.round() as u64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchOutcome {
    Completed,
    Aborted,
}

#[derive(Clone, Copy)]
enum SearchState {
    Pending,
    Completed,
    Failed,
}

fn hash_text(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn search_key(id: Option<&str>, fallback: &Value) -> u64 {
    match id {
        Some(id) => hash_text(&format!("id:{id}")),
        None => hash_text(&fallback.to_string()),
    }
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

    fn search_model(api: &str, price: Option<f64>, web_search: bool) -> Model {
        let mut value = json!({"id":"sample","name":"Sample","api":api,"maxTokens":40,
            "contextWindow":48,"cost":{"input":2.0,"output":4.0},"webSearch":web_search,
            "endpoint":"https://example.test/v1beta/models/sample:generateContent",
            "secret":"MODEL_KEY_FIXTURE"});
        if let Some(price) = price {
            value["searchCostPer1000"] = json!(price);
        }
        let mut models = parse(&json!([value]).to_string(), false).unwrap();
        models.remove(0)
    }

    fn sse_meter(lines: &[Value]) -> Meter {
        let mut meter = Meter::default();
        for line in lines {
            let frame = format!("data: {}\n\n", kiana_json::stringify_native(line));
            meter.feed(frame.as_bytes(), true);
        }
        meter.finish();
        meter
    }

    fn json_meter(value: &Value) -> Meter {
        let line = kiana_json::stringify_native(value);
        let mut meter = Meter::default();
        meter.feed(line.as_bytes(), false);
        meter.finish();
        meter
    }

    #[test]
    fn catalog_publishes_search_capability_and_price_only_when_priced() {
        let priced = search_model(MESSAGES, Some(12.5), true);
        let entry = priced.catalog_entry("https://worker.example");
        assert_eq!(entry["webSearch"], json!(true));
        assert_eq!(entry["searchCostPer1000"], json!(12.5));
        assert_eq!(priced.search_price(), Some(12.5));
        assert!(priced.search_available());
        let unpriced = search_model(MESSAGES, None, true);
        let entry = unpriced.catalog_entry("https://worker.example");
        assert_eq!(entry["webSearch"], json!(false));
        assert!(entry.get("searchCostPer1000").is_none());
        assert_eq!(unpriced.search_price(), None);
        assert!(!unpriced.search_available());
        let disabled = search_model(MESSAGES, Some(12.5), false);
        let entry = disabled.catalog_entry("https://worker.example");
        assert_eq!(entry["webSearch"], json!(false));
        assert!(entry.get("searchCostPer1000").is_none());
        assert!(!disabled.search_available());
        let unlisted = search_model(MESSAGES, Some(12.5), true);
        let mut value = json!({"id":"sample","name":"Sample","api":MESSAGES,"maxTokens":40,
            "contextWindow":48,"cost":{"input":2.0,"output":4.0},"webSearch":true,
            "searchCostPer1000":12.5,"pricing":"unlisted",
            "endpoint":"https://example.test/v1/messages","secret":"MODEL_KEY_FIXTURE"});
        let unlisted_parsed = parse(&json!([value.clone()]).to_string(), false).unwrap();
        assert!(!unlisted_parsed[0].search_available());
        assert!(
            unlisted_parsed[0]
                .catalog_entry("https://worker.example")
                .get("searchCostPer1000")
                .is_none()
        );
        assert_eq!(Meter::default().search_cost_micros(0, &unlisted), Some(0));
        value["searchCostPer1000"] = json!(-1.0);
        assert!(parse(&json!([value]).to_string(), false).is_none());
        assert_eq!(Meter::default().search_cost_micros(1, &priced), Some(12500));
        assert_eq!(Meter::default().search_cost_micros(3, &priced), Some(37500));
        assert_eq!(Meter::default().search_cost_micros(2, &unpriced), None);
    }

    #[test]
    fn anthropic_search_counts_provider_usage_and_deduplicates_blocks() {
        let model = search_model(MESSAGES, Some(10.0), true);
        let blocks = [
            json!({"type":"content_block_start","index":0,"content_block":{
                "type":"server_tool_use","id":"ws_1","name":"web_search","input":{}}}),
            json!({"type":"content_block_start","index":0,"content_block":{
                "type":"server_tool_use","id":"ws_1","name":"web_search","input":{}}}),
            json!({"type":"content_block_start","index":1,"content_block":{
                "type":"web_search_tool_result","tool_use_id":"ws_1",
                "content":[{"type":"web_search_result","url":"https://a.example","title":"A"}]}}),
            json!({"type":"content_block_start","index":1,"content_block":{
                "type":"web_search_tool_result","tool_use_id":"ws_1",
                "content":[{"type":"web_search_result","url":"https://a.example","title":"A"}]}}),
        ];
        let mut lines = blocks.to_vec();
        lines.push(
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},
            "usage":{"output_tokens":5,"server_tool_use":{"web_search_requests":1}}}),
        );
        lines.push(json!({"type":"message_stop"}));
        let meter = sse_meter(&lines);
        assert_eq!(
            meter.search_uses(&model, true, SearchOutcome::Completed),
            Some(1)
        );
        assert_eq!(meter.search_cost_micros(1, &model), Some(10000));
        let aborted = sse_meter(&blocks);
        assert_eq!(
            aborted.search_uses(&model, true, SearchOutcome::Aborted),
            Some(1)
        );
        let pending = sse_meter(&blocks[..2]);
        assert_eq!(
            pending.search_uses(&model, true, SearchOutcome::Aborted),
            None
        );
        assert_eq!(
            pending.search_uses(&model, true, SearchOutcome::Completed),
            None
        );
        let failed = sse_meter(&[
            blocks[0].clone(),
            json!({"type":"content_block_start","index":1,"content_block":{
                "type":"web_search_tool_result","tool_use_id":"ws_1","is_error":true,
                "content":{"type":"web_search_tool_result_error","error_code":"unavailable"}}}),
        ]);
        assert_eq!(
            failed.search_uses(&model, true, SearchOutcome::Completed),
            Some(0)
        );
        assert_eq!(
            failed.search_uses(&model, true, SearchOutcome::Aborted),
            Some(0)
        );
        assert_eq!(
            failed.search_uses(&model, false, SearchOutcome::Aborted),
            Some(0)
        );
        let response = json!({"type":"message","role":"assistant","content":[
            {"type":"server_tool_use","id":"ws_1","name":"web_search","input":{"query":"x"}},
            {"type":"web_search_tool_result","tool_use_id":"ws_1","content":[]},
            {"type":"server_tool_use","id":"ws_2","name":"web_search","input":{"query":"y"}},
            {"type":"web_search_tool_result","tool_use_id":"ws_2","content":[]}],
            "usage":{"input_tokens":10,"output_tokens":5,
                "server_tool_use":{"web_search_requests":2}}});
        let meter = json_meter(&response);
        assert_eq!(
            meter.search_uses(&model, true, SearchOutcome::Completed),
            Some(2)
        );
        assert_eq!(meter.search_cost_micros(2, &model), Some(20000));
        let no_usage = json!({"type":"message","role":"assistant","content":[],
            "usage":{"input_tokens":10,"output_tokens":5}});
        assert_eq!(
            json_meter(&no_usage).search_uses(&model, true, SearchOutcome::Completed),
            Some(0)
        );
        assert_eq!(
            json_meter(&no_usage).search_uses(&model, true, SearchOutcome::Aborted),
            None
        );
        let zero_usage = json!({"type":"message","role":"assistant","content":[],
            "usage":{"input_tokens":10,"output_tokens":5,
                "server_tool_use":{"web_search_requests":0}}});
        assert_eq!(
            json_meter(&zero_usage).search_uses(&model, true, SearchOutcome::Completed),
            Some(0)
        );
    }

    #[test]
    fn responses_search_counts_completed_calls_and_provider_usage() {
        let model = search_model(RESPONSES, Some(10.0), true);
        let response = json!({"type":"response.completed","response":{"output":[
            {"type":"web_search_call","id":"ws_1","status":"completed"},
            {"type":"web_search_call","id":"ws_1","status":"completed"},
            {"type":"web_search_call","id":"ws_2","status":"completed"},
            {"type":"web_search_call","id":"ws_3","status":"completed"}],
            "usage":{"input_tokens":10,"output_tokens":5,
                "tool_usage":{"web_search":{"num_requests":3}}}}});
        let meter = json_meter(&response);
        assert_eq!(
            meter.search_uses(&model, true, SearchOutcome::Completed),
            Some(3)
        );
        assert_eq!(meter.search_cost_micros(3, &model), Some(30000));
        let stream = sse_meter(&[
            json!({"type":"response.output_item.added","item":{"type":"web_search_call","id":"ws_1","status":"in_progress"}}),
            json!({"type":"response.web_search_call.searching","item_id":"ws_1"}),
            json!({"type":"response.web_search_call.completed","item_id":"ws_1"}),
            json!({"type":"response.web_search_call.completed","item_id":"ws_1"}),
            json!({"type":"response.output_item.done","item":{"type":"web_search_call","id":"ws_2","status":"completed"}}),
            json!({"type":"response.output_item.done","item":{"type":"web_search_call","id":"ws_3","status":"completed"}}),
            json!({"type":"response.completed","response":{"usage":{"input_tokens":10,"output_tokens":5,
                "tool_usage":{"web_search":{"num_requests":3}}}}}),
        ]);
        assert_eq!(
            stream.search_uses(&model, true, SearchOutcome::Completed),
            Some(3)
        );
        let without_usage = sse_meter(&[
            json!({"type":"response.output_item.done","item":{"type":"web_search_call","id":"ws_1","status":"completed"}}),
            json!({"type":"response.output_item.done","item":{"type":"web_search_call","id":"ws_2","status":"completed"}}),
        ]);
        assert_eq!(
            without_usage.search_uses(&model, true, SearchOutcome::Aborted),
            Some(2)
        );
        let failed =
            sse_meter(&[json!({"type":"response.web_search_call.failed","item_id":"ws_1"})]);
        assert_eq!(
            failed.search_uses(&model, true, SearchOutcome::Completed),
            Some(0)
        );
        assert_eq!(
            failed.search_uses(&model, true, SearchOutcome::Aborted),
            Some(0)
        );
        let pending =
            sse_meter(&[json!({"type":"response.web_search_call.searching","item_id":"ws_1"})]);
        assert_eq!(
            pending.search_uses(&model, true, SearchOutcome::Aborted),
            None
        );
        let legacy_usage = json!({"type":"response.completed","response":{"output":[
            {"type":"web_search_call","id":"ws_1","status":"completed"}],
            "usage":{"input_tokens":10,"output_tokens":5,
                "tool_usage":{"web_search":{"num_requests":4}}}}});
        assert_eq!(
            json_meter(&legacy_usage).search_uses(&model, true, SearchOutcome::Completed),
            Some(4)
        );
    }

    #[test]
    fn openai_and_gemini_count_unique_search_records() {
        let openai = search_model(OPENAI, Some(10.0), true);
        let chat = json!({"choices":[{"message":{"annotations":[
            {"type":"url_citation","url_citation":{"url":"https://a.example","start_index":0,"end_index":10}},
            {"type":"url_citation","url_citation":{"url":"https://a.example","start_index":0,"end_index":10}},
            {"type":"url_citation","url_citation":{"url":"https://b.example","start_index":10,"end_index":20}}]}}],
            "usage":{"prompt_tokens":10,"completion_tokens":5}});
        let meter = json_meter(&chat);
        assert_eq!(
            meter.search_uses(&openai, true, SearchOutcome::Completed),
            Some(2)
        );
        assert_eq!(meter.search_cost_micros(2, &openai), Some(20000));
        let stream = sse_meter(&[
            json!({"choices":[{"delta":{"annotations":[
                {"type":"url_citation","url_citation":{"url":"https://a.example","start_index":0,"end_index":10}}]}}]}),
            json!({"choices":[{"delta":{"annotations":[
                {"type":"url_citation","url_citation":{"url":"https://a.example","start_index":0,"end_index":10}},
                {"type":"url_citation","url_citation":{"url":"https://b.example","start_index":10,"end_index":20}}]}}]}),
        ]);
        assert_eq!(
            stream.search_uses(&openai, true, SearchOutcome::Aborted),
            Some(2)
        );
        let empty = json!({"choices":[{"message":{"content":"no search"}}],
            "usage":{"prompt_tokens":10,"completion_tokens":5}});
        assert_eq!(
            json_meter(&empty).search_uses(&openai, true, SearchOutcome::Completed),
            Some(0)
        );
        assert_eq!(
            json_meter(&empty).search_uses(&openai, true, SearchOutcome::Aborted),
            None
        );
        let gemini = search_model(GEMINI, Some(10.0), true);
        let search = json!({"candidates":[{"content":{"parts":[{"text":"hi"}]},
            "groundingMetadata":{"webSearchQueries":["a","b"],
                "groundingChunks":[{"web":{"uri":"https://a.example"}}]}}],
            "usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}});
        let meter = json_meter(&search);
        assert_eq!(
            meter.search_uses(&gemini, true, SearchOutcome::Completed),
            Some(2)
        );
        assert_eq!(meter.search_cost_micros(2, &gemini), Some(20000));
        let stream = sse_meter(&[
            json!({"candidates":[{"groundingMetadata":{"webSearchQueries":["a"]}}]}),
            json!({"candidates":[{"groundingMetadata":{"webSearchQueries":["a","b","c"],
                "groundingChunks":[{"web":{"uri":"https://a.example"}}]}}]}),
        ]);
        assert_eq!(
            stream.search_uses(&gemini, true, SearchOutcome::Aborted),
            Some(3)
        );
        let chunks_only = json!({"candidates":[{"groundingMetadata":{
            "groundingChunks":[{"web":{"uri":"https://a.example"}}]}}],
            "usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}});
        let meter = json_meter(&chunks_only);
        assert_eq!(
            meter.search_uses(&gemini, true, SearchOutcome::Completed),
            None
        );
        assert_eq!(
            meter.search_uses(&gemini, true, SearchOutcome::Aborted),
            None
        );
        assert_eq!(json_meter(&json!({"candidates":[],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":5}}))
            .search_uses(&gemini, true, SearchOutcome::Completed), Some(0));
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
