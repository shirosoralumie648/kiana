use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use kiana_tui::components::cancellable_loader::CancellableLoader;
use kiana_tui::components::loader::{Loader, LoaderIndicatorOptions};
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Ctx, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    JsEngineSlot, call_ref, load_ref, opt_number, store_ref, with_active_ctx, with_engine_js,
};
use super::component_themes::style_fn_from_ref;
use super::values::{
    array_strings, call_object_method, floor_or, lines_to_js, non_negative_floor, opt_arg_number,
    opt_arg_string, opt_value, store_function_ref,
};

// ===========================================================================
// Loader
// ===========================================================================

/// 从 JS TUI 对象构造 `requestRender` 回调。
///
/// 对象被存进 `__kiana_refs`；本函数没有对应的释放点，引用表项会保留到引擎销毁（回调
/// 每次触发都用 `load_ref` 取回对象，取不到就静默跳过）。
pub(super) fn request_render_from_js<'js>(
    ctx: &Ctx<'js>,
    tui: Option<&Object<'js>>,
) -> Option<Rc<dyn Fn()>> {
    let tui = tui?.clone();
    let engine = JsEngineSlot::current()?;
    let reference = store_ref(ctx, tui.into_value()).ok()?;
    let engine = Rc::downgrade(&engine);
    Some(Rc::new(move || {
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let _ = with_engine_js(&engine, |ctx| -> EngineResult<()> {
            if let Ok(value) = load_ref(&ctx, reference)
                && let Some(object) = value.as_object()
            {
                let _ = call_object_method(&ctx, object, "requestRender", &[]);
            }
            Ok(())
        });
    }))
}

/// TS `setInterval` 的等价物：基于 tokio 计时器的 [`kiana_tui::tui::Timer`]。
///
/// kiana-tui 的组件不持有异步运行时，动画（`Loader.restartAnimation`）与
/// 自动补全防抖（`Editor` 的 `setTimeout`）都由宿主注入 [`kiana_tui::tui::Timer`] 驱动
/// （`docs/wiki/reference/spec/tui-components.md` §8.2）。JS 侧构造的组件在这里自动装上一个 tokio 计时器，
/// 复刻 TS "构造即开始动画" 的行为；没有 tokio 运行时的线程（纯同步测试）上静默不排程。
pub(super) struct JsIntervalTimer {
    /// 取消代次：`cancel` 后已排程的回调被丢弃（TS 的 `clearInterval`）。
    generation: Rc<std::cell::Cell<u64>>,
}

impl JsIntervalTimer {
    pub(super) fn new() -> Self {
        JsIntervalTimer {
            generation: Rc::new(std::cell::Cell::new(0)),
        }
    }
}

impl kiana_tui::tui::Timer for JsIntervalTimer {
    fn set(&mut self, delay_ms: u64, callback: Box<dyn FnOnce()>) {
        // 代次前进：之前排程但尚未执行的回调在醒来后发现代次不同，自行丢弃（clearInterval）。
        let generation = Rc::clone(&self.generation);
        let current = generation.get().wrapping_add(1);
        generation.set(current);
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::task::spawn_local(async move {
            if delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            if generation.get() != current {
                return;
            }
            callback();
        });
    }

    fn cancel(&mut self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }
}

/// 给 Loader 装上自动动画计时器（TS 构造期 `start()` 的 `setInterval`）。
pub(super) fn install_loader_timer(loader: &mut Loader) {
    loader.set_timer(Box::new(JsIntervalTimer::new()));
}

/// 从 JS `requestRender` 函数值构造回调（`ScrollView.updateLayout` 的第三个参数）。
///
/// 同时返回引用 id：调用方在替换回调时释放旧引用（否则每帧 `updateLayout` 都会往
/// `__kiana_refs` 里堆一个函数）。
pub(super) fn request_render_fn_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> Option<(Rc<dyn Fn()>, u64)> {
    let function = value.as_function()?.clone();
    let reference = store_ref(ctx, function.into_value()).ok()?;
    let engine = JsEngineSlot::current()?;
    let engine = Rc::downgrade(&engine);
    let callback = Rc::new(move || {
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let _ = with_engine_js(&engine, |ctx| -> EngineResult<()> {
            let _ = call_ref::<Value>(&ctx, reference, None, &[]);
            Ok(())
        });
    });
    Some((callback, reference))
}

/// 读取 `LoaderIndicatorOptions`（`{ frames, intervalMs }`）。
///
/// `frames` 存在且非 `null` 时必须是数组（否则抛 JS 异常）；`intervalMs` 走 `opt_number`
/// （JS `Number()` 语义，转换失败按缺失处理）。整个对象缺失时返回 `None`（调用方用默认
/// 指示器）。
fn loader_indicator_from_object<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Object<'js>>,
) -> EngineResult<Option<LoaderIndicatorOptions>> {
    let Some(object) = value else {
        return Ok(None);
    };
    let mut indicator = LoaderIndicatorOptions::default();
    let frames: Option<Value> = object.get("frames")?;
    if let Some(frames) = frames
        && !frames.is_undefined()
        && !frames.is_null()
    {
        indicator.frames = Some(array_strings(ctx, frames)?);
    }
    indicator.interval_ms = opt_number(object, "intervalMs")?;
    Ok(Some(indicator))
}

/// `@earendil-works/kiana-tui` 的 `Loader`。
///
/// 构造时从第一个参数（`TUIProxy` 或带 `requestRender` 的对象）取重绘回调，并安装
/// `JsIntervalTimer` 驱动动画——对应 TS 构造函数里启动的 `setInterval`。计时器在没有
/// tokio 运行时的线程上不排程。`setText` 与 `setMessage` 同义（`Loader extends Text`）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Loader")]
pub struct JsLoader {
    #[qjs(skip_trace)]
    inner: RefCell<Loader>,
}

#[rquickjs::methods]
impl JsLoader {
    /// `new Loader(tui, spinnerColorFn, messageColorFn, message = "Loading...", indicator?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        tui: Opt<Value<'js>>,
        spinner_color: Opt<Value<'js>>,
        message_color: Opt<Value<'js>>,
        message: Opt<Value<'js>>,
        indicator: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let tui = opt_value(&tui);
            let tui_object = tui.as_ref().and_then(|value| value.as_object()).cloned();
            let request_render = request_render_from_js(&ctx, tui_object.as_ref());
            let spinner_color = match opt_value(&spinner_color) {
                Some(value) => store_function_ref(&ctx, value)?
                    .map(style_fn_from_ref)
                    .unwrap_or_else(|| Arc::new(|text: &str| text.to_string())),
                None => Arc::new(|text: &str| text.to_string()),
            };
            let message_color = match opt_value(&message_color) {
                Some(value) => store_function_ref(&ctx, value)?
                    .map(style_fn_from_ref)
                    .unwrap_or_else(|| Arc::new(|text: &str| text.to_string())),
                None => Arc::new(|text: &str| text.to_string()),
            };
            let message = opt_arg_string(&message).unwrap_or_else(|| "Loading...".to_owned());
            let indicator_value = opt_value(&indicator);
            let indicator_object = indicator_value
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let indicator = loader_indicator_from_object(&ctx, indicator_object.as_ref())?;
            let mut loader = Loader::new(
                request_render,
                spinner_color,
                message_color,
                &message,
                indicator,
            );
            install_loader_timer(&mut loader);
            Ok(JsLoader {
                inner: RefCell::new(loader),
            })
        })
    }

    /// `start()`。
    #[qjs(rename = "start")]
    fn start(&self, ctx: Ctx<'_>) {
        // `Loader::start` 会 `requestRender`（JS 回调），必须复用当前事务（§2.2）。
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().start();
        })
    }

    /// `stop()`。
    #[qjs(rename = "stop")]
    fn stop(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().stop();
        })
    }

    /// `setMessage(message)`。
    #[qjs(rename = "setMessage")]
    fn set_message(&self, ctx: Ctx<'_>, message: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().set_message(&message);
        })
    }

    /// `setIndicator(indicator?)`。
    #[qjs(rename = "setIndicator")]
    fn set_indicator<'js>(&self, ctx: Ctx<'js>, indicator: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let value = opt_value(&indicator);
            let object = value.as_ref().and_then(|value| value.as_object()).cloned();
            let indicator = loader_indicator_from_object(&ctx, object.as_ref())?;
            self.inner.borrow_mut().set_indicator(indicator);
            Ok(())
        })
    }

    /// `setText(text)`（`Loader extends Text`）：改写消息文本（与 `setMessage` 同义）。
    #[qjs(rename = "setText")]
    fn set_text(&self, ctx: Ctx<'_>, text: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().set_message(&text);
        })
    }

    /// `setPaddingX(paddingX)`：`Loader` 继承 `Text`，留白会改变渲染输出
    /// （`loader.ts:16`、`text.ts:39-40`）。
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
    fn invalidate(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            Component::invalidate(&mut *self.inner.borrow_mut());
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
}

// ===========================================================================
// CancellableLoader
// ===========================================================================

/// 构造一个与 `CancellationToken` 关联的 JS `AbortSignal`。
///
/// 优先复用 `js/context.js` 的 `__kiana_ctx.signal(handle)`（真正的 `AbortSignal` 原型，支持
/// `instanceof` 与 `AbortSignal.any`）；context 桥未安装时返回一个新建的
/// `AbortController().signal`（不会 abort，但保留 `AbortSignal` 的形状）。
pub(super) fn abort_signal_for_token<'js>(
    ctx: &Ctx<'js>,
    token: &tokio_util::sync::CancellationToken,
) -> EngineResult<Value<'js>> {
    let context_result = ctx.globals().get::<_, Object>("__kiana_ctx");
    if let Ok(context) = context_result {
        if let Ok(signal) = context.get::<_, Function>("signal") {
            let handle = crate::runner::context::register_signal_handle(token);
            match signal.call((This(context), handle)) {
                Ok(value) => return Ok(value),
                Err(_) => {
                    let _ = ctx.catch();
                }
            }
        }
    } else {
        // `__kiana_ctx` 未安装（只有 ui 适配层的纯测试）：清掉这次失败的属性读取。
        let _ = ctx.catch();
    }
    let constructor: rquickjs::Constructor = ctx.globals().get("AbortController")?;
    let controller: Object = constructor.construct(())?;
    controller.get("signal")
}

/// `@earendil-works/kiana-tui` 的 `CancellableLoader`。
///
/// `signal` 每次读取都从内部 `CancellationToken` 造一个 `AbortSignal`：优先复用
/// `__kiana_ctx.signal`（真正的 `AbortSignal` 原型），桥未安装时退化为一个永不 abort 的
/// `AbortController().signal`。Esc 取消时调用 `onAbort`（回调以引用 id 保存）。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "CancellableLoader")]
pub struct JsCancellableLoader {
    #[qjs(skip_trace)]
    inner: RefCell<CancellableLoader>,
    /// `onAbort` 回调引用。与 `CancellableLoader::on_abort` 闭包共享同一个槽位：构造函数
    /// 里注册的 Rust 回调读的就是这里（TS `cancellable-loader.ts:29-35`）。
    #[qjs(skip_trace)]
    on_abort_ref: Rc<RefCell<Option<u64>>>,
}

#[rquickjs::methods]
impl JsCancellableLoader {
    /// `new CancellableLoader(tui, spinnerColorFn, messageColorFn, message, indicator?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        tui: Opt<Value<'js>>,
        spinner_color: Opt<Value<'js>>,
        message_color: Opt<Value<'js>>,
        message: Opt<Value<'js>>,
        indicator: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let tui_object = opt_value(&tui)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let request_render = request_render_from_js(&ctx, tui_object.as_ref());
            let spinner_color = match opt_value(&spinner_color) {
                Some(value) => store_function_ref(&ctx, value)?
                    .map(style_fn_from_ref)
                    .unwrap_or_else(|| Arc::new(|text: &str| text.to_string())),
                None => Arc::new(|text: &str| text.to_string()),
            };
            let message_color = match opt_value(&message_color) {
                Some(value) => store_function_ref(&ctx, value)?
                    .map(style_fn_from_ref)
                    .unwrap_or_else(|| Arc::new(|text: &str| text.to_string())),
                None => Arc::new(|text: &str| text.to_string()),
            };
            let message = opt_arg_string(&message).unwrap_or_else(|| "Loading...".to_owned());
            let indicator_object = opt_value(&indicator)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let indicator = loader_indicator_from_object(&ctx, indicator_object.as_ref())?;
            let mut loader = CancellableLoader::new(
                request_render,
                spinner_color,
                message_color,
                &message,
                indicator,
            );
            loader.set_timer(Box::new(JsIntervalTimer::new()));
            let on_abort_ref: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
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
            Ok(JsCancellableLoader {
                inner: RefCell::new(loader),
                on_abort_ref,
            })
        })
    }

    /// `signal`：与取消令牌关联的 `AbortSignal`。
    #[qjs(get, rename = "signal")]
    fn get_signal<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let token = self.inner.borrow().signal();
            abort_signal_for_token(&ctx, &token)
        })
    }

    /// `aborted`。
    #[qjs(get, rename = "aborted")]
    fn get_aborted(&self) -> bool {
        self.inner.borrow().aborted()
    }

    /// `onAbort = fn`。
    #[qjs(get, rename = "onAbort")]
    fn get_on_abort<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.on_abort_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onAbort = fn`。
    #[qjs(set, rename = "onAbort")]
    fn set_on_abort<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.on_abort_ref.borrow_mut() = reference;
            Ok(())
        })
    }

    /// `handleInput(data)`：Esc 触发取消（会调用 JS `onAbort`，必须复用当前事务）。
    #[qjs(rename = "handleInput")]
    fn handle_input(&self, ctx: Ctx<'_>, data: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().handle_input(&data);
        })
    }

    /// `start()`。
    #[qjs(rename = "start")]
    fn start(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().start();
        })
    }

    /// `stop()`。
    #[qjs(rename = "stop")]
    fn stop(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().stop();
        })
    }

    /// `setMessage(message)`。
    #[qjs(rename = "setMessage")]
    fn set_message(&self, ctx: Ctx<'_>, message: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().set_message(&message);
        })
    }

    /// `setText(text)`（`CancellableLoader extends Loader extends Text`）。
    #[qjs(rename = "setText")]
    fn set_text(&self, ctx: Ctx<'_>, text: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().set_message(&text);
        })
    }

    /// `setPaddingX(paddingX)`（继承自 `Text`）。
    #[qjs(rename = "setPaddingX")]
    fn set_padding_x<'js>(&self, ctx: Ctx<'js>, padding_x: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let padding = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(0);
            self.inner.borrow_mut().loader_mut().set_padding_x(padding);
            Ok(())
        })
    }

    /// `setIndicator(indicator?)`。
    #[qjs(rename = "setIndicator")]
    fn set_indicator<'js>(&self, ctx: Ctx<'js>, indicator: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let indicator_object = opt_value(&indicator)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let indicator = loader_indicator_from_object(&ctx, indicator_object.as_ref())?;
            self.inner.borrow_mut().set_indicator(indicator);
            Ok(())
        })
    }

    /// `dispose()`。
    #[qjs(rename = "dispose")]
    fn dispose(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().dispose();
        })
    }

    /// `invalidate()`。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self, ctx: Ctx<'_>) {
        with_active_ctx(ctx.clone(), || {
            Component::invalidate(&mut *self.inner.borrow_mut());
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
}
