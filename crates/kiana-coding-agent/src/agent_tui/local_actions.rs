//! Terminal-owned commands reuse the current session and its trust boundary.
//! In particular, exporting never overwrites an existing file or includes a PM home.
use super::*;
use kiana_ai::types::{Model, ModelThinkingLevel};
use kiana_session::agent_session::{ModelMutationOptions, fast_mode::FastModeState};
use kiana_session::integrations::{
    commands::{IntegrationCommandOutcome, execute_integration_command},
    git::SystemGitRunner,
};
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
