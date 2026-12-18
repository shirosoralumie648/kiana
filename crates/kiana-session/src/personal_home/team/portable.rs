//! Reviewable text-only templates. They carry no activity, schedules, private
//! resources, mentor assignments, tool grants or registered project bindings.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Portable {
    format: String,
    version: u32,
    team: Team,
}

const FORMAT: &str = "kiana.work.team";

impl Team {
    pub fn export(&self) -> Portable {
        let mut team = self.clone();
        team.id = "template".into();
        team.projects.clear();
        for r in &mut team.roles {
            r.knowledge.clear();
            r.mentor.clear();
            r.tools.clear();
        }
        team.flows
            .retain(|flow| flow.steps.iter().all(|s| s.project.is_empty()));
        for f in &mut team.flows {
            f.trigger = Trigger::Manual;
        }
        Portable {
            format: FORMAT.into(),
            version: 1,
            team,
        }
    }
}
impl Portable {
    /// Never let an import replace a team by reusing a caller-supplied id.
    pub fn preview(self) -> Result<Team> {
        ensure(
            self.format == FORMAT && self.version == 1,
            "请使用 Kiana Work 团队模板 v1。",
        )?;
        let mut t = self.team;
        t.validate()?;
        ensure(
            t.export().team == t,
            "模板不能携带登记项目、自动触发器、工具、资料或带教人。",
        )?;
        t.id = new_id("t");
        Ok(t)
    }
}
