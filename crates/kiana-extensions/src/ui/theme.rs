use std::sync::Arc;

use kiana_tui::theme::theme::{Theme, ThemeBgValue, ThemeFg, ThemeStyle};
use kiana_tui::theme::{ThemeBg, ThemeColor};
use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, Exception, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{json_to_value, opt_bool, value_to_json, with_active_ctx};

/// 主题的原生实例（`ctx.ui.theme` / `getTheme` / symbol 全局）。
///
/// 构造期不安装任何 JS 可见字段（§5.3）；全部成员是原型上的方法。
///
/// **两种实例**（`theme.ts:648-663`）：
/// - `live = true`：`ctx.ui.theme`、工厂收到的主题、全局 symbol。TS 里它们是模块 `Proxy`，
///   每次属性读取都转发到 `globalThis[Symbol.for(…)]`，因此**缓存引用**在 `setTheme`
///   之后仍然有效；这里每个方法都读 [`current_global_theme`]。
/// - `live = false`：`getTheme(name)` 的返回值（TS 返回真实 `Theme` 实例），保持快照语义。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Theme")]
pub struct JsTheme {
    #[qjs(skip_trace)]
    pub(super) theme: Arc<Theme>,
    #[qjs(skip_trace)]
    pub(super) live: bool,
}

impl JsTheme {
    /// 本次调用读取的主题（live 实例跟随全局切换）。
    pub(super) fn theme_arc(&self) -> Arc<Theme> {
        if self.live {
            current_global_theme()
        } else {
            Arc::clone(&self.theme)
        }
    }
}

#[rquickjs::methods]
impl JsTheme {
    /// `fg(color, text)`：前景 token 着色。
    #[qjs(rename = "fg")]
    fn fg(&self, ctx: Ctx<'_>, color: String, text: String) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let Some(token) = ThemeColor::from_str(&color) else {
                return Err(Exception::throw_message(
                    &ctx,
                    &format!("Unknown theme color: {color}"),
                ));
            };
            Ok(self.theme_arc().fg(token, &text))
        })
    }

    /// `bg(color, text)`：背景 token 着色。
    #[qjs(rename = "bg")]
    fn bg(&self, ctx: Ctx<'_>, color: String, text: String) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let Some(token) = ThemeBg::from_str(&color) else {
                return Err(Exception::throw_message(
                    &ctx,
                    &format!("Unknown theme color: {color}"),
                ));
            };
            Ok(self.theme_arc().bg(token, &text))
        })
    }

    /// `getFgAnsi(color)`：前景 token 的转义序列。
    #[qjs(rename = "getFgAnsi")]
    fn get_fg_ansi(&self, ctx: Ctx<'_>, color: String) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let Some(token) = ThemeColor::from_str(&color) else {
                return Err(Exception::throw_message(
                    &ctx,
                    &format!("Unknown theme color: {color}"),
                ));
            };
            Ok(self.theme_arc().get_fg_ansi(token))
        })
    }

    /// `getBgAnsi(color)`：背景 token 的转义序列。
    #[qjs(rename = "getBgAnsi")]
    fn get_bg_ansi(&self, ctx: Ctx<'_>, color: String) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let Some(token) = ThemeBg::from_str(&color) else {
                return Err(Exception::throw_message(
                    &ctx,
                    &format!("Unknown theme color: {color}"),
                ));
            };
            Ok(self.theme_arc().get_bg_ansi(token))
        })
    }

    /// `getColorMode()`：`"truecolor"` / `"256color"`。
    #[qjs(rename = "getColorMode")]
    fn get_color_mode(&self) -> &'static str {
        match self.theme_arc().get_color_mode() {
            kiana_tui::TerminalColorMode::Truecolor => "truecolor",
            kiana_tui::TerminalColorMode::Palette256 => "256color",
        }
    }

    /// `bold(text)`。
    #[qjs(rename = "bold")]
    fn bold(&self, text: String) -> String {
        self.theme_arc().bold(&text)
    }

    /// `italic(text)`。
    #[qjs(rename = "italic")]
    fn italic(&self, text: String) -> String {
        self.theme_arc().italic(&text)
    }

    /// `underline(text)`。
    #[qjs(rename = "underline")]
    fn underline(&self, text: String) -> String {
        self.theme_arc().underline(&text)
    }

    /// `inverse(text)`。
    #[qjs(rename = "inverse")]
    fn inverse(&self, text: String) -> String {
        self.theme_arc().inverse(&text)
    }

    /// `strikethrough(text)`。
    #[qjs(rename = "strikethrough")]
    fn strikethrough(&self, text: String) -> String {
        self.theme_arc().strikethrough(&text)
    }

    /// `getThinkingBorderColor(level)`：返回一个着色函数。
    #[qjs(rename = "getThinkingBorderColor")]
    fn get_thinking_border_color<'js>(
        &self,
        ctx: Ctx<'js>,
        level: String,
    ) -> EngineResult<Function<'js>> {
        with_active_ctx(ctx.clone(), || {
            let color = self.theme_arc().get_thinking_border_color(&level);
            Function::new(ctx, move |text: String| -> String { color(&text) })
        })
    }

    /// `getBashModeBorderColor()`：返回一个着色函数。
    #[qjs(rename = "getBashModeBorderColor")]
    fn get_bash_mode_border_color<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Function<'js>> {
        with_active_ctx(ctx.clone(), || {
            let color = self.theme_arc().get_bash_mode_border_color();
            Function::new(ctx, move |text: String| -> String { color(&text) })
        })
    }

    /// `style(text, options)`（TS `ThemeStyle`）。
    #[qjs(rename = "style")]
    fn style<'js>(
        &self,
        ctx: Ctx<'js>,
        text: String,
        options: Object<'js>,
    ) -> EngineResult<String> {
        with_active_ctx(ctx.clone(), || {
            let style = theme_style_from_object(&ctx, &options)?;
            self.theme_arc()
                .style(&text, &style)
                .map_err(|error| Exception::throw_message(&ctx, &error.to_string()))
        })
    }

    /// `colors`：全部 token 的具体颜色（`{ kind: "rgb"|"indexed"|"oklch", ... }`）。
    #[qjs(get, rename = "colors")]
    fn colors<'js>(&self, ctx: Ctx<'js>) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let colors = self.theme_arc().colors();
            let object = Object::new(ctx.clone())?;
            for (token, color) in colors.iter() {
                object.set(
                    token.as_str(),
                    json_to_value(&ctx, &serde_json::to_value(color).unwrap_or_default())?,
                )?;
            }
            Ok(object.into_value())
        })
    }

    /// `appearance`：`"dark"` / `"light"`。
    #[qjs(get, rename = "appearance")]
    fn appearance(&self) -> &'static str {
        match self.theme_arc().appearance() {
            kiana_tui::theme::ThemeAppearance::Dark => "dark",
            kiana_tui::theme::ThemeAppearance::Light => "light",
        }
    }

    /// `name`：主题名（内置主题为 `undefined`? TS 里 `name?`）。
    #[qjs(get, rename = "name")]
    fn name<'js>(&self, ctx: Ctx<'js>) -> Value<'js> {
        with_active_ctx(ctx.clone(), || match self.theme_arc().name() {
            Some(name) => rquickjs::String::from_str(ctx.clone(), name)
                .map(|value| value.into_value())
                .unwrap_or_else(|_| Value::new_undefined(ctx.clone())),
            None => Value::new_undefined(ctx),
        })
    }

    /// `sourcePath`：主题文件路径（内置主题为 `undefined`）。
    #[qjs(get, rename = "sourcePath")]
    fn source_path<'js>(&self, ctx: Ctx<'js>) -> Value<'js> {
        with_active_ctx(ctx.clone(), || match self.theme_arc().source_path() {
            Some(path) => rquickjs::String::from_str(ctx.clone(), &path.to_string_lossy())
                .map(|value| value.into_value())
                .unwrap_or_else(|_| Value::new_undefined(ctx.clone())),
            None => Value::new_undefined(ctx),
        })
    }
}

/// 把 `Theme` 包装成 JS 原生实例（**快照**语义，`getTheme(name)` 用）。
///
/// 同一 `Arc` 指针复用同一个 JS 对象；实例不跟随 `setTheme` 变化（TS 的 `getThemeByName`
/// 也是返回当时的真实 `Theme` 实例）。需要跟随全局主题的引用请用 [`live_theme_value`]。
///
/// 前置条件：[`install`](super::install::install) 已创建 `__kiana_theme_cache`（否则读全局对象失败，返回
/// `EngineResult` 错误）。缓存没有淘汰路径，条目随引擎销毁。
pub fn theme_to_value<'js>(ctx: &Ctx<'js>, theme: Arc<Theme>) -> EngineResult<Value<'js>> {
    let key = format!("{}", Arc::as_ptr(&theme) as usize);
    let cache: Object = ctx.globals().get("__kiana_theme_cache")?;
    let cached: Option<Value> = cache.get(key.as_str())?;
    if let Some(value) = cached
        && !value.is_undefined()
    {
        return Ok(value);
    }
    let instance = Class::instance(ctx.clone(), JsTheme { theme, live: false })?;
    let value = instance.into_value();
    cache.set(key.as_str(), value.clone())?;
    Ok(value)
}

/// 当前主题的 **live** 实例（TS 的模块 `Proxy`，`theme.ts:648-663`）。
///
/// 每个成员读取都转发到 [`current_global_theme`]，因此扩展缓存的引用在 `setTheme` /
/// 用户主题切换之后仍然渲染新主题。`ctx.ui.theme`、工厂收到的主题与两个 `Symbol.for`
/// 全局都用它（同一个 JS 对象）。
pub fn live_theme_value<'js>(ctx: &Ctx<'js>) -> EngineResult<Value<'js>> {
    let cached: Option<Value> = ctx.globals().get("__kiana_live_theme")?;
    if let Some(value) = cached
        && !value.is_undefined()
    {
        return Ok(value);
    }
    let instance = Class::instance(
        ctx.clone(),
        JsTheme {
            theme: current_global_theme(),
            live: true,
        },
    )?;
    let value = instance.into_value();
    ctx.globals().set("__kiana_live_theme", value.clone())?;
    Ok(value)
}

/// 当前全局主题（`kiana_tui::theme::theme::current_theme`，未初始化时回退内置 `dark`）。
///
/// 未初始化时的 `dark` 缓存为进程级 `Arc`：`ctx.ui.theme` 与 `Symbol.for(...)` 全局必须
/// 返回**同一个**原生实例（§5.5），而 `get_theme_by_name` 每次都会构造新的 `Theme`。
pub fn current_global_theme() -> Arc<Theme> {
    static FALLBACK: std::sync::LazyLock<Arc<Theme>> = std::sync::LazyLock::new(|| {
        kiana_tui::theme::theme::get_theme_by_name("dark")
            .expect("the builtin dark theme must always be available")
    });
    kiana_tui::theme::theme::current_theme().unwrap_or_else(|| Arc::clone(&FALLBACK))
}

/// 把当前主题登记到两个 `Symbol.for` 键上（§5.5；旧键 `@mariozechner/...` 也要有）。
pub fn register_theme_symbols(ctx: &Ctx<'_>) -> EngineResult<()> {
    let value = live_theme_value(ctx)?;
    // `Object::set` 的键是 QuickJS atom（字符串/数字），Symbol 不是 atom；Symbol 键必须走
    // `globalThis[Symbol.for(key)] = value`。这里建一次 helper（全局缓存）。
    let helper: Option<Function> = ctx.globals().get("__kiana_set_theme_symbol")?;
    let helper = match helper {
        Some(helper) => helper,
        None => {
            let helper: Function =
                ctx.eval("(function (key, value) { globalThis[Symbol.for(key)] = value; })")?;
            ctx.globals()
                .set("__kiana_set_theme_symbol", helper.clone())?;
            helper
        }
    };
    for key in [
        "@earendil-works/kiana-coding-agent:theme",
        "@mariozechner/kiana-coding-agent:theme",
    ] {
        helper.call::<_, ()>((key, value.clone()))?;
    }
    Ok(())
}

/// 解析 TS `ThemeStyle` 对象。
///
/// `fg`/`bg` 接受两种形状：token 名（`"accent"` 等，经 `ThemeColor::from_str`/
/// `ThemeBg::from_str`）或 JSON 颜色对象（直接反序列化成 `kiana_tui::Color`）。token 名非法
/// 时抛 JS 异常；字段是既非字符串也无法反序列化成颜色的值时该颜色留空（不报错）。
/// 六个布尔属性（bold/dim/italic/underline/inverse/strikethrough）走 `opt_bool`，缺失保持 `None`。
fn theme_style_from_object<'js>(ctx: &Ctx<'js>, options: &Object<'js>) -> EngineResult<ThemeStyle> {
    let mut style = ThemeStyle::new();
    if let Some(value) = options.get::<_, Option<Value>>("fg")? {
        if let Some(name) = value.as_string().and_then(|text| text.to_string().ok()) {
            if let Some(token) = ThemeColor::from_str(&name) {
                style.fg = Some(ThemeFg::Token(token));
            } else {
                return Err(Exception::throw_message(
                    ctx,
                    &format!("Unknown theme color: {name}"),
                ));
            }
        } else if let Ok(color) =
            serde_json::from_value::<kiana_tui::Color>(value_to_json(ctx, value)?)
        {
            style.fg = Some(ThemeFg::Color(color));
        }
    }
    if let Some(value) = options.get::<_, Option<Value>>("bg")? {
        if let Some(name) = value.as_string().and_then(|text| text.to_string().ok()) {
            if let Some(token) = ThemeBg::from_str(&name) {
                style.bg = Some(ThemeBgValue::Token(token));
            } else {
                return Err(Exception::throw_message(
                    ctx,
                    &format!("Unknown theme color: {name}"),
                ));
            }
        } else if let Ok(color) =
            serde_json::from_value::<kiana_tui::Color>(value_to_json(ctx, value)?)
        {
            style.bg = Some(ThemeBgValue::Color(color));
        }
    }
    let attributes = &mut style.attributes;
    attributes.bold = opt_bool(options, "bold")?;
    attributes.dim = opt_bool(options, "dim")?;
    attributes.italic = opt_bool(options, "italic")?;
    attributes.underline = opt_bool(options, "underline")?;
    attributes.inverse = opt_bool(options, "inverse")?;
    attributes.strikethrough = opt_bool(options, "strikethrough")?;
    Ok(style)
}
