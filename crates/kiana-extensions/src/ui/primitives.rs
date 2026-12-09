use std::cell::RefCell;
use std::sync::Arc;

use kiana_tui::components::box_component::BoxComponent;
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::components::truncated_text::TruncatedText;
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Exception, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{JsComponent, JsEngineSlot, drop_ref, load_ref, store_ref, with_active_ctx};
use super::component_themes::{send_style_fn_from_ref, style_fn_from_ref};
use super::theme::current_global_theme;
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, non_negative_floor,
    opt_arg_number, opt_arg_string, opt_value, store_function_ref,
};

// ===========================================================================
// Text
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Text`。
///
/// 构造参数按 JS 语义归一：缺失的 `text` 变成空串，`paddingX`/`paddingY` 缺失时为 1，
/// 负数/非有限值经 `non_negative_floor` 落到 0。`customBgFn` 是渲染期回调 JS 的样式函数
/// （引擎不可用时原样返回文本）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Text")]
pub struct JsText {
    #[qjs(skip_trace)]
    inner: RefCell<Text>,
}

#[rquickjs::methods]
impl JsText {
    /// `new Text(text = "", paddingX = 1, paddingY = 1, customBgFn?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        text: Opt<Value<'js>>,
        padding_x: Opt<Value<'js>>,
        padding_y: Opt<Value<'js>>,
        custom_bg: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let text_value = opt_arg_string(&text).unwrap_or_default();
            let padding_x = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(1);
            let padding_y = opt_arg_number(&ctx, &padding_y)
                .map(non_negative_floor)
                .unwrap_or(1);
            let custom_bg = match opt_value(&custom_bg) {
                Some(value) => store_function_ref(&ctx, value)?.map(style_fn_from_ref),
                None => None,
            };
            Ok(JsText {
                inner: RefCell::new(Text::with_background(
                    text_value, padding_x, padding_y, custom_bg,
                )),
            })
        })
    }

    /// `setText(text)`。
    #[qjs(rename = "setText")]
    fn set_text<'js>(&self, ctx: Ctx<'js>, text: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let text = opt_arg_string(&text).unwrap_or_default();
            let _ = ctx;
            self.inner.borrow_mut().set_text(text);
            Ok(())
        })
    }

    /// `setCustomBgFn(fn?)`。
    #[qjs(rename = "setCustomBgFn")]
    fn set_custom_bg_fn<'js>(&self, ctx: Ctx<'js>, custom_bg: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let function = match opt_value(&custom_bg) {
                Some(value) => store_function_ref(&ctx, value)?.map(style_fn_from_ref),
                None => None,
            };
            self.inner.borrow_mut().set_custom_bg_fn(function);
            Ok(())
        })
    }

    /// `setPaddingX(paddingX)`。
    #[qjs(rename = "setPaddingX")]
    fn set_padding_x<'js>(&self, ctx: Ctx<'js>, padding_x: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let padding = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(0);
            self.inner.borrow_mut().set_padding_x(padding);
            Ok(())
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
}

// ===========================================================================
// Box
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Box`。
///
/// `addChild` 接受任意 JS 对象并包成 `adapter::JsComponent`；`removeChild` 先按对象身份在
/// 引用表里找到同一个 JS 对象，再在子项列表里按引用 id 定位，摘除时只 `detach()`、不调用
/// JS `dispose()`（TS `Container.removeChild` 只做 `splice`），因此组件可以再次挂载。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Box")]
pub struct JsBox {
    #[qjs(skip_trace)]
    inner: RefCell<BoxComponent>,
}

impl JsBox {
    /// 把 JS 组件对象包装成 `Box<dyn Component>`。
    ///
    /// 非对象直接抛错；引擎未登记时先释放刚保存的引用再抛错（避免失败路径留下引用表项）。
    pub(super) fn wrap_child<'js>(
        ctx: &Ctx<'js>,
        value: Value<'js>,
    ) -> EngineResult<Box<dyn Component>> {
        let Some(object) = value.as_object() else {
            return Err(Exception::throw_message(ctx, "component is not an object"));
        };
        let reference = store_ref(ctx, object.clone().into_value())?;
        let Some(engine) = JsEngineSlot::current() else {
            drop_ref(ctx, reference);
            return Err(Exception::throw_message(
                ctx,
                "Cannot add a component: the extension runtime is not available",
            ));
        };
        Ok(Box::new(JsComponent::from_ref(&engine, reference)))
    }
}

#[rquickjs::methods]
impl JsBox {
    /// `new Box(paddingX = 1, paddingY = 1, bgFn?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        padding_x: Opt<Value<'js>>,
        padding_y: Opt<Value<'js>>,
        bg_fn: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let padding_x = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(1);
            let padding_y = opt_arg_number(&ctx, &padding_y)
                .map(non_negative_floor)
                .unwrap_or(1);
            let bg_fn = match opt_value(&bg_fn) {
                Some(value) => store_function_ref(&ctx, value)?.map(style_fn_from_ref),
                None => None,
            };
            Ok(JsBox {
                inner: RefCell::new(BoxComponent::new(padding_x, padding_y, bg_fn)),
            })
        })
    }

    /// `addChild(component)`。
    #[qjs(rename = "addChild")]
    fn add_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let child = JsBox::wrap_child(&ctx, component)?;
            self.inner.borrow_mut().add_child(child);
            Ok(())
        })
    }

    /// `removeChild(component)`。
    ///
    /// TS 的 `Container.removeChild` 按**对象引用**查找并 `splice`（`tui.ts:370-377`）。
    /// 这里逐个比较子组件引用表里的 JS 对象：同一对象 → 同一引用；移除后 `detach()`
    /// （**不**调用 `dispose()`，组件对象仍可由扩展重新挂载），最后释放引用表项。
    #[qjs(rename = "removeChild")]
    fn remove_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(object) = component.as_object().cloned() else {
                return Ok(());
            };
            let references: Vec<u64> = self
                .inner
                .borrow()
                .children
                .iter()
                .filter_map(|child| {
                    child
                        .as_any()
                        .and_then(|any| any.downcast_ref::<JsComponent>())
                        .map(|component| component.reference())
                })
                .collect();
            let mut matched = None;
            for reference in references {
                if reference == 0 {
                    continue;
                }
                if load_ref(&ctx, reference)
                    .ok()
                    .and_then(|value| value.as_object().cloned())
                    .is_some_and(|candidate| candidate == object)
                {
                    matched = Some(reference);
                    break;
                }
            }
            let Some(reference) = matched else {
                return Ok(());
            };
            let mut inner = self.inner.borrow_mut();
            let index = inner.children.iter().position(|child| {
                child
                    .as_any()
                    .and_then(|any| any.downcast_ref::<JsComponent>())
                    .is_some_and(|component| component.reference() == reference)
            });
            if let Some(index) = index {
                let mut removed = inner.children.remove(index);
                if let Some(component) = removed
                    .as_any_mut()
                    .and_then(|any| any.downcast_mut::<JsComponent>())
                {
                    component.detach();
                }
                drop(removed);
            }
            drop(inner);
            drop_ref(&ctx, reference);
            Ok(())
        })
    }

    /// `clear()`。
    #[qjs(rename = "clear")]
    fn clear(&self) {
        self.inner.borrow_mut().clear();
    }

    /// `setBgFn(fn?)`。
    #[qjs(rename = "setBgFn")]
    fn set_bg_fn<'js>(&self, ctx: Ctx<'js>, bg_fn: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let function = match opt_value(&bg_fn) {
                Some(value) => store_function_ref(&ctx, value)?.map(style_fn_from_ref),
                None => None,
            };
            self.inner.borrow_mut().set_bg_fn(function);
            Ok(())
        })
    }

    /// `setPaddingX(paddingX)`。
    #[qjs(rename = "setPaddingX")]
    fn set_padding_x<'js>(&self, ctx: Ctx<'js>, padding_x: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let padding = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(0);
            self.inner.borrow_mut().set_padding_x(padding);
            Ok(())
        })
    }

    /// `invalidate()`：Box 会把失效传给子组件（JS 组件会调用 JS `invalidate`，
    /// 必须复用当前事务）。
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

// ===========================================================================
// Spacer
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Spacer`。
///
/// `lines` 原样保存（缺省 1），渲染时按 `max(0, ceil(lines))` 输出空行；非有限值渲染为 0 行。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Spacer")]
pub struct JsSpacer {
    #[qjs(skip_trace)]
    inner: RefCell<Spacer>,
}

#[rquickjs::methods]
impl JsSpacer {
    /// `new Spacer(lines = 1)`。
    #[qjs(constructor)]
    fn new<'js>(ctx: Ctx<'js>, lines: Opt<Value<'js>>) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let lines = opt_arg_number(&ctx, &lines).unwrap_or(1.0);
            Ok(JsSpacer {
                inner: RefCell::new(Spacer::with_lines(lines)),
            })
        })
    }

    /// `setLines(lines)`。
    #[qjs(rename = "setLines")]
    fn set_lines<'js>(&self, ctx: Ctx<'js>, lines: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let lines = opt_arg_number(&ctx, &lines).unwrap_or(1.0);
            self.inner.borrow_mut().set_lines(lines);
            Ok(())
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
}

// ===========================================================================
// TruncatedText
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `TruncatedText`。
///
/// `render(width)` 固定输出 `paddingY` 个整宽空行 + 1 行内容 + `paddingY` 个空行；内容只取
/// 文本第一个 `\n` 之前的部分，按去掉左右 padding 后的列宽截断（省略号 `...`）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "TruncatedText")]
pub struct JsTruncatedText {
    #[qjs(skip_trace)]
    inner: RefCell<TruncatedText>,
}

#[rquickjs::methods]
impl JsTruncatedText {
    /// `new TruncatedText(text, paddingX = 0, paddingY = 0)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        text: Opt<Value<'js>>,
        padding_x: Opt<Value<'js>>,
        padding_y: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let text = opt_arg_string(&text).unwrap_or_default();
            let padding_x = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(0);
            let padding_y = opt_arg_number(&ctx, &padding_y)
                .map(non_negative_floor)
                .unwrap_or(0);
            Ok(JsTruncatedText {
                inner: RefCell::new(TruncatedText::with_padding(text, padding_x, padding_y)),
            })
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
}

// ===========================================================================
// DynamicBorder（coding-agent 侧的组合组件）
// ===========================================================================

/// 边框颜色函数（`DynamicBorder`/`Editor` 的 `borderColor`）。
type BorderColorFn = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// 随视口宽度变化的分隔线（TS `DynamicBorder`）。
///
/// `render(width)` 恒为一行 `─`（宽度为 0 时也输出 1 个字符）。颜色函数在**渲染时**调用；
/// 构造时没有传函数则使用当前全局主题的 `border` token（见 `default_border_color`）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "DynamicBorder")]
pub struct JsDynamicBorder {
    #[qjs(skip_trace)]
    color: RefCell<BorderColorFn>,
}

/// `DynamicBorder` 的默认颜色：当前主题的 `border` token。
///
/// TS 的默认参数是 `(str) => theme.fg("border", str)`，其中 `theme` 是模块级 `Proxy`
/// （`dynamic-border.ts:10-14`）：颜色在**渲染时**读取当前主题，`setTheme` 之后立即生效。
/// 因此这里每次都调用 [`current_global_theme`]，不能在构造期冻结。
pub(super) fn default_border_color() -> BorderColorFn {
    Arc::new(|text: &str| current_global_theme().fg(ThemeColor::Border, text))
}

#[rquickjs::methods]
impl JsDynamicBorder {
    /// `new DynamicBorder(color = theme.fg("border"))`。
    #[qjs(constructor)]
    fn new<'js>(ctx: Ctx<'js>, color: Opt<Value<'js>>) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let color = match opt_value(&color) {
                Some(value) => match store_function_ref(&ctx, value)? {
                    Some(reference) => send_style_fn_from_ref(reference),
                    None => default_border_color(),
                },
                None => default_border_color(),
            };
            Ok(JsDynamicBorder {
                color: RefCell::new(color),
            })
        })
    }

    /// `invalidate()`：无缓存可失效（`render` 每次都按传入宽度重新生成边框并重新着色）。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self) {}

    /// `render(width)`。
    #[qjs(rename = "render")]
    fn render<'js>(&self, ctx: Ctx<'js>, width: Opt<Value<'js>>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let border = "─".repeat(width.max(1));
            let line = (self.color.borrow())(&border);
            lines_to_js(&ctx, vec![line])
        })
    }
}
