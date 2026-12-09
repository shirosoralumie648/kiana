use std::rc::Rc;
#[cfg(feature = "tui")]
use std::sync::Arc;

#[cfg(feature = "tui")]
use kiana_tui::tui::Component;
#[cfg(feature = "tui")]
use rquickjs::function::Opt;
#[cfg(feature = "tui")]
use rquickjs::{Array, Exception};
use rquickjs::{Class, Ctx, Function, Object, Value};

use crate::engine::{EngineResult, JsEngine};
use crate::runner::noop_ui::is_no_op_ui_context;

use super::HOST_KIND;
use super::adapter::JsEngineSlot;
#[cfg(feature = "tui")]
use super::adapter::{JsComponent, store_ref};
#[cfg(feature = "tui")]
use super::bordered_loader::JsBorderedLoader;
use super::bridge::JsUiBridge;
use super::dialogs::link_signal;
#[cfg(feature = "tui")]
use super::editor::JsEditor;
#[cfg(feature = "tui")]
use super::footer::{JsFooterData, JsFooterStatuses};
#[cfg(feature = "tui")]
use super::host::autocomplete_host_kind;
use super::host::ui_host_kind;
#[cfg(feature = "tui")]
use super::input::JsInput;
#[cfg(feature = "tui")]
use super::keybindings::JsKeybindings;
#[cfg(feature = "tui")]
use super::loaders::{JsCancellableLoader, JsLoader};
#[cfg(feature = "tui")]
use super::overlay::JsOverlayHandle;
#[cfg(feature = "tui")]
use super::primitives::{JsBox, JsDynamicBorder, JsSpacer, JsText, JsTruncatedText};
#[cfg(feature = "tui")]
use super::rich_text::{JsImage, JsMarkdown};
#[cfg(feature = "tui")]
use super::scroll_view::JsScrollView;
#[cfg(feature = "tui")]
use super::select_list::JsSelectList;
#[cfg(feature = "tui")]
use super::settings_list::JsSettingsList;
#[cfg(feature = "tui")]
use super::terminal::JsTerminal;
#[cfg(feature = "tui")]
use super::theme::{JsTheme, live_theme_value, register_theme_symbols};
#[cfg(feature = "tui")]
use super::tui::JsTui;
#[cfg(feature = "tui")]
use super::values::lines_to_js;
#[cfg(feature = "tui")]
use super::{AUTOCOMPLETE_HOST_KIND, render_fake_cursor};

// ===========================================================================
// 安装
// ===========================================================================

/// `js/ui/tui.js`：`@earendil-works/kiana-tui` 的运行期面（组合类 + 原生类的 JS 包装）。
#[cfg(feature = "tui")]
const TUI_JS: &str = include_str!("../../js/ui/tui.js");
/// `js/ui/ui.js`：`ctx.ui` 的 JS 桥。
const UI_JS: &str = include_str!("../../js/ui/ui.js");

pub(crate) fn key_value<'js>(ctx: &Ctx<'js>) -> EngineResult<Object<'js>> {
    ctx.eval(include_str!("../../js/ui/key.js"))
}

/// 登记引擎（工厂闭包按线程查回引擎）。返回内部 id。
///
/// 同一线程可以登记多个引擎；`JsEngineSlot::current` 取**最后登记**的一个。重复登记同一
/// 引擎无副作用，并返回它当前的位置（1 起算，随登记表变化）。调用方要保证「当前」是正在
/// 使用的引擎：销毁旧代后再登记新代，或在销毁时 [`detach`]。
pub fn attach(engine: &Rc<JsEngine>) -> u64 {
    JsEngineSlot::attach(engine)
}

/// 注销引擎。
///
/// 只从线程登记表移除；之后 `JsEngineSlot::current` 回退到更早登记的引擎（没有则 `None`），
/// 已经创建的对象不受影响。重复注销无副作用。
pub fn detach(engine: &Rc<JsEngine>) {
    JsEngineSlot::detach(engine);
}

/// 安装 UI 适配层（设计文档 §9.2：prelude、node globals、context 之后）。
///
/// 顺序不能交换：
///
/// 1. 重建 `__kiana_refs`/`__kiana_theme_cache`（旧引用 id 立即失效）；
/// 2. 把 22 个原生类定义到 `__kiana_tui_native`，再补文本/键位/模糊匹配工具函数；
/// 3. 定义 `__kiana_ui_native`（`ExtensionUI`、`linkSignal`、`storeRef`、`isNoopUi`）；
/// 4. 求值 `js/ui/tui.js` 与 `js/ui/ui.js`——两份脚本分别要求上面的 native 对象和
///    `__kiana`（prelude 已安装）存在，否则在求值期抛错；
/// 5. 登记两个主题 symbol，最后安装 loader 的主题/组件桥。
///
/// 「幂等」只指可以重复执行：重复调用会重跑 1–5，而第 1 步会让**旧组件保存的引用 id 全部
/// 失效**（`load_ref` 返回 `undefined`）。因此宿主只在引擎创建后调用一次；已有组件存活时
/// 不要重新安装。
pub fn install(engine: &JsEngine) -> EngineResult<()> {
    prepare_install(engine)?;
    #[cfg(feature = "tui")]
    install_loader_bridges();
    Ok(())
}

pub(crate) fn prepare_install(engine: &JsEngine) -> EngineResult<()> {
    engine.register_host_kind(HOST_KIND, ui_host_kind);
    #[cfg(feature = "tui")]
    engine.register_host_kind(AUTOCOMPLETE_HOST_KIND, autocomplete_host_kind);
    engine.with_js(|ctx| -> EngineResult<()> {
        // 1. 引用表/主题缓存整体换新：之后的 id 与之前的命名空间互不相干。
        ctx.globals()
            .set("__kiana_refs", Object::new(ctx.clone())?)?;
        #[cfg(feature = "tui")]
        install_tui(&ctx)?;

        // 3. `ctx.ui` 的原生落点与三个互操作原语。
        let ui_native = Object::new(ctx.clone())?;
        Class::<JsUiBridge>::define(&ui_native)?;
        ui_native.set(
            "linkSignal",
            Function::new(ctx.clone(), |signal: Value<'_>| -> EngineResult<f64> {
                let signal_ctx = signal.ctx().clone();
                link_signal(&signal_ctx, signal).map(|id| id as f64)
            })?,
        )?;
        // `js/ui/ui.js` 用这两个原语：把 JS 值存成引用 id（`custom` 的工厂/动态 overlay
        // 选项/`onHandle`），以及判断句柄是否为 no-op（是则返回 undefined，交给 context.js
        // 的 `noopUi`）。
        #[cfg(feature = "tui")]
        ui_native.set(
            "storeRef",
            Function::new(ctx.clone(), |value: Value<'_>| -> EngineResult<f64> {
                let value_ctx = value.ctx().clone();
                store_ref(&value_ctx, value).map(|id| id as f64)
            })?,
        )?;
        ui_native.set(
            "isNoopUi",
            Function::new(ctx.clone(), |handle: f64| -> bool {
                if !handle.is_finite() || handle < 0.0 {
                    return true;
                }
                match crate::runner::context::resolve_ui_context(handle as u64) {
                    Some(ui) => is_no_op_ui_context(&ui),
                    None => true,
                }
            })?,
        )?;
        ui_native.set("hasTui", cfg!(feature = "tui"))?;
        ctx.globals().set("__kiana_ui_native", ui_native)?;
        Ok(())
    })?;

    // 4. 两份 JS 依赖上一步的 native 对象：tui.js 读 `__kiana_tui_native`，ui.js 还要求
    //    prelude 的 `__kiana`（`__kiana.promise`）。求值顺序即依赖顺序。
    #[cfg(feature = "tui")]
    engine.eval_script::<()>(TUI_JS, "<kiana_tui>")?;
    engine.eval_script::<()>(UI_JS, "<kiana_ui>")?;
    // 5. 主题 symbol 指向 live 实例；loader 桥让扩展渲染器拿到同一个主题与组件包装。
    #[cfg(feature = "tui")]
    engine.with_js(|ctx| register_theme_symbols(&ctx))?;
    Ok(())
}

#[cfg(feature = "tui")]
fn install_tui(ctx: &Ctx<'_>) -> EngineResult<()> {
    ctx.globals()
        .set("__kiana_theme_cache", Object::new(ctx.clone())?)?;

    // 2. 原生类与文本工具：`js/ui/tui.js` 在求值时按名字读取这个对象。
    let native = Object::new(ctx.clone())?;
    Class::<JsText>::define(&native)?;
    Class::<JsBox>::define(&native)?;
    Class::<JsSpacer>::define(&native)?;
    Class::<JsTruncatedText>::define(&native)?;
    Class::<JsDynamicBorder>::define(&native)?;
    Class::<JsLoader>::define(&native)?;
    Class::<JsCancellableLoader>::define(&native)?;
    Class::<JsBorderedLoader>::define(&native)?;
    Class::<JsInput>::define(&native)?;
    Class::<JsSelectList>::define(&native)?;
    Class::<JsSettingsList>::define(&native)?;
    Class::<JsMarkdown>::define(&native)?;
    Class::<JsImage>::define(&native)?;
    Class::<JsScrollView>::define(&native)?;
    Class::<JsEditor>::define(&native)?;
    Class::<JsTheme>::define(&native)?;
    Class::<JsTui>::define(&native)?;
    Class::<JsTerminal>::define(&native)?;
    Class::<JsKeybindings>::define(&native)?;
    Class::<JsFooterData>::define(&native)?;
    Class::<JsFooterStatuses>::define(&native)?;
    Class::<JsOverlayHandle>::define(&native)?;
    install_native_functions(ctx, &native)?;
    native.set("Key", key_value(ctx)?)?;
    ctx.globals().set("__kiana_tui_native", native)?;

    Ok(())
}

/// 把 UI 单元的两个 JS 物化桥安装到 loader（`loader/mod.rs` 的钩子表：`ui` 安装方）。
///
/// - [`crate::loader::set_theme_bridge`]：渲染器第三参 `theme`。TS 传的是
///   `modes/interactive/theme/theme.ts` 的模块级 `Proxy`（读 `globalThis[Symbol.for(…)]`），
///   不是某次调用时的主题快照；[`live_theme_value`] 正是这个对象（`ctx.ui.theme` /
///   `getTheme` 之外的所有路径共享同一实例，`setTheme` 后旧引用仍然生效）。
/// - [`crate::loader::set_component_bridge`]：渲染器返回值 → TUI 组件。TS 直接把返回的
///   组件对象交给容器渲染；Rust 用 [`adapter::JsComponent`](super::adapter::JsComponent) 包装（`render`/`handleInput`
///   转发回 JS），生命周期与 TS 的容器成员一致（Drop 只释放引用，不调用 `dispose()`）。
///
/// 未安装时 loader 的渲染器会收到 `undefined` 主题、返回值被丢弃（历史缺口）；[`install`]
/// 总是安装这两个桥。
///
/// 两个槽都是**线程局部**的（`loader` 的 `THEME_BRIDGE`/`COMPONENT_BRIDGE`），后一次安装
/// 覆盖前一次。组件桥在回调时用 `JsEngineSlot::current()` 找引擎，因此同一线程上若登记了
/// 多个引擎，绑定的是最后登记的那个（`attach`/`detach` 的顺序因此有意义）。
#[cfg(feature = "tui")]
pub(crate) fn install_loader_bridges() {
    crate::loader::set_theme_bridge(Some(Arc::new(|ctx, _theme| live_theme_value(ctx))));
    crate::loader::set_component_bridge(Some(Arc::new(|ctx, value| {
        let Some(engine) = JsEngineSlot::current() else {
            return Err(Exception::throw_message(ctx, "UI engine is not attached"));
        };
        let Some(object) = value.as_object() else {
            return Err(Exception::throw_message(
                ctx,
                "renderer did not return a component object",
            ));
        };
        let component = JsComponent::from_object(&engine, object.clone())?;
        Ok(Box::new(component) as Box<dyn Component>)
    })));
}

/// 安装并登记引擎（`Rc` 版本的便捷入口）。
///
/// 等价于 [`attach`] + [`install`]。装配方（`Generation::with_config`）走这一条：工厂闭包
/// 是 `Send + Sync`、不能捕获 `Rc<JsEngine>`，只能在被调用时按线程查回引擎。安装失败时
/// **不会**自动 [`detach`]——登记已经发生，调用方需要自己清理，否则引擎会活在线程槽里。
pub fn install_attached(engine: &Rc<JsEngine>) -> EngineResult<()> {
    JsEngineSlot::attach(engine);
    install(engine)
}

/// 原生函数（文本宽度/键位/fuzzy/光标/行合成）。
///
/// 名称与 `js/ui/tui.js` 的导出面一一对应，改名字会让 `tui.js` 取到 `undefined` 并在首次
/// 调用时抛 `TypeError`（该文件只检查 `__kiana_tui_native` 对象本身存在，不检查成员）。
#[cfg(feature = "tui")]
fn install_native_functions<'js>(ctx: &Ctx<'js>, native: &Object<'js>) -> EngineResult<()> {
    native.set(
        "visibleWidth",
        Function::new(ctx.clone(), |text: String| -> f64 {
            kiana_tui::text::visible_width(&text) as f64
        })?,
    )?;
    native.set(
        "truncateToWidth",
        Function::new(
            ctx.clone(),
            |text: String, max_width: f64, ellipsis: Opt<String>, pad: Opt<bool>| -> String {
                let max_width = if max_width.is_finite() {
                    max_width.max(0.0) as usize
                } else {
                    return text;
                };
                kiana_tui::text::truncate_to_width(
                    &text,
                    max_width,
                    ellipsis.0.as_deref().unwrap_or("..."),
                    pad.0.unwrap_or(false),
                )
            },
        )?,
    )?;
    native.set(
        "wrapTextWithAnsi",
        Function::new(ctx.clone(), wrap_text_with_ansi_native)?,
    )?;
    native.set(
        "sliceByColumn",
        Function::new(
            ctx.clone(),
            |line: String, start: f64, length: f64, strict: Opt<bool>| -> String {
                let to_usize = |value: f64| {
                    if value.is_finite() && value >= 0.0 {
                        value as usize
                    } else {
                        0
                    }
                };
                kiana_tui::text::slice_by_column(
                    &line,
                    to_usize(start),
                    to_usize(length),
                    strict.0.unwrap_or(false),
                )
            },
        )?,
    )?;
    native.set(
        "renderFakeCursor",
        Function::new(ctx.clone(), |text: String| -> String {
            render_fake_cursor(&text)
        })?,
    )?;
    // `compositeTuiLine(baseLine, overlayLine, startCol, overlayWidth, totalWidth)`
    // （`tui.ts:426-468`）：HStack 的水平合成与 overlay 合成共用同一实现。
    native.set(
        "compositeTuiLine",
        Function::new(
            ctx.clone(),
            |base: String,
             overlay: String,
             start_col: f64,
             overlay_width: f64,
             total_width: f64|
             -> String {
                let to_usize = |value: f64| -> usize {
                    if value.is_finite() && value > 0.0 {
                        value as usize
                    } else {
                        0
                    }
                };
                let start = if start_col.is_finite() {
                    start_col as isize
                } else {
                    0
                };
                kiana_tui::tui::composite_tui_line(
                    &base,
                    &overlay,
                    start,
                    to_usize(overlay_width),
                    to_usize(total_width),
                )
            },
        )?,
    )?;
    native.set(
        "matchesKey",
        Function::new(ctx.clone(), |data: String, key: String| -> bool {
            kiana_tui::keys::matches_key(&data, &key)
        })?,
    )?;
    native.set("parseKey", Function::new(ctx.clone(), parse_key_native)?)?;
    native.set(
        "isKeyRelease",
        Function::new(ctx.clone(), |data: String| -> bool {
            kiana_tui::keys::is_key_release(&data)
        })?,
    )?;
    native.set(
        "fuzzyFilter",
        Function::new(ctx.clone(), fuzzy_filter_native)?,
    )?;
    Ok(())
}

/// `wrapTextWithAnsi` 的原生实现（`packages/tui/src/index.ts` 的同名导出）。
#[cfg(feature = "tui")]
fn wrap_text_with_ansi_native<'js>(
    ctx: Ctx<'js>,
    text: String,
    width: f64,
) -> EngineResult<Array<'js>> {
    let width = if width.is_finite() {
        width.max(0.0) as usize
    } else {
        0
    };
    let lines = kiana_tui::text::wrap_text_with_ansi(&text, width);
    lines_to_js(&ctx, lines)
}

/// `parseKey` 的原生实现（`packages/tui/src/keys.ts` 的同名导出）。
#[cfg(feature = "tui")]
fn parse_key_native<'js>(ctx: Ctx<'js>, data: String) -> EngineResult<Value<'js>> {
    match kiana_tui::keys::parse_key(&data) {
        Some(key) => Ok(rquickjs::String::from_str(ctx.clone(), &key)?.into_value()),
        None => Ok(Value::new_undefined(ctx)),
    }
}

/// `fuzzyFilter` 的原生实现（`packages/tui/src/fuzzy.ts` 的同名导出）。
///
/// 查询按空白与 `/` 切成 token，所有 token 都必须模糊匹配同一段文本，得分求和后按升序
/// 稳定排序。`items` 不是数组、`get_text` 不是函数、查询为空时原样返回输入；`get_text`
/// 抛错的那一项被跳过（异常被吞掉）。
#[cfg(feature = "tui")]
fn fuzzy_filter_native<'js>(
    ctx: Ctx<'js>,
    items: Value<'js>,
    query: String,
    get_text: Value<'js>,
) -> EngineResult<Value<'js>> {
    let Some(array) = items.as_array() else {
        return Ok(items);
    };
    let Some(get_text) = get_text.as_function().cloned() else {
        return Ok(items.clone());
    };
    let query = query.trim().to_owned();
    if query.is_empty() {
        return Ok(items.clone());
    }
    let tokens: Vec<String> = query
        .split(|character: char| character.is_whitespace() || character == '/')
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect();
    if tokens.is_empty() {
        return Ok(items.clone());
    }
    // JS `Array.prototype.sort` 是稳定排序；`sort_by` 同样是稳定排序。
    let mut results: Vec<(Value<'js>, f64)> = Vec::new();
    for index in 0..array.len() {
        let item: Value<'js> = array.get(index)?;
        let text: String = match get_text.call((item.clone(),)) {
            Ok(text) => text,
            Err(_) => {
                let _ = ctx.catch();
                continue;
            }
        };
        let mut total = 0.0f64;
        let mut all_match = true;
        for token in &tokens {
            let found = kiana_tui::fuzzy::fuzzy_match(token, &text);
            if found.matches {
                total += found.score;
            } else {
                all_match = false;
                break;
            }
        }
        if all_match {
            results.push((item, total));
        }
    }
    results.sort_by(|left, right| left.1.total_cmp(&right.1));
    let output = Array::new(ctx.clone())?;
    for (index, (value, _)) in results.into_iter().enumerate() {
        output.set(index, value)?;
    }
    Ok(output.into_value())
}
