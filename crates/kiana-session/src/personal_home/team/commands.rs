//! Explicit, revision-checked owner actions shared by the terminal and web.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Change {
    pub revision: u64,
    pub command: Action,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Action {
    SaveTeam {
        team: Team,
    },
    CreateDelivery {
        setup: ProjectSetup,
    },
    DeleteTeam {
        team: String,
    },
    Rearm {
        team: String,
        flow: String,
    },
    Start {
        team: String,
        flow: String,
        #[serde(default)]
        goal: String,
    },
    Assign {
        team: String,
        role: String,
        goal: String,
        #[serde(default)]
        review: bool,
        #[serde(default)]
        project: String,
        #[serde(default)]
        checks: Vec<String>,
    },
    FollowUp {
        run: String,
        step: String,
        attempt: u32,
        #[serde(default)]
        role: String,
        #[serde(default)]
        flow: String,
        goal: String,
    },
    Review {
        run: String,
        step: String,
        approve: bool,
        #[serde(default)]
        feedback: String,
        #[serde(default)]
        target: String,
        edited: Option<String>,
    },
    Retry {
        run: String,
        step: String,
        #[serde(default)]
        feedback: String,
    },
    Cancel {
        run: String,
    },
    Pause {
        run: String,
        paused: bool,
    },
    DeleteRun {
        run: String,
    },
    CreateFlat {
        plan: FlatTeam,
    },
    Staff {
        #[serde(default)]
        team: String,
        scope: PlanningScope,
        input: String,
    },
    RefineStaff {
        turn: String,
        input: String,
    },
    Talk {
        #[serde(default)]
        team: String,
        role: String,
        input: String,
        #[serde(default)]
        configure: bool,
    },
    ApplyProposal {
        turn: String,
        #[serde(default)]
        flow: String,
        #[serde(default)]
        goal: String,
    },
    DeleteTurn {
        turn: String,
    },
    CancelTurn {
        turn: String,
    },
    ClearThread {
        team: String,
        role: String,
        #[serde(default)]
        configure: bool,
    },
    SourceChoose {
        run: String,
        step: String,
        point: String,
        chosen: bool,
    },
    SourceRewrite {
        run: String,
        step: String,
        point: String,
        text: String,
    },
    SourceDelete {
        run: String,
        step: String,
        point: String,
    },
    SourceAdd {
        run: String,
        step: String,
        text: String,
    },
    SourceConfirm {
        run: String,
        step: String,
    },
    SourceRecheck {
        run: String,
        step: String,
    },
}

impl Action {
    fn bypasses_admission(&self) -> bool {
        matches!(
            self,
            Action::DeleteRun { .. }
                | Action::DeleteTeam { .. }
                | Action::ClearThread { .. }
                | Action::DeleteTurn { .. }
                | Action::CancelTurn { .. }
                | Action::Cancel { .. }
        )
    }
}

impl Board {
    pub(super) fn apply(&mut self, root: &Path, command: Action) -> Result<String> {
        use Action::*;
        if !command.bypasses_admission() {
            self.admission()?;
        }
        match command {
            action @ (SourceChoose { .. }
            | SourceRewrite { .. }
            | SourceDelete { .. }
            | SourceAdd { .. }
            | SourceConfirm { .. }
            | SourceRecheck { .. }) => source_writing::apply_source(self, action),
            SaveTeam { team } => self.save(root, team),
            CreateDelivery { setup } => self.save(root, setup.definition()?),
            CreateFlat { plan } => self.save(root, plan.definition()?),
            Staff { team, scope, input } => {
                self.queue_chat(team, "pm".into(), input, true, Some(scope), None)
            }
            RefineStaff { turn, input } => self.refine_staffing(turn, input),
            DeleteTeam { team } => self.remove_team(team),
            Rearm { team, flow } => self.rearm(root, &team, &flow),
            Start { team, flow, goal } => {
                let f = self.team(&team)?.flow(&flow)?.clone();
                self.launch(root, &team, f, &goal)
            }
            Assign {
                team,
                role,
                goal,
                review,
                project,
                checks,
            } => {
                let flow = self
                    .team(&team)?
                    .direct(role, &goal, review, project, checks)?;
                self.launch(root, &team, flow, &goal)
            }
            FollowUp {
                run,
                step,
                attempt,
                role,
                flow,
                goal,
            } => self.follow_up(root, run, step, attempt, (role, flow), goal),
            Review {
                run,
                step,
                approve,
                feedback,
                target,
                edited,
            } => {
                self.run_mut(&run)?
                    .review(root, &step, approve, &feedback, &target, edited)?;
                Ok(run)
            }
            Retry {
                run,
                step,
                feedback,
            } => {
                self.run_mut(&run)?.retry(root, &step, &feedback)?;
                Ok(run)
            }
            Cancel { run } => {
                self.run_mut(&run)?.cancel(root)?;
                Ok(run)
            }
            Pause { run, paused } => {
                self.run_mut(&run)?.pause(paused)?;
                Ok(run)
            }
            DeleteRun { run } => self.delete_run(run),
            Talk {
                team,
                role,
                input,
                configure,
            } => self.queue_chat(team, role, input, configure, None, None),
            ApplyProposal { turn, flow, goal } => self.apply_proposal(root, &turn, &flow, &goal),
            CancelTurn { turn } => {
                let row = self
                    .turns
                    .iter_mut()
                    .find(|t| t.id == turn)
                    .ok_or("未找到消息。")?;
                ensure(
                    matches!(row.state, TurnState::Working | TurnState::Queued),
                    "消息已结束。",
                )?;
                row.state = TurnState::Cancelled;
                Ok(turn)
            }
            DeleteTurn { turn } => {
                ensure(self.turns.iter().any(|t| t.id == turn), "未找到消息。")?;
                self.turns.retain(|t| t.id != turn);
                Ok(turn)
            }
            ClearThread {
                team,
                role,
                configure,
            } => {
                self.turns.retain(|t| {
                    t.planning.is_some()
                        || t.team != team
                        || t.role != role
                        || t.configure != configure
                });
                Ok(team)
            }
        }
    }

    pub(super) fn launch(
        &mut self,
        root: &Path,
        id: &str,
        flow: Flow,
        goal: &str,
    ) -> Result<String> {
        ensure(
            self.runs.iter().filter(|r| r.live()).count() < 16,
            "最多同时跟进 16 个任务。",
        )?;
        let run = Run::create(root, self.team(id)?, flow, goal, "手动发起".into())?;
        let key = run.id.clone();
        self.runs.push(run);
        Ok(key)
    }

    fn delete_run(&mut self, run: String) -> Result<String> {
        ensure(!self.run(&run)?.live(), "请先停止或完成任务。")?;
        self.turns.retain(
            |t| !matches!(&t.planning, Some(PlanningScope::Checkpoint { run:id,.. }) if id == &run),
        );
        self.runs.retain(|r| r.id != run);
        Ok(run)
    }

    fn remove_team(&mut self, team: String) -> Result<String> {
        self.team(&team)?;
        ensure(
            !self.runs.iter().any(|r| r.team == team && r.live()),
            "请先结束这个团队的在途任务。",
        )?;
        self.teams.retain(|t| t.id != team);
        self.turns.retain(|t| t.team != team);
        self.disarm(&team);
        Ok(team)
    }

    fn save(&mut self, root: &Path, team: Team) -> Result<String> {
        team.validate()?;
        let id = team.id.clone();
        for p in &team.projects {
            portfolio::team_pin(root, p)?;
        }
        self.arm(root, &team)?;
        self.turns
            .retain(|t| t.team != id || t.role == "pm" || team.role(&t.role).is_ok());
        for turn in &mut self.turns {
            if turn.team == id {
                turn.proposal = None;
                turn.suggestion = None;
            }
        }
        if let Some(existing) = self.teams.iter_mut().find(|t| t.id == id) {
            *existing = team;
        } else {
            ensure(
                !self.runs.iter().any(|r| r.team == id),
                "该标识属于已删除团队的历史记录，请使用新标识。",
            )?;
            self.teams.push(team);
        }
        Ok(id)
    }

    fn refine_staffing(&mut self, turn: String, input: String) -> Result<String> {
        let (parent, _) = self.planning_basis(&turn)?;
        self.queue_chat(
            parent.team.clone(),
            "pm".into(),
            input,
            true,
            parent.planning.clone(),
            Some(turn),
        )
    }

    fn queue_chat(
        &mut self,
        team: String,
        role: String,
        input: String,
        configure: bool,
        planning: Option<PlanningScope>,
        refines: Option<String>,
    ) -> Result<String> {
        let key = match &planning {
            None => self.thread_key(&team, &role, configure)?,
            Some(scope) => self.staffing_key(&team, scope)?,
        };
        ensure(text(&input, 8192), "成员消息请控制在 8 KiB 内。")?;
        ensure(
            !self.turns.iter().any(|t| {
                t.team == team
                    && t.role == role
                    && matches!(t.state, TurnState::Working | TurnState::Queued)
            }),
            "正在等待该成员回复。",
        )?;
        let id = new_id("m");
        self.turns.push(Turn {
            id: id.clone(),
            team,
            role,
            key,
            input,
            answer: String::new(),
            state: TurnState::Queued,
            created: now(),
            configure,
            planning,
            refines,
            proposal: None,
            suggestion: None,
            tokens: 0,
        });
        Ok(id)
    }

    pub(super) fn requires_model(&self, action: &Action) -> Result<bool> {
        Ok(match action {
            Action::Talk { .. }
            | Action::Staff { .. }
            | Action::RefineStaff { .. }
            | Action::FollowUp { .. } => true,
            Action::ApplyProposal { flow, .. } => !flow.is_empty(),
            Action::Start { team, flow, .. } => self
                .team(team)?
                .flow(flow)?
                .steps
                .iter()
                .any(|s| s.project.is_empty()),
            Action::Assign { project, .. } => project.is_empty(),
            Action::Retry { run, step, .. } => self
                .run(run)?
                .flow
                .steps
                .iter()
                .any(|s| &s.id == step && s.project.is_empty()),
            _ => false,
        })
    }

    fn apply_proposal(
        &mut self,
        root: &Path,
        turn: &str,
        flow: &str,
        goal: &str,
    ) -> Result<String> {
        let i = self
            .turns
            .iter()
            .position(|t| t.id == turn)
            .ok_or("找不到团队建议。")?;
        let row = &self.turns[i];
        ensure(
            row.key == self.turn_key(row)?,
            "配置已更新，请重新生成建议。",
        )?;
        ensure(
            row.planning.is_none() || flow.is_empty(),
            "PMP 分工需先保存。请核对人员和流程后再单独发起任务。",
        )?;
        ensure(
            !matches!(row.planning, Some(PlanningScope::Checkpoint { .. })),
            "工作包简报只读。",
        )?;
        let proposed = row.proposal.clone().ok_or("这份建议已失效。")?;
        ensure(
            (!row.team.is_empty() && row.team == proposed.id)
                || (row.team.is_empty() && self.team(&proposed.id).is_err()),
            "团队标识冲突。",
        )?;
        ensure(
            flow.is_empty()
                || (row.role == "pm"
                    && proposed
                        .flow(flow)?
                        .steps
                        .iter()
                        .all(|s| s.project.is_empty())),
            "带教或涉及项目的工作流程需要单独发起。",
        )?;
        self.turns[i].proposal = None;
        let id = self.save(root, proposed)?;
        if flow.is_empty() {
            return Ok(id);
        }
        let f = self.team(&id)?.flow(flow)?.clone();
        self.launch(root, &id, f, goal)
    }
}

impl Team {
    pub(super) fn direct(
        &self,
        role: String,
        goal: &str,
        review: bool,
        project: String,
        checks: Vec<String>,
    ) -> Result<Flow> {
        let p = self.role(&role)?;
        ensure(text(goal, 2048), "单次委派请提供 2 KiB 内的目标。")?;
        let step = Step {
            id: "task".into(),
            name: "直接委派".into(),
            role,
            instruction: goal.to_owned(),
            after: vec![],
            review,
            project,
            checks,
            return_to: String::new(),
        };
        Ok(Flow {
            id: "direct".into(),
            name: format!("委派给 {}", p.name),
            goal: goal.to_owned(),
            trigger: Trigger::Manual,
            steps: vec![step],
        })
    }
}
