//! Validate and bound the original protocol before charging a request. The
//! public model ID selects a catalog entry, never a new upstream URL.
use super::Model;
use kiana_protocol::hosted::{GEMINI, MESSAGES, OPENAI, RESPONSES, Route};
use serde_json::{Map, Value, json};

pub const SEARCH_MAX_USES: u32 = 100;

// `payload` 里有用户的对话，正式程序不提供打印它的办法，只有测试能打印。
#[cfg_attr(test, derive(Debug))]
pub struct Prepared {
    pub endpoint: String,
    pub payload: Value,
    pub stream: bool,
    pub search: Option<SearchPlan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchPlan {
    pub max_uses: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Invalid,
    SearchUnavailable,
    SearchDisabled,
    ToolDenied,
}

type Object = Map<String, Value>;

#[derive(Default)]
struct ToolScan {
    search: bool,
    max_uses: Option<u32>,
}

fn cap(body: &mut Object, key: &str, limit: u32) -> Option<()> {
    let value = body.entry(key).or_insert(json!(limit)).as_u64()?;
    (1..=u64::from(limit)).contains(&value).then_some(())
}

fn array(body: &Object, key: &str) -> bool {
    body.get(key)
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}

// A shared provider project cannot resolve references to a caller's private
// conversations, uploaded files or hosted tools. Inline function calls and
// encrypted reasoning items remain available for stateless multi-turn use.
fn private_reference(value: &Value) -> bool {
    match value {
        Value::Object(obj) => {
            obj.get("type").is_some_and(|v| v == "item_reference")
                || ["file_id", "fileData", "file_data"]
                    .iter()
                    .any(|key| obj.contains_key(*key))
                || obj.values().any(private_reference)
        }
        Value::Array(items) => items.iter().any(private_reference),
        _ => false,
    }
}

// Do not allow a hosted-tool reference to be hidden inside a namespace.
fn inline_only(tools: &Value) -> bool {
    tools.as_array().is_some_and(|list| {
        list.iter().all(|tool| match tool["type"].as_str() {
            Some("function" | "custom") => true,
            Some("namespace") => inline_only(&tool["tools"]),
            _ => false,
        })
    })
}

fn field_text(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|text| {
        !text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
    })
}

fn country_code(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|code| code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()))
}

fn domains(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items.len() <= 100
            && items.iter().all(|item| {
                item.as_str().is_some_and(|domain| {
                    !domain.is_empty()
                        && domain.len() <= 253
                        && !domain.chars().any(|c| c.is_whitespace() || c.is_control())
                })
            })
    })
}

fn location_fields(approx: &Object) -> bool {
    approx.iter().all(|(key, value)| match key.as_str() {
        "city" | "region" | "timezone" => field_text(value, 100),
        "country" => country_code(value),
        _ => false,
    })
}

// Anthropic: {type:"approximate", city?, country?, region?, timezone?}.
fn anthropic_location(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.get("type").and_then(Value::as_str) == Some("approximate")
        && obj.iter().all(|(key, value)| match key.as_str() {
            "type" => true,
            "city" | "region" | "timezone" => field_text(value, 100),
            "country" => country_code(value),
            _ => false,
        })
}

// OpenAI: {type:"approximate", approximate:{city?, country?, region?, timezone?}}.
fn openai_location(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) != Some("approximate")
        || obj
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "approximate"))
    {
        return false;
    }
    match obj.get("approximate") {
        None => true,
        Some(value) => value.as_object().is_some_and(location_fields),
    }
}

fn messages_tools(body: &mut Object, limit: Option<u32>) -> Result<ToolScan, Reject> {
    let Some(tools) = body.get_mut("tools") else {
        return Ok(ToolScan::default());
    };
    let list = tools.as_array_mut().ok_or(Reject::Invalid)?;
    let mut scan = ToolScan::default();
    for tool in list {
        let obj = tool.as_object_mut().ok_or(Reject::Invalid)?;
        match obj.get("type") {
            None => {}
            Some(Value::String(kind)) if kind.as_str() == "web_search_20250305" => {
                if scan.search {
                    return Err(Reject::Invalid);
                }
                scan.search = true;
                if obj.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "type"
                            | "name"
                            | "max_uses"
                            | "allowed_domains"
                            | "blocked_domains"
                            | "user_location"
                    )
                }) {
                    return Err(Reject::ToolDenied);
                }
                match obj.get("name") {
                    None => {
                        obj.insert("name".into(), json!("web_search"));
                    }
                    Some(name) if name.as_str() == Some("web_search") => {}
                    Some(_) => return Err(Reject::ToolDenied),
                }
                if obj.contains_key("allowed_domains") && obj.contains_key("blocked_domains") {
                    return Err(Reject::ToolDenied);
                }
                for key in ["allowed_domains", "blocked_domains"] {
                    if let Some(value) = obj.get(key)
                        && !domains(value)
                    {
                        return Err(Reject::ToolDenied);
                    }
                }
                if let Some(value) = obj.get("user_location")
                    && !anthropic_location(value)
                {
                    return Err(Reject::ToolDenied);
                }
                let requested = match obj.get("max_uses") {
                    None => None,
                    Some(value) => Some(
                        value
                            .as_u64()
                            .filter(|uses| *uses >= 1 && *uses <= u64::from(u32::MAX))
                            .ok_or(Reject::ToolDenied)?,
                    ),
                };
                if let Some(limit) = limit {
                    let effective = requested.map_or(limit, |uses| {
                        u32::try_from(uses.min(u64::from(limit))).unwrap_or(limit)
                    });
                    obj.insert("max_uses".into(), json!(effective));
                    scan.max_uses = Some(effective);
                } else {
                    scan.max_uses = requested.and_then(|uses| u32::try_from(uses).ok());
                }
            }
            Some(_) => return Err(Reject::ToolDenied),
        }
    }
    Ok(scan)
}

fn responses_tools(body: &mut Object, limit: Option<u32>) -> Result<ToolScan, Reject> {
    let requested = match body.get("max_tool_calls") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .filter(|calls| *calls >= 1)
                .ok_or(Reject::Invalid)?,
        ),
    };
    let Some(tools) = body.get("tools") else {
        return Ok(ToolScan::default());
    };
    let list = tools.as_array().ok_or(Reject::Invalid)?;
    let mut scan = ToolScan::default();
    for tool in list {
        let obj = tool.as_object().ok_or(Reject::Invalid)?;
        match obj.get("type").and_then(Value::as_str) {
            Some("function" | "custom") => {}
            Some("namespace") => {
                if !inline_only(&tool["tools"]) {
                    return Err(Reject::ToolDenied);
                }
            }
            Some("web_search" | "web_search_2025_08_26") => {
                if scan.search {
                    return Err(Reject::Invalid);
                }
                scan.search = true;
                if obj.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "type" | "filters" | "search_context_size" | "user_location"
                    )
                }) {
                    return Err(Reject::ToolDenied);
                }
                if let Some(filters) = obj.get("filters") {
                    let filters = filters.as_object().ok_or(Reject::ToolDenied)?;
                    if filters.keys().any(|key| key.as_str() != "allowed_domains") {
                        return Err(Reject::ToolDenied);
                    }
                    if let Some(value) = filters.get("allowed_domains")
                        && !domains(value)
                    {
                        return Err(Reject::ToolDenied);
                    }
                }
                if obj
                    .get("search_context_size")
                    .is_some_and(|value| !matches!(value.as_str(), Some("low" | "medium" | "high")))
                {
                    return Err(Reject::ToolDenied);
                }
                if obj
                    .get("user_location")
                    .is_some_and(|value| !openai_location(value))
                {
                    return Err(Reject::ToolDenied);
                }
            }
            _ => return Err(Reject::ToolDenied),
        }
    }
    // Search is the only built-in tool let through, so the response-wide cap on
    // built-in calls is the search cap. Reserving for it alone would not stop
    // the upstream from searching more.
    if let Some(limit) = limit.filter(|_| scan.search) {
        let effective = requested.map_or(limit, |calls| {
            u32::try_from(calls.min(u64::from(limit))).unwrap_or(limit)
        });
        body.insert("max_tool_calls".into(), json!(effective));
        scan.max_uses = Some(effective);
    }
    Ok(scan)
}

fn openai_tools(body: &mut Object) -> Result<ToolScan, Reject> {
    if let Some(tools) = body.get("tools") {
        let list = tools.as_array().ok_or(Reject::Invalid)?;
        for tool in list {
            let obj = tool.as_object().ok_or(Reject::Invalid)?;
            if !matches!(
                obj.get("type").and_then(Value::as_str),
                Some("function" | "custom")
            ) {
                return Err(Reject::ToolDenied);
            }
        }
    }
    let Some(options) = body.get("web_search_options") else {
        return Ok(ToolScan::default());
    };
    let obj = options.as_object().ok_or(Reject::Invalid)?;
    for (key, value) in obj {
        match key.as_str() {
            "search_context_size" => {
                if !matches!(value.as_str(), Some("low" | "medium" | "high")) {
                    return Err(Reject::ToolDenied);
                }
            }
            "user_location" => {
                if !openai_location(value) {
                    return Err(Reject::ToolDenied);
                }
            }
            _ => return Err(Reject::ToolDenied),
        }
    }
    Ok(ToolScan {
        search: true,
        max_uses: None,
    })
}

fn gemini_tools(body: &mut Object) -> Result<ToolScan, Reject> {
    let Some(tools) = body.get("tools") else {
        return Ok(ToolScan::default());
    };
    let list = tools.as_array().ok_or(Reject::Invalid)?;
    let mut scan = ToolScan::default();
    for tool in list {
        let obj = tool.as_object().ok_or(Reject::Invalid)?;
        for (key, value) in obj {
            match key.as_str() {
                "functionDeclarations" | "function_declarations" => {}
                "google_search" | "googleSearch" => {
                    if scan.search || value.as_object().is_none_or(|obj| !obj.is_empty()) {
                        return Err(if scan.search {
                            Reject::Invalid
                        } else {
                            Reject::ToolDenied
                        });
                    }
                    scan.search = true;
                }
                _ => return Err(Reject::ToolDenied),
            }
        }
    }
    Ok(scan)
}

fn responses(body: &mut Object, limit: u32) -> Option<()> {
    let input = body.get("input")?;
    if !(input.as_str().is_some_and(|s| !s.trim().is_empty()) || array(body, "input"))
        || private_reference(input)
        || [
            "previous_response_id",
            "conversation",
            "prompt",
            "max_tokens",
            "max_completion_tokens",
        ]
        .iter()
        .any(|key| body.contains_key(*key))
        || body.get("background").is_some_and(|v| v != false)
    {
        return None;
    }
    body.insert("store".into(), json!(false));
    cap(body, "max_output_tokens", limit)
}

// Gemini accepts equivalent proto and JSON spellings. Normalize at the
// boundary and reject duplicates so the upstream cannot apply a second cap.
fn canonical(body: &mut Object, snake: &str, camel: &str) -> Option<()> {
    if let Some(v) = body.remove(snake)
        && body.insert(camel.into(), v).is_some()
    {
        return None;
    }
    Some(())
}

fn gemini(body: &mut Object, limit: u32) -> Option<()> {
    if !array(body, "contents")
        || private_reference(&body["contents"])
        || body
            .get("systemInstruction")
            .or_else(|| body.get("system_instruction"))
            .is_some_and(private_reference)
        || [
            "model",
            "stream",
            "cachedContent",
            "cached_content",
            "max_tokens",
            "max_output_tokens",
            "max_completion_tokens",
        ]
        .iter()
        .any(|key| body.contains_key(*key))
    {
        return None;
    }
    canonical(body, "generation_config", "generationConfig")?;
    let config = body
        .entry("generationConfig")
        .or_insert(json!({}))
        .as_object_mut()?;
    canonical(config, "candidate_count", "candidateCount")?;
    canonical(config, "max_output_tokens", "maxOutputTokens")?;
    if config
        .get("candidateCount")
        .is_some_and(|n| n.as_u64() != Some(1))
    {
        return None;
    }
    cap(config, "maxOutputTokens", limit)
}

impl Model {
    pub fn prepare(
        &self,
        route: Route<'_>,
        mut payload: Value,
        search_limit: Option<u32>,
    ) -> Result<Prepared, Reject> {
        let body = payload.as_object_mut().ok_or(Reject::Invalid)?;
        let requested_model = route
            .model
            .or_else(|| body.get("model").and_then(Value::as_str));
        if route.api != self.api
            || requested_model != Some(self.id.as_str())
            || body.get("n").is_some_and(|n| n.as_u64() != Some(1))
            || body.get("stream").is_some_and(|s| !s.is_boolean())
        {
            return Err(Reject::Invalid);
        }
        for key in [
            "api_key",
            "apiKey",
            "api_base",
            "base_url",
            "baseURL",
            "headers",
            "extra_headers",
            "provider",
            "webhook",
            "fallbacks",
            "store",
            "metadata",
            "user",
        ] {
            body.remove(key);
        }
        let stream = route
            .stream
            .unwrap_or_else(|| body.get("stream") == Some(&Value::Bool(true)));
        let valid_limit = search_limit.filter(|limit| (1..=SEARCH_MAX_USES).contains(limit));
        let mut endpoint = self.endpoint.clone();
        let scan = match route.api {
            OPENAI | MESSAGES => {
                if !array(body, "messages") || body.contains_key("max_output_tokens") {
                    return Err(Reject::Invalid);
                }
                let key = if body.contains_key("max_completion_tokens") {
                    if route.api == MESSAGES || body.contains_key("max_tokens") {
                        return Err(Reject::Invalid);
                    }
                    "max_completion_tokens"
                } else {
                    "max_tokens"
                };
                cap(body, key, self.max_tokens).ok_or(Reject::Invalid)?;
                if stream && route.api == OPENAI {
                    body.insert("stream_options".into(), json!({"include_usage":true}));
                }
                if route.api == OPENAI {
                    openai_tools(body)?
                } else {
                    messages_tools(body, valid_limit)?
                }
            }
            RESPONSES => {
                responses(body, self.max_tokens).ok_or(Reject::Invalid)?;
                responses_tools(body, valid_limit)?
            }
            GEMINI => {
                gemini(body, self.max_tokens).ok_or(Reject::Invalid)?;
                gemini_tools(body)?
            }
            _ => return Err(Reject::Invalid),
        };
        let search = if scan.search {
            if !self.search_available() {
                return Err(Reject::SearchUnavailable);
            }
            let limit = valid_limit.ok_or(Reject::SearchDisabled)?;
            Some(SearchPlan {
                max_uses: scan.max_uses.unwrap_or(limit),
            })
        } else {
            None
        };
        if route.api == GEMINI && stream {
            endpoint = format!(
                "{}:streamGenerateContent?alt=sse",
                self.endpoint
                    .strip_suffix(":generateContent")
                    .ok_or(Reject::Invalid)?
            );
        }
        Ok(Prepared {
            endpoint,
            payload,
            stream,
            search,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use kiana_protocol::hosted::route;

    fn model(api: &str) -> Model {
        serde_json::from_value(json!({"id":"one","name":"One","api":api,"maxTokens":40,"contextWindow":48,
            "cost":{"input":0,"output":0},"endpoint":"https://test.example/v1beta/models/private:generateContent",
            "secret":"MODEL_KEY_LOCAL"})).unwrap()
    }

    fn search_model(api: &str) -> Model {
        serde_json::from_value(
            json!({"id":"one","name":"One","api":api,"maxTokens":40,"contextWindow":48,
            "cost":{"input":0,"output":0},"webSearch":true,"searchCostPer1000":10,
            "endpoint":"https://test.example/v1beta/models/private:generateContent",
            "secret":"MODEL_KEY_LOCAL"}),
        )
        .unwrap()
    }

    #[test]
    fn gemini_caps_aliases_and_uses_only_the_operator_url() {
        let m = model(GEMINI);
        let r = route("/v1beta/models/one:streamGenerateContent?alt=sse").unwrap();
        let make = |config| m.prepare(r, json!({"contents":[{}],"generation_config":config}), None);
        let request = make(json!({"max_output_tokens":2})).unwrap();
        assert!(request.stream);
        assert!(
            m.prepare(
                r,
                json!({"contents":[{"parts":[{"fileData":{"fileUri":"private"}}]}]}),
                None
            )
            .is_err()
        );
        assert!(
            m.prepare(
                r,
                json!({"contents":[{}],"tools":[{"fileSearch":{}}]}),
                None
            )
            .is_err()
        );
        assert_eq!(request.payload["generationConfig"]["maxOutputTokens"], 2);
        assert!(
            request
                .endpoint
                .ends_with("/private:streamGenerateContent?alt=sse")
        );
        for bad in [
            json!({"max_output_tokens":3,"maxOutputTokens":1}),
            json!({"candidate_count":2}),
            json!({"maxOutputTokens":41}),
            json!({"maxOutputTokens":0}),
            json!(null),
        ] {
            assert!(make(bad).is_err());
        }
        assert!(
            m.prepare(
                r,
                json!({"contents":[{}],"generationConfig":{},"generation_config":{}}),
                None
            )
            .is_err()
        );
        assert!(
            m.prepare(r, json!({"contents":[{}],"model":"private"}), None)
                .is_err()
        );
    }

    #[test]
    fn responses_accepts_inline_reasoning_but_no_provider_state() {
        let m = model(RESPONSES);
        let r = route("/v1/responses").unwrap();
        let mut body = json!({"model":"one","input":[{"role":"user","content":"hello"}],
            "reasoning":{"summary":"auto"},"stream":true,"store":true,"api_key":"drop-me"});
        let result = m.prepare(r, body.clone(), None).unwrap();
        assert_eq!(result.payload["store"], false);
        assert_eq!(result.payload["reasoning"], body["reasoning"]);
        assert_eq!(result.payload["max_output_tokens"], 40);
        assert!(result.payload.get("api_key").is_none());
        assert!(result.stream);
        for (key, v) in [
            ("input", json!([])),
            ("input", json!([{"type":"item_reference","id":"x"}])),
            ("previous_response_id", json!("x")),
            ("conversation", json!("x")),
            ("background", json!(true)),
            ("max_tokens", json!(1)),
            ("max_output_tokens", json!(41)),
            ("tools", json!([{"type":"file_search"}])),
            (
                "tools",
                json!([{"type":"namespace","tools":[{"type":"file_search"}]}]),
            ),
        ] {
            body[key] = v;
            assert!(m.prepare(r, body.clone(), None).is_err(), "{key}");
            body.as_object_mut().unwrap().remove(key);
            body["input"] = json!("hello");
        }
    }

    #[test]
    fn native_usage_is_cumulative_across_split_sse_frames() {
        for (frame, expected) in [
            (
                json!({"type":"response.completed","response":{"usage":{"input_tokens":11,"output_tokens":8}}}),
                (11, 8),
            ),
            (
                json!({"usageMetadata":{"promptTokenCount":6,"candidatesTokenCount":9,"thoughtsTokenCount":3}}),
                (6, 12),
            ),
        ] {
            let mut meter = super::super::Meter::default();
            for piece in format!("data: {frame}\r\n\ndata: {frame}")
                .as_bytes()
                .chunks(3)
            {
                meter.feed(piece, true);
            }
            meter.finish();
            assert!(meter.observed);
            assert_eq!((meter.input, meter.output), expected);
        }
    }

    #[test]
    fn search_tools_are_capped_and_unknown_tools_are_rejected() {
        let messages = search_model(MESSAGES);
        let r = route("/v1/messages").unwrap();
        let result = messages
            .prepare(
                r,
                json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                    "tools":[{"type":"web_search_20250305","name":"web_search","max_uses":50,
                        "allowed_domains":["example.com"],
                        "user_location":{"type":"approximate","country":"US"}}]}),
                Some(5),
            )
            .unwrap();
        assert_eq!(result.search, Some(SearchPlan { max_uses: 5 }));
        assert_eq!(result.payload["tools"][0]["max_uses"], 5);
        let lower = messages
            .prepare(
                r,
                json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                    "tools":[{"type":"web_search_20250305","max_uses":2}]}),
                Some(5),
            )
            .unwrap();
        assert_eq!(lower.search, Some(SearchPlan { max_uses: 2 }));
        assert_eq!(lower.payload["tools"][0]["max_uses"], 2);
        for tool in [
            json!({"type":"web_fetch_20250910","name":"web_fetch"}),
            json!({"type":"web_search_20250305","name":"web_search","unknown":true}),
            json!({"type":"web_search_20250305","allowed_domains":["a.com"],"blocked_domains":["b.com"]}),
        ] {
            assert_eq!(
                messages
                    .prepare(
                        r,
                        json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                            "tools":[tool]}),
                        Some(5),
                    )
                    .unwrap_err(),
                Reject::ToolDenied
            );
        }
        assert_eq!(
            messages
                .prepare(
                    r,
                    json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                        "tools":[{"type":"web_search_20250305"}]}),
                    None,
                )
                .unwrap_err(),
            Reject::SearchDisabled
        );
        assert_eq!(
            model(MESSAGES)
                .prepare(
                    r,
                    json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                        "tools":[{"type":"web_search_20250305"}]}),
                    Some(5),
                )
                .unwrap_err(),
            Reject::SearchUnavailable
        );
        let responses = search_model(RESPONSES);
        let r = route("/v1/responses").unwrap();
        let result = responses
            .prepare(
                r,
                json!({"model":"one","input":"hi","tools":[{"type":"web_search","filters":{"allowed_domains":["example.com"]}}]}),
                Some(4),
            )
            .unwrap();
        assert_eq!(result.search, Some(SearchPlan { max_uses: 4 }));
        assert_eq!(result.payload["max_tool_calls"], 4);
        for (asked, sent) in [(100, 4), (2, 2)] {
            let result = responses
                .prepare(
                    r,
                    json!({"model":"one","input":"hi","max_tool_calls":asked,"tools":[{"type":"web_search"}]}),
                    Some(4),
                )
                .unwrap();
            assert_eq!(result.payload["max_tool_calls"], sent);
            assert_eq!(result.search, Some(SearchPlan { max_uses: sent }));
        }
        assert_eq!(
            responses
                .prepare(
                    r,
                    json!({"model":"one","input":"hi","tools":[{"type":"web_search","max_uses":3}]}),
                    Some(4),
                )
                .unwrap_err(),
            Reject::ToolDenied
        );
        let openai = search_model(OPENAI);
        let r = route("/v1/chat/completions").unwrap();
        let result = openai
            .prepare(
                r,
                json!({"model":"one","messages":[{"role":"user","content":"hi"}],
                    "web_search_options":{"search_context_size":"low",
                        "user_location":{"type":"approximate","approximate":{"country":"US"}}}}),
                Some(6),
            )
            .unwrap();
        assert_eq!(result.search, Some(SearchPlan { max_uses: 6 }));
        assert_eq!(
            openai
                .prepare(
                    r,
                    json!({"model":"one","messages":[{"role":"user","content":"hi"}],
                        "tools":[{"type":"web_search"}]}),
                    Some(6),
                )
                .unwrap_err(),
            Reject::ToolDenied
        );
        let gemini = search_model(GEMINI);
        let r = route("/v1beta/models/one:generateContent").unwrap();
        let result = gemini
            .prepare(
                r,
                json!({"contents":[{"parts":[{"text":"hi"}]}],"tools":[{"google_search":{}}]}),
                Some(3),
            )
            .unwrap();
        assert_eq!(result.search, Some(SearchPlan { max_uses: 3 }));
        assert_eq!(
            gemini
                .prepare(
                    r,
                    json!({"contents":[{"parts":[{"text":"hi"}]}],"tools":[{"urlContext":{}}]}),
                    Some(3),
                )
                .unwrap_err(),
            Reject::ToolDenied
        );
    }

    #[test]
    fn search_parameters_are_validated_and_duplicate_search_tools_are_rejected() {
        let messages = search_model(MESSAGES);
        let r = route("/v1/messages").unwrap();
        let base =
            json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}]});
        let with_tool = |tool: Value| {
            let mut body = base.clone();
            body["tools"] = json!([tool]);
            body
        };
        for bad in [
            json!({"type":5}),
            json!({"type":"web_search_20250305","allowed_domains":null}),
            json!({"type":"web_search_20250305","user_location":null}),
            json!({"type":"web_search_20250305","max_uses":0}),
            json!({"type":"web_search_20250305","max_uses":"2"}),
            json!({"type":"web_search_20250305","name":"other"}),
            json!({"type":"web_search_20250305","user_location":{"type":"exact","country":"US"}}),
        ] {
            assert_eq!(
                messages
                    .prepare(r, with_tool(bad.clone()), Some(5))
                    .unwrap_err(),
                Reject::ToolDenied,
                "{bad}"
            );
        }
        let mut duplicate = base.clone();
        duplicate["tools"] = json!([
            {"type":"web_search_20250305","name":"web_search"},
            {"type":"web_search_20250305","name":"web_search"}
        ]);
        assert_eq!(
            messages.prepare(r, duplicate, Some(5)).unwrap_err(),
            Reject::Invalid
        );
        let blocked = messages
            .prepare(
                r,
                with_tool(
                    json!({"type":"web_search_20250305","blocked_domains":["b.example"],
                    "user_location":{"type":"approximate","country":"US","city":"Test"}}),
                ),
                Some(5),
            )
            .unwrap();
        assert_eq!(blocked.search, Some(SearchPlan { max_uses: 5 }));
        assert_eq!(blocked.payload["tools"][0]["max_uses"], 5);
        let capped = messages
            .prepare(
                r,
                with_tool(json!({"type":"web_search_20250305","max_uses":1000})),
                Some(5),
            )
            .unwrap();
        assert_eq!(capped.search, Some(SearchPlan { max_uses: 5 }));
        assert_eq!(capped.payload["tools"][0]["max_uses"], 5);

        let responses = search_model(RESPONSES);
        let r = route("/v1/responses").unwrap();
        let responses_body = |tool: Value| json!({"model":"one","input":"hi","tools":[tool]});
        for bad in [
            json!({"type":"web_search","filters":null}),
            json!({"type":"web_search","filters":{"blocked_domains":["b.example"]}}),
            json!({"type":"web_search","user_location":null}),
            json!({"type":"web_search","search_context_size":"tiny"}),
            json!({"type":"web_search","max_uses":1}),
            json!({"type":"web_search_preview"}),
        ] {
            assert_eq!(
                responses
                    .prepare(r, responses_body(bad.clone()), Some(4))
                    .unwrap_err(),
                Reject::ToolDenied,
                "{bad}"
            );
        }
        assert_eq!(
            responses
                .prepare(
                    r,
                    json!({"model":"one","input":"hi","tools":[
                        {"type":"namespace","tools":[{"type":"web_search"}]}]}),
                    Some(4),
                )
                .unwrap_err(),
            Reject::ToolDenied
        );
        let allowed = responses
            .prepare(
                r,
                responses_body(
                    json!({"type":"web_search_2025_08_26","search_context_size":"high",
                    "user_location":{"type":"approximate","approximate":{"country":"US"}}}),
                ),
                Some(4),
            )
            .unwrap();
        assert_eq!(allowed.search, Some(SearchPlan { max_uses: 4 }));

        let openai = search_model(OPENAI);
        let r = route("/v1/chat/completions").unwrap();
        let openai_body = |options: Value| {
            json!({"model":"one","messages":[{"role":"user","content":"hi"}],
                "web_search_options":options})
        };
        for bad in [
            json!({"user_location":null}),
            json!({"user_location":{"type":"approximate","approximate":{"country":"USA"}}}),
            json!({"search_context_size":"tiny"}),
            json!({"external_web_access":true}),
        ] {
            assert_eq!(
                openai
                    .prepare(r, openai_body(bad.clone()), Some(6))
                    .unwrap_err(),
                Reject::ToolDenied,
                "{bad}"
            );
        }
        assert_eq!(
            openai
                .prepare(
                    r,
                    json!({"model":"one","messages":[{"role":"user","content":"hi"}],
                        "web_search_options":null}),
                    Some(6),
                )
                .unwrap_err(),
            Reject::Invalid
        );
        let allowed = openai
            .prepare(
                r,
                openai_body(json!({"search_context_size":"medium",
                    "user_location":{"type":"approximate","approximate":{"city":"Test","country":"US"}}})),
                Some(6),
            )
            .unwrap();
        assert_eq!(allowed.search, Some(SearchPlan { max_uses: 6 }));

        let gemini = search_model(GEMINI);
        let r = route("/v1beta/models/one:generateContent").unwrap();
        let gemini_body =
            |tools: Value| json!({"contents":[{"parts":[{"text":"hi"}]}],"tools":tools});
        for (bad, reason) in [
            (
                json!([{"google_search":{}},{"google_search":{}}]),
                Reject::Invalid,
            ),
            (
                json!([{"google_search":{},"googleSearch":{}}]),
                Reject::Invalid,
            ),
            (
                json!([{"google_search":{"search_types":["web"]}}]),
                Reject::ToolDenied,
            ),
        ] {
            assert_eq!(
                gemini
                    .prepare(r, gemini_body(bad.clone()), Some(3))
                    .unwrap_err(),
                reason,
                "{bad}"
            );
        }
        let alias = gemini
            .prepare(r, gemini_body(json!([{"googleSearch":{}}])), Some(3))
            .unwrap();
        assert_eq!(alias.search, Some(SearchPlan { max_uses: 3 }));
        assert_eq!(
            gemini
                .prepare(r, gemini_body(json!([{"google_search":{}}])), None)
                .unwrap_err(),
            Reject::SearchDisabled
        );

        let value = json!({"id":"one","name":"One","api":MESSAGES,"maxTokens":40,"contextWindow":48,
            "cost":{"input":0,"output":0},"webSearch":true,
            "endpoint":"https://test.example/v1/messages","secret":"MODEL_KEY_LOCAL"});
        let unpriced = serde_json::from_value::<Model>(value).unwrap();
        let r = route("/v1/messages").unwrap();
        assert_eq!(
            unpriced
                .prepare(
                    r,
                    json!({"model":"one","max_tokens":8,"messages":[{"role":"user","content":"hi"}],
                        "tools":[{"type":"web_search_20250305"}]}),
                    Some(5),
                )
                .unwrap_err(),
            Reject::SearchUnavailable
        );
    }
}
