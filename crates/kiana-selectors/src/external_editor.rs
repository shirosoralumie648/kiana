//! modes/interactive/external-editor.ts。
//!
//! 在 `$VISUAL` / `$EDITOR` 指定的外部编辑器里编辑一段文本：临时目录前缀 `kiana-editor-`、
//! 文件名 `prompt.md`、stdio 继承、退出码 0 才读回内容（去 BOM + 恰好一个结尾换行）。
//!
//! ## 与 TS 的表示差异
//!
//! * TS 里 `fs` / `spawn` 的异常表现为 Promise reject；Rust 用 [`std::io::Result`] 表达
//!   同一错误通道（**不是** `anyhow`）。子进程启动失败在 TS 里 resolve 为 `null` 退出码，
//!   Rust 同样映射为 [`ExternalEditorResult::Failed`]。
//! * `process.stdout.write` → `std::io::stdout().write_all`（错误静默，TS 写 stdout 失败会
//!   抛异常，但随后的 finally 仍会清理目录）。
//! * 编辑器命令只做词法分词，不做 shell 展开。Windows 批处理脚本由 Rust 的进程 API
//!   按批处理语法转义参数。
//!
//! ## 执行流程
//! 1. 在系统临时目录创建 `kiana-editor-*` 目录（Unix 上显式 0700），写入 `prompt.md`；
//! 2. 向 stdout 打印进入/恢复提示（写失败被忽略）；
//! 3. 以继承的 stdio 启动编辑器并等待退出；
//! 4. 退出码为 0 时读回文件、按 UTF-8 有损解码、去 BOM 与恰好一个结尾换行；
//! 5. 返回时 `TempDir` drop，best-effort 删除临时目录。
//!
//! ## 被谁调用
//! SDK 的扩展编辑器 和独立的内存编辑命令均使用
//! [`edit_in_external_editor`]。需要保留原始字节或失败原因时可调用
//! [`edit_in_external_editor_with_reason`]。宿主负责暂停并恢复终端。
//!
//! ## 失败模式
//! - 临时目录/文件 I/O 失败、读回失败：返回 [`std::io::Result`] 的 `Err`；
//! - 子进程启动失败、编辑器以非 0 退出码结束、或被信号终止（`ExitStatus::code()` 为
//!   `None`）：返回 [`ExternalEditorResult::Failed`]，调用方应保留原文本；
//! - 无论成功失败，临时目录都在返回前删除；删除失败不改变返回值。

use std::io::Write;
use std::iter::Peekable;
use std::path::Path;
use std::process::Stdio;
use std::str::Chars;

use tempfile::Builder;
use tokio::process::Command;

const EDITOR_OVERRIDES: &[(&str, &str)] = &[
    ("code", "-w"),
    ("code.cmd", "-w"),
    ("code.exe", "-w"),
    ("subl", "--wait"),
    ("subl.exe", "--wait"),
];

/// `ExternalEditorOptions`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalEditorOptions {
    /// 编辑器命令（程序名与参数可用引号包裹）。
    pub command: String,
    /// 写入 `prompt.md` 的初始内容。
    pub content: String,
}

/// `ExternalEditorResult`（TS 的可辨识联合 `{status:"complete";content} | {status:"failed"}`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalEditorResult {
    /// 编辑器退出码 0：`content` 是读回并清理后的文本。
    Complete {
        /// 去 BOM、去一个结尾换行后的内容。
        content: String,
    },
    /// 退出码非 0 或无法启动。
    Failed,
}

/// Raw editor output or the reason the editor process could not finish.
pub enum ExternalEditorOutcome {
    Complete(Vec<u8>),
    Failed(String),
}

/// `editInExternalEditor(options)`。
///
/// `options.command` 支持用引号包裹含空格的程序名和参数。`options.content` 写入临时文件。
///
/// 输出：`Complete` 携带读回并清理后的文本（可能为空串），`Failed` 表示编辑器没有以
/// 退出码 0 结束。
///
/// 错误：只有创建目录、写入、读回文件会返回 `Err`；子进程相关失败一律折叠为 `Failed`。
/// 本函数不接收取消令牌，编辑器退出前一直等待，因此调用方通常先停掉 TUI 再 await。
///
/// 临时目录在返回前 best-effort 删除（`TempDir` 的 drop 忽略错误，与 TS 的
/// `try { rmSync(...) } catch {}` 等价）。
pub async fn edit_in_external_editor(
    options: ExternalEditorOptions,
) -> std::io::Result<ExternalEditorResult> {
    Ok(match edit_in_external_editor_with_reason(options).await? {
        ExternalEditorOutcome::Complete(bytes) => {
            // `readFileSync(filePath, "utf-8")`：Node 用 U+FFFD 替换非法字节。
            let text = String::from_utf8_lossy(&bytes);
            // `stripBom(...).replace(/\n$/, "")`：只去掉最后一个 `\n`。
            let stripped = kiana_core::text::strip_bom(&text);
            let content = stripped.strip_suffix('\n').unwrap_or(&stripped).to_string();
            ExternalEditorResult::Complete { content }
        }
        ExternalEditorOutcome::Failed(_) => ExternalEditorResult::Failed,
    })
}

/// 返回编辑后的原始字节，并报告子进程失败原因。
#[expect(
    clippy::disallowed_methods,
    reason = "外部编辑器在 0700 临时目录内原地修改文件，编辑器持有同一 inode，不能临时文件加 rename"
)]
pub async fn edit_in_external_editor_with_reason(
    options: ExternalEditorOptions,
) -> std::io::Result<ExternalEditorOutcome> {
    // `mkdtempSync(join(tmpdir(), "kiana-editor-"))`：mkdtemp 固定创建 0700 目录（不受 umask 影响），
    // tempfile 默认走 `create_dir`（受 umask 影响），因此显式要求 0700。
    let mut builder = Builder::new();
    builder.prefix("kiana-editor-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir()?;
    let file_path = directory.path().join("prompt.md");
    std::fs::write(&file_path, options.content.as_bytes())?;

    // `process.stdout.write("Launching external editor: ...\nKiana will resume when the editor exits.\n")`
    let announcement = format!(
        "Launching external editor: {}\nKiana will resume when the editor exits.\n",
        options.command
    );
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(announcement.as_bytes());
    let _ = stdout.flush();

    if let Err(reason) = spawn_editor(&options.command, &file_path).await {
        return Ok(ExternalEditorOutcome::Failed(reason));
    }

    // 读回失败（例如编辑器删除了临时文件）以 `Err` 返回，调用方走崩溃/错误提示路径。
    Ok(ExternalEditorOutcome::Complete(std::fs::read(&file_path)?))
}

fn editor_wait_flag(editor: &str, args: &[String]) -> Option<&'static str> {
    let name = Path::new(editor).file_name()?.to_str()?;
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-w" | "--wait"))
    {
        return None;
    }
    EDITOR_OVERRIDES.iter().find_map(|&(executable, flag)| {
        (name == executable || (cfg!(windows) && name.eq_ignore_ascii_case(executable)))
            .then_some(flag)
    })
}

fn editor_words(command: &str, windows: bool) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut word = None;
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            character if quote == Some(character) => quote = None,
            '\'' | '"' if quote.is_none() => {
                quote = Some(character);
                word.get_or_insert_with(String::new);
            }
            ' ' | '\t' | '\n' if quote.is_none() => words.extend(word.take()),
            '#' if !windows && quote.is_none() && word.is_none() => {
                let _ = chars.find(|&character| character == '\n');
            }
            '\\' if windows && quote != Some('\'') => {
                push_windows_backslashes(word.get_or_insert_with(String::new), &mut chars);
            }
            '\\' if quote != Some('\'') => {
                match chars.next_if(|&next| {
                    quote.is_none() || matches!(next, '\\' | '"' | '$' | '`' | '\n')
                }) {
                    Some('\n') => {}
                    next => word
                        .get_or_insert_with(String::new)
                        .push(next.unwrap_or('\\')),
                }
            }
            character => word.get_or_insert_with(String::new).push(character),
        }
    }
    if quote.is_some() {
        return Err("Editor command has an unterminated quote");
    }
    words.extend(word);
    Ok(words)
}

fn push_windows_backslashes(word: &mut String, chars: &mut Peekable<Chars<'_>>) {
    let mut count = 1;
    while chars.next_if_eq(&'\\').is_some() {
        count += 1;
    }
    // Windows only interprets backslashes as escapes immediately before a double quote.
    if chars.peek() == Some(&'"') {
        word.extend(std::iter::repeat_n('\\', count / 2));
        if !count.is_multiple_of(2) {
            chars.next();
            word.push('"');
        }
    } else {
        word.extend(std::iter::repeat_n('\\', count));
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "外部编辑器需保留用户配置的命令与参数解析语义"
)]
fn editor_process(editor: &str, args: &[String], file_path: &Path) -> Command {
    let mut cmd = Command::new(editor);
    // Regular arguments let the Windows standard library select its batch-file quoting only
    // for .cmd/.bat. Native executables receive the arguments directly on all platforms.
    cmd.args(editor_wait_flag(editor, args))
        .args(args)
        .arg(file_path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    cmd
}

#[cfg(windows)]
fn spawn_windows_editor(
    editor: &str,
    args: &[String],
    file_path: &Path,
) -> std::io::Result<tokio::process::Child> {
    use std::io::ErrorKind::NotFound;

    let result = editor_process(editor, args, file_path).spawn();
    if result.as_ref().is_err_and(|error| error.kind() == NotFound)
        && Path::new(editor).extension().is_none()
    {
        // Windows Command searches for an .exe by default. Keep names such as `code` working
        // when the editor is installed on PATH as a .cmd or .bat shim.
        let explicit_path = Path::new(editor).components().count() > 1;
        for extension in ["cmd", "bat"] {
            let batch = format!("{editor}.{extension}");
            // For explicit paths the standard library can launch cmd.exe even when the script
            // does not exist. Skip those candidates so the next extension can be tried.
            if explicit_path && !Path::new(&batch).is_file() {
                continue;
            }
            match editor_process(&batch, args, file_path).spawn() {
                Err(error) if error.kind() == NotFound => continue,
                result => return result,
            }
        }
    }
    result
}

pub(crate) async fn spawn_editor(command: &str, file_path: &Path) -> Result<(), String> {
    let words = editor_words(command, cfg!(windows))?;
    let (editor, args) = words
        .split_first()
        .filter(|(editor, _)| !editor.is_empty())
        .ok_or("Editor command is empty")?;

    #[cfg(windows)]
    let child = spawn_windows_editor(editor, args, file_path);
    #[cfg(not(windows))]
    let child = editor_process(editor, args, file_path).spawn();
    let status = child
        .map_err(|error| format!("Could not run editor {editor}: {error}"))?
        .wait()
        .await
        .map_err(|error| format!("Could not wait for editor {editor}: {error}"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(code) => Err(format!("{editor} exited with code {code}")),
        None => Err(format!("{editor} terminated: {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(unix, windows))]
    use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};

    #[test]
    fn complete_result_carries_the_edited_content() {
        let result = ExternalEditorResult::Complete {
            content: "edited".into(),
        };
        match result {
            ExternalEditorResult::Complete { content } => assert_eq!(content, "edited"),
            ExternalEditorResult::Failed => panic!("expected complete"),
        }
    }

    #[test]
    fn supplies_wait_flags_only_when_missing() {
        assert_eq!(
            editor_wait_flag("code", &["--reuse-window".into()]),
            Some("-w")
        );
        assert_eq!(editor_wait_flag("subl", &[]), Some("--wait"));
        for editor in ["code", "subl"] {
            assert_eq!(editor_wait_flag(editor, &["-w".into()]), None);
            assert_eq!(editor_wait_flag(editor, &["--wait".into()]), None);
        }
        assert_eq!(editor_wait_flag("nano", &["-l".into()]), None);
    }

    #[test]
    fn parses_quoted_windows_editor_and_preserves_literal_filename_argument() {
        use std::ffi::OsStr;

        let program = r"C:\Program Files\Code\code.exe";
        let words = editor_words(&format!(r#""{program}" --wait"#), true)
            .expect("quoted Windows editor path and --wait should parse");
        let (editor, args) = words
            .split_first()
            .expect("the first word should be the editor executable");
        for filename in ["a & calc.txt", "$(id).txt"] {
            let command = editor_process(editor, args, Path::new(filename));
            let command = command.as_std();
            assert_eq!(command.get_program(), OsStr::new(program));
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [OsStr::new("--wait"), OsStr::new(filename)]
            );
        }
    }

    #[test]
    fn quotes_and_escapes_only_form_words() {
        assert_eq!(
            editor_words(
                "editor\t'one two' three\\ four \"\" \"\\$name\" # comment",
                false
            )
            .expect("escaped spaces and empty quoted arguments should parse"),
            ["editor", "one two", "three four", "", "$name"]
        );
        assert_eq!(
            editor_words(r#"\\host\tools\editor.exe "folder name\\" "a\"b""#, true)
                .expect("UNC paths and escaped quotes should parse in Windows mode"),
            [r"\\host\tools\editor.exe", r"folder name\", "a\"b"]
        );
        assert!(editor_words("editor 'unterminated", false).is_err());
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn opens_literal_metacharacter_filenames() {
        let dir = tempfile::tempdir().expect("create a directory for literal filename tests");
        #[cfg(unix)]
        let command = {
            let script = dir.path().join("test editor.sh");
            write_atomic(
                &script,
                b"printf edited > \"$1\"\n",
                AtomicWriteMode::Private,
            )
            .expect("write the shell editor that redirects output to its first argument");
            format!("sh \"{}\"", script.display())
        };
        #[cfg(windows)]
        let command = {
            let script = dir.path().join("test editor.bat");
            write_atomic(
                &script,
                b"@echo off\r\necho edited>\"%~1\"\r\n",
                AtomicWriteMode::Private,
            )
            .expect("write the batch editor shim for extensionless command lookup");
            format!("\"{}\"", script.with_extension("").display())
        };
        for filename in ["a & calc.txt", "$(id).txt"] {
            let file = dir.path().join(filename);
            spawn_editor(&command, &file)
                .await
                .expect("the editor should accept a filename containing shell metacharacters");
            assert_eq!(
                std::fs::read_to_string(file)
                    .expect("read the file at the literal path passed to the editor")
                    .trim_end(),
                "edited"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reports_editor_exit_and_launch_failures() {
        let dir = tempfile::tempdir().expect("create a directory for failing editor commands");
        let script = dir.path().join("editor.sh");
        write_atomic(&script, b"exit 23\n", AtomicWriteMode::Private)
            .expect("write the editor script that exits with status 23");
        let result = edit_in_external_editor_with_reason(ExternalEditorOptions {
            command: format!("sh {}", script.display()),
            content: String::new(),
        })
        .await
        .expect("a nonzero editor exit should return an outcome, not an I/O error");
        assert!(
            matches!(result, ExternalEditorOutcome::Failed(reason) if reason == "sh exited with code 23")
        );

        let missing = dir.path().join("missing-editor");
        let result = edit_in_external_editor_with_reason(ExternalEditorOptions {
            command: missing.display().to_string(),
            content: String::new(),
        })
        .await
        .expect("a missing executable should return a launch failure outcome");
        assert!(
            matches!(result, ExternalEditorOutcome::Failed(reason) if reason.starts_with(&format!("Could not run editor {}: ", missing.display())))
        );
    }
}
