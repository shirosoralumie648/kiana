//! Only this module advances a run. Old answers remain inspectable even
//! after a reviewer sends one branch of the graph back for changes.
use super::*;

impl Run {
    pub(super) fn create(
        root: &Path,
        t: &Team,
        flow: Flow,
        goal: &str,
        origin: String,
    ) -> Result<Self> {
        flow.validate(t)?;
        let goal = if goal.trim().is_empty() {
            flow.goal.as_str()
        } else {
            goal.trim()
        };
        ensure(text(goal, 8192), "请将本次任务控制在 8 KiB 以内。")?;
        let roles = t
            .roles
            .iter()
            .filter(|p| flow.steps.iter().any(|s| s.role == p.id))
            .cloned()
            .collect();
        let stages = flow.steps.iter().map(|s| Stage::pending(&s.id)).collect();
        let projects = t
            .projects
            .iter()
            .filter(|p| {
                flow.steps.iter().any(|s| s.project == **p)
                    || matches!(&flow.trigger,Trigger::Accepted{project} if project==*p)
            })
            .map(|p| Ok((p.clone(), portfolio::team_pin(root, p)?)))
            .collect::<Result<_>>()?;
        let started = now();
        let mut run = Self {
            id: new_id("r"),
            team: t.id.clone(),
            team_name: t.name.clone(),
            brief: t.brief.clone(),
            roles,
            goal: goal.to_owned(),
            flow,
            origin,
            source: None,
            created: started,
            updated: started,
            stages,
            projects,
            events: vec![],
            paused: false,
            cancelled: false,
            agreement: Default::default(),
            source_writing: Default::default(),
        };
        source_writing::prepare(&mut run);
        Ok(run)
    }

    pub(super) fn start(&mut self, i: usize) -> Result<()> {
        if self
            .stages
            .get(i)
            .is_some_and(|stage| stage.phase == Phase::Queued)
            && self.flow.steps[i].after.iter().all(|id| {
                self.index(id)
                    .ok()
                    .is_some_and(|k| self.stages[k].phase == Phase::Done)
            })
            && !self.agreement_ready(i)
        {
            self.note_agreement_block(i);
            return Err("共同资料版本待核对，请先处理。".into());
        }
        ensure(self.ready(i), "当前步骤未就绪。")?;
        let s = &mut self.stages[i];
        ensure(s.attempt < MAX_ATTEMPTS, "该步骤已达尝试次数上限。")?;
        s.attempt += 1;
        s.started = Some(now());
        s.problem.clear();
        let project = &self.flow.steps[i].project;
        let note = if project.is_empty() {
            s.phase = Phase::Working;
            format!("第 {} 次执行", s.attempt)
        } else {
            // Persist before touching the second ledger. The same reservation
            // is safe to finish after a crash or an independently claimed ticket.
            s.phase = Phase::Project;
            s.ticket = Some(kiana_session_core::session_manager::create_session_id());
            format!("发往项目 {project}，等待接单与验收")
        };
        self.log(i, note);
        Ok(())
    }

    pub(super) fn failed(&mut self, i: usize, reason: &str) {
        self.stages[i].phase = Phase::Failed;
        self.stages[i].problem = short(reason, 1024);
        self.log(i, format!("步骤中止 · {}", short(reason, 384)));
    }

    pub(super) fn deliver(
        &mut self,
        i: usize,
        answer: String,
        tokens: u64,
        decision: &str,
    ) -> Result<()> {
        self.deliver_with_evidence(i, answer, tokens, decision, None)
    }

    pub(super) fn deliver_with_evidence(
        &mut self,
        i: usize,
        mut answer: String,
        tokens: u64,
        decision: &str,
        evidence: Option<Evidence>,
    ) -> Result<()> {
        ensure(
            text(&answer, MAX_TEXT),
            "交付内容为空、过长或含有控制字符。",
        )?;
        let author = self.role(i)?.name.clone();
        ensure(
            matches!(self.stages[i].phase, Phase::Working | Phase::Project),
            "该次执行已结束。",
        )?;
        source_writing::capture(self, i, &mut answer);
        ensure(!answer.trim().is_empty(), "交付正文为空。")?;
        let s = &mut self.stages[i];
        s.deliveries.push(Delivery {
            attempt: s.attempt,
            at: now(),
            text: answer.clone(),
            edited: None,
            ticket: s.ticket.clone(),
            author,
            tokens,
            decision: decision.to_owned(),
            superseded: false,
            evidence,
        });
        s.problem.clear();
        let step = &self.flow.steps[i];
        if decision == "revise" {
            s.phase = Phase::Review;
            let target = self.index(&step.return_to)?;
            // A model can only repeat document generation. Previously dispatched
            // project work, protected branches and retry limits need the owner.
            if let Err(reason) = self.rework(None, target, i, &short(&answer, 4096)) {
                self.log(i, format!("评审建议退回，需要你决定 · {reason}"));
            }
        } else if step.review {
            s.phase = Phase::Review;
            self.log(i, "已交付，等待你确认");
        } else {
            s.phase = Phase::Done;
            self.log(
                i,
                if step.project.is_empty() {
                    "交付文字产物"
                } else {
                    "获得项目独立验收记录"
                },
            );
        }
        self.note_downstream_agreement_blocks(i);
        Ok(())
    }

    pub(super) fn review(
        &mut self,
        root: &Path,
        step: &str,
        approve: bool,
        feedback: &str,
        target: &str,
        edited: Option<String>,
    ) -> Result<()> {
        let i = self.index(step)?;
        ensure(
            !self.cancelled && self.stages[i].phase == Phase::Review,
            "该步骤当前无需确认。",
        )?;
        ensure(
            feedback.is_empty() || text(feedback, 4096),
            "请将意见控制在 4 KiB 内。",
        )?;
        if !approve {
            ensure(
                edited.is_none() && !feedback.trim().is_empty(),
                "退回时请提供修改意见。",
            )?;
            ensure(
                target.is_empty()
                    || target == step
                    || self.flow.upstream(&self.flow.steps[i]).contains(target),
                "只能退回本步骤或它的上游。",
            )?;
            return self.rework(
                Some(root),
                if target.is_empty() {
                    i
                } else {
                    self.index(target)?
                },
                i,
                feedback,
            );
        }
        ensure(target.is_empty(), "通过时无需指定退回对象。")?;
        ensure(
            self.stages[i].output().is_none_or(|d| {
                d.decision != "revise"
                    || edited
                        .as_deref()
                        .is_some_and(|body| body.trim() != d.text.trim())
            }),
            "评审只给出了修改意见。请退回修改，或填写实际定稿后确认。",
        )?;
        if let Some(content) = edited {
            ensure(
                self.flow.steps[i].project.is_empty() && text(&content, MAX_TEXT),
                "只能编辑文字产物，须在 32 KiB 内。项目验收记录不可修改。",
            )?;
            self.stages[i]
                .deliveries
                .last_mut()
                .ok_or("缺少原稿。")?
                .edited = Some(content);
        }
        self.stages[i].phase = Phase::Done;
        self.log(i, format!("你已确认 {}", feedback.trim()).trim_end());
        Ok(())
    }

    fn branch(&self, i: usize) -> Vec<usize> {
        let id = &self.stages[i].id;
        self.flow
            .steps
            .iter()
            .enumerate()
            .filter_map(|(k, s)| {
                (k == i || self.flow.upstream(s).contains(id.as_str())).then_some(k)
            })
            .collect()
    }

    pub(super) fn rework(
        &mut self,
        root: Option<&Path>,
        i: usize,
        reviewer: usize,
        feedback: &str,
    ) -> Result<()> {
        let affected = self.branch(i);
        let ids = affected
            .iter()
            .filter_map(|n| self.stages[*n].ticket.clone())
            .collect::<Vec<_>>();
        ensure(
            affected
                .iter()
                .all(|n| self.stages[*n].attempt < MAX_ATTEMPTS),
            "返工将超过 5 次尝试上限。请检查反馈并另开任务。",
        )?;
        if let Some(root) = root {
            portfolio::cancel_team(root, &self.id, &ids, true)?;
        } else {
            ensure(
                ids.is_empty()
                    && affected.iter().all(|n| {
                        *n == reviewer
                            || !self.flow.steps[*n].review
                            || self.stages[*n].attempt == 0
                    }),
                "涉及项目或人工确认，需你同意才能返工。",
            )?;
        }
        for n in affected {
            let s = &mut self.stages[n];
            s.phase = Phase::Queued;
            s.ticket = None;
            s.feedback.clear();
            s.problem.clear();
            s.started = None;
            for artifact in &mut s.deliveries {
                artifact.superseded = true;
            }
        }
        self.stages[i].feedback = feedback.to_owned();
        self.log(
            i,
            format!(
                "{}退回 · {feedback}",
                if root.is_some() { "你已" } else { "评审" }
            ),
        );
        Ok(())
    }

    pub(super) fn retry(&mut self, root: &Path, step: &str, feedback: &str) -> Result<()> {
        let i = self.index(step)?;
        let s = &mut self.stages[i];
        ensure(
            !self.cancelled && s.phase == Phase::Failed && s.attempt < MAX_ATTEMPTS,
            "仅可重试失败且未达 5 次尝试的步骤。",
        )?;
        ensure(
            feedback.is_empty() || text(feedback, 4096),
            "请将重试提示控制在 4 KiB 内。",
        )?;
        if let Some(id) = &s.ticket {
            portfolio::cancel_team(root, &self.id, std::slice::from_ref(id), true)?;
        }
        if !feedback.is_empty() {
            s.feedback = feedback.to_owned();
        }
        s.ticket = None;
        s.phase = Phase::Queued;
        s.started = None;
        s.problem.clear();
        if self.source_writing.step == step {
            self.source_writing.tries = 0;
            self.source_writing.extracting = false;
        }
        self.log(i, "你已要求重试");
        Ok(())
    }

    pub(super) fn cancel(&mut self, root: &Path) -> Result<()> {
        ensure(self.live(), "该任务已结束。")?;
        let ids = self
            .stages
            .iter()
            .filter_map(|s| s.ticket.clone())
            .collect::<Vec<_>>();
        let running = portfolio::cancel_team(root, &self.id, &ids, false)?;
        self.cancelled = true;
        self.paused = false;
        for s in &mut self.stages {
            if s.phase != Phase::Done {
                s.phase = Phase::Cancelled;
            }
        }
        if running.is_empty() {
            self.log(0, "你已停止任务");
        } else {
            self.log(
                0,
                format!(
                    "你已停止团队后续工作。已接单的项目须在现场停止 · {}",
                    running.join("、")
                ),
            );
        }
        Ok(())
    }

    pub(super) fn pause(&mut self, paused: bool) -> Result<()> {
        ensure(
            self.live() && paused != self.paused,
            "任务已结束或状态已改变。",
        )?;
        self.paused = paused;
        self.log(
            0,
            if paused {
                "暂停安排新步骤，已启动的步骤继续执行"
            } else {
                "继续安排步骤"
            },
        );
        Ok(())
    }
}
