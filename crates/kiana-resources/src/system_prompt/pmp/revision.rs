//! Only host code may choose a revision. No string from a model, a
//! checkpoint, or a project SKILL.md can turn into a standing rule.
use super::{Skill, Skill::*};

/// A small, closed set of amendments to the four original procedures.
/// Each amendment addresses one entry. Text outside that entry stays intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revision {
    FreezeInterface,
    FocusedRegression,
    StopOnTimeout,
    CheckDependencies,
}

impl Revision {
    pub fn skill(self) -> Skill {
        match self {
            Self::FreezeInterface => TeamCharter,
            Self::FocusedRegression => WorkPackages,
            Self::StopOnTimeout => FlowControl,
            Self::CheckDependencies => ChangeControl,
        }
    }

    pub fn rule(self, detailed: bool) -> String {
        let (rule, detail) = match self {
            Self::FreezeInterface => (
                "Freeze the shared interface before assigning dependent work.",
                "Record its owner and exact output shape. Check each consumer against that version before integration.",
            ),
            Self::FocusedRegression => (
                "Run focused regression tests before the full suite.",
                "Reproduce the failing case first. Keep its receipt and stop if it still fails.",
            ),
            Self::StopOnTimeout => (
                "After a timeout, run the smallest deterministic check first.",
                "Record its time budget and result. Ask the owner before retrying the full job.",
            ),
            Self::CheckDependencies => (
                "Verify the frozen dependency fingerprint before merging.",
                "Compare the reviewed manifest and lockfile. Stop on drift and obtain a new review.",
            ),
        };
        let mut text = format!("{} {rule}", self.skill().rule());
        if detailed {
            text.push(' ');
            text.push_str(detail);
        }
        text
    }
}

pub fn instructions_with(skills: &[Skill], active: &[(Revision, bool)]) -> String {
    let mut text = super::instructions(skills);
    for &(revision, detailed) in active {
        let skill = revision.skill();
        if skills.contains(&skill) {
            text = text.replacen(skill.rule(), &revision.rule(detailed), 1);
        }
    }
    text
}

/// Amend only the recurring, host-owned block. The surrounding contract,
/// tool list, personal desk and delegated worker rules remain untouched.
pub fn apply_pm_rules(contract: &mut String, active: &[(Revision, bool)]) {
    let baseline = super::role_rules();
    // wrap_sections has already sealed mode_contract at this boundary.
    // Only the host-authored suffix inside that exact section is editable.
    let Some(body) = contract
        .strip_prefix("<mode_contract>\n")
        .and_then(|s| s.strip_suffix("\n</mode_contract>"))
    else {
        return;
    };
    let Some(role) = body
        .strip_suffix(&baseline)
        .and_then(|s| s.strip_suffix("\n\n"))
    else {
        return;
    };
    if ![
        super::super::PromptMode::WorkMasterPm,
        super::super::PromptMode::WorkSubPm,
    ]
    .iter()
    .any(|m| role == m.contract())
    {
        return;
    }
    let mut updated = baseline.clone();
    for &(entry, detailed) in active {
        updated = updated.replacen(entry.skill().rule(), &entry.rule(detailed), 1);
    }
    *contract = format!("<mode_contract>\n{role}\n\n{updated}\n</mode_contract>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_prompt::{PromptMode, build_layered_system_prompt};

    #[test]
    fn revisions_are_limited_to_exact_host_contracts() {
        let patch = [(Revision::FocusedRegression, true)];
        for mode in [
            PromptMode::WorkMasterPm,
            PromptMode::WorkSubPm,
            PromptMode::IndependentVerifier,
            PromptMode::AgentPrecision,
        ] {
            let prompt = build_layered_system_prompt(mode, &Default::default()).unwrap();
            let original = prompt.sections["mode_contract"].clone();
            let mut edited = original.clone();
            apply_pm_rules(&mut edited, &patch);
            if matches!(mode, PromptMode::WorkMasterPm | PromptMode::WorkSubPm) {
                assert_eq!(
                    edited,
                    original.replacen(
                        WorkPackages.rule(),
                        &Revision::FocusedRegression.rule(true),
                        1
                    )
                );
                assert_ne!(edited, original);
            } else {
                assert_eq!(edited, original);
            }
            let mut foreign = original.replace(mode.contract(), "custom role");
            let untouched = foreign.clone();
            apply_pm_rules(&mut foreign, &patch);
            assert_eq!(foreign, untouched);
        }
        let plan = instructions_with(&[WorkPackages, FlowControl], &patch);
        assert!(plan.contains(&Revision::FocusedRegression.rule(true)));
        assert!(plan.contains(FlowControl.body()));
    }
}
