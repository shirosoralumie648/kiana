//! Commands run locally and never leak a misspelt slash command to a model.
use super::*;
use crate::terminal_ui::style::clip;

const ACTIONS: &[(&str, &str)] = &[
    ("model", "选择对话模型"),
    ("model info", "查看当前模型能力与请求记录"),
    ("model refresh", "刷新渠道列表与本地模型配置"),
    ("plan", "先做计划  ·  /plan off 退出"),
    ("plan edit", "编辑计划正文"),
    ("plan approve", "提交当前计划审批"),
    ("status", "查看当前会话"),
    ("effort", "调整推理强度"),
    ("skills", "选择当前会话技能"),
    ("history", "查找输入历史  ·  Ctrl+R"),
    ("permissions", "检查权限和沙箱"),
    ("tools", "展开或折叠工具输出  ·  Ctrl+O"),
    ("context", "估算下次请求的上下文占用"),
    ("runtime", "检查渠道、模型和遥测"),
    ("usage", "查看用量"),
    ("cost", "查看本次会话费用"),
    ("todos", "查看计划步骤"),
    ("tasks", "检查后台任务"),
    ("agents", "查看可用的子代理"),
    ("attach", "添加图片  ·  /attach 路径"),
    ("detach", "移除待发送的图片"),
    ("copy", "复制最近一次回复"),
    ("rename", "重命名会话  ·  /rename 名称"),
    ("help", "快捷键与使用说明"),
    ("quit", "退出终端"),
];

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
    // Freeze the displayed choices while the picker is open. In particular,
    // drawing a frame should not clone the provider catalog, and a refresh
    // must not change the ID under the selection. Revalidate it on submit.
    pub(super) fn pick(&mut self, kind: Picker) {
        let mut items = Vec::new();
        match kind {
            Picker::Actions => {
                if self.work {
                    items.push(Choice::new(
                        "work",
                        "/work",
                        "工作列表  ·  /work home 回到管家",
                    ));
                    if self.can_return_to_desk {
                        items.push(Choice::new(
                            "work home",
                            "/work home",
                            "回到私人管家的团队工作台",
                        ));
                    }
                }
                for (id, hint) in ACTIONS {
                    items.push(Choice::new(*id, &format!("/{id}"), hint))
                }
                if !self.work {
                    for (name, hint) in [
                        ("resume", "切换本项目会话  ·  Ctrl+G"),
                        ("new", "新建会话  ·  Ctrl+N"),
                        ("fork", "从之前的问题创建分支"),
                    ] {
                        items.push(Choice::new(name, &format!("/{name}"), hint));
                    }
                }
                if self.local_project {
                    items.push(Choice::new("diff", "/diff", "查看当前目录的 Git 改动"));
                    items.push(Choice::new(
                        "files",
                        "/files",
                        "插入项目文件路径  ·  Ctrl+T",
                    ))
                }
                items.extend(self.resources.iter().cloned());
            }
            Picker::Sessions | Picker::Fork => {}
            Picker::Files => items = std::mem::take(&mut self.files.choices),
            Picker::Skills => items.extend(
                self.resources
                    .iter()
                    .filter(|r| r.id.starts_with("skill:"))
                    .cloned(),
            ),
            Picker::History => {
                for (i, text) in self.history.iter().enumerate().rev() {
                    items.push(Choice::new(i.to_string(), text, ""));
                }
            }
            Picker::Models => {
                let active = self.session.model();
                for model in self.session.model_runtime().get_available_snapshot() {
                    let key = format!("{}/{}", model.provider, model.id);
                    let prefix = if active
                        .as_ref()
                        .is_some_and(|a| a.id == model.id && a.provider == model.provider)
                    {
                        "✓ 当前  "
                    } else {
                        ""
                    };
                    items.push(Choice::new(
                        key,
                        &model.id,
                        &format!(
                            "{prefix}{}  ·  {}  ·  {}",
                            model.provider,
                            model_catalog::label(self.session.model_runtime(), &model),
                            model.api
                        ),
                    ));
                }
            }
            Picker::Effort => {
                for (level, current) in model_catalog::effort_options(&self.session) {
                    items.push(Choice::new(
                        &level,
                        &level,
                        if current { "✓ 当前" } else { "" },
                    ));
                }
            }
        }
        self.picker = Some(kind);
        self.query = Editor::default();
        self.selected = if matches!(kind, Picker::Models | Picker::Effort) {
            items
                .iter()
                .position(|v| v.hint.starts_with('✓'))
                .unwrap_or(0)
        } else {
            0
        };
        self.picker_rows = items;
    }

    pub(super) fn close_picker(&mut self) {
        self.sessions.cancel();
        self.picker = None;
        self.picker_rows.clear();
    }

    pub(super) fn choices(&self) -> std::borrow::Cow<'_, [Choice]> {
        if self.query.text.trim().is_empty() {
            std::borrow::Cow::Borrowed(&self.picker_rows)
        } else {
            std::borrow::Cow::Owned(menu::filter(self.picker_rows.clone(), &self.query.text))
        }
    }

    pub(super) async fn picker_key(&mut self, rpc: &mut Rpc, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        let kind = self.picker.unwrap();
        if kind == Picker::Models {
            if is("ctrl+r") {
                self.start_catalog(true, "")?;
                return Ok(());
            }
            if is("ctrl+o") {
                let selected = self
                    .choices()
                    .get(self.selected)
                    .cloned()
                    .ok_or("没有选中的模型。")?;
                let text = model_catalog::details(&self.session, &selected.id)?;
                self.close_picker();
                self.feed.note(false, text);
                return Ok(());
            }
        }
        if kind == Picker::Files
            && is("backspace")
            && self.query.text.is_empty()
            && !self.files.dir.is_empty()
        {
            return self.file_parent().await;
        }
        if is("escape")
            || is("ctrl+c")
            || is("ctrl+p")
            || is("alt+k")
            || is("backspace") && self.query.text.is_empty()
        {
            self.close_picker();
        } else if is("up") || is("down") || kind == Picker::History && is("ctrl+r") {
            self.selected = menu::cycle(self.selected, self.choices().len(), !is("up"));
        } else if is("enter") || is("tab") {
            let selected = self.choices().get(self.selected).cloned();
            let typed = self.query.text.trim().to_owned();
            let choice = selected.as_ref();
            if matches!(kind, Picker::Sessions | Picker::Fork) {
                if is("tab") || self.sessions.loading() {
                    return Ok(());
                }
                return Box::pin(self.switch_to(rpc, choice)).await;
            }
            if kind == Picker::Files {
                return self
                    .choose_path(choice.ok_or("没有匹配的路径。按 Esc 返回。")?)
                    .await;
            }
            if matches!(kind, Picker::Skills | Picker::History) {
                let entry = choice.ok_or("没有匹配项。按 Esc 返回。")?;
                if kind == Picker::Skills {
                    self.pick(Picker::Actions);
                    self.query = Editor::new(format!("{} ", entry.id));
                } else if let Ok(i) = entry.id.parse::<usize>()
                    && let Some(text) = self.history.get(i).cloned()
                {
                    self.close_picker();
                    self.recalled = Some((i, self.draft.clone()));
                    self.draft.recall(&text);
                }
                return Ok(());
            }
            if is("tab") {
                if let Some(item) = choice {
                    self.query = Editor::new(if kind == Picker::Actions {
                        format!("{} ", item.id)
                    } else {
                        item.id.clone()
                    });
                    self.selected = 0;
                }
                return Ok(());
            }
            let command = match kind {
                Picker::Actions
                    if typed.contains(char::is_whitespace)
                        || choice.is_none()
                        || matches!(typed.as_str(), "exit" | "q") =>
                {
                    format!("/{typed}")
                }
                Picker::Actions => {
                    let id = &choice.unwrap().id;
                    if matches!(id.as_str(), "attach" | "rename")
                        || (id == "quit" && typed != "quit")
                        || (self.resources.iter().any(|r| r.id == *id)
                            && !self.query.text.ends_with(' '))
                    {
                        self.query = Editor::new(format!("{id} "));
                        self.selected = 0;
                        return Ok(());
                    }
                    format!("/{id}")
                }
                Picker::Skills
                | Picker::History
                | Picker::Files
                | Picker::Sessions
                | Picker::Fork => unreachable!(),
                Picker::Models | Picker::Effort => {
                    let name = if kind == Picker::Models {
                        "model"
                    } else {
                        "effort"
                    };
                    let id = &choice.ok_or("没有匹配项。按 Esc 返回。")?.id;
                    format!("/{name} {id}")
                }
            };
            self.close_picker();
            self.command(rpc, &command).await?;
        } else {
            self.query.key(key);
            self.selected = 0;
        }
        Ok(())
    }

    fn start_catalog(&mut self, force: bool, provider: &str) -> Result<(), String> {
        self.catalog
            .start(self.session.model_runtime(), force, provider)?;
        if force {
            self.notice = "正在刷新模型目录…".into();
        }
        Ok(())
    }

    pub(super) async fn poll_catalog(&mut self) -> bool {
        let Some(status) = self.catalog.poll().await else {
            return false;
        };
        if self.picker == Some(Picker::Models) {
            let focused = self.choices().get(self.selected).map(|row| row.id.clone());
            let query = std::mem::take(&mut self.query);
            self.pick(Picker::Models);
            self.query = query;
            self.selected = focused
                .and_then(|id| self.choices().iter().position(|row| row.id == id))
                .unwrap_or_else(|| self.selected.min(self.choices().len().saturating_sub(1)));
            self.notice = status;
        }
        true
    }

    async fn model(&mut self, key: &str) -> Result<(), String> {
        self.idle()?;
        let (action, arg) = key.split_once(' ').unwrap_or((key, ""));
        if action == "info" {
            self.feed
                .note(false, model_catalog::details(&self.session, arg.trim())?);
            return Ok(());
        }
        if key.is_empty() || action == "refresh" {
            self.start_catalog(action == "refresh", arg.trim())?;
            self.pick(Picker::Models);
            return Ok(());
        }
        let model = model_catalog::lookup(&self.session, key)?;
        let id = format!("{}/{}", model.provider, model.id);
        self.session
            .set_model(model, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        self.context_percent.take();
        self.notice = format!("已切换至 {id}");
        Ok(())
    }
    fn effort(&mut self, key: &str) -> Result<(), String> {
        self.idle()?;
        if !self.session.supports_thinking() {
            return Err("当前模型不支持调整推理强度。".into());
        }
        if key.is_empty() {
            self.pick(Picker::Effort);
            return Ok(());
        }
        self.notice = model_catalog::set_effort(&self.session, key)?;
        Ok(())
    }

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
    pub(super) async fn command(&mut self, rpc: &mut Rpc, command: &str) -> Result<(), String> {
        let (name, args) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        let args = args.trim();
        if self.local_project && name == "/diff" {
            return self.show_diff(args);
        }
        self.scroll = 0;
        match name {
            "/quit" | "/exit" | "/q" if args.is_empty() => self.exit = Some(Exit::Quit),
            "/help" | "/" => self.feed.note(
                false,
                if self.work {
                    format!("{HELP}\n\n/work list  查看工作     /work home  回到管家")
                } else {
                    format!("{HELP}\nCtrl+N 新建会话    Ctrl+G 或 /resume 恢复会话    /fork 从旧问题创建分支")
                },
            ),
            "/new" if !self.work && args.is_empty() => return Box::pin(self.switch_to(rpc, None)).await,
            "/resume" if !self.work => return self.session_picker(Picker::Sessions, args),
            "/fork" if !self.work => return self.session_picker(Picker::Fork, args),
            "/tools" => self.notice = self.feed.toggle_all(),
            "/files" if self.local_project => return self.start_files().await,
            "/skills" | "/history" => {
                let kind = if name == "/skills" {
                    Picker::Skills
                } else {
                    Picker::History
                };
                self.pick(kind);
                self.query = Editor::new(args)
            }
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
            "/work" | ":work" if self.work => return Box::pin(self.work_command(args)).await,
            "/work" | ":work" => self
                .feed
                .note(false, "请在终端运行 kiana work 打开私人管家和团队。"),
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

const HELP: &str = "Kiana · 快捷键\nEnter 发送    Ctrl+J / Shift+Enter 换行    ↑↓ 输入历史或多行移动\nCtrl+P 命令    Ctrl+O 全部工具输出    Alt+O 最近一项    PgUp / PgDn 翻页\nCtrl+R 查找输入历史    Ctrl+S 暂存或换回草稿    /skills 选择技能\n运行中 Enter 追加    Tab 排队    ↑ 取回    Ctrl+Q 暂停或继续队列\nCtrl+Z 撤销    Alt+Z 重做    Ctrl+←/→ 按词移动    Ctrl+W 剪切上个词    Ctrl+Y 粘回\n鼠标点选    滚轮翻阅    Ctrl+\\ 切换终端选字复制\nEsc 停止当前任务    Ctrl+C 清空输入或退出\n/model 选择模型    /effort 调整推理强度    /permissions 检查权限\n/plan 先做计划    /plan status 查看计划    /plan off 退出计划\n/plan edit 编辑正文    /plan approve 提交当前版本\n/attach 路径 添加图片    /copy 复制回复    /quit 退出";
