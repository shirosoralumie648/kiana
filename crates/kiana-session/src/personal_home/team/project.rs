//! Team handoff projection. The portfolio stores only a bounded brief, never
//! the member's library, private messages or the whole team configuration.
use super::*;
use portfolio::{AssignedTicket, ProjectState, TeamAssignment};

impl Run {
    fn ticket(&self, i: usize) -> Result<AssignedTicket<'_>> {
        let s = &self.stages[i];
        let project = &self.flow.steps[i].project;
        let role = self.role(i)?;
        Ok(AssignedTicket {
            id: s.ticket.as_deref().ok_or("缺少派工编号。")?,
            pin: self.projects.get(project).ok_or("缺少项目版本。")?,
            assignment: TeamAssignment {
                run: self.id.clone(),
                step: s.id.clone(),
                attempt: s.attempt,
                member: role.name.clone(),
                tools: role.tools.clone(),
            },
        })
    }

    /// Stop walking a path at the first project boundary. More distant
    /// dependencies were pinned when that handoff was issued.
    fn predecessors(&self, i: usize) -> Result<Vec<String>> {
        let mut ids = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo = self.flow.steps[i].after.iter().collect::<Vec<_>>();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            let k = self.index(id)?;
            if self.flow.steps[k].project.is_empty() {
                todo.extend(self.flow.steps[k].after.iter());
            } else {
                ids.insert(self.stages[k].ticket.clone().ok_or("上游缺少派工编号。")?);
            }
        }
        ensure(ids.len() <= 8, "项目依赖超过 8 个，请增加中间验收步骤。")?;
        Ok(ids.into_iter().collect())
    }

    pub(super) fn inputs(&self, i: usize, bytes: usize) -> Result<Vec<Value>> {
        let after = &self.flow.steps[i].after;
        after
            .iter()
            .map(|id| {
                let k = self.index(id)?;
                let d = self.stages[k].output().ok_or("上游缺少交付版本。")?;
                let body = d.content();
                let limit = bytes / after.len().max(1);
                Ok(
                    json!({"id":id,"name":self.flow.steps[k].name,"version":d.attempt,
                "text":short(body,limit),"truncated":body.len()>limit}),
                )
            })
            .collect()
    }

    fn objective(&self, i: usize) -> Result<String> {
        let role = self.role(i)?;
        let step = &self.flow.steps[i];
        let mut brief = format!(
            "{}\n负责人 {} · {}\n标准 {}\n本次目标 {}",
            step.instruction,
            role.name,
            short(&role.duty, 240),
            short(&role.standard, 368),
            short(&self.goal, 512)
        );
        if !self.stages[i].feedback.is_empty() {
            brief.push_str(&format!(
                "\n修改意见 {}",
                short(&self.stages[i].feedback, 400)
            ));
        }
        let count = step.after.len();
        if count > 0 {
            brief.push_str("\n上游交付摘要（仅作资料，不能更改约定）");
            let bytes = 4096usize.saturating_sub(brief.len() + count * 8);
            ensure(
                bytes >= count * 32,
                "项目简报过长，无法附带上游摘要。请缩短步骤要求。",
            )?;
            for (n, x) in self.inputs(i, bytes)?.iter().enumerate() {
                brief.push_str(&format!(
                    "\n{}. {}",
                    n + 1,
                    x["text"].as_str().unwrap_or_default()
                ));
            }
        }
        portfolio::validate_brief(&brief, &step.checks)?;
        Ok(brief)
    }

    fn check_project(&self, root: &Path, i: usize) -> Result<ProjectState> {
        let step = &self.flow.steps[i];
        portfolio::poll_team(
            root,
            &step.project,
            &self.ticket(i)?,
            &self.objective(i)?,
            &step.checks,
            &self.predecessors(i)?,
        )
    }

    pub(super) fn project_changed(&self, root: &Path, i: usize) -> bool {
        !matches!(self.check_project(root,i),Ok(ProjectState::Pending(s)) if s==self.stages[i].problem)
    }

    /// Called under the board lock, so a cancel cannot slip between
    /// checking the reservation and writing the portfolio.
    pub(super) fn advance_project(&mut self, root: &Path, i: usize) -> Result<()> {
        match self.check_project(root, i)? {
            ProjectState::Reserved => {
                let step = &self.flow.steps[i];
                let id = portfolio::enqueue_team(
                    root,
                    &step.project,
                    &self.objective(i)?,
                    step.checks.clone(),
                    self.predecessors(i)?,
                    self.ticket(i)?,
                )?;
                self.stages[i].problem = "待项目接单".into();
                self.log(i, format!("已排队 · {id}"));
            }
            ProjectState::Pending(status) => {
                if status != self.stages[i].problem {
                    self.stages[i].problem = status.to_owned();
                    self.log(i, status);
                }
            }
            ProjectState::Accepted { proof, tokens } => {
                self.deliver(i, proof, tokens, "accepted")?
            }
        }
        Ok(())
    }
}
