use std::cell::RefCell;
use std::sync::Arc;

use kiana_ext_api::types::{
    ExtensionCommandContextApi, ExtensionContextApi, ExtensionToolContextApi,
};
use rquickjs::{Ctx, Value};

use crate::engine::EngineResult;

// ===========================================================================
// JS 回调桥（`Send + Sync` 约束的核心机制）
// ===========================================================================

/// `extension ctx` 的 JS 物化桥（runner 单元安装）。
///
/// 事件 handler / 快捷键的上下文是 `Arc<dyn ExtensionContextApi>`，只有 runner 知道它的
/// 具体类型（`runner::context::ExtensionContext`）。runner 在 `bind_core` 之后调用
/// [`set_context_bridge`] 安装本回调；工具与命令上下文用各自更具体的钩子
/// （[`set_tool_context_bridge`] / [`set_command_context_bridge`]），避免向上转型擦掉 vtable。
pub type ContextBridge = Arc<
    dyn for<'js> Fn(&Ctx<'js>, Arc<dyn ExtensionContextApi>) -> EngineResult<Value<'js>>
        + Send
        + Sync,
>;

/// 工具 `execute()` 的 `ctx` 物化桥（runner 单元安装）。
///
/// 与 [`ContextBridge`] 分开是因为 `ExtensionToolContextApi` 多出 `tools` / `executeTool`；
/// 先向上转型成 `Arc<dyn ExtensionContextApi>` 会擦掉具体 vtable，JS 侧就永远拿不到这些成员
/// （examples 的 `ctx.executeTool` 依赖它）。
pub type ToolContextBridge = Arc<
    dyn for<'js> Fn(&Ctx<'js>, Arc<dyn ExtensionToolContextApi>) -> EngineResult<Value<'js>>
        + Send
        + Sync,
>;

/// 命令 / 快捷键 handler 的 `ctx` 物化桥（runner 单元安装）。
///
/// `ExtensionCommandContextApi` 多出 `newSession` / `fork` / `switchSession` / `navigateTree` /
/// `reload` / `waitForIdle` / `getSystemPromptOptions`。
pub type CommandContextBridge = Arc<
    dyn for<'js> Fn(&Ctx<'js>, Arc<dyn ExtensionCommandContextApi>) -> EngineResult<Value<'js>>
        + Send
        + Sync,
>;

/// 主题物化桥（ui 单元安装）：把 Rust [`kiana_tui::theme::theme::Theme`] 变成 JS 主题对象
/// （`theme.fg()`/`theme.bold()` 等）。未安装时渲染器收到 `undefined`。
#[cfg(feature = "tui")]
pub type ThemeBridge = Arc<
    dyn for<'js> Fn(&Ctx<'js>, &kiana_tui::theme::theme::Theme) -> EngineResult<Value<'js>>
        + Send
        + Sync,
>;

/// 扩展错误上报器（runner 单元安装）。
///
/// TS 的 command / shortcut handler 抛错经 `runner.emitError` 变成用户可见的
/// `Extension "<path>" error: <message>`（chat / stderr / RPC `extension_error`）。loader 的
/// 适配器拿不到 runner 的错误通道，因此提供一个可安装的上报钩子；未安装时退回 tracing。
pub type ExtensionErrorReporter = Arc<dyn Fn(ExtensionErrorReport) + Send + Sync>;

/// [`ExtensionErrorReporter`] 的载荷（字段对齐 TS `emitError` 的入参）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionErrorReport {
    /// `emitError` 的 `extensionPath`：command 用 TS 的 `command:<name>`，shortcut 用扩展
    /// 文件路径（TS 的快捷键 rejection 只显示 `Shortcut handler error: <message>`）。
    pub extension_path: String,
    /// 事件名（`"command"` / `"shortcut"`）。
    pub event: String,
    /// `error.message`。
    pub error: String,
    /// `error.stack`（Rust 侧通常为 `None`）。
    pub stack: Option<String>,
}

/// JS 渲染器返回值的组件物化桥（ui 单元安装）。
///
/// `MessageRenderer`/`EntryRenderer`/`RenderCallFn` 要求返回 `Box<dyn Component>`；把任意 JS
/// 值变成 TUI 组件是 `ui/adapter.rs` 的职责。未安装桥时，非 null 的返回值按 `None` 处理并
/// 记一条 `tracing::warn!`（已记录的桥接缺口）。
#[cfg(feature = "tui")]
pub type ComponentBridge = Arc<
    dyn for<'js> Fn(&Ctx<'js>, Value<'js>) -> EngineResult<Box<dyn kiana_tui::tui::Component>>
        + Send
        + Sync,
>;

thread_local! {
    /// `ctx` 物化桥。
    pub(super) static CONTEXT_BRIDGE: RefCell<Option<ContextBridge>> = const { RefCell::new(None) };
    /// 工具 `ctx` 物化桥。
    pub(super) static TOOL_CONTEXT_BRIDGE: RefCell<Option<ToolContextBridge>> = const { RefCell::new(None) };
    /// 命令 `ctx` 物化桥。
    pub(super) static COMMAND_CONTEXT_BRIDGE: RefCell<Option<CommandContextBridge>> = const { RefCell::new(None) };
    /// 组件物化桥。
    #[cfg(feature = "tui")]
    pub(super) static COMPONENT_BRIDGE: RefCell<Option<ComponentBridge>> = const { RefCell::new(None) };
    /// 主题物化桥。
    #[cfg(feature = "tui")]
    pub(super) static THEME_BRIDGE: RefCell<Option<ThemeBridge>> = const { RefCell::new(None) };
    /// 扩展错误上报器。
    static ERROR_REPORTER: RefCell<Option<ExtensionErrorReporter>> = const { RefCell::new(None) };
}

/// 安装 `ctx` 的 JS 物化桥（runner 单元调用；传 `None` 卸载）。
pub fn set_context_bridge(bridge: Option<ContextBridge>) {
    CONTEXT_BRIDGE.with(|slot| *slot.borrow_mut() = bridge);
}

/// 安装 JS 值的组件物化桥（ui 单元调用；传 `None` 卸载）。
#[cfg(feature = "tui")]
pub fn set_component_bridge(bridge: Option<ComponentBridge>) {
    COMPONENT_BRIDGE.with(|slot| *slot.borrow_mut() = bridge);
}

/// 安装工具 `ctx` 物化桥（runner 单元调用；传 `None` 卸载）。
pub fn set_tool_context_bridge(bridge: Option<ToolContextBridge>) {
    TOOL_CONTEXT_BRIDGE.with(|slot| *slot.borrow_mut() = bridge);
}

/// 安装命令 `ctx` 物化桥（runner 单元调用；传 `None` 卸载）。
pub fn set_command_context_bridge(bridge: Option<CommandContextBridge>) {
    COMMAND_CONTEXT_BRIDGE.with(|slot| *slot.borrow_mut() = bridge);
}

/// 安装主题物化桥（ui 单元调用；传 `None` 卸载）。
#[cfg(feature = "tui")]
pub fn set_theme_bridge(bridge: Option<ThemeBridge>) {
    THEME_BRIDGE.with(|slot| *slot.borrow_mut() = bridge);
}

/// 安装扩展错误上报器（runner 单元调用；传 `None` 卸载）。
pub fn set_extension_error_reporter(reporter: Option<ExtensionErrorReporter>) {
    ERROR_REPORTER.with(|slot| *slot.borrow_mut() = reporter);
}

/// 把 handler 错误交给已安装的上报器；未安装时退回 `tracing::error!`（与旧行为一致）。
pub(super) fn report_extension_error(report: ExtensionErrorReport) {
    let reporter = ERROR_REPORTER.with(|slot| slot.borrow().clone());
    match reporter {
        Some(reporter) => reporter(report),
        None => tracing::error!(
            target: super::LOG_TARGET,
            "Extension \"{}\" error: {}",
            report.extension_path,
            report.error
        ),
    }
}
