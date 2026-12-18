#[cfg(feature = "tui")]
use std::cell::RefCell;
#[cfg(feature = "tui")]
use std::collections::HashMap;
#[cfg(feature = "tui")]
use std::rc::Rc;
use std::sync::Arc;

use kiana_ext_api::ui::{
    ExtensionUiContext, ExtensionWidgetOptions, NotifyKind, TerminalInputHandler,
    TerminalInputResult, WidgetContent, WorkingIndicatorOptions,
};
#[cfg(feature = "tui")]
use kiana_ext_api::ui::{ThemeInfo, ThemeOrName};
use rquickjs::class::Trace;
use rquickjs::function::Opt;
#[cfg(feature = "tui")]
use rquickjs::{Array, Class, Object};
use rquickjs::{Ctx, Function, JsLifetime, Value};

use crate::engine::EngineResult;

#[cfg(feature = "tui")]
use super::adapter::load_ref;
use super::adapter::{
    self, JsArg, JsEngineSlot, call_ref, opt_bool, opt_number, opt_string, with_active_ctx,
    with_engine_js,
};
#[cfg(feature = "tui")]
use super::autocomplete_wrapper::autocomplete_factory_from_ref;
use super::bridge_lifecycle::parse_placement;
#[cfg(feature = "tui")]
use super::bridge_lifecycle::theme_result_to_js;
#[cfg(feature = "tui")]
use super::factories::{
    editor_factory_from_ref, footer_factory_from_ref, header_factory_from_ref,
    theme_value_from_ref, widget_factory_from_ref,
};
#[cfg(feature = "tui")]
use super::theme::{JsTheme, register_theme_symbols};
use super::values::{array_strings, opt_value, store_function_ref};

// ===========================================================================
// UI 上下文桥：原生类
// ===========================================================================

/// 会话级 UI 上下文，由 `runner::context` 的数字句柄解析。
///
/// 未知句柄使用默认值并忽略写操作。启用 TUI 时，工厂函数的引用在替换或销毁时释放。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "ExtensionUI")]
pub struct JsUiBridge {
    #[qjs(skip_trace)]
    pub(super) ui: Option<Arc<dyn ExtensionUiContext>>,
    #[cfg(feature = "tui")]
    #[qjs(skip_trace)]
    pub(super) editor_factory: Rc<RefCell<Option<u64>>>,
    /// `setFooter`/`setHeader` 当前的工厂引用（替换时释放旧值，避免 `__kiana_refs` 增长）。
    #[cfg(feature = "tui")]
    #[qjs(skip_trace)]
    pub(super) footer_ref: RefCell<Option<u64>>,
    #[cfg(feature = "tui")]
    #[qjs(skip_trace)]
    pub(super) header_ref: RefCell<Option<u64>>,
    /// `setWidget` 工厂的引用，按 `(key, placement)` 记录（替换/清除时释放旧值）。
    #[cfg(feature = "tui")]
    #[qjs(skip_trace)]
    pub(super) widget_refs: RefCell<HashMap<(String, Option<&'static str>), u64>>,
}

// The rquickjs methods macro generates a single class table per impl.
macro_rules! ui_methods {
    (shared { $($shared:tt)* } terminal { $($terminal:tt)* }) => {
        #[cfg(feature = "tui")]
        #[rquickjs::methods]
        impl JsUiBridge {
            $($shared)*
            $($terminal)*
        }

        #[cfg(not(feature = "tui"))]
        #[rquickjs::methods]
        impl JsUiBridge {
            $($shared)*
        }
    };
}

ui_methods! {
    shared {
        /// `new ExtensionUI(handle)`（由 `__kiana_ctx_make_ui` 使用）。
        #[qjs(constructor)]
        fn new(handle: f64) -> EngineResult<Self> {
            let handle = if handle.is_finite() && handle >= 0.0 {
                handle as u64
            } else {
                u64::MAX
            };
            Ok(JsUiBridge {
                ui: crate::runner::context::resolve_ui_context(handle),
                #[cfg(feature = "tui")]
                editor_factory: Rc::new(RefCell::new(None)),
                #[cfg(feature = "tui")]
                footer_ref: RefCell::new(None),
                #[cfg(feature = "tui")]
                header_ref: RefCell::new(None),
                #[cfg(feature = "tui")]
                widget_refs: RefCell::new(HashMap::new()),
            })
        }

        /// `notify(message, type?)`。
        ///
        /// `type` 缺失时必须保持 `None`：RPC 的 notify 记录逐字来自调用参数
        /// （`rpc-mode.ts:152-161` 的 `notifyType: type`），缺失即键缺失。interactive 的宿主
        /// 自己按 `unwrap_or_default()` 落回 `info`。
        #[qjs(rename = "notify")]
        fn notify(&self, message: String, kind: Opt<String>) {
            if let Some(ui) = self.ui() {
                let kind = match kind.0.as_deref() {
                    Some("warning") => Some(NotifyKind::Warning),
                    Some("error") => Some(NotifyKind::Error),
                    Some(_) => Some(NotifyKind::Info),
                    None => None,
                };
                ui.notify(&message, kind);
            }
        }

        /// `onTerminalInput(handler)`：返回退订函数。
        ///
        /// 引用的释放只发生在退订函数被调用时；扩展直接丢弃退订函数时引用保留到引擎销毁
        /// （宿主仍可能持有 `handler` 并调用它）。
        #[qjs(rename = "onTerminalInput")]
        fn on_terminal_input<'js>(
            &self,
            ctx: Ctx<'js>,
            handler: Value<'js>,
        ) -> EngineResult<Value<'js>> {
            crate::loader::require_for_context(
                &ctx,
                kiana_ext_api::ExtensionCapability::TerminalRawInput,
            )?;
            with_active_ctx(ctx.clone(), || {
                let Some(reference) = store_function_ref(&ctx, handler)? else {
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                let Some(ui) = self.ui() else {
                    adapter::release_ref(reference);
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                let handler: TerminalInputHandler = Arc::new(move |data: &str| {
                    let engine = JsEngineSlot::current()?;
                    let data = data.to_owned();
                    with_engine_js(&engine, |ctx| -> Option<TerminalInputResult> {
                        let value: Value =
                            call_ref(&ctx, reference, None, &[JsArg::String(data.clone())]).ok()?;
                        if !value.is_object() {
                            return None;
                        }
                        let object = value.as_object()?;
                        Some(TerminalInputResult {
                            consume: opt_bool(object, "consume").ok()?,
                            data: opt_string(object, "data").ok()?,
                        })
                    })
                });
                let unsubscribe = ui.on_terminal_input(handler);
                let function = Function::new(ctx, move || {
                    unsubscribe();
                    // TS 退订后监听器不再被引用，闭包可被 GC；这里释放保存的 JS 函数引用。
                    adapter::release_ref(reference);
                })?;
                Ok(function.into_value())
            })
        }

        /// `setStatus(key, text?)`。
        #[qjs(rename = "setStatus")]
        fn set_status(&self, key: String, text: Opt<String>) {
            if let Some(ui) = self.ui() {
                ui.set_status(&key, text.0.as_deref());
            }
        }

        /// `setWorkingMessage(message?)`。
        #[qjs(rename = "setWorkingMessage")]
        fn set_working_message(&self, message: Opt<String>) {
            if let Some(ui) = self.ui() {
                ui.set_working_message(message.0.as_deref());
            }
        }

        /// `setWorkingVisible(visible)`。
        #[qjs(rename = "setWorkingVisible")]
        fn set_working_visible(&self, visible: bool) {
            if let Some(ui) = self.ui() {
                ui.set_working_visible(visible);
            }
        }

        /// `setWorkingIndicator(options?)`。
        #[qjs(rename = "setWorkingIndicator")]
        fn set_working_indicator<'js>(
            &self,
            ctx: Ctx<'js>,
            options: Opt<Value<'js>>,
        ) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let parsed = match opt_value(&options) {
                    Some(value) => {
                        let Some(object) = value.as_object() else {
                            return Ok(());
                        };
                        let mut parsed = WorkingIndicatorOptions::default();
                        let frames: Option<Value> = object.get("frames")?;
                        if let Some(frames) = frames
                            && !frames.is_undefined()
                            && !frames.is_null()
                        {
                            parsed.frames = Some(array_strings(&ctx, frames)?);
                        }
                        parsed.interval_ms = opt_number(object, "intervalMs")?;
                        Some(parsed)
                    }
                    None => None,
                };
                ui.set_working_indicator(parsed);
                Ok(())
            })
        }

        /// `setHiddenThinkingLabel(label?)`。
        #[qjs(rename = "setHiddenThinkingLabel")]
        fn set_hidden_thinking_label(&self, label: Opt<String>) {
            if let Some(ui) = self.ui() {
                ui.set_hidden_thinking_label(label.0.as_deref());
            }
        }

        /// `setWidgetLines(key, lines, placement?)`：字符串数组 → 每行一个 `Text`。
        ///
        /// 行数组原样转发（RPC 的 `setWidget` 记录发出调用方的完整数组）；10 行截断 +
        /// muted 的 "... (widget truncated)" 是 interactive 渲染层的语义
        /// （`interactive-mode.ts:2425-2430`），由 interactive 模式的 UI 上下文在渲染时做。
        #[qjs(rename = "setWidgetLines")]
        fn set_widget_lines<'js>(
            &self,
            ctx: Ctx<'js>,
            key: String,
            lines: Value<'js>,
            placement: Opt<String>,
        ) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let lines = array_strings(&ctx, lines)?;
                ui.set_widget(
                    &key,
                    Some(WidgetContent::Lines(lines)),
                    Some(ExtensionWidgetOptions {
                        placement: parse_placement(placement.0.as_deref()),
                    }),
                );
                // 同一 placement 上的旧工厂组件被宿主替换/销毁；工厂函数本身也要释放。
                #[cfg(feature = "tui")]
                self.store_widget_ref(&key, placement.0.as_deref(), None);
                Ok(())
            })
        }

        /// `clearWidget(key, placement?)`：清除两个 placement 上的 widget（TS 的
        /// `removeExisting` 查两张表）。
        ///
        /// `placement` 只在 `setWidget(key, undefined, options)` 的路径上携带：RPC 的
        /// `setWidget` 记录必须保留 `options.placement`（`rpc-mode.ts:203-212`）。interactive
        /// 模式忽略它（`content === undefined` 时两个 map 都清）。
        #[qjs(rename = "clearWidget")]
        fn clear_widget(&self, key: String, placement: Opt<String>) {
            if let Some(ui) = self.ui() {
                ui.set_widget(
                    &key,
                    None,
                    Some(ExtensionWidgetOptions {
                        placement: parse_placement(placement.0.as_deref()),
                    }),
                );
            }
            #[cfg(feature = "tui")]
            self.release_widget_refs(&key);
        }

        /// `setTitle(title)`。
        #[qjs(rename = "setTitle")]
        fn set_title(&self, title: String) {
            if let Some(ui) = self.ui() {
                ui.set_title(&title);
            }
        }

        /// `pasteToEditor(text)`。
        #[qjs(rename = "pasteToEditor")]
        fn paste_to_editor(&self, text: String) {
            if let Some(ui) = self.ui() {
                ui.paste_to_editor(&text);
            }
        }

        /// `setEditorText(text)`。
        #[qjs(rename = "setEditorText")]
        fn set_editor_text(&self, text: String) {
            if let Some(ui) = self.ui() {
                ui.set_editor_text(&text);
            }
        }

        /// `getEditorText()`。
        #[qjs(rename = "getEditorText")]
        fn get_editor_text(&self) -> String {
            self.ui().map(|ui| ui.get_editor_text()).unwrap_or_default()
        }

        /// `getToolsExpanded()`。
        #[qjs(rename = "getToolsExpanded")]
        fn get_tools_expanded(&self) -> bool {
            self.ui().map(|ui| ui.get_tools_expanded()).unwrap_or(false)
        }

        /// `setToolsExpanded(expanded)`。
        #[qjs(rename = "setToolsExpanded")]
        fn set_tools_expanded(&self, expanded: bool) {
            if let Some(ui) = self.ui() {
                ui.set_tools_expanded(expanded);
            }
        }
    }
    terminal {
        /// `setWidgetFactory(key, factory, placement?)`。
        #[qjs(rename = "setWidgetFactory")]
        fn set_widget_factory<'js>(
            &self,
            ctx: Ctx<'js>,
            key: String,
            factory: Opt<Value<'js>>,
            placement: Opt<String>,
        ) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let Some(reference) = opt_value(&factory)
                    .and_then(|value| store_function_ref(&ctx, value).ok().flatten())
                else {
                    return Ok(());
                };
                let widget = widget_factory_from_ref(reference);
                ui.set_widget(
                    &key,
                    Some(WidgetContent::Component(widget)),
                    Some(ExtensionWidgetOptions {
                        placement: parse_placement(placement.0.as_deref()),
                    }),
                );
                self.store_widget_ref(&key, placement.0.as_deref(), Some(reference));
                Ok(())
            })
        }

        /// `setFooter(factory?)`。
        #[qjs(rename = "setFooter")]
        fn set_footer<'js>(&self, ctx: Ctx<'js>, factory: Opt<Value<'js>>) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let reference = match opt_value(&factory) {
                    Some(value) => store_function_ref(&ctx, value)?,
                    None => None,
                };
                ui.set_footer(reference.map(footer_factory_from_ref));
                let previous = self.footer_ref.replace(reference);
                if let Some(previous) = previous
                    && Some(previous) != reference
                {
                    adapter::release_ref(previous);
                }
                Ok(())
            })
        }

        /// `setHeader(factory?)`。
        #[qjs(rename = "setHeader")]
        fn set_header<'js>(&self, ctx: Ctx<'js>, factory: Opt<Value<'js>>) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let reference = match opt_value(&factory) {
                    Some(value) => store_function_ref(&ctx, value)?,
                    None => None,
                };
                ui.set_header(reference.map(header_factory_from_ref));
                let previous = self.header_ref.replace(reference);
                if let Some(previous) = previous
                    && Some(previous) != reference
                {
                    adapter::release_ref(previous);
                }
                Ok(())
            })
        }

        /// `addAutocompleteProvider(factory)`。
        #[qjs(rename = "addAutocompleteProvider")]
        fn add_autocomplete_provider<'js>(
            &self,
            ctx: Ctx<'js>,
            factory: Value<'js>,
        ) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let Some(reference) = store_function_ref(&ctx, factory)? else {
                    return Ok(());
                };
                ui.add_autocomplete_provider(autocomplete_factory_from_ref(reference));
                Ok(())
            })
        }

        /// `setEditorComponent(factory?)`。
        #[qjs(rename = "setEditorComponent")]
        fn set_editor_component<'js>(
            &self,
            ctx: Ctx<'js>,
            factory: Opt<Value<'js>>,
        ) -> EngineResult<()> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(());
                };
                let reference = match opt_value(&factory) {
                    Some(value) => store_function_ref(&ctx, value)?,
                    None => None,
                };
                let previous = self.editor_factory.replace(reference);
                ui.set_editor_component(reference.map(editor_factory_from_ref));
                if let Some(previous) = previous
                    && Some(previous) != reference
                {
                    adapter::release_ref(previous);
                }
                Ok(())
            })
        }

        /// `getEditorComponent()`：读取**宿主**当前的工厂（TS 是
        /// `getEditorComponent: () => this.editorComponentFactory`，`interactive-mode.ts:2664`）。
        ///
        /// `/reload` 的 `resetExtensionUI` 直接调用 `setCustomEditorComponent(undefined)`
        /// （`interactive-mode.ts:2470`），不会经过 `ctx.ui`；因此宿主已清空时必须返回
        /// `undefined`，同时释放桥里缓存的旧函数引用。
        #[qjs(rename = "getEditorComponent")]
        fn get_editor_component<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
            with_active_ctx(ctx.clone(), || {
                let host_has_factory = self
                    .ui()
                    .map(|ui| ui.get_editor_component().is_some())
                    .unwrap_or(false);
                if !host_has_factory {
                    if let Some(previous) = self.editor_factory.borrow_mut().take() {
                        adapter::release_ref(previous);
                    }
                    return Ok(Value::new_undefined(ctx.clone()));
                }
                match *self.editor_factory.borrow() {
                    Some(reference) => load_ref(&ctx, reference),
                    None => Ok(Value::new_undefined(ctx.clone())),
                }
            })
        }

        /// `theme()`：当前主题的原生实例。
        #[qjs(rename = "theme")]
        fn theme<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                theme_value_from_ref(&ctx, ui.theme().as_ref())
            })
        }

        /// `getAllThemes()`。
        #[qjs(rename = "getAllThemes")]
        fn get_all_themes<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Array<'js>> {
            with_active_ctx(ctx.clone(), || {
                let themes: Vec<ThemeInfo> =
                    self.ui().map(|ui| ui.get_all_themes()).unwrap_or_default();
                let array = Array::new(ctx.clone())?;
                for (index, info) in themes.into_iter().enumerate() {
                    let object = Object::new(ctx.clone())?;
                    object.set("name", rquickjs::String::from_str(ctx.clone(), &info.name)?)?;
                    object.set(
                        "path",
                        match info.path.as_deref() {
                            Some(path) => rquickjs::String::from_str(ctx.clone(), path)?.into_value(),
                            None => Value::new_undefined(ctx.clone()),
                        },
                    )?;
                    array.set(index, object)?;
                }
                Ok(array)
            })
        }

        /// `getTheme(name)`。
        #[qjs(rename = "getTheme")]
        fn get_theme<'js>(&self, ctx: Ctx<'js>, name: String) -> EngineResult<Value<'js>> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return Ok(Value::new_undefined(ctx.clone()));
                };
                match ui.get_theme(&name) {
                    Some(theme) => {
                        // TS 的 `getThemeByName` 每次调用都 `createTheme` 一个新实例
                        // （`theme.ts:557-566`）：这里同样返回新的原生实例，不写
                        // `__kiana_theme_cache`/`THEME_REGISTRY`（否则每次调用都会留下无法回收的条目）。
                        let instance = Class::instance(
                            ctx.clone(),
                            JsTheme {
                                theme: Arc::new(theme),
                                live: false,
                            },
                        )?;
                        Ok(instance.into_value())
                    }
                    None => Ok(Value::new_undefined(ctx.clone())),
                }
            })
        }

        /// `setTheme(nameOrTheme)`：返回 `{ success, error? }`。
        #[qjs(rename = "setTheme")]
        fn set_theme<'js>(&self, ctx: Ctx<'js>, value: Value<'js>) -> EngineResult<Value<'js>> {
            with_active_ctx(ctx.clone(), || {
                let Some(ui) = self.ui() else {
                    return theme_result_to_js(
                        &ctx,
                        &kiana_ext_api::ui::ThemeResult {
                            success: false,
                            error: Some(crate::runner::noop_ui::UI_NOT_AVAILABLE.to_owned()),
                        },
                    );
                };
                // 参数是名字或 Theme 实例：实例先按 name 在上游注册表里找回（`setThemeByName` 语义），
                // 无名主题只能直接安装实例（`setThemeInstance`）。
                let target =
                    if let Some(name) = value.as_string().and_then(|text| text.to_string().ok()) {
                        ThemeOrName::Name(name)
                    } else if let Ok(class) = Class::<JsTheme>::from_value(&value) {
                        let theme = class.borrow().theme_arc();
                        let name = theme.name().map(str::to_owned);
                        match name.and_then(|name| ui.get_theme(&name)) {
                            Some(owned) => ThemeOrName::Theme(owned),
                            None => {
                                // 无名主题：只能直接安装实例（与 TS 的 `setThemeInstance` 等价）。
                                kiana_tui::theme::theme::set_theme_instance(Arc::clone(&theme));
                                let result = kiana_ext_api::ui::ThemeResult {
                                    success: true,
                                    error: None,
                                };
                                let _ = register_theme_symbols(&ctx);
                                return theme_result_to_js(&ctx, &result);
                            }
                        }
                    } else {
                        let result = kiana_ext_api::ui::ThemeResult {
                            success: false,
                            error: Some("UI not available".to_owned()),
                        };
                        return theme_result_to_js(&ctx, &result);
                    };
                let result = ui.set_theme(target);
                if result.success {
                    let _ = register_theme_symbols(&ctx);
                }
                theme_result_to_js(&ctx, &result)
            })
        }
    }
}
