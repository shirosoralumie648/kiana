//! Offline PM v2 components and experiments.

pub mod always_on;
pub mod change_control;
pub mod decision_gate;
pub mod delegation;
pub mod memo;
pub mod peek;
pub mod project_acceptance;
pub mod roles;
pub use kiana_session::work_pm_v2::skill_card;
pub mod sub_pm;
pub mod ultra_work;
pub mod workbench_clm;
pub mod workflow_dispatch;

use kiana_session::agent_definition::AgentDefinition;

pub use roles::PmRole;
pub use workbench_clm::{RequestAttestation, WorkbenchClm};

/// Selects the components for a PM v2 compilation or ablation run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PmV2FeatureGate {
    /// Baseline arm for a caller running an ablation.
    Off,
    /// Default arm. Existing session hardening is available without M1 orchestration.
    #[default]
    M0Only,
    /// Explicitly opt into the two-zone workbench and constrained PM roles.
    M1WorkbenchClm,
    /// Add hybrid Memo recall to the M1 workbench.
    M2aMemo,
    /// Add conformal DecisionGate routing to M2a.
    M2bConformalGate,
    /// Add Sub-PM delegation and parallel merge gates to M2b.
    M2cSubPm,
    /// Add background event filtering and SkillCard evolution to M2c.
    M3AlwaysOnSkillCard,
}

impl PmV2FeatureGate {
    pub fn m0_enabled(self) -> bool {
        self != Self::Off
    }

    pub fn workbench_enabled(self) -> bool {
        self == Self::M1WorkbenchClm || self.memo_enabled()
    }

    pub fn memo_enabled(self) -> bool {
        self == Self::M2aMemo || self.decision_gate_enabled()
    }

    pub fn decision_gate_enabled(self) -> bool {
        self == Self::M2bConformalGate || self.sub_pm_enabled()
    }

    pub fn sub_pm_enabled(self) -> bool {
        self == Self::M2cSubPm || self.always_on_skill_card_enabled()
    }

    pub fn always_on_skill_card_enabled(self) -> bool {
        self == Self::M3AlwaysOnSkillCard
    }

    /// Resolve a role into a definition for the existing agent runtime.
    pub fn role_definition(self, role: PmRole) -> Option<AgentDefinition> {
        let enabled = self.workbench_enabled() && (role != PmRole::SubPm || self.sub_pm_enabled());
        enabled.then(|| role.definition(self.sub_pm_enabled()))
    }
}
