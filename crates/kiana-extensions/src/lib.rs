//! 对应 ca-extensions 的运行时部分：加载器、ExtensionRunner、事件派发、虚拟模块、JS 引擎。
//!
//! TS 源：packages/coding-agent/src/core/extensions/{index,loader,runner,wrapper,virtual-modules,jiti-loader,jiti-static-loader}.ts
//!
//! 运行时形态见 `docs/wiki/reference/spec/design-extension-runtime.md`：rquickjs 0.15.0 + oxc 0.155 + 单线程所有权。
//! 公开类型契约在 `kiana-ext-api`（`core/extensions/types.ts`），本 crate 不重复定义。
//! `core/extensions/index.ts` 的再导出面就是 [`index`]（crate 根的 `pub use index::*`）。
//!
//! # 与 `docs/wiki/reference/ARCHITECTURE.md` §5 映射的两处说明
//!
//! - `jiti-loader.ts` / `jiti-static-loader.ts` 在 §5 的文件树里没有独立的 `.rs` 文件：它们
//!   描述的是模块加载策略（原生 ESM、CJS、虚拟模块、TS 去类型），已折进
//!   [`loader`]（`loader/mod.rs` 的策略选择、缓存与事务）与 `loader::resolver`
//!   （Node/jiti 解析顺序）。这是策略落点，不是遗漏。
//! - `packages/coding-agent/src/extensions/**` 中的四个内置扩展位于 [`builtins`]。
//!   运行时对应的 TS 源位于 `packages/coding-agent/src/core/extensions/*.ts`。
//!
//! # Feature 门控（`docs/wiki/reference/ARCHITECTURE.md` §8 第 4、27 条）
//!
//! `runtime` 是唯一会把 rquickjs/oxc 拉进来的特性；没有它时本 crate 退化成
//! `kiana-ext-api` 的再导出面（[`index`]），`cargo build -p kiana-extensions
//! --no-default-features` 必须保持绿色。`locale-data` 只影响 `loader::js_host` 的 Intl 实现，
//! 同样在运行时门控之内。`webassembly`（wasmtime）保持可选：启用后 `loader::js_host` 安装真实的
//! `WebAssembly.Module`/`Instance`/`instantiate`（见 `loader/wasm.rs` 的覆盖范围与限制）。
//!
//! # 装配（本 crate 唯一知道 §9.2 顺序的地方）
//!
//! [`ExtensionHost::new`] / [`Generation::new`] 是装配方（当前为 `kiana-coding-agent` 的
//! 进程入口）唯一需要调用的入口：调用方**不需要**知道各 shim/虚拟模块/API 的安装顺序。
//! 顺序见 [`Generation::with_config`]。
//!
//! 所有虚拟模块与 shim 的源码在第一个扩展被求值之前声明（TDZ）：装配只做声明与全局安装，
//! 扩展的求值发生在调用方随后调用的 `loader::load_extensions*`。
//!
//! 运行期模块（builtins/loader/runner/ui/virtual_modules/engine/project_trust/wrapper）全部
//! `#[cfg(feature = "runtime")]`；
//! [`index`] 无条件编译，因此 `--no-default-features` 下公开面仍然完整。
//!
//! # 这个 crate 解决什么问题
//!
//! `kiana-ext-api` 是扩展 API 的冻结契约（类型、`define_tool` 与 9 个 `is*` 守卫），
//! 本身不能执行任何东西。本 crate 提供运行期：用 rquickjs 建 JS 引擎、用 oxc 把扩展的
//! TypeScript 去类型、按 Node/jiti 的规则解析模块、注入 22 个虚拟模块键与 `node:*` shim、
//! 把扩展注册的工具/命令/handler 变成 Rust 回调，并派发 13 个 emitter 的事件。没有它，
//! 扩展只是一组登记不进去的数据，`kiana-session` 也没有可调用的 `ExtensionRunner`。
//!
//! # 在系统中的位置
//!
//! 上游（本 crate 依赖）：`kiana-ext-api`（公开类型契约）、`kiana-core`（主题、语法高亮、
//! slash command 与 source info）、`kiana-tui`、`kiana-tools`。
//!
//! 下游（调用方）：
//!
//! - `kiana-coding-agent` 的进程入口在单线程 `LocalSet` 上创建 [`ExtensionHost`]
//!   （`src/main.rs`、`src/bin/kiana-rpc.rs`），并让它在整个进程期间存活；
//! - `kiana-resources` 的 `DefaultResourceLoader::reload` 调用
//!   [`loader::load_extensions_cached`]；
//! - `kiana-session` 构造 [`runner::ExtensionRunner`]、调用 `bind_core` / `set_ui_context`
//!   并派发事件；装配引擎不在它的职责内。
//!
//! # 核心概念与类型
//!
//! - [`engine::JsEngine`]：一个线程上的 QuickJS runtime + context。
//!   [`engine::EngineConfig`] 配置内存上限、栈上限、单次 `with_js` 的看门狗 deadline 与
//!   代际号（`generation`）。
//! - [`loader`]：扩展发现、TS 去类型、模块解析、`createExtensionAPI` 的事务
//!   （loading / active / failed）与工厂缓存。
//! - [`virtual_modules`]：`globalThis.__kiana_virtual` 的 22 个键与 typebox。
//! - [`runner`]：13 个 emitter 的 [`runner::ExtensionRunner`] 与 `ctx` 的 JS 物化。
//! - [`project_trust`]：会话创建之前的项目信任评估（自由函数，不需要 runner）。
//! - [`wrapper`]：把扩展注册的 `RegisteredTool` 适配成 agent loop 使用的 `AgentTool`。
//! - [`ui`]：原生 TUI 组件、`ctx.ui` 的异步桥与 `@earendil-works/kiana-tui` 的运行期面。
//! - [`Generation`]：全部层安装完成后的一代引擎；[`ExtensionHost`]：持有当前代、负责
//!   代际重载的宿主。
//!
//! # 一次典型调用
//!
//! 1. 进程入口创建 [`ExtensionHost::new`]（或直接用 [`Generation::new`]）：建引擎并按
//!    §9.2 的顺序安装全部层（本文件末尾的 `assembly`）；
//! 2. `kiana-resources` 调 [`loader::load_extensions_cached`]：扩展模块在引擎里求值，
//!    通过 `kiana.*` 注册工具、命令与 handler；
//! 3. `kiana-session` 用 [`runner::ExtensionRunner`] 构造 runner 并接到会话动作；事件
//!    派发与 UI 桥调用都发生在创建引擎的那条线程上；
//! 4. 需要整代替换时调用 [`ExtensionHost::reload`]：销毁旧代、装配新代
//!    （`EngineConfig::generation` +1），旧 `kiana`/`ctx` 句柄由上层 `invalidate` 后失效。
//!
//! # 边界与失败模式
//!
//! - **装配失败**：任一步 `install` 出错时 `Generation::with_config` 先撤销线程本地登记
//!   （`teardown`）再返回 `Err`，不会把半装的引擎留给线程
//!   （`tests/public_surface.rs` 的 `a_failed_generation_leaves_no_engine_or_loader_bound`）。
//! - **线程上没有引擎**：调用 `loader::load_extensions*` 时每个路径得到一条
//!   `Extension runtime engine is not installed` 的加载错误，而不是 panic（`loader/mod.rs`
//!   按路径构造 `LoadError` 并继续处理其余路径）。`kiana-coding-agent` 的入口会丢弃
//!   `ExtensionHost::new()` 的错误并继续启动，因此装配失败不会中止进程，而是转成逐路径
//!   的加载错误。
//! - **线程约束**：[`engine::JsEngine`] 与 [`Generation`] 都是 `!Send`，只能在创建线程上
//!   使用；[`runner`] 的线程本地扩展表在别的线程上访问会 panic。
//! - **重载失败**：新代完成装配和校验后才发布。装配失败时，旧代继续服务。
//!
//! # 阅读顺序
//!
//! [`index`]（对外再导出面）→ [`engine`]（引擎、限制与关闭顺序）→ [`loader`]（加载与
//! API 事务）→ [`virtual_modules`] → [`runner`] → [`ui`] → 本文件末尾的 `assembly`
//! （装配顺序与代际生命周期）。

pub mod index;

#[cfg(feature = "runtime")]
pub mod builtins;
#[cfg(feature = "runtime")]
pub mod engine;
#[cfg(feature = "runtime")]
mod generation_driver;
#[cfg(feature = "runtime")]
pub mod host_runtime;
#[cfg(feature = "runtime")]
pub mod loader;
#[cfg(feature = "runtime")]
pub use host_runtime::{HostExtensionRuntime, ensure_extension_runtime};
#[cfg(feature = "runtime")]
pub mod project_trust;
#[cfg(feature = "runtime")]
pub mod runner;
#[cfg(feature = "runtime")]
pub mod ui;
#[cfg(feature = "runtime")]
pub mod virtual_modules;
#[cfg(feature = "webassembly")]
pub mod wasm_host;
#[cfg(feature = "runtime")]
pub mod wrapper;

/// 把 [`index`] 的再导出面提到 crate 根：`kiana_extensions::X` 与
/// `kiana_extensions::index::X` 是同一项（`tests/public_surface.rs` 对两个路径做同类型断言）。
///
/// `core/extensions/index.ts` 是纯再导出；crate 根与 `kiana_extensions::index` 两个路径都可用。
pub use index::*;

#[cfg(feature = "runtime")]
mod assembly {
    //! 装配器：本 crate 公开的两个装配类型 `Generation` / `ExtensionHost` 的实现。
    //!
    //! 为什么是私有的内联模块：设计文档 §9.2 的安装顺序必须只有一处维护，调用方只应拿到
    //! “已经装好的一代”，不能自行拼装。模块私有、两个类型在文件末尾 `pub use` 到 crate
    //! 根，既隐藏全部 `install` 细节，又保留 `kiana_extensions::Generation` 这个路径。
    //!
    //! 除构造与重载外，本模块还放三类只服务于装配期的实现：
    //! `@earendil-works/kiana-tui` 的三个 coding-agent helper（`KIANA_TUI_COMPAT_JS` 与
    //! `key_hint`）、`highlightCode` 的文本实现（`highlight_code_text` /
    //! `highlight_theme_for`），以及整代销毁路径（`GenerationInner::drop` → `teardown`）。

    use std::cell::Cell;
    #[cfg(feature = "tui")]
    use std::cell::RefCell;
    use std::rc::Rc;
    #[cfg(feature = "tui")]
    use std::sync::Arc;

    #[cfg(feature = "tui")]
    use kiana_tui::theme::{Theme, ThemeColor};
    use rquickjs::Object;
    #[cfg(feature = "tui")]
    use rquickjs::function::Opt;
    #[cfg(feature = "tui")]
    use rquickjs::{Array, Ctx, Function, Value};

    use crate::engine::{EngineConfig, EngineResult, JsEngine};
    use crate::{engine, loader, runner, ui, virtual_modules};

    /// `@earendil-works/kiana-tui` 的虚拟 namespace 额外共享的、coding-agent 的三个主题/提示
    /// helper（`packages/coding-agent/src/index.ts:479-481` 导出；`virtual_modules.rs` 在
    /// kiana-tui 桥里把它们标记为 `shared(…, "kiana-tui")`）。
    ///
    /// ui-adapter 的 `__kiana_tui` 尚未提供它们；没有这三个成员时 `summarize.ts`（getMarkdownTheme）、
    /// `tools.ts`（getSettingsListTheme）与 `debug-provider.ts`（keyHint）在运行期抛
    /// `kiana: native bridge member "kiana-tui.<name>" is not installed`。这里按 TS 的实现
    /// 用实时主题（`Symbol.for("@earendil-works/kiana-coding-agent:theme")`）构造；`keyHint` 的
    /// 键位查询由 Rust 侧 `kiana_tui::keybindings::get_keybindings()` 提供（见 [`key_hint`]）。
    /// `highlightCode` 走宿主函数 [`highlight_code_lines`]（TS 的 `cli-highlight` 分词在
    /// Rust 侧的逐字移植是 `kiana_tui::theme::highlight_code`）。
    #[cfg(feature = "tui")]
    const KIANA_TUI_COMPAT_JS: &str = r#"
        (function (highlightCode) {
            const theme = () =>
                globalThis[Symbol.for("@earendil-works/kiana-coding-agent:theme")];
            return {
                getMarkdownTheme() {
                    const t = theme();
                    const fg = (token, text) => t.fg(token, text);
                    return {
                        heading: (text) => fg("mdHeading", text),
                        link: (text) => fg("mdLink", text),
                        linkUrl: (text) => fg("mdLinkUrl", text),
                        code: (text) => fg("mdCode", text),
                        codeBlock: (text) => fg("mdCodeBlock", text),
                        codeBlockBorder: (text) => fg("mdCodeBlockBorder", text),
                        quote: (text) => fg("mdQuote", text),
                        quoteBorder: (text) => fg("mdQuoteBorder", text),
                        hr: (text) => fg("mdHr", text),
                        listBullet: (text) => fg("mdListBullet", text),
                        bold: (text) => t.bold(text),
                        italic: (text) => t.italic(text),
                        underline: (text) => t.underline(text),
                        strikethrough: (text) => t.strikethrough(text),
                        highlightCode: highlightCode,
                    };
                },
                getSettingsListTheme() {
                    const t = theme();
                    return {
                        label: (text, selected) => selected ? t.fg("accent", text) : text,
                        value: (text, selected) =>
                            selected ? t.fg("accent", text) : t.fg("muted", text),
                        description: (text) => t.fg("dim", text),
                        cursor: t.fg("accent", "→ "),
                        hint: (text) => t.fg("dim", text),
                    };
                },
            };
        })
    "#;

    #[cfg(feature = "tui")]
    thread_local! {
        /// `getCliHighlightTheme` 的缓存：按 `Theme` 实例身份（TS 相同）。
        static CLI_HIGHLIGHT_THEME: RefCell<
            Option<(Arc<Theme>, kiana_core::syntax_highlight::HighlightTheme)>,
        > = const { RefCell::new(None) };
    }

    /// `getMarkdownTheme().highlightCode(code, lang?)`（`theme.ts:1038-1057`）。
    ///
    /// TS 用 `cli-highlight`（highlight.js）按语言着色；Rust 侧同一实现是
    /// `kiana_core::syntax_highlight`（`utils/syntax-highlight.ts` 的逐字移植）。主题取
    /// [`ui::current_global_theme`]——与 `getMarkdownTheme` 其余成员读的是同一个实例，
    /// 因此全局主题尚未 `initTheme` 时也一致（回退内置 `dark`）。语言缺失 / 无效时**逐行**
    /// 套 `mdCodeBlock`（TS 的 `validLang` 分支）。
    #[cfg(feature = "tui")]
    fn highlight_code_lines<'js>(
        ctx: Ctx<'js>,
        code: String,
        lang: Opt<String>,
    ) -> rquickjs::Result<Array<'js>> {
        let lines = highlight_code_text(&code, lang.0.as_deref());
        let array = Array::new(ctx.clone())?;
        for (index, line) in lines.iter().enumerate() {
            array.set(index, rquickjs::String::from_str(ctx.clone(), line)?)?;
        }
        Ok(array)
    }

    /// `highlightCode` 的文本实现（数组构造只做 JS 物化）。
    #[cfg(feature = "tui")]
    fn highlight_code_text(code: &str, lang: Option<&str>) -> Vec<String> {
        let theme = ui::current_global_theme();
        let valid_lang = lang
            .filter(|language| !language.is_empty())
            .filter(|language| kiana_core::syntax_highlight::supports_language(language));
        let Some(language) = valid_lang else {
            // `split('\n')` 与 TS 的 `split("\n")` 一样保留尾部空行（`"a\n"` →
            // `["a", ""]`）；`public_surface.rs` 的 python golden 用例断言的输出里就有
            // 末尾空行。
            return code
                .split('\n')
                .map(|line| theme.fg(ThemeColor::MdCodeBlock, line))
                .collect();
        };
        // 显式语言 + `ignore_illegals: true`：与 `kiana_tui::theme::highlight_code` 采用
        // 同一调用形式（`kiana-core::syntax_highlight` 的文件文档列出的两个调用方），
        // 不走 `highlight_auto` 自动检测。
        let options = kiana_core::syntax_highlight::HighlightOptions {
            language: Some(language.to_owned()),
            ignore_illegals: true,
            language_subset: None,
            theme: highlight_theme_for(&theme),
        };
        kiana_core::syntax_highlight::highlight(code, &options)
            .split('\n')
            .map(str::to_owned)
            .collect()
    }

    /// `buildCliHighlightTheme(t)`：highlight.js scope → 主题 token / 文本样式。
    #[cfg(feature = "tui")]
    fn build_highlight_theme(theme: &Arc<Theme>) -> kiana_core::syntax_highlight::HighlightTheme {
        // 键是 highlight.js 的 scope 名（不含 `hljs-` 前缀）；kiana-core 的查找规则是
        // 精确匹配 → `前缀.` → `前缀-` 回退，整条 span 栈都未命中时使用 `default` 键。
        // 本表不插 `default`，因此未覆盖的 scope 原样输出。
        use kiana_core::syntax_highlight::{HighlightFormatter, HighlightTheme};

        // 两个小工厂的区别：`color` 按主题 token 给文本着色（前景色），`style` 调用
        // `Theme` 的文本样式方法（bold/italic/underline），后者不改变前景色。两者都把
        // `Arc<Theme>` 克隆进 formatter，因此生成的 `HighlightTheme` 与主题实例同寿命；
        // 主题实例被替换后必须重建（由 `highlight_theme_for` 的指针缓存负责）。
        fn color(map: &mut HighlightTheme, theme: &Arc<Theme>, scope: &str, token: ThemeColor) {
            let theme = Arc::clone(theme);
            let formatter: HighlightFormatter = Arc::new(move |text: &str| theme.fg(token, text));
            map.insert(scope.to_owned(), formatter);
        }

        fn style(
            map: &mut HighlightTheme,
            theme: &Arc<Theme>,
            scope: &str,
            apply: fn(&Theme, &str) -> String,
        ) {
            let theme = Arc::clone(theme);
            let formatter: HighlightFormatter = Arc::new(move |text: &str| apply(&theme, text));
            map.insert(scope.to_owned(), formatter);
        }

        let mut map = HighlightTheme::new();
        color(&mut map, theme, "keyword", ThemeColor::SyntaxKeyword);
        color(&mut map, theme, "built_in", ThemeColor::SyntaxType);
        color(&mut map, theme, "literal", ThemeColor::SyntaxNumber);
        color(&mut map, theme, "number", ThemeColor::SyntaxNumber);
        color(&mut map, theme, "regexp", ThemeColor::SyntaxString);
        color(&mut map, theme, "string", ThemeColor::SyntaxString);
        color(&mut map, theme, "subst", ThemeColor::Text);
        color(&mut map, theme, "comment", ThemeColor::SyntaxComment);
        color(&mut map, theme, "doctag", ThemeColor::SyntaxComment);
        color(&mut map, theme, "meta", ThemeColor::Muted);
        color(&mut map, theme, "function", ThemeColor::SyntaxFunction);
        color(&mut map, theme, "title", ThemeColor::SyntaxFunction);
        color(&mut map, theme, "class", ThemeColor::SyntaxType);
        color(&mut map, theme, "type", ThemeColor::SyntaxType);
        color(&mut map, theme, "tag", ThemeColor::SyntaxPunctuation);
        color(&mut map, theme, "name", ThemeColor::SyntaxKeyword);
        color(&mut map, theme, "attr", ThemeColor::SyntaxVariable);
        color(&mut map, theme, "variable", ThemeColor::SyntaxVariable);
        color(&mut map, theme, "params", ThemeColor::SyntaxVariable);
        color(&mut map, theme, "operator", ThemeColor::SyntaxOperator);
        color(
            &mut map,
            theme,
            "punctuation",
            ThemeColor::SyntaxPunctuation,
        );
        style(&mut map, theme, "emphasis", Theme::italic);
        style(&mut map, theme, "strong", Theme::bold);
        style(&mut map, theme, "link", Theme::underline);
        color(&mut map, theme, "addition", ThemeColor::ToolDiffAdded);
        color(&mut map, theme, "deletion", ThemeColor::ToolDiffRemoved);
        map
    }

    /// `getCliHighlightTheme(t)`：按 `Theme` 实例身份缓存。
    #[cfg(feature = "tui")]
    fn highlight_theme_for(theme: &Arc<Theme>) -> kiana_core::syntax_highlight::HighlightTheme {
        // 缓存键是 `Arc` 指针身份：`initTheme` 会重设全局主题（已注册主题按
        // `kiana_tui::theme::theme::load_theme` 复用同一个 `Arc`），`setThemeInstance` 直接
        // 换入调用方实例；指针变了才重建 formatter，同一实例重复调用只克隆 `HashMap`。
        CLI_HIGHLIGHT_THEME.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some((cached, highlight_theme)) = cache.as_ref()
                && Arc::ptr_eq(cached, theme)
            {
                return highlight_theme.clone();
            }
            let built = build_highlight_theme(theme);
            *cache = Some((Arc::clone(theme), built.clone()));
            built
        })
    }

    /// `keybinding-hints.ts#keyHint`：把 keybinding id 解析成按键串，再拼上描述。
    ///
    /// `keybinding` 是扩展传入的动作 id（如 `"tui.select.confirm"`），查询走
    /// `kiana_tui::keybindings::get_keybindings()`；同一动作有多个和弦时先以 `/` 连接、
    /// 再由 [`format_key_text`] 拆开重排。未知 id 的 `get_keys` 返回空表，此时输出只有
    /// 描述前的空格（不是错误）。
    #[cfg(feature = "tui")]
    fn key_hint(keybinding: String, description: String) -> String {
        // `keybinding-hints.ts#keyText` + `#keyHint`。
        let keys = kiana_tui::keybindings::get_keybindings().get_keys(&keybinding);
        let key_text = format_key_text(&keys.join("/"), false);
        let theme = crate::ui::current_global_theme();
        // 主题缺少 `dim` / `muted` 的 ANSI 映射时 `fg_named` 返回 `Err`，退回未着色文本，
        // 因此 hint 在任何主题下都仍包含键位与描述。
        let left = theme
            .fg_named("dim", &key_text)
            .unwrap_or_else(|_| key_text.clone());
        let hint = format!(" {description}");
        let right = theme
            .fg_named("muted", &hint)
            .unwrap_or_else(|_| hint.clone());
        format!("{left}{right}")
    }

    /// `keybinding-hints.ts#formatKeyText`：把 `ctrl+shift+k` 形态的键位串转成显示文本。
    ///
    /// 有两个分隔层级：`/` 分隔同一动作的多个和弦，`+` 分隔单个和弦内的按键，输出按同一
    /// 层级重新拼接。macOS 上 `alt` 显示为 `option`（大小写不敏感）；`capitalize` 为真时
    /// 只把每个按键名的首字符大写（`ctrl` → `Ctrl`）。`keyHint` 传 `false`，沿用 TS 的
    /// 小写键位提示。空片段（如空串或末尾多一个分隔符）原样保留为空串。
    #[cfg(feature = "tui")]
    fn format_key_text(key: &str, capitalize: bool) -> String {
        key.split('/')
            .map(|chord| {
                chord
                    .split('+')
                    .map(|part| {
                        // macOS 的用户习惯把 Alt 键叫 Option；比较不区分大小写，
                        // 因为键位表里可能写成 `alt` 或 `Alt`。
                        let display =
                            if cfg!(target_os = "macos") && part.eq_ignore_ascii_case("alt") {
                                "option"
                            } else {
                                part
                            };
                        if capitalize {
                            let mut chars = display.chars();
                            match chars.next() {
                                Some(first) => {
                                    first.to_uppercase().collect::<String>() + chars.as_str()
                                }
                                None => String::new(),
                            }
                        } else {
                            display.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// 一代的共享主体：引擎 + 是否已把引擎交出去（[`Generation::into_engine`]）。
    ///
    /// `Generation` 可克隆（多个持有者共享同一个 `Rc` 代），而线程本地的
    /// 引擎登记（loader / dispatch 的 `Weak`）与 UI 槽（`Rc`）都指向本代；如果每个克隆
    /// 析构时都拆线程本地状态，仍在使用的克隆会被拆掉。因此析构放在**最后一个克隆**释放的
    /// [`GenerationInner`] 上（设计文档 §2.8 的整代销毁）。
    struct GenerationInner {
        engine: Rc<JsEngine>,
        /// [`Generation::into_engine`] 把引擎交给调用方后不再拆除本代的安装状态。
        detached: Cell<bool>,
    }

    impl Drop for GenerationInner {
        fn drop(&mut self) {
            if self.detached.get() {
                return;
            }
            teardown(&self.engine);
        }
    }

    fn teardown(engine: &Rc<JsEngine>) {
        engine.begin_shutdown();
        crate::generation_driver::unregister(engine);
        loader::uninstall(engine);
        runner::dispatch::unregister_engine(engine);
        ui::detach(engine);
    }

    /// Publish the TUI namespace used by existing extension imports.
    #[cfg(feature = "tui")]
    fn publish_kiana_tui_bridge(engine: &JsEngine) -> EngineResult<()> {
        virtual_modules::set_native_namespace(engine, "kiana-tui", |ctx| {
            let tui: Object<'_> = ctx.globals().get("__kiana_tui")?;
            // 三个 coding-agent helper 只在 ui-adapter 尚未提供时补上（幂等）。
            let compat_factory: Function<'_> = ctx.eval(KIANA_TUI_COMPAT_JS)?;
            let highlight = Function::new(ctx.clone(), highlight_code_lines)?;
            let compat: Object<'_> = compat_factory.call((highlight,))?;
            for name in ["getMarkdownTheme", "getSettingsListTheme"] {
                let present = matches!(tui.get::<_, Option<Value<'_>>>(name), Ok(Some(_)));
                if !present {
                    let value: Value<'_> = compat.get(name)?;
                    tui.set(name, value)?;
                }
            }
            if !matches!(tui.get::<_, Option<Value<'_>>>("keyHint"), Ok(Some(_))) {
                tui.set("keyHint", Function::new(ctx.clone(), key_hint)?)?;
            }
            Ok(tui)
        })
    }

    #[cfg(not(feature = "tui"))]
    fn publish_kiana_tui_bridge(engine: &JsEngine) -> EngineResult<()> {
        virtual_modules::set_native_namespace(engine, "kiana-tui", |ctx| {
            let values = Object::new(ctx.clone())?;
            values.set("Key", ui::key_value(ctx)?)?;
            Ok(values)
        })
    }

    /// 装配好的一“代”扩展 JS 运行时。
    ///
    /// 一代 = 一个 `JsEngine` + 按 `docs/wiki/reference/spec/design-extension-runtime.md` §9.2 顺序安装的全部
    /// shim、虚拟模块、扩展 API、上下文、派发与 UI 原生层。`/reload` 或会话替换等价于
    /// 销毁旧代、建立新代（§2.8）：[`ExtensionHost::reload`] 就是这么做的。最后一个克隆
    /// 释放时 `GenerationInner` 的 `Drop` 撤销全部线程本地登记，引擎随之销毁。
    ///
    /// 引擎是 `!Send`（rquickjs 的 `Context`/`Persistent` 都属于创建线程），因此本类型只能在
    /// 创建它的线程上使用；进程入口的单线程 `LocalSet`（`kiana-coding-agent/src/main.rs`）
    /// 正是这个模型（§2.0）。
    #[derive(Clone)]
    pub struct Generation {
        inner: Rc<GenerationInner>,
    }

    impl std::fmt::Debug for Generation {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter
                .debug_struct("Generation")
                .field("generation", &self.inner.engine.config().generation)
                .field("ready", &self.is_ready())
                .finish()
        }
    }

    impl Generation {
        /// 用默认配置（512 MiB / 4 MiB / 100 ms / generation 0）装配一代。
        pub fn new() -> EngineResult<Self> {
            Self::with_config(EngineConfig::default())
        }

        /// Assemble and publish a generation with the default JS capability policy.
        pub fn with_config(config: EngineConfig) -> EngineResult<Self> {
            Self::with_js_host_config(config, loader::js_host::JsHostConfig::default())
        }

        /// Assemble and publish with capabilities explicitly granted by the host.
        pub fn with_js_host_config(
            config: EngineConfig,
            js_host: loader::js_host::JsHostConfig,
        ) -> EngineResult<Self> {
            Self::build_and_publish(config, js_host, |_| Ok(()))
        }

        fn build_and_publish(
            config: EngineConfig,
            js_host: loader::js_host::JsHostConfig,
            validate: impl FnOnce(&Self) -> EngineResult<()>,
        ) -> EngineResult<Self> {
            let engine = Rc::new(JsEngine::with_config(config)?);

            // §9.2 installs into the candidate only. The old TLS registrations and
            // factory cache remain live until all candidate setup succeeds.
            loader::js_host::install_intl(&engine)?;
            engine::install(&engine)?;
            loader::js_host::install_with_config(&engine, js_host.clone())?;
            let module_loader = loader::prepare_install(&engine, &js_host)?;
            virtual_modules::install_with_host_config(&engine, &js_host)?;
            runner::context::install(&engine)?;
            runner::dispatch::prepare_install(&engine)?;
            ui::prepare_install(&engine)?;
            publish_kiana_tui_bridge(&engine)?;

            let candidate = Self {
                inner: Rc::new(GenerationInner {
                    engine,
                    detached: Cell::new(false),
                }),
            };
            if !candidate.is_ready() {
                return Err(rquickjs::Error::new_loading_message(
                    "extension generation",
                    "candidate is missing one or more runtime bridges",
                ));
            }
            validate(&candidate)?;

            let engine = candidate.engine();
            loader::factory_cache::clear_extension_cache();
            loader::publish_install(engine, module_loader);
            runner::dispatch::register_current_engine(engine);
            ui::attach(engine);
            #[cfg(feature = "tui")]
            ui::install_loader_bridges();
            crate::generation_driver::start(engine);
            Ok(candidate)
        }

        /// 引擎本体（按设计文档 §2.0 的单线程模型，只允许在创建线程上使用）。
        pub fn engine(&self) -> &Rc<JsEngine> {
            &self.inner.engine
        }

        /// 取出引擎，保留这一代的全部安装状态。
        ///
        /// 交出后本代（及其克隆）析构时不再撤销线程本地登记：调用方拿到的是仍处于
        /// “已安装”状态的引擎，等价于把这一代的所有权移交给它。
        ///
        /// 注意：跳过 `teardown` 也意味着 UI 线程槽（`ui::adapter::JsEngineSlot`）仍持有
        /// 引擎的 `Rc`（`ui::install_attached` 登记）。调用方若希望最后一个句柄释放时引擎
        /// 就被销毁，需要自己调用 [`ui::detach`]；否则引擎会留在线程槽里直到线程退出。
        pub fn into_engine(self) -> Rc<JsEngine> {
            self.inner.detached.set(true);
            Rc::clone(&self.inner.engine)
        }

        /// 检查 §9.2 中本构建所需的运行时全局标记和宿主桥。
        ///
        /// 本方法会进入 JS 事务。请在现有事务结束后调用。
        pub fn is_ready(&self) -> bool {
            let engine = &self.inner.engine;
            let globals_ready = engine.with_js(|ctx| -> bool {
                let has = |name: &str| {
                    matches!(ctx.globals().get::<_, Option<Object>>(name), Ok(Some(_)))
                };
                has("__kiana")
                    && has("__kiana_api")
                    && has("__kiana_virtual")
                    && has("__kiana_ctx")
                    && has("__kiana_dispatch")
                    && has("__kiana_ui_native")
                    && (!cfg!(feature = "tui") || has("__kiana_tui_native"))
            });
            let bridge_ready = engine.with_js(|ctx| -> bool {
                let Ok(bridge) = ctx
                    .globals()
                    .get::<_, Option<Object>>(virtual_modules::NATIVE_BRIDGE_GLOBAL)
                else {
                    return false;
                };
                let Some(bridge) = bridge else {
                    return false;
                };
                let Ok(Some(tui)) = bridge.get::<_, Option<Object>>("kiana-tui") else {
                    return false;
                };
                #[cfg(feature = "tui")]
                if !matches!(tui.get::<_, Option<Function>>("Text"), Ok(Some(_)))
                    || !matches!(tui.get::<_, Option<Function>>("matchesKey"), Ok(Some(_)))
                {
                    return false;
                }
                matches!(tui.get::<_, Option<Object>>("Key"), Ok(Some(_)))
            });
            // 最后两项用 host kind 表证明 runner 的 context 与 ui 的异步桥都注册在本引擎上
            // （`register_host_kind` 写的是 `EngineShared` 里的表，按引擎隔离）。
            globals_ready
                && bridge_ready
                && loader::is_installed(engine)
                && virtual_modules::is_installed(engine)
                && engine.has_host_kind(runner::context::HOST_KIND)
                && engine.has_host_kind(ui::HOST_KIND)
        }
    }

    /// 扩展宿主：持有当前代，负责代际重载。
    ///
    /// 这是本 crate 面向装配方的唯一入口。`ExtensionHost::new()` 之后，调用方拿
    /// [`ExtensionHost::engine`] 去调用 `loader::load_extensions*` / `runner::ExtensionRunner`，
    /// **不要**自己再调用任何 `install`：顺序只在这里维护。
    ///
    /// 宿主与它持有的引擎都是 `!Send`：必须在创建引擎的线程上创建、使用并销毁。宿主析构
    /// （最后一个 [`Generation`] 克隆释放）时整代被拆毁，线程本地登记随之撤销（§2.8）。
    #[derive(Debug)]
    pub struct ExtensionHost {
        config: EngineConfig,
        js_host: loader::js_host::JsHostConfig,
        generation: Generation,
    }

    impl ExtensionHost {
        /// 默认配置装配（512 MiB / 4 MiB / 100 ms / generation 0，见 [`Generation::new`]）。
        pub fn new() -> EngineResult<Self> {
            Self::with_config(EngineConfig::default())
        }

        /// 指定配置装配（内存/栈/看门狗/代际号）；配置会被保存，供随后的
        /// [`ExtensionHost::reload`] 以此为基生成下一代。
        pub fn with_config(config: EngineConfig) -> EngineResult<Self> {
            Self::with_js_host_config(config, loader::js_host::JsHostConfig::default())
        }

        /// Preserve the host's explicit capability grants across generation reloads.
        pub fn with_js_host_config(
            config: EngineConfig,
            js_host: loader::js_host::JsHostConfig,
        ) -> EngineResult<Self> {
            let generation = Generation::with_js_host_config(config.clone(), js_host.clone())?;
            Ok(Self {
                config,
                js_host,
                generation,
            })
        }

        /// 当前代。
        pub fn generation(&self) -> &Generation {
            &self.generation
        }

        /// 当前代的引擎。
        pub fn engine(&self) -> &Rc<JsEngine> {
            self.generation().engine()
        }

        /// 当前配置（下一次 [`ExtensionHost::reload`] 以此为基）。
        pub fn config(&self) -> &EngineConfig {
            &self.config
        }

        /// Build a replacement before releasing the current generation.
        pub fn reload(&mut self) -> EngineResult<()> {
            self.reload_with_validator(|_| Ok(()))
        }

        fn reload_with_validator(
            &mut self,
            validate: impl FnOnce(&Generation) -> EngineResult<()>,
        ) -> EngineResult<()> {
            let config = self.config.next_generation();
            let generation =
                Generation::build_and_publish(config.clone(), self.js_host.clone(), validate)?;
            let old = std::mem::replace(&mut self.generation, generation);
            self.config = config;
            teardown(old.engine());
            Ok(())
        }
    }
    #[cfg(test)]
    mod tests;
}

/// 装配器只从这里对外暴露：[`Generation`] 与 [`ExtensionHost`] 的 `install` 细节留在私有
/// `assembly` 模块内，调用方只能拿到“已装好的一代”，不能自行拼装。
#[cfg(feature = "runtime")]
pub use assembly::{ExtensionHost, Generation};
