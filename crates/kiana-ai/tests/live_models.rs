//! 真模型冒烟测试：只在手动触发的 `live-models` 工作流里通过环境变量启用。
//!
//! `KIANA_TEST_LIVE_PROVIDER` 未设置或为空时直接返回（平时 CI 通过，但不算任何渠道通过，
//! 也不打印内容）。设置了 provider 后跑两个最小请求，累加花费并写结果 JSON；
//! `KIANA_TEST_LIVE_RECORD_DIR` 设置且该 API 支持自定义 fetch 时顺带录制响应。

use std::path::PathBuf;
use std::sync::Arc;

use kiana_ai::compat;
use kiana_ai::http::HttpClient;
use kiana_ai::http::reqwest_client::ReqwestHttpClient;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, Message, StopReason, StreamOptions,
    UserContent, UserMessage, UserRole,
};
use serde_json::{Value, json};

use crate::live;

fn context_for(prompt: &str) -> Context {
    Context {
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(prompt.to_string()),
            timestamp: 1_700_000_000_000,
        })],
        ..Context::default()
    }
}

fn message_text(message: &AssistantMessage) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn live_provider_smoke() {
    let provider = std::env::var("KIANA_TEST_LIVE_PROVIDER").unwrap_or_default();
    let provider = provider.trim();
    if provider.is_empty() {
        return;
    }

    let model_id = {
        let override_id = std::env::var("KIANA_TEST_LIVE_MODEL").unwrap_or_default();
        let override_id = override_id.trim();
        if override_id.is_empty() {
            live::cheapest_model(provider)
                .map(|model| model.id)
                .unwrap_or_else(|| panic!("没测：{provider} 没有可用的 chat 模型"))
        } else {
            override_id.to_string()
        }
    };
    let model = compat::get_model(provider, &model_id)
        .unwrap_or_else(|| panic!("没测：{provider} 找不到模型 {model_id}"));
    let api_key = live::live_api_key(provider);
    if !live::is_ambient_provider(provider) && api_key.is_none() {
        panic!("没测：{provider} 缺少凭据");
    }

    let record_dir = {
        let dir = std::env::var("KIANA_TEST_LIVE_RECORD_DIR").unwrap_or_default();
        let dir = dir.trim();
        if dir.is_empty() {
            None
        } else {
            Some(PathBuf::from(dir))
        }
    };
    let can_record = record_dir.is_some() && live::api_supports_recording(&model.api);
    if record_dir.is_some() && !can_record {
        println!("{provider} {model_id} 该渠道不支持自定义 fetch，本次不录制");
    }

    let started_at = chrono::Utc::now().to_rfc3339();
    let recorded_at = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let cases = [
        ("text_basic", "Reply with the single word: ok"),
        ("arithmetic", "What is 15 + 27? Reply with only the number."),
    ];
    let mut passed = 0u32;
    let mut failed = 0u32;
    let mut cost_usd = 0.0f64;
    let mut case_results = Vec::new();

    for (name, prompt) in cases {
        let recording = if can_record {
            let client = ReqwestHttpClient::new()
                .unwrap_or_else(|_| panic!("没测：{provider} 无法创建 HTTP 客户端"));
            Some(Arc::new(live::RecordingClient::new(client.shared())))
        } else {
            None
        };
        let mut options = StreamOptions {
            api_key: if live::is_ambient_provider(provider) {
                None
            } else {
                api_key.clone()
            },
            max_retries: Some(0),
            ..StreamOptions::default()
        };
        if let Some(client) = &recording {
            let fetch: Arc<dyn HttpClient> = client.clone();
            options.fetch = Some(fetch);
        }
        let message = compat::complete(&model, &context_for(prompt), options).await;
        let case_cost = message.usage.cost.total;
        cost_usd += case_cost;
        let ok =
            message.stop_reason == StopReason::Stop && !message_text(&message).trim().is_empty();
        if ok {
            passed += 1;
            if let (Some(dir), Some(client)) = (&record_dir, &recording) {
                if let Some(response) = client.last() {
                    let expect = live::expect_from_message(&message);
                    if let Err(error) = live::write_raw_fixture(
                        dir,
                        provider,
                        &model_id,
                        &model.api,
                        name,
                        &recorded_at,
                        &response,
                        expect,
                    ) {
                        println!("{provider} {model_id} 用例 {name} 写录制失败：{error}");
                    }
                }
            }
        } else {
            failed += 1;
            println!(
                "{provider} {model_id} 用例 {name} 失败：stop_reason={:?}",
                message.stop_reason
            );
        }
        let stop_reason = serde_json::to_value(message.stop_reason)
            .unwrap_or_else(|_| Value::String("unknown".to_string()));
        case_results.push(json!({
            "name": name,
            "stop_reason": stop_reason,
            "cost_usd": case_cost,
        }));
    }

    let finished_at = chrono::Utc::now().to_rfc3339();
    let result = json!({
        "provider": provider,
        "model": model_id,
        "passed": passed,
        "failed": failed,
        "cost_usd": cost_usd,
        "cases": case_results,
        "started_at": started_at,
        "finished_at": finished_at,
    });
    let result_path = std::env::var("KIANA_TEST_LIVE_RESULT_PATH").unwrap_or_default();
    let result_path = result_path.trim();
    if !result_path.is_empty() {
        let path = std::path::Path::new(result_path);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = serde_json::to_string_pretty(&result).unwrap_or_default();
        if let Err(error) = std::fs::write(path, text) {
            println!("{provider} {model_id} 写结果文件失败：{error}");
        }
    }
    println!(
        "{provider} {model_id} 通过 {passed}/{} 花费 USD {:.6}",
        passed + failed,
        cost_usd
    );
    assert_eq!(failed, 0, "{provider} {model_id} 有 {failed} 个用例失败");
}
