//! 给模型看的命令输出清理（#422）。
//!
//! `bash` 工具与 `bash_executor` 在把命令输出交给模型前调用 `clean_command_output`，
//! 只做一次清理：
//!
//! - 去掉 ANSI 颜色码与除 `\n`、`\t` 外的控制字符，中文、表情和普通换行保持原样；
//! - 进度条用 `\r` 覆盖同一行时只保留最后一次状态；
//! - 二进制输出（含 NUL，或控制字符/替换字符占比过高）换成一句说明，写明大小和存成文件
//!   查看的方法；
//! - 连续重复 `REPEATED_LINE_THRESHOLD` 次及以上的非空行合并成一行，并注明重复次数。
//!
//! 终端界面、`structuredContent` 与完整输出临时文件不经过这里：它们保留清理前的原文，
//! 界面继续由主题给输出上色。
//!
//! 用时与超时文案也在这里生成：`format_elapsed_note` 用于超过
//! `ELAPSED_NOTE_THRESHOLD` 的命令，`timeout_hint` 接在已有的超时状态行之后。

use std::time::Duration;

use kiana_core::ansi::strip_ansi;

use crate::truncate::format_size;

/// 连续重复达到这个次数才合并。
const REPEATED_LINE_THRESHOLD: usize = 3;

/// 超过这个时长才在结果里写明用时。
const ELAPSED_NOTE_THRESHOLD: Duration = Duration::from_secs(1);

/// 超时状态行之后追加的提示：可以加长限时或放到后台。
const TIMEOUT_HINT: &str = "Increase the timeout parameter or run the command in the background (background=true) if it needs more time.";

/// 超时提示文案。
pub(crate) fn timeout_hint() -> &'static str {
    TIMEOUT_HINT
}

/// 运行超过 1 秒时返回用时说明，否则返回 `None`。
pub(crate) fn format_elapsed_note(elapsed: Duration) -> Option<String> {
    if elapsed <= ELAPSED_NOTE_THRESHOLD {
        return None;
    }
    Some(format!("Command took {:.1} seconds", elapsed.as_secs_f64()))
}

/// 清理命令输出，返回给模型看的文本。
///
/// `raw_size_bytes` 是完整原始输出的大小，用于二进制说明；`saved_path` 是已经落盘的完整
/// 输出路径（没有则为 `None`，说明里改为提示重定向到文件查看）。
pub(crate) fn clean_command_output(
    raw: &str,
    raw_size_bytes: usize,
    saved_path: Option<&str>,
) -> String {
    if is_binary_output(raw) {
        return binary_output_notice(raw_size_bytes, saved_path);
    }
    let stripped = strip_control_and_ansi(raw);
    let progressed = collapse_carriage_returns(&stripped);
    collapse_repeated_lines(&progressed)
}

/// 二进制输出说明：写明大小和查看方式。
pub(crate) fn binary_output_notice(size_bytes: usize, saved_path: Option<&str>) -> String {
    let size = format_size(size_bytes as u64);
    match saved_path {
        Some(path) if !path.is_empty() => format!(
            "Binary output ({size}) was not shown as text. Full output was saved to {path}; open that file to inspect it."
        ),
        _ => format!(
            "Binary output ({size}) was not shown as text. Save it to a file and open it to inspect it (for example, redirect the command output with `> file`)."
        ),
    }
}

/// 一段输出的二进制统计，供流式执行器跨块累计。
#[derive(Default)]
pub(crate) struct BinaryOutputStats {
    total_chars: usize,
    suspicious_chars: usize,
    has_nul: bool,
}

impl BinaryOutputStats {
    pub(crate) fn add(&mut self, raw: &str) {
        let text = strip_ansi(raw);
        for ch in text.chars() {
            self.total_chars += 1;
            if ch == '\0' {
                self.has_nul = true;
            }
            if is_disallowed_control(ch) || ch == '\u{FFFD}' {
                self.suspicious_chars += 1;
            }
        }
    }

    pub(crate) fn is_binary(&self) -> bool {
        self.has_nul
            || (self.suspicious_chars >= 2 && self.suspicious_chars * 5 >= self.total_chars)
    }
}

/// 判断输出是否像二进制/乱码。
///
/// 先去掉 ANSI 序列（颜色码里的 ESC 是控制字符，不能算进二进制比例），再检查：
/// - 出现 NUL（`\0`）直接视为二进制；
/// - 其余不允许的控制字符与替换字符 `U+FFFD` 合计至少 2 个且占比达到 20%。
///
/// 单个响铃、退格或结尾不完整的 UTF-8（单个 `U+FFFD`）仍按普通文本处理，只删掉控制字符。
pub(crate) fn is_binary_output(raw: &str) -> bool {
    let mut stats = BinaryOutputStats::default();
    stats.add(raw);
    stats.is_binary()
}

/// 除 `\n`、`\r`、`\t` 外的控制字符（含 DEL 与 C1 控制字符）。
fn is_disallowed_control(ch: char) -> bool {
    ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')
}

/// 去掉 ANSI 序列与不允许的控制字符；保留 `\n`、`\r`、`\t` 供后续进度条处理。
pub(crate) fn strip_control_and_ansi(raw: &str) -> String {
    let stripped = strip_ansi(raw);
    let mut output = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        if !is_disallowed_control(ch) {
            output.push(ch);
        }
    }
    output
}

/// 把 `\r` 覆盖的行折叠成最后一次状态，并归一 `\r\n`。
pub(crate) fn collapse_carriage_returns(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(|line| {
            if line.contains('\r') {
                // 终端里 `\r` 把光标移回行首，后面的内容覆盖前面的状态；保留最后一个非空
                // 片段（结尾的 `\r` 后面是空片段）。
                line.rsplit('\r')
                    .find(|part| !part.is_empty())
                    .unwrap_or("")
                    .to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    lines.join("\n")
}

/// 连续重复的非空行合并成一行，并在行尾注明重复次数。
fn collapse_repeated_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut output: Vec<String> = Vec::with_capacity(lines.len());
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        let mut end = index + 1;
        while end < lines.len() && lines[end] == line {
            end += 1;
        }
        let count = end - index;
        if count >= REPEATED_LINE_THRESHOLD && !line.trim().is_empty() {
            output.push(format!("{line} (repeated {count} times)"));
        } else {
            for _ in 0..count {
                output.push(line.to_string());
            }
        }
        index = end;
    }
    output.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(raw: &str) -> String {
        clean_command_output(raw, raw.len(), None)
    }

    #[test]
    fn strips_ansi_and_control_characters_but_keeps_unicode() {
        assert_eq!(clean("\x1b[31mred\x1b[0m plain\n"), "red plain\n");
        assert_eq!(
            clean("a\x07bcdefghij\x08klmnopqrst\x7fuvwxyz\u{0085}0123456789\tf\n"),
            "abcdefghijklmnopqrstuvwxyz0123456789\tf\n"
        );
        assert_eq!(clean("中文 表情 😀\n第二行\n"), "中文 表情 😀\n第二行\n");
        let text = clean("\x1b[32m绿色\x1b[0m ✅\n");
        assert!(
            !text
                .chars()
                .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
        );
        assert_eq!(text, "绿色 ✅\n");
    }

    #[test]
    fn progress_bar_keeps_only_the_last_state() {
        assert_eq!(
            clean("progress 10%\rprogress 50%\rprogress 100%\n"),
            "progress 100%\n"
        );
        assert_eq!(clean("step 1\r\nstep 2\r\n"), "step 1\nstep 2\n");
        assert_eq!(clean("loading\rdone\r"), "done");
        assert_eq!(
            clean("\x1b[2K\rworking 10%\x1b[2K\rworking 90%\n"),
            "working 90%\n"
        );
        assert_eq!(clean("a\rb\nc\rd\n"), "b\nd\n");
    }

    #[test]
    fn binary_output_becomes_a_notice_with_size_and_how_to_view() {
        let raw = "\0A\x01B\tC";
        let notice = clean_command_output(raw, raw.len(), None);
        assert_eq!(
            notice,
            "Binary output (6B) was not shown as text. Save it to a file and open it to inspect it (for example, redirect the command output with `> file`)."
        );
        assert!(!notice.chars().any(|ch| ch.is_control()));
        assert_eq!(
            binary_output_notice(2048, Some("/tmp/kiana-bash-abc.log")),
            "Binary output (2.0KB) was not shown as text. Full output was saved to /tmp/kiana-bash-abc.log; open that file to inspect it."
        );
    }

    #[test]
    fn replacement_characters_only_count_as_binary_when_dense() {
        assert_eq!(clean("ok\u{FFFD}"), "ok\u{FFFD}");
        let dense = "\u{FFFD}\u{FFFD}\u{FFFD}";
        assert!(clean_command_output(dense, dense.len(), None).starts_with("Binary output"));
    }

    #[test]
    fn repeated_lines_are_merged_with_count() {
        assert_eq!(clean("same\nsame\nsame\n"), "same (repeated 3 times)\n");
        assert_eq!(clean("same\nsame\n"), "same\nsame\n");
        assert_eq!(
            clean("a\nb\nb\nb\nc\nc\nc\nc\nd\n"),
            "a\nb (repeated 3 times)\nc (repeated 4 times)\nd\n"
        );
        // 空行不合并。
        assert_eq!(clean("a\n\n\n\nb\n"), "a\n\n\n\nb\n");
        assert_eq!(
            clean("x\nx\nx\nother\nx\nx\nx\n"),
            "x (repeated 3 times)\nother\nx (repeated 3 times)\n"
        );
    }

    #[test]
    fn clean_output_has_no_disallowed_control_characters() {
        let raw = "\x1b[31m彩色\x1b[0m\r\nsame\nsame\nsame\n\x07end\n";
        let text = clean(raw);
        assert!(
            !text
                .chars()
                .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
        );
        assert_eq!(text, "彩色\nsame (repeated 3 times)\nend\n");
    }

    #[test]
    fn elapsed_note_only_appears_after_one_second() {
        assert_eq!(format_elapsed_note(Duration::from_millis(999)), None);
        assert_eq!(format_elapsed_note(Duration::from_secs(1)), None);
        assert_eq!(
            format_elapsed_note(Duration::from_millis(1_001)),
            Some("Command took 1.0 seconds".to_string())
        );
        assert_eq!(
            format_elapsed_note(Duration::from_millis(1_600)),
            Some("Command took 1.6 seconds".to_string())
        );
    }

    #[test]
    fn timeout_hint_mentions_longer_timeout_and_background() {
        let hint = timeout_hint();
        assert!(hint.contains("timeout"));
        assert!(hint.contains("background=true"));
    }
}
