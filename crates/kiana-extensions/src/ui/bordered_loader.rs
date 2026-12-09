use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::components::cancellable_loader::CancellableLoader;
use kiana_tui::components::loader::Loader;
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    JsArg, JsComponent, JsEngineSlot, call_method, call_ref, drop_ref, load_ref, opt_bool,
    store_ref, with_active_ctx, with_engine_js,
};
use super::loaders::{
    JsIntervalTimer, abort_signal_for_token, install_loader_timer, request_render_from_js,
};
use super::primitives::{JsBox, default_border_color};
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, opt_arg_number, opt_arg_string,
    opt_value, store_function_ref,
};

// ===========================================================================
// BorderedLoader（coding-agent 侧的组合组件）
// ===========================================================================

/// 把 JS 主题对象的方法包装成 Rust 着色函数。
fn theme_color_fn(
    theme_reference: u64,
    color: &'static str,
) -> Arc<dyn Fn(&str) -> String + Send + Sync> {
    Arc::new(move |text: &str| {
        let Some(engine) = JsEngineSlot::current() else {
            return text.to_owned();
        };
        let text_owned = text.to_owned();
        with_engine_js(&engine, |ctx| -> Option<String> {
            let value = load_ref(&ctx, theme_reference).ok()?;
            let object = value.as_object()?;
            let result: Option<rquickjs::String> = call_method(
                &ctx,
                object,
                "fg",
                &[JsArg::str(color), JsArg::String(text_owned.clone())],
            )
            .ok()?;
            result.and_then(|text| text.to_string().ok())
        })
        .unwrap_or_else(|| text.to_owned())
    })
}

/// `formatKeyText`（`keybinding-hints.ts`；没有 capitalize 时把 `alt` 在 macOS 上显示为 `option`）。
fn format_key_text(key: &str) -> String {
    let darwin = cfg!(target_os = "macos");
    key.split('/')
        .map(|chord| {
            chord
                .split('+')
                .map(|part| {
                    if darwin && part.eq_ignore_ascii_case("alt") {
                        "option".to_owned()
                    } else {
                        part.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 简单的分隔线组件（`DynamicBorder` 的 Rust 版本，供 `BorderedLoader` 组合）。
struct BorderLine {
    color: Arc<dyn Fn(&str) -> String + Send + Sync>,
}

impl Component for BorderLine {
    fn render(&mut self, width: usize) -> Vec<String> {
        vec![(self.color)(&"─".repeat(width.max(1)))]
    }
}

/// 加载器种类（`BorderedLoader` 内部）。
enum BorderedLoaderInner {
    Cancellable(CancellableLoader),
    Plain(Loader),
}

impl Component for BorderedLoaderInner {
    fn render(&mut self, width: usize) -> Vec<String> {
        match self {
            BorderedLoaderInner::Cancellable(loader) => loader.render(width),
            BorderedLoaderInner::Plain(loader) => loader.render(width),
        }
    }

    fn handle_input(&mut self, data: &str) {
        if let BorderedLoaderInner::Cancellable(loader) = self {
            loader.handle_input(data);
        }
    }

    fn invalidate(&mut self) {
        match self {
            BorderedLoaderInner::Cancellable(loader) => Component::invalidate(loader),
            BorderedLoaderInner::Plain(loader) => Component::invalidate(loader),
        }
    }
}

/// 共享加载器代理（`Container` 独占子项，但 `BorderedLoader` 的方法要操作同一个实例）。
struct SharedLoader(Rc<RefCell<BorderedLoaderInner>>);

impl Component for SharedLoader {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.0.borrow_mut().render(width)
    }

    fn handle_input(&mut self, data: &str) {
        self.0.borrow_mut().handle_input(data);
    }

    fn invalidate(&mut self) {
        self.0.borrow_mut().invalidate();
    }

    fn handles_input(&self) -> bool {
        matches!(*self.0.borrow(), BorderedLoaderInner::Cancellable(_))
    }
}

/// `BorderedLoader`：带上下边框的加载器（TS `BorderedLoader`）。
///
/// 内部是一个固定的 `kiana_tui::tui::Container`：上边框、被 `SharedLoader` 共享的加载器、
/// 可取消时的取消提示、间隔、下边框。加载器本体放在 `Rc<RefCell<_>>` 里，容器的子项只是
/// 代理，因此 `start`/`setMessage` 等方法操作的是同一个实例。
///
/// `children`/`removeChild`/`clear` 只管理扩展通过 `addChild` 挂上的 JS 子组件；内部边框/
/// 加载器不会出现在 `children` 里（TS extends Container，内部组件也在 `children` 中，这是
/// 已知差异，见字段注释）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "BorderedLoader")]
pub struct JsBorderedLoader {
    #[qjs(skip_trace)]
    container: RefCell<kiana_tui::tui::Container>,
    #[qjs(skip_trace)]
    loader: Rc<RefCell<BorderedLoaderInner>>,
    #[qjs(skip_trace)]
    cancellable: bool,
    #[qjs(skip_trace)]
    on_abort_ref: Rc<RefCell<Option<u64>>>,
    #[qjs(skip_trace)]
    plain_signal: RefCell<Option<u64>>,
    /// 扩展通过 `addChild` 挂上的 JS 子组件：`(引用 id, 组件堆地址)`。
    /// TS 的 `BorderedLoader extends Container`，`children`/`removeChild`/`clear` 操作的是
    /// 这个数组（内部边框/loader 也会出现在 `children` 里，见报告的已知差异）。
    #[qjs(skip_trace)]
    added: RefCell<Vec<(u64, usize)>>,
}

#[rquickjs::methods]
impl JsBorderedLoader {
    /// `new BorderedLoader(tui, theme, message, options = {})`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        tui: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        message: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let tui_object = opt_value(&tui)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let request_render = request_render_from_js(&ctx, tui_object.as_ref());
            let message = opt_arg_string(&message).unwrap_or_default();
            let mut cancellable = true;
            if let Some(options_object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                cancellable = opt_bool(&options_object, "cancellable")?.unwrap_or(true);
            }
            let theme_reference = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
                .and_then(|object| store_ref(&ctx, object.into_value()).ok());
            let border_color = match theme_reference {
                Some(reference) => theme_color_fn(reference, "border"),
                None => default_border_color(),
            };
            let accent = match theme_reference {
                Some(reference) => theme_color_fn(reference, "accent"),
                None => Arc::new(|text: &str| text.to_owned()),
            };
            let muted = match theme_reference {
                Some(reference) => theme_color_fn(reference, "muted"),
                None => Arc::new(|text: &str| text.to_owned()),
            };
            let dim = match theme_reference {
                Some(reference) => theme_color_fn(reference, "dim"),
                None => Arc::new(|text: &str| text.to_owned()),
            };
            let on_abort_ref: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
            let inner = if cancellable {
                let mut loader = CancellableLoader::new(
                    request_render,
                    Arc::clone(&accent),
                    Arc::clone(&muted),
                    &message,
                    None,
                );
                let slot = Rc::clone(&on_abort_ref);
                loader.on_abort = Some(Box::new(move || {
                    let reference = *slot.borrow();
                    if let Some(reference) = reference
                        && let Some(engine) = JsEngineSlot::current()
                    {
                        let _ = with_engine_js(&engine, |ctx| -> EngineResult<()> {
                            let _ = call_ref::<Value>(&ctx, reference, None, &[]);
                            Ok(())
                        });
                    }
                }));
                loader.set_timer(Box::new(JsIntervalTimer::new()));
                BorderedLoaderInner::Cancellable(loader)
            } else {
                let mut loader = Loader::new(
                    request_render,
                    Arc::clone(&accent),
                    Arc::clone(&muted),
                    &message,
                    None,
                );
                install_loader_timer(&mut loader);
                BorderedLoaderInner::Plain(loader)
            };
            let loader = Rc::new(RefCell::new(inner));
            // 固定布局（与 TS 的 BorderedLoader 构造一致）：上边框 → loader → 可选取消提示
            // → 间隔 → 下边框。容器只持有 `SharedLoader` 代理，loader 本体由 `self.loader` 持有。
            let mut container = kiana_tui::tui::Container::new();
            container.add_child(Box::new(BorderLine {
                color: Arc::clone(&border_color),
            }));
            container.add_child(Box::new(SharedLoader(Rc::clone(&loader))));
            if cancellable {
                container.add_child(Box::new(Spacer::with_lines(1.0)));
                let keys = kiana_tui::keybindings::get_keybindings().get_keys("tui.select.cancel");
                let key_text = if keys.is_empty() {
                    String::new()
                } else {
                    format_key_text(&keys.join("/"))
                };
                let hint = format!("{}{}", (dim)(&key_text), (muted)(" cancel"));
                container.add_child(Box::new(Text::with_padding(hint, 1, 0)));
            }
            container.add_child(Box::new(Spacer::with_lines(1.0)));
            container.add_child(Box::new(BorderLine {
                color: border_color,
            }));
            Ok(JsBorderedLoader {
                container: RefCell::new(container),
                loader,
                cancellable,
                on_abort_ref,
                plain_signal: RefCell::new(None),
                added: RefCell::new(Vec::new()),
            })
        })
    }

    /// `signal`：可取消时来自 `CancellableLoader`；否则在首次读取时创建 `AbortController`
    /// 并缓存其 `signal`（同一实例重复返回，永不 abort）。
    #[qjs(get, rename = "signal")]
    fn get_signal<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            if self.cancellable {
                let token = match &*self.loader.borrow() {
                    BorderedLoaderInner::Cancellable(loader) => loader.signal(),
                    BorderedLoaderInner::Plain(_) => tokio_util::sync::CancellationToken::new(),
                };
                return abort_signal_for_token(&ctx, &token);
            }
            if let Some(reference) = *self.plain_signal.borrow() {
                return load_ref(&ctx, reference);
            }
            let constructor: rquickjs::Constructor = ctx.globals().get("AbortController")?;
            let controller: Object = constructor.construct(())?;
            let signal: Value = controller.get("signal")?;
            *self.plain_signal.borrow_mut() = store_ref(&ctx, signal.clone()).ok();
            Ok(signal)
        })
    }

    /// `onAbort`。
    #[qjs(get, rename = "onAbort")]
    fn get_on_abort<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.on_abort_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onAbort = fn`：仅可取消实例保存回调。非可取消时写入被静默忽略：函数仍会经
    /// `store_function_ref` 写进 `__kiana_refs`，但返回的 id 被丢弃且不释放，条目保留到
    /// 引擎销毁；之后读取 `onAbort` 仍是 `undefined`。
    #[qjs(set, rename = "onAbort")]
    fn set_on_abort<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            if self.cancellable {
                *self.on_abort_ref.borrow_mut() = reference;
            }
            Ok(())
        })
    }

    /// `handleInput(data)`（可取消时会调用 JS `onAbort`，必须复用当前事务）。
    #[qjs(rename = "handleInput")]
    fn handle_input(&self, ctx: Ctx<'_>, data: String) {
        with_active_ctx(ctx.clone(), || {
            if self.cancellable {
                self.loader.borrow_mut().handle_input(&data);
            }
        })
    }

    /// `dispose()`。
    ///
    /// 可取消的 loader 走 `dispose()`，普通 loader 走 `stop()`；两条路径都只停止动画，
    /// **不**取消令牌、也不触发 `onAbort`（取消只由 Esc 键触发，见 `handleInput`）。
    #[qjs(rename = "dispose")]
    fn dispose(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || match &mut *self.loader.borrow_mut() {
            BorderedLoaderInner::Cancellable(loader) => loader.dispose(),
            BorderedLoaderInner::Plain(loader) => loader.stop(),
        })
    }

    /// `addChild(component)`（`BorderedLoader extends Container`）。
    #[qjs(rename = "addChild")]
    fn add_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let child = JsBox::wrap_child(&ctx, component)?;
            let reference = child
                .as_any()
                .and_then(|any| any.downcast_ref::<JsComponent>())
                .map(JsComponent::reference)
                .unwrap_or(0);
            let address = child.as_ref() as *const dyn Component as *const () as usize;
            self.container.borrow_mut().add_child(child);
            self.added.borrow_mut().push((reference, address));
            Ok(())
        })
    }

    /// `children`（TS `Container.children`）：通过 `addChild` 挂上的 JS 子组件。
    #[qjs(get, rename = "children")]
    fn children<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let array = Array::new(ctx.clone())?;
            for (index, (reference, _)) in self.added.borrow().iter().enumerate() {
                array.set(index, load_ref(&ctx, *reference)?)?;
            }
            Ok(array)
        })
    }

    /// `removeChild(component)`：按对象身份移除（`tui.ts:370-377`，不调用 `dispose()`）。
    #[qjs(rename = "removeChild")]
    fn remove_child<'js>(&self, ctx: Ctx<'js>, component: Value<'js>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(object) = component.as_object().cloned() else {
                return Ok(());
            };
            let references: Vec<u64> = self
                .added
                .borrow()
                .iter()
                .map(|(reference, _)| *reference)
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
            let entry = {
                let mut added = self.added.borrow_mut();
                added
                    .iter()
                    .position(|(candidate, _)| *candidate == reference)
                    .map(|index| added.remove(index))
            };
            if let Some((_, address)) = entry {
                let mut container = self.container.borrow_mut();
                let index = container.children.iter().position(|child| {
                    child.as_ref() as *const dyn Component as *const () as usize == address
                });
                if let Some(index) = index {
                    let mut removed = container.remove_child_at(index).expect("index checked");
                    if let Some(js) = removed
                        .as_any_mut()
                        .and_then(|any| any.downcast_mut::<JsComponent>())
                    {
                        js.detach();
                    }
                    drop(removed);
                }
            }
            drop_ref(&ctx, reference);
            Ok(())
        })
    }

    /// `clear()`：清空所有子项（TS `Container.clear`，不调用 `dispose()`）。
    ///
    /// 这也会移除内部的上/下边框、加载器代理与间隔（它们就在同一个容器里），因此清空后
    /// 只剩一个空组件；`loader` 实例仍由 `self.loader` 持有，之后 `start`/`setMessage`
    /// 不再有可见效果。
    #[qjs(rename = "clear")]
    fn clear(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            let references: Vec<u64> = self
                .added
                .borrow_mut()
                .drain(..)
                .map(|(reference, _)| reference)
                .collect();
            self.container.borrow_mut().clear();
            for reference in references {
                drop_ref(&ctx, reference);
            }
        })
    }

    /// `handleMouse(event)`（`BorderedLoader extends Container`）。
    #[qjs(rename = "handleMouse")]
    fn handle_mouse<'js>(&mut self, ctx: Ctx<'js>, event: Value<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let event = mouse_event_from_js(&ctx, event)?;
            let result = Component::handle_mouse(self.container.get_mut(), &event);
            mouse_result_to_js(&ctx, result)
        })
    }

    /// `invalidate()`。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.container.borrow_mut().invalidate();
        })
    }

    /// `render(width)`。
    #[qjs(rename = "render")]
    fn render<'js>(&mut self, ctx: Ctx<'js>, width: Opt<Value<'js>>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let lines = Component::render(self.container.get_mut(), width);
            lines_to_js(&ctx, lines)
        })
    }
}
