//! Terminal-owned commands reuse the current session and its trust boundary.
//! In particular, exporting never overwrites an existing file or includes a PM home.
use super::*;
use std::collections::BTreeSet;

use kiana_ai::types::{Model, ModelThinkingLevel};
use kiana_core::redact::{ScanContext, SensitiveKind};
use kiana_session::agent_session::{ModelMutationOptions, fast_mode::FastModeState};
use kiana_session::integrations::{
    commands::{IntegrationCommandOutcome, execute_integration_command},
    git::SystemGitRunner,
};
use kiana_session_core::export::share::{
    ShareFormat, SharePreview, ShareRequest, ShareScope, confirm_share, list_share_messages,
    parse_message_selection, preview_share,
};
use kiana_session_core::session_manager::ReadonlySessionManager;
use tokio_util::sync::CancellationToken;

pub(super) struct FastSelection {
    previous: Model,
    level: ModelThinkingLevel,
    selected: (String, String),
}

impl Ui {
    pub(super) fn show_help(&mut self) {
        self.help = Some(crate::terminal_ui::help::Help::localized(
            self.work,
            self.locale,
        ));
    }

    pub(super) async fn fast_mode(&mut self, args: &str) -> Result<(), String> {
        self.idle()?;
        let current = self.session.model().ok_or("请先用 /model 选择模型。")?;
        if self
            .fast
            .as_ref()
            .is_some_and(|s| s.selected.0 != current.provider || s.selected.1 != current.id)
        {
            // A manual model switch supersedes the temporary choice.
            self.fast = None;
        }
        let target = self.session.settings_manager().get_settings().fast_model;
        let provider_fast = target.is_none() && self.fast.is_none();
        let active = self.fast.is_some()
            || (provider_fast && matches!(self.session.fast_mode_state(), FastModeState::On));
        let enabled = match args {
            "on" => true,
            "off" => false,
            "" => !active,
            "status" => active,
            _ => return Err("用法 /fast [on|off|status]".into()),
        };
        if provider_fast {
            if enabled != active {
                self.session.set_fast_mode_enabled(enabled).map_err(|e| {
                    format!("{e}。可用 /config set fastModel 渠道/模型 指定快速模型。")
                })?;
            }
            self.notice = self.session.format_fast_mode_status();
            return Ok(());
        }
        let opts = ModelMutationOptions {
            persist: Some(false),
        };
        if enabled && !active {
            let model =
                model_catalog::lookup(&self.session, target.as_deref().unwrap_or_default())?;
            let restore = FastSelection {
                previous: current,
                level: self.session.thinking_level(),
                selected: (model.provider.clone(), model.id.clone()),
            };
            self.session
                .set_model(model, opts)
                .await
                .map_err(|e| e.to_string())?;
            self.fast = Some(restore);
        } else if !enabled && let Some(s) = &self.fast {
            self.session
                .set_model_with_thinking(s.previous.clone(), s.level, opts)
                .await
                .map_err(|e| e.to_string())?;
            self.fast = None;
        }
        self.context_percent.take();
        let state = if enabled { "已开启" } else { "已关闭" };
        self.notice = format!(
            "快速模型{state} · {} · 仅本会话",
            self.session
                .model()
                .map_or_else(String::new, |m| format!("{}/{}", m.provider, m.id))
        );
        Ok(())
    }

    pub(super) async fn autocompact(&mut self, args: &str) -> Result<(), String> {
        let settings = self.session.settings_manager();
        match args {
            "on" | "off" => {
                self.local_settings()?;
                settings
                    .set_compaction_enabled(args == "on")
                    .map_err(|e| e.to_string())?;
                settings.flush().await;
            }
            "" | "status" => {}
            value => {
                self.local_settings()?;
                settings
                    .set_compaction_trigger(value.parse()?)
                    .map_err(|e| e.to_string())?;
                settings.flush().await;
            }
        }
        let state = if settings.get_compaction_enabled() {
            "开启"
        } else {
            "关闭"
        };
        let trigger = settings
            .compaction_trigger()
            .map(|t| t.to_string())
            .unwrap_or_else(|| "按窗口自动计算".into());
        let limit = self
            .session
            .model()
            .and_then(|model| {
                let window = model.context_window?;
                let settings = settings.compaction_for_model(&model).ok()?;
                Some(window.saturating_sub(settings.reserve_tokens as u64))
            })
            .map(|tokens| format!(" · {tokens} tokens"))
            .unwrap_or_default();
        self.notice = format!("自动压缩已{state} · {trigger}{limit}");
        Ok(())
    }

    pub(super) async fn integration(&mut self, rpc: &mut Rpc, command: &str) -> Result<(), String> {
        self.idle()?;
        if !self.local_project || self.work {
            return Err("请切换到本地项目的 Agent 标签执行此命令。".into());
        }
        if command.starts_with("/worktree")
            && (self.session.permission_mode() == Some(kiana_policy::PermissionMode::ReadOnly)
                || !self.session.settings_manager().is_project_trusted())
        {
            return Err("请在已信任的项目中使用可写权限管理工作树。".into());
        }
        let output = execute_integration_command(
            &self.session,
            command,
            &SystemGitRunner::default(),
            &CancellationToken::new(),
        )
        .await;
        match output {
            IntegrationCommandOutcome::Output { text, exit_code } => {
                self.feed.note(exit_code != 0, text)
            }
            IntegrationCommandOutcome::Prompt { text } => self.send(rpc, &text).await?,
            IntegrationCommandOutcome::NotHandled => {
                return Err("请检查集成命令的名称和参数。".into());
            }
        }
        Ok(())
    }

    pub(super) fn export_session(&mut self, output: &str) -> Result<(), String> {
        if let Some(rest) = share_subcommand(output) {
            return self.export_share(rest);
        }
        self.can_switch()?;
        let root = std::path::Path::new(&self.cwd);
        let path = if output.is_empty() {
            root.join(format!("kiana-{}.html", Uuid::new_v4()))
        } else {
            root.join(output.trim_matches(['"', '\'']))
        };
        let parent = path.parent().ok_or("请指定导出文件。")?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !matches!(ext, "html" | "jsonl") {
            return Err("请用 /export 文件.html 或 /export 文件.jsonl。".into());
        }
        // Render in a private sibling directory, then publish with an exclusive
        // link. A stale file, including a symlink, is never followed or replaced.
        let temp = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
        let file = temp.path().join(format!("output.{ext}"));
        let arg = Some(file.to_str().ok_or("文件路径编码不受支持。")?.to_owned());
        if ext == "html" {
            self.session.export_to_html(arg, None)
        } else {
            self.session.export_to_jsonl(arg)
        }
        .map_err(|e| e.to_string())?;
        std::fs::hard_link(&file, &path).map_err(|e| format!("无法新建导出文件 · {e}"))?;
        self.feed.note(
            false,
            format!(
                "会话已导出到 {}，其中可能包含工具结果，请谨慎分享。",
                path.display()
            ),
        );
        Ok(())
    }

    fn export_share(&mut self, args: &str) -> Result<(), String> {
        self.can_switch()?;
        let parsed = parse_share_args(args)?;
        let context = ScanContext {
            home_dir: std::env::var("HOME").ok(),
            cwd: Some(self.cwd.clone()),
        };
        let manager = self.session.session_manager();
        if parsed.list {
            let items = list_share_messages(manager.as_ref(), &context);
            let text = if items.is_empty() {
                "当前分支没有可分享的消息。".to_string()
            } else {
                let mut text = String::from("可见消息（用 --messages 选择）：");
                for item in &items {
                    text.push_str(&format!(
                        "\n{}. {}：{}",
                        item.index,
                        item.role.label(),
                        item.summary
                    ));
                }
                text
            };
            self.feed.note(false, text);
            return Ok(());
        }
        let scope = match parsed.scope.as_deref().unwrap_or("final") {
            "final" => ShareScope::Final,
            "full" => ShareScope::Full,
            "selected" => {
                let raw = parsed
                    .messages
                    .as_deref()
                    .ok_or("用 --scope selected 时要加 --messages 2,4-6。")?;
                let ids = parse_message_selection(raw).map_err(|e| e.to_string())?;
                ShareScope::Selected(ids)
            }
            other => return Err(format!("--scope 只支持 final、full、selected：{other}")),
        };
        let format =
            ShareFormat::parse(parsed.format.as_deref().unwrap_or("md")).ok_or_else(|| {
                format!(
                    "--format 只支持 md、html：{}",
                    parsed.format.as_deref().unwrap_or("")
                )
            })?;
        let keep_ids = match parsed.keep.as_deref() {
            Some(raw) => parse_keep_ids(raw)?,
            None => Vec::new(),
        };
        let request = ShareRequest {
            scope,
            format,
            keep_ids,
        };
        let message = share_command_outcome(
            manager.as_ref(),
            &request,
            parsed.confirm.as_deref(),
            &context,
            &self.cwd,
            parsed.out.as_deref(),
        )?;
        self.feed.note(false, message);
        Ok(())
    }

    pub(super) async fn memory_command(&mut self, args: &str, dream: bool) -> Result<(), String> {
        self.idle()?;
        if !dream && args.trim() == "check" {
            self.start_memory_review();
            return Ok(());
        }
        if !dream && args.split_whitespace().next() == Some("check") {
            return Err("请只输入 /memory check，在选好范围后输入查找文字。".into());
        }
        let output = if dream {
            if !args.is_empty() {
                return Err("用 /dream 整理已启用的持久记忆。".into());
            }
            if !self.session.memory_enabled() {
                return Err(
                    "记忆还没打开。输入 /memory on 打开后再用 /dream，或输入 /memory 查看状态。"
                        .into(),
                );
            }
            let summary = self.session.run_dream().await.map_err(|e| e.to_string())?;
            let c = summary.counts;
            let mut report = format!(
                "记忆整理 · 清理 {} · 合并 {} · 提升 {}",
                c.pruned, c.merged, c.promoted
            );
            for item in &summary.layers {
                if let kiana_session::memory_dream::DreamLayerState::Failed(reason) = &item.state {
                    report.push_str(&format!("\n{:?} 未完成 · {reason}", item.layer));
                }
            }
            report
        } else {
            crate::memory_cli::terminal(&self.session, args).await?
        };
        self.feed.note(false, output);
        Ok(())
    }
}

#[derive(Default)]
struct ShareArgs {
    scope: Option<String>,
    messages: Option<String>,
    format: Option<String>,
    keep: Option<String>,
    out: Option<String>,
    list: bool,
    confirm: Option<String>,
}

fn share_subcommand(output: &str) -> Option<&str> {
    let trimmed = output.trim();
    if trimmed == "share" {
        return Some("");
    }
    let rest = trimmed.strip_prefix("share")?;
    if rest.starts_with(char::is_whitespace) {
        Some(rest.trim())
    } else {
        None
    }
}

fn share_option_value<'a>(
    inline: Option<&'a str>,
    parts: &mut impl Iterator<Item = &'a str>,
    option: &str,
) -> Result<String, String> {
    match inline {
        Some(value) => Ok(value.to_string()),
        None => parts
            .next()
            .map(str::to_string)
            .ok_or_else(|| format!("{option} 需要一个值")),
    }
}

fn split_share_args(args: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote = None;
    for ch in args.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            c => {
                current.push(c);
                in_token = true;
            }
        }
    }
    if quote.is_some() {
        return Err("参数里的引号没有配对。".into());
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn parse_keep_ids(raw: &str) -> Result<Vec<usize>, String> {
    let mut ids = BTreeSet::new();
    for part in raw.split(',') {
        let part = part.trim();
        let id: usize = part
            .parse()
            .map_err(|_| format!("--keep 只接受逗号分隔的敏感项编号：{part}"))?;
        if id == 0 {
            return Err("--keep 的编号从 1 开始。".into());
        }
        ids.insert(id);
    }
    Ok(ids.into_iter().collect())
}

fn parse_share_args(args: &str) -> Result<ShareArgs, String> {
    let mut parsed = ShareArgs::default();
    let tokens = split_share_args(args)?;
    let mut parts = tokens.iter().map(String::as_str);
    while let Some(token) = parts.next() {
        let (name, inline) = match token.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (token, None),
        };
        match name {
            "--list" => {
                if inline.is_some() {
                    return Err("--list 不接受参数。".into());
                }
                parsed.list = true;
            }
            "--scope" => parsed.scope = Some(share_option_value(inline, &mut parts, "--scope")?),
            "--messages" => {
                parsed.messages = Some(share_option_value(inline, &mut parts, "--messages")?)
            }
            "--format" => parsed.format = Some(share_option_value(inline, &mut parts, "--format")?),
            "--keep" => parsed.keep = Some(share_option_value(inline, &mut parts, "--keep")?),
            "--out" => parsed.out = Some(share_option_value(inline, &mut parts, "--out")?),
            "--confirm" => {
                parsed.confirm = Some(share_option_value(inline, &mut parts, "--confirm")?)
            }
            _ => return Err(format!("未知的 /export share 选项：{token}")),
        }
    }
    Ok(parsed)
}

fn share_preview_text(preview: &SharePreview) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "分享预览 · 范围 {} · 格式 {} · 共 {} 处敏感内容\n",
        share_scope_label(&preview.scope),
        preview.format.extension(),
        preview.findings_summary.len(),
    ));
    for item in &preview.findings_summary {
        text.push_str(&format!(
            "#{} {} · 第 {} 行 · {}\n",
            item.occurrence_id,
            sensitive_kind_label(item.kind),
            item.line,
            item.context
        ));
    }
    if preview.findings_summary.is_empty() {
        text.push_str("没有发现需要遮罩的敏感内容。\n");
    }
    if !preview.keep_ids.is_empty() {
        let ids: Vec<String> = preview.keep_ids.iter().map(usize::to_string).collect();
        text.push_str(&format!("保留原样编号：{}\n", ids.join(",")));
    }
    text.push_str("---- 遮罩后正文 ----\n");
    text.push_str(&preview.masked_content);
    if !preview.masked_content.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("---- 预览结束 ----\n");
    text.push_str(&format!("确认请用相同选项加 --confirm {}\n", preview.token));
    text
}

fn share_scope_label(scope: &ShareScope) -> String {
    match scope {
        ShareScope::Final => "final".to_string(),
        ShareScope::Full => "full".to_string(),
        ShareScope::Selected(ids) => {
            let ids: Vec<String> = ids.iter().map(usize::to_string).collect();
            format!("selected {}", ids.join(","))
        }
    }
}

fn sensitive_kind_label(kind: SensitiveKind) -> &'static str {
    match kind {
        SensitiveKind::Secret => "密钥",
        SensitiveKind::EnvContent => ".env 内容",
        SensitiveKind::Email => "邮箱",
        SensitiveKind::Phone => "电话",
        SensitiveKind::LocalPath => "本地路径",
    }
}

fn share_output_path(cwd: &str, out: Option<&str>, format: ShareFormat) -> std::path::PathBuf {
    match out {
        Some(out) => std::path::Path::new(cwd).join(out),
        None => std::path::Path::new(cwd).join(format!(
            "kiana-share-{}.{}",
            Uuid::new_v4(),
            format.extension()
        )),
    }
}

fn share_command_outcome(
    manager: &dyn ReadonlySessionManager,
    request: &ShareRequest,
    confirm: Option<&str>,
    context: &ScanContext,
    cwd: &str,
    out: Option<&str>,
) -> Result<String, String> {
    if let Some(token) = confirm {
        let draft = confirm_share(manager, request, token, context).map_err(|e| e.to_string())?;
        let path = share_output_path(cwd, out, request.format);
        write_share_file(&path, &draft.content, request.format)?;
        return Ok(format!(
            "分享文件已写入 {}（仅本地文件，未上传）。",
            path.display()
        ));
    }
    let preview = preview_share(manager, request, context).map_err(|e| e.to_string())?;
    Ok(share_preview_text(&preview))
}

#[expect(
    clippy::disallowed_methods,
    reason = "在私有临时目录写入待 hard_link 独占发布的文件，需要保留独占新建语义与错误文案"
)]
fn write_share_file(
    path: &std::path::Path,
    content: &str,
    format: ShareFormat,
) -> Result<(), String> {
    let parent = path.parent().ok_or("请指定分享文件。")?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if ext != format.extension() {
        return Err(format!(
            "分享文件扩展名要和 --format 一致：--format {} 请用 .{} 文件。",
            format.extension(),
            format.extension()
        ));
    }
    if !parent.is_dir() {
        return Err(format!("分享文件的目录不存在：{}", parent.display()));
    }
    let temp = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let file = temp.path().join(format!("share.{ext}"));
    std::fs::write(&file, content).map_err(|e| e.to_string())?;
    std::fs::hard_link(&file, path).map_err(|e| format!("无法新建分享文件 · {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_agent_core::AgentMessage;
    use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
    use kiana_session_core::session_manager::SessionManager;

    fn user_msg(text: &str, timestamp: i64) -> AgentMessage {
        AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_owned()),
            timestamp,
        }))
    }

    #[test]
    fn write_share_file_refuses_to_overwrite_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "原有内容").unwrap();
        let err = write_share_file(&path, "新的分享", ShareFormat::Markdown).unwrap_err();
        assert!(err.contains("无法新建分享文件"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "原有内容");
    }

    #[test]
    fn write_share_file_requires_the_extension_to_match_the_format() {
        let dir = tempfile::tempdir().unwrap();
        let err =
            write_share_file(&dir.path().join("notes.md"), "x", ShareFormat::Html).unwrap_err();
        assert!(err.contains("扩展名"), "{err}");
        assert!(write_share_file(&dir.path().join("notes.html"), "x", ShareFormat::Html).is_ok());
    }

    #[test]
    fn write_share_file_reports_a_missing_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("notes.md");
        let err = write_share_file(&path, "x", ShareFormat::Markdown).unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    #[test]
    fn share_command_without_a_valid_token_does_not_write_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap().to_owned();
        let mut manager = SessionManager::in_memory(&cwd, None, None).unwrap();
        manager
            .append_message(user_msg("联系 alice@example.com", 1))
            .unwrap();
        let context = ScanContext {
            home_dir: None,
            cwd: Some(cwd.clone()),
        };
        let request = ShareRequest {
            scope: ShareScope::Full,
            format: ShareFormat::Markdown,
            keep_ids: Vec::new(),
        };
        let preview =
            share_command_outcome(&manager, &request, None, &context, &cwd, None).unwrap();
        assert!(preview.contains("分享预览"), "{preview}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let err = share_command_outcome(
            &manager,
            &request,
            Some("0000000000000000"),
            &context,
            &cwd,
            None,
        )
        .unwrap_err();
        assert!(err.contains("预览已失效"), "{err}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let token = preview_share(&manager, &request, &context).unwrap().token;
        let done = share_command_outcome(
            &manager,
            &request,
            Some(&token),
            &context,
            &cwd,
            Some("notes.md"),
        )
        .unwrap();
        assert!(done.contains("分享文件已写入"), "{done}");
        let written = std::fs::read_to_string(dir.path().join("notes.md")).unwrap();
        assert!(written.contains("[已隐藏邮箱]"));
        assert!(!written.contains("alice@example.com"));
    }

    #[test]
    fn share_args_support_quoted_paths_and_keep_ids() {
        let parsed = parse_share_args(r#"--out "my file.md" --keep 1,2 --format md"#).unwrap();
        assert_eq!(parsed.out.as_deref(), Some("my file.md"));
        assert_eq!(parsed.keep.as_deref(), Some("1,2"));
        assert_eq!(parsed.format.as_deref(), Some("md"));
        assert_eq!(parse_keep_ids("1,2").unwrap(), vec![1, 2]);
        assert!(parse_keep_ids("0").is_err());
        assert!(parse_keep_ids("2-4").is_err());
        assert!(split_share_args("--out \"oops").is_err());
        let err = parse_share_args("--list=foo").err().unwrap();
        assert!(err.contains("--list 不接受参数"), "{err}");
    }
}
