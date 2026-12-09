use std::cell::RefCell;
use std::sync::Arc;

use kiana_tui::tui::{FocusTarget, OverlayHandle, OverlayOptions};
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Ctx, Exception, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    JsArg, JsEngineSlot, call_ref, js_truthy, json_to_value, opt_bool, opt_number, opt_string,
    value_to_json, with_active_ctx, with_engine_js,
};
use super::tui::{last_tui, resolve_component_focus_target};
use super::values::{object_fn_ref, opt_value};

/// `showOverlay` 的 `OverlayOptions` 解析。
///
/// `width`/`maxHeight`/`row`/`col` 走 [`parse_size_value`]（数字/数字串/`N%`）；未知
/// `anchor` 字符串抛 JS 异常；`margin` 反序列化失败时静默留 `None`；`visible` 回调抛错或
/// 没有引擎时按 `true` 处理（overlay 默认可见）。
pub(super) fn overlay_options_from_js<'js>(
    ctx: &Ctx<'js>,
    object: Option<&Object<'js>>,
) -> EngineResult<OverlayOptions> {
    let mut options = OverlayOptions::default();
    let Some(object) = object else {
        return Ok(options);
    };
    options.width = parse_size_value(ctx, object, "width")?;
    options.min_width = opt_number(object, "minWidth")?;
    options.max_height = parse_size_value(ctx, object, "maxHeight")?;
    if let Some(anchor) = opt_string(object, "anchor")? {
        options.anchor = Some(
            serde_json::from_value(serde_json::Value::String(anchor.clone())).map_err(|_| {
                Exception::throw_message(ctx, &format!("Unknown overlay anchor: {anchor}"))
            })?,
        );
    }
    options.offset_x = opt_number(object, "offsetX")?;
    options.offset_y = opt_number(object, "offsetY")?;
    options.row = parse_size_value(ctx, object, "row")?;
    options.col = parse_size_value(ctx, object, "col")?;
    if let Some(margin) = object.get::<_, Option<Value>>("margin")? {
        let json = value_to_json(ctx, margin)?;
        options.margin = serde_json::from_value(json).ok();
    }
    if let Some(reference) = object_fn_ref(ctx, object, "visible")? {
        options.visible = Some(Box::new(move |width: usize, height: usize| {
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
    options.non_capturing = opt_bool(object, "nonCapturing")?;
    Ok(options)
}

/// `SizeValue`（数字或 `"50%"`）。
///
/// 接受 JS 数字、数字字符串与 `"50%"` 形式；字符串解析失败抛 JS 异常。`undefined`/`null`
/// 返回 `None`。非百分比字符串先 `trim` 再 `parse::<f64>()`，因此 `" 12 "` 也被接受。
fn parse_size_value<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    key: &str,
) -> EngineResult<Option<kiana_tui::tui::SizeValue>> {
    let value: Option<Value> = object.get(key)?;
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    if let Some(text) = value.as_string().and_then(|text| text.to_string().ok()) {
        let trimmed = text.trim();
        if let Some(percent) = trimmed.strip_suffix('%') {
            let number: f64 = percent.trim().parse().map_err(|_| {
                Exception::throw_message(ctx, &format!("Invalid size value: {text}"))
            })?;
            return Ok(Some(kiana_tui::tui::SizeValue::Percent(number)));
        }
        let number: f64 = trimmed
            .parse()
            .map_err(|_| Exception::throw_message(ctx, &format!("Invalid size value: {text}")))?;
        return Ok(Some(kiana_tui::tui::SizeValue::Absolute(number)));
    }
    let number: f64 = ctx.globals().get::<_, Function>("Number")?.call((value,))?;
    Ok(Some(kiana_tui::tui::SizeValue::Absolute(number)))
}

/// `showOverlay` 返回的句柄（TS `OverlayHandle`）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "OverlayHandle")]
pub struct JsOverlayHandle {
    #[qjs(skip_trace)]
    pub(super) inner: RefCell<Option<Box<dyn OverlayHandle>>>,
    /// `unfocus({ target })` 需要把 JS 组件对象解析成 [`FocusTarget`]（见
    /// `resolve_component_focus_target`）。`showOverlay` 直接持有宿主 TUI；宿主
    /// `onHandle` 回调没有 TUI 引用，解析时回退到 `last_tui`。
    #[qjs(skip_trace)]
    pub(super) tui: Option<Arc<kiana_tui::tui::ExtensionTui>>,
}

impl JsOverlayHandle {
    /// 在持有的句柄上执行操作。
    fn with_handle(&self, f: impl FnOnce(&mut dyn OverlayHandle)) {
        if let Some(handle) = self.inner.borrow_mut().as_mut() {
            f(handle.as_mut());
        }
    }

    /// 把 `unfocus` 的 `target` 解析成 [`FocusTarget`]。
    ///
    /// `undefined`/`null`/非对象/找不到 TUI 时都返回 `None`；对句柄而言这就是
    /// `target: undefined`（清空焦点）。
    fn resolve_unfocus_target<'js>(
        &self,
        ctx: &Ctx<'js>,
        target: Value<'js>,
    ) -> EngineResult<Option<FocusTarget>> {
        if target.is_undefined() || target.is_null() {
            return Ok(None);
        }
        let Some(object) = target.as_object() else {
            return Ok(None);
        };
        let tui = match &self.tui {
            Some(tui) => Some(Arc::clone(tui)),
            None => last_tui(),
        };
        let Some(tui) = tui else {
            return Ok(None);
        };
        resolve_component_focus_target(&tui, ctx, object)
    }

    /// 句柄改完焦点后立即把 `focused` 标志刷到组件（TS 的 `handle.focus()`/`unfocus()`
    /// 直接调用 `setFocus`，组件属性同步可见；Rust 的 `Box<dyn OverlayHandle>` 只置脏位）。
    ///
    /// `set_focus(当前目标)` 是 `Tui` 门面上唯一会调用 `TuiBase::sync_focus_flags` 且
    /// 不产生额外副作用（不渲染、不写终端）的操作。
    fn sync_focus_flags(&self) {
        let tui = match &self.tui {
            Some(tui) => Some(Arc::clone(tui)),
            None => last_tui(),
        };
        let Some(tui) = tui else {
            return;
        };
        tui.update(move |tui| {
            let target = tui.focus();
            tui.set_focus(target);
        });
    }
}

#[rquickjs::methods]
impl JsOverlayHandle {
    /// `new OverlayHandle()`（内部使用；扩展不会直接构造）。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsOverlayHandle {
            inner: RefCell::new(None),
            tui: None,
        })
    }

    /// `hide()`。
    #[qjs(rename = "hide")]
    fn hide(&self, ctx: Ctx<'_>) {
        // `sync_focus_flags` 会调用 JS 组件的 `focused` 访问器：必须复用当前事务（§2.2）。
        with_active_ctx(ctx.clone(), || {
            self.with_handle(|handle| handle.hide());
            self.sync_focus_flags();
        })
    }

    /// `setHidden(hidden)`。
    #[qjs(rename = "setHidden")]
    fn set_hidden(&self, ctx: Ctx<'_>, hidden: bool) {
        with_active_ctx(ctx.clone(), || {
            self.with_handle(|handle| handle.set_hidden(hidden));
            self.sync_focus_flags();
        })
    }

    /// `isHidden()`。
    #[qjs(rename = "isHidden")]
    fn is_hidden(&self) -> bool {
        self.inner
            .borrow()
            .as_ref()
            .map(|handle| handle.is_hidden())
            .unwrap_or(false)
    }

    /// `focus()`。
    #[qjs(rename = "focus")]
    fn focus(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.with_handle(|handle| handle.focus());
            self.sync_focus_flags();
        })
    }

    /// `unfocus(options?)`。
    ///
    /// TS 区分两种调用（`tui.ts:812-843`）：
    /// - `unfocus()`：`unfocusOptions` 为 `undefined`，恢复上一个可见 overlay / `preFocus`；
    /// - `unfocus({ target })`：聚焦显式目标（`undefined` 目标 = 清空焦点）。
    #[qjs(rename = "unfocus")]
    fn unfocus<'js>(&self, ctx: Ctx<'js>, options: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let value = opt_value(&options);
            let truthy = value.as_ref().is_some_and(js_truthy);
            if !truthy {
                // `unfocus()` / `unfocus(undefined)` / `unfocus(null)` / falsy 值：与 TS 的
                // `unfocusOptions === undefined` 分支相同（恢复 overlay 焦点）。
                self.with_handle(|handle| handle.unfocus(None));
                self.sync_focus_flags();
                return Ok(());
            }
            let mut parsed = kiana_tui::tui::OverlayUnfocusOptions::default();
            if let Some(object) = value.as_ref().and_then(|value| value.as_object()).cloned()
                && let Some(target) = object.get::<_, Option<Value>>("target")?
            {
                parsed.target = self.resolve_unfocus_target(&ctx, target)?;
            }
            self.with_handle(|handle| handle.unfocus(Some(parsed)));
            self.sync_focus_flags();
            Ok(())
        })
    }

    /// `isFocused()`。
    #[qjs(rename = "isFocused")]
    fn is_focused(&self) -> bool {
        self.inner
            .borrow()
            .as_ref()
            .map(|handle| handle.is_focused())
            .unwrap_or(false)
    }

    /// `getBounds()`。
    #[qjs(rename = "getBounds")]
    fn get_bounds<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let bounds = self
                .inner
                .borrow()
                .as_ref()
                .and_then(|handle| handle.bounds());
            match bounds {
                Some(bounds) => json_to_value(
                    &ctx,
                    &serde_json::json!({
                        "row": bounds.row,
                        "col": bounds.col,
                        "width": bounds.width,
                        "height": bounds.height,
                    }),
                ),
                None => Ok(Value::new_undefined(ctx.clone())),
            }
        })
    }
}
