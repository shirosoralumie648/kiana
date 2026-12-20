//! Local validation for portfolio handoffs. A peer cannot provide paths,
//! tool definitions, shell flags, a review key or a wider permission mode.
use super::{
    MeshCapability, MeshClientError, MeshLocalCeiling, MeshOperation, MeshTaskAccess,
    MeshTaskDispatch,
};
use kiana_protocol::mesh_sync::relay::work::WorkDispatch;
use std::path::Path;

impl MeshLocalCeiling {
    /// Validate the device, lifetime and the local, registered root before
    /// admitting a ticket. A write requires the executor owner's explicit
    /// opt-in. Individual tool decisions remain with the project broker.
    pub fn admit_work(
        &self,
        task: &MeshTaskDispatch,
        device_id: &str,
        now: u64,
        registered: &Path,
    ) -> Result<(WorkDispatch, MeshTaskAccess), MeshClientError> {
        use MeshClientError::{InvalidTask, PathOutsideCeiling, PermissionDenied};
        task.validate_wire_integers()?;
        if task.ephemeral
            || task.device_id != device_id
            || task.expires_at <= now
            || task.expires_at > now.saturating_add(7 * 86_400_000)
            || task.task_id.is_empty()
            || task.task_id.len() > 128
            || task.task_id.chars().any(char::is_control)
            || !task.required_capabilities.contains(&task.capability)
            || task.required_capabilities.len() > 4
            || task
                .required_capabilities
                .iter()
                .enumerate()
                .any(|(i, c)| task.required_capabilities[..i].contains(c))
        {
            return Err(InvalidTask);
        }
        let input = serde_json::Value::Object(self.plaintext(task)?.clone());
        let work: WorkDispatch = serde_json::from_value(input).map_err(|_| InvalidTask)?;
        if work.project.is_empty()
            || work.project.len() > 96
            || work.project.contains(['/', '\\', ':'])
            || matches!(work.project.as_str(), "." | "..")
            || work.project.chars().any(char::is_control)
            || work.objective.trim().is_empty()
            || work.acceptance_criteria.is_empty()
        {
            return Err(InvalidTask);
        }
        let write = task.operation == MeshOperation::Write;
        let execute = task
            .required_capabilities
            .iter()
            .any(|c| *c != MeshCapability::Filesystem);
        if !self.allow_read
            || (write && (!self.allow_write || self.require_step_up_for_writes))
            || (execute && (!self.allow_execute || !write))
            || (work.network && (!self.allow_network || !execute))
            || (!execute
                && work
                    .acceptance_criteria
                    .iter()
                    .any(|s| s.trim().to_ascii_lowercase().starts_with("tests_passed:")))
        {
            return Err(PermissionDenied);
        }
        let canonical =
            super::policy::resolve_path(Some(registered), &self.allowed_workspace_roots, false)?;
        if !canonical.is_dir() || canonical != registered {
            return Err(PathOutsideCeiling);
        }
        let network = work.network;
        Ok((
            work,
            MeshTaskAccess {
                write,
                execute,
                network,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn read_only_default_cannot_be_widened_by_the_frame() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().canonicalize().unwrap();
        let mut task=MeshTaskDispatch{
            task_id:"ticket".into(),device_id:"device".into(),expires_at:5000,
            capability:MeshCapability::Filesystem,required_capabilities:vec![MeshCapability::Filesystem],
            ephemeral:false,operation:MeshOperation::Read,summary:"review".into(),envelope:None,
            payload:json!({"project":"site","objective":"inspect","acceptanceCriteria":["file:README exists"]}).as_object().cloned(),
        };
        let ceiling = MeshLocalCeiling {
            allowed_workspace_roots: vec![site.clone()],
            ..Default::default()
        };
        let admit = |t: &MeshTaskDispatch| ceiling.admit_work(t, "device", 1, &site);
        assert!(!admit(&task).unwrap().1.write);
        assert!(ceiling.admit_work(&task, "device", 5000, &site).is_err());
        assert!(ceiling.admit_work(&task, "wrong", 1, &site).is_err());
        assert!(
            ceiling
                .admit_work(&task, "device", 1, site.parent().unwrap())
                .is_err()
        );
        task.ephemeral = true;
        assert!(admit(&task).is_err());
        task.ephemeral = false;
        task.operation = MeshOperation::Write;
        assert!(admit(&task).is_err());
        task.operation = MeshOperation::Read;
        task.payload
            .as_mut()
            .unwrap()
            .insert("path".into(), json!("../"));
        assert!(admit(&task).is_err());
        task.payload.as_mut().unwrap().remove("path");
        task.required_capabilities.push(MeshCapability::Shell);
        assert!(admit(&task).is_err());
        task.operation = MeshOperation::Write;
        let writable = MeshLocalCeiling {
            allow_write: true,
            allow_execute: true,
            require_step_up_for_writes: false,
            ..ceiling
        };
        assert!(
            writable
                .admit_work(&task, "device", 1, &site)
                .unwrap()
                .1
                .execute
        );
        task.payload
            .as_mut()
            .unwrap()
            .insert("network".into(), true.into());
        assert!(writable.admit_work(&task, "device", 1, &site).is_err());
    }
}
