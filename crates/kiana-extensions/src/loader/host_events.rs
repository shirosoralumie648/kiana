use std::rc::Rc;
use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::events::{ExtensionEventKind, ExtensionHandler, ProjectTrustEventResult};
use rquickjs::{Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::api_events::{JS_SUBSCRIPTIONS, LiveEventGuard, call_event_handler};
use super::host_object::throw_message;
use super::js_callbacks::{JsArg, invalid_handler_error};
use super::js_values::value_to_json;
use super::project_trust::{PROJECT_TRUST_EVENT, js_project_trust_handler_adapter};
use super::standard_handlers::{event_kind_for_name, js_standard_handler_adapter};
use super::{ApiEntry, EventHandlerFn, JsCallback};

pub(super) fn install_handlers<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "on",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, event: String, handler: Value<'js>| -> EngineResult<u64> {
                    if let Err(message) = entry.check_active() {
                        return throw_message(&ctx, message);
                    }
                    let kind = event_kind_for_name(&event);
                    if let Some(policy) = entry.js_capabilities()
                        && let Some(kind) = kind
                    {
                        policy.check_event(kind).map_err(|error| {
                            rquickjs::Exception::throw_message(&ctx, &error.to_string())
                        })?;
                    }
                    // TS 的 `on()` **不做**运行期类型检查：值原样存进 `extension.handlers`，
                    // 只有调用时才抛 `TypeError: handler is not a function`（由派发层捕获并
                    // 上报为扩展错误）。这里同样让加载成功，注册一个调用时报错的占位。
                    let Some(function) = handler.as_function().cloned() else {
                        let handler = if event == PROJECT_TRUST_EVENT {
                            ExtensionHandler::ProjectTrust(Arc::new(|_event, _ctx| {
                                Box::pin(async { ProjectTrustEventResult::default() })
                            }))
                        } else {
                            ExtensionHandler::Standard(Arc::new(|_event, _ctx| {
                                Box::pin(async {
                                    Err(invalid_handler_error("handler is not a function"))
                                })
                            }))
                        };
                        return Ok(entry.add_js_handler(&event, handler, None));
                    };
                    let callback = JsCallback::new(&ctx, function);
                    let handler = if event == PROJECT_TRUST_EVENT {
                        js_project_trust_handler_adapter(callback, Arc::clone(&entry.shared))
                    } else {
                        match kind {
                            Some(kind) => js_standard_handler_adapter(callback, kind),
                            // TS 的 `on()` 接受任意字符串（类型仅在编译期约束）；未知事件
                            // 以 `agent_start` 的结果形态（无返回）保存。
                            None => js_standard_handler_adapter(
                                callback,
                                ExtensionEventKind::AgentStart,
                            ),
                        }
                    };
                    Ok(entry.add_js_handler(&event, handler, Some(callback)))
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "off",
            Function::new(ctx.clone(), move |id: u64| -> EngineResult<()> {
                entry.remove_js_handler(id);
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

pub(super) fn install_event_bus<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "eventsEmit",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, channel: String, data: Value<'js>| -> EngineResult<()> {
                    // Rust handler 仍走 JSON 总线（`BigInt` 等不可序列化值按 `null` 传递给它们；
                    // JS handler 拿到的始终是下面这个活对象）。
                    let json = match value_to_json(&ctx, data.clone()) {
                        Ok(json) => json,
                        Err(_) => {
                            // `BigInt` 等不可 JSON 化的值：Rust handler 收到 null，但 JS handler
                            // 仍拿活对象；清掉挂起的异常以免污染后续 JS 调用。
                            let _ = ctx.catch();
                            JsonValue::Null
                        }
                    };
                    let result = crate::ui::adapter::with_active_ctx(ctx.clone(), || {
                        let _live = LiveEventGuard::enter(&channel, &data);
                        entry.events_emit_checked(&channel, json)
                    });
                    match result {
                        Ok(()) => Ok(()),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "eventsOn",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, channel: String, handler: Value<'js>| -> EngineResult<u64> {
                    // TS 的 `events.on` 同样不做类型检查；非函数在派发时抛 TypeError。
                    let Some(function) = handler.as_function().cloned() else {
                        let channel_name = channel.clone();
                        let handler: EventHandlerFn = Arc::new(move |_: JsonValue| {
                            tracing::error!(
                                target: super::LOG_TARGET,
                                "Event handler error ({}): {}",
                                channel_name,
                                "handler is not a function"
                            );
                        });
                        return match entry.register_event_subscription(&channel, handler, None) {
                            Ok(id) => Ok(id),
                            Err(message) => throw_message(&ctx, message),
                        };
                    };
                    let callback = JsCallback::new(&ctx, function);
                    let channel_name = channel.clone();
                    let handler: EventHandlerFn = Arc::new(move |data: JsonValue| {
                        let callback = callback;
                        if let Err(error) =
                            call_event_handler(&callback, &channel_name, vec![JsArg::Json(data)])
                        {
                            tracing::error!(
                                target: super::LOG_TARGET,
                                "Event handler error ({}): {}",
                                channel_name,
                                error.message
                            );
                        }
                    });
                    match entry.register_event_subscription(&channel, handler, Some(callback)) {
                        Ok(id) => Ok(id),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }

    {
        host.set(
            "eventsOff",
            Function::new(ctx.clone(), move |id: u64| {
                JS_SUBSCRIPTIONS.with(|subscriptions| {
                    if let Some((unsubscribe, callback)) = subscriptions.borrow_mut().remove(&id) {
                        unsubscribe();
                        if let Some(callback) = callback {
                            callback.release();
                        }
                    }
                });
            })?,
        )?;
    }
    Ok(())
}
