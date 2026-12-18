//! `no_op_ui_context`（print/json 模式的 UI 上下文）。
//!
//! TS 对应物：`packages/coding-agent/src/core/extensions/runner.ts` 的 `noOpUIContext`
//! （`ca-extensions.md` §2.3.6、`design-extension-runtime.md` §4.5）。
//!
//! 这是一个**进程级单例**：`ExtensionRunner::set_ui_context(None, mode)` 安装它，`has_ui()` 用
//! `Arc::ptr_eq` 与 [`no_op_ui_context`] 比较来判断“当前没有 UI”（TS 的
//! `this.uiContext !== noOpUIContext` 引用比较）。`ui/print_json.rs` 也复用它（同一份默认值，
//! 不重复实现）。
//!
//! 逐字默认值（`ca-extensions.md` §2.3.6）：
//!
//! - `select` → `undefined`、`confirm` → `false`、`input` → `undefined`、`editor` → `undefined`；
//! - `custom` → `undefined as never`（`design-extension-runtime.md` §4.5 的 “never 之外的
//!   undefined”）；Rust 的擦除结果是 `Box<dyn Any + Send>` 里的 `()`；
//! - `getEditorText` → `""`、`getEditorComponent` → `undefined`、`getAllThemes` → `[]`、
//!   `getTheme` → `undefined`、`getToolsExpanded` → `false`；
//! - `setTheme` → `{ success: false, error: "UI not available" }`【逐字】；
//! - `onTerminalInput` → 空退订函数；其余全部空操作；
//! - `theme` → 当前全局主题（`kiana_tui::theme::theme::current_theme`，未初始化时回退内置 `dark`，
//!   每次访问都重新读取，与 TS 的 `get theme() { return theme }` 一致）。
//!   注意：TS 返回的是 theme.ts 的稳定 Proxy（未初始化时**属性访问抛**
//!   `Theme not initialized. Call initTheme() first.`）；Rust 侧 `ExtensionUiContext::theme`
//!   直接返回 `Arc<Theme>`（无法表达未初始化抛错，但切换主题后立即生效且旧 `Arc<Theme>` 随
//!   引用归零自动释放，不保留进程级历史表）。JS 侧（`js/context.js` 的 `noopUi.theme`）实现
//!   的是 TS 的 Proxy 语义（见 `noop_theme_is_the_stable_ts_proxy`），因此扩展代码在两条路径下
//!   拿到一致的默认行为。
//!
//! JSON 侧“同一个 Theme 原生类实例”的身份由 `ui-adapter` 的 JS 桥保证。
//!
//! # 调用点
//!
//! - [`ExtensionRunner::set_ui_context`](super::ExtensionRunner::set_ui_context)`(None, mode)`
//!   把 runner 的 UI 槽设为 [`no_op_ui_context`]；
//!   [`ExtensionRunner::has_ui`](super::ExtensionRunner::has_ui) 用
//!   [`is_no_op_ui_context`] 做 `Arc` 引用比较。
//! - `ui/print_json.rs` 直接再导出同一组符号，print/json 模式因此共享同一份默认值。
//! - `runner/context.rs` 在没有 UI 时把 `ctx.ui` 物化成纯 JS 的 noop 对象
//!   （`noop_ui_object`），与这里的 Rust 实现是两份代码；两者的可见默认值必须一致。
//!
//! # 约束
//!
//! - 单例必须是**唯一**实例：任何包装（例如
//!   [`UiPromptContext`](super::ui_prompt::UiPromptContext)）都会让 `Arc::ptr_eq` 失败，
//!   从而被判定为“有 UI”（`tests/extension_noop_ui.rs` 锁定）。
//! - 本上下文不做任何 I/O、不持有渲染状态；所有成员要么返回固定默认值，要么空操作。
//!   `theme()` 是唯一按读时求值的成员，其余默认值在调用时现算。
//! - 这里的方法可能在任意持有 `Arc<dyn ExtensionUiContext>` 的线程上被调用（trait 对象是
//!   `Send + Sync`），因此状态全部放在进程级 `LazyLock` 中，不使用线程本地量。
//! - `global_theme` 直接返回当前活跃的 `Arc<Theme>`（未初始化时克隆内置 `FALLBACK_THEME`），
//!   不保留历史表；主题切换或热重载时旧主题随引用计数归零立即释放。

use std::sync::{Arc, LazyLock};

use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
#[cfg(feature = "tui")]
use kiana_ext_api::ui::{
    AutocompleteProviderFactory, CustomFactory, CustomOptions, EditorFactory, FooterFactory,
    HeaderFactory, ThemeInfo, ThemeOrName, ThemeResult,
};
use kiana_ext_api::ui::{
    ExtensionUIDialogOptions, ExtensionUiContext, ExtensionWidgetOptions, NotifyKind,
    TerminalInputHandler, WidgetContent, WorkingIndicatorOptions,
};
#[cfg(feature = "tui")]
use kiana_tui::theme::theme::Theme;

/// 无 UI 时 `setTheme` 的逐字错误文案。
///
/// 这个字符串同时被 `ui/print_json.rs` 与 `ui/mod.rs` 的 RPC/print 路径复用；
/// `tests/extension_noop_ui.rs` / `tests/print_json_ui.rs` 逐字断言 `"UI not available"`，
/// 修改会同时影响所有无 UI 模式。
pub const UI_NOT_AVAILABLE: &str = "UI not available";

/// 无 UI 上下文（进程级单例）。
///
/// 见模块文档；`ExtensionRunner::has_ui` 通过 `Arc::ptr_eq` 与它比较。
static NO_OP_UI: LazyLock<Arc<dyn ExtensionUiContext>> =
    LazyLock::new(|| Arc::new(NoOpUiContext) as Arc<dyn ExtensionUiContext>);

/// 取得进程级的 no-op UI 上下文（`Arc` 身份稳定）。
///
/// 每次返回同一个 `Arc` 的克隆：指针相等，因此可以安全地与 [`is_no_op_ui_context`] 配合
/// 判定“当前会话没有 UI”。调用方不要用 `Arc::new(NoOp...)` 重建——那会是一个新身份，
/// `hasUI()` 会误判为有 UI。
pub fn no_op_ui_context() -> Arc<dyn ExtensionUiContext> {
    Arc::clone(&NO_OP_UI)
}

/// 对象是否就是进程级 no-op 上下文（`hasUI()` 的引用比较）。
///
/// 只对 [`no_op_ui_context`] 返回的那个实例为 `true`；任何包装器（即使内部委托给它）都
/// 返回 `false`。这正是 TS `this.uiContext !== noOpUIContext` 的语义。
pub fn is_no_op_ui_context(ui: &Arc<dyn ExtensionUiContext>) -> bool {
    Arc::ptr_eq(ui, &NO_OP_UI)
}

/// 当前全局主题（TS 的 `get theme()` 每次读取全局代理）。
///
/// 每次访问重新读取 [`kiana_tui::theme::theme::current_theme`]，未初始化时克隆内置
/// `dark` 回退实例；不保留任何静态历史表，主题切换/热重载后旧 `Arc<Theme>` 立即释放。
#[cfg(feature = "tui")]
fn global_theme() -> Arc<Theme> {
    static FALLBACK_THEME: LazyLock<Arc<Theme>> = LazyLock::new(|| {
        kiana_tui::theme::theme::get_theme_by_name("dark")
            .expect("the builtin dark theme must always be available")
    });

    kiana_tui::theme::theme::current_theme().unwrap_or_else(|| Arc::clone(&FALLBACK_THEME))
}

/// `noOpUIContext` 的实现。
struct NoOpUiContext;

impl ExtensionUiContext for NoOpUiContext {
    fn select(
        &self,
        _title: &str,
        _options: &[String],
        _opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn confirm(
        &self,
        _title: &str,
        _message: &str,
        _opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, bool> {
        Box::pin(async { false })
    }

    fn input(
        &self,
        _title: &str,
        _placeholder: Option<&str>,
        _opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn notify(&self, _message: &str, _kind: Option<NotifyKind>) {}

    fn on_terminal_input(&self, _handler: TerminalInputHandler) -> Unsubscribe {
        Box::new(|| {})
    }

    fn set_status(&self, _key: &str, _text: Option<&str>) {}

    fn set_working_message(&self, _message: Option<&str>) {}

    fn set_working_visible(&self, _visible: bool) {}

    fn set_working_indicator(&self, _options: Option<WorkingIndicatorOptions>) {}

    fn set_hidden_thinking_label(&self, _label: Option<&str>) {}

    fn set_widget(
        &self,
        _key: &str,
        _content: Option<WidgetContent>,
        _options: Option<ExtensionWidgetOptions>,
    ) {
    }

    #[cfg(feature = "tui")]
    fn set_footer(&self, _factory: Option<FooterFactory>) {}

    #[cfg(feature = "tui")]
    fn set_header(&self, _factory: Option<HeaderFactory>) {}

    fn set_title(&self, _title: &str) {}

    #[cfg(feature = "tui")]
    fn custom(
        &self,
        _factory: CustomFactory,
        _options: Option<CustomOptions>,
    ) -> LocalBoxFuture<'_, Box<dyn std::any::Any + Send>> {
        // TS: `async () => undefined as never`。
        Box::pin(async { Box::new(()) as Box<dyn std::any::Any + Send> })
    }

    fn paste_to_editor(&self, _text: &str) {}

    fn set_editor_text(&self, _text: &str) {}

    fn get_editor_text(&self) -> String {
        String::new()
    }

    fn editor(&self, _title: &str, _prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    #[cfg(feature = "tui")]
    fn add_autocomplete_provider(&self, _factory: AutocompleteProviderFactory) {}

    #[cfg(feature = "tui")]
    fn set_editor_component(&self, _factory: Option<EditorFactory>) {}

    #[cfg(feature = "tui")]
    fn get_editor_component(&self) -> Option<EditorFactory> {
        None
    }

    #[cfg(feature = "tui")]
    fn theme(&self) -> Arc<Theme> {
        global_theme()
    }

    #[cfg(feature = "tui")]
    fn get_all_themes(&self) -> Vec<ThemeInfo> {
        Vec::new()
    }

    #[cfg(feature = "tui")]
    fn get_theme(&self, _name: &str) -> Option<Theme> {
        None
    }

    #[cfg(feature = "tui")]
    fn set_theme(&self, _theme: ThemeOrName) -> ThemeResult {
        ThemeResult {
            success: false,
            error: Some(UI_NOT_AVAILABLE.to_owned()),
        }
    }

    fn get_tools_expanded(&self) -> bool {
        false
    }

    fn set_tools_expanded(&self, _expanded: bool) {}
}

#[cfg(all(test, feature = "tui"))]
mod tests {
    use std::sync::{Arc, Weak};

    use kiana_tui::theme::theme::{Theme, get_theme_by_name, init_theme, set_theme_instance};

    use super::no_op_ui_context;

    #[test]
    fn repeated_theme_replacements_drop_prior_theme_instances() {
        let ui = no_op_ui_context();
        let mut previous_themes: Vec<Weak<Theme>> = Vec::with_capacity(500);

        for index in 0..500 {
            let name = if index % 2 == 0 { "dark" } else { "light" };
            let theme = get_theme_by_name(name).expect("builtin theme must load");
            previous_themes.push(Arc::downgrade(&theme));
            set_theme_instance(theme);
            let active = ui.theme();
            drop(active);
        }

        // Replace one final time so even the 500th theme is no longer held by THEME_STATE.
        init_theme(Some("dark"), false);

        let leaked = previous_themes
            .iter()
            .filter(|weak| weak.upgrade().is_some())
            .count();
        assert_eq!(
            leaked, 0,
            "all 500 replaced Arc<Theme> instances must be dropped cleanly"
        );
    }
}
