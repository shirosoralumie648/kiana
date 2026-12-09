use kiana_ai::types::JsonValue;
use rquickjs::{Persistent, Promise, Value};

use crate::engine::{JsEngine, mark_promise_observed};
use crate::generation_driver::wait_for_work;

use super::js_callbacks::JsCallbackError;
use super::js_values::{js_error_from_ctx, value_to_json};

/// 驱动一个 JS Promise 到 settle，返回 resolved 值的 JSON。
///
/// 这是本模块所有异步 JS 调用（handler / 工厂 / `streamSimple` 迭代）共用的等待器：
/// 每轮在 `with_js` 里临时 `restore` Promise，JS 值不跨出事务。
pub(super) async fn await_js_promise(
    engine: &JsEngine,
    promise: Persistent<Promise<'static>>,
) -> Result<JsonValue, JsCallbackError> {
    observe_awaited_promise(engine, &promise)?;
    let mut activity = engine.subscribe_activity();
    loop {
        // 每轮先看状态；Pending 时依次给微任务、宿主完成队列、到期定时器机会，仍有
        // 待等的工作才阻塞（完成事件到达或下一个定时器到期）。
        let state = engine.with_js(|ctx| -> Result<PromiseView, JsCallbackError> {
            let promise = promise
                .clone()
                .restore(&ctx)
                .map_err(|error| JsCallbackError {
                    name: "Error".to_string(),
                    message: error.to_string(),
                })?;
            match promise.state() {
                rquickjs::promise::PromiseState::Resolved => {
                    let value = promise
                        .result::<Value<'_>>()
                        .expect("resolved promise has a result")
                        .map_err(|_| js_error_from_ctx(&ctx))?;
                    let json = value_to_json(&ctx, value).map_err(|_| js_error_from_ctx(&ctx))?;
                    Ok(PromiseView::Value(json))
                }
                rquickjs::promise::PromiseState::Rejected => {
                    let _ = promise.result::<Value<'_>>();
                    Err(js_error_from_ctx(&ctx))
                }
                rquickjs::promise::PromiseState::Pending => Ok(PromiseView::Pending),
            }
        })?;
        match state {
            PromiseView::Value(value) => return Ok(value),
            PromiseView::Pending => {}
        }

        if engine.pump_jobs() > 0 {
            continue;
        }
        if engine.try_drain_completions() > 0 {
            continue;
        }
        if let Some(deadline) = engine.next_timer_deadline()
            && deadline <= tokio::time::Instant::now()
        {
            engine.fire_due_timers();
            continue;
        }
        if !wait_for_work(engine, &mut activity).await {
            return Err(JsCallbackError {
                name: "Error".into(),
                message: "Extension runtime was shut down".into(),
            });
        }
    }
}

/// [`await_js_promise`] 的原始值版本：resolved 的 JS `Value` 以 `Persistent` 返回，
/// 调用方可以在 `with_js` 里恢复后判断 `undefined`/`null`/函数。
///
/// 轮询顺序与 [`await_js_promise`] 相同；区别只在 resolved 值不经过 `JSON.stringify`，
/// 因此 `undefined`、函数等保真（`user_bash` 的 `{ operations }` 与事件 handler 依赖它）。
pub(super) async fn await_js_promise_value(
    engine: &JsEngine,
    promise: Persistent<Promise<'static>>,
) -> Result<Persistent<Value<'static>>, JsCallbackError> {
    observe_awaited_promise(engine, &promise)?;
    let mut activity = engine.subscribe_activity();
    loop {
        // 与 [`await_js_promise`] 相同的推进顺序：状态检查 → 微任务 → 宿主完成队列 →
        // 到期定时器 → 阻塞等待。
        let state = engine.with_js(|ctx| -> Result<RawPromiseView, JsCallbackError> {
            let promise = promise
                .clone()
                .restore(&ctx)
                .map_err(|error| JsCallbackError {
                    name: "Error".to_string(),
                    message: error.to_string(),
                })?;
            match promise.state() {
                rquickjs::promise::PromiseState::Resolved => {
                    let value = promise
                        .result::<Value<'_>>()
                        .expect("resolved promise has a result")
                        .map_err(|_| js_error_from_ctx(&ctx))?;
                    Ok(RawPromiseView::Value(Persistent::save(&ctx, value)))
                }
                rquickjs::promise::PromiseState::Rejected => {
                    let _ = promise.result::<Value<'_>>();
                    Err(js_error_from_ctx(&ctx))
                }
                rquickjs::promise::PromiseState::Pending => Ok(RawPromiseView::Pending),
            }
        })?;
        match state {
            RawPromiseView::Value(value) => return Ok(value),
            RawPromiseView::Pending => {}
        }

        if engine.pump_jobs() > 0 {
            continue;
        }
        if engine.try_drain_completions() > 0 {
            continue;
        }
        if let Some(deadline) = engine.next_timer_deadline()
            && deadline <= tokio::time::Instant::now()
        {
            engine.fire_due_timers();
            continue;
        }
        if !wait_for_work(engine, &mut activity).await {
            return Err(JsCallbackError {
                name: "Error".into(),
                message: "Extension runtime was shut down".into(),
            });
        }
    }
}

fn observe_awaited_promise(
    engine: &JsEngine,
    promise: &Persistent<Promise<'static>>,
) -> Result<(), JsCallbackError> {
    engine.with_js(|ctx| {
        let promise = promise
            .clone()
            .restore(&ctx)
            .map_err(|error| JsCallbackError {
                name: "Error".into(),
                message: error.to_string(),
            })?;
        mark_promise_observed(&promise);
        Ok(())
    })
}

enum RawPromiseView {
    Value(Persistent<Value<'static>>),
    Pending,
}

enum PromiseView {
    Value(JsonValue),
    Pending,
}
