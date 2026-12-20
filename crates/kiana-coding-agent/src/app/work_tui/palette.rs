//! All navigation is local. Completion prepares a recipient or command,
//! never submits a message or fabricates a decision.
use super::*;
use crate::terminal_ui::menu::{Choice, cycle, filter};

const ACTIONS: &[(&str, &str)] = &[
    ("next", "定位优先事项  ·  Ctrl+G"),
    ("approvals", "查看待处理的项目审批"),
    ("pmp", "按交付组队  ·  主 PM"),
    ("flat", "手动分工，无需模型"),
    ("owners", "分工与阻塞"),
    ("home", "私人管家  ·  F1"),
    ("progress", "进行中  ·  F2"),
    ("ultra", "多方案比较  ·  /ultra [@项目] 目标"),
    ("dispatch", "核对当前派工卡"),
    ("tasks", "团队任务总览与筛选"),
    ("files", "产物空间  ·  F3"),
    ("flows", "工作流程  ·  F4"),
    ("people", "团队成员  ·  F5"),
    ("projects", "项目进展  ·  F6"),
    ("teams", "我的团队和模板  ·  F7"),
    ("model", "切换对话模型"),
    ("model info", "查看当前模型能力与请求记录"),
    ("model refresh", "刷新渠道列表与本地模型配置"),
    ("effort", "调整推理强度"),
    ("new", "设计新团队  ·  Ctrl+N"),
    ("design", "完善团队和流程"),
    ("work agenda", "个人待办"),
    ("work personal", "个人记忆"),
    ("work portfolio", "项目概览"),
    ("pmp skills", "查看管理技能"),
    ("ask", "与成员单聊  ·  /ask 成员名"),
    ("teach", "成员带教  ·  /teach 成员名"),
    ("web", "本机网页和私人链接"),
    ("runtime", "模型、渠道和遥测"),
    ("status", "会话状态"),
    ("context", "上下文占用"),
    ("cost", "会话费用"),
    ("usage", "模型用量"),
    ("help", "键盘与指令  ·  F8"),
    ("quit", "退出工作台"),
];

impl Ui {
    pub(super) fn commands(&self) -> Vec<Choice> {
        let query = self
            .cmd
            .as_ref()
            .map(|e| e.text.trim_start_matches(['/', ':']))
            .unwrap_or_default();
        let mut list = Vec::new();
        if self.page.chat() {
            if self.page.planning().is_some() {
                list.push(Choice::new("refine", "/refine", "补充分工要求"));
            }
            if self.page != Page::Home {
                list.push(Choice::new("adopt", "/adopt", "核对建议并采用"));
                list.push(Choice::new("launch", "/launch", "核对建议并运行"));
            }
            list.push(Choice::new("stop", "/stop", "停止当前对话"));
            list.push(Choice::new(
                "history",
                "/history",
                "查找当前对话的输入  ·  Ctrl+R",
            ));
        }
        list.extend(
            ACTIONS
                .iter()
                .map(|(id, hint)| Choice::new(*id, &format!("/{id}"), hint)),
        );
        filter(list, query)
    }

    pub(super) fn palette_key(&mut self, key: &str) -> Option<String> {
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+p") || is("alt+k") {
            self.cmd = None
        } else if is("up") || is("down") {
            self.pick = cycle(self.pick, self.commands().len(), is("down"));
        } else if is("tab") || is("enter") {
            let choices = self.commands();
            let choice = choices.get(self.pick);
            let raw = self.cmd.as_ref()?.text.clone();
            let typed = raw.trim_start_matches(['/', ':']).trim();
            // Exact text and argument-bearing commands keep their original
            // semantics. Never autocomplete an abbreviated destructive command.
            if let Some(c) = choice
                && (is("tab")
                    || !typed.contains(char::is_whitespace)
                        && (typed.is_empty() || c.id != typed)
                        && !matches!(
                            typed,
                            "pm" | "board" | "artifacts" | "members" | "team" | "exit" | "work"
                        ))
            {
                return self.choose_command(c, is("tab"));
            }
            if is("enter") {
                self.cmd = None;
                return Some(raw);
            }
        } else {
            self.pick = 0;
            let cmd = self.cmd.as_mut()?;
            cmd.key(key);
            if cmd.text.is_empty() {
                self.cmd = None
            }
        }
        None
    }

    pub(super) fn prepare(&mut self, label: &str) {
        self.cmd = Some(Editor::new(format!("{label} ")));
        self.pick = 0;
    }

    pub(super) fn choose_command(&mut self, item: &Choice, complete: bool) -> Option<String> {
        if complete
            || matches!(
                item.id.as_str(),
                "ultra" | "ask" | "teach" | "refine" | "adopt" | "launch" | "stop" | "quit" | "web"
            )
        {
            self.prepare(&item.label);
            None
        } else {
            self.cmd = None;
            Some(item.label.clone())
        }
    }

    pub(super) fn recipients(&self) -> Vec<Choice> {
        let mut entries = vec![];
        if !self.page.chat() || self.cmd.is_some() || self.form.is_some() {
            return entries;
        }
        let Some(q) = self
            .drafts
            .get(&self.draft_key())
            .and_then(|d| d.text.strip_prefix('@'))
        else {
            return entries;
        };
        if q.ends_with(char::is_whitespace) || q.contains('\n') {
            return entries;
        }
        for team in self
            .board
            .teams
            .iter()
            .filter(|team| team.id == self.team)
            .chain(self.board.teams.iter().filter(|team| team.id != self.team))
        {
            for name in
                std::iter::once("团队助理").chain(team.roles.iter().map(|r| r.name.as_str()))
            {
                let label = format!("@{}/{name}", team.name);
                let hint = if team.id == self.team {
                    "当前团队"
                } else {
                    "切换团队"
                };
                if label.to_lowercase().contains(&q.to_lowercase()) {
                    entries.push(Choice::new(&label, &label, hint));
                }
            }
        }
        if "管家".contains(q) {
            entries.push(Choice::new("@管家", "@管家", "私人管家"))
        }
        entries
    }
    pub(super) fn complete_recipient(&mut self, k: &str) -> bool {
        let choices = self.recipients();
        if choices.is_empty() {
            return false;
        }
        if matches_key(k, "tab") {
            if let Some(c) = choices.get(self.pick) {
                *self.draft() = Editor::new(format!("{} ", c.id));
            }
            self.pick = 0;
        } else {
            self.pick = cycle(self.pick, choices.len(), matches_key(k, "down"));
        }
        true
    }

    pub(super) fn focus_next(&mut self) -> Result<()> {
        if !self.approvals.cards.is_empty() {
            return self.approvals.open("");
        }
        if let Some(first) = self
            .progress
            .items
            .first()
            .filter(|_| self.progress.action > 0)
        {
            let id = first.id.clone();
            if first.project {
                self.go(Page::Ticket(id));
                return Ok(());
            }
            return self.open_team_run(&id);
        }
        let duties = self.board.responsibilities("")?;
        let Some(first) = duties.first() else {
            return Err("目前没有未完成的团队分工。".into());
        };
        let (team, run, step) = (
            first.team.to_owned(),
            first.run.to_owned(),
            first.step.to_owned(),
        );
        self.focus_step(team, run, step);
        Ok(())
    }
    pub(super) fn focus_step(&mut self, team: String, run: String, step: String) {
        if self.page == Page::Run(run.clone()) {
            self.offset = 0;
        } else {
            self.go(Page::Run(run));
        }
        if self.board.team(&team).is_ok() {
            self.team = team
        }
        self.selected = step;
    }

    pub(super) fn visible_items(&self) -> Vec<Item> {
        let mut list = self.items();
        if let Some((query, _)) = &self.find {
            let q = query.text.to_lowercase();
            list.retain(|i| {
                let text = format!("{} {} {}", i.title, i.tag, i.detail).to_lowercase();
                q.split_whitespace().all(|word| text.contains(word))
            });
        }
        list
    }
    pub(super) fn find_key(&mut self, key: &str) {
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+f") {
            if let Some((_, old)) = self.find.take() {
                self.selected = old
            }
        } else if is("enter") {
            if !self.visible_items().is_empty() {
                self.find = None
            }
        } else if is("up") || is("down") {
            let list = self.visible_items();
            let i = list
                .iter()
                .position(|p| p.key == self.selected)
                .unwrap_or_default();
            if let Some(item) = list.get(cycle(i, list.len(), is("down"))) {
                self.selected = item.key.clone()
            }
        } else if let Some((input, _)) = &mut self.find {
            input.key(key)
        }
        self.offset = 0;
        self.sync_selection()
    }
}

pub(super) struct Shortcut {
    pub(super) command: &'static str,
    pub(super) key: &'static str,
    pub(super) name: &'static str,
    pub(super) detail: &'static str,
}

impl Ui {
    pub(super) fn home_ready(&self) -> bool {
        self.page == Page::Home
            && self.history.is_empty()
            && self.reports().is_empty()
            && self.waiting.is_empty()
            && self.pending.is_none()
            && self
                .drafts
                .get(&self.draft_key())
                .is_none_or(|e| e.text.is_empty())
    }
    pub(super) fn shortcuts(&self) -> Vec<Shortcut> {
        let mut actions = Vec::new();
        let mut add = |command, key, name, detail| {
            actions.push(Shortcut {
                command,
                key,
                name,
                detail,
            })
        };
        if self
            .board
            .runs
            .iter()
            .any(|r| !matches!(r.status(), Status::Completed | Status::Cancelled))
        {
            add(
                "next",
                "Ctrl+G",
                "跟进交付",
                "查看负责人、阻塞和需要你确认的内容",
            );
        }
        if self.team().is_ok() {
            add("flows", "F4", "运行流程", "核对流程、并行分工和验收条件");
            add("people", "F5", "找一位成员", "单聊、带教或直接委派");
            add("owners", "/owners", "查看分工", "汇总各团队正在等谁交付");
        } else {
            add(
                "teams",
                "F7",
                "使用团队模板",
                "从产品研发、内容审校或生活安排开始",
            );
            add(
                "pmp",
                "/pmp",
                "让主 PM 组队",
                "描述目标，按交付物安排同级负责人",
            );
            add(
                "flat",
                "/flat",
                "手动分工",
                "自己填写负责人和验收条件，无需模型",
            );
        }
        add(
            "work agenda",
            "/work agenda",
            "个人待办",
            "查看日程和需要跟进的事",
        );
        actions
    }
    pub(super) fn step_shortcut(&mut self, forward: bool) {
        let items = self.shortcuts();
        let index = self
            .shortcut
            .and_then(|id| items.iter().position(|v| v.command == id));
        let next = index.map_or_else(
            || if forward { 0 } else { items.len() - 1 },
            |i| cycle(i, items.len(), forward),
        );
        self.shortcut = Some(items[next].command)
    }
}
