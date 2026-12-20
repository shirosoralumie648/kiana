use super::*;

pub(super) fn phase(s: Phase) -> &'static str {
    match s {
        Phase::Queued => "待执行",
        Phase::Working => "撰写中",
        Phase::Project => "项目现场",
        Phase::Review => "待你确认",
        Phase::Done => "已交付",
        Phase::Failed => "需处理",
        Phase::Cancelled => "已停止",
    }
}

pub(super) fn status(s: Status) -> &'static str {
    match s {
        Status::Running => "进行中",
        Status::Waiting => "等待中",
        Status::Completed => "已完成",
        Status::Paused => "已暂停",
        Status::Failed => "需处理",
        Status::Cancelled => "已停止",
    }
}

pub(super) fn trigger(t: &Trigger) -> String {
    match t {
        Trigger::Manual => "手动".into(),
        Trigger::Daily { at } => format!("每天 {at}"),
        Trigger::Accepted { project } => format!("{project} 验收后"),
    }
}

pub(super) fn chain(f: &Flow, s: &Step) -> String {
    if s.after.is_empty() {
        return "起点".into();
    }
    s.after
        .iter()
        .filter_map(|id| f.steps.iter().find(|p| p.id == *id))
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(" + ")
}

pub(super) fn artifact_key(r: &Run, k: usize, d: &Delivery) -> String {
    format!("{}/{k}/{}", r.id, d.attempt)
}

impl Ui {
    pub(super) fn run_step(&self, id: &str) -> Result<(&Run, usize)> {
        let r = self.board.run(id)?;
        let i = r
            .stages
            .iter()
            .position(|s| s.id == self.selected)
            .ok_or("请先选择一个步骤。")?;
        Ok((r, i))
    }

    pub(super) fn project(&self) -> Option<&Value> {
        self.portfolio["tickets"]
            .as_array()?
            .iter()
            .find(|p| p["id"] == self.selected)
    }

    pub(super) fn items(&self) -> Vec<Item> {
        let t = self.team().ok();
        let mut items = vec![];
        match &self.page {
            Page::Owners(target) => {
                for d in self.board.responsibilities(target).unwrap_or_default() {
                    let details = if d.waiting_on.is_empty() {
                        format!("{} / {}", d.team_name, d.flow)
                    } else {
                        format!("{} · 等 {}", d.team_name, d.waiting_on.join("、"))
                    };
                    let count = if d.downstream > 0 {
                        format!(" · 影响 {} 项", d.downstream)
                    } else {
                        String::new()
                    };
                    let paused = if d.paused { "已暂停 · " } else { "" };
                    let load = if d.parallel > 1 {
                        format!("（{} 项在手）", d.parallel)
                    } else {
                        String::new()
                    };
                    items.push(Item::new(
                        format!("{}/{}", d.run, d.step),
                        format!("{}{} → {}", d.owner, load, d.output),
                        details,
                        format!("{paused}{}{count}", d.next),
                    ));
                }
            }
            Page::Teams => {
                for team in &self.board.teams {
                    items.push(Item::new(
                        &team.id,
                        &team.name,
                        &team.brief,
                        if team.id == self.team {
                            "当前团队".to_string()
                        } else {
                            format!("{} 人", team.roles.len())
                        },
                    ));
                }
                for template in templates() {
                    items.push(Item::new(
                        format!("+{}", template.id),
                        format!("＋ {}", template.name),
                        template.brief,
                        format!("{} 人模板", template.roles.len()),
                    ));
                }
                items.push(Item::new(
                    "+delivery",
                    "＋ 项目交付",
                    "确认方案 → 研发工程师到登记项目执行 → 核对交付报告",
                    "项目模板",
                ));
            }
            Page::People => {
                if let Some(team) = t {
                    items.push(Item::new(
                        "pm",
                        "团队助理",
                        "询问团队进展，推荐适合的流程",
                        "管家",
                    ));
                    for role in &team.roles {
                        items.push(Item::new(
                            &role.id,
                            &role.name,
                            &role.duty,
                            if role.tools.is_empty() {
                                "文字".into()
                            } else {
                                format!("{} 项工具", role.tools.len())
                            },
                        ));
                    }
                }
            }
            Page::Flows => {
                if let Some(team) = t {
                    for f in &team.flows {
                        items.push(Item::new(
                            &f.id,
                            &f.name,
                            self.board.trigger_alert(&team.id, &f.id).unwrap_or(&f.goal),
                            if self.board.trigger_alert(&team.id, &f.id).is_some() {
                                "U 重新启用".to_owned()
                            } else {
                                format!("{} · {} 步", trigger(&f.trigger), f.steps.len())
                            },
                        ));
                    }
                }
            }
            Page::Flow(id) => {
                if let Some(team) = t
                    && let Ok(f) = team.flow(id)
                {
                    for (i, s) in f.steps.iter().enumerate() {
                        let name = team
                            .role(&s.role)
                            .map(|p| p.name.as_str())
                            .unwrap_or_default();
                        items.push(Item::new(
                            &s.id,
                            format!("{}  {}  ·  {name}", i + 1, s.name),
                            format!("{} → {}", chain(f, s), s.instruction),
                            step_label(s),
                        ));
                    }
                }
            }
            _ => return self.activity_items(),
        }
        items
    }

    fn activity_items(&self) -> Vec<Item> {
        let mut items = vec![];
        match &self.page {
            Page::Progress => return self.progress_items(),
            Page::Tasks => {
                for r in self.board.runs.iter().rev() {
                    let state = r.status();
                    let done = r.stages.iter().filter(|s| s.phase == Phase::Done).count();
                    let needs = r
                        .stages
                        .iter()
                        .any(|s| matches!(s.phase, Phase::Review | Phase::Failed));
                    if match self.filter {
                        1 => !needs,
                        2 => matches!(state, Status::Completed | Status::Cancelled),
                        3 => r.team != self.team,
                        4 => state != Status::Completed,
                        _ => false,
                    } {
                        continue;
                    }
                    items.push(Item::new(
                        &r.id,
                        &r.goal,
                        format!("{}  /  {}", r.team_name, r.flow.name),
                        format!(
                            "{done}/{}  {}",
                            r.stages.len(),
                            if needs { "需处理" } else { status(state) }
                        ),
                    ));
                }
            }
            Page::Run(id) => {
                if let Ok(r) = self.board.run(id) {
                    for (i, s) in r.stages.iter().enumerate() {
                        let step = &r.flow.steps[i];
                        let name = r
                            .roles
                            .iter()
                            .find(|p| p.id == step.role)
                            .map(|p| p.name.as_str())
                            .unwrap_or("成员");
                        let what = if !s.problem.is_empty() {
                            s.problem.as_str()
                        } else {
                            s.output()
                                .map(Delivery::content)
                                .unwrap_or(&step.instruction)
                        };
                        items.push(Item::new(
                            &s.id,
                            format!("{}  {}  ·  {name}", i + 1, step.name),
                            what,
                            phase(s.phase),
                        ));
                    }
                }
            }
            Page::Files => {
                for (r, i, d) in self.artifacts() {
                    items.push(Item::new(
                        artifact_key(r, i, d),
                        format!("{}  ·  {}", r.flow.steps[i].name, d.author),
                        format!("{}  /  {}", r.goal, d.content()),
                        format!(
                            "v{} {}",
                            d.attempt,
                            if d.superseded {
                                "旧稿"
                            } else if d.ticket.is_some() {
                                "验收"
                            } else if d.edited.is_some() {
                                "已编辑"
                            } else {
                                "文稿"
                            }
                        ),
                    ));
                }
            }
            Page::Effort => {
                for (level, current) in model_catalog::effort_options(&self.session) {
                    items.push(Item::new(
                        level.clone(),
                        model_catalog::effort_label(&level).to_owned(),
                        "",
                        if current { "当前" } else { "" },
                    ));
                }
            }
            Page::Models => {
                for m in self.session.model_runtime().get_available_snapshot() {
                    let selected = self
                        .session
                        .model()
                        .is_some_and(|v| v.id == m.id && v.provider == m.provider);
                    let label = model_catalog::label(self.session.model_runtime(), &m);
                    items.push(Item::new(
                        format!("{}/{}", m.provider, m.id),
                        m.id,
                        format!("{}  ·  {}  ·  {label}", m.provider, m.api),
                        if selected { "当前" } else { "" },
                    ));
                }
            }
            Page::Projects => {
                for p in self.portfolio["tickets"].as_array().into_iter().flatten() {
                    items.push(Item::new(
                        p["id"].as_str().unwrap_or_default(),
                        p["objective"].as_str().unwrap_or_default(),
                        p["delivery"].as_str().unwrap_or_default(),
                        p["project"].as_str().unwrap_or_default(),
                    ));
                }
            }
            _ => {}
        }
        items
    }

    pub(super) fn page_title(&self) -> String {
        match &self.page {
            Page::Progress => format!(
                "进行中   /   需要你 {} · 在做 {} · 近 7 天已交付 {}",
                self.progress.action + self.approvals.cards.len(),
                self.progress.working,
                self.progress
                    .items
                    .len()
                    .saturating_sub(self.progress.action + self.progress.working)
            ),
            Page::Dispatch => "派工卡   /   尚未启动".into(),
            Page::Ticket(_) => "工单详情   /   项目回执".into(),
            Page::Tasks => format!(
                "任务总览   /   {}",
                ["全部", "待处理", "进行中", "当前团队", "已完成"][self.filter]
            ),
            Page::Owners(target) if target.is_empty() => "分工与阻塞   /   全部团队".into(),
            Page::Owners(target) => format!("分工与阻塞   /   {target}"),
            Page::Staff(PlanningScope::Create) => "PMP 组队   /   主 PM".into(),
            Page::Staff(PlanningScope::Checkpoint { run, step }) => self
                .board
                .run(run)
                .ok()
                .and_then(|r| r.flow.steps.iter().find(|s| s.id == *step))
                .map(|s| format!("Sub-PM 简报   /   {}", s.name))
                .unwrap_or_else(|| "任务已删除".into()),
            Page::Staff(PlanningScope::Package { flow, step }) => self
                .team()
                .and_then(|t| t.flow(flow))
                .ok()
                .and_then(|f| f.steps.iter().find(|s| s.id == *step))
                .map(|s| format!("Sub-PM 分工   /   {}", s.name))
                .unwrap_or_else(|| "工作包已变更".into()),
            Page::Thread(id) if id == "pm" => "团队助理".into(),
            Page::Thread(id) => self
                .team()
                .and_then(|t| t.role(id))
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            Page::Flow(id) => self
                .team()
                .and_then(|t| t.flow(id))
                .map(|f| format!("流程   /   {}", f.name))
                .unwrap_or_default(),
            Page::Run(id) => self
                .board
                .run(id)
                .map(|r| {
                    format!(
                        "{}   /   {}   ·   {}",
                        r.team_name,
                        r.flow.name,
                        status(r.status())
                    )
                })
                .unwrap_or_default(),
            Page::Teach(id) => self
                .team()
                .and_then(|t| t.role(id))
                .map(|p| format!("带教   /   {}", p.name))
                .unwrap_or_default(),
            Page::Design(new) => if *new {
                "请管家设计新团队"
            } else {
                "请管家完善当前团队和流程"
            }
            .into(),
            Page::Document(title, _) => title.clone(),
            Page::Site(review) => review.title(),
            Page::Models => "切换当前模型".into(),
            Page::Effort => "调整推理强度".into(),
            Page::Help => "键盘与指令".into(),
            Page::Browser => "本机网页 · 私人访问链接".into(),
            p => TITLES[p.group()].into(),
        }
    }
}

pub(super) fn step_details(t: &Team, f: &Flow, s: &Step) -> Result<String> {
    let role = t.role(&s.role)?;
    let mut lines = vec![
        format!("负责人  {}  ·  {}", role.name, step_label(s)),
        format!("前置步骤  {}", chain(f, s)),
        format!(
            "完成后  {}",
            if s.review {
                "等你确认"
            } else {
                "自动继续"
            }
        ),
    ];
    if let Some(target) = f.steps.iter().find(|p| p.id == s.return_to) {
        lines.push(format!("评审可退回  {}", target.name));
    }
    lines.push(format!(
        "\n任务说明\n{}\n\n交付标准\n{}",
        s.instruction, role.standard
    ));
    if !s.project.is_empty() {
        lines.push(format!(
            "\n项目  {}\n可申请的工具  {}\n验收条件\n{}",
            s.project,
            role.tools.join("、"),
            s.checks.join("\n")
        ));
    }
    lines.push(format!(
        "\n流程目标\n{}\n触发方式  {}",
        f.goal,
        trigger(&f.trigger)
    ));
    Ok(lines.join("\n"))
}

fn step_label(s: &Step) -> String {
    let mode = if !s.project.is_empty() {
        &s.project
    } else if !s.return_to.is_empty() {
        "评审"
    } else {
        "文字"
    };
    format!("{mode}{}", if s.review { " · 确认" } else { "" })
}

/// Empty keys introduce a section. Keep actions short enough to scan at 80 columns.
pub(super) const HELP: &[(&str, &str)] = &[
    ("", "导航"),
    ("F1 · F2 · F3 · F4", "私人管家、进行中、产物、流程"),
    ("F5 · F6 · F7 · F8", "成员、项目、团队、帮助"),
    ("Tab / Shift+Tab", "切换栏目。输入命令或成员名时补全"),
    ("↑↓  Enter  Esc", "选择、打开、返回。首页也可直接打字"),
    ("Ctrl+P / Alt+K", "搜索指令。也可在空输入区按 /"),
    ("Ctrl+G / F9", "定位优先事项，先看需要你的工作"),
    ("Ctrl+F", "在列表中查找。按 Enter 定位，再按一次打开"),
    ("PgUp / PgDn", "翻阅对话、文档或右侧预览"),
    ("Home / End", "跳到列表或文档的开头与末尾"),
    ("鼠标左键", "点击栏目和入口。单击选中，再点已选项打开"),
    ("滚轮", "滚动指针所在的列表、预览或对话"),
    ("Ctrl+\\", "切换鼠标操作和终端选字复制"),
    ("", "对话"),
    ("@成员名", "↑↓ 选人，Tab 补全。只发名字进入单聊"),
    ("@团队名/成员名", "指定另一支团队的收件人"),
    ("Ctrl+J / Shift+Enter", "换行。Enter 发送"),
    ("Ctrl+S / Ctrl+R", "暂存或换回当前草稿，查找本对话的输入"),
    (
        "Ctrl+Z / Alt+Z",
        "撤销或重做。Ctrl+W 剪切上个词，Ctrl+Y 粘回",
    ),
    (
        "管家回复时",
        "Enter 排队，↑ 取回。Ctrl+Q 暂停或继续队列，Esc 停止本轮",
    ),
    ("Ctrl+U / Ctrl+K", "清除光标左侧或右侧的内容"),
    ("Ctrl+C", "停止当前回答，空闲时退出"),
    ("/work agenda", "日程和跟进事项"),
    ("/work personal", "个人话题。/work profile 查看偏好"),
    ("/model", "选择对话模型。/runtime 查看渠道和遥测"),
    ("/settings", "查看或设置匿名使用数据偏好"),
    ("/effort", "按模型可用档位调整推理强度"),
    ("/cost", "核对当前会话用量"),
    ("", "团队与交付"),
    ("F7  P / M", "请主 PM 按交付组队，或手动分工"),
    ("/pmp skills", "查看管理技能。/owners 查看分工与阻塞"),
    ("/refine 条件", "在最新一轮分工建议上补充要求"),
    ("/adopt", "核对并采用建议。启动流程另按 R"),
    ("/new /design", "设计新团队或当前团队的流程"),
    ("F5  A / T / K", "委派任务、对话带教、补充成员专属资料"),
    ("F4  R / N / E / D", "运行、新建、编辑、请助理设计流程"),
    ("F4  Enter  S", "选工作包，请 Sub-PM 补充同级分工"),
    ("步骤  N / E / X", "添加、修改、移除。U 核对并恢复触发器"),
    ("F2  Enter", "查看工单或团队任务。/tasks 进入原团队任务列表"),
    (
        "/approvals",
        "查看待处理的项目审批，A 允许一次，T 本次派工，D 拒绝",
    ),
    ("/dispatch", "重开派工卡。Enter 开始，E 改要求，P 只出计划"),
    ("工单详情", "V 看回执，A 收下，R 返工或重试，X 标为已读"),
    ("步骤  S / I", "查看 Sub-PM 简报或引用的交付"),
    ("验收  Y / E / B", "确认、编辑后通过、退回"),
    ("任务  R / P / X", "重试、暂停或恢复安排、停止后续工作"),
    ("F3  C", "把交付稿转交同团队成员或文字流程"),
    ("", "项目与连接"),
    ("F6", "在流程步骤上按 F6 定位关联工单"),
    ("kiana work link 别名", "在现场目录登记项目"),
    (
        "--project-dir 目录",
        "启动时给本次终端授权。项目有自己的模型与权限",
    ),
    (
        "F6  A / E / Y / V",
        "核对接单、填写答复、确认、查看已验收的答复",
    ),
    ("/work portfolio", "项目进展。/work incoming 查看跨设备消息"),
    ("/web", "打开同一档案的本机网页。链接请勿分享"),
    ("/web stop", "关闭网页并撤销本次邀请"),
    (
        "/quit",
        "退出工作台，暂停定时和新步骤。已接单项目在现场管理",
    ),
    (
        "kiana work --classic",
        "从系统终端单独打开个人 PM 的会话视图",
    ),
];
