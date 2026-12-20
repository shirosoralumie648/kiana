//! Compact views over the active Kiana session. Detailed reports and JSON
//! stay with the session command handlers.
use super::*;
use crate::terminal_ui::style::{Ink, Ink::*};
use std::path::Path;

impl Ui {
    pub(super) fn permission(&self) -> (Ink, &'static str) {
        use kiana_policy::PermissionMode::*;
        let Some(mode) = self.session.permission_mode() else {
            return if self.work {
                (Hint, "默认权限")
            } else {
                (Red, "权限检查已关闭")
            };
        };
        let ink = match mode {
            ReadOnly => Blue,
            AcceptEdits => Peach,
            BypassPermissions => Red,
            Workspace | Default => Hint,
        };
        (ink, settings::label(mode))
    }

    pub(super) fn environment_source(&self) -> Option<String> {
        use kiana_config::models::composer::AuthStatusSource;
        let model = self.session.model()?;
        let status = self
            .session
            .model_runtime()
            .get_provider_auth_status(&model.provider);
        if status.source != Some(AuthStatusSource::Environment) {
            return None;
        }
        let label = match status.label.as_deref() {
            Some("AWS access keys") => Some("AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY".into()),
            Some("ECS task role") => Some(
                "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI / AWS_CONTAINER_CREDENTIALS_FULL_URI"
                    .into(),
            ),
            Some("web identity token") => Some("AWS_WEB_IDENTITY_TOKEN_FILE".into()),
            _ => status.label,
        }
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 100
                && v.chars().all(|c| {
                    c.is_ascii_uppercase()
                        || c.is_ascii_digit()
                        || matches!(c, '_' | ',' | ' ' | '/')
                })
        });
        label.map(|name| format!("{} 来自环境变量 {name}", model.provider))
    }
    pub(super) fn session_summary(&self) -> String {
        let stats = self.session.get_session_stats();
        let settings = self.session.settings_manager();
        let source = settings.watch_source();
        let global = source
            .as_ref()
            .map(|s| s.paths.user_settings.clone())
            .unwrap_or_else(|| settings.agent_dir().join("settings.json"));
        let project = kiana_config::settings::permissions::project_settings_path(
            source.as_ref().map_or(Path::new(&self.cwd), |s| &s.cwd),
        );
        let model = readonly_commands::selected_model_id(&self.session)
            .and_then(|id| self.session.model().map(|m| format!("{}/{id}", m.provider)))
            .unwrap_or_else(|| "未选模型   /model 选择".into());
        let mut lines = vec![
            format!("当前会话   ·   {}   ·   {}", self.permission().1, model),
            format!(
                "消息 {} 条   ·   工具调用 {} 次   ·   输入 {:.0}   输出 {:.0} tokens",
                stats.total_messages, stats.tool_calls, stats.tokens.input, stats.tokens.output
            ),
            format!("工作目录   {}", self.cwd),
            format!("全局配置   {}", global.display()),
            format!("项目配置   {}", project.display()),
            format!("会话编号   {}", stats.session_id),
        ];
        if let Some(path) = stats.session_file {
            lines.push(format!("会话文件   {path}"));
        }
        lines.extend(self.environment_source());
        lines.extend(self.feed.extension_lines());
        lines.join("\n")
    }

    pub(super) fn request_summary(&self) -> Result<String, String> {
        if self.session.is_streaming() || self.session.is_compacting() {
            return Err("会话正在运行，请等本轮结束再查看请求估算。".to_owned());
        }
        if readonly_commands::selected_model_id(&self.session).is_none() {
            return Err("请先用 /model 选择模型，再估算上下文。".into());
        }
        let report = self
            .session
            .context_report(Default::default())
            .map_err(kiana_session::context_command::format_context_error)?;
        let window = report.context_window.map_or_else(
            || "窗口大小未知".into(),
            |n| format!("{n} tokens   ·   {:.1}%", report.utilization * 100.0),
        );
        let history = kiana_session::context_command::tool_history(&report)
            .map(|line| format!("\n{line}"))
            .unwrap_or_default();
        Ok(format!(
            "下次请求估算   ·   {} / {window}\n消息 {}   ·   系统提示 {}   ·   本轮上下文 {}   ·   工具定义 {}{history}\n底栏显示当前会话的占用估算。用 /context all 查看请求分段和指令来源。",
            report.total_tokens,
            report.segment_tokens,
            report.prompt_tokens,
            report.turn_context_tokens,
            report.tool_tokens
        ))
    }
}
