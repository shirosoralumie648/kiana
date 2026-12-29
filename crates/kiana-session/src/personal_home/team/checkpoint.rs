//! A package lead can explain local handoffs without receiving a whole
//! project or the underlying documents. Display and prompt share the facts.
use super::*;

impl Run {
    pub(super) fn handoff_status(&self, i: usize) -> &'static str {
        let stage = &self.stages[i];
        match stage.phase {
            Phase::Queued if self.ready(i) => "可开工",
            Phase::Queued
                if self.flow.steps[i].after.iter().any(|id| {
                    self.stages
                        .iter()
                        .any(|s| s.id == *id && s.phase != Phase::Done)
                }) =>
            {
                "等前置交付"
            }
            Phase::Queued if !self.required_inputs_ready(i) => "必需输入待核对",
            Phase::Queued if !self.agreement_ready(i) => "共同资料待核对",
            Phase::Queued if !self.source_writing_ready(i) => "资料要点待确认",
            Phase::Queued if self.paused => "等待恢复",
            Phase::Queued => "等前置交付",
            Phase::Working => "制作中",
            Phase::Project => "等项目回执",
            Phase::Failed => "核对失败原因",
            Phase::Review if stage.output().is_some_and(|d| d.decision == "revise") => {
                "等你决定返工"
            }
            Phase::Review if stage.ticket.is_some() => "已收到项目回执，等你复核",
            Phase::Review => "等你验收",
            Phase::Done if stage.ticket.is_some() => "有项目验收回执",
            Phase::Done if self.flow.steps[i].review => "已由用户确认",
            Phase::Done => "已交付",
            Phase::Cancelled => "已停止",
        }
    }

    pub(super) fn handoff_line(&self, i: usize) -> Result<String> {
        let step = &self.flow.steps[i];
        let mut line = format!(
            "{} · {} · {}",
            step.name,
            self.role(i)?.name,
            self.handoff_status(i)
        );
        let n = self.stages[i].attempt;
        if n > 0 {
            line.push_str(&format!(" · 第 {n} 次"));
        }
        Ok(line)
    }

    /// Only direct upstream and downstream edges. Titles, owners, phases
    /// and attempt numbers come from the pinned run, including after edits.
    pub fn checkpoint(&self, step: &str) -> Result<String> {
        let i = self.index(step)?;
        let current = &self.flow.steps[i];
        let mut lines = vec![self.handoff_line(i)?];
        if self.paused {
            lines.push("任务已暂停安排，已启动的执行可能仍在继续。".into());
        }
        if self.cancelled {
            lines.push("团队不再安排后续步骤。".into());
            if let Some(ids) = self.events.iter().rev().find_map(|event| {
                event
                    .note
                    .strip_prefix("你已停止团队后续工作。已接单的项目须在现场停止 · ")
            }) {
                let ids = ids.split('、').collect::<Vec<_>>();
                lines.push(format!(
                    "停止时已有 {} 张单被接走，请到项目现场核对；尚未确认停止。",
                    ids.len()
                ));
                for (step, stage) in self.flow.steps.iter().zip(&self.stages) {
                    if stage.ticket.as_deref().is_some_and(|id| ids.contains(&id)) {
                        lines.push(format!(
                            "项目 {} · 工单 {} · 请在项目工单中查看状态",
                            step.project,
                            stage.ticket.as_deref().unwrap_or_default()
                        ));
                    }
                }
            }
        }
        if current.review {
            lines.push("本项需用户确认。".into());
        }
        for (j, other) in self.flow.steps.iter().enumerate() {
            if current.after.contains(&other.id) {
                lines.push(format!("输入  {}", self.handoff_line(j)?));
            }
            if other.after.contains(&current.id) {
                lines.push(format!("下游  {}", self.handoff_line(j)?));
            }
        }
        Ok(lines.join("\n"))
    }
}

impl Board {
    pub(super) fn scoped_checkpoint(&self, team: &str, run: &str, step: &str) -> Result<String> {
        self.team(team)?;
        let r = self.run(run)?;
        ensure(r.team == team, "任务不属于当前团队。")?;
        r.checkpoint(step)
    }

    pub fn report_outdated(&self, turn: &Turn) -> bool {
        matches!(turn.planning, Some(PlanningScope::Checkpoint { .. }))
            && self.turn_key(turn).as_ref().ok() != Some(&turn.key)
    }
}
