//! 按帮助模板排版内置与扩展选项。列宽按 UTF-16 单元补齐，输出风格由调用方选择。

use crate::cli::setup::{Output, Style};
use kiana_ext_api::types::{ExtensionFlag, FlagType};

/// 按 UTF-16 码元长度补空格（JS `String.prototype.padEnd`）。
///
/// 必须按 UTF-16 而不是 Rust 的 `char` 计数：JS 的 `String.length` 统计 UTF-16 码元，
/// 一个 emoji 计 2，CJK 字符计 1；否则含非 BMP 字符的帮助/模型表格会和 TS 的列宽不一致。
/// 长度已达到 `width` 时原样返回（不截断）。`pad_end_utf16` 同时供本文件的帮助文本与
/// `cli/list_models` 的表格对齐使用。
pub(crate) fn pad_end_utf16(text: &str, width: usize) -> String {
    let length = text.encode_utf16().count();
    if length >= width {
        return text.to_string();
    }
    let mut padded = text.to_string();
    padded.push_str(&" ".repeat(width - length));
    padded
}

/// 帮助文本主体（`${...}` 由调用方替换；`{resource}` 等业务花括号保持原样）。
const HELP_TEMPLATE: &str = include_str!("help_template.txt");
const REFERENCE: &str = include_str!("help_reference.txt");

/// 构造扩展段文本（`extensionFlags && extensionFlags.length > 0` 时非空）。
///
/// 每行：两个空格 + `--<name>`（`FlagType::String` 追加 ` <value>`），按 UTF-16 长度补到
/// 30 列，再接描述；描述缺省时显示注册来源。返回串自带前导与末尾
/// 换行（`\n<title>\n<lines>\n`），插入 `HELP_TEMPLATE` 后正好与前后段落隔开。
/// `None` 与空切片都返回空串（`tests/args.rs` 断言两者输出完全相同）。
fn extension_flags_text(extension_flags: Option<&[ExtensionFlag]>, style: Style) -> String {
    let lines: Vec<String> = extension_flags
        .into_iter()
        .flatten()
        .filter(|flag| flag.name != "plan")
        .map(|flag| {
            let value = if flag.r#type == FlagType::String {
                " <value>"
            } else {
                ""
            };
            let description = flag
                .description
                .clone()
                .unwrap_or_else(|| format!("由 {} 注册", flag.extension_path));
            format!(
                "{}{}",
                pad_end_utf16(&format!("  --{}{}", flag.name, value), 30),
                description
            )
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("\n{}\n{}\n", style.bold("扩展选项"), lines.join("\n"))
}

/// 返回以换行结尾的终端帮助。
///
/// 空切片与 `None` 输出完全相同（Audit §A.3）。
pub fn help_text(extension_flags: Option<&[ExtensionFlag]>) -> String {
    help_text_with_style(extension_flags, Style::detect())
}

/// 指定样式的 [`help_text`]（测试用 `Style::plain()` 消除 TTY 差异）。
///
/// 替换顺序固定：先 `{bold_open}`/`{bold_close}`，再 `{app}`/`{config_dir}`/环境变量名，
/// 最后插入 `{extension_flags_text}`。扩展描述是最后注入的，所以描述文本里即使出现
/// `{app}` 之类的字面量也不会被二次替换（与 TS 先做模板替换、再拼接扩展段的顺序一致）。
/// 模板里的 `{resource}` 等业务花括号没有同名占位符，保持原样。
pub fn help_text_with_style(extension_flags: Option<&[ExtensionFlag]>, style: Style) -> String {
    render_template(HELP_TEMPLATE, extension_flags, style)
}

/// Expanded reference remains accessible even with broken credentials or settings.
pub fn print_full_help() {
    Output::process().write_stdout(&render_template(REFERENCE, None, Style::detect()));
}

fn render_template(
    template: &str,
    extension_flags: Option<&[ExtensionFlag]>,
    style: Style,
) -> String {
    let bold_open = if style.enabled() { "\u{1b}[1m" } else { "" };
    let bold_close = if style.enabled() { "\u{1b}[22m" } else { "" };
    let body = template
        .replace("{bold_open}", bold_open)
        .replace("{bold_close}", bold_close)
        .replace("{app}", kiana_core::config::APP_NAME)
        .replace("{config_dir}", kiana_core::config::CONFIG_DIR_NAME)
        .replace(
            "{env_agent_dir}",
            &pad_end_utf16(kiana_core::config::ENV_AGENT_DIR, 35),
        )
        .replace(
            "{env_session_dir}",
            &pad_end_utf16(kiana_core::config::ENV_SESSION_DIR, 35),
        )
        .replace(
            "{extension_flags_text}",
            &extension_flags_text(extension_flags, style),
        );
    format!("{}\n", body.trim_end())
}

/// `printHelp(extensionFlags?)`：经进程 [`Output`] 写出帮助（单次 `console.log`）。
///
/// 签名与 docs/wiki/reference/spec/ca-cli.md §A.3 冻结契约一致（`Option<&[ExtensionFlag]>`）；需要捕获输出
/// 的调用方用 [`print_help_with_output`]。本函数内部固定使用 [`Output::process`]（真实
/// stdout；被 `output_guard` 接管时写 stderr），不会使用调用方自己的 `Output` 句柄。
pub fn print_help(extension_flags: Option<&[ExtensionFlag]>) {
    print_help_with_output(extension_flags, &Output::process());
}

/// 指定 [`Output`] 的 [`print_help`]（测试/嵌入调用方使用）。
pub fn print_help_with_output(extension_flags: Option<&[ExtensionFlag]>, output: &Output) {
    print_help_with_style(extension_flags, Style::detect(), output);
}

/// 指定 [`Style`] 与 [`Output`] 的 [`print_help`]：测试可用 `Style::plain()` 消除进程
/// 环境（TTY / `FORCE_COLOR`）对 golden 比较的影响。
pub fn print_help_with_style(
    extension_flags: Option<&[ExtensionFlag]>,
    style: Style,
    output: &Output,
) {
    output.write_stdout(&help_text_with_style(extension_flags, style));
}
