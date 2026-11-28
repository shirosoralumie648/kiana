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
//! * Windows 的 `shell: true` 用 `cmd /d /s /c` 复刻（Node 的 `child_process` 在 win32 上
//!   用 `cmd.exe /d /s /c`）。
//!
//! ## 执行流程
//! 1. 在系统临时目录创建 `kiana-editor-*` 目录（Unix 上显式 0700），写入 `prompt.md`；
//! 2. 向 stdout 打印进入/恢复提示（写失败被忽略）；
//! 3. 以继承的 stdio 启动编辑器并等待退出；
//! 4. 退出码为 0 时读回文件、按 UTF-8 有损解码、去 BOM 与恰好一个结尾换行；
//! 5. 返回时 `TempDir` drop，best-effort 删除临时目录。
//!
//! ## 被谁调用
//! `interactive_mode` 的编辑器动作与 [`crate::components::extension_editor`] 都经由
//! [`edit_in_external_editor`] 复用这条流程。`/memory edit` 通过
//! [`edit_in_external_editor_with_reason`] 读取完整文件并获取失败原因。调用方负责停/启 TUI。
//!
//! ## 失败模式
//! - 临时目录/文件 I/O 失败、读回失败：返回 [`std::io::Result`] 的 `Err`；
//! - 子进程启动失败、编辑器以非 0 退出码结束、或被信号终止（`ExitStatus::code()` 为
//!   `None`）：返回 [`ExternalEditorResult::Failed`]，调用方应保留原文本；
//! - 无论成功失败，临时目录都在返回前删除；删除失败不改变返回值。

use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use tempfile::Builder;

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
    /// 编辑器命令（按空格切分：`[editor, ...args]`）。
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

pub(crate) enum ExternalEditorOutcome {
    Complete(Vec<u8>),
    Failed(String),
}

/// `editInExternalEditor(options)`。
///
/// 输入：`options.command` 是完整命令行字符串，按**单个空格**切分（与 TS 的 `split(" ")`
/// 一致，不支持带空格的路径或引号语法）；`options.content` 写入临时文件作为初始内容。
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
pub(crate) async fn edit_in_external_editor_with_reason(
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

fn editor_wait_flag(editor: &str, args: &[&str]) -> Option<&'static str> {
    let name = Path::new(editor).file_name()?.to_str()?;
    if args.contains(&"-w") || args.contains(&"--wait") {
        return None;
    }
    EDITOR_OVERRIDES
        .iter()
        .find_map(|&(executable, flag)| (name == executable).then_some(flag))
}

async fn spawn_editor(command: &str, file_path: &Path) -> Result<(), String> {
    let mut parts = command.split(' ');
    let editor = parts.next().unwrap_or("");
    let editor_args: Vec<&str> = parts.collect();
    let wait_flag = editor_wait_flag(editor, &editor_args);

    let mut cmd = if cfg!(windows) {
        let command = match wait_flag {
            Some(flag) => format!("{editor} {flag}{}", &command[editor.len()..]),
            None => command.to_string(),
        };
        let mut cmd = tokio::process::Command::new("cmd");
        cmd.arg("/d")
            .arg("/s")
            .arg("/c")
            .arg(format!("{} {}", command, file_path.display()));
        cmd
    } else {
        let mut cmd = tokio::process::Command::new(editor);
        cmd.args(wait_flag).args(&editor_args).arg(file_path);
        cmd
    };
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let status = cmd
        .status()
        .await
        .map_err(|error| format!("Could not run editor {editor}: {error}"))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(code) => Err(format!("{editor} exited with code {code}")),
        None => Err(format!("{editor} terminated: {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(editor_wait_flag("code", &["--reuse-window"]), Some("-w"));
        assert_eq!(editor_wait_flag("subl", &[]), Some("--wait"));
        for editor in ["code", "subl"] {
            assert_eq!(editor_wait_flag(editor, &["-w"]), None);
            assert_eq!(editor_wait_flag(editor, &["--wait"]), None);
        }
        assert_eq!(editor_wait_flag("nano", &["-l"]), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reports_editor_exit_and_launch_failures() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("editor.sh");
        std::fs::write(&script, "exit 23\n").unwrap();
        let result = edit_in_external_editor_with_reason(ExternalEditorOptions {
            command: format!("sh {}", script.display()),
            content: String::new(),
        })
        .await
        .unwrap();
        assert!(
            matches!(result, ExternalEditorOutcome::Failed(reason) if reason == "sh exited with code 23")
        );

        let missing = dir.path().join("missing-editor");
        let result = edit_in_external_editor_with_reason(ExternalEditorOptions {
            command: missing.display().to_string(),
            content: String::new(),
        })
        .await
        .unwrap();
        assert!(
            matches!(result, ExternalEditorOutcome::Failed(reason) if reason.starts_with(&format!("Could not run editor {}: ", missing.display())))
        );
    }
}
