//! Validate and bound the original protocol before charging a request. The
//! public model ID selects a catalog entry, never a new upstream URL.
use super::Model;
use kiana_protocol::hosted::{GEMINI, MESSAGES, OPENAI, RESPONSES, Route};
use serde_json::{Map, Value, json};

pub struct Prepared {
    pub endpoint: String,
    pub payload: Value,
    pub stream: bool,
}

type Object = Map<String, Value>;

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
fn inline_tools(tools: &Value) -> bool {
    tools.as_array().is_some_and(|list| {
        list.iter().all(|tool| match tool["type"].as_str() {
            Some("function" | "custom") => true,
            Some("namespace") => inline_tools(&tool["tools"]),
            _ => false,
        })
    })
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
        || body.get("tools").is_some_and(|tools| !inline_tools(tools))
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
        || body.get("tools").is_some_and(|tools| {
            !tools.as_array().is_some_and(|list| {
                list.iter().all(|tool| {
                    tool.as_object().is_some_and(|obj| {
                        obj.keys().all(|k| {
                            matches!(k.as_str(), "functionDeclarations" | "function_declarations")
                        })
                    })
                })
            })
        })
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
    pub fn prepare(&self, route: Route<'_>, mut payload: Value) -> Option<Prepared> {
        let body = payload.as_object_mut()?;
        if route.api != self.api
            || route.model.or_else(|| body.get("model")?.as_str())? != self.id
            || body.get("n").is_some_and(|n| n.as_u64() != Some(1))
            || body.get("stream").is_some_and(|s| !s.is_boolean())
        {
            return None;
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
        let mut endpoint = self.endpoint.clone();
        match route.api {
            OPENAI | MESSAGES => {
                if !array(body, "messages") || body.contains_key("max_output_tokens") {
                    return None;
                }
                let key = if body.contains_key("max_completion_tokens") {
                    if route.api == MESSAGES || body.contains_key("max_tokens") {
                        return None;
                    }
                    "max_completion_tokens"
                } else {
                    "max_tokens"
                };
                cap(body, key, self.max_tokens)?;
                if stream && route.api == OPENAI {
                    body.insert("stream_options".into(), json!({"include_usage":true}));
                }
            }
            RESPONSES => responses(body, self.max_tokens)?,
            GEMINI => {
                gemini(body, self.max_tokens)?;
                if stream {
                    endpoint = format!(
                        "{}:streamGenerateContent?alt=sse",
                        self.endpoint.strip_suffix(":generateContent")?
                    );
                }
            }
            _ => return None,
        }
        Some(Prepared {
            endpoint,
            payload,
            stream,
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

    #[test]
    fn gemini_caps_aliases_and_uses_only_the_operator_url() {
        let m = model(GEMINI);
        let r = route("/v1beta/models/one:streamGenerateContent?alt=sse").unwrap();
        let make = |config| m.prepare(r, json!({"contents":[{}],"generation_config":config}));
        let request = make(json!({"max_output_tokens":2})).unwrap();
        assert!(request.stream);
        assert!(
            m.prepare(
                r,
                json!({"contents":[{"parts":[{"fileData":{"fileUri":"private"}}]}]})
            )
            .is_none()
        );
        assert!(
            m.prepare(r, json!({"contents":[{}],"tools":[{"fileSearch":{}}]}))
                .is_none()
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
            assert!(make(bad).is_none());
        }
        assert!(
            m.prepare(
                r,
                json!({"contents":[{}],"generationConfig":{},"generation_config":{}})
            )
            .is_none()
        );
        assert!(
            m.prepare(r, json!({"contents":[{}],"model":"private"}))
                .is_none()
        );
    }

    #[test]
    fn responses_accepts_inline_reasoning_but_no_provider_state() {
        let m = model(RESPONSES);
        let r = route("/v1/responses").unwrap();
        let mut body = json!({"model":"one","input":[{"role":"user","content":"hello"}],
            "reasoning":{"summary":"auto"},"stream":true,"store":true,"api_key":"drop-me"});
        let result = m.prepare(r, body.clone()).unwrap();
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
            assert!(m.prepare(r, body.clone()).is_none(), "{key}");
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
}
