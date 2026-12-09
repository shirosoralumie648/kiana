use std::cell::RefCell;
use std::rc::Rc;

use kiana_tui::components::scroll_view::{
    ScrollView, ScrollViewOptions, ScrollViewScrollToOptions,
};
use kiana_tui::layout_node::ScrollbarVisibility;
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Exception, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{
    JsComponent, JsEngineSlot, drop_ref, opt_bool, opt_number, opt_string, store_ref,
    with_active_ctx,
};
use super::component_themes::send_style_fn_from_ref;
use super::loaders::{request_render_fn_from_js, request_render_from_js};
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, object_fn_ref, opt_arg_number,
    opt_value,
};

// ===========================================================================
// ScrollView
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `ScrollView`。
///
/// 只允许一个子组件：`addChild`/`removeChild`/`clear` 与 TS 一样永远抛错
/// （`scroll-view.ts:206-216`）。`follow`/`overscroll`/`scrollbar` 的原始字符串在 getter 上
/// 原样返回，Rust 枚举只保留渲染需要的取值（未知值落到 `None`/`Hidden`）。
/// `updateLayout` 的第三个参数替换重绘回调；缺省时清空，不会回退到宿主安装的回调。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "ScrollView")]
pub struct JsScrollView {
    #[qjs(skip_trace)]
    inner: RefCell<ScrollView>,
    #[qjs(skip_trace)]
    request_render: RefCell<Option<Rc<dyn Fn()>>>,
    /// `updateLayout` 第三个参数的引用 id（替换时释放旧值）。
    #[qjs(skip_trace)]
    request_render_ref: RefCell<Option<u64>>,
    /// 构造期的只读字段（TS 是 `readonly followEnd/primary/overscroll`）。
    #[qjs(skip_trace)]
    follow_end: bool,
    #[qjs(skip_trace)]
    primary: bool,
    #[qjs(skip_trace)]
    overscroll: String,
    /// `scrollbar` 的原始字符串。TS 的 getter 返回构造/`setScrollbar` 存入的值（可以是任意
    /// 字符串，`isScrollbarVisible` 只比较 `"always"`/`"auto"`），Rust 的枚举无法表达未知值。
    #[qjs(skip_trace)]
    scrollbar_raw: RefCell<String>,
}

#[rquickjs::methods]
impl JsScrollView {
    /// `new ScrollView(component, options = {})`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        component: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let Some(component) = opt_value(&component) else {
                return Err(Exception::throw_message(
                    &ctx,
                    "ScrollView requires exactly one child component",
                ));
            };
            let Some(object) = component.as_object() else {
                return Err(Exception::throw_message(&ctx, "component is not an object"));
            };
            let reference = store_ref(&ctx, object.clone().into_value())?;
            let Some(engine) = JsEngineSlot::current() else {
                return Err(Exception::throw_message(
                    &ctx,
                    "Cannot create a ScrollView: the extension runtime is not available",
                ));
            };
            let child: Box<dyn Component> = Box::new(JsComponent::from_ref(&engine, reference));
            let mut scroll_options = ScrollViewOptions::default();
            let mut follow_end = false;
            let mut primary = false;
            let mut overscroll = "chain".to_owned();
            let mut scrollbar_raw = "hidden".to_owned();
            let options_object = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            if let Some(object) = options_object.as_ref() {
                scroll_options.axis = opt_string(object, "axis")?;
                // TS 只把 `follow === "end"` 当作 `end`，其余字符串原样存储但不报错
                // （`scroll-view.ts:47`）；`overscroll` / `scrollbar` 同理（类型注解之外不做校验）。
                follow_end = opt_string(object, "follow")?.as_deref() == Some("end");
                scroll_options.follow = Some(if follow_end {
                    kiana_tui::components::scroll_view::ScrollViewFollow::End
                } else {
                    kiana_tui::components::scroll_view::ScrollViewFollow::None
                });
                primary = opt_bool(object, "primary")?.unwrap_or(false);
                scroll_options.primary = Some(primary);
                if let Some(value) = opt_string(object, "overscroll")? {
                    overscroll = value.clone();
                    scroll_options.overscroll = Some(if value == "contain" {
                        kiana_tui::layout_node::Overscroll::Contain
                    } else {
                        kiana_tui::layout_node::Overscroll::Chain
                    });
                }
                if let Some(value) = opt_string(object, "scrollbar")? {
                    scrollbar_raw = value.clone();
                    scroll_options.scrollbar = Some(match value.as_str() {
                        "auto" => ScrollbarVisibility::Auto,
                        "always" => ScrollbarVisibility::Always,
                        _ => ScrollbarVisibility::Hidden,
                    });
                }
                if let Some(reference) = object_fn_ref(&ctx, object, "scrollbarTrackStyle")? {
                    scroll_options.scrollbar_track_style = Some(send_style_fn_from_ref(reference));
                }
                if let Some(reference) = object_fn_ref(&ctx, object, "scrollbarThumbStyle")? {
                    scroll_options.scrollbar_thumb_style = Some(send_style_fn_from_ref(reference));
                }
                scroll_options.scrollbar_hide_delay_ms =
                    opt_number(object, "scrollbarHideDelayMs")?;
            }
            let view = ScrollView::new(child, scroll_options)
                .map_err(|error| Exception::throw_message(&ctx, &error.to_string()))?;
            Ok(JsScrollView {
                inner: RefCell::new(view),
                request_render: RefCell::new(None),
                request_render_ref: RefCell::new(None),
                follow_end,
                primary,
                overscroll,
                scrollbar_raw: RefCell::new(scrollbar_raw),
            })
        })
    }

    /// 安装重绘回调（宿主在构造后调用）。
    #[qjs(rename = "setRequestRender")]
    fn set_request_render<'js>(&self, ctx: Ctx<'js>, tui: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let tui_object = opt_value(&tui)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let callback = request_render_from_js(&ctx, tui_object.as_ref());
            self.inner.borrow().set_request_render(callback.clone());
            *self.request_render.borrow_mut() = callback;
            Ok(())
        })
    }

    /// `scrollbar`（TS getter）：构造/`setScrollbar` 存入的原始字符串。
    #[qjs(get, rename = "scrollbar")]
    fn scrollbar(&self) -> String {
        self.scrollbar_raw.borrow().clone()
    }

    /// `scrollTop` getter。
    #[qjs(get, rename = "scrollTop")]
    fn scroll_top(&self) -> f64 {
        self.inner.borrow().scroll_top() as f64
    }

    /// `viewportHeight` getter。
    #[qjs(get, rename = "viewportHeight")]
    fn viewport_height(&self) -> f64 {
        self.inner.borrow().viewport_height() as f64
    }

    /// `isScrollbarVisible` getter。
    ///
    /// 惰性实现可能在读取时结算滚动条隐藏定时器并发起重绘请求（JS 回调），因此必须
    /// 复用当前事务（§2.2）。
    #[qjs(get, rename = "isScrollbarVisible")]
    fn is_scrollbar_visible(&self, ctx: Ctx<'_>) -> bool {
        with_active_ctx(ctx.clone(), || self.inner.borrow().is_scrollbar_visible())
    }

    /// `isScrollbarActive` getter。
    #[qjs(get, rename = "isScrollbarActive")]
    fn is_scrollbar_active(&self) -> bool {
        self.inner.borrow().is_scrollbar_active()
    }

    /// `followEnd`（TS `readonly followEnd: boolean`）。
    #[qjs(get, rename = "followEnd")]
    fn follow_end_field(&self) -> bool {
        self.follow_end
    }

    /// `primary`（TS `readonly primary: boolean`）。
    #[qjs(get, rename = "primary")]
    fn primary_field(&self) -> bool {
        self.primary
    }

    /// `overscroll`（TS `readonly overscroll: "chain" | "contain"`）。
    #[qjs(get, rename = "overscroll")]
    fn overscroll_field(&self) -> String {
        self.overscroll.clone()
    }

    /// `setScrollbar(scrollbar)`。
    #[qjs(rename = "setScrollbar")]
    fn set_scrollbar(&self, ctx: Ctx<'_>, scrollbar: String) {
        with_active_ctx(ctx.clone(), || {
            // TS 不做校验：任意字符串都保存下来（只有 `"auto"`/`"always"` 有可见效果）。
            *self.scrollbar_raw.borrow_mut() = scrollbar.clone();
            let value = match scrollbar.as_str() {
                "auto" => ScrollbarVisibility::Auto,
                "always" => ScrollbarVisibility::Always,
                _ => ScrollbarVisibility::Hidden,
            };
            self.inner.borrow().set_scrollbar(value);
        })
    }

    /// `addChild(component)`：TS 的 `ScrollView` 只有一个子项，永远抛错
    /// （`scroll-view.ts:206-208`）。
    #[qjs(rename = "addChild")]
    fn add_child(&self, ctx: Ctx<'_>, _component: Opt<Value<'_>>) -> EngineResult<()> {
        Err(Exception::throw_message(
            &ctx,
            "ScrollView has exactly one child",
        ))
    }

    /// `removeChild(component)`：永远抛错（`scroll-view.ts:210-212`）。
    #[qjs(rename = "removeChild")]
    fn remove_child(&self, ctx: Ctx<'_>, _component: Opt<Value<'_>>) -> EngineResult<()> {
        Err(Exception::throw_message(
            &ctx,
            "ScrollView child cannot be removed",
        ))
    }

    /// `clear()`：永远抛错（`scroll-view.ts:214-216`）。
    #[qjs(rename = "clear")]
    fn clear(&self, ctx: Ctx<'_>) -> EngineResult<()> {
        Err(Exception::throw_message(
            &ctx,
            "ScrollView child cannot be cleared",
        ))
    }

    /// `getContentWidth(width)`。
    #[qjs(rename = "getContentWidth")]
    fn get_content_width<'js>(&self, ctx: Ctx<'js>, width: Opt<Value<'js>>) -> f64 {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            self.inner.borrow().get_content_width(width) as f64
        })
    }

    /// `setScrollbarActive(active)`。
    #[qjs(rename = "setScrollbarActive")]
    fn set_scrollbar_active(&self, ctx: Ctx<'_>, active: bool) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow().set_scrollbar_active(active);
        })
    }

    /// `scrollTo(scrollTop, options = {})`。
    #[qjs(rename = "scrollTo")]
    fn scroll_to<'js>(
        &self,
        ctx: Ctx<'js>,
        scroll_top: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let scroll_top = opt_arg_number(&ctx, &scroll_top).unwrap_or(0.0);
            let mut scroll_options = ScrollViewScrollToOptions::default();
            if let Some(object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                scroll_options.disable_follow = opt_bool(&object, "disableFollow")?;
            }
            self.inner.borrow().scroll_to(scroll_top, scroll_options);
            Ok(())
        })
    }

    /// `scrollBy(lines)`。
    #[qjs(rename = "scrollBy")]
    fn scroll_by<'js>(&self, ctx: Ctx<'js>, lines: Opt<Value<'js>>) -> f64 {
        with_active_ctx(ctx.clone(), || {
            let lines = opt_arg_number(&ctx, &lines).unwrap_or(0.0);
            self.inner.borrow().scroll_by(lines)
        })
    }

    /// `scrollToStart()`。
    #[qjs(rename = "scrollToStart")]
    fn scroll_to_start(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow().scroll_to_start();
        })
    }

    /// `scrollToEnd()`。
    #[qjs(rename = "scrollToEnd")]
    fn scroll_to_end(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow().scroll_to_end();
        })
    }

    /// `updateLayout(contentHeight, viewportHeight, requestRender)`。
    ///
    /// TS 每次都把第三个参数存进 `requestRenderCallback`（`scroll-view.ts:189-192`）；
    /// 缺省即清除（不会回退到 `setRequestRender` 安装的宿主回调）。
    #[qjs(rename = "updateLayout")]
    fn update_layout<'js>(
        &self,
        ctx: Ctx<'js>,
        content_height: Opt<Value<'js>>,
        viewport_height: Opt<Value<'js>>,
        request_render: Opt<Value<'js>>,
    ) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let content_height = opt_arg_number(&ctx, &content_height)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let viewport_height = opt_arg_number(&ctx, &viewport_height)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let parsed = match opt_value(&request_render) {
                Some(value) => request_render_fn_from_js(&ctx, value),
                None => None,
            };
            let (callback, reference) = match parsed {
                Some((callback, reference)) => (Some(callback), Some(reference)),
                None => (None, None),
            };
            self.inner.borrow().set_request_render(callback.clone());
            *self.request_render.borrow_mut() = callback;
            if let Some(previous) = self.request_render_ref.replace(reference)
                && Some(previous) != reference
            {
                drop_ref(&ctx, previous);
            }
            let request: Rc<dyn Fn()> = self
                .request_render
                .borrow()
                .clone()
                .unwrap_or_else(|| Rc::new(|| {}));
            let redraw = std::cell::Cell::new(false);
            self.inner
                .borrow()
                .update_layout(content_height, viewport_height, &|| redraw.set(true));
            if redraw.get() {
                request();
            }
            Ok(())
        })
    }

    /// `isFollowingEnd()`。
    #[qjs(rename = "isFollowingEnd")]
    fn is_following_end(&self) -> bool {
        self.inner.borrow().is_following_end()
    }

    /// `invalidate()`。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().invalidate();
        })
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
    fn handle_mouse<'js>(&mut self, ctx: Ctx<'js>, event: Value<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let event = mouse_event_from_js(&ctx, event)?;
            let result = Component::handle_mouse(self.inner.get_mut(), &event);
            mouse_result_to_js(&ctx, result)
        })
    }
}
