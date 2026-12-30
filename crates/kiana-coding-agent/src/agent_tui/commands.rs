//! Commands run locally and never leak a misspelt slash command to a model.
use super::*;
use crate::terminal_ui::style::clip;

pub(super) use crate::terminal_ui::shell::commands::AGENT as ACTIONS;

/// The RPC catalog already reflects trust, precedence and availability.
/// Ignore source paths and avoid shadowing terminal-owned commands.
pub(super) fn resources(catalog: &Value) -> Vec<Choice> {
    let mut seen = HashSet::new();
    catalog["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["name"].as_str()?;
            if id.is_empty()
                || id.contains(['/', '\\'])
                || id.chars().any(|c| c.is_whitespace() || c.is_control())
                || matches!(
                    id,
                    "work" | "files" | "diff" | "exit" | "q" | "new" | "resume" | "fork"
                )
                || ACTIONS.iter().any(|(key, _)| *key == id)
                || !seen.insert(id)
            {
                return None;
            }
            let kind = match row["source"].as_str()? {
                "skill" => "技能",
                "prompt" => "模板",
                "extension" => "扩展",
                _ => return None,
            };
            let hint = row["description"].as_str().unwrap_or_default();
            Some(Choice::new(
                id,
                &format!("/{id}"),
                &format!("{kind}  {hint}"),
            ))
        })
        .collect()
}

impl Ui {
    async fn plan(&mut self, rpc: &mut Rpc, command: &str) -> Result<(), String> {
        use panel_commands::PlanCommand;
        self.idle()?;
        let action =
            panel_commands::parse_plan_command(command).ok_or("用 /plan 进入计划模式。")??;
        match action {
            PlanCommand::Enter | PlanCommand::Prompt(_) => {
                self.ensure_writable()?;
                if !self.session.plan_state().plan_mode {
                    self.session.enter_plan_mode().map_err(|e| e.to_string())?
                }
                self.notice = "计划模式已开启   /plan status 查看   /plan off 退出".into();
                if let PlanCommand::Prompt(prompt) = action {
                    self.send(rpc, prompt).await?
                }
            }
            PlanCommand::Off => {
                self.ensure_writable()?;
                self.session
                    .leave_plan_mode_off()
                    .map_err(|e| e.to_string())?;
                self.notice = "已退出计划模式".into();
            }
            PlanCommand::Status => {
                let plan = self.session.plan_state();
                let status = if plan.plan_mode {
                    "规划中"
                } else if plan.approved {
                    "已批准"
                } else {
                    "未启用"
                };
                self.feed.note(
                    false,
                    format!(
                        "计划模式 · {status}  v{}\n计划编号  {}    审批  {}\n{}",
                        plan.revision,
                        plan.plan_id.as_deref().unwrap_or("未分配"),
                        if plan.approved {
                            "已批准"
                        } else {
                            "未批准"
                        },
                        plan::body(&plan)
                    ),
                );
            }
            PlanCommand::Edit => return self.edit_plan(),
            PlanCommand::Approve => self.approve_plan(),
        }
        Ok(())
    }

    async fn work_command(&mut self, args: &str) -> Result<(), String> {
        self.idle()?;
        let returning = self.can_return_to_desk && args == "home";
        if returning && (self.approval.is_some() || !self.events.pending_ids().is_empty()) {
            return Err("请先处理当前审批，再返回工作台。".into());
        }
        let old = self.scope();
        let result = panel_commands::execute_work(
            &self.session,
            if args.is_empty() { "list" } else { args },
        )
        .await;
        self.context_percent.take();
        if old != self.scope() {
            self.reset_conversation(old);
        }
        let output = result?;
        if returning && self.session.on_pm_home() {
            self.exit = Some(Exit::Desk);
        } else if output == "No works." && matches!(args, "" | "list") {
            self.feed.note(
                false,
                "还没有工作记录。输入 /work create 名称 开始一项工作。",
            );
        } else {
            self.feed.note(false, output);
        }
        Ok(())
    }
    fn other_tab(&mut self, name: &str, args: &str, command: &str) -> bool {
        if let Some(link) = &self.nav.link {
            let cmd = name.trim_start_matches(['/', ':']);
            if cmd == "agent" && args.is_empty() {
                if self.work {
                    link.switch("");
                }
                return true;
            }
            if self.work {
                // Keep /work list, /work home and other task commands local.
                return false;
            }
            if cmd == "work" {
                let target = match args {
                    "" => String::new(),
                    "home" => "/home".to_owned(),
                    _ => format!("/work {args}"),
                };
                link.switch(&target);
                return true;
            }
            if crate::terminal_ui::shell::commands::work_command(cmd) {
                self.notice = link.offer(command);
                return true;
            }
        }
        false
    }

    pub(super) async fn command(&mut self, rpc: &mut Rpc, command: &str) -> Result<(), String> {
        let (name, args) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        let args = args.trim();
        if name == "/takeover" {
            if !args.is_empty() {
                return Err("用法 /takeover".into());
            }
            return self.takeover().await;
        }
        if name == "/side" {
            return self.side.command(rpc, args).await;
        }
        if self.other_tab(name, args, command) {
            return Ok(());
        }
        crate::product::slash(&self.session.settings_manager(), name);
        self.scroll = 0;
        if name == "/recover" {
            return self.recover_task(rpc, args).await;
        }
        if name == "/correct" {
            return Box::pin(self.correction(rpc, args)).await;
        }
        if name == "/answer" {
            return self.answer_brief(args);
        }
        let Some(action) = Action::parse(name) else {
            if self.resources.iter().any(|c| c.label == name) {
                self.idle()?;
                let command = command.replacen(char::is_whitespace, " ", 1);
                return self.send(rpc, &command).await;
            }
            return Err(format!(
                "未知命令 {}   按 Ctrl+P 查看可用命令",
                clip(name, 36)
            ));
        };
        if action.needs_project() && (!self.local_project || self.work) {
            return Err("请切换到本地项目的 Agent 标签执行此命令。".into());
        }
        self.dispatch_action(rpc, action, name, args, command).await
    }

    async fn dispatch_action(
        &mut self,
        rpc: &mut Rpc,
        action: Action,
        name: &str,
        args: &str,
        command: &str,
    ) -> Result<(), String> {
        match action {
            Action::Quit if args.is_empty() => self.request_exit(),
            Action::Help => self.show_help(),
            Action::Init if args.is_empty() => return self.init_project(),
            Action::SetupGithub if args.is_empty() => return self.setup_github(),
            Action::Trust if args.is_empty() => return self.trust_panel(),
            Action::Login => return self.provider_panel(name == "/logout", args).await,
            Action::Compact => return self.compact(args),
            Action::Rewind if args.is_empty() => {
                if name == "/redo" {
                    return self.redo_checkpoint(rpc).await;
                }
                return self.rewind_menu(rpc, name == "/undo").await;
            }
            Action::New if args.is_empty() => return Box::pin(self.switch_to(rpc, None)).await,
            Action::Resume => return self.session_picker(Picker::Sessions, args),
            Action::Fork => return self.session_picker(Picker::Fork, args),
            Action::Tree => return self.tree_menu(args),
            Action::Tools => self.notice = self.feed.toggle_all(),
            Action::Files => return self.start_files().await,
            Action::Diff => return self.show_diff(args),
            Action::Mcp => return self.mcp_command(args),
            Action::Browse => return self.browse_resources(name, args).await,
            Action::Approvals => return self.approvals.open(args),
            Action::Report if name == "/permissions" && !self.work => {
                return self.permission_panel(args);
            }
            Action::Report => return self.session_report(command, name, args).await,
            Action::Model => return self.model(args).await,
            Action::Effort => return self.effort(args),
            Action::Plan => return Box::pin(self.plan(rpc, command)).await,
            Action::Flow => return self.flow_command(args).await,
            Action::Goal => return Box::pin(self.goal(rpc, args)).await,
            Action::Rename => {
                self.ensure_writable()?;
                if args.is_empty() || args.contains('\n') {
                    return Err("请用 /rename 新名称 命名会话。".into());
                }
                self.session.set_session_name(args);
                self.notice = "已更新会话名称".into()
            }
            Action::Home if self.can_return_to_desk && args.is_empty() => {
                return Box::pin(self.work_command("home")).await;
            }
            Action::Work if self.work => return Box::pin(self.work_command(args)).await,
            Action::Work => self
                .feed
                .note(false, "请在终端运行 kiana work 打开私人管家和团队。"),
            Action::Ultra => {
                self.ultra_task(args).await?;
                return Ok(());
            }
            Action::LocalReport
                if name == "/worktree"
                    && !matches!(args.split_whitespace().next(), None | Some("list")) =>
            {
                return Box::pin(self.integration(rpc, command)).await;
            }
            Action::LocalReport => {
                let output = Box::pin(local_reports::report(self, name, args)).await?;
                self.feed.note(false, output);
            }
            Action::Integration => return Box::pin(self.integration(rpc, command)).await,
            Action::Memory
                if name == "/memory" && (args == "preview" || args.starts_with("preview ")) =>
            {
                return Box::pin(self.memory_preview(rpc, args["preview".len()..].trim())).await;
            }
            Action::Memory => return Box::pin(self.memory_command(args, name == "/dream")).await,
            Action::Export => return self.export_session(args),
            Action::Bug => {
                let report = kiana_core::redact::redact(
                    &format!(
                        "Kiana {} · {}\n{}\n{}",
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::OS,
                        args,
                        self.session_summary()
                    ),
                    &[],
                );
                self.feed.note(
                    false,
                    format!("问题报告草稿（仅本地，分享前请检查路径和描述）\n{report}"),
                );
            }
            Action::Attach => return self.attach(args).await,
            Action::Detach => {
                self.images.clear();
                self.notice = "已移除待发送的图片".into()
            }
            Action::Copy => {
                let text = self.feed.last_answer().ok_or("还没有可以复制的回复。")?;
                kiana_core::clipboard::copy_to_clipboard(text)
                    .await
                    .map_err(|e| e.to_string())?;
                self.notice = "已复制最近一次回复".into()
            }
            Action::Phone => return self.phone_command(args).await,
            Action::Config => return Box::pin(self.configure(rpc, name, args)).await,
            Action::Quit
            | Action::Init
            | Action::SetupGithub
            | Action::Trust
            | Action::Rewind
            | Action::New
            | Action::Home => return Err(format!("请检查 {name} 的参数或当前标签。")),
        }
        Ok(())
    }

    async fn browse_resources(&mut self, name: &str, args: &str) -> Result<(), String> {
        if name == "/skills" {
            let (action, query) = args.split_once(' ').unwrap_or((args, ""));
            let result = match action {
                "check" => Some(self.session.check_skill_steps(query.trim()).await?),
                "copies" | "compare" | "baseline" => {
                    Some(self.session.compare_skill_copies(args).await?)
                }
                _ => None,
            };
            if let Some(text) = result {
                self.feed.note(false, text);
                return Ok(());
            }
            self.pick(Picker::Skills);
        } else {
            self.pick(Picker::History);
        }
        self.query = Editor::new(args);
        Ok(())
    }

    async fn configure(&mut self, rpc: &mut Rpc, name: &str, args: &str) -> Result<(), String> {
        match name {
            "/settings" => return self.settings_command(args).await,
            "/config" => {
                let text = self.config_value(args).await?;
                self.session.settings_manager().flush().await;
                self.refresh_preferences();
                self.feed.note(false, text);
            }
            "/fast" => return self.fast_mode(args).await,
            "/autocompact" => return self.autocompact(args).await,
            "/theme" => return self.theme_menu(args).await,
            "/hooks" if args.is_empty() => self.open_panel(Panel::Hooks, self.hook_rows()),
            "/scoped-models" if args.is_empty() => {
                self.open_panel(Panel::Scopes, self.scope_rows())
            }
            "/reload" if args.is_empty() => {
                self.idle()?;
                self.reload_project(rpc).await?;
                self.notice = "已重载设置、技能、MCP 和项目指令".into();
            }
            _ => return Err(format!("请直接输入 {name}，无需参数。")),
        }
        Ok(())
    }

    async fn session_report(
        &mut self,
        command: &str,
        name: &str,
        args: &str,
    ) -> Result<(), String> {
        if name == "/tasks" && args.starts_with("closeout ") {
            self.ensure_writable()?;
            self.background.disable();
        }
        let text = match name {
            "/status" | "/session" if args.is_empty() => self.session_summary(),
            "/context" if args == "history" || args.starts_with("history ") => {
                self.session
                    .project_file_history(&args["history".len()..])
                    .await?
            }
            "/context" if args == "check" => self.session.check_project_instructions().await?,
            "/context" if args.is_empty() => {
                self.session.refresh_context_edit_scope().await;
                self.request_summary()?
            }
            _ => {
                let command = if matches!(name, "/runtime" | ":runtime") {
                    match args {
                        "" => "/status --runtime",
                        "--json" => "/status --runtime --json",
                        _ => return Err("用法 /runtime [--json]".into()),
                    }
                } else {
                    command
                };
                Box::pin(panel_commands::execute_headless(&self.session, command))
                    .await
                    .ok_or("请检查命令参数。")??
            }
        };
        self.feed.note(false, text);
        Ok(())
    }
}

use super::routes::Action;

#[cfg(test)]
mod tests;
