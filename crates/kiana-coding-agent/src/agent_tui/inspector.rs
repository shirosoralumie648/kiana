//! Compact views over the active Kiana session. Detailed reports and JSON
//! stay with the session command handlers.
use super::*;
use crate::terminal_ui::style::{Hint, Ink, permission_badge};
use std::path::Path;

impl Ui {
    pub(super) fn permission(&self) -> (Ink, String) {
        let mode = self.session.permission_mode();
        if mode.is_none() && self.work {
            return (Hint, "默认权限".into());
        }
        let (symbol, ink) = permission_badge(mode);
        let label = mode.map_or_else(
            || self.locale.text("native.permission.off"),
            |mode| self.locale.permission(Some(mode)),
        );
        (ink, format!("{symbol} {label}"))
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
            .unwrap_or_else(|| format!("{} · /model", self.locale.text("shell.no_model")));
        let home = kiana_core::home_dir();
        let display_path = |path: &Path| status_path(path, home.as_deref(), 56);
        let mut lines = vec![
            format!("当前会话   ·   {}   ·   {}", self.permission().1, model),
            format!(
                "消息 {} 条   ·   工具调用 {} 次   ·   输入 {:.0}   输出 {:.0} tokens",
                stats.total_messages, stats.tool_calls, stats.tokens.input, stats.tokens.output
            ),
            format!("工作目录   {}", display_path(Path::new(&self.cwd))),
            format!("全局配置   {}", display_path(&global)),
            format!("项目配置   {}", display_path(&project)),
            format!("会话编号   {}", stats.session_id),
            if self.locale == Locale::English {
                format!("Cache hit   {}", stats.tokens.cache_hit_summary_en())
            } else {
                format!("缓存命中   {}", stats.tokens.cache_hit_summary())
            },
        ];
        if let Some(summary) = readonly_commands::cache_miss_summary(&self.session) {
            lines.push(summary);
        }
        if let Some(path) = stats.session_file {
            lines.push(format!("会话文件   {}", display_path(Path::new(&path))));
        }
        lines.push(self.session.background_usage_line());
        lines.extend(self.environment_source());
        lines.extend(self.feed.extension_lines());
        let (metrics, medians) = self.session.runtime_metrics_with_medians();
        lines.push(match (metrics.first_ms, metrics.latest_ms, metrics.max_ms) {
            (Some(first), Some(latest), Some(max)) => format!(
                "Kiana 自身耗时   首次 {first:.1} ms   ·   最新 {latest:.1} ms   ·   最大 {max:.1} ms"
            ),
            _ => "Kiana 自身耗时   暂无数据".to_owned(),
        });
        if let Some(medians) = medians {
            let samples = metrics.own_time_samples;
            let first = medians.first_ms;
            let last = medians.last_ms;
            lines.push(if self.locale == Locale::English {
                format!(
                    "Median ({samples} steps)   first 20 {first:.3} ms   ·   last 20 {last:.3} ms"
                )
            } else {
                format!(
                    "中位数（共 {samples} 步）   前 20 步 {first:.3} ms   ·   后 20 步 {last:.3} ms"
                )
            });
        }
        lines.push(metrics.idle_cpu_percent.map_or_else(
            || "空闲 CPU   暂无数据".to_owned(),
            |percent| format!("空闲 CPU   {percent:.1}%"),
        ));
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
        let last =
            kiana_session_core::virtual_models::find_latest_response(&self.session.messages())
                .map(|message| match message.usage.cache_read_evidence {
                    Some(evidence) if evidence.reported_requests > 0 => {
                        format!("{} token", evidence.reported_read)
                    }
                    Some(evidence) if evidence.unreported_requests > 0 => "未报告".to_owned(),
                    _ => "未知".to_owned(),
                })
                .unwrap_or_else(|| "暂无数据".to_owned());
        let history = kiana_session::context_command::tool_history(&report)
            .map(|line| format!("\n{line}"))
            .unwrap_or_default();
        let edits = kiana_session::context_command::edit_summary(&self.session)
            .map(|text| format!("\n{text}"))
            .unwrap_or_default();
        let archived = if report.archived.is_empty() {
            String::new()
        } else {
            format!(
                "\n归档 {} 份 · 约 {} tokens（不计入当前请求）",
                report.archived.len(),
                report.archived_tokens()
            )
        };
        Ok(format!(
            "下次请求估算   ·   {} / {window}\n消息 {}   ·   系统提示 {}   ·   本轮上下文 {}   ·   工具定义 {}{history}{archived}\n最近一次请求缓存命中 {last}\n底栏显示当前会话的占用估算。用 /context all 查看请求分段和指令来源。{edits}",
            report.total_tokens,
            report.segment_tokens,
            report.prompt_tokens,
            report.turn_context_tokens,
            report.tool_tokens
        ))
    }
}

// Shorten only the displayed status projection; the session keeps its full path.
fn status_path(path: &Path, home: Option<&Path>, width: usize) -> String {
    use kiana_tui::text::{get_grapheme_segmenter, grapheme_width, visible_width};
    let displayed = if let Some(home) = home.filter(|home| !home.as_os_str().is_empty())
        && let Ok(rest) = path.strip_prefix(home)
    {
        if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
        }
    } else {
        path.display().to_string()
    };
    if visible_width(&displayed) <= width {
        return displayed;
    }
    // Retain the filename and the root, dropping intermediate directories first.
    if let Some(last) = displayed.rfind(['/', '\\']) {
        let prefix = if displayed.starts_with('~') {
            "~"
        } else if displayed.starts_with('/') {
            ""
        } else {
            displayed.split(['/', '\\']).next().unwrap_or("")
        };
        let candidate = format!(
            "{prefix}{}…{}{}",
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR,
            &displayed[last + 1..]
        );
        if visible_width(&candidate) <= width {
            return candidate;
        }
    }
    if width == 0 {
        return String::new();
    }
    let target_left = width.saturating_sub(1) / 2;
    let target_right = width.saturating_sub(1) - target_left;
    let parts: Vec<_> = get_grapheme_segmenter()
        .segment(&displayed)
        .map(|p| p.segment)
        .collect();
    let mut left = String::new();
    let mut used = 0;
    for part in &parts {
        let w = grapheme_width(part);
        if used + w > target_left {
            break;
        }
        left.push_str(part);
        used += w;
    }
    let mut right = Vec::new();
    used = 0;
    for part in parts.iter().rev() {
        let w = grapheme_width(part);
        if used + w > target_right {
            break;
        }
        right.push(*part);
        used += w;
    }
    right.reverse();
    format!("{left}…{}", right.concat())
}

#[cfg(test)]
mod status_path_tests {
    use super::*;
    use kiana_tui::text::visible_width;

    #[test]
    fn abbreviates_home_and_long_paths_only_for_display() {
        let home = Path::new("/home/alice");
        assert_eq!(status_path(home, Some(home), 56), "~");
        assert_eq!(
            status_path(&home.join("project").join("file.jsonl"), Some(home), 56),
            format!(
                "~{}project{}file.jsonl",
                std::path::MAIN_SEPARATOR,
                std::path::MAIN_SEPARATOR
            )
        );
        assert_eq!(
            status_path(Path::new("/home/alice2/file"), Some(home), 56),
            "/home/alice2/file"
        );
        let long = home
            .join("very-long-project-directory-name")
            .join("another-directory")
            .join("session.jsonl");
        let displayed = status_path(&long, Some(home), 32);
        assert!(
            displayed.starts_with('~')
                && displayed.contains('…')
                && displayed.ends_with("session.jsonl")
        );
        assert!(visible_width(&displayed) <= 32);
        let unicode = status_path(
            Path::new("/a/这是很长很长很长很长很长的文件名称.jsonl"),
            None,
            16,
        );
        assert!(visible_width(&unicode) <= 16 && unicode.ends_with(".jsonl"));
    }
}
