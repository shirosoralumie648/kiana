//! Checks relay task payloads, permissions, and target paths against local policy.

use std::{
    fs, io,
    path::{Component, Path, PathBuf, Prefix},
};

use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION, commands::SessionPrompt, envelope::Request,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::rpc_types::RpcCommand;

use super::{
    MeshAdmission, MeshCapability, MeshClientError, MeshControlRequest, MeshLocalCeiling,
    MeshOperation, MeshTaskAccess, MeshTaskDispatch,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TaskPayload {
    path: Option<PathBuf>,
    #[serde(default, alias = "prompt")]
    message: Option<String>,
    command_summary: Option<String>,
    text: Option<String>,
    #[serde(default)]
    network: bool,
}

pub(super) struct AdmittedTask {
    pub(super) path: PathBuf,
    pub(super) text: String,
    pub(super) access: MeshTaskAccess,
    pub(super) admission: MeshAdmission,
}

impl MeshLocalCeiling {
    /// Validate a plaintext request. Encrypted content must first be authenticated by the host.
    pub fn validate_task_request(
        &self,
        task: &MeshTaskDispatch,
    ) -> Result<MeshAdmission, MeshClientError> {
        Ok(self.admit(task, self.plaintext(task)?)?.admission)
    }

    pub(super) fn plaintext<'a>(
        &self,
        task: &'a MeshTaskDispatch,
    ) -> Result<&'a Map<String, Value>, MeshClientError> {
        match (&task.payload, &task.envelope) {
            (Some(payload), None) if !self.require_e2ee => Ok(payload),
            (Some(_), None) => Err(MeshClientError::E2eeRequired),
            (None, Some(_)) => Err(MeshClientError::E2eeAuthenticationRequired),
            _ => Err(MeshClientError::InvalidTask),
        }
    }

    pub(super) fn admit(
        &self,
        task: &MeshTaskDispatch,
        payload: &Map<String, Value>,
    ) -> Result<AdmittedTask, MeshClientError> {
        task.validate_wire_integers()?;
        if !task.required_capabilities.contains(&task.capability) {
            return Err(MeshClientError::InvalidTask);
        }
        let write = task.operation == MeshOperation::Write;
        let execute = task
            .required_capabilities
            .iter()
            .any(|item| *item != MeshCapability::Filesystem);
        if !write && (execute || payload.len() != 1 || !payload.contains_key("path")) {
            return Err(MeshClientError::InvalidTask);
        }
        let payload: TaskPayload = serde_json::from_value(Value::Object(payload.clone()))?;
        if !self.allow_read
            || (write && !self.allow_write)
            || (execute && !self.allow_execute)
            || (payload.network && !self.allow_network)
        {
            return Err(MeshClientError::PermissionDenied);
        }
        let path = resolve_path(
            payload.path.as_deref(),
            &self.allowed_workspace_roots,
            write,
        )?;
        let text = if write {
            match (payload.message, payload.command_summary, payload.text) {
                (Some(text), None, None) | (None, Some(text), None) if !text.trim().is_empty() => {
                    text
                }
                (None, None, Some(content)) if payload.path.is_some() && !execute => {
                    let literal = kiana_json::js_object::stringify(&Value::String(content));
                    format!(
                        "Write the following literal UTF-8 content to the workspace file at {path:?}: {literal}"
                    )
                }
                _ => return Err(MeshClientError::InvalidTask),
            }
        } else {
            format!(
                "Read the workspace file at {:?} and return its contents.",
                path
            )
        };
        let admission = if execute
            || payload.network
            || (write && (self.require_step_up_for_writes || task.ephemeral))
        {
            MeshAdmission::StepUpRequired
        } else {
            MeshAdmission::Allowed
        };
        Ok(AdmittedTask {
            path,
            text,
            access: MeshTaskAccess {
                write,
                execute,
                network: payload.network,
            },
            admission,
        })
    }
}

pub(super) fn resolve_path(
    path: Option<&Path>,
    roots: &[PathBuf],
    allow_missing: bool,
) -> Result<PathBuf, MeshClientError> {
    use MeshClientError::{InvalidPath, PathOutsideCeiling};

    let path = match path {
        Some(path) if !local_path(path) || path.as_os_str().is_empty() => return Err(InvalidPath),
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => roots
            .first()
            .filter(|_| roots.len() == 1)
            .ok_or(PathOutsideCeiling)?
            .join(path),
        None => roots
            .first()
            .filter(|_| roots.len() == 1)
            .ok_or(PathOutsideCeiling)?
            .clone(),
    };

    // Begin at a trusted root and inspect each untrusted component before following it.
    let mut result = Err(PathOutsideCeiling);
    for root in roots
        .iter()
        .filter(|root| root.is_absolute() && local_path(root))
    {
        let Ok(suffix) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(root) = fs::canonicalize(root) else {
            continue;
        };
        if local_path(&root) && root.is_dir() {
            result = canonical_target(&root, suffix, allow_missing);
            if result.is_ok() {
                return result;
            }
        }
    }
    result
}

fn canonical_target(
    root: &Path,
    suffix: &Path,
    allow_missing: bool,
) -> Result<PathBuf, MeshClientError> {
    use MeshClientError::{InvalidPath, PathOutsideCeiling};

    let mut suffix = suffix.to_path_buf();
    for _ in 0..=40 {
        let mut current = root.to_path_buf();
        let mut parts = suffix.components();
        let mut redirected = None;
        while let Some(part) = parts.next() {
            let next = current.join(part);
            match fs::symlink_metadata(&next) {
                Ok(metadata) if is_link(&metadata) => {
                    let link = fs::read_link(&next).map_err(|_| InvalidPath)?;
                    let target = current.join(link);
                    if !local_path(&target) {
                        return Err(PathOutsideCeiling);
                    }
                    let remaining = target.strip_prefix(root).map_err(|_| PathOutsideCeiling)?;
                    redirected = Some(remaining.join(parts.as_path()));
                    break;
                }
                Ok(_) => current = next,
                Err(error) if allow_missing && error.kind() == io::ErrorKind::NotFound => {
                    let remaining = parts.as_path();
                    return if remaining.as_os_str().is_empty() {
                        Ok(next)
                    } else {
                        Ok(next.join(remaining))
                    };
                }
                Err(_) => return Err(InvalidPath),
            }
        }
        match redirected {
            Some(target) => suffix = target,
            None => return Ok(current),
        }
    }
    Err(InvalidPath)
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn local_path(path: &Path) -> bool {
    !path.as_os_str().as_encoded_bytes().contains(&0)
        && (!path.has_root() || path.is_absolute())
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Prefix(prefix) => {
                path.is_absolute()
                    && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            }
            Component::Normal(name) if cfg!(windows) => {
                let bytes = name.as_encoded_bytes();
                !bytes.iter().any(|byte| matches!(byte, b':' | b'/' | b'\\'))
                    && !bytes.ends_with(b".")
                    && !bytes.ends_with(b" ")
            }
            _ => true,
        })
}

impl MeshControlRequest {
    /// Project the admitted prompt into a WP21 session selected by the local host.
    /// The host must enforce the admitted path and permissions on actual I/O and use a
    /// session sandboxed to the same scope, including for read-only requests.
    pub fn to_v3_request(
        &self,
        session_id: String,
        expected_focus_epoch: u64,
    ) -> Result<Request, MeshClientError> {
        let RpcCommand::Prompt {
            message,
            id: Some(id),
            ..
        } = &self.command
        else {
            return Err(MeshClientError::InvalidTask);
        };
        let prompt = SessionPrompt {
            session_id: Some(session_id),
            expected_scope: None,
            text: message.clone(),
            attachments: Vec::new(),
            expected_focus_epoch,
            idempotency_key: id.clone(),
        };
        Ok(Request {
            v: TRANSPORT_VERSION,
            id: id.clone(),
            method: "session.prompt".into(),
            params: serde_json::to_value(prompt)?
                .as_object()
                .cloned()
                .ok_or(MeshClientError::InvalidTask)?,
        })
    }
}
