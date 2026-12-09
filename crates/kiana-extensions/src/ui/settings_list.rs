use std::cell::RefCell;
use std::rc::Rc;

use kiana_tui::components::settings_list::{
    SettingItem, SettingsDoneCallback, SettingsList, SettingsListOptions, SettingsNavigateOptions,
    SubmenuFactory,
};
use kiana_tui::components::spacer::Spacer;
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Ctx, Exception, Function, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{
    self, JsArg, JsComponent, JsEngineSlot, call_ref, js_string, load_ref, opt_bool, opt_string,
    store_ref, with_active_ctx, with_engine_js,
};
use super::component_themes::settings_list_theme_from_object;
use super::values::{
    array_strings, floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, opt_arg_number,
    opt_value, store_function_ref,
};

// ===========================================================================
// SettingsList
// ===========================================================================

/// 解析 JS `SettingItem`。
fn setting_item_from_object<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> EngineResult<SettingItem> {
    let Some(object) = value.as_object() else {
        return Err(Exception::throw_message(
            ctx,
            "setting item is not an object",
        ));
    };
    let id = opt_string(object, "id")?.unwrap_or_default();
    let label = opt_string(object, "label")?.unwrap_or_default();
    let current_value = opt_string(object, "currentValue")?.unwrap_or_default();
    let mut item = SettingItem::new(id, label, current_value);
    item.description = opt_string(object, "description")?;
    let values: Option<Value> = object.get("values")?;
    if let Some(values) = values
        && !values.is_undefined()
        && !values.is_null()
    {
        item.values = Some(array_strings(ctx, values)?);
    }
    let submenu: Option<Value> = object.get("submenu")?;
    if let Some(submenu) = submenu
        && submenu.as_function().is_some()
    {
        let reference = store_ref(ctx, submenu)?;
        item.submenu = Some(submenu_factory_from_ref(reference));
    }
    Ok(item)
}

/// JS 子菜单工厂 → [`SubmenuFactory`]。
///
/// 工厂返回的组件对象被包成 [`JsComponent`]；返回 Promise 时（TS 允许异步子菜单）暂不支持，
/// 退化为空组件（见报告剩余缺口）。
fn submenu_factory_from_ref(reference: u64) -> SubmenuFactory {
    Rc::new(
        move |current: &str, done: SettingsDoneCallback| -> Box<dyn Component> {
            // 任何一步失败（引擎缺失/工厂抛错/返回非对象/返回 Promise）都退化为空 Spacer，
            // 调用方总能拿到一个可渲染组件。
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(Spacer::with_lines(0.0));
            };
            let done = Rc::new(RefCell::new(done));
            let current = current.to_owned();
            let outcome: Option<Box<dyn Component>> = with_engine_js(&engine, |ctx| {
                let done_slot = Rc::clone(&done);
                let done_function = Function::new(
                    ctx.clone(),
                    move |_ctx: Ctx<'_>,
                          value: Opt<Value<'_>>,
                          options: Opt<Value<'_>>|
                          -> EngineResult<()> {
                        let selected = opt_value(&value).and_then(|value| js_string(&value).ok());
                        let mut navigate = SettingsNavigateOptions::default();
                        if let Some(options) = opt_value(&options)
                            && let Some(object) = options.as_object()
                        {
                            navigate.navigate_to = opt_string(object, "navigateTo")?;
                        }
                        let mut callback = done_slot.borrow_mut();
                        callback(selected, Some(navigate));
                        Ok(())
                    },
                )
                .ok()?;
                let done_reference = store_ref(&ctx, done_function.into_value()).ok()?;
                let value: Option<Value> = call_ref(
                    &ctx,
                    reference,
                    None,
                    &[JsArg::String(current.clone()), JsArg::Ref(done_reference)],
                )
                .ok();
                let Some(value) = value else {
                    adapter::release_ref(done_reference);
                    return None;
                };
                if value.is_undefined() || value.is_null() {
                    adapter::release_ref(done_reference);
                    return None;
                }
                let Some(object) = value.as_object() else {
                    adapter::release_ref(done_reference);
                    return None;
                };
                let Some(component_reference) = store_ref(&ctx, object.clone().into_value()).ok()
                else {
                    adapter::release_ref(done_reference);
                    return None;
                };
                // 子菜单组件的生命周期结束时释放本次工厂调用创建的 `done` 函数引用
                // （TS 里闭包随组件一起被 GC）。
                let mut component = JsComponent::from_ref(&engine, component_reference);
                component.attach_ref(done_reference);
                Some(Box::new(component) as Box<dyn Component>)
            });
            outcome.unwrap_or_else(|| Box::new(Spacer::with_lines(0.0)))
        },
    )
}

/// 设置列表的回调槽（入队后派发）。
#[derive(Clone, Default)]
struct SettingsCallbacks {
    change: Rc<RefCell<Vec<(String, String)>>>,
    cancel: Rc<std::cell::Cell<bool>>,
}

/// `@earendil-works/kiana-tui` 的 `SettingsList`。
///
/// `onChange` 的 `(id, value)` 对先入队（`Vec` 保留产生顺序），方法返回后由
/// `drain_callbacks` 依次派发；`onCancel` 只用布尔标记。`submenu` 工厂返回的组件会把本次
/// 工厂调用创建的 `done` 函数引用绑定到组件生命周期上（`JsComponent::attach_ref`），组件
/// 被 Drop 时一并释放。工厂返回 Promise（TS 允许异步子菜单）时退化为空组件。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "SettingsList")]
pub struct JsSettingsList {
    #[qjs(skip_trace)]
    inner: RefCell<SettingsList>,
    #[qjs(skip_trace)]
    change_ref: RefCell<Option<u64>>,
    #[qjs(skip_trace)]
    cancel_ref: RefCell<Option<u64>>,
    #[qjs(skip_trace)]
    callbacks: SettingsCallbacks,
}

impl JsSettingsList {
    /// 派发队列里的回调（接收者是本次调用的 `this`）。
    fn drain_callbacks<'js>(&self, ctx: &Ctx<'js>, receiver: Option<Value<'js>>) {
        if self.callbacks.cancel.replace(false) {
            let reference = *self.cancel_ref.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(ctx, reference, receiver.clone(), &[]);
            }
        }
        let pending: Vec<(String, String)> = {
            let mut queue = self.callbacks.change.borrow_mut();
            queue.drain(..).collect()
        };
        for (id, value) in pending {
            let reference = *self.change_ref.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(
                    ctx,
                    reference,
                    receiver.clone(),
                    &[JsArg::String(id), JsArg::String(value)],
                );
            }
        }
    }
}

#[rquickjs::methods]
impl JsSettingsList {
    /// `new SettingsList(items, maxVisible, theme, onChange, onCancel, options = {})`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        items: Opt<Value<'js>>,
        max_visible: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        on_change: Opt<Value<'js>>,
        on_cancel: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let mut parsed_items = Vec::new();
            if let Some(items) = opt_value(&items) {
                let Some(array) = items.as_array() else {
                    return Err(Exception::throw_message(&ctx, "items must be an array"));
                };
                for index in 0..array.len() {
                    let value: Value = array.get(index)?;
                    parsed_items.push(setting_item_from_object(&ctx, value)?);
                }
            }
            let max_visible = opt_arg_number(&ctx, &max_visible)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let theme_object = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let theme = settings_list_theme_from_object(&ctx, theme_object.as_ref())?;
            let change_ref = match opt_value(&on_change) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            let cancel_ref = match opt_value(&on_cancel) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            let callbacks = SettingsCallbacks::default();
            let change_slot = Rc::clone(&callbacks.change);
            let cancel_slot = Rc::clone(&callbacks.cancel);
            let mut list_options = SettingsListOptions::default();
            if let Some(options_object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                list_options.enable_search = opt_bool(&options_object, "enableSearch")?;
            }
            let list = SettingsList::new(
                parsed_items,
                max_visible,
                theme,
                Box::new(move |id: &str, value: &str| {
                    change_slot
                        .borrow_mut()
                        .push((id.to_owned(), value.to_owned()));
                }),
                Box::new(move || cancel_slot.set(true)),
                list_options,
            );
            Ok(JsSettingsList {
                inner: RefCell::new(list),
                change_ref: RefCell::new(change_ref),
                cancel_ref: RefCell::new(cancel_ref),
                callbacks,
            })
        })
    }

    /// `updateValue(id, newValue)`。
    #[qjs(rename = "updateValue")]
    fn update_value(&self, id: String, new_value: String) {
        self.inner.borrow_mut().update_value(&id, &new_value);
    }

    /// `selectItem(id)`。
    #[qjs(rename = "selectItem")]
    fn select_item(&self, id: String) {
        self.inner.borrow_mut().select_item(&id);
    }

    /// `invalidate()`。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self) {
        self.inner.borrow_mut().invalidate();
    }

    /// `render(width)`。
    #[qjs(rename = "render")]
    fn render<'js>(&mut self, ctx: Ctx<'js>, width: Opt<Value<'js>>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let lines = Component::render(self.inner.get_mut(), width);
            lines_to_js(&ctx, lines)
        })
    }

    /// `handleMouse(event)`。
    #[qjs(rename = "handleMouse")]
    fn handle_mouse<'js>(
        &mut self,
        ctx: Ctx<'js>,
        this: This<Value<'js>>,
        event: Value<'js>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let event = mouse_event_from_js(&ctx, event)?;
            let result = Component::handle_mouse(self.inner.get_mut(), &event);
            self.drain_callbacks(&ctx, Some(this.0));
            mouse_result_to_js(&ctx, result)
        })
    }

    /// `handleInput(data)`。
    #[qjs(rename = "handleInput")]
    fn handle_input<'js>(&self, ctx: Ctx<'js>, this: This<Value<'js>>, data: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().handle_input(&data);
            self.drain_callbacks(&ctx, Some(this.0));
        })
    }

    /// `onChange` 回调。
    #[qjs(get, rename = "onChange")]
    fn get_on_change<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.change_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onChange = fn`。
    #[qjs(set, rename = "onChange")]
    fn set_on_change<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.change_ref.borrow_mut() = reference;
            Ok(())
        })
    }

    /// `onCancel` 回调。
    #[qjs(get, rename = "onCancel")]
    fn get_on_cancel<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.cancel_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onCancel = fn`。
    #[qjs(set, rename = "onCancel")]
    fn set_on_cancel<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.cancel_ref.borrow_mut() = reference;
            Ok(())
        })
    }
}
