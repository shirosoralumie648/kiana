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
                if !self.session.plan_state().plan_mode {
                    self.session.enter_plan_mode().map_err(|e| e.to_string())?
                }
                self.notice = "计划模式已开启   /plan status 查看   /plan off 退出".into();
                if let PlanCommand::Prompt(prompt) = action {
                    self.send(rpc, prompt).await?
                }
            }
            PlanCommand::Off => {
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

    async fn attach(&mut self, input: &str) -> Result<(), String> {
        if input.is_empty() {
            return Err("请用 /attach 图片路径 添加图片。".into());
        }
        let path = std::path::Path::new(&self.cwd).join(input.trim_matches(['"', '\'']));
        let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
        let mime = kiana_core::mime::detect_supported_image_mime_type(&bytes)
            .ok_or("无法识别这张图片。")?;
        use kiana_core::image_process::{ProcessImageResult, process_image};
        match process_image(&bytes, &mime, None) {
            ProcessImageResult::Ok {
                data, mime_type, ..
            } => {
                self.images
                    .push(json!({"type":"image","mimeType":mime_type,"data":data}));
                self.notice = format!("已添加 {}  ·  /detach 移除", clip(input, 50));
                Ok(())
            }
            ProcessImageResult::Err { message } => Err(message),
        }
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
    fn other_tab(&self, name: &str, args: &str, command: &str) -> bool {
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
                link.switch(command);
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
        if self.other_tab(name, args, command) {
            return Ok(());
        }
        crate::product::slash(&self.session.settings_manager(), name);
        if self.local_project && name == "/diff" {
            return self.show_diff(args);
        }
        self.scroll = 0;
        match name {
            "/quit" | "/exit" | "/q" if args.is_empty() => self.exit = Some(Exit::Quit),
            "/help" | "/" => self.feed.note(
                false,
                if self.work {
                    format!("{HELP}\n/model 选择模型    /effort 调整推理强度    /permissions 检查权限\n\n/work list  查看工作     /work home  回到管家")
                } else {
                    format!("{}\n{HELP}\nShift+Tab 切换权限档位    /permissions 查看或切换权限    /permissions report 查看权限与沙箱\n/model ↑↓ 选模型，←→ 调推理强度，Tab 切换保存范围    /effort 聚焦强度\nCtrl+N 新建会话    Ctrl+G 或 /resume 恢复会话    /fork 从旧问题创建分支",crate::terminal_ui::shell::commands::HELP)
                },
            ),
            "/init" if args.is_empty() => return self.init_project(),
            "/trust" if args.is_empty() => return self.trust_panel(),
            "/login" | "/logout" => return self.provider_panel(name == "/logout", args),
            "/compact" => return self.compact(args),
            "/rewind" | "/undo" if args.is_empty() => return self.rewind_menu(rpc, name == "/undo").await,
            "/settings" => {
                let text = crate::product::settings(&self.session.settings_manager(), args)?;
                self.feed.note(false, text);
            }
            "/new" if !self.work && args.is_empty() => return Box::pin(self.switch_to(rpc, None)).await,
            "/resume" if !self.work => return self.session_picker(Picker::Sessions, args),
            "/fork" if !self.work => return self.session_picker(Picker::Fork, args),
            "/tools" => self.notice = self.feed.toggle_all(),
            "/files" if self.local_project => return self.start_files().await,
            "/mcp" if args.is_empty() => self.mcp_menu(),
            "/skills" | "/history" => {
                let kind = if name == "/skills" {
                    Picker::Skills
                } else {
                    Picker::History
                };
                self.pick(kind);
                self.query = Editor::new(args)
            }
            "/approvals" => return self.approvals.open(args),
            "/permissions" if !self.work => return self.permission_panel(args),
            "/model" => return self.model(args).await,
            "/effort" => return self.effort(args),
            "/plan" => return Box::pin(self.plan(rpc, command)).await,
            "/rename" => {
                if args.is_empty() || args.contains('\n') {
                    return Err("请用 /rename 新名称 命名会话。".into());
                }
                self.session.set_session_name(args);
                self.notice = "已更新会话名称".into()
            }
            "/home" if self.can_return_to_desk && args.is_empty() => return Box::pin(self.work_command("home")).await,
            "/work" | ":work" if self.work => return Box::pin(self.work_command(args)).await,
            "/work" | ":work" => self
                .feed
                .note(false, "请在终端运行 kiana work 打开私人管家和团队。"),
            "/ultra" => {
                if self.ultra.resume(){return Ok(())}
                self.idle()?;
                if !self.local_project {return Err("多方案比较需要本地 Git 项目。".into())}
                let project=crate::terminal_ui::ultra::Project::agent(self.session.clone());
                return self.ultra.open(project,args).await;
            }
            "/attach" => return self.attach(args).await,
            "/detach" => {
                self.images.clear();
                self.notice = "已移除待发送的图片".into()
            }
            "/copy" => {
                let text = self.feed.last_answer().ok_or("还没有可以复制的回复。")?;
                kiana_core::clipboard::copy_to_clipboard(text)
                    .await
                    .map_err(|e| e.to_string())?;
                self.notice = "已复制最近一次回复".into()
            }
            "/status" if args.is_empty() => self.feed.note(false, self.session_summary()),
            "/context" if args.is_empty() => self.feed.note(false, self.request_summary()?),
            "/runtime" | ":runtime" | "/status" | "/cost" | "/usage" | "/context"
            | "/permissions" | "/tasks" | "/todos" | "/agents" => {
                let text = if matches!(name, "/runtime" | ":runtime") {
                    match args {
                        "" => "/status --runtime",
                        "--json" => "/status --runtime --json",
                        _ => return Err("用法 /runtime [--json]".into()),
                    }
                } else {
                    command
                };
                let output = Box::pin(panel_commands::execute_headless(&self.session, text))
                    .await
                    .ok_or("不可用的命令。")??;
                self.feed.note(false, output);
            }
            _ if builtin(name) => return Err(unavailable(name)),
            _ if self.resources.iter().any(|c| c.label == name) => {
                self.idle()?;
                // The session splits a slash command at the first ASCII
                // space. A pasted newline must also delimit its arguments.
                let command = command.replacen(char::is_whitespace, " ", 1);
                return self.send(rpc, &command).await;
            }
            _ => {
                return Err(format!(
                    "未知命令 {}   按 Ctrl+P 查看可用命令",
                    clip(name, 36)
                ));
            }
        }
        Ok(())
    }
}

fn builtin(name: &str) -> bool {
    let name =
        kiana_core::slash_commands::canonical_slash_command_name(name.trim_start_matches('/'));
    kiana_core::slash_commands::builtin_slash_commands()
        .iter()
        .any(|cmd| cmd.name == name)
}

fn unavailable(name: &str) -> String {
    let hint = match name {
        "/memory" => "终端中运行 kiana memory --help",
        "/export" => "运行 kiana sessions --help 查看会话管理命令",
        "/review" | "/commit" | "/pr" => "输入任务说明，或用 /diff 查看改动",
        _ => "按 Ctrl+P 选择已接通的命令，或运行 kiana --help=full",
    };
    format!("{} 这个命令还没在终端里实现。{hint}", clip(name, 36))
}

const HELP: &str = "Kiana · 快捷键\nEnter 发送    Ctrl+J / Shift+Enter 换行    ↑↓ 输入历史或多行移动\nCtrl+P 命令    Ctrl+O 全部工具输出    Alt+O 最近一项    PgUp / PgDn 翻页    End 回到底部\nCtrl+↑/↓ 浏览对话    Enter 展开或收起    c 复制当前内容    Esc 回到输入\nCtrl+R 查找输入历史    Ctrl+S 暂存或换回草稿    /skills 选择技能\n运行中 Enter 追加    Tab 排队    ↑ 取回    Ctrl+Q 暂停或继续队列\nCtrl+Z 撤销    Alt+Z 重做    Ctrl+←/→ 按词移动    Ctrl+W 剪切上个词    Ctrl+Y 粘回\n鼠标点选    滚轮翻阅    Ctrl+\\ 切换终端选字复制\n/init 起草 AGENTS.md    /trust 项目信任    /login 登录渠道    /logout 退出渠道\n/compact [要求] 压缩对话    /undo 撤销上一轮    /rewind 或双按 Esc 选择回退点\nEsc 停止当前任务    Ctrl+C 清空输入，空输入时连按两次退出\n/plan 先做计划    /plan status 查看计划    /plan off 退出计划\n/plan edit 编辑正文    /plan approve 提交当前版本\n/attach 路径 添加图片    /copy 复制回复    /quit 退出";
