use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, JsLifetime, Object, Value};

use crate::engine::EngineResult;

use super::adapter::{value_to_json, with_active_ctx};
use super::values::opt_value;

// ===========================================================================
// 终端代理（Editor 只需要 terminal.rows 与 requestRender）
// ===========================================================================

thread_local! {
    /// `BridgeTerminal` 使用的终端尺寸（默认 `(24, 80)`）。
    ///
    /// 只有 `host_terminal` 无法识别宿主实现时才读到这里；`TuiMainScreen`/`TuiAltScreen`
    /// 会通过 `terminal()` 提供真实终端。宿主要覆盖这条回退路径时调用
    /// [`set_terminal_size`]。
    static TERMINAL_SIZE: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((24, 80)) };
}

/// 设置 `BridgeTerminal` 回退使用的终端尺寸。
///
/// 参数顺序是 `(rows, columns)`，与 [`terminal_size`] 和 `BridgeTerminal::rows`/`columns`
/// 一致。只在宿主的 `Tui` 实现无法被 `host_terminal` 识别时才会被 Editor 读到。
pub fn set_terminal_size(rows: usize, columns: usize) {
    TERMINAL_SIZE.with(|size| size.set((rows, columns)));
}

/// 读取 `BridgeTerminal` 回退使用的终端尺寸 `(rows, columns)`。
pub fn terminal_size() -> (usize, usize) {
    TERMINAL_SIZE.with(|size| size.get())
}

/// `kiana_tui::Terminal` 的最小实现：`rows`/`columns` 来自线程局部的 [`TERMINAL_SIZE`]，
/// `kitty_protocol_active` 委托给进程级检测，其余方法都是 no-op（不写终端、不读输入）。
pub(super) struct BridgeTerminal;

impl kiana_tui::Terminal for BridgeTerminal {
    fn start(&mut self, _on_input: Box<dyn FnMut(&str)>, _on_resize: Box<dyn FnMut()>) {}
    fn stop(&mut self) {}
    fn drain_input(
        &mut self,
        _max_ms: u64,
        _idle_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> {
        Box::pin(async {})
    }
    fn write(&mut self, _data: &str) {}
    fn columns(&self) -> usize {
        terminal_size().1
    }
    fn rows(&self) -> usize {
        terminal_size().0
    }
    fn kitty_protocol_active(&self) -> bool {
        kiana_tui::is_kitty_protocol_active()
    }
    fn move_by(&mut self, _lines: isize) {}
    fn hide_cursor(&mut self) {}
    fn show_cursor(&mut self) {}
    fn clear_line(&mut self) {}
    fn clear_from_cursor(&mut self) {}
    fn clear_screen(&mut self) {}
    fn set_title(&mut self, _title: &str) {}
    fn set_progress(&mut self, _active: bool) {}
    fn set_program_status(&mut self, _status: &kiana_tui::ProgramStatus) {}
}

// ===========================================================================
// 终端对象（`tui.terminal`）
// ===========================================================================

/// `TUI.terminal`（TS `interface Terminal` 的运行期面）。
///
/// TS 的 `TuiBase.terminal` 是公开字段，扩展用它读取实时行列、写终端、设置标题等。
/// Rust 侧包裹宿主的 [`kiana_tui::Terminal`] 句柄（[`Tui`](kiana_tui::tui::Tui) trait 不暴露终端，见
/// `host_terminal`）；没有宿主终端时退回静态尺寸的 `BridgeTerminal`。
///
/// 未实现 `start` 的输入/尺寸回调（JS 无法提供 Rust 的 `Terminal::start` 需要的两个
/// 闭包），保留为 no-op，见报告剩余缺口。
#[derive(Trace, JsLifetime)]
#[rquickjs::class(rename = "Terminal")]
pub struct JsTerminal {
    #[qjs(skip_trace)]
    inner: Option<Rc<RefCell<Box<dyn kiana_tui::Terminal>>>>,
}

impl JsTerminal {
    /// 用宿主终端句柄构造（`tui.terminal` 读取时使用）。
    pub(super) fn from_terminal(terminal: Rc<RefCell<Box<dyn kiana_tui::Terminal>>>) -> Self {
        JsTerminal {
            inner: Some(terminal),
        }
    }

    /// 只读访问宿主终端；`inner` 为 `None`（`new Terminal()` 造出的空壳实例）时返回
    /// `None`，只读成员因此落到各自的默认值（`columns` → 80、`rows` → 24）。
    fn read<R>(&self, f: impl FnOnce(&dyn kiana_tui::Terminal) -> R) -> Option<R> {
        let terminal = self.inner.as_ref()?.borrow();
        Some(f(terminal.as_ref()))
    }

    /// 可变访问宿主终端；空壳实例下返回 `None`，调用方的写操作因此静默跳过。
    fn with_terminal<R>(&self, f: impl FnOnce(&mut dyn kiana_tui::Terminal) -> R) -> Option<R> {
        let mut terminal = self.inner.as_ref()?.borrow_mut();
        Some(f(terminal.as_mut()))
    }
}

#[rquickjs::methods]
impl JsTerminal {
    /// 原生构造器不对外开放（由 `tui.terminal` 提供实例）。
    #[qjs(constructor)]
    fn new() -> EngineResult<Self> {
        Ok(JsTerminal { inner: None })
    }

    /// `columns`（实时）。
    #[qjs(get, rename = "columns")]
    fn columns(&self) -> f64 {
        self.read(|terminal| terminal.columns()).unwrap_or(80) as f64
    }

    /// `rows`（实时）。
    #[qjs(get, rename = "rows")]
    fn rows(&self) -> f64 {
        self.read(|terminal| terminal.rows()).unwrap_or(24) as f64
    }

    /// `kittyProtocolActive`。
    #[qjs(get, rename = "kittyProtocolActive")]
    fn kitty_protocol_active(&self) -> bool {
        self.read(|terminal| terminal.kitty_protocol_active())
            .unwrap_or(false)
    }

    /// `write(data)`。
    #[qjs(rename = "write")]
    fn write(&self, data: String) {
        self.with_terminal(|terminal| terminal.write(&data));
    }

    /// `moveBy(lines)`。
    #[qjs(rename = "moveBy")]
    fn move_by(&self, lines: f64) {
        let lines = if lines.is_finite() {
            lines.trunc() as isize
        } else {
            0
        };
        self.with_terminal(|terminal| terminal.move_by(lines));
    }

    /// `hideCursor()`。
    #[qjs(rename = "hideCursor")]
    fn hide_cursor(&self) {
        self.with_terminal(|terminal| terminal.hide_cursor());
    }

    /// `showCursor()`。
    #[qjs(rename = "showCursor")]
    fn show_cursor(&self) {
        self.with_terminal(|terminal| terminal.show_cursor());
    }

    /// `clearLine()`。
    #[qjs(rename = "clearLine")]
    fn clear_line(&self) {
        self.with_terminal(|terminal| terminal.clear_line());
    }

    /// `clearFromCursor()`。
    #[qjs(rename = "clearFromCursor")]
    fn clear_from_cursor(&self) {
        self.with_terminal(|terminal| terminal.clear_from_cursor());
    }

    /// `clearScreen()`。
    #[qjs(rename = "clearScreen")]
    fn clear_screen(&self) {
        self.with_terminal(|terminal| terminal.clear_screen());
    }

    /// `setTitle(title)`。
    #[qjs(rename = "setTitle")]
    fn set_title(&self, title: String) {
        self.with_terminal(|terminal| terminal.set_title(&title));
    }

    /// `setProgress(active)`。
    #[qjs(rename = "setProgress")]
    fn set_progress(&self, active: bool) {
        self.with_terminal(|terminal| terminal.set_progress(active));
    }

    /// `setProgramStatus(status)`。
    ///
    /// 参数转成 JSON 后反序列化为 `kiana_tui::ProgramStatus`；形状不对或字段缺失时静默
    /// 忽略（不抛错），`undefined`/`null` 直接返回。
    #[qjs(rename = "setProgramStatus")]
    fn set_program_status<'js>(&self, ctx: Ctx<'js>, status: Opt<Value<'js>>) -> EngineResult<()> {
        with_active_ctx(ctx.clone(), || {
            let Some(status) = opt_value(&status) else {
                return Ok(());
            };
            let parsed: Option<kiana_tui::ProgramStatus> = value_to_json(&ctx, status)
                .ok()
                .and_then(|json| serde_json::from_value(json).ok());
            if let Some(status) = parsed {
                self.with_terminal(|terminal| terminal.set_program_status(&status));
            }
            Ok(())
        })
    }

    /// `stop()`。
    #[qjs(rename = "stop")]
    fn stop(&self) {
        self.with_terminal(|terminal| terminal.stop());
    }

    /// `start(...)`：TS 的输入/尺寸回调无法从 JS 侧提供，保留为 no-op。
    #[qjs(rename = "start")]
    fn start(&self) {}

    /// `restoreOnExit(before, after)`。
    #[qjs(rename = "restoreOnExit")]
    fn restore_on_exit(&self, before: String, after: String) {
        self.with_terminal(|terminal| terminal.restore_on_exit(&before, &after));
    }

    /// `drainInput(maxMs?, idleMs?)`：返回已完成的 Promise。
    ///
    /// Rust 的 [`kiana_tui::Terminal::drain_input`] 需要把 `&mut` 借用跨进 future，同步方法里
    /// 无法驱动；TS 只在退出流程里 `await` 它，这里立即完成（见报告剩余缺口）。
    #[qjs(rename = "drainInput")]
    fn drain_input<'js>(
        &self,
        ctx: Ctx<'js>,
        _max_ms: Opt<Value<'js>>,
        _idle_ms: Opt<Value<'js>>,
    ) -> EngineResult<Value<'js>> {
        with_active_ctx(ctx.clone(), || {
            let promise: Object = ctx.globals().get("Promise")?;
            let resolve: Function = promise.get("resolve")?;
            resolve.call((promise,))
        })
    }
}
