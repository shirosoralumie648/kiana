//! Host-owned Work skills. A desk or a package lead cannot read arbitrary
//! SKILL.md files. Embed these specific instructions without adding a reader
//! tool, discovering checkout skills or modifying the user's configuration.

/// A management skill selected by the host for a particular PM responsibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skill {
    TeamCharter,
    WorkPackages,
    FlowControl,
    ChangeControl,
    TaskShape,
    RiskRegister,
    StakeholderComms,
    EstimateBudget,
    Retro,
}

use Skill::*;

mod revision;
pub use revision::{Revision, apply_pm_rules, instructions_with};

pub const ALL: &[Skill] = &[
    TeamCharter,
    WorkPackages,
    FlowControl,
    ChangeControl,
    TaskShape,
    RiskRegister,
    StakeholderComms,
    EstimateBudget,
    Retro,
];

impl Skill {
    pub fn source(self) -> &'static str {
        match self {
            TeamCharter => include_str!("pmp/pmp-team-charter/SKILL.md"),
            WorkPackages => include_str!("pmp/pmp-work-packages/SKILL.md"),
            FlowControl => include_str!("pmp/pmp-flow-control/SKILL.md"),
            ChangeControl => include_str!("pmp/pmp-change-control/SKILL.md"),
            TaskShape => include_str!("pmp/pmp-task-shape/SKILL.md"),
            RiskRegister => include_str!("pmp/pmp-risk-register/SKILL.md"),
            StakeholderComms => include_str!("pmp/pmp-stakeholder-comms/SKILL.md"),
            EstimateBudget => include_str!("pmp/pmp-estimate-budget/SKILL.md"),
            Retro => include_str!("pmp/pmp-retro/SKILL.md"),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            TeamCharter => "团队章程",
            WorkPackages => "工作包拆分",
            FlowControl => "进度与阻塞",
            ChangeControl => "变更与验收",
            TaskShape => "任务形状",
            RiskRegister => "风险登记",
            StakeholderComms => "干系人沟通",
            EstimateBudget => "估算与预算",
            Retro => "收尾复盘",
        }
    }

    fn desk_hint(self) -> &'static str {
        match self {
            TeamCharter => "组队定分工",
            WorkPackages => "拆分交付和边界",
            FlowControl => "查进度或卡点",
            ChangeControl => "需求变化或验收",
            TaskShape => "决定串行或并行",
            RiskRegister => "重要或难撤销的操作",
            StakeholderComms => "汇报或求决策",
            EstimateBudget => "派工前估算用量",
            Retro => "交付后总结",
        }
    }

    // The bundled files use single-line, unquoted frontmatter. This is
    // deliberately not a loader for arbitrary YAML or user-provided paths.
    fn field(self, prefix: &str) -> &'static str {
        self.source()
            .lines()
            .skip(1)
            .take_while(|l| *l != "---")
            .find_map(|s| s.strip_prefix(prefix))
            .unwrap_or_default()
            .trim()
    }

    pub fn name(self) -> &'static str {
        self.field("name:")
    }

    pub fn description(self) -> &'static str {
        self.field("description:")
    }

    /// Everyday Work turns use only the first instruction after the title.
    pub fn rule(self) -> &'static str {
        self.body()
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .unwrap_or_default()
    }

    pub fn body(self) -> &'static str {
        self.source()
            .split_once("\n---\n")
            .or_else(|| self.source().split_once("\r\n---\r\n"))
            .map_or("", |(_, text)| text.trim())
    }
}

/// The desk gets applicability hints without activating project PM rules.
pub(super) fn desk_directory() -> String {
    ALL.iter()
        .map(|s| format!("{} {}", s.title(), s.desk_hint()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Keep the project PM's recurring prompt small enough to leave room for
/// scoped tool declarations and history. Focused planners get the full text.
pub(super) fn role_rules() -> String {
    ALL.iter()
        .map(|s| format!("[{}] {}", s.name(), s.rule()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Keep metadata out of the model request. The mode's output schema and
/// authority always come from the host, never from the selected skills.
pub fn instructions(skills: &[Skill]) -> String {
    skills
        .iter()
        .map(|s| format!("[{}]\n{}", s.name(), s.body()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_prompt::{
        PromptMode, build_layered_system_prompt, build_personal_desk_system_prompt,
    };

    #[test]
    fn only_the_personal_home_gets_the_short_directory() {
        let home = build_personal_desk_system_prompt(&Default::default(), false).unwrap();
        let focus = build_personal_desk_system_prompt(&Default::default(), true).unwrap();
        let agent =
            build_layered_system_prompt(PromptMode::AgentPrecision, &Default::default()).unwrap();
        let base = super::super::clarification::select(super::super::templates::PERSONAL_DESK);
        let extra = home.sections["mode_contract"]
            .strip_prefix("<mode_contract>\n")
            .and_then(|body| body.strip_prefix(base))
            .and_then(|suffix| suffix.strip_suffix("\n</mode_contract>"))
            .unwrap();
        assert!(
            extra.len() <= 1024,
            "desk directory added {} bytes",
            extra.len()
        );
        assert!(extra.contains("问答和小修改直接处理"));
        assert_eq!(ALL.len(), 9);
        for skill in ALL {
            let entry = format!("{} {}", skill.title(), skill.desk_hint());
            assert_eq!(
                extra.lines().filter(|line| *line == entry.as_str()).count(),
                1
            );
            assert_eq!(home.content.matches(skill.desk_hint()).count(), 1);
            assert!(!home.content.contains(skill.description()));
            assert!(!home.content.contains(skill.body()));
            for other in [&focus, &agent] {
                assert!(!other.content.contains(skill.description()));
                assert!(!other.content.contains(skill.desk_hint()));
                assert!(!other.content.contains(skill.body()));
            }
        }
    }

    #[test]
    fn only_management_contracts_get_their_bounded_skills() {
        let compile = |mode| {
            build_layered_system_prompt(mode, &Default::default())
                .unwrap()
                .content
        };
        let master = compile(PromptMode::WorkMasterPm);
        let sub = compile(PromptMode::WorkSubPm);
        let mut names = std::collections::BTreeSet::new();
        for skill in ALL {
            assert!(skill.name().starts_with("pmp-"));
            assert!(names.insert(skill.name()));
            assert!(!skill.description().is_empty());
            assert!(!skill.body().is_empty());
            assert!(!skill.rule().is_empty());
            for prompt in [&master, &sub] {
                assert_eq!(prompt.matches(skill.rule()).count(), 1);
                assert!(!prompt.contains(skill.body()));
            }
            assert_eq!(instructions(ALL).matches(skill.body()).count(), 1);
            for other in [PromptMode::AgentPrecision, PromptMode::IndependentVerifier] {
                assert!(!compile(other).contains(skill.rule()));
            }
            // The personal desk activates skills in targeted team turns only.
            for focused in [true, false] {
                let desk = build_personal_desk_system_prompt(&Default::default(), focused).unwrap();
                assert!(!desk.content.contains(skill.rule()));
            }
        }
        // The original four rules occupied 379 UTF-8 bytes. Bound the increase,
        // including the new names and separators, independently of full skills.
        assert!(role_rules().len() <= 379 + 1024);
        // Keep room for task schemas and a turn on small project models.
        let bytes = super::super::templates::WORK_MASTER_PM.len() + 2 + role_rules().len();
        assert!(bytes <= 3500, "master contract grew to {bytes} bytes");
        assert!(instructions(ALL).len() < 6000);
    }
}
