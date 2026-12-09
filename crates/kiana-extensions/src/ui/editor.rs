use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use kiana_tui::autocomplete::AutocompleteProvider;
use kiana_tui::components::editor::{Editor, EditorOptions};
use kiana_tui::tui::{Component, Focusable};
use rquickjs::class::Trace;
use rquickjs::function::{Opt, This};
use rquickjs::{Array, Class, Ctx, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{js_string, load_ref, opt_number, store_ref, with_active_ctx};
use super::autocomplete::{JsAutocompleteProvider, PROVIDER_HANDLES};
use super::autocomplete_wrapper::{
    FallbackProvider, JsAutocompleteProviderWrapper, NullAutocompleteProvider,
};
use super::component_themes::editor_theme_from_object;
use super::editor_callbacks::EditorCallbacks;
use super::loaders::{JsIntervalTimer, request_render_from_js};
use super::terminal::BridgeTerminal;
use super::tui::{JsTui, host_terminal};
use super::values::{
    floor_or, lines_to_js, mouse_event_from_js, mouse_result_to_js, opt_arg_number, opt_value,
    store_function_ref,
};

// ===========================================================================
// Editor
// ===========================================================================

/// 编辑器边框的哨兵行（Rust 渲染时替换成 JS `renderTopBorder`/`renderBottomBorder` 的结果）。
const TOP_BORDER_SENTINEL: &str = "\u{0}kiana:top-border\u{0}";
const BOTTOM_BORDER_SENTINEL: &str = "\u{0}kiana:bottom-border\u{0}";

/// `@earendil-works/kiana-tui` 的 `Editor`。
///
/// 原生类的 `render` 是**不可变**方法 + 内部 `RefCell<Option<Editor>>`：渲染期间 JS 子类会
/// 覆写 `renderTopBorder` 并回调本类的方法，宏为 `&self` 使用共享借用，重入不会 panic。
///
/// 边框覆写：构造时给 `kiana_tui::components::editor::Editor` 注入两个边框渲染器，它们只
/// 记录 `hidden` 行数并返回哨兵字符串；`render` 结束后逐行把哨兵换成 JS 覆写
/// （`this.renderTopBorder`/`renderBottomBorder`）的结果，方法缺失或返回非字符串时回退到
/// `base_top_border`/`base_bottom_border`。这样 JS 子类可以用 `super` 调原生边框，而 Rust
/// 侧不需要知道 JS 的类结构。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Editor")]
pub struct JsEditor {
    #[qjs(skip_trace)]
    editor: RefCell<Option<Editor>>,
    #[qjs(skip_trace)]
    top_hidden: Arc<Mutex<Option<usize>>>,
    #[qjs(skip_trace)]
    bottom_hidden: Arc<Mutex<Option<usize>>>,
    #[qjs(skip_trace)]
    callbacks: EditorCallbacks,
}

impl JsEditor {
    /// 取出编辑器执行一次操作（操作期间 JS 可重入其它原生方法）。
    ///
    /// 期间 `self.editor` 是 `None`：如果 JS 重入同一个编辑器的原生方法，读方法返回默认值
    /// （如 `getText()` → `""`），写方法静默不生效。这是为了在 `f` 可能回调 JS 时避免
    /// `RefCell` 双重可变借用 panic。
    fn with_editor<R>(&self, f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
        let mut editor = self.editor.borrow_mut().take()?;
        let result = f(&mut editor);
        *self.editor.borrow_mut() = Some(editor);
        Some(result)
    }

    /// 读取编辑器（不可变）。
    fn read_editor<R>(&self, f: impl FnOnce(&Editor) -> R) -> Option<R> {
        self.editor.borrow().as_ref().map(f)
    }

    /// 通过 `This` 调用 JS 的边框覆写；缺失时回退到原生边框。
    fn dispatch_border(
        &self,
        _ctx: &Ctx<'_>,
        this: &Value<'_>,
        method: &str,
        width: usize,
        hidden: usize,
    ) -> EngineResult<String> {
        let fallback = || {
            self.read_editor(|editor| {
                if method == "renderTopBorder" {
                    editor.base_top_border(width, hidden)
                } else {
                    editor.base_bottom_border(width, hidden)
                }
            })
            .unwrap_or_default()
        };
        let Some(object) = this.as_object() else {
            return Ok(fallback());
        };
        let member: Value = object.get(method)?;
        let Some(function) = member.as_function() else {
            return Ok(fallback());
        };
        let result: Value = function.call((This(object.clone()), width as f64, hidden as f64))?;
        Ok(js_string(&result).unwrap_or_else(|_| fallback()))
    }
}

#[rquickjs::methods]
impl JsEditor {
    /// `new Editor(tui, theme, options = {})`。
    ///
    /// `tui` 是原生 `TUIProxy` 时优先用它的宿主 TUI（重绘与真实终端）；否则回退到对象上的
    /// `requestRender` 与 `BridgeTerminal`（线程局部尺寸，默认 24x80）。`theme.borderColor`
    /// 只保存为 JS 覆写的引用，原生主题的边框着色被换成恒等函数，避免同一结果着色两次。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        tui: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let tui_value = opt_value(&tui);
            let native_tui = tui_value
                .as_ref()
                .and_then(|value| Class::<JsTui>::from_value(value).ok())
                .and_then(|class| class.borrow().tui().cloned());
            let tui_object = tui_value
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let request_render: Rc<dyn Fn()> = match native_tui.clone() {
                Some(tui) => Rc::new(move || {
                    tui.update(move |tui| tui.request_render(false));
                }),
                None => request_render_from_js(&ctx, tui_object.as_ref())
                    .unwrap_or_else(|| Rc::new(|| {})),
            };
            let terminal: Rc<RefCell<Box<dyn kiana_tui::Terminal>>> = native_tui
                .as_ref()
                .and_then(|tui| host_terminal(tui))
                .unwrap_or_else(|| Rc::new(RefCell::new(Box::new(BridgeTerminal))));
            let editor_tui =
                kiana_tui::components::editor::EditorTui::new(terminal, request_render);
            let theme_object = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let (mut editor_theme, border_reference) =
                editor_theme_from_object(&ctx, theme_object.as_ref())?;
            // 边框由 JS 覆写负责着色（`base_top_border` 只给未着色文本），原生主题用恒等函数，
            // 避免同一结果被着色两次。
            editor_theme.border_color = Arc::new(|text: &str| text.to_string());
            let callbacks = EditorCallbacks::new();
            if let Some(reference) = border_reference {
                *callbacks.border.borrow_mut() = Some(reference);
            } else {
                let function = Function::new(ctx.clone(), |text: String| -> String { text })?;
                *callbacks.border.borrow_mut() = Some(store_ref(&ctx, function.into_value())?);
            }
            let mut editor_options = EditorOptions::default();
            if let Some(options_object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                editor_options.padding_x = opt_number(&options_object, "paddingX")?;
                editor_options.autocomplete_max_visible =
                    opt_number(&options_object, "autocompleteMaxVisible")?;
            }
            let mut editor = Editor::new(editor_tui, editor_theme, editor_options);
            editor.set_timer(Box::new(JsIntervalTimer::new()));
            let submit_slot = Rc::clone(&callbacks.pending_submit);
            editor.on_submit = Some(Box::new(move |text: &str| {
                *submit_slot.borrow_mut() = Some(text.to_owned());
            }));
            let change_slot = Rc::clone(&callbacks.pending_change);
            editor.on_change = Some(Box::new(move |text: &str| {
                *change_slot.borrow_mut() = Some(text.to_owned());
            }));
            let top_hidden: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));
            let bottom_hidden: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));
            let top_slot = Arc::clone(&top_hidden);
            editor.set_top_border_renderer(Some(Arc::new(move |_width, hidden, _color, _base| {
                *top_slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(hidden);
                TOP_BORDER_SENTINEL.to_owned()
            })));
            let bottom_slot = Arc::clone(&bottom_hidden);
            editor.set_bottom_border_renderer(Some(Arc::new(
                move |_width, hidden, _color, _base| {
                    *bottom_slot
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(hidden);
                    BOTTOM_BORDER_SENTINEL.to_owned()
                },
            )));
            Ok(JsEditor {
                editor: RefCell::new(Some(editor)),
                top_hidden,
                bottom_hidden,
                callbacks,
            })
        })
    }

    /// `render(width)`：渲染后把哨兵行换成 JS 覆写的边框。
    #[qjs(rename = "render")]
    fn render<'js>(
        &self,
        ctx: Ctx<'js>,
        this: This<Value<'js>>,
        width: Opt<Value<'js>>,
    ) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            self.callbacks.remember_this(&ctx, &this.0);
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            // 每次渲染清空边框隐藏行数：注入的渲染器会在 `Component::render` 内部重新写入。
            *self
                .top_hidden
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            *self
                .bottom_hidden
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            let Some(lines) = self.with_editor(|editor| Component::render(editor, width)) else {
                return Array::new(ctx);
            };
            let top = *self
                .top_hidden
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let bottom = *self
                .bottom_hidden
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut result = Vec::with_capacity(lines.len());
            // 哨兵行换成 JS 覆写的边框；其它行原样返回。
            for line in lines {
                if line == TOP_BORDER_SENTINEL {
                    result.push(self.dispatch_border(
                        &ctx,
                        &this.0,
                        "renderTopBorder",
                        width,
                        top.unwrap_or(0),
                    )?);
                } else if line == BOTTOM_BORDER_SENTINEL {
                    result.push(self.dispatch_border(
                        &ctx,
                        &this.0,
                        "renderBottomBorder",
                        width,
                        bottom.unwrap_or(0),
                    )?);
                } else {
                    result.push(line);
                }
            }
            lines_to_js(&ctx, result)
        })
    }

    /// `__topBorderBase(width, hiddenLineCount)`：未着色的上边框（JS 基类实现调用）。
    #[qjs(rename = "__topBorderBase")]
    fn top_border_base<'js>(
        &self,
        ctx: Ctx<'js>,
        width: Opt<Value<'js>>,
        hidden: Opt<Value<'js>>,
    ) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let hidden = opt_arg_number(&ctx, &hidden)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            Ok(self
                .read_editor(|editor| editor.base_top_border(width, hidden))
                .unwrap_or_default())
        })
    }

    /// `__bottomBorderBase(width, hiddenLineCount)`：未着色的下边框。
    #[qjs(rename = "__bottomBorderBase")]
    fn bottom_border_base<'js>(
        &self,
        ctx: Ctx<'js>,
        width: Opt<Value<'js>>,
        hidden: Opt<Value<'js>>,
    ) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let width = opt_arg_number(&ctx, &width)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            let hidden = opt_arg_number(&ctx, &hidden)
                .map(|value| floor_or(value, 0))
                .unwrap_or(0);
            Ok(self
                .read_editor(|editor| editor.base_bottom_border(width, hidden))
                .unwrap_or_default())
        })
    }

    /// `handleInput(data)`。
    #[qjs(rename = "handleInput")]
    fn handle_input<'js>(&self, ctx: Ctx<'js>, this: This<Value<'js>>, data: String) {
        with_active_ctx(ctx.clone(), || {
            self.callbacks.remember_this(&ctx, &this.0);
            self.with_editor(|editor| Component::handle_input(editor, &data));
            self.callbacks.drain(&ctx);
        })
    }

    /// `getText()`。
    #[qjs(rename = "getText")]
    fn get_text(&self) -> String {
        self.read_editor(|editor| editor.get_text())
            .unwrap_or_default()
    }

    /// `getExpandedText()`。
    #[qjs(rename = "getExpandedText")]
    fn get_expanded_text(&self) -> String {
        self.read_editor(|editor| editor.get_expanded_text())
            .unwrap_or_default()
    }

    /// `setText(text)`。
    #[qjs(rename = "setText")]
    fn set_text(&self, ctx: Ctx<'_>, text: String) {
        with_active_ctx(ctx.clone(), || {
            self.with_editor(|editor| editor.set_text(&text));
            self.callbacks.drain(&ctx);
        })
    }

    /// `insertTextAtCursor(text)`。
    #[qjs(rename = "insertTextAtCursor")]
    fn insert_text_at_cursor(&self, ctx: Ctx<'_>, text: String) {
        with_active_ctx(ctx.clone(), || {
            self.with_editor(|editor| editor.insert_text_at_cursor(&text));
            self.callbacks.drain(&ctx);
        })
    }

    /// `getLines()`。
    #[qjs(rename = "getLines")]
    fn get_lines<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
        with_active_ctx(ctx.clone(), || {
            let lines = self
                .read_editor(|editor| editor.get_lines())
                .unwrap_or_default();
            lines_to_js(&ctx, lines)
        })
    }

    /// `getCursor()`：返回 `{ line, col }`。
    #[qjs(rename = "getCursor")]
    fn get_cursor<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let (line, col) = self
                .read_editor(|editor| editor.get_cursor())
                .unwrap_or((0, 0));
            let object = Object::new(ctx.clone())?;
            object.set("line", line as f64)?;
            object.set("col", col as f64)?;
            Ok(object.into_value())
        })
    }

    /// `addToHistory(text)`。
    #[qjs(rename = "addToHistory")]
    fn add_to_history(&self, text: String) {
        self.with_editor(|editor| editor.add_to_history(&text));
    }

    /// `getPaddingX()`。
    #[qjs(rename = "getPaddingX")]
    fn get_padding_x(&self) -> f64 {
        self.read_editor(|editor| editor.get_padding_x())
            .unwrap_or(0) as f64
    }

    /// `setPaddingX(paddingX)`。
    #[qjs(rename = "setPaddingX")]
    fn set_padding_x<'js>(&self, ctx: Ctx<'js>, padding: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let padding = opt_arg_number(&ctx, &padding).unwrap_or(0.0);
            self.with_editor(|editor| editor.set_padding_x(padding));
            Ok(())
        })
    }

    /// `getAutocompleteMaxVisible()`。
    #[qjs(rename = "getAutocompleteMaxVisible")]
    fn get_autocomplete_max_visible(&self) -> f64 {
        self.read_editor(|editor| editor.get_autocomplete_max_visible())
            .unwrap_or(5) as f64
    }

    /// `setAutocompleteMaxVisible(maxVisible)`。
    #[qjs(rename = "setAutocompleteMaxVisible")]
    fn set_autocomplete_max_visible<'js>(
        &self,
        ctx: Ctx<'js>,
        max_visible: Opt<Value<'js>>,
    ) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let max_visible = opt_arg_number(&ctx, &max_visible).unwrap_or(5.0);
            self.with_editor(|editor| editor.set_autocomplete_max_visible(max_visible));
            Ok(())
        })
    }

    /// `isShowingAutocomplete()`。
    #[qjs(rename = "isShowingAutocomplete")]
    fn is_showing_autocomplete(&self) -> bool {
        self.read_editor(|editor| editor.is_showing_autocomplete())
            .unwrap_or(false)
    }

    /// `setAutocompleteProvider(provider)`。
    ///
    /// 宿主传回来的原生 `AutocompleteProvider` 句柄直接接到 `kiana_tui::Editor`；扩展自己构造的
    /// JS provider 对象包成 `JsAutocompleteProviderWrapper`（`getSuggestions` 走 Promise 桥）。
    #[qjs(rename = "setAutocompleteProvider")]
    fn set_autocomplete_provider<'js>(&self, ctx: Ctx<'js>, provider: Opt<Value<'js>>) {
        with_active_ctx(ctx.clone(), || {
            let Some(value) = opt_value(&provider) else {
                return;
            };
            if let Ok(class) = Class::<JsAutocompleteProvider>::from_value(&value) {
                let handle = class.borrow().handle;
                let native =
                    PROVIDER_HANDLES.with(|handles| handles.borrow().get(&handle).cloned());
                if let Some(native) = native {
                    self.with_editor(|editor| {
                        editor.set_autocomplete_provider(Box::new(FallbackProvider(native)));
                    });
                    return;
                }
            }
            if value.as_object().is_none() {
                return;
            }
            let Ok(reference) = store_ref(&ctx, value) else {
                return;
            };
            let fallback = Arc::new(tokio::sync::Mutex::new(
                Box::new(NullAutocompleteProvider) as Box<dyn AutocompleteProvider>
            ));
            self.with_editor(|editor| {
                editor.set_autocomplete_provider(Box::new(JsAutocompleteProviderWrapper {
                    reference,
                    fallback,
                }));
            });
        })
    }

    /// `handleMouse(event)`。
    #[qjs(rename = "handleMouse")]
    fn handle_mouse<'js>(&self, ctx: Ctx<'js>, event: Value<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let event = mouse_event_from_js(&ctx, event)?;
            let result = self.with_editor(|editor| Component::handle_mouse(editor, &event));
            mouse_result_to_js(&ctx, result.flatten())
        })
    }

    /// `invalidate()`。
    #[qjs(rename = "invalidate")]
    fn invalidate(&self) {
        self.with_editor(Component::invalidate);
    }

    /// `focused`。
    #[qjs(get, rename = "focused")]
    fn get_focused(&self) -> bool {
        self.read_editor(Focusable::focused).unwrap_or(false)
    }

    /// `focused = value`。
    #[qjs(set, rename = "focused")]
    fn set_focused(&self, focused: bool) {
        self.with_editor(|editor| Focusable::set_focused(editor, focused));
    }

    /// `disableSubmit`。
    #[qjs(get, rename = "disableSubmit")]
    fn get_disable_submit(&self) -> bool {
        self.read_editor(|editor| editor.disable_submit)
            .unwrap_or(false)
    }

    /// `disableSubmit = value`。
    #[qjs(set, rename = "disableSubmit")]
    fn set_disable_submit(&self, disabled: bool) {
        self.with_editor(|editor| editor.disable_submit = disabled);
    }

    /// `borderColor`：边框着色函数。
    #[qjs(get, rename = "borderColor")]
    fn get_border_color<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.border.borrow() {
            Some(reference) => load_ref(&ctx, reference),
            None => Ok(Value::new_undefined(ctx.clone())),
        })
    }

    /// `borderColor = fn`。
    #[qjs(set, rename = "borderColor")]
    fn set_border_color<'js>(&self, ctx: Ctx<'js>, value: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let reference = match opt_value(&value) {
                Some(value) => store_function_ref(&ctx, value)?,
                None => None,
            };
            *self.callbacks.border.borrow_mut() = reference;
            Ok(())
        })
    }

    /// `onSubmit`。
    #[qjs(get, rename = "onSubmit")]
    fn get_on_submit<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.submit.borrow() {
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
            *self.callbacks.submit.borrow_mut() = reference;
            Ok(())
        })
    }

    /// `onChange`。
    #[qjs(get, rename = "onChange")]
    fn get_on_change<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || match *self.callbacks.change.borrow() {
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
            *self.callbacks.change.borrow_mut() = reference;
            Ok(())
        })
    }
}
