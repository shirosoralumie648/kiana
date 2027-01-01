use super::*;

impl Item {
    pub(super) fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        tag: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            detail: detail.into(),
            tag: tag.into(),
            progress: None,
        }
    }
}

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
            Page::Progress => return self.progress_visible_items(),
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
                    items.extend(self.source_items(id));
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
            Page::Progress => progress::progress_title(self.locale, &self.progress_items()),
            Page::ProgressPreview(_) => "任务预览".into(),
            Page::Dispatch if matches!(&self.card, Some(dispatch::Review::Running(_))) => {
                self.locale.text("native.dispatch.followup_title")
            }
            Page::Dispatch => "派工卡   /   尚未启动".into(),
            Page::Ticket(_) => "工单详情   /   交接卡".into(),
            Page::Tasks => format!(
                "任务总览   /   {}",
                ["全部", "待处理", "进行中", "当前团队", "已完成"][self.filter]
            ),
            Page::Owners(target) if target.is_empty() => "分工与阻塞   /   全部团队".into(),
            Page::Owners(target) => format!("分工与阻塞   /   {target}"),
            Page::Staff(PlanningScope::Create) => self.locale.text("native.work.pmp"),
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
