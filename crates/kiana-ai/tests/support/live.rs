//! 真模型录制/回放测试的共享支持代码。
//!
//! 回放走各适配器支持的 `StreamOptions.fetch` 注入点：把录好的响应原样喂给真实解析器，
//! 用 `compat::complete` 走完整条路径，再按 fixture 的 `expect` 校验结果。
//! 录制只保存响应状态码、`content-type` 与响应体，不保存请求 URL、请求头或请求体。
//!
//! 这里全部是测试支持代码：不访问网络（`RecordingClient` 只在活体工作流里包装真实
//! `ReqwestHttpClient`），解析失败返回 `Err` 而不是 panic，方便测试断言。

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use indexmap::IndexMap;
use kiana_ai::http::{BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, Message, Model, ProviderEnv,
    ProviderResponse, StopReason, StreamOptions, UserContent, UserMessage, UserRole,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// 一条回放/录制样例。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Fixture {
    /// 样例格式版本，当前只支持 `1`。
    pub schema_version: u32,
    /// 用例名，也是错误信息的前缀。
    pub case: String,
    /// 渠道 id（与模型目录一致）。
    pub provider: String,
    /// 模型 id（不含 `chat:` 前缀）。
    pub model: String,
    /// API 实现名（如 `anthropic-messages`）。
    pub api: String,
    /// 录制日期，`YYYY-MM-DD`。
    pub recorded_at: String,
    /// `live`（真实录制）或 `offline-fixture`（离线播种）。
    pub source: String,
    /// 回放时注入 `StreamOptions.env` 的非敏感环境变量（如 Azure 的 base URL）。
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    /// 录到的 HTTP 响应（只含状态码、`content-type` 与响应体）。
    pub response: FixtureResponse,
    /// 对解析结果的期望。
    pub expect: Expect,
}

/// 录到的 HTTP 响应。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FixtureResponse {
    pub status: u16,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// 对 `AssistantMessage` 的期望；只有写出的字段才断言。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Expect {
    /// serde camelCase 的 stop reason 字符串（`stop` / `toolUse` / `error` 等）。
    pub stop_reason: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<ToolExpect>>,
    #[serde(default)]
    pub response_id: Option<String>,
    #[serde(default)]
    pub raw_stop_reason: Option<String>,
    #[serde(default)]
    pub error_contains: Option<String>,
    #[serde(default)]
    pub usage: Option<UsageExpect>,
}

/// 工具调用期望。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolExpect {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    /// 省略时只断言 id/name；给出时断言参数 JSON 完全相等。
    #[serde(default)]
    pub arguments: Option<Value>,
}

/// token 用量期望；给出才断言。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct UsageExpect {
    #[serde(default)]
    pub input: Option<u64>,
    #[serde(default)]
    pub output: Option<u64>,
}

/// 递归收集目录下的 `*.json` 文件。
fn collect_json_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_json_files(&path, out)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            out.push(path);
        }
    }
    Ok(())
}

/// 读取目录下所有样例；支持单个对象文件或数组文件，按文件名排序保证顺序稳定。
pub fn load_fixtures(dir: &Path) -> Result<Vec<Fixture>, String> {
    let mut files = Vec::new();
    collect_json_files(dir, &mut files)?;
    files.sort();
    let mut fixtures = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| format!("解析 {} 失败：{e}", path.display()))?;
        match value {
            Value::Array(items) => {
                for item in items {
                    let fixture: Fixture = serde_json::from_value(item)
                        .map_err(|e| format!("解析 {} 失败：{e}", path.display()))?;
                    fixtures.push(fixture);
                }
            }
            other => {
                let fixture: Fixture = serde_json::from_value(other)
                    .map_err(|e| format!("解析 {} 失败：{e}", path.display()))?;
                fixtures.push(fixture);
            }
        }
    }
    Ok(fixtures)
}

/// 回放客户端：不访问网络，只返回 fixture 里的单条响应。
pub struct ReplayClient {
    status: u16,
    headers: IndexMap<String, String>,
    body: Vec<u8>,
    requests: Mutex<usize>,
}

impl ReplayClient {
    pub fn new(fixture: &Fixture) -> Self {
        let mut headers = IndexMap::new();
        for (name, value) in &fixture.response.headers {
            headers.insert(name.clone(), value.clone());
        }
        ReplayClient {
            status: fixture.response.status,
            headers,
            body: fixture.response.body.as_bytes().to_vec(),
            requests: Mutex::new(0),
        }
    }

    pub fn request_count(&self) -> usize {
        *self.requests.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl HttpClient for ReplayClient {
    fn execute<'a>(
        &'a self,
        _request: HttpRequest,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            {
                let mut count = self.requests.lock().unwrap_or_else(|e| e.into_inner());
                *count += 1;
                if *count > 1 {
                    return Err(HttpError::new("回放样例只允许一次请求"));
                }
            }
            let headers = self.headers.clone();
            let body = self.body.clone();
            Ok(HttpResponse {
                response: ProviderResponse {
                    status: self.status,
                    headers,
                },
                body: Box::pin(futures::stream::iter(vec![Ok::<Vec<u8>, HttpError>(body)])),
            })
        })
    }
}

/// 回放时使用的最小上下文：一条 user 消息。
fn replay_context() -> Context {
    Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text("hello".to_string()),
            timestamp: 1_700_000_000_000,
        })],
        ..Context::default()
    }
}

/// 把 `fixture.env` 转成 `StreamOptions.env` 需要的 `ProviderEnv`。
fn fixture_env(fixture: &Fixture) -> Option<ProviderEnv> {
    fixture.env.as_ref().map(|env| {
        let mut map = ProviderEnv::new();
        for (key, value) in env {
            map.insert(key.clone(), value.clone());
        }
        map
    })
}

/// 用录好的响应跑一遍真实解析路径，并按 `expect` 校验；不匹配返回带用例名的错误。
pub async fn replay_case(fixture: &Fixture) -> Result<(), String> {
    let case = fixture.case.as_str();
    let model =
        kiana_ai::compat::get_model(&fixture.provider, &fixture.model).ok_or_else(|| {
            format!(
                "{case}: 目录里找不到模型 {}/{}",
                fixture.provider, fixture.model
            )
        })?;
    if fixture.api != model.api {
        return Err(format!(
            "{case}: fixture api {} 与目录 api {} 不一致",
            fixture.api, model.api
        ));
    }
    let options = StreamOptions {
        api_key: Some("replay-key".to_string()),
        env: fixture_env(fixture),
        max_retries: Some(0),
        fetch: Some(Arc::new(ReplayClient::new(fixture))),
        ..StreamOptions::default()
    };
    let message = kiana_ai::compat::complete(&model, &replay_context(), options).await;
    verify_message(case, &fixture.expect, &message)
}

/// 校验一条 `AssistantMessage` 是否满足期望。
fn verify_message(case: &str, expect: &Expect, message: &AssistantMessage) -> Result<(), String> {
    let expected_reason: StopReason =
        serde_json::from_value(Value::String(expect.stop_reason.clone()))
            .map_err(|e| format!("{case}: 无法解析 stop_reason {}：{e}", expect.stop_reason))?;
    if message.stop_reason != expected_reason {
        return Err(format!(
            "{case}: stop_reason 期望 {}，实际 {:?}",
            expect.stop_reason, message.stop_reason
        ));
    }

    if let Some(expected_text) = &expect.text {
        let mut actual = String::new();
        for block in &message.content {
            if let AssistantContentBlock::Text(text) = block {
                actual.push_str(&text.text);
            }
        }
        if &actual != expected_text {
            return Err(format!(
                "{case}: 文本期望 {expected_text:?}，实际 {actual:?}"
            ));
        }
    }

    if let Some(expected_calls) = &expect.tool_calls {
        let actual_calls: Vec<&kiana_ai::types::ToolCall> = message
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContentBlock::ToolCall(call) => Some(call),
                _ => None,
            })
            .collect();
        if actual_calls.len() != expected_calls.len() {
            return Err(format!(
                "{case}: 工具调用数量期望 {}，实际 {}",
                expected_calls.len(),
                actual_calls.len()
            ));
        }
        for (index, (expected, actual)) in
            expected_calls.iter().zip(actual_calls.iter()).enumerate()
        {
            if let Some(expected_id) = &expected.id {
                if &actual.id != expected_id {
                    return Err(format!(
                        "{case}: 第 {index} 个工具调用 id 期望 {expected_id:?}，实际 {:?}",
                        actual.id
                    ));
                }
            }
            if actual.name != expected.name {
                return Err(format!(
                    "{case}: 第 {index} 个工具调用 name 期望 {:?}，实际 {:?}",
                    expected.name, actual.name
                ));
            }
            if let Some(expected_arguments) = &expected.arguments {
                let actual_arguments = Value::Object(
                    actual
                        .arguments
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                );
                if &actual_arguments != expected_arguments {
                    return Err(format!(
                        "{case}: 第 {index} 个工具调用 arguments 期望 {expected_arguments}，实际 {actual_arguments}"
                    ));
                }
            }
        }
    }

    if let Some(expected_id) = &expect.response_id {
        if message.response_id.as_deref() != Some(expected_id.as_str()) {
            return Err(format!(
                "{case}: response_id 期望 {expected_id:?}，实际 {:?}",
                message.response_id
            ));
        }
    }

    if let Some(expected_raw) = &expect.raw_stop_reason {
        if message.raw_stop_reason.as_deref() != Some(expected_raw.as_str()) {
            return Err(format!(
                "{case}: raw_stop_reason 期望 {expected_raw:?}，实际 {:?}",
                message.raw_stop_reason
            ));
        }
    }

    if let Some(needle) = &expect.error_contains {
        if message.stop_reason != StopReason::Error {
            return Err(format!(
                "{case}: 期望错误回复，实际 stop_reason {:?}",
                message.stop_reason
            ));
        }
        let message_text = message.error_message.as_deref().unwrap_or("");
        if !message_text.contains(needle.as_str()) {
            return Err(format!("{case}: 错误信息未包含期望子串 {needle:?}"));
        }
    }

    if let Some(expected_usage) = &expect.usage {
        if let Some(expected_input) = expected_usage.input {
            if message.usage.input != expected_input {
                return Err(format!(
                    "{case}: usage.input 期望 {expected_input}，实际 {}",
                    message.usage.input
                ));
            }
        }
        if let Some(expected_output) = expected_usage.output {
            if message.usage.output != expected_output {
                return Err(format!(
                    "{case}: usage.output 期望 {expected_output}，实际 {}",
                    message.usage.output
                ));
            }
        }
    }

    Ok(())
}

/// 从模型目录里挑一个 provider 最便宜的 chat 模型。
///
/// 规则与 `scripts/live_models.py` 一致：优先正价模型（`input > 0 || output > 0`），
/// 按 `(input, output, id)` 最小；没有正价模型时在全部模型里按同一顺序取最小。
pub fn cheapest_model(provider: &str) -> Option<Model> {
    let models = kiana_ai::compat::get_models(provider);
    let paid: Vec<&Model> = models
        .iter()
        .filter(|model| model.cost.input > 0.0 || model.cost.output > 0.0)
        .collect();
    let candidates: Vec<&Model> = if paid.is_empty() {
        models.iter().collect()
    } else {
        paid
    };
    candidates
        .into_iter()
        .min_by(|a, b| {
            a.cost
                .input
                .total_cmp(&b.cost.input)
                .then(a.cost.output.total_cmp(&b.cost.output))
                .then_with(|| a.id.cmp(&b.id))
        })
        .cloned()
}

/// 若当前活体渠道就是 `provider` 且设置了 `KIANA_TEST_LIVE_MODEL`，返回覆盖后的型号。
pub fn selected_model(provider: &str, default_id: &str) -> String {
    let live_provider = std::env::var("KIANA_TEST_LIVE_PROVIDER").unwrap_or_default();
    if live_provider == provider {
        if let Ok(model) = std::env::var("KIANA_TEST_LIVE_MODEL") {
            if !model.is_empty() {
                return model;
            }
        }
    }
    default_id.to_string()
}

/// 读取当前进程环境里该 provider 的 API key；ambient 哨兵或空值返回 `None`。
pub fn live_api_key(provider: &str) -> Option<String> {
    match kiana_ai::env_api_keys::get_env_api_key(provider, None) {
        Some(value) if !value.is_empty() && value != "<authenticated>" => Some(value),
        _ => None,
    }
}

/// 使用 ambient 凭据（不需要显式 `api_key`）的 provider。
pub fn is_ambient_provider(provider: &str) -> bool {
    matches!(provider, "amazon-bedrock" | "google-vertex")
}

/// 该 API 实现是否支持通过 `StreamOptions.fetch` 注入回放/录制客户端。
///
/// Google/Vertex 适配器拒绝自定义 fetch，Bedrock 仍要求可解析的 AWS 凭据链，
/// 因此这三类不参与录制与回放。
pub fn api_supports_recording(api: &str) -> bool {
    matches!(
        api,
        "anthropic-messages"
            | "openai-completions"
            | "openai-responses"
            | "azure-openai-responses"
            | "mistral-conversations"
            | "kiana-messages"
    )
}

/// 录制到的一次响应：只含状态码、`content-type` 与响应体。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// 活体录制客户端：包装真实 HTTP 客户端，记录响应状态码/`content-type`/响应体。
///
/// 不记录请求 URL、query、请求头或请求体（Google 的 key 可能出现在 query 里）。
pub struct RecordingClient {
    inner: Arc<dyn HttpClient>,
    recorded: Arc<Mutex<Vec<RecordedResponse>>>,
}

impl RecordingClient {
    pub fn new(inner: Arc<dyn HttpClient>) -> Self {
        RecordingClient {
            inner,
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn recorded(&self) -> Vec<RecordedResponse> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn last(&self) -> Option<RecordedResponse> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last()
            .cloned()
    }
}

impl HttpClient for RecordingClient {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        signal: Option<&'a tokio_util::sync::CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let mut response = self.inner.execute(request, signal).await?;
            let status = response.response.status;
            let original_headers = response.response.headers.clone();
            let mut content_type = BTreeMap::new();
            for (name, value) in &original_headers {
                if name.eq_ignore_ascii_case("content-type") {
                    content_type.insert("content-type".to_string(), value.clone());
                }
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.body.next().await {
                let chunk = chunk?;
                body.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&body).into_owned();
            self.recorded
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(RecordedResponse {
                    status,
                    headers: content_type,
                    body: text,
                });
            Ok(HttpResponse {
                response: ProviderResponse {
                    status,
                    headers: original_headers,
                },
                body: Box::pin(futures::stream::iter(vec![Ok::<Vec<u8>, HttpError>(body)])),
            })
        })
    }
}

/// 从活体调用结果推导 fixture 的 `expect`。
///
/// 错误响应只写 `stop_reason`，避免把错误消息里的请求号带进样例。
pub fn expect_from_message(message: &AssistantMessage) -> Value {
    let mut expect = Map::new();
    let stop_reason = serde_json::to_value(message.stop_reason)
        .unwrap_or_else(|_| Value::String("error".to_string()));
    expect.insert("stop_reason".to_string(), stop_reason);
    if message.stop_reason == StopReason::Error {
        return Value::Object(expect);
    }
    let text: String = message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    if !text.is_empty() {
        expect.insert("text".to_string(), Value::String(text));
    }
    let tool_calls: Vec<Value> = message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::ToolCall(call) => {
                let arguments = Value::Object(
                    call.arguments
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                );
                Some(json!({
                    "id": call.id,
                    "name": call.name,
                    "arguments": arguments,
                }))
            }
            _ => None,
        })
        .collect();
    if !tool_calls.is_empty() {
        expect.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }
    if let Some(response_id) = &message.response_id {
        expect.insert(
            "response_id".to_string(),
            Value::String(response_id.clone()),
        );
    }
    if let Some(raw_stop_reason) = &message.raw_stop_reason {
        expect.insert(
            "raw_stop_reason".to_string(),
            Value::String(raw_stop_reason.clone()),
        );
    }
    expect.insert(
        "usage".to_string(),
        json!({
            "input": message.usage.input,
            "output": message.usage.output,
        }),
    );
    Value::Object(expect)
}

/// 把一次活体响应写成 raw fixture（`source: "live"`）。
///
/// raw 目录是临时目录，由工作流脱敏后删除，绝不提交或上传。
#[allow(clippy::too_many_arguments)]
pub fn write_raw_fixture(
    dir: &Path,
    provider: &str,
    model: &str,
    api: &str,
    case: &str,
    recorded_at: &str,
    response: &RecordedResponse,
    expect: Value,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建目录 {} 失败：{e}", dir.display()))?;
    let mut headers = BTreeMap::new();
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("content-type") {
            headers.insert("content-type".to_string(), value.clone());
        }
    }
    let fixture = json!({
        "schema_version": 1,
        "case": case,
        "provider": provider,
        "model": model,
        "api": api,
        "recorded_at": recorded_at,
        "source": "live",
        "response": {
            "status": response.status,
            "headers": headers,
            "body": response.body,
        },
        "expect": expect,
    });
    let path = dir.join(format!("{provider}-{case}.json"));
    let text = serde_json::to_string_pretty(&fixture)
        .map_err(|e| format!("序列化 {} 失败：{e}", path.display()))?;
    std::fs::write(&path, text).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
}
