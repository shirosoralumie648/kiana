use std::cell::RefCell;
use std::rc::Rc;

use kiana_tui::components::input::{Input, InputOptions};
use kiana_tui::tui::{Component, Focusable};
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Ctx, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{JsArg, call_ref, load_ref, opt_string, with_active_ctx};
use super::component_themes::style_fn_from_ref;
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, object_fn_ref, opt_arg_number,
    opt_value, store_function_ref,
};

// ===========================================================================
// Input
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Input`。
///
/// `onSubmit`/`onEscape` 是原型访问器（§5.3）：同名的 `get`/`set` 方法由宏收进一个属性。
/// kiana-tui 的回调在 `handle_input` 内部触发；此时 `Input` 处于可变借用，直接调用 JS 会让
/// `getValue()` 之类的重入 panic，因此回调只入队，方法返回后再派发。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Input")]
pub struct JsInput {
    #[qjs(skip_trace)]
    inner: RefCell<Input>,
    #[qjs(skip_trace)]
    submit_ref: RefCell<Option<u64>>,
    #[qjs(skip_trace)]
    escape_ref: RefCell<Option<u64>>,
    #[qjs(skip_trace)]
    pending_submit: Rc<RefCell<Option<String>>>,
    #[qjs(skip_trace)]
    pending_escape: Rc<std::cell::Cell<bool>>,
}

impl JsInput {
    /// 派发队列里的回调（在 `RefCell<Input>` 借用释放之后调用）。
    ///
    /// 接收者是**本次调用**的 `this`（TS `this.onSubmit?.(this.value)`）：直接在
    /// `handleInput`/`handleMouse` 的 `This` 里传递，不需要为组件保存自引用（否则引用表
    /// 会让原生实例永远无法被 GC 回收）。
    fn drain_callbacks<'js>(&self, ctx: &Ctx<'js>, receiver: Option<Value<'js>>) {
        if self.pending_escape.take() {
            let reference = *self.escape_ref.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(ctx, reference, receiver.clone(), &[]);
            }
        }
        if let Some(text) = self.pending_submit.borrow_mut().take() {
            let reference = *self.submit_ref.borrow();
            if let Some(reference) = reference {
                let _ = call_ref::<Value>(ctx, reference, receiver, &[JsArg::String(text)]);
            }
        }
    }
}

#[rquickjs::methods]
impl JsInput {
    /// `new Input(options = {})`。
    #[qjs(constructor)]
    fn new<'js>(ctx: Ctx<'js>, options: Opt<Value<'js>>) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let options_object = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let mut input_options = InputOptions::default();
            if let Some(object) = options_object.as_ref() {
                input_options.prompt = opt_string(object, "prompt")?;
                input_options.placeholder = opt_string(object, "placeholder")?;
                if let Some(reference) = object_fn_ref(&ctx, object, "placeholderStyle")? {
                    input_options.placeholder_style = Some(style_fn_from_ref(reference));
                }
            }
            let pending_submit: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
            let pending_escape: Rc<std::cell::Cell<bool>> = Rc::new(std::cell::Cell::new(false));
            let mut input = Input::new(input_options);
            let submit_slot = Rc::clone(&pending_submit);
            input.on_submit = Some(Box::new(move |text: &str| {
                *submit_slot.borrow_mut() = Some(text.to_owned());
            }));
            let escape_slot = Rc::clone(&pending_escape);
            input.on_escape = Some(Box::new(move || {
                escape_slot.set(true);
            }));
            Ok(JsInput {
                inner: RefCell::new(input),
                submit_ref: RefCell::new(None),
                escape_ref: RefCell::new(None),
                pending_submit,
                pending_escape,
            })
        })
    }

    /// `getValue()`。
    #[qjs(rename = "getValue")]
    fn get_value(&self) -> String {
        self.inner.borrow().get_value().to_owned()
    }

    /// `setValue(value)`。
    #[qjs(rename = "setValue")]
    fn set_value(&self, value: String) {
        self.inner.borrow_mut().set_value(value);
    }

    /// `handleInput(data)`。
    #[qjs(rename = "handleInput")]
    fn handle_input<'js>(&self, ctx: Ctx<'js>, this: This<Value<'js>>, data: String) {
        with_active_ctx(ctx.clone(), || {
            self.inner.borrow_mut().handle_input(&data);
            self.drain_callbacks(&ctx, Some(this.0));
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

    /// `focused`（TS 的公开可写字段；TUI 通过它设置焦点）。
    #[qjs(get, rename = "focused")]
    fn get_focused(&self) -> bool {
        Focusable::focused(&*self.inner.borrow())
    }

    /// `focused = value`。
    #[qjs(set, rename = "focused")]
    fn set_focused(&self, focused: bool) {
        Focusable::set_focused(&mut *self.inner.borrow_mut(), focused);
    }

    /// `onSubmit` 回调（未设置时 `undefined`）。
    #[qjs(get, rename = "onSubmit")]
    fn get_on_submit<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.submit_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onSubmit = fn`。
    #[qjs(set, rename = "onSubmit")]
    fn set_on_submit<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.submit_ref.borrow_mut() = reference;
            Ok(())
        })
    }

    /// `onEscape` 回调。
    #[qjs(get, rename = "onEscape")]
    fn get_on_escape<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.escape_ref.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `onEscape = fn`。
    #[qjs(set, rename = "onEscape")]
    fn set_on_escape<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.escape_ref.borrow_mut() = reference;
            Ok(())
        })
    }
}
