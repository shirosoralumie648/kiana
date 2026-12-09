use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use kiana_config::keybindings::KeybindingsManager;
use kiana_ext_api::ui::{CustomDoneFn, CustomFactory, CustomOptions, OverlayOptionsOrFn};
use kiana_tui::theme::theme::Theme;
use kiana_tui::tui::{Component, OverlayHandle, OverlayOptions};
use rquickjs::function::{Opt, This};
use rquickjs::{Class, Ctx, Function, Value};

use crate::engine::EngineResult;

use super::adapter::{
    self, JsArg, JsComponent, JsEngineSlot, call_ref, call_ref_with_values, js_string, store_ref,
    value_to_json, with_engine_js,
};
use super::factories::{EmptyComponent, theme_value_from_ref};
use super::keybindings::JsKeybindings;
use super::overlay::JsOverlayHandle;
use super::theme::current_global_theme;
use super::tui::JsTui;
use super::values::opt_value;

/// `Box<dyn Any + Send>` → `HostValue`（`custom` 的 `done` 结果）。
pub(super) fn boxed_to_host_value(
    value: Box<dyn std::any::Any + Send>,
) -> crate::engine::HostValue {
    use crate::engine::HostValue;
    if value.is::<()>() {
        return HostValue::Undefined;
    }
    if let Some(json) = value.downcast_ref::<serde_json::Value>() {
        return HostValue::Json(json.clone());
    }
    if let Some(text) = value.downcast_ref::<String>() {
        return HostValue::String(text.clone());
    }
    if let Some(flag) = value.downcast_ref::<bool>() {
        return HostValue::Bool(*flag);
    }
    if let Some(number) = value.downcast_ref::<f64>() {
        return HostValue::Number(*number);
    }
    HostValue::Undefined
}

/// 解析 `OverlayOptions` 的 JSON 形式（`custom` 的 overlayOptions）。
fn overlay_options_from_json(value: &serde_json::Value) -> OverlayOptions {
    let mut options = OverlayOptions::default();
    let size = |key: &str| -> Option<kiana_tui::tui::SizeValue> {
        match value.get(key)? {
            serde_json::Value::Number(number) => {
                number.as_f64().map(kiana_tui::tui::SizeValue::Absolute)
            }
            serde_json::Value::String(text) => text
                .trim()
                .strip_suffix('%')
                .and_then(|percent| percent.trim().parse::<f64>().ok())
                .map(kiana_tui::tui::SizeValue::Percent)
                .or_else(|| {
                    text.trim()
                        .parse::<f64>()
                        .ok()
                        .map(kiana_tui::tui::SizeValue::Absolute)
                }),
            _ => None,
        }
    };
    options.width = size("width");
    options.min_width = value.get("minWidth").and_then(serde_json::Value::as_f64);
    options.max_height = size("maxHeight");
    options.anchor = value
        .get("anchor")
        .cloned()
        .and_then(|anchor| serde_json::from_value(anchor).ok());
    options.offset_x = value.get("offsetX").and_then(serde_json::Value::as_f64);
    options.offset_y = value.get("offsetY").and_then(serde_json::Value::as_f64);
    options.row = size("row");
    options.col = size("col");
    options.margin = value
        .get("margin")
        .cloned()
        .and_then(|margin| serde_json::from_value(margin).ok());
    options.non_capturing = value
        .get("nonCapturing")
        .and_then(serde_json::Value::as_bool);
    options
}

/// `custom` 的选项：静态 JSON / 动态函数 / `onHandle`。
pub(super) fn custom_options_from_args(args: &serde_json::Value) -> CustomOptions {
    let overlay = args.get("overlay").and_then(serde_json::Value::as_bool);
    let overlay_options_json = args.get("overlayOptions");
    let overlay_options_ref = args
        .get("overlayOptionsRef")
        .and_then(serde_json::Value::as_u64);
    let overlay_visible_ref = args
        .get("overlayVisibleRef")
        .and_then(serde_json::Value::as_u64);
    let overlay_options = match (overlay_options_ref, overlay_options_json) {
        (Some(reference), _) => Some(OverlayOptionsOrFn::Dynamic(Arc::new(move || {
            let Some(engine) = JsEngineSlot::current() else {
                return OverlayOptions::default();
            };
            with_engine_js(&engine, |ctx| -> OverlayOptions {
                let value: Option<Value> = call_ref(&ctx, reference, None, &[]).ok();
                match value.and_then(|value| value_to_json(&ctx, value).ok()) {
                    Some(json) => overlay_options_from_json(&json),
                    None => OverlayOptions::default(),
                }
            })
        }))),
        (None, Some(json)) => {
            let mut parsed = overlay_options_from_json(json);
            if let Some(reference) = overlay_visible_ref {
                parsed.visible = Some(Box::new(move |width: usize, height: usize| {
                    let Some(engine) = JsEngineSlot::current() else {
                        return true;
                    };
                    with_engine_js(&engine, |ctx| -> bool {
                        let value: Option<bool> = call_ref(
                            &ctx,
                            reference,
                            None,
                            &[JsArg::num(width as f64), JsArg::num(height as f64)],
                        )
                        .ok();
                        value.unwrap_or(true)
                    })
                }));
            }
            Some(OverlayOptionsOrFn::Static(parsed))
        }
        (None, None) => None,
    };
    let on_handle = args
        .get("onHandleRef")
        .and_then(serde_json::Value::as_u64)
        .map(|reference| {
            Arc::new(move |handle: Box<dyn OverlayHandle>| {
                let Some(engine) = JsEngineSlot::current() else {
                    return;
                };
                let _ = with_engine_js(&engine, |ctx| -> EngineResult<()> {
                    let instance = Class::instance(
                        ctx.clone(),
                        JsOverlayHandle {
                            inner: RefCell::new(Some(handle)),
                            tui: None,
                        },
                    )?;
                    let _ =
                        call_ref_with_values(&ctx, reference, None, vec![instance.into_value()]);
                    Ok(())
                });
            }) as Arc<dyn Fn(Box<dyn OverlayHandle>) + Send + Sync>
        });
    CustomOptions {
        overlay,
        overlay_options,
        on_handle,
    }
}

/// `custom` 工厂失败槽：同步抛错或返回的 Promise reject 时记录拒绝原因
/// （HostValue 原样传给 JS 的 `Promise.reject`，`tui.ts`/`interactive-mode.ts:2982-2990`）。
pub(super) type CustomFailure = Arc<Mutex<Option<crate::engine::HostValue>>>;

/// 把 JS 拒绝值转成 [`crate::engine::HostValue`]（`Error` 对象保留 name/message）。
fn rejection_value<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> crate::engine::HostValue {
    use crate::engine::HostValue;
    if value.is_undefined() {
        return HostValue::Undefined;
    }
    if let Some(object) = value.as_object() {
        let has_message = object.contains_key("message").unwrap_or(false);
        if has_message {
            let name = object
                .get::<_, Option<String>>("name")
                .ok()
                .flatten()
                .unwrap_or_else(|| "Error".to_owned());
            let message = object
                .get::<_, Option<String>>("message")
                .ok()
                .flatten()
                .unwrap_or_default();
            return HostValue::Error { name, message };
        }
    }
    if value.is_string() {
        return HostValue::String(js_string(&value).unwrap_or_default());
    }
    match value_to_json(ctx, value) {
        Ok(json) => HostValue::Json(json),
        Err(_) => HostValue::Undefined,
    }
}

/// 把 JS 返回值（组件或 Promise）转成 [`JsComponent`] 的 future。
///
/// `failure` 在 Promise reject 时写入拒绝原因；同步抛错由调用方（`custom_factory_from_ref`）
/// 记录。TS 里工厂失败会让 `ctx.ui.custom(...)` 返回的 Promise reject
/// （`interactive-mode.ts:2982-2990`），这里保留同样的可观察行为。
///
/// 返回 `None` 只表示无法构造 `then` 的两个回调（rquickjs 分配失败）。接收端的结果：
/// `Some(id)` 是组件对象（同步返回或 Promise resolve 出对象），`None` 是非对象结果或
/// promise reject，`Err` 是发送端在未发送的情况下被丢弃。
fn component_future_from_call(
    call_result: Value<'_>,
    failure: CustomFailure,
) -> Option<futures::channel::oneshot::Receiver<Option<u64>>> {
    let ctx = call_result.ctx().clone();
    let (sender, receiver) = futures::channel::oneshot::channel::<Option<u64>>();
    let sender = Rc::new(RefCell::new(Some(sender)));
    // thenable（Promise）：ok/err 回调把结果经 oneshot 送回，接收端只等一次。
    if let Some(object) = call_result.as_object() {
        let then: Option<Value> = object.get("then").ok();
        if then
            .as_ref()
            .and_then(|value| value.as_function())
            .is_some()
        {
            let ok_sender = Rc::clone(&sender);
            let ok = Function::new(
                ctx.clone(),
                move |value: Opt<Value<'_>>| -> EngineResult<()> {
                    let reference = opt_value(&value).and_then(|value| {
                        let value_ctx = value.ctx().clone();
                        value
                            .as_object()
                            .cloned()
                            .and_then(|object| store_ref(&value_ctx, object.into_value()).ok())
                    });
                    if let Some(sender) = ok_sender.borrow_mut().take() {
                        let _ = sender.send(reference);
                    }
                    Ok(())
                },
            )
            .ok()?;
            let err_sender = Rc::clone(&sender);
            let err_failure = Arc::clone(&failure);
            let err = Function::new(
                ctx.clone(),
                move |error: Opt<Value<'_>>| -> EngineResult<()> {
                    if let Some(value) = opt_value(&error) {
                        let value_ctx = value.ctx().clone();
                        *err_failure
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) =
                            Some(rejection_value(&value_ctx, value));
                    } else {
                        *err_failure
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) =
                            Some(crate::engine::HostValue::Undefined);
                    }
                    if let Some(sender) = err_sender.borrow_mut().take() {
                        let _ = sender.send(None);
                    }
                    Ok(())
                },
            )
            .ok()?;
            let then = then.and_then(|value| value.as_function().cloned())?;
            let _: EngineResult<Value> = then.call((This(object.clone()), ok, err));
            return Some(receiver);
        }
    }
    // 非 thenable 的对象：按同步返回的组件处理。
    if let Some(object) = call_result.as_object()
        && let Ok(reference) = store_ref(&ctx, object.clone().into_value())
    {
        if let Some(sender) = sender.borrow_mut().take() {
            let _ = sender.send(Some(reference));
        }
        return Some(receiver);
    }
    // undefined/null/标量：没有组件可交付。
    if let Some(sender) = sender.borrow_mut().take() {
        let _ = sender.send(None);
    }
    Some(receiver)
}

/// `custom(factory)` 的工厂桥。
///
/// `failure` 由 [`ui_host_kind`](super::host::ui_host_kind) 提供：工厂同步抛错或返回的 Promise reject 时写入拒绝原因，
/// `ui_host_kind` 在 `ui.custom(...)` 返回后据此 reject JS 端的 Promise
/// （`interactive-mode.ts:2982-2990`）。
pub(super) fn custom_factory_from_ref(reference: u64, failure: CustomFailure) -> CustomFactory {
    Arc::new(
        move |tui: Arc<kiana_tui::tui::ExtensionTui>,
              theme: &Theme,
              keybindings: Arc<KeybindingsManager>,
              done: CustomDoneFn|
              -> kiana_ext_api::LocalBoxFuture<'static, Box<dyn Component>> {
            let theme = theme_value_for_future(theme);
            let failure = Arc::clone(&failure);
            Box::pin(async move {
                let Some(engine) = JsEngineSlot::current() else {
                    return Box::new(EmptyComponent) as Box<dyn Component>;
                };
                let failure_for_call = Arc::clone(&failure);
                // 工厂调用必须在当前事务里完成：TUIProxy/live 主题/键位/done 都是 JS 值。
                let outcome = with_engine_js(&engine, |ctx| -> Option<_> {
                    let tui_value = Class::instance(ctx.clone(), JsTui::from_tui(tui.clone()))
                        .ok()?
                        .into_value();
                    let theme_value = theme_value_from_ref(&ctx, &theme.resolve()).ok()?;
                    let keybindings_value = Class::instance(
                        ctx.clone(),
                        JsKeybindings::from_manager(keybindings.clone()),
                    )
                    .ok()?
                    .into_value();
                    let done_slot = Arc::clone(&done);
                    let done_function = Function::new(
                        ctx.clone(),
                        move |value: Opt<Value<'_>>| -> EngineResult<()> {
                            // TS 用**原值** resolve（`showExtensionCustom`）：`done(null)` 解析出
                            // `null`，`done()`/`done(undefined)` 解析出 `undefined`。`opt_value`
                            // 会把 null 折成 None，这里只看 `undefined`。
                            let boxed: Box<dyn std::any::Any + Send> = match value.0 {
                                Some(value) if !value.is_undefined() => {
                                    let value_ctx = value.ctx().clone();
                                    Box::new(
                                        value_to_json(&value_ctx, value)
                                            .unwrap_or(serde_json::Value::Null),
                                    )
                                }
                                _ => Box::new(()),
                            };
                            done_slot(boxed);
                            Ok(())
                        },
                    )
                    .ok()?;
                    let result = adapter::call_ref_with_values(
                        &ctx,
                        reference,
                        None,
                        vec![
                            tui_value,
                            theme_value,
                            keybindings_value,
                            done_function.into_value(),
                        ],
                    );
                    let result = match result {
                        Ok(value) => value,
                        Err(_) => {
                            // 工厂同步抛错：按 TS 的 `.catch` 语义把异常传给 JS 调用方。
                            let exception = crate::engine::take_exception(
                                &ctx,
                                crate::engine::JsErrorKind::Host,
                            );
                            *failure_for_call
                                .lock()
                                .unwrap_or_else(|error| error.into_inner()) =
                                Some(crate::engine::HostValue::Error {
                                    name: "Error".to_owned(),
                                    message: exception.message,
                                });
                            return None;
                        }
                    };
                    component_future_from_call(result, Arc::clone(&failure_for_call))
                });
                // `None` = 工厂同步抛错（failure 已写入）；否则等 Promise/同步对象的结果。
                match outcome {
                    Some(receiver) => match receiver.await {
                        Ok(Some(reference)) => match JsEngineSlot::current() {
                            Some(engine) => Box::new(adapter::OwnedJsComponent::new(
                                JsComponent::from_ref(&engine, reference),
                            )) as Box<dyn Component>,
                            None => Box::new(EmptyComponent),
                        },
                        _ => {
                            let rejected = failure
                                .lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .is_some();
                            if rejected {
                                // TS 的 `.catch` 直接 reject 外层 Promise；Rust 宿主在
                                // `done` 之前不会返回，因此这里用空结果解除等待，
                                // `ui_host_kind` 随后把 Promise reject 掉。
                                (done)(Box::new(()));
                            }
                            Box::new(EmptyComponent)
                        }
                    },
                    None => {
                        let rejected = failure
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .is_some();
                        if rejected {
                            (done)(Box::new(()));
                        }
                        Box::new(EmptyComponent)
                    }
                }
            })
        },
    )
}

/// 工厂 future 里无法安全借用 `&Theme`：记下地址，带过 `await`。
///
/// `ThemeSnapshot::resolve` 不读取这个地址：JS 侧一律拿 live 主题（模块 `Proxy` 语义，
/// 见 [`theme_value_from_ref`]），因此解析结果就是 [`current_global_theme`]。
fn theme_value_for_future(theme: &Theme) -> ThemeSnapshot {
    ThemeSnapshot {
        pointer: theme as *const Theme as usize,
    }
}

/// 主题指针快照（跨 await 传递；只在主线程事务里解析）。
struct ThemeSnapshot {
    pointer: usize,
}

impl ThemeSnapshot {
    /// 取回主题实例。工厂收到的 `&Theme` 只用于跨 `await` 传递，JS 侧一律拿 live 主题
    /// （模块 `Proxy` 语义），因此这里返回当前全局主题。
    fn resolve(&self) -> Arc<Theme> {
        let _ = self.pointer;
        current_global_theme()
    }
}
