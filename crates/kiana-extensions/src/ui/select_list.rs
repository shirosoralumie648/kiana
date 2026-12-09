use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::components::select_list::{
    SelectItem, SelectList, SelectListLayoutOptions, TruncatePrimaryFn,
};
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Ctx, Exception, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    self, JsEngineSlot, call_ref, js_string, load_ref, opt_number, opt_string, store_ref,
    with_active_ctx, with_engine_js,
};
use super::component_themes::select_list_theme_from_object;
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, object_fn_ref, opt_arg_number,
    opt_value, replace_callback_ref,
};

// ===========================================================================
// SelectList
// ===========================================================================

/// 共享的原始 JS 条目表：`(引用 id, 解析后的字段)`。`TruncatePrimaryFn` 是
/// `Send + Sync`，所以用 `Arc<Mutex<…>>` 而不是 `Rc<RefCell<…>>`（实际只在本线程访问）。
type SharedSelectItems = Arc<std::sync::Mutex<Vec<(u64, SelectItem)>>>;

/// 找到与 `item` 对应的原始 JS 对象（字段全等；TS 传的是同一个对象）。
///
/// 字段全等的条目有多份时返回第一个匹配项（TS 按对象身份区分，这里无法区分）；一个都
/// 找不到时用 [`select_item_to_js`] 重建普通对象（会丢失扩展附加的额外字段）。
fn select_item_value<'js>(
    ctx: &Ctx<'js>,
    items: &SharedSelectItems,
    item: &SelectItem,
) -> EngineResult<Value<'js>> {
    {
        let guard = items.lock().unwrap_or_else(|error| error.into_inner());
        for (reference, original) in guard.iter() {
            if original.value == item.value
                && original.label == item.label
                && original.description == item.description
            {
                return load_ref(ctx, *reference);
            }
        }
    }
    select_item_to_js(ctx, item)
}

/// 引用 id → `TruncatePrimaryFn`。
///
/// `items` 保存每个原始 JS 条目（`__kiana_refs` 引用 id + 解析后的字段）：TS 的
/// `truncatePrimary(context)` 收到的 `context.item` 是扩展传入的**那个对象**
/// （`select-list.ts:243-251`），额外字段与对象身份都要保留。
fn truncate_primary_from_ref(reference: u64, items: SharedSelectItems) -> TruncatePrimaryFn {
    Arc::new(move |context| {
        let Some(engine) = JsEngineSlot::current() else {
            return context.text.clone();
        };
        with_engine_js(&engine, |ctx| -> Option<String> {
            let item_value = select_item_value(&ctx, &items, &context.item).ok()?;
            let payload = Object::new(ctx.clone()).ok()?;
            payload.set("text", context.text.clone()).ok()?;
            payload.set("maxWidth", context.max_width).ok()?;
            payload.set("columnWidth", context.column_width).ok()?;
            payload.set("item", item_value).ok()?;
            payload.set("isSelected", context.is_selected).ok()?;
            let value =
                adapter::call_ref_with_values(&ctx, reference, None, vec![payload.into_value()])
                    .ok()?;
            js_string(&value).ok()
        })
        .unwrap_or_else(|| context.text.clone())
    })
}

/// 从 JS `SelectItem` 对象解析条目（缺 `label` 时用 `value`）。
pub(super) fn select_item_from_object<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<SelectItem> {
    let Some(object) = value.as_object() else {
        return Err(Exception::throw_message(
            ctx,
            "select item is not an object",
        ));
    };
    let value_text = opt_string(object, "value")?.unwrap_or_default();
    let label = opt_string(object, "label")?.unwrap_or_else(|| value_text.clone());
    match opt_string(object, "description")? {
        Some(description) => {
            Ok(SelectItem::with_label(value_text, label).with_description(description))
        }
        None => Ok(SelectItem::with_label(value_text, label)),
    }
}

/// 条目 → JS 对象。`description` 缺失时显式写入 `undefined`（而不是省略属性），
/// 与 TS 读取可选字段的结果一致；只在 [`select_item_value`] 找不到原始 JS 对象时兜底，
/// 此时扩展附加的额外字段会丢失。
fn select_item_to_js<'js>(ctx: &Ctx<'js>, item: &SelectItem) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set(
        "value",
        rquickjs::String::from_str(ctx.clone(), &item.value)?,
    )?;
    object.set(
        "label",
        rquickjs::String::from_str(ctx.clone(), &item.label)?,
    )?;
    match item.description.as_ref() {
        Some(description) => {
            object.set(
                "description",
                rquickjs::String::from_str(ctx.clone(), description)?,
            )?;
        }
        None => object.set("description", Value::new_undefined(ctx.clone()))?,
    }
    Ok(object.into_value())
}

/// JS 回调槽：入队，方法返回后派发（避免原生 `RefCell` 可变借用期间重入）。
#[derive(Clone, Default)]
struct SelectCallbacks {
    select: Rc<RefCell<Option<u64>>>,
    cancel: Rc<RefCell<Option<u64>>>,
    change: Rc<RefCell<Option<u64>>>,
    pending_select: Rc<RefCell<Option<SelectItem>>>,
    pending_cancel: Rc<std::cell::Cell<bool>>,
    pending_change: Rc<RefCell<Option<SelectItem>>>,
}

/// `@earendil-works/kiana-tui` 的 `SelectList`。
///
/// 构造时把每个条目对象**原样**存进 `__kiana_refs`（同时解析成 `SelectItem`）：`onSelect`、
/// `onSelectionChange` 与 `getSelectedItem()` 必须返回扩展传入的那个对象（额外字段与身份），
/// 不能重建 `{value,label,description}`。回调在 `handleInput`/`handleMouse` 的 `RefCell`
/// 借用释放后派发（见 `drain_callbacks`）；`Drop` 释放条目与三个回调的引用。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "SelectList")]
pub struct JsSelectList {
    #[qjs(skip_trace)]
    inner: RefCell<SelectList>,
    #[qjs(skip_trace)]
    callbacks: SelectCallbacks,
    /// 扩展传入的原始条目（`__kiana_refs` 引用 id + 字段）。回调与 `getSelectedItem()` 必须
    /// 返回**同一个对象**（`select-list.ts:130-139、246-272`），不能重建
    /// `{value,label,description}`。
    #[qjs(skip_trace)]
    items: SharedSelectItems,
}

// 组件被 JS GC 回收时释放它持有的全部引用：原始条目对象与三个回调。这里不调用 JS
// `dispose()`（TS 的 SelectList 没有处置协议，容器移除成员也只做 splice）。
impl Drop for JsSelectList {
    fn drop(&mut self) {
        let references: Vec<u64> = self
            .items
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drain(..)
            .map(|(reference, _)| reference)
            .collect();
        for reference in references {
            adapter::release_ref(reference);
        }
        for slot in [
            &self.callbacks.select,
            &self.callbacks.cancel,
            &self.callbacks.change,
        ] {
            if let Some(reference) = slot.borrow_mut().take() {
                adapter::release_ref(reference);
            }
        }
    }
}

impl JsSelectList {
    /// 派发队列里的回调（接收者是本次调用的 `this`，`this.onSelect(item)`）。
    fn drain_callbacks<'js>(&self, ctx: &Ctx<'js>, receiver: Option<Value<'js>>) {
        if self.callbacks.pending_cancel.replace(false) {
            let reference = *self.callbacks.cancel.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(ctx, reference, receiver.clone(), &[]);
            }
        }
        if let Some(item) = self.callbacks.pending_change.borrow_mut().take() {
            let reference = *self.callbacks.change.borrow();
            if let Some(reference) = reference {
                // TS 传的是扩展提供的原始条目对象（含额外字段与对象身份）。
                if let Ok(value) = select_item_value(ctx, &self.items, &item) {
                    let _ = adapter::call_ref_with_values(
                        ctx,
                        reference,
                        receiver.clone(),
                        vec![value],
                    );
                }
            }
        }
        if let Some(item) = self.callbacks.pending_select.borrow_mut().take() {
            let reference = *self.callbacks.select.borrow();
            if let Some(reference) = reference
                && let Ok(value) = select_item_value(ctx, &self.items, &item)
            {
                let _ = adapter::call_ref_with_values(ctx, reference, receiver, vec![value]);
            }
        }
    }
}

#[rquickjs::methods]
impl JsSelectList {
    /// `new SelectList(items, maxVisible, theme, layout = {})`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        items: Opt<Value<'js>>,
        max_visible: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        layout: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let mut parsed_items = Vec::new();
            let mut original_items: Vec<(u64, SelectItem)> = Vec::new();
            if let Some(items) = opt_value(&items) {
                let Some(array) = items.as_array() else {
                    return Err(Exception::throw_message(&ctx, "items must be an array"));
                };
                for index in 0..array.len() {
                    let value: Value = array.get(index)?;
                    let item = select_item_from_object(&ctx, value.clone())?;
                    // 保留原始对象：回调与 getSelectedItem 必须返回同一个对象。
                    let reference = store_ref(&ctx, value)?;
                    original_items.push((reference, item.clone()));
                    parsed_items.push(item);
                }
            }
            let items = Arc::new(std::sync::Mutex::new(original_items));
            let max_visible = opt_arg_number(&ctx, &max_visible)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let theme_object = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let theme = select_list_theme_from_object(&ctx, theme_object.as_ref())?;
            let mut layout_options = SelectListLayoutOptions::default();
            if let Some(layout_object) = opt_value(&layout)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                layout_options.min_primary_column_width =
                    opt_number(&layout_object, "minPrimaryColumnWidth")?;
                layout_options.max_primary_column_width =
                    opt_number(&layout_object, "maxPrimaryColumnWidth")?;
                if let Some(reference) = object_fn_ref(&ctx, &layout_object, "truncatePrimary")? {
                    // truncatePrimary 收到的 `context.item` 要能映射回原始 JS 对象，因此与列表
                    // 共享同一张条目表（Arc<Mutex<Vec<…>>>）。
                    layout_options.truncate_primary =
                        Some(truncate_primary_from_ref(reference, Arc::clone(&items)));
                }
            }
            let callbacks = SelectCallbacks::default();
            let mut list = SelectList::new(parsed_items, max_visible, theme, layout_options);
            let select_slot = Rc::clone(&callbacks.pending_select);
            list.on_select = Some(Box::new(move |item: &SelectItem| {
                *select_slot.borrow_mut() = Some(item.clone());
            }));
            let cancel_slot = Rc::clone(&callbacks.pending_cancel);
            list.on_cancel = Some(Box::new(move || cancel_slot.set(true)));
            let change_slot = Rc::clone(&callbacks.pending_change);
            list.on_selection_change = Some(Box::new(move |item: &SelectItem| {
                *change_slot.borrow_mut() = Some(item.clone());
            }));
            Ok(JsSelectList {
                inner: RefCell::new(list),
                callbacks,
                items,
            })
        })
    }

    /// `setFilter(filter)`。
    #[qjs(rename = "setFilter")]
    fn set_filter(&self, filter: String) {
        self.inner.borrow_mut().set_filter(&filter);
    }

    /// `setSelectedIndex(index)`。
    #[qjs(rename = "setSelectedIndex")]
    fn set_selected_index<'js>(&self, ctx: Ctx<'js>, index: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let index = opt_arg_number(&ctx, &index).unwrap_or(0.0);
            let index = if index.is_finite() {
                index.trunc() as isize
            } else {
                0
            };
            self.inner.borrow_mut().set_selected_index(index);
            Ok(())
        })
    }

    /// `getSelectedItem()`。
    #[qjs(rename = "getSelectedItem")]
    fn get_selected_item<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let item = self.inner.borrow().get_selected_item().cloned();
            match item {
                Some(item) => select_item_value(&ctx, &self.items, &item),
                None => Ok(Value::new_null(ctx.clone())),
            }
        })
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

    /// `onSelect` 回调。
    #[qjs(get, rename = "onSelect")]
    fn get_on_select<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.select.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onSelect = fn`。
    #[qjs(set, rename = "onSelect")]
    fn set_on_select<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            replace_callback_ref(&ctx, &self.callbacks.select, value)
        })
    }

    /// `onCancel` 回调。
    #[qjs(get, rename = "onCancel")]
    fn get_on_cancel<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.cancel.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onCancel = fn`。
    #[qjs(set, rename = "onCancel")]
    fn set_on_cancel<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            replace_callback_ref(&ctx, &self.callbacks.cancel, value)
        })
    }

    /// `onSelectionChange` 回调。
    #[qjs(get, rename = "onSelectionChange")]
    fn get_on_selection_change<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.change.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onSelectionChange = fn`。
    #[qjs(set, rename = "onSelectionChange")]
    fn set_on_selection_change<'js>(
        &self,
        ctx: Ctx<'js>,
        value: Opt<Value<'js>>,
    ) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            replace_callback_ref(&ctx, &self.callbacks.change, value)
        })
    }
}
