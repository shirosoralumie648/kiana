//! The conversation owns the draft. The side column is a read model of
//! the office, not another PM thread, and never enters the prompt.
use super::*;

impl Ui {
    pub(super) fn chat_layout(
        &mut self,
        w: usize,
        h: usize,
        hits: &mut Hits<Target>,
    ) -> Vec<String> {
        let t = self.theme;
        let side = if w >= 88 && h >= 11 {
            (w / 3).clamp(28, 39)
        } else {
            0
        };
        let main = if side == 0 { w } else { w - side - 5 };
        let mut lines = Vec::new();
        let home = self.page == Page::Home;
        let empty =
            home && self.history.is_empty() && self.waiting.is_empty() && self.reports().is_empty();
        if h > 3 {
            let title = clip(&self.page_title(), main);
            let running;
            let label = if home && let Some(reply) = &self.pending {
                running = reply.label();
                &running
            } else if self.client.busy() && home {
                "正在回复"
            } else if home {
                "主 PM"
            } else {
                ""
            };
            let left = format!("{}  {}", t.ink(Strong, &title), t.ink(Hint, label));
            let right = if self.offset > 0 {
                t.ink(Peach, "↓ 回到最新")
            } else {
                String::new()
            };
            if self.offset > 0
                && let Some(x) = right_start(&left, &right, main)
            {
                hits.row(x, 0, visible_width(&right), Target::Latest);
            }
            lines.push(pair(&left, &right, main));
        }
        if h >= 8 {
            lines.push(String::new())
        }
        let cap = h.saturating_sub(lines.len());
        if empty {
            self.measure_scroll(0, cap);
            let mut body = Hits::new(main, cap);
            let greeting = self.greeting(main, cap, side > 0, &mut body);
            hits.wheel(0, 0, main, h, Target::ScrollHome);
            hits.place(0, lines.len(), body);
            lines.extend(greeting)
        } else {
            hits.wheel(0, 0, main, h, Target::Scroll);
            let mut reports = vec![];
            let mut reader = std::mem::take(&mut self.reader);
            reader.begin();
            let chat = self.chat_body(main, &mut reports, &mut reader);
            self.reader = reader;
            // Anchor the top line while a reply grows below the reader.
            if let Some((width, total, shown)) = self.chat_size
                && width == main
                && self.offset > 0
                && self.pending.is_some()
            {
                self.offset = self
                    .offset
                    .saturating_add(chat.len() + shown)
                    .saturating_sub(total + cap);
            }
            if let Some(offset) = self.reader.scroll(cap, chat.len()) {
                self.offset = offset;
            }
            self.chat_size = Some((main, chat.len(), cap));
            self.measure_scroll(chat.len(), cap);
            let start = chat.len().saturating_sub(self.offset).saturating_sub(cap);
            for (i, x, width, target) in reports {
                if (start..start + cap).contains(&i) {
                    hits.row(x, lines.len() + i - start, width, target);
                }
            }
            lines.extend(tail(&chat, self.offset, cap).iter().cloned());
        }
        lines.resize(h, String::new());
        if side > 0 {
            let mut panel_hits = Hits::new(side, h);
            let right = self.sidebar(side, h, &mut panel_hits);
            hits.place(main + 4, 0, panel_hits);
            for (i, line) in lines.iter_mut().enumerate() {
                let panel = right.get(i).map(String::as_str).unwrap_or_default();
                *line = t.columns(line, main, panel, side);
            }
        }
        lines
    }
    fn greeting(&self, w: usize, h: usize, side: bool, hits: &mut Hits<Target>) -> Vec<String> {
        let t = self.theme;
        let mut lines = Vec::new();
        if h >= 14 {
            lines.push(String::new())
        }
        let mut title = self.locale.text("native.work.greeting");
        let duties = self.board.responsibilities("").unwrap_or_default();
        let mut intro = if self.team().is_ok() {
            self.locale.text("native.work.greeting_team")
        } else {
            self.locale.text("native.work.greeting_solo")
        };
        if let Some(d) = duties.first() {
            hits.row(0, lines.len(), w, Target::Command("next"));
            title = self.locale.text(match d.phase {
                Phase::Review => "native.work.greeting_review",
                Phase::Failed => "native.work.greeting_failed",
                _ => "native.work.greeting_followup",
            });
            intro = format!("{} · {} · {}", d.output, d.owner, d.next);
        }
        lines.push(format!(
            " {} {}",
            t.mark(),
            t.ink(Strong, &clip(&title, w.saturating_sub(4)))
        ));
        if self.model().is_none() {
            let first = lines.len();
            lines.extend(
                wrap(&self.locale.text("native.work.no_model"), w)
                    .into_iter()
                    .map(|s| t.ink(Peach, &s)),
            );
            hits.area(0, first, w, lines.len() - first, Target::Command("model"));
        } else if h > 5 {
            if !duties.is_empty() {
                hits.row(0, lines.len(), w, Target::Command("next"));
            }
            lines.push(format!(
                "    {}",
                t.ink(Hint, &clip(&intro, w.saturating_sub(4)))
            ));
        }
        if h >= 7 {
            lines.push(String::new())
        }
        let items = self.shortcuts();
        let current = items.iter().position(|s| Some(s.command) == self.shortcut);
        let room = h.saturating_sub(lines.len());
        let stride = if w >= 46 && room >= items.len() * 3 {
            3
        } else if room >= items.len() * 2 {
            2
        } else {
            1
        };
        let count = (room / stride).max(1);
        let start = window(current.unwrap_or(0), items.len(), count);
        for (i, item) in items.iter().enumerate().skip(start).take(count) {
            hits.area(
                0,
                lines.len(),
                w,
                if stride == 3 { 2 } else { 1 },
                Target::Command(item.command),
            );
            let on = Some(i) == current;
            let prefix = if on { "›" } else { " " };
            let title = format!(
                " {}  {}",
                t.ink(Mint, prefix),
                t.ink(
                    if on { Mint } else { Strong },
                    &self.home_shortcut_name(item.command, item.name)
                )
            );
            let key = t.ink(if on { Mint } else { Blue }, &format!("{}  ", item.key));
            let header = pair(&title, &key, w);
            lines.push(if on {
                t.paper(Selected, &fill(&header, w))
            } else {
                header
            });
            if stride == 3 {
                let detail = t.ink(
                    Hint,
                    &format!("    {}", clip(item.detail, w.saturating_sub(6))),
                );
                lines.push(if on {
                    t.paper(Selected, &fill(&detail, w))
                } else {
                    detail
                });
            }
            if stride >= 2 {
                lines.push(String::new())
            }
        }
        if lines.len() + 2 <= h
            && !side
            && let Ok(team) = self.team()
        {
            hits.row(0, lines.len(), w, pointer::tab(6));
            lines.push(t.ink(
                Hint,
                &clip(
                    &format!(
                        "    {}  ·  {} 人  ·  {} 个流程",
                        team.name,
                        team.roles.len(),
                        team.flows.len()
                    ),
                    w,
                ),
            ));
        }
        lines.truncate(h);
        lines
    }
    fn home_shortcut_name(&self, command: &str, fallback: &str) -> String {
        let key = match command {
            "next" => "native.work.open_next",
            "teams" => "native.work.team_templates",
            "pmp" => "native.work.pmp",
            "flat" => "native.work.assign_manually",
            "flows" => "native.work.run_flow",
            "people" => "native.work.people",
            "owners" => "native.work.division",
            "work agenda" => "native.work.agenda",
            _ => return fallback.into(),
        };
        self.locale.text(key)
    }

    fn sidebar(&self, w: usize, h: usize, hits: &mut Hits<Target>) -> Vec<String> {
        let t = self.theme;
        let duties = self.board.responsibilities("").unwrap_or_default();
        let review = duties
            .iter()
            .filter(|d| matches!(d.phase, Phase::Review | Phase::Failed))
            .count();
        let (label, count) = if review > 0 {
            ("需要你处理", review)
        } else if !duties.is_empty() {
            ("进行中的交付", duties.len())
        } else {
            ("任务总览", self.board.runs.len())
        };
        let mut lines = vec![
            pair(
                &t.ink(Strong, label),
                &t.ink(if review > 0 { Peach } else { Hint }, &count.to_string()),
                w,
            ),
            String::new(),
        ];
        hits.row(0, 0, w, pointer::tab(1));
        if duties.is_empty() {
            let done = self
                .board
                .runs
                .iter()
                .filter(|r| r.status() == Status::Completed)
                .count();
            let files = self.artifacts().len();
            if self.board.runs.is_empty() {
                lines.push(t.ink(Hint, "暂无需要处理的任务"));
            } else {
                hits.row(0, lines.len(), w, pointer::tab(1));
                hits.row(0, lines.len() + 1, w, pointer::tab(2));
                lines.push(t.key("F2", &format!("已完成 {done} 项任务")));
                lines.push(t.key("F3", &format!("当前团队 {files} 份产物")));
            }
        } else {
            for (i, d) in duties.iter().take(if h >= 19 { 3 } else { 1 }).enumerate() {
                hits.area(
                    0,
                    lines.len(),
                    w,
                    2,
                    Target::Step(d.team.into(), d.run.into(), d.step.into()),
                );
                let tone = match d.phase {
                    Phase::Failed => Red,
                    Phase::Review => Peach,
                    _ => Mint,
                };
                let tag = t.ink(tone, &clip(d.next, w / 2));
                let width = w.saturating_sub(visible_width(&tag) + 5);
                let marker = if i == 0 { "›" } else { "·" };
                let left = format!(
                    "{} {}",
                    t.ink(tone, marker),
                    t.ink(Text, &clip(d.output, width))
                );
                lines.push(pair(&left, &tag, w));
                let note = if d.downstream > 0 {
                    format!("{} · 影响 {} 项", d.owner, d.downstream)
                } else {
                    format!("{} · {}", d.owner, d.team_name)
                };
                lines.push(t.ink(Hint, &clip(&format!("  {note}"), w)));
            }
            hits.row(0, lines.len(), w, Target::Command("next"));
            lines.push(t.key("F9", "跟进第一项"));
        }
        lines.extend([String::new(), t.rule(w), String::new()]);
        self.sidebar_team(w, h, &mut lines, &duties, hits);
        if h >= lines.len() + 5 {
            self.sidebar_projects(w, &mut lines, hits);
        }
        lines
    }
    fn sidebar_team(
        &self,
        w: usize,
        h: usize,
        lines: &mut Vec<String>,
        duties: &[Duty<'_>],
        hits: &mut Hits<Target>,
    ) {
        let t = self.theme;
        if let Ok(team) = self.team() {
            hits.row(0, lines.len(), w, pointer::tab(4));
            let name = t.ink(Strong, &clip(&team.name, w.saturating_sub(8)));
            lines.push(pair(
                &name,
                &t.ink(Hint, &format!("{} 人", team.roles.len())),
                w,
            ));
            if h >= 15 {
                lines.push(String::new())
            }
            for p in &team.roles {
                hits.row(0, lines.len(), w, Target::Member(p.id.clone()));
                let jobs = duties
                    .iter()
                    .filter(|d| d.team == team.id && d.role == p.id)
                    .count();
                let focused = matches!(&self.page,Page::Thread(id)|Page::Teach(id) if id==&p.id);
                let (tone, mark) = if focused {
                    (Mint, "›")
                } else if jobs > 0 {
                    (Mint, "●")
                } else {
                    (Hint, "○")
                };
                let label = if jobs == 0 {
                    "空闲".to_owned()
                } else {
                    format!("{jobs} 项")
                };
                lines.push(pair(
                    &format!(
                        "{} {}",
                        t.ink(tone, mark),
                        t.ink(
                            if focused { Mint } else { Text },
                            &clip(&p.name, w.saturating_sub(10))
                        )
                    ),
                    &t.ink(Hint, &label),
                    w,
                ));
            }
            hits.row(0, lines.len() + 1, w, pointer::tab(6));
            lines.extend([String::new(), t.key("Alt+3", "切换或创建团队")]);
        } else {
            hits.row(0, lines.len(), w, pointer::tab(6));
            hits.row(0, lines.len() + 2, w, pointer::tab(6));
            lines.push(t.ink(Strong, &self.locale.text("native.work.teams_title")));
            lines.push(String::new());
            lines.push(t.key("Alt+3", "浏览团队模板"));
            for team in templates().iter().take(3) {
                hits.row(0, lines.len(), w, Target::Template(format!("+{}", team.id)));
                lines.push(t.ink(Hint, &clip(&format!("   {}", team.name), w)));
            }
        }
    }

    fn sidebar_projects(&self, w: usize, lines: &mut Vec<String>, hits: &mut Hits<Target>) {
        let t = self.theme;
        let projects = self.portfolio["projects"].as_array().map_or(0, Vec::len);
        lines.extend([String::new(), t.rule(w), String::new()]);
        let start = lines.len();
        if projects > 0 {
            lines.push(pair(
                &t.key("/projects", "项目进展"),
                &t.ink(Hint, &format!("{projects} 个项目")),
                w,
            ));
            if let Some(ticket) = self.portfolio["tickets"].as_array().and_then(|v| v.first()) {
                let name = ticket["project"].as_str().unwrap_or_default();
                let status = ticket["delivery"].as_str().unwrap_or_default();
                lines.push(t.ink(Text, &clip(&format!("{name} · {status}"), w)));
            }
        } else {
            lines.push(t.key("/projects", "查看项目接入方式"))
        }
        hits.area(0, start, w, lines.len() - start, pointer::tab(5));
        hits.row(0, lines.len(), w, Target::Prepare("/web"));
        lines.push(t.key("/web", "打开本机网页"));
    }

    fn chat_intro(&self) -> String {
        match &self.page {
            Page::Staff(PlanningScope::Checkpoint { .. }) =>
                "只读简报。可请 Sub-PM 分析当前步骤的阻塞和下一个决定。每次只提供下面的交接信息和你的本次问题。".into(),
            Page::Staff(PlanningScope::Create) => concat!(
                "告诉主 PM 这次要交付什么、哪些事情不能做、怎样算完成。\n\n",
                "小任务由一人负责。多人并行时，每项有一位主责，从中选一人汇总，最后由你验收。\n\n",
                "直接发送是新请求。用 /refine 补充上一轮。核对后用 /adopt 保存，F4 选择流程再按 R 启动。\n",
                "/flat 手动分工，无需模型。/pmp skills 查看管理技能。"
            ).into(),
            Page::Staff(PlanningScope::Package { flow, step }) => self.team()
                .and_then(|t| t.flow(flow)).ok()
                .and_then(|f| f.steps.iter().find(|s| s.id == *step))
                .map(|s| format!(concat!(
                    "当前要求  {}\n\n请说明这个工作包缺少的交付。协作者共享原输入，直接交回原负责人，保留现有验收和下游。",
                    "直接发送是新请求。用 /refine 补充上一轮。\n\n/adopt 只保存分工，已开始的任务不变。"
                ), s.instruction))
                .unwrap_or_else(|| "请回到 F4 重新选择工作包。".into()),
            Page::Teach(_) =>
                "示范你希望的写法或补充标准。成员能力变更需要你先核对，再输入 /adopt。".into(),
            Page::Thread(id) if id=="pm" =>
                "告诉我这次要交付什么，我会推荐一位成员或一个流程，交给你确认。".into(),
            Page::Thread(id) => self.team().and_then(|t| t.role(id)).map(|p| {
                format!("{}\n\n交付标准  {}\n\n单聊只讨论问题。需要正式交付时，按 Esc 返回成员页并按 A。", p.duty,p.standard)
            }).unwrap_or_default(),
            _ => "说说目标、分工与希望保留的确认点。建议生成后，先核对再采用。".into(),
        }
    }

    fn chat_body(
        &self,
        w: usize,
        targets: &mut Vec<ReportTarget>,
        reader: &mut transcript::Reader,
    ) -> Vec<String> {
        let mut lines = vec![];
        if self.page == Page::Home {
            let mut reports = self.reports().into_iter().peekable();
            let times = self.client.message_times();
            // Merge only in the view. A receipt is never an assistant turn.
            for (i, (q, a)) in self.history.iter().enumerate() {
                let at = times.get(i).copied().unwrap_or_default();
                while let Some((row, event)) =
                    reports.next_if(|(_, e)| e["atMs"].as_u64().is_some_and(|t| t < at))
                {
                    self.report_lines(&mut lines, w, row, event, targets);
                }
                reader.append(
                    self,
                    w,
                    transcript::Key::Home(at),
                    (q, a),
                    &mut lines,
                    targets,
                );
            }
            for (row, event) in reports {
                self.report_lines(&mut lines, w, row, event, targets);
            }
            if !self.waiting.is_empty() {
                reader.append(
                    self,
                    w,
                    transcript::Key::Live,
                    (&self.waiting, "正在处理…"),
                    &mut lines,
                    targets,
                );
            }
        } else {
            let turns = self.active_turns();
            if turns.is_empty() {
                let info = self.chat_intro();
                lines.extend(wrap(&info, w));
            }
            for t in turns.into_iter().rev().take(12).rev() {
                let state = match t.state {
                    TurnState::Cancelled => "已停止",
                    TurnState::Queued => "排队中…",
                    TurnState::Working => "正在撰写…",
                    _ => &t.answer,
                };
                if t.refines.is_some() {
                    lines.push(self.theme.ink(Hint, "补充条件 · 沿用所选分工"));
                }
                reader.append(
                    self,
                    w,
                    transcript::Key::Member(t.id.clone()),
                    (&t.input, state),
                    &mut lines,
                    targets,
                );
                if self.board.report_outdated(t) {
                    lines.push(
                        self.theme
                            .ink(Peach, "这份简报生成后进展有变化，请看最新记录。"),
                    );
                }
                self.proposal(t, w, &mut lines);
                if let Some(s) = &t.suggestion {
                    let name = self
                        .team()
                        .ok()
                        .and_then(|team| {
                            if s.flow.is_empty() {
                                team.role(&s.role).ok().map(|p| &p.name)
                            } else {
                                team.flow(&s.flow).ok().map(|f| &f.name)
                            }
                        })
                        .cloned()
                        .unwrap_or_default();
                    lines.push(self.theme.ink(
                        Peach,
                        &clip(&format!("/launch  核对「{name}」 · {}", s.goal), w),
                    ));
                }
            }
        }
        if let Page::Staff(PlanningScope::Checkpoint { run, step }) = &self.page {
            lines.push(self.theme.ink(Mint, "当前交接"));
            match self.board.run(run).and_then(|r| r.checkpoint(step)) {
                Ok(facts) => lines.extend(wrap(&facts, w)),
                Err(_) => lines.push("任务已删除。".into()),
            }
        }
        lines
    }

    fn proposal(&self, t: &Turn, w: usize, lines: &mut Vec<String>) {
        if let Some(team) = &t.proposal {
            if t.planning.is_some() {
                match self.board.staffing_preview(t) {
                    Ok(rows) => {
                        for row in rows {
                            lines.extend(wrap(&row, w));
                        }
                        lines.push(
                            self.theme
                                .ink(Peach, "/refine 补充条件   /adopt 保存分工，暂不启动"),
                        );
                    }
                    Err(_) => lines.push(self.theme.ink(Peach, "配置已变更，请重新规划。")),
                }
                return;
            }
            if t.role != "pm"
                && let Ok(p) = team.role(&t.role)
            {
                lines.extend(wrap(&format!("职责  {}\n标准  {}", p.duty, p.standard), w));
                if let Ok(old) = self.team().and_then(|old| old.role(&t.role)) {
                    for item in p.knowledge.iter().skip(old.knowledge.len()) {
                        lines.extend(wrap(&format!("新增资料  {}\n{}", item.name, item.text), w));
                    }
                }
                lines.push(self.theme.ink(Peach, "/adopt  仅更新此成员的能力"));
                return;
            }
            lines.push(
                self.theme
                    .ink(Mint, &clip(&format!("{}  ·  建议", team.name), w)),
            );
            lines.extend(wrap(&team.brief, w));
            for p in &team.roles {
                lines.extend(wrap(
                    &format!("• {}  {} · {}", p.name, p.duty, p.standard),
                    w,
                ));
            }
            for f in &team.flows {
                lines.push(clip(
                    &format!("{} · {}", f.name, pages::trigger(&f.trigger)),
                    w,
                ));
                for s in &f.steps {
                    lines.extend(wrap(
                        &format!("  {} → {}  {}", pages::chain(f, s), s.name, s.instruction),
                        w,
                    ));
                }
            }
            lines.push(self.theme.ink(Peach, "/adopt  核对后采用"));
        }
    }
}
