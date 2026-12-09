use std::sync::Arc;

use kiana_tui::components::editor::EditorTheme;
use kiana_tui::components::markdown::MarkdownTheme;
use kiana_tui::components::select_list::SelectListTheme;
use kiana_tui::components::settings_list::SettingsListTheme;
use kiana_tui::components::text_component::StyleFn;
use rquickjs::{Ctx, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{
    JsArg, JsEngineSlot, call_ref, js_string, opt_string, strings_from_array, with_engine_js,
};
use super::values::object_fn_ref;

/// 引用 id → `Fn(&str) -> String`（主题样式函数、边框颜色等）。
///
/// 回调可能在任意 Rust 渲染路径里被调用；引擎已销毁或当前线程没有引擎时返回原文。
/// 调用常常发生在「JS 调原生 render」的重入路径里（`Box::render` 等）：那时事务已存在，
/// `with_engine_js` 复用当前 `Ctx`；直接 `with_js` 会因 runtime 已借用而失败。回调抛错或
/// 返回值不是字符串时同样退回原文。
pub(super) fn style_fn_from_ref(reference: u64) -> StyleFn {
    Arc::new(move |text: &str| {
        let Some(engine) = JsEngineSlot::current() else {
            return text.to_owned();
        };
        let text_owned = text.to_owned();
        with_engine_js(&engine, |ctx| -> Option<String> {
            let value: Option<rquickjs::String> =
                call_ref(&ctx, reference, None, &[JsArg::String(text_owned.clone())]).ok();
            value.and_then(|text| text.to_string().ok())
        })
        .unwrap_or_else(|| text.to_owned())
    })
}

/// 引用 id → `Fn(&str) -> String`（`Send + Sync` 形式，`ScrollViewOptions` 用）。
///
/// 与 [`style_fn_from_ref`] 的降级规则相同，只是 `ScrollViewOptions` 的字段要求闭包
/// `Send + Sync`（实际调用仍在创建它的 UI 线程上）。
pub(super) fn send_style_fn_from_ref(reference: u64) -> Arc<dyn Fn(&str) -> String + Send + Sync> {
    Arc::new(move |text: &str| {
        let Some(engine) = JsEngineSlot::current() else {
            return text.to_owned();
        };
        let text_owned = text.to_owned();
        with_engine_js(&engine, |ctx| -> Option<String> {
            let value: Option<rquickjs::String> =
                call_ref(&ctx, reference, None, &[JsArg::String(text_owned.clone())]).ok();
            value.and_then(|text| text.to_string().ok())
        })
        .unwrap_or_else(|| text.to_owned())
    })
}

/// `(text, selected) -> String`（`SettingsListTheme` 的 label/value）。
fn setting_text_fn_from_ref(reference: u64) -> kiana_tui::components::settings_list::SettingTextFn {
    Arc::new(move |text: &str, selected: bool| {
        let Some(engine) = JsEngineSlot::current() else {
            return text.to_owned();
        };
        let text_owned = text.to_owned();
        with_engine_js(&engine, |ctx| -> Option<String> {
            let value: Option<rquickjs::String> = call_ref(
                &ctx,
                reference,
                None,
                &[JsArg::String(text_owned.clone()), JsArg::Bool(selected)],
            )
            .ok();
            value.and_then(|text| text.to_string().ok())
        })
        .unwrap_or_else(|| text.to_owned())
    })
}

/// 从 JS 主题对象读取五个样式函数（`SelectListTheme`）。
///
/// 缺失的成员保持 `SelectListTheme::plain()` 的恒等函数；对象里其它字段被忽略。
pub(super) fn select_list_theme_from_object<'js>(
    ctx: &Ctx<'js>,
    object: Option<&Object<'js>>,
) -> EngineResult<SelectListTheme> {
    let Some(object) = object else {
        return Ok(SelectListTheme::plain());
    };
    let identity: StyleFn = Arc::new(|text: &str| text.to_string());
    let mut theme = SelectListTheme::plain();
    if let Some(reference) = object_fn_ref(ctx, object, "selectedPrefix")? {
        theme.selected_prefix = style_fn_from_ref(reference);
    } else {
        theme.selected_prefix = Arc::clone(&identity);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "selectedText")? {
        theme.selected_text = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "description")? {
        theme.description = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "scrollInfo")? {
        theme.scroll_info = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "noMatch")? {
        theme.no_match = style_fn_from_ref(reference);
    }
    Ok(theme)
}

/// 从 JS 主题对象读取 `SettingsListTheme`。
///
/// `label`/`value` 是 `(text, selected) -> string`，`description`/`hint` 是
/// `(text) -> string`；`cursor` 是普通字符串。缺失成员保持 `plain()` 的默认值。
pub(super) fn settings_list_theme_from_object<'js>(
    ctx: &Ctx<'js>,
    object: Option<&Object<'js>>,
) -> EngineResult<SettingsListTheme> {
    let mut theme = SettingsListTheme::plain();
    let Some(object) = object else {
        return Ok(theme);
    };
    if let Some(reference) = object_fn_ref(ctx, object, "label")? {
        theme.label = setting_text_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "value")? {
        theme.value = setting_text_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "description")? {
        theme.description = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "hint")? {
        theme.hint = style_fn_from_ref(reference);
    }
    if let Some(cursor) = opt_string(object, "cursor")? {
        theme.cursor = cursor;
    }
    Ok(theme)
}

/// 从 JS 主题对象读取 `MarkdownTheme`。
///
/// 基线是 `kiana_tui::theme::theme::get_markdown_theme()`，对象里出现的字段逐个覆盖；
/// `highlightCode`/`codeBlockIndent` 是 TS 的可选扩展字段，只在 JS 提供时设置。
pub(super) fn markdown_theme_from_object<'js>(
    ctx: &Ctx<'js>,
    object: Option<&Object<'js>>,
) -> EngineResult<MarkdownTheme> {
    let plain = kiana_tui::theme::theme::get_markdown_theme();
    let Some(object) = object else {
        return Ok(plain);
    };
    let mut theme = plain;
    for (key, slot) in [
        ("heading", 0usize),
        ("link", 1),
        ("linkUrl", 2),
        ("code", 3),
        ("codeBlock", 4),
        ("codeBlockBorder", 5),
        ("quote", 6),
        ("quoteBorder", 7),
        ("hr", 8),
        ("listBullet", 9),
    ] {
        if let Some(reference) = object_fn_ref(ctx, object, key)? {
            let function = style_fn_from_ref(reference);
            match slot {
                0 => theme.heading = function,
                1 => theme.link = function,
                2 => theme.link_url = function,
                3 => theme.code = function,
                4 => theme.code_block = function,
                5 => theme.code_block_border = function,
                6 => theme.quote = function,
                7 => theme.quote_border = function,
                8 => theme.hr = function,
                _ => theme.list_bullet = function,
            }
        }
    }
    if let Some(reference) = object_fn_ref(ctx, object, "bold")? {
        theme.bold = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "italic")? {
        theme.italic = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "strikethrough")? {
        theme.strikethrough = style_fn_from_ref(reference);
    }
    if let Some(reference) = object_fn_ref(ctx, object, "underline")? {
        theme.underline = style_fn_from_ref(reference);
    }
    // `highlightCode?(code, lang?) => string[]`（`markdown.ts:237`）：TS 的 `getMarkdownTheme()`
    // 总是带 cli-highlight 实现（`theme.ts:1049-1059`），扩展把它原样转交给 `Markdown`。
    if let Some(reference) = object_fn_ref(ctx, object, "highlightCode")? {
        theme.highlight_code = Some(highlight_fn_from_ref(reference));
    }
    if let Some(indent) = opt_string(object, "codeBlockIndent")? {
        theme.code_block_indent = Some(indent);
    }
    Ok(theme)
}

/// 引用 id → `TransformFn`（`(markdown, availableWidth) => string`）。
///
/// 回调抛错、返回非字符串或没有引擎时返回原 markdown（渲染不能因为扩展的 transform 失败
/// 而中断）。
pub(super) fn transform_fn_from_ref(
    reference: u64,
) -> kiana_tui::components::markdown::TransformFn {
    Arc::new(move |markdown: &str, available_width: usize| {
        let Some(engine) = JsEngineSlot::current() else {
            return markdown.to_owned();
        };
        let markdown_owned = markdown.to_owned();
        with_engine_js(&engine, |ctx| -> Option<String> {
            let value: Option<Value> = call_ref(
                &ctx,
                reference,
                None,
                &[
                    JsArg::String(markdown_owned.clone()),
                    JsArg::num(available_width as f64),
                ],
            )
            .ok()?;
            let value = value?;
            if !value.is_string() {
                return None;
            }
            js_string(&value).ok()
        })
        .unwrap_or_else(|| markdown.to_owned())
    })
}

/// 引用 id → `HighlightFn`（`(code, lang?) => string[]`）。
///
/// 回调必须返回字符串数组；抛错、返回非数组或没有引擎时退化为按 `\n` 切分的原文。
fn highlight_fn_from_ref(reference: u64) -> kiana_tui::components::markdown::HighlightFn {
    Arc::new(move |code: &str, lang: Option<&str>| {
        let Some(engine) = JsEngineSlot::current() else {
            return code.split('\n').map(str::to_owned).collect();
        };
        let code_owned = code.to_owned();
        let lang_owned = lang.map(str::to_owned);
        with_engine_js(&engine, |ctx| -> Option<Vec<String>> {
            let lang_arg = match &lang_owned {
                Some(lang) => JsArg::String(lang.clone()),
                None => JsArg::Undefined,
            };
            let value: Option<Value> = call_ref(
                &ctx,
                reference,
                None,
                &[JsArg::String(code_owned.clone()), lang_arg],
            )
            .ok()?;
            let value = value?;
            let array = value.as_array()?;
            strings_from_array(array).ok()
        })
        .unwrap_or_else(|| code.split('\n').map(str::to_owned).collect())
    })
}

/// 从 JS 主题对象读取 `EditorTheme`（`borderColor` + `selectList`）。
///
/// 返回的第二个值是 `borderColor` 的引用 id：`JsEditor` 要把它暴露成 JS 的
/// `borderColor` 属性，并在渲染期经 `dispatch_border` 使用；没有该函数时为 `None`
/// （调用方会换成恒等函数）。
pub(super) fn editor_theme_from_object<'js>(
    ctx: &Ctx<'js>,
    object: Option<&Object<'js>>,
) -> EngineResult<(EditorTheme, Option<u64>)> {
    let mut theme = EditorTheme::plain();
    let mut border_reference = None;
    let Some(object) = object else {
        return Ok((theme, border_reference));
    };
    if let Some(reference) = object_fn_ref(ctx, object, "borderColor")? {
        theme.border_color = Arc::new(move |text: &str| {
            let Some(engine) = JsEngineSlot::current() else {
                return text.to_owned();
            };
            let text_owned = text.to_owned();
            with_engine_js(&engine, |ctx| -> Option<String> {
                let value: Option<rquickjs::String> =
                    call_ref(&ctx, reference, None, &[JsArg::String(text_owned.clone())]).ok();
                value.and_then(|text| text.to_string().ok())
            })
            .unwrap_or_else(|| text.to_owned())
        });
        border_reference = Some(reference);
    }
    let select_list: Option<Object<'js>> = object.get("selectList")?;
    theme.select_list = select_list_theme_from_object(ctx, select_list.as_ref())?;
    Ok((theme, border_reference))
}
