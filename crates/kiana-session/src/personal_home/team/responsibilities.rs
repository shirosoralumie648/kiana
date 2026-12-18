//! A read model for PMs and owners. Observed state comes from pinned runs,
//! never from a planner's estimates or today's editable roster.
use super::*;
use kiana_resources::system_prompt::pmp;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Duty<'a> {
    pub team: &'a str,
    pub team_name: &'a str,
    pub run: &'a str,
    pub flow: &'a str,
    pub step: &'a str,
    pub output: &'a str,
    pub role: &'a str,
    pub owner: &'a str,
    pub phase: Phase,
    pub paused: bool,
    pub next: &'static str,
    pub waiting_on: Vec<&'a str>,
    pub downstream: usize,
    pub parallel: usize,
}

impl<'a> Duty<'a> {
    fn new(r: &'a Run, i: usize) -> Option<Self> {
        let stage = &r.stages[i];
        let s = &r.flow.steps[i];
        let waiting_on = r
            .stages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.phase != Phase::Done && s.after.contains(&p.id))
            .map(|(j, _)| r.flow.steps[j].name.as_str())
            .collect::<Vec<_>>();
        if matches!(stage.phase, Phase::Done | Phase::Cancelled) {
            return None;
        }
        let next = r.handoff_status(i);
        let downstream = r
            .flow
            .steps
            .iter()
            .enumerate()
            .filter(|(j, step)| r.stages[*j].phase == Phase::Queued && step.after.contains(&s.id))
            .count();
        Some(Self {
            team: &r.team,
            team_name: &r.team_name,
            run: &r.id,
            flow: &r.flow.name,
            step: &s.id,
            output: &s.name,
            role: &s.role,
            owner: &r.role(i).ok()?.name,
            phase: stage.phase,
            paused: r.paused,
            next,
            waiting_on,
            downstream,
            parallel: 0,
        })
    }

    fn priority(&self) -> (u8, std::cmp::Reverse<usize>) {
        let urgency = match self.phase {
            Phase::Failed | Phase::Review => 0,
            _ if self.paused => 1,
            Phase::Project => 2,
            Phase::Queued if !self.waiting_on.is_empty() => 4,
            _ => 3,
        };
        (urgency, std::cmp::Reverse(self.downstream))
    }

    fn committed(&self) -> bool {
        matches!(self.phase, Phase::Working | Phase::Project)
            || (self.phase == Phase::Queued && !self.paused && self.waiting_on.is_empty())
    }

    pub fn line(&self) -> String {
        let mut detail = format!("{} · {} · {}", self.owner, self.output, self.next);
        if self.paused {
            detail.push_str(" · 已暂停");
        }
        if !self.waiting_on.is_empty() {
            detail.push_str(&format!("（{}）", self.waiting_on.join("、")));
        }
        if self.downstream > 0 {
            detail.push_str(&format!(" · 影响 {} 项", self.downstream));
        }
        if self.parallel > 1 {
            detail.push_str(&format!(" · 同时在手 {} 项", self.parallel));
        }
        detail
    }
}

impl Board {
    pub fn responsibilities(&self, target: &str) -> Result<Vec<Duty<'_>>> {
        let runs = self
            .status_runs(target)
            .ok_or("请指定准确的团队名、团队编号或任务编号。")?;
        Ok(Self::rank_duties(runs))
    }

    fn rank_duties<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Vec<Duty<'a>> {
        let mut rows = runs
            .into_iter()
            .filter(|r| r.live())
            .flat_map(|r| (0..r.stages.len()).filter_map(|i| Duty::new(r, i)))
            .collect::<Vec<_>>();
        let mut counts = BTreeMap::new();
        for duty in rows.iter().filter(|d| d.committed()) {
            *counts.entry((duty.team, duty.role)).or_insert(0) += 1;
        }
        for duty in &mut rows {
            if duty.committed() {
                duty.parallel = counts[&(duty.team, duty.role)];
            }
        }
        rows.sort_by_key(Duty::priority);
        rows
    }

    /// Candidate staffing sees counts only, never another assignment's label,
    /// text or schedule. Scope by stable ids, independently of display names.
    pub(super) fn commitments(&self, team: &str) -> BTreeMap<&str, usize> {
        let mut by_role = BTreeMap::new();
        for run in self.runs.iter().filter(|r| r.team == team && r.live()) {
            for (i, stage) in run.stages.iter().enumerate() {
                if run.ready(i) || matches!(stage.phase, Phase::Working | Phase::Project) {
                    *by_role.entry(run.flow.steps[i].role.as_str()).or_insert(0) += 1;
                }
            }
        }
        by_role
    }

    pub fn brief(&self, target: &str) -> Result<String> {
        let rows = self.responsibilities(target)?;
        if rows.is_empty() {
            return Ok("目前没有未完成的团队分工。".into());
        }
        let mut lines = vec![format!("分工与阻塞 · {} 项待交付", rows.len())];
        for duty in rows {
            lines.push(format!(
                "{}\n  {} · {}\n  kiana work team brief {} {}",
                duty.line(),
                duty.team_name,
                duty.flow,
                duty.run,
                duty.step
            ));
        }
        Ok(lines.join("\n"))
    }

    // Keep the PM's context short even with dozens of active runs. Never
    // attach role instructions, standards, goals, errors or deliverable texts.
    pub(super) fn duty_context<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Value {
        let rows = Self::rank_duties(runs);
        let focus = rows.iter().take(8).map(|d| {
            json!({
                "run":d.run, "team":d.team_name, "flow":d.flow,
                "output":d.output, "owner":d.owner, "next":d.next, "paused":d.paused,
                "waitingOn":d.waiting_on.iter().take(3).collect::<Vec<_>>(),
                "waitingCount":d.waiting_on.len(),"downstream":d.downstream, "parallel":d.parallel
            })
        }).collect::<Vec<_>>();
        json!({"open":rows.len(),"priority":focus})
    }
}

pub(super) fn skill_cards() -> Vec<Value> {
    pmp::ALL
        .iter()
        .map(|s| json!({"id":s.name(),"title":s.title(),"description":s.description()}))
        .collect()
}

pub fn pmp_guide() -> String {
    let mut lines = vec![
        "PMP · 按交付物组队".to_owned(),
        "小任务一人负责。并行分工每项一位主责，从中选一人汇总，最后由你验收。".into(),
    ];
    for skill in pmp::ALL {
        lines.push(format!(
            "\n{} · {}\n{}",
            skill.title(),
            skill.name(),
            skill.description()
        ));
    }
    lines.join("\n")
}
