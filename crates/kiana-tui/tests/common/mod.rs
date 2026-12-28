//! 共享测试终端：`packages/tui/test/virtual-terminal.ts` 的 Rust 等价物。
//!
//! 字节捕获与 ANSI 清洗在 `kiana-test-support` 的 `terminal` 模块；这里只保留实现
//! `kiana_tui::terminal_colors::Terminal` 的薄壳，所有方法委托给内层的
//! [`kiana_test_support::terminal::TestTerminal`]，不再另写一份。
//!
//! 与 TS 的差异：没有终端模拟，因此没有"屏幕内容"概念；测试断言的是原始输出。

#![allow(
    dead_code,
    reason = "共享测试基础设施：各测试 crate 只用到自己需要的部分"
)]

use std::ops::{Deref, DerefMut};

use kiana_test_support::terminal::TestTerminal as CaptureTerminal;
use kiana_tui::terminal_colors::{ProgramStatus, Terminal};

/// 捕获写入的测试终端（`kiana_tui::terminal_colors::Terminal` 的薄壳）。
pub struct TestTerminal {
    inner: CaptureTerminal,
}

impl TestTerminal {
    /// 80x24 的默认尺寸（与 TS 的 `new VirtualTerminal()` 一致）。
    pub fn new() -> Self {
        TestTerminal {
            inner: CaptureTerminal::new(),
        }
    }

    /// 指定尺寸。
    pub fn with_size(columns: usize, rows: usize) -> Self {
        TestTerminal {
            inner: CaptureTerminal::with_size(columns, rows),
        }
    }
}

impl Default for TestTerminal {
    fn default() -> Self {
        TestTerminal::new()
    }
}

impl Deref for TestTerminal {
    type Target = CaptureTerminal;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for TestTerminal {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Terminal for TestTerminal {
    fn restore_on_exit(&mut self, before: &str, after: &str) {
        self.inner.restore_on_exit(before, after);
    }

    fn start(&mut self, on_input: Box<dyn FnMut(&str)>, on_resize: Box<dyn FnMut()>) {
        self.inner.start(on_input, on_resize);
    }

    fn stop(&mut self) {
        self.inner.stop();
    }

    fn drain_input(
        &mut self,
        max_ms: u64,
        idle_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> {
        self.inner.drain_input(max_ms, idle_ms)
    }

    fn write(&mut self, data: &str) {
        self.inner.write(data);
    }

    fn columns(&self) -> usize {
        self.inner.columns()
    }

    fn rows(&self) -> usize {
        self.inner.rows()
    }

    fn kitty_protocol_active(&self) -> bool {
        self.inner.kitty_protocol_active()
    }

    fn move_by(&mut self, lines: isize) {
        self.inner.move_by(lines);
    }

    fn hide_cursor(&mut self) {
        self.inner.hide_cursor();
    }

    fn show_cursor(&mut self) {
        self.inner.show_cursor();
    }

    fn clear_line(&mut self) {
        self.inner.clear_line();
    }

    fn clear_from_cursor(&mut self) {
        self.inner.clear_from_cursor();
    }

    fn clear_screen(&mut self) {
        self.inner.clear_screen();
    }

    fn set_title(&mut self, title: &str) {
        self.inner.set_title(title);
    }

    fn set_progress(&mut self, active: bool) {
        self.inner.set_progress(active);
    }

    fn set_program_status(&mut self, status: &ProgramStatus) {
        self.inner.set_program_status(status);
    }
}

/// 把写入流里可见的文本行取出来（去掉 ANSI/OSC/APC 与 `\r`，按 `\n` 切分）。
pub use kiana_test_support::terminal::visible_output_lines;
