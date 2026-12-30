//! Definitions are editable. Runs pin a copy and never look roles up by display name.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Resource {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Role {
    pub id: String,
    pub name: String,
    pub duty: String,
    pub standard: String,
    #[serde(default)]
    pub mentor: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub knowledge: Vec<Resource>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub name: String,
    pub role: String,
    pub instruction: String,
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub review: bool,
    /// A project step *must* specify both the receiving alias and frozen checks.
    /// An empty project always means a document, even for an engineering role.
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub checks: Vec<String>,
    /// Optional reviewer can request changes to this earlier input.
    #[serde(default)]
    pub return_to: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    #[default]
    Manual,
    Daily {
        at: String,
    },
    Accepted {
        project: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Flow {
    pub id: String,
    pub name: String,
    pub goal: String,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub trigger: Trigger,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Team {
    pub id: String,
    pub name: String,
    pub brief: String,
    #[serde(default)]
    pub projects: Vec<String>,
    pub roles: Vec<Role>,
    #[serde(default)]
    pub flows: Vec<Flow>,
}

pub(super) fn slug(value: &str) -> bool {
    (1..=40).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn unique<'a>(keys: impl Iterator<Item = &'a str>) -> bool {
    let mut set = BTreeSet::new();
    keys.into_iter().all(|id| set.insert(id))
}

pub(crate) fn valid_tools(tools: &[String]) -> bool {
    tools.len() <= 7
        && unique(tools.iter().map(String::as_str))
        && tools.iter().all(|x| {
            matches!(
                x.as_str(),
                "read" | "ls" | "grep" | "find" | "edit" | "write" | "bash"
            )
        })
}

impl Role {
    pub fn validate(&self) -> Result<()> {
        ensure(
            slug(&self.id)
                && !self.id.eq_ignore_ascii_case("pm")
                && label(&self.name, 96)
                && !self.name.starts_with('@')
                && !self.name.eq_ignore_ascii_case("pm")
                && !matches!(self.name.as_str(), "团队助理" | "管家" | "Kiana")
                && text(&self.duty, 2048)
                && text(&self.standard, 1024)
                && (self.mentor.is_empty() || label(&self.mentor, 96)),
            "请填写成员名称、职责和交付标准。名称不能以 @ 开头，pm 和团队助理为保留名称。",
        )?;
        ensure(
            valid_tools(&self.tools),
            "工具必须从 Work 允许的项目工具中选择。",
        )?;
        ensure(
            self.knowledge.len() <= 8
                && unique(self.knowledge.iter().map(|x| x.name.as_str()))
                && self
                    .knowledge
                    .iter()
                    .all(|x| label(&x.name, 128) && text(&x.text, 12_288))
                && self.knowledge.iter().map(|x| x.text.len()).sum::<usize>() <= 24_576,
            "每位成员最多 8 份不同名的文字资料，单份 12 KiB，合计 24 KiB。",
        )
    }
}

impl Team {
    pub fn role(&self, id: &str) -> Result<&Role> {
        self.roles
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "找不到该团队成员。".to_owned())
    }

    pub fn flow(&self, id: &str) -> Result<&Flow> {
        self.flows
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| "找不到该工作流程。".to_owned())
    }

    pub fn validate(&self) -> Result<()> {
        ensure(
            slug(&self.id)
                && self.id != "project"
                && label(&self.name, 96)
                && text(&self.brief, 4096),
            "团队需要名称、背景与有效标识。",
        )?;
        ensure(
            self.roles.len() <= 16 && self.flows.len() <= 24 && self.projects.len() <= 8,
            "一个团队最多 16 个成员、24 个流程、8 个项目。",
        )?;
        ensure(
            self.projects.iter().all(|p| portfolio::valid_alias(p))
                && unique(self.projects.iter().map(String::as_str)),
            "请使用不重复的项目别名。",
        )?;
        ensure(
            unique(self.roles.iter().map(|r| r.id.as_str()))
                && unique(self.roles.iter().map(|r| r.name.as_str()))
                && unique(self.flows.iter().map(|r| r.id.as_str()))
                && unique(self.flows.iter().map(|r| r.name.as_str())),
            "成员或流程的名称和标识不能重复。",
        )?;
        for role in &self.roles {
            role.validate()?;
        }
        for flow in &self.flows {
            flow.validate(self)?;
        }
        ensure(
            size(self)? <= 192 * 1024,
            "团队配置过大，请缩短资料或减少流程。",
        )
    }
}

impl Flow {
    pub(super) fn validate(&self, team: &Team) -> Result<()> {
        ensure(
            slug(&self.id)
                && label(&self.name, 128)
                && text(&self.goal, 4096)
                && (1..=16).contains(&self.steps.len())
                && unique(self.steps.iter().map(|s| s.id.as_str())),
            "每个流程需要名称、目标和 1–16 个不同步骤。",
        )?;
        match &self.trigger {
            Trigger::Daily { at } => ensure(
                at.len() == 5 && chrono::NaiveTime::parse_from_str(at, "%H:%M").is_ok(),
                "请使用本机时间 HH:MM。",
            )?,
            Trigger::Accepted { project } => {
                ensure(
                    team.projects.contains(project),
                    "触发项目须在团队关联的项目中。",
                )?;
                ensure(
                    !self.steps.iter().any(|s| &s.project == project),
                    "请勿让同一项目的验收触发自身派工。",
                )?;
            }
            _ => {}
        }
        for step in &self.steps {
            step.validate(team, self)?;
        }
        required_inputs::validate(self)?;
        agreement::validate(self)?;
        source_writing::validate(self)?;
        // A valid schedule can consume every vertex. The editor is free to reorder rows.
        let mut done = BTreeSet::new();
        for _ in &self.steps {
            for s in &self.steps {
                if s.after.iter().all(|p| done.contains(p)) {
                    done.insert(&s.id);
                }
            }
        }
        ensure(
            done.len() == self.steps.len(),
            "流程存在循环依赖。返工请使用评审退回。",
        )?;
        for s in &self.steps {
            ensure(
                s.return_to.is_empty() || self.upstream(s).contains(s.return_to.as_str()),
                "退回对象必须是评审步骤的上游。",
            )?;
        }
        if !matches!(self.trigger, Trigger::Manual) {
            ensure(
                self.steps.iter().all(|s| s.project.is_empty() || s.review),
                "自动触发的项目步骤须保留人工复核。",
            )?;
        }
        Ok(())
    }

    pub(super) fn upstream<'a>(&'a self, step: &'a Step) -> BTreeSet<&'a str> {
        let mut pending: Vec<_> = step.after.iter().collect();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id.as_str())
                && let Some(s) = self.steps.iter().find(|s| s.id == *id)
            {
                pending.extend(s.after.iter());
            }
        }
        seen
    }
}

impl Step {
    fn validate(&self, team: &Team, flow: &Flow) -> Result<()> {
        let role = team.role(&self.role)?;
        ensure(
            slug(&self.id) && label(&self.name, 128) && text(&self.instruction, 2048),
            "请为每一步指定标识、名称和具体交付要求。",
        )?;
        ensure(
            self.after.len() <= 8
                && unique(self.after.iter().map(String::as_str))
                && self
                    .after
                    .iter()
                    .all(|d| *d != self.id && flow.steps.iter().any(|s| s.id == *d)),
            "每步最多 8 个前置步骤，请检查重复、缺失或指向自己的依赖。",
        )?;
        if self.project.is_empty() {
            ensure(self.checks.is_empty(), "文件与测试验收必须指定关联项目。")?;
        } else {
            ensure(
                team.projects.contains(&self.project) && !role.tools.is_empty(),
                "请先为团队关联项目，并为负责成员选择项目工具。",
            )?;
            portfolio::validate_brief(&self.instruction, &self.checks)?;
            ensure(
                unique(self.checks.iter().map(|c| c.trim()))
                    && self
                        .checks
                        .iter()
                        .all(|c| crate::acceptance::portable_criterion(c)),
                "请使用不重复的项目内验收条件，例如 file:README.md exists、file_written:docs/guide.md 或 tests_passed:cargo test。",
            )?;
            ensure(
                self.return_to.is_empty(),
                "自动评审只支持文字步骤。项目结果以独立验收为准。",
            )?;
        }
        Ok(())
    }
}
