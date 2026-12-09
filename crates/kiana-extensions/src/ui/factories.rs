use std::rc::Rc;
use std::sync::Arc;

use kiana_config::keybindings::KeybindingsManager;
use kiana_ext_api::ui::{EditorFactory, FooterFactory, HeaderFactory, WidgetFactory};
use kiana_tui::components::editor::EditorTheme;
use kiana_tui::components::select_list::SelectListTheme;
use kiana_tui::editor_component::EditorComponent;
use kiana_tui::theme::theme::Theme;
use kiana_tui::tui::Component;
use rquickjs::{Class, Ctx, Function, Object, Value};

use crate::engine::{EngineResult, JsEngine};

use super::adapter::{self, JsEditorComponent, JsEngineSlot, store_ref, with_engine_js};
use super::footer::JsFooterData;
use super::keybindings::JsKeybindings;
use super::theme::live_theme_value;
use super::tui::JsTui;

// ===========================================================================
// 工厂桥
// ===========================================================================

/// 工厂参数里的 `&Theme` → JS **live** 主题实例。
///
/// TS 的 widget/footer/header/custom/editor 工厂收到的 `theme` 是模块 `Proxy`
/// （`interactive-mode.ts` 传的是导入的 `theme`），缓存引用必须跟随全局主题切换；
/// 参数本身只是宿主当前主题的借用，不携带身份，因此统一返回 [`live_theme_value`]。
pub(super) fn theme_value_from_ref<'js>(
    ctx: &Ctx<'js>,
    _theme: &Theme,
) -> EngineResult<Value<'js>> {
    live_theme_value(ctx)
}

/// 默认的空组件（工厂失败时的兜底）。
pub(super) struct EmptyComponent;

impl Component for EmptyComponent {
    fn render(&mut self, _width: usize) -> Vec<String> {
        Vec::new()
    }

    fn handles_input(&self) -> bool {
        false
    }
}

/// 默认的空编辑器组件。
struct EmptyEditorComponent;

impl Component for EmptyEditorComponent {
    fn render(&mut self, _width: usize) -> Vec<String> {
        Vec::new()
    }

    fn handles_input(&self) -> bool {
        false
    }
}

impl EditorComponent for EmptyEditorComponent {
    fn get_text(&self) -> String {
        String::new()
    }

    fn set_text(&mut self, _text: &str) {}
}

/// 把 Rust 样式函数包装成 JS 函数。
fn style_fn_to_js<'js>(
    ctx: &Ctx<'js>,
    function: Arc<dyn Fn(&str) -> String + Send + Sync>,
) -> EngineResult<Function<'js>> {
    Function::new(ctx.clone(), move |text: String| -> String {
        function(&text)
    })
}

/// `SelectListTheme` → JS 对象。
fn select_list_theme_to_js<'js>(
    ctx: &Ctx<'js>,
    theme: &SelectListTheme,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set(
        "selectedPrefix",
        style_fn_to_js(ctx, Arc::clone(&theme.selected_prefix))?,
    )?;
    object.set(
        "selectedText",
        style_fn_to_js(ctx, Arc::clone(&theme.selected_text))?,
    )?;
    object.set(
        "description",
        style_fn_to_js(ctx, Arc::clone(&theme.description))?,
    )?;
    object.set(
        "scrollInfo",
        style_fn_to_js(ctx, Arc::clone(&theme.scroll_info))?,
    )?;
    object.set("noMatch", style_fn_to_js(ctx, Arc::clone(&theme.no_match))?)?;
    Ok(object.into_value())
}

/// `EditorTheme` → JS 对象（`borderColor` + `selectList`）。
fn editor_theme_to_js<'js>(ctx: &Ctx<'js>, theme: &EditorTheme) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    let border = Arc::clone(&theme.border_color);
    object.set(
        "borderColor",
        Function::new(ctx.clone(), move |text: String| -> String { border(&text) })?,
    )?;
    object.set(
        "selectList",
        select_list_theme_to_js(ctx, &theme.select_list)?,
    )?;
    Ok(object.into_value())
}

/// 组件 JS 值 → [`OwnedJsComponent`]。
///
/// widget/footer/header 工厂返回的组件由宿主所有者管理：TS 在替换/清除时显式
/// `dispose?.()`（`interactive-mode.ts:2406-2458、2530、2559`），所以包装成 Drop 时
/// 调用 `dispose()` 的所有者组件（普通容器成员用 [`adapter::JsComponent`]）。
fn js_component_from_value<'js>(
    engine: &Rc<JsEngine>,
    _ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Option<Box<dyn Component>> {
    let object = value.as_object()?;
    let component = adapter::OwnedJsComponent::from_object(engine, object.clone()).ok()?;
    Some(Box::new(component))
}

/// `setWidget(key, factory)` 的工厂桥。
pub(super) fn widget_factory_from_ref(reference: u64) -> WidgetFactory {
    Arc::new(
        move |tui: Arc<kiana_tui::tui::ExtensionTui>, theme: &Theme| -> Box<dyn Component> {
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(EmptyComponent);
            };
            with_engine_js(&engine, |ctx| -> Option<Box<dyn Component>> {
                let tui_value = Class::instance(ctx.clone(), JsTui::from_tui(tui.clone()))
                    .ok()?
                    .into_value();
                let theme_value = theme_value_from_ref(&ctx, theme).ok()?;
                let result = adapter::call_ref_with_values(
                    &ctx,
                    reference,
                    None,
                    vec![tui_value, theme_value],
                )
                .ok()?;
                js_component_from_value(&engine, &ctx, &result)
            })
            .unwrap_or_else(|| Box::new(EmptyComponent))
        },
    )
}

/// `setFooter(factory)` 的工厂桥。
pub(super) fn footer_factory_from_ref(reference: u64) -> FooterFactory {
    Arc::new(
        move |tui: Arc<kiana_tui::tui::ExtensionTui>,
              theme: &Theme,
              footer_data: Arc<dyn kiana_ext_api::ui::ReadonlyFooterDataProvider>|
              -> Box<dyn Component> {
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(EmptyComponent);
            };
            with_engine_js(&engine, |ctx| -> Option<Box<dyn Component>> {
                let tui_value = Class::instance(ctx.clone(), JsTui::from_tui(tui.clone()))
                    .ok()?
                    .into_value();
                let theme_value = theme_value_from_ref(&ctx, theme).ok()?;
                let footer_value = Class::instance(
                    ctx.clone(),
                    JsFooterData::from_provider(footer_data.clone()),
                )
                .ok()?
                .into_value();
                let result = adapter::call_ref_with_values(
                    &ctx,
                    reference,
                    None,
                    vec![tui_value, theme_value, footer_value],
                )
                .ok()?;
                js_component_from_value(&engine, &ctx, &result)
            })
            .unwrap_or_else(|| Box::new(EmptyComponent))
        },
    )
}

/// `setHeader(factory)` 的工厂桥。
pub(super) fn header_factory_from_ref(reference: u64) -> HeaderFactory {
    Arc::new(
        move |tui: Arc<kiana_tui::tui::ExtensionTui>, theme: &Theme| -> Box<dyn Component> {
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(EmptyComponent);
            };
            with_engine_js(&engine, |ctx| -> Option<Box<dyn Component>> {
                let tui_value = Class::instance(ctx.clone(), JsTui::from_tui(tui.clone()))
                    .ok()?
                    .into_value();
                let theme_value = theme_value_from_ref(&ctx, theme).ok()?;
                let result = adapter::call_ref_with_values(
                    &ctx,
                    reference,
                    None,
                    vec![tui_value, theme_value],
                )
                .ok()?;
                js_component_from_value(&engine, &ctx, &result)
            })
            .unwrap_or_else(|| Box::new(EmptyComponent))
        },
    )
}

/// `setEditorComponent(factory)` 的工厂桥。
///
/// 工厂收到的第三个参数是 `KeybindingsManager`；返回值必须是对象（包装成
/// `JsEditorComponent`），否则/引擎不可用时退回 `EmptyEditorComponent`（空文本、不渲染）。
pub(super) fn editor_factory_from_ref(reference: u64) -> EditorFactory {
    Arc::new(
        move |tui: Arc<kiana_tui::tui::ExtensionTui>,
              theme: &EditorTheme,
              keybindings: Arc<KeybindingsManager>|
              -> Box<dyn EditorComponent> {
            let Some(engine) = JsEngineSlot::current() else {
                return Box::new(EmptyEditorComponent);
            };
            with_engine_js(&engine, |ctx| -> Option<Box<dyn EditorComponent>> {
                let tui_value = Class::instance(ctx.clone(), JsTui::from_tui(tui.clone()))
                    .ok()?
                    .into_value();
                let theme_value = editor_theme_to_js(&ctx, theme).ok()?;
                let keybindings_value = Class::instance(
                    ctx.clone(),
                    JsKeybindings::from_manager(keybindings.clone()),
                )
                .ok()?
                .into_value();
                let result = adapter::call_ref_with_values(
                    &ctx,
                    reference,
                    None,
                    vec![tui_value, theme_value, keybindings_value],
                )
                .ok()?;
                let object = result.as_object()?;
                let component_reference = store_ref(&ctx, object.clone().into_value()).ok()?;
                Some(
                    Box::new(JsEditorComponent::from_ref(&engine, component_reference))
                        as Box<dyn EditorComponent>,
                )
            })
            .unwrap_or_else(|| Box::new(EmptyEditorComponent))
        },
    )
}
