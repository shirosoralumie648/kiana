use std::cell::RefCell;

use kiana_tui::components::image::{Image, ImageOptions, ImageTheme};
use kiana_tui::components::markdown::{Markdown, MarkdownOptions};
use kiana_tui::tui::Component;
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, JsLifetime, Value};

use crate::engine::EngineResult;

use super::adapter::{opt_bool, opt_number, opt_string, with_active_ctx};
use super::component_themes::{
    markdown_theme_from_object, style_fn_from_ref, transform_fn_from_ref,
};
use super::values::{
    floor_or, lines_to_js, non_negative_floor, object_fn_ref, opt_arg_number, opt_arg_string,
    opt_value,
};

// ===========================================================================
// Markdown
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Markdown`。
///
/// 主题对象按 `MarkdownTheme` 的字段名读取（缺省用 `get_markdown_theme()` 的默认值）；
/// `options.renderLatex` 缺省为 `true`，另外两个选项缺省 `false`。`transform` 回调按
/// `(markdown, width)` 在渲染时调用，失败时返回原文。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Markdown")]
pub struct JsMarkdown {
    #[qjs(skip_trace)]
    inner: RefCell<Markdown>,
}

#[rquickjs::methods]
impl JsMarkdown {
    /// `new Markdown(text, paddingX, paddingY, theme, defaultTextStyle?, options?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        text: Opt<Value<'js>>,
        padding_x: Opt<Value<'js>>,
        padding_y: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        default_text_style: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let text = opt_arg_string(&text).unwrap_or_default();
            let padding_x = opt_arg_number(&ctx, &padding_x)
                .map(non_negative_floor)
                .unwrap_or(0);
            let padding_y = opt_arg_number(&ctx, &padding_y)
                .map(non_negative_floor)
                .unwrap_or(0);
            let theme_object = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned();
            let theme = markdown_theme_from_object(&ctx, theme_object.as_ref())?;
            let mut markdown = Markdown::new(text, padding_x, padding_y, theme);
            if let Some(style_object) = opt_value(&default_text_style)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                let mut style = kiana_tui::components::markdown::DefaultTextStyle::default();
                if let Some(reference) = object_fn_ref(&ctx, &style_object, "color")? {
                    style.color = Some(style_fn_from_ref(reference));
                }
                if let Some(reference) = object_fn_ref(&ctx, &style_object, "bgColor")? {
                    style.bg_color = Some(style_fn_from_ref(reference));
                }
                style.bold = opt_bool(&style_object, "bold")?.unwrap_or(false);
                style.italic = opt_bool(&style_object, "italic")?.unwrap_or(false);
                style.strikethrough = opt_bool(&style_object, "strikethrough")?.unwrap_or(false);
                style.underline = opt_bool(&style_object, "underline")?.unwrap_or(false);
                markdown = markdown.with_default_text_style(style);
            }
            if let Some(options_object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                let mut markdown_options = MarkdownOptions {
                    preserve_ordered_list_markers: opt_bool(
                        &options_object,
                        "preserveOrderedListMarkers",
                    )?
                    .unwrap_or(false),
                    preserve_backslash_escapes: opt_bool(
                        &options_object,
                        "preserveBackslashEscapes",
                    )?
                    .unwrap_or(false),
                    render_latex: opt_bool(&options_object, "renderLatex")?.unwrap_or(true),
                    ..MarkdownOptions::default()
                };
                // `transform?: (markdown, availableWidth) => string`（`markdown.ts:248`）。
                if let Some(reference) = object_fn_ref(&ctx, &options_object, "transform")? {
                    markdown_options.transform = Some(transform_fn_from_ref(reference));
                }
                markdown = markdown.with_options(markdown_options);
            }
            Ok(JsMarkdown {
                inner: RefCell::new(markdown),
            })
        })
    }

    /// `setText(text)`。
    #[qjs(rename = "setText")]
    fn set_text(&self, text: String) {
        self.inner.borrow_mut().set_text(text);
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
// Image
// ===========================================================================

/// `@earendil-works/kiana-tui` 的 `Image`。
///
/// `options` 只读取 `maxWidthCells`/`maxHeightCells`/`filename`/`imageId`（`imageId` 取
/// 非负有限值后截断为 `u64`）；`dimensions` 对象缺失时由 `Image` 自己决定尺寸，提供时
/// `widthPx`/`heightPx` 分别缺省 800/600。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Image")]
pub struct JsImage {
    #[qjs(skip_trace)]
    inner: RefCell<Image>,
}

#[rquickjs::methods]
impl JsImage {
    /// `new Image(base64Data, mimeType, theme, options = {}, dimensions?)`。
    #[qjs(constructor)]
    fn new<'js>(
        ctx: Ctx<'js>,
        base64_data: Opt<Value<'js>>,
        mime_type: Opt<Value<'js>>,
        theme: Opt<Value<'js>>,
        options: Opt<Value<'js>>,
        dimensions: Opt<Value<'js>>,
    ) -> EngineResult<Self> {
        with_active_ctx(ctx.clone(), || {
            let base64_data = opt_arg_string(&base64_data).unwrap_or_default();
            let mime_type = opt_arg_string(&mime_type).unwrap_or_default();
            let mut image_theme = ImageTheme::plain();
            if let Some(theme_object) = opt_value(&theme)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
                && let Some(reference) = object_fn_ref(&ctx, &theme_object, "fallbackColor")?
            {
                image_theme.fallback_color = style_fn_from_ref(reference);
            }
            let mut image_options = ImageOptions::default();
            if let Some(options_object) = opt_value(&options)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
            {
                image_options.max_width_cells = opt_number(&options_object, "maxWidthCells")?;
                image_options.max_height_cells = opt_number(&options_object, "maxHeightCells")?;
                image_options.filename = opt_string(&options_object, "filename")?;
                image_options.image_id = opt_number(&options_object, "imageId")?
                    .filter(|value| value.is_finite())
                    .map(|value| value.max(0.0) as u64);
            }
            let parsed_dimensions = opt_value(&dimensions)
                .as_ref()
                .and_then(|value| value.as_object())
                .cloned()
                .map(|object| -> EngineResult<kiana_tui::ImageDimensions> {
                    Ok(kiana_tui::ImageDimensions {
                        width_px: opt_number(&object, "widthPx")?.unwrap_or(800.0),
                        height_px: opt_number(&object, "heightPx")?.unwrap_or(600.0),
                    })
                })
                .transpose()?;
            Ok(JsImage {
                inner: RefCell::new(Image::new(
                    base64_data,
                    mime_type,
                    image_theme,
                    image_options,
                    parsed_dimensions,
                )),
            })
        })
    }

    /// `getImageId()`。
    #[qjs(rename = "getImageId")]
    fn get_image_id<'js>(&self, ctx: Ctx<'js>) -> Value<'js> {
        with_active_ctx(ctx.clone(), || match self.inner.borrow().get_image_id() {
            Some(id) => Value::new_number(ctx, id as f64),
            None => Value::new_undefined(ctx),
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
