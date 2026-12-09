//! 无法从集成测试构造 trait 对象上下文的桥接单测（`JsToolExecute` 的 signal / onUpdate）。

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use kiana_agent_core::AgentToolUpdateCallback;
use kiana_ai::types::JsonValue;
use kiana_session_core::virtual_models::ModelRouteRequest;
use rquickjs::{Ctx, Function};
use serde_json::json;

use crate::engine::{EngineResult, JsEngine};

use super::bridges::report_extension_error;
use super::js_callbacks::{JsArg, register_current_engine};
use super::js_tools::{abort_signal_value, on_update_value};
use super::provider_stream::provider_stream_simple_from_js;
use super::virtual_model::route_request_value;
use super::{ExtensionErrorReport, JsCallback, set_extension_error_reporter};

fn test_model() -> kiana_ai::types::Model {
    serde_json::from_value(json!({
        "id": "m",
        "name": "M",
        "api": "anthropic-messages",
        "provider": "p",
        "baseUrl": "https://example.test",
        "input": ["text"],
        "cost": { "input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0 },
    }))
    .expect("model")
}

#[test]
fn context_handler_in_place_mutation_is_read_back() {
    let engine = Rc::new(JsEngine::new().expect("engine"));
    register_current_engine(&engine);
    crate::engine::install(&engine).expect("install prelude");
    let callback = engine
            .with_js(|ctx| -> EngineResult<JsCallback> {
                let function: Function<'_> = ctx.eval(
                    r#"(event) => { event.messages.push({ role: "extension_note", text: "mutated" }); }"#,
                )?;
                Ok(JsCallback::new(&ctx, function))
            })
            .expect("callback");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    let (result, messages) = local.block_on(&runtime, async {
        callback
            .call_with_event_mutation(json!({ "type": "context", "messages": [] }), None)
            .await
            .expect("call")
    });
    // 返回值为 `undefined`（TS 的 `void`），修改通过事件对象读回。
    assert_eq!(result, JsonValue::Null);
    assert_eq!(messages.as_array().map(Vec::len), Some(1));
    assert_eq!(messages[0]["role"], "extension_note");
}

#[test]
fn extension_errors_use_the_installed_reporter() {
    let seen: Arc<Mutex<Vec<ExtensionErrorReport>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_for_reporter = Arc::clone(&seen);
    set_extension_error_reporter(Some(Arc::new(move |report| {
        seen_for_reporter.lock().unwrap().push(report);
    })));
    report_extension_error(ExtensionErrorReport {
        extension_path: "<ext>".to_string(),
        event: "command".to_string(),
        error: "boom".to_string(),
        stack: None,
    });
    set_extension_error_reporter(None);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].extension_path, "<ext>");
    assert_eq!(seen[0].event, "command");
    assert_eq!(seen[0].error, "boom");
}

#[test]
fn stream_simple_pumps_js_events_into_the_rust_stream() {
    let engine = Rc::new(JsEngine::new().expect("engine"));
    register_current_engine(&engine);
    crate::engine::install(&engine).expect("install prelude");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let partial =
            serde_json::to_value(kiana_ai::types::AssistantMessage::default()).expect("partial");
        let event = json!({
            "type": "text_delta",
            "contentIndex": 0,
            "delta": "hi",
            "partial": partial,
        });
        let _: kiana_ai::types::AssistantMessageEvent =
            serde_json::from_value(event.clone()).expect("event parses");
        let source = format!(
            r#"(model, context, options) => {{
                    globalThis.__streamArgs = {{
                        modelId: model.id,
                        hasContext: typeof context === "object",
                        optionsType: typeof options,
                    }};
                    return {{
                        [Symbol.asyncIterator]() {{
                            let sent = false;
                            return {{
                                async next() {{
                                    if (sent) return {{ done: true, value: undefined }};
                                    sent = true;
                                    return {{ done: false, value: {event} }};
                                }},
                            }};
                        }},
                    }};
                }}"#
        );
        let stream_fn = engine
            .with_js(
                |ctx| -> EngineResult<kiana_ai::compat::ApiStreamSimpleFunction> {
                    let function: Function<'_> = ctx.eval(source)?;
                    Ok(provider_stream_simple_from_js(&ctx, function))
                },
            )
            .expect("stream fn");
        let stream = stream_fn(
            &test_model(),
            &kiana_ai::types::TranscriptContext::default(),
            kiana_ai::types::SimpleStreamOptions::default(),
        );
        let mut receiver = stream.take_receiver().expect("receiver");
        let event = receiver.recv().await.expect("event");
        match event {
            kiana_ai::types::AssistantMessageEvent::TextDelta { delta, .. } => {
                assert_eq!(delta, "hi");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    });
    let args = engine
        .eval_script::<String>("JSON.stringify(globalThis.__streamArgs)", "<stream-args>")
        .expect("stream args");
    let args: JsonValue = serde_json::from_str(&args).expect("json");
    assert_eq!(args["modelId"], "m");
    assert_eq!(args["hasContext"], true);
    assert_eq!(args["optionsType"], "object");
}

#[test]
fn stream_simple_errors_emit_a_terminal_event_and_resolve_result() {
    let engine = Rc::new(JsEngine::new().expect("engine"));
    register_current_engine(&engine);
    crate::engine::install(&engine).expect("install prelude");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
            let model = test_model();
            for (source, expected_error) in [
                (
                    "(model, context, options) => { throw new Error('provider exploded'); }",
                    "Extension provider stream failed (Error): provider exploded",
                ),
                (
                    "(model, context, options) => ({ [Symbol.asyncIterator]() { return { next() { return Promise.reject(new Error('iterator exploded')); } }; } })",
                    "Extension provider stream failed (Error): iterator exploded",
                ),
            ] {
                let stream_fn = engine
                    .with_js(
                        |ctx| -> EngineResult<kiana_ai::compat::ApiStreamSimpleFunction> {
                            let function: Function<'_> = ctx.eval(source)?;
                            Ok(provider_stream_simple_from_js(&ctx, function))
                        },
                    )
                    .expect("stream fn");
                let stream = stream_fn(
                    &model,
                    &kiana_ai::types::TranscriptContext::default(),
                    kiana_ai::types::SimpleStreamOptions::default(),
                );
                let event = tokio::time::timeout(std::time::Duration::from_secs(1), stream.recv())
                    .await
                    .expect("provider error event did not arrive")
                    .expect("provider stream ended without an error event");
                match event {
                    kiana_ai::types::AssistantMessageEvent::Error { error, .. } => {
                        assert_eq!(error.error_message.as_deref(), Some(expected_error));
                    }
                    other => panic!("expected a provider error event, got {other:?}"),
                }
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    stream.result(),
                )
                .await
                .expect("provider result did not settle")
                .expect("provider stream ended without a result");
                assert_eq!(result.error_message.as_deref(), Some(expected_error));
                assert_eq!(result.stop_reason, kiana_ai::types::StopReason::Error);
            }
        });
}

#[test]
fn route_request_keeps_signal_and_undefined_optionals() {
    let engine = Rc::new(JsEngine::new().expect("engine"));
    register_current_engine(&engine);
    crate::engine::install(&engine).expect("install prelude");
    let request = ModelRouteRequest {
        model: test_model(),
        thinking_level: kiana_ai::types::ModelThinkingLevel::Off,
        reason: kiana_serde_reason(),
        previous: None,
        failed: None,
        state: None,
        messages: Vec::new(),
        signal: Some(kiana_ai::utils::abort::AbortScope::new()),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    let value = local
        .block_on(&runtime, async {
            engine.with_js(|ctx| -> EngineResult<String> {
                let route = route_request_value(&ctx, &request)?;
                let inspect: Function<'_> = ctx.eval(
                    r#"(request) => JSON.stringify({
                        keys: Object.keys(request),
                        signalType: typeof request.signal,
                        signalAborted: request.signal.aborted,
                        previousType: typeof request.previous,
                        stateType: typeof request.state,
                        failedType: typeof request.failed,
                    })"#,
                )?;
                inspect.call((route,))
            })
        })
        .expect("inspect");
    let value: JsonValue = serde_json::from_str(&value).expect("json");
    let keys = value["keys"].as_array().cloned().unwrap_or_default();
    let keys: Vec<&str> = keys.iter().filter_map(JsonValue::as_str).collect();
    // 回归：可选字段曾被显式序列化成 null，signal 曾完全缺失。
    assert_eq!(
        keys,
        vec![
            "reason",
            "thinkingLevel",
            "signal",
            "state",
            "model",
            "previous",
            "failed",
            "messages",
        ]
    );
    assert_eq!(value["signalType"], "object");
    assert_eq!(value["signalAborted"], false);
    assert_eq!(value["previousType"], "undefined");
    assert_eq!(value["stateType"], "undefined");
    assert_eq!(value["failedType"], "undefined");
}

fn kiana_serde_reason() -> kiana_session_core::virtual_models::ModelRouteReason {
    serde_json::from_value(JsonValue::String("user".to_string())).expect("reason")
}

#[test]
fn tool_signal_and_on_update_are_bridged() {
    let engine = Rc::new(JsEngine::new().expect("engine"));
    register_current_engine(&engine);
    crate::engine::install(&engine).expect("install prelude");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let callback = engine
            .with_js(|ctx| -> EngineResult<JsCallback> {
                let function: Function<'_> = ctx.eval(
                    r#"
(signal, update) => {
    globalThis.__toolArgsProbe = {
        aborted: signal.aborted,
        signalType: typeof signal.addEventListener,
        updateType: typeof update,
    };
    update({ content: [{ type: "text", text: "chunk" }] });
    return 1;
}
"#,
                )?;
                Ok(JsCallback::new(&ctx, function))
            })
            .expect("callback");

        let token = tokio_util::sync::CancellationToken::new();
        token.cancel();
        let updates = Arc::new(Mutex::new(Vec::new()));
        let updates_for_callback = Arc::clone(&updates);
        let on_update: AgentToolUpdateCallback = Arc::new(move |result| {
            updates_for_callback.lock().unwrap().push(result);
        });
        let args = vec![
            JsArg::Build(Arc::new(move |ctx: &Ctx<'_>| {
                abort_signal_value(ctx, &token)
            })),
            JsArg::Build(on_update_value(on_update)),
        ];
        let value = callback.call_async(args).await.expect("call");
        assert_eq!(value, JsonValue::from(1));
        assert_eq!(updates.lock().unwrap().len(), 1);
    });

    let probe = engine
        .eval_script::<String>("JSON.stringify(globalThis.__toolArgsProbe)", "<probe>")
        .expect("probe");
    let probe: JsonValue = serde_json::from_str(&probe).expect("json");
    // 回归：两个参数曾经恒为 undefined。
    assert_eq!(probe["aborted"], true);
    assert_eq!(probe["signalType"], "function");
    assert_eq!(probe["updateType"], "function");
}

#[cfg(feature = "tui")]
#[test]
fn uninstall_releases_only_the_retired_generations_js_registrations() {
    use std::cell::Cell;

    use super::api_events::JS_SUBSCRIPTIONS;
    use super::installation::uninstall;
    use super::js_renderers::RENDERER_REGISTRY;

    let first = Rc::new(JsEngine::new().expect("first engine"));
    let second = Rc::new(JsEngine::new().expect("second engine"));
    let notified = Rc::new(Cell::new(0));
    for (id, engine) in [(1, &first), (2, &second)] {
        register_current_engine(engine);
        let (subscriber, renderer) = engine
            .with_js(|ctx| -> EngineResult<_> {
                let function = ctx.eval::<Function, _>("() => {}")?;
                Ok((
                    JsCallback::new(&ctx, function.clone()),
                    JsCallback::new(&ctx, function),
                ))
            })
            .expect("test callback");
        let notified = Rc::clone(&notified);
        JS_SUBSCRIPTIONS.with(|subscriptions| {
            subscriptions.borrow_mut().insert(
                id,
                (
                    Box::new(move || {
                        JS_SUBSCRIPTIONS.with(|subscriptions| {
                            assert!(!subscriptions.borrow().contains_key(&id));
                        });
                        notified.set(notified.get() + 1);
                    }),
                    Some(subscriber),
                ),
            );
        });
        RENDERER_REGISTRY.with(|registry| {
            registry.borrow_mut().insert(id as usize, renderer);
        });
    }

    uninstall(&first);
    assert_eq!(notified.get(), 1);
    assert_eq!(first.persistent_slot_count(), 0);
    assert_eq!(second.persistent_slot_count(), 2);
    JS_SUBSCRIPTIONS.with(|subscriptions| assert!(subscriptions.borrow().contains_key(&2)));
    RENDERER_REGISTRY.with(|registry| {
        assert!(!registry.borrow().contains_key(&1));
        assert!(registry.borrow().contains_key(&2));
    });

    uninstall(&second);
    assert_eq!(notified.get(), 2);
    assert_eq!(second.persistent_slot_count(), 0);
}
