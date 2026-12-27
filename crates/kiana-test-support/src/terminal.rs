//! 假终端：捕获写入字节流的 `TestTerminal`，以及把输出还原成可见文本行的
//! [`visible_output_lines`]。
//!
//! 从 `crates/kiana-tui/tests/common/mod.rs` 迁来的通用字节捕获，不依赖 `kiana-tui`：
//! 那边的 `common::TestTerminal` 是只实现 `kiana_tui::Terminal` 的薄壳，全部委托到这里。
//!
//! 当前没有 VT 仿真器：断言的是原始输出。屏幕观察接口 [`TestTerminal::screen_lines`]
//! 留给 #528 接 `vt100`，在那之前它只是「按 `\n` 切开的可见文本行」。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// `start` 注册的输入回调。
type InputHandler = Box<dyn FnMut(&str)>;
/// `start` 注册的 resize 回调。
type ResizeHandler = Box<dyn FnMut()>;

/// 捕获写入的测试终端。
pub struct TestTerminal {
    columns: usize,
    rows: usize,
    /// 累计写入的字节流。
    pub output: Rc<RefCell<String>>,
    input_handler: Option<InputHandler>,
    resize_handler: Option<ResizeHandler>,
    started: bool,
    stopped: bool,
    /// 光标可见性：`hide_cursor` 置 false，`show_cursor` 置 true；共享给测试观察。
    cursor_visible: Rc<Cell<bool>>,
    /// `restore_on_exit(before, after)` 的调用记录。
    restore_calls: Rc<RefCell<Vec<(String, String)>>>,
}

impl TestTerminal {
    /// 80x24 的默认尺寸。
    pub fn new() -> Self {
        TestTerminal::with_size(80, 24)
    }

    /// 指定尺寸。
    pub fn with_size(columns: usize, rows: usize) -> Self {
        TestTerminal {
            columns,
            rows,
            output: Rc::new(RefCell::new(String::new())),
            input_handler: None,
            resize_handler: None,
            started: false,
            stopped: false,
            cursor_visible: Rc::new(Cell::new(true)),
            restore_calls: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// `restore_on_exit` 的调用记录（按调用顺序）。
    pub fn restore_calls(&self) -> Vec<(String, String)> {
        self.restore_calls.borrow().clone()
    }

    /// 共享的 `restore_on_exit` 记录（供 `TuiBase` 之外的观察者读取）。
    pub fn restore_calls_handle(&self) -> Rc<RefCell<Vec<(String, String)>>> {
        Rc::clone(&self.restore_calls)
    }

    /// 共享的光标可见性句柄。
    pub fn cursor_visible_handle(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.cursor_visible)
    }

    /// 共享输出缓冲（供 `TuiBase` 之外的观察者读取）。
    pub fn output_handle(&self) -> Rc<RefCell<String>> {
        Rc::clone(&self.output)
    }

    /// 取出并清空累计输出。
    pub fn take_output(&self) -> String {
        std::mem::take(&mut *self.output.borrow_mut())
    }

    /// 当前累计输出（不清空）。
    pub fn output(&self) -> String {
        self.output.borrow().clone()
    }

    /// 当前输出的可见文本行（去掉转义序列与 `\r`）。
    pub fn screen_lines(&self) -> Vec<String> {
        visible_output_lines(&self.output())
    }

    /// `sendInput(data)`：触发输入回调。
    pub fn send_input(&mut self, data: &str) {
        if let Some(handler) = self.input_handler.as_mut() {
            handler(data);
        }
    }

    /// `resize(columns, rows)`：改尺寸并触发 resize 回调。
    pub fn resize(&mut self, columns: usize, rows: usize) {
        self.columns = columns;
        self.rows = rows;
        if let Some(handler) = self.resize_handler.as_mut() {
            handler();
        }
    }

    /// 是否调用过 `start`。
    pub fn is_started(&self) -> bool {
        self.started
    }

    /// 是否调用过 `stop`。
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// 记录一次 `restore_on_exit(before, after)` 调用。
    pub fn restore_on_exit(&mut self, before: &str, after: &str) {
        self.restore_calls
            .borrow_mut()
            .push((before.to_string(), after.to_string()));
    }

    /// 注册回调并标记已启动；写 `\x1b[?2004h` 开启 bracketed paste。
    pub fn start(&mut self, on_input: Box<dyn FnMut(&str)>, on_resize: Box<dyn FnMut()>) {
        self.input_handler = Some(on_input);
        self.resize_handler = Some(on_resize);
        self.started = true;
        self.write("\x1b[?2004h");
    }

    /// 写 `\x1b[?2004l`，清掉回调并标记已停止。
    pub fn stop(&mut self) {
        self.write("\x1b[?2004l");
        self.input_handler = None;
        self.resize_handler = None;
        self.stopped = true;
    }

    /// 读输入：测试终端立即返回。
    pub fn drain_input(
        &mut self,
        _max_ms: u64,
        _idle_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> {
        Box::pin(async {})
    }

    /// 把 `data` 追加到累计输出。
    pub fn write(&mut self, data: &str) {
        self.output.borrow_mut().push_str(data);
    }

    /// 当前列数。
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// 当前行数。
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// 测试终端恒为 true。
    pub fn kitty_protocol_active(&self) -> bool {
        true
    }

    /// 上/下移光标，写对应的 CSI。
    pub fn move_by(&mut self, lines: isize) {
        if lines > 0 {
            self.write(&format!("\x1b[{lines}B"));
        } else if lines < 0 {
            self.write(&format!("\x1b[{}A", lines.unsigned_abs()));
        }
    }

    /// 隐藏光标：记录状态并写 `\x1b[?25l`。
    pub fn hide_cursor(&mut self) {
        self.cursor_visible.set(false);
        self.write("\x1b[?25l");
    }

    /// 显示光标：记录状态并写 `\x1b[?25h`。
    pub fn show_cursor(&mut self) {
        self.cursor_visible.set(true);
        self.write("\x1b[?25h");
    }

    /// 清行。
    pub fn clear_line(&mut self) {
        self.write("\x1b[K");
    }

    /// 从光标处清到行尾。
    pub fn clear_from_cursor(&mut self) {
        self.write("\x1b[J");
    }

    /// 清屏并回到左上角。
    pub fn clear_screen(&mut self) {
        self.write("\x1b[2J\x1b[H");
    }

    /// 设置窗口标题。
    pub fn set_title(&mut self, title: &str) {
        self.write(&format!("\x1b]0;{title}\x07"));
    }

    /// 设置进度：测试终端不记录。
    pub fn set_progress(&mut self, _active: bool) {}

    /// 设置程序状态：测试终端不记录。
    pub fn set_program_status<T>(&mut self, _status: &T) {}
}

impl Default for TestTerminal {
    fn default() -> Self {
        TestTerminal::new()
    }
}

/// 从 `pos` 起的转义序列长度，无法识别时为 0。
///
/// CSI（`ESC [`）按 ECMA-48 收：参数字节 0x30..=0x3F、中间字节 0x20..=0x2F、终字节
/// 0x40..=0x7E。OSC(`ESC ]`) 与 APC(`ESC _`) 只认 BEL 或 `ESC \`。
fn ansi_code_length(s: &str, pos: usize) -> usize {
    let bytes = s.as_bytes();
    if pos >= bytes.len() || bytes[pos] != 0x1B {
        return 0;
    }
    match bytes.get(pos + 1).copied() {
        Some(b'[') => {
            let mut j = pos + 2;
            while j < bytes.len() && (0x30..=0x3F).contains(&bytes[j]) {
                j += 1;
            }
            while j < bytes.len() && (0x20..=0x2F).contains(&bytes[j]) {
                j += 1;
            }
            if j < bytes.len() && (0x40..=0x7E).contains(&bytes[j]) {
                j + 1 - pos
            } else {
                0
            }
        }
        Some(b']') | Some(b'_') => {
            for j in pos + 2..bytes.len() {
                if bytes[j] == 0x07 {
                    return j + 1 - pos;
                }
                if bytes[j] == 0x1B && bytes.get(j + 1) == Some(&b'\\') {
                    return j + 2 - pos;
                }
            }
            0
        }
        _ => 0,
    }
}

/// 去掉可识别的 ANSI/OSC/APC，保留其余字节。
fn strip_terminal_sequences(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut result = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        let length = ansi_code_length(s, i);
        if length > 0 {
            i += length;
            continue;
        }
        let ch = s[i..].chars().next().expect("i is a char boundary");
        result.push(ch);
        i += ch.len_utf8();
    }
    result
}

/// 把写入流里可见的文本行取出来（去掉 ANSI/OSC/APC 与 `\r`，按 `\n` 切分）。
pub fn visible_output_lines(output: &str) -> Vec<String> {
    strip_terminal_sequences(output)
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_and_stop_write_bracketed_paste_sequences() {
        let mut terminal = TestTerminal::new();
        terminal.start(Box::new(|_| {}), Box::new(|| {}));
        assert!(terminal.is_started());
        assert!(terminal.output().contains("\x1b[?2004h"));
        terminal.stop();
        assert!(terminal.is_stopped());
        assert!(terminal.output().contains("\x1b[?2004l"));
    }

    #[test]
    fn cursor_visibility_is_recorded_and_stripped() {
        let mut terminal = TestTerminal::new();
        terminal.hide_cursor();
        assert!(!terminal.cursor_visible_handle().get());
        terminal.show_cursor();
        assert!(terminal.cursor_visible_handle().get());
        assert!(terminal.screen_lines().iter().all(|line| line.is_empty()));
    }

    #[test]
    fn move_by_writes_csi_sequences_that_strip_cleanly() {
        let mut terminal = TestTerminal::new();
        terminal.move_by(3);
        terminal.move_by(-2);
        terminal.write("x");
        assert_eq!(terminal.screen_lines(), vec!["x".to_string()]);
    }

    #[test]
    fn set_title_and_apc_are_stripped() {
        assert_eq!(
            visible_output_lines("a\x1b]0;title\x07b\x1b_apc\x1b\\c"),
            vec!["abc".to_string()]
        );
    }

    #[test]
    fn ansi_sgr_with_parameters_is_stripped() {
        assert_eq!(
            visible_output_lines("\x1b[38;5;196mred\x1b[0m\nnext"),
            vec!["red".to_string(), "next".to_string()]
        );
    }

    #[test]
    fn csi_parameter_and_intermediate_bytes_are_recognized() {
        // 带中间字节的 CSI（如 `\x1b[1 q` 设光标形状）也要整段吞掉。
        assert_eq!(visible_output_lines("a\x1b[1 qb"), vec!["ab".to_string()]);
        assert_eq!(ansi_code_length("\x1b[1 q", 0), 5);
    }
}
