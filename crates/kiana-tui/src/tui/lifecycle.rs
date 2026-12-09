use std::cell::RefCell;
use std::rc::Rc;

use super::{TuiBase, TuiStopOptions};

/// `TuiBase` 的 protected 覆写点（TS 里由子类 `override` 的那些方法）。
///
/// TS 的 `TuiAltScreen` / `TuiMainScreen` 通过继承覆写下列钩子；Rust 侧 `TuiBase` 是被持有
/// 的结构体，因此改由宿主注入一个实现本 trait 的对象（[`TuiBase::set_lifecycle_hooks`]）。
/// 默认实现逐条对应 `tui.ts` 的空方法 / 固定返回值。
pub trait TuiLifecycleHooks {
    /// `resetRenderState()`：全量重绘前清空渲染器缓存。
    fn reset_render_state(&mut self) {}
    /// `beforeTerminalStart()`：在 `terminal.start` 之前。
    fn before_terminal_start(&mut self) {}
    /// `afterTerminalStart()`：在 `terminal.start` 之后、`hideCursor` 之前。
    fn after_terminal_start(&mut self) {}
    /// `beforeTerminalStop(options)`：在 `terminal.showCursor` 之前。
    fn before_terminal_stop(&mut self, _options: TuiStopOptions) {}
    /// `afterTerminalStop(options)`：在 `terminal.stop` 之后。
    fn after_terminal_stop(&mut self, _options: TuiStopOptions) {}
    /// `getExitRestorePrefix()`：退出恢复的第一段。
    ///
    /// `base` 是 `TuiBase` 的默认实现（`?2031l` 视通知开关 + `?25h`），即基类的退出恢复前缀；
    /// `tui-alt-screen.ts:431-436` 在它前面拼自己的模式重置。
    fn exit_restore_prefix(&mut self, base: &str) -> String {
        base.to_string()
    }
    /// `getExitRestoreSuffix()`：退出恢复的最后一段（同样接收 `super.…` 的结果）。
    fn exit_restore_suffix(&mut self, base: &str) -> String {
        base.to_string()
    }
}

impl TuiBase {
    /// 安装生命周期钩子（TS 的 `beforeTerminalStart` / `afterTerminalStart` /
    /// `beforeTerminalStop` / `afterTerminalStop` / `getExitRestorePrefix` /
    /// `getExitRestoreSuffix` 覆写点；具体渲染器在构造后调用一次）。
    pub fn set_lifecycle_hooks(&mut self, hooks: Box<dyn TuiLifecycleHooks>) {
        self.hooks = Some(Rc::new(RefCell::new(hooks)));
    }

    pub(super) fn hooks(&self) -> Option<Rc<RefCell<Box<dyn TuiLifecycleHooks>>>> {
        self.hooks.as_ref().map(Rc::clone)
    }

    /// `hideTerminalCursor()`：未 `stop()` 时隐藏终端光标（判定在 [`TuiCore`](super::TuiCore) 里）。
    pub fn hide_terminal_cursor(&self) {
        self.core.borrow().hide_terminal_cursor();
    }

    /// `TuiBase.getExitRestorePrefix()`：`terminalColorSchemeNotificationsEnabled ? "\x1b[?2031l" : ""`
    /// + `"\x1b[?25h"`（TS 里子类覆写时会先调 `super.getExitRestorePrefix()`）。
    fn base_exit_restore_prefix(&self) -> String {
        format!(
            "{}\x1b[?25h",
            if self.terminal_color_scheme_notifications_enabled {
                "\x1b[?2031l"
            } else {
                ""
            }
        )
    }

    /// `getExitRestorePrefix()`：`TuiBase` 默认值 + 子类钩子（`tui-alt-screen.ts:431-436`）。
    pub fn exit_restore_prefix(&mut self) -> String {
        let base = self.base_exit_restore_prefix();
        match self.hooks() {
            Some(hooks) => hooks.borrow_mut().exit_restore_prefix(&base),
            None => base,
        }
    }

    /// `getExitRestoreSuffix()`：`TuiBase` 默认 `""` + 子类钩子（`tui-alt-screen.ts:438-441`）。
    pub fn exit_restore_suffix(&mut self) -> String {
        match self.hooks() {
            Some(hooks) => hooks.borrow_mut().exit_restore_suffix(""),
            None => String::new(),
        }
    }

    /// `exitRestoreHandler`（`tui.ts:578-589`）：进程退出路径的兜底恢复。
    ///
    /// TS 用 `process.on("exit", …)`；Rust 没有全局 exit 事件，由宿主（例如
    /// `kiana-coding-agent` 的启动流程）或测试在进程收尾时调用本方法。行为：
    /// `stopped` 时什么都不做。
    pub fn run_exit_restore_handler(&mut self) {
        if self.stopped.get() {
            return;
        }
        let before = self.exit_restore_prefix();
        let after = self.exit_restore_suffix();
        self.terminal.borrow_mut().restore_on_exit(&before, &after);
    }

    /// 退出处理器当前是否已注册（`process.on("exit", …)` 的挂载状态）。
    pub fn exit_restore_registered(&self) -> bool {
        self.exit_restore_registered
    }

    /// `start()`（`tui.ts:950-966`）：
    /// `stopped=false` → 挂 exit 处理器 → `beforeTerminalStart()` → `terminal.start` →
    /// `afterTerminalStart()` → `hideCursor()` → `?2031h` → `queryCellSize()` → `requestRender()`。
    ///
    /// Rust 没有全局 exit 事件，"挂 exit 处理器"在这里只表示把 `exit_restore_registered`
    /// 置为 true；真正的退出恢复由宿主调用 [`TuiBase::run_exit_restore_handler`] 完成。
    pub fn start(&mut self) {
        self.prepare_start();
        self.start_terminal();
    }

    pub(crate) fn prepare_start(&mut self) {
        self.stopped.set(false);
        // TS：`process.off("exit", h); process.on("exit", h)` —— 重复 start 不会重复挂载。
        self.exit_restore_registered = true;
        self.refresh_mount_state();
        if let Some(hooks) = self.hooks() {
            hooks.borrow_mut().before_terminal_start();
        }
    }

    pub(crate) fn start_terminal(&mut self) {
        let pending_input = Rc::clone(&self.pending_input);
        let render_requested = Rc::clone(&self.render_requested);
        self.paste_wakeup.register_during_start(|| {
            self.terminal.borrow_mut().start(
                Box::new(move |data| pending_input.borrow_mut().push(data.to_string())),
                Box::new(move || render_requested.set(true)),
            );
        });
        if let Some(hooks) = self.hooks() {
            hooks.borrow_mut().after_terminal_start();
        }
        self.terminal.borrow_mut().hide_cursor();
        if self.terminal_color_scheme_notifications_enabled {
            self.terminal.borrow_mut().write("\x1b[?2031h");
        }
        self.query_cell_size();
        self.request_render(false);
    }

    /// `stop(options = {})`（`tui.ts:1006-1017`）：
    /// `stopped=true` → 摘 exit 处理器 → `cancelRenderTimer()` → `?2031l` →
    /// `beforeTerminalStop(options)` → `showCursor()` → `terminal.stop()` → `afterTerminalStop(options)`。
    pub fn stop(&mut self, options: TuiStopOptions) {
        self.stopped.set(true);
        self.exit_restore_registered = false;
        self.cancel_render_timer();
        if self.terminal_color_scheme_notifications_enabled {
            self.terminal.borrow_mut().write("\x1b[?2031l");
        }
        if let Some(hooks) = self.hooks() {
            hooks.borrow_mut().before_terminal_stop(options);
        }
        self.terminal.borrow_mut().show_cursor();
        self.terminal.borrow_mut().stop();
        if let Some(hooks) = self.hooks() {
            hooks.borrow_mut().after_terminal_stop(options);
        }
    }

    /// `setShowHardwareCursor(enabled)`。
    pub fn set_show_hardware_cursor(&mut self, enabled: bool) {
        if self.show_hardware_cursor == enabled {
            return;
        }
        self.show_hardware_cursor = enabled;
        if !self.get_show_hardware_cursor() {
            self.hide_terminal_cursor();
        }
        self.request_render(false);
    }

    /// `setClearOnShrink(enabled)`（**不**触发渲染）。
    pub fn set_clear_on_shrink(&mut self, enabled: bool) {
        self.clear_on_shrink = enabled;
    }
}
