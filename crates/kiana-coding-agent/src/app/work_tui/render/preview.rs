//! Preview the selected entity using the office snapshot only. Never
//! open a project, request credentials, or start a job on cursor movement.
use super::*;

struct Preview {
    theme: Theme,
    width: usize,
    lines: Vec<String>,
}

impl Preview {
    fn heading(&mut self, s: &str) {
        if !self.lines.is_empty() {
            self.lines.push(String::new())
        }
        self.lines.push(self.theme.ink(Mint, &clip(s, self.width)))
    }
    fn text(&mut self, s: &str) {
        if !s.is_empty() {
            self.lines.extend(wrap(s, self.width))
        }
    }
    fn info(&mut self, s: &str) {
        for line in wrap(s, self.width) {
            self.lines.push(self.theme.ink(Hint, &line))
        }
    }
    fn team(&mut self, team: &Team) {
        self.text(&team.brief);
        self.heading(&format!("成员  {}", team.roles.len()));
        for role in &team.roles {
            self.lines.push(
                self.theme
                    .ink(Strong, &clip(&format!("· {}", role.name), self.width)),
            );
            self.lines.push(
                self.theme
                    .ink(Hint, &clip(&format!("  {}", role.duty), self.width)),
            )
        }
        if !team.flows.is_empty() {
            self.heading(&format!("流程  {}", team.flows.len()));
            for f in &team.flows {
                self.text(&format!("{}   ·   {} 步", f.name, f.steps.len()));
            }
        }
    }
    fn flow(&mut self, team: &Team, flow: &Flow) {
        self.text(&flow.goal);
        self.info(&format!("触发方式  {}", pages::trigger(&flow.trigger)));
        self.heading("交付顺序");
        let mut ready = std::collections::HashSet::new();
        // Display dependency levels, not a predicted schedule. The office
        // remains responsible for capacity, gates, and actual execution.
        while ready.len() < flow.steps.len() {
            let next = flow
                .steps
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    !ready.contains(&s.id) && s.after.iter().all(|id| ready.contains(id))
                })
                .collect::<Vec<_>>();
            if next.is_empty() {
                self.info("存在未解析的前置步骤");
                break;
            }
            let parallel = next.len() > 1;
            if parallel {
                self.lines
                    .push(self.theme.ink(Blue, &format!("┬ {} 项可并行", next.len())))
            }
            for (n, (i, s)) in next.iter().enumerate() {
                let role = team
                    .role(&s.role)
                    .map(|p| p.name.as_str())
                    .unwrap_or("成员");
                let marker = if !parallel {
                    "◇"
                } else if n + 1 == next.len() {
                    "└"
                } else {
                    "├"
                };
                let caption = format!("{marker} {:02}  {}", i + 1, s.name);
                self.lines.push(pair(
                    &self.theme.ink(Strong, &clip(&caption, self.width)),
                    &self.theme.ink(Text, &clip(role, self.width / 3)),
                    self.width,
                ));
                let gate = if s.review { "  ·  等你确认" } else { "" };
                let link = if s.after.is_empty() {
                    "起点".into()
                } else {
                    format!("接收 {}", pages::chain(flow, s))
                };
                let width = self.width.saturating_sub(5);
                if visible_width(&link) + visible_width(gate) > width {
                    for line in wrap(&link, width) {
                        self.lines
                            .push(self.theme.ink(Hint, &format!("     {line}")))
                    }
                    if s.review {
                        self.lines.push(self.theme.ink(Peach, "     等你确认"))
                    }
                } else {
                    self.info(&format!("     {link}{gate}"))
                }
                ready.insert(&s.id);
            }
        }
    }
    fn run(&mut self, run: &Run) {
        self.text(&run.goal);
        self.info(&format!("{}  /  {}", run.team_name, run.flow.name));
        let done = run.stages.iter().filter(|s| s.phase == Phase::Done).count();
        self.heading(&format!("进度   {done}/{} 步已完成", run.stages.len()));
        for (step, state) in run.flow.steps.iter().zip(&run.stages) {
            let (icon, color) = match state.phase {
                Phase::Done => ("✓", Mint),
                Phase::Failed => ("!", Red),
                Phase::Review => ("◆", Peach),
                Phase::Working | Phase::Project => ("●", Blue),
                _ => ("○", Hint),
            };
            let label = self.theme.ink(color, pages::phase(state.phase));
            let left = format!(
                "{} {}",
                self.theme.ink(color, icon),
                self.theme
                    .ink(Text, &clip(&step.name, self.width.saturating_sub(14)))
            );
            self.lines.push(pair(&left, &label, self.width));
            let owner = run
                .roles
                .iter()
                .find(|p| p.id == step.role)
                .map(|p| p.name.as_str())
                .unwrap_or("成员");
            self.info(&format!("  {owner}  ·  {}", pages::chain(&run.flow, step)));
        }
    }
    fn stage(&mut self, run: &Run, index: usize) {
        let stage = &run.stages[index];
        let step = &run.flow.steps[index];
        if let Ok(summary) = run.checkpoint(&step.id) {
            self.info(&summary)
        }
        if !stage.problem.is_empty() {
            self.heading("需要处理");
            self.text(&stage.problem);
        }
        if let Some(d) = stage.output() {
            self.heading(&format!("交付 v{}   ·   {}", d.attempt, d.author));
            self.lines
                .extend(prose::render(self.theme, d.content(), self.width));
        } else {
            self.heading("任务说明");
            self.text(&step.instruction);
        }

        if let Some(role) = run.roles.iter().find(|p| p.id == step.role) {
            self.info(&format!("负责人  {}", role.name));
            self.heading("交付标准");
            self.text(&role.standard)
        }
    }
}

impl Ui {
    fn progress_preview(&self, id: &str, pane: &mut Preview) {
        if let Some(id) = id.strip_prefix("approval/")
            && let Some(card) = self
                .approvals
                .cards
                .iter()
                .find(|card| card.request_id == id)
        {
            pane.heading("项目审批 · Enter 查看");
            pane.text(&card.summary);
            pane.text(&card.reason);
        } else if let Some(id) = id.strip_prefix("ticket/")
            && let Some(row) = self.ticket(id)
        {
            pane.heading("工单详情");
            pane.text(&handoff::card(row, self.handoff_extra(id), false));
        }
    }

    pub(super) fn preview(&self, item: &Item, w: usize) -> Vec<String> {
        let mut pane = Preview {
            theme: self.theme,
            width: w,
            lines: vec![],
        };
        let id = &item.key;
        pane.heading(item.title.trim_start_matches("＋ "));
        let team = self.team().ok();
        match &self.page {
            Page::Teams => {
                if let Some(key) = id.strip_prefix('+') {
                    if let Some(template) = templates().iter().find(|t| t.id == key) {
                        pane.team(template);
                    } else {
                        pane.text(&item.detail)
                    }
                    pane.heading("Enter  从模板创建");
                } else if let Ok(team) = self.board.team(id) {
                    pane.team(team)
                }
            }
            Page::Flows
                if let Some(team) = team
                    && let Ok(flow) = team.flow(id) =>
            {
                pane.flow(team, flow)
            }
            Page::Flow(f)
                if let Some(team) = team
                    && let Ok(flow) = team.flow(f)
                    && let Some(step) = flow.steps.iter().find(|s| s.id == *id) =>
            {
                if let Ok(summary) = pages::step_details(team, flow, step) {
                    pane.text(&summary)
                }
            }
            Page::People
                if let Some(team) = team
                    && let Ok(role) = team.role(id) =>
            {
                pane.text(&role.duty);
                pane.heading("交付标准");
                pane.text(&role.standard);
                pane.heading("工作资料");
                pane.info(&format!(
                    "{} 份资料  ·  {} 项工具",
                    role.knowledge.len(),
                    role.tools.len()
                ));
                for k in &role.knowledge {
                    pane.text(&format!("· {}", k.name))
                }
                pane.heading("参与流程");
                for flow in &team.flows {
                    for step in flow.steps.iter().filter(|s| s.role == role.id) {
                        pane.text(&format!("{}  ·  {}", flow.name, step.name));
                    }
                }
            }
            Page::Progress | Page::ProgressPreview(_)
                if id.starts_with("approval/") || id.starts_with("ticket/") =>
            {
                self.progress_preview(id, &mut pane)
            }
            Page::Tasks | Page::Progress | Page::ProgressPreview(_)
                if let Ok(r) = self.board.run(id) =>
            {
                if matches!(self.page, Page::ProgressPreview(_))
                    && let Some(delivery) = r
                        .stages
                        .iter()
                        .filter_map(|s| s.output())
                        .max_by_key(|d| d.at)
                {
                    pane.heading(&format!("最近交付 · {}", delivery.author));
                    pane.text(delivery.content());
                }
                pane.run(r);
            }
            Page::Run(run) if let Ok((r, i)) = self.run_step(run) => pane.stage(r, i),
            Page::Owners(_)
                if let Some((run, step)) = id.split_once('/')
                    && let Ok(r) = self.board.run(run)
                    && let Some(i) = r.stages.iter().position(|s| s.id == step) =>
            {
                pane.stage(r, i)
            }
            Page::Files => {
                if let Some((r, _, d)) = self
                    .artifacts()
                    .into_iter()
                    .find(|(r, i, d)| pages::artifact_key(r, *i, d) == *id)
                {
                    pane.info(&format!("{}  ·  {}", item.tag, r.goal));
                    pane.heading("内容预览");
                    pane.lines.extend(prose::render(self.theme, d.content(), w));
                }
            }
            Page::Projects => {
                pane.info(&item.tag);
                pane.heading("交付要求");
                pane.text(&item.detail);
                pane.heading("Enter  查看工单");
            }
            _ => {
                pane.info(&item.tag);
                pane.text(&item.detail)
            }
        }
        pane.lines
    }
}
