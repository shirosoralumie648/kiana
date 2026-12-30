//! The planner can only describe a Work brief. It cannot supply frames,
//! permissions to grant, commands to run, receipts, or approval decisions.
use super::*;

/// The local dispatch_project tool and the account planner share the same
/// wire type. Local snake_case tool arguments predate the account API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkProposal {
    pub project: String,
    pub objective: String,
    #[serde(alias = "acceptance_criteria")]
    pub acceptance_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    #[serde(default)]
    pub network: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(
        default,
        alias = "candidate_projects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub candidate_projects: Vec<String>,
}

impl WorkProposal {
    pub fn validate(&self) -> Result<(), String> {
        validate_brief(&self.objective, &self.acceptance_criteria)?;
        if !(valid_alias(&self.project)
            || self.project.is_empty() && self.candidate_projects.len() >= 2)
            || self.candidate_projects.len() > 12
            || !self.candidate_projects.iter().all(|name| valid_alias(name))
            || self.device.as_deref().is_some_and(|d| !text_ok(d, 256))
            || self.reason.as_deref().is_some_and(|r| !text_ok(r, 512))
            || self.network && self.access != Some(Access::Execute)
        {
            return Err("Invalid project, device, permission, or planning rationale.".into());
        }
        Ok(())
    }

    // Account plans can require manual confirmation, never schedule a
    // dependency on another job or assert that an event already happened.
    pub(super) fn waits_for_confirmation(&self) -> bool {
        self.after == ["user_confirmation"]
    }

    pub(super) fn validate_account(&self) -> Result<(), Error> {
        self.validate().map_err(|_| Error::Invalid)?;
        if (!self.after.is_empty() && !self.waits_for_confirmation())
            || self.access.is_none()
            || self.reason.is_none()
            || !safe_criteria(&self.acceptance_criteria)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

pub(super) fn safe_criteria(checks: &[String]) -> bool {
    // Project-side commands must be entered by the user, never generated
    // in an ostensibly declarative acceptance check.
    checks
        .iter()
        .all(|s| !s.trim().to_ascii_lowercase().starts_with("tests_passed:"))
}
