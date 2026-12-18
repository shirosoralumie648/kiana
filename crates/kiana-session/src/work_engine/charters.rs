//! Session-scoped validation, storage, and selection of role charters.

use std::fs;
use std::io;
use std::path::PathBuf;

use kiana_session_core::session_manager::SessionEntry;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::fleet::FleetError;
use crate::role_charter::RoleCharter;
use crate::subagent::result::sha256_hex;
use crate::work_pm_v2::host_authority::validate_host_charter;

use super::{WorkEngine, WorkEngineError, storage};

const ACTIVE_CHARTER: &str = "kiana.work.active_charter";

/// Validated role charter and its estimated prompt token cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkCharter {
    pub charter: RoleCharter,
    pub estimated_tokens: u64,
}

impl WorkEngine {
    /// Checks the charter against current session authority and the role registry.
    pub fn validate_charter(&self, charter: RoleCharter) -> Result<WorkCharter, WorkEngineError> {
        validate_id(&charter.charter_id)?;
        let role = self
            .role_registry()
            .get(&charter.base_template)
            .ok_or_else(|| FleetError::UnknownRole(charter.base_template.clone()))?;
        let validated = validate_host_charter(&charter, &role, &self.authority())?;
        Ok(WorkCharter {
            charter,
            estimated_tokens: validated.estimated_tokens(),
        })
    }

    /// Lists the identifiers of saved role charters.
    pub fn charter_ids(&self) -> Result<Vec<String>, WorkEngineError> {
        let directory = self.charter_directory()?;
        let mut ids = Vec::new();
        for name in storage::list(&directory, ".json")? {
            let stored: WorkCharter = storage::load(&directory.join(format!("{name}.json")))?;
            if charter_key(&stored.charter.charter_id) == name {
                ids.push(stored.charter.charter_id);
            }
        }
        ids.sort_unstable();
        Ok(ids)
    }

    /// Loads a saved charter by identifier.
    pub fn charter(&self, id: &str) -> Result<WorkCharter, WorkEngineError> {
        validate_id(id)?;
        let path = self
            .charter_directory()?
            .join(format!("{}.json", charter_key(id)));
        let charter = match storage::load::<WorkCharter>(&path) {
            Ok(charter) if charter.charter.charter_id == id => charter,
            Ok(_) => {
                return Err(WorkEngineError::State(
                    "Stored charter ID disagrees with the record key.".into(),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(WorkEngineError::NotFound(format!(
                    "Unknown role charter {id:?}."
                )));
            }
            Err(error) => return Err(error.into()),
        };
        Ok(charter)
    }

    /// Validates and saves a charter under a key derived from its identifier.
    pub fn set_charter(&self, charter: RoleCharter) -> Result<WorkCharter, WorkEngineError> {
        self.ensure_execution()?;
        let view = self.validate_charter(charter)?;
        let id = &view.charter.charter_id;
        let directory = self.charter_directory()?;
        fs::create_dir_all(&directory)?;
        let _lease = storage::try_lease(&directory.join("edit.lease"))?;
        match self.charter(id) {
            Ok(previous)
                if previous.charter.issued_by != view.charter.issued_by
                    || previous.charter.base_template != view.charter.base_template =>
            {
                return Err(WorkEngineError::Refused(
                    "An issued charter must retain its issuer and base template.".into(),
                ));
            }
            Ok(_) | Err(WorkEngineError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
        storage::save(&directory.join(format!("{}.json", charter_key(id))), &view)?;
        Ok(view)
    }

    /// Loads the charter selected for this session, if one is set.
    pub fn active_charter(&self) -> Result<Option<WorkCharter>, WorkEngineError> {
        let branch = self.session.session_manager().get_branch(None);
        let id = branch.iter().rev().find_map(|entry| {
            let SessionEntry::Custom(entry) = entry else {
                return None;
            };
            if entry.custom_type != ACTIVE_CHARTER {
                return None;
            }
            entry.data.as_ref()?.get("charterId")?.as_str()
        });
        id.map(|id| self.charter(id)).transpose()
    }

    /// Select a saved charter by its ID or an unambiguous base role.
    pub fn set_active_charter(
        &self,
        role_or_charter_id: &str,
    ) -> Result<WorkCharter, WorkEngineError> {
        self.ensure_execution()?;
        let session_id = self.session.session_id();
        let charter = match self.charter(role_or_charter_id) {
            Ok(charter) => charter,
            Err(WorkEngineError::NotFound(_)) => self.charter_for_role(role_or_charter_id)?,
            Err(error) => return Err(error),
        };
        let charter = self.validate_charter(charter.charter)?;
        self.session
            .append_work_control(
                &session_id,
                ACTIVE_CHARTER,
                json!({"charterId": charter.charter.charter_id}),
            )
            .map_err(WorkEngineError::State)?;
        Ok(charter)
    }

    pub(super) fn charter_for_role(&self, role: &str) -> Result<WorkCharter, WorkEngineError> {
        let mut matching = None;
        for id in self.charter_ids()? {
            let charter = self.charter(&id)?;
            if charter.charter.base_template == role && matching.replace(charter).is_some() {
                return Err(WorkEngineError::Invalid(format!(
                    "Multiple charters use role {role:?}. Select a charter by ID."
                )));
            }
        }
        if let Some(charter) = matching {
            return Ok(charter);
        }
        let registered = self.role_registry().get(role).ok_or_else(|| {
            WorkEngineError::NotFound(format!("Unknown role or charter {role:?}."))
        })?;
        let (domain_expertise, mission) = if role == "verifier" {
            (String::new(), String::new())
        } else {
            (
                registered.id.clone(),
                "Execute the user-approved assignment within this role's authority.".into(),
            )
        };
        self.set_charter(RoleCharter {
            charter_id: format!("default:{role}"),
            issued_by: self.authority().issuer,
            base_template: registered.id,
            domain_expertise,
            mission,
            project_standards: Vec::new(),
            watch_outs: Vec::new(),
            frozen_interfaces: Vec::new(),
            deliverable_and_checks: Default::default(),
            overrides: Default::default(),
        })
    }

    fn charter_directory(&self) -> io::Result<PathBuf> {
        Ok(self.storage()?.join("charters"))
    }
}

fn validate_id(id: &str) -> Result<(), WorkEngineError> {
    if id.len() > 400
        || !id.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
    {
        return Err(WorkEngineError::Invalid("Invalid role charter ID.".into()));
    }
    Ok(())
}

fn charter_key(id: &str) -> String {
    sha256_hex(id.as_bytes())
}
