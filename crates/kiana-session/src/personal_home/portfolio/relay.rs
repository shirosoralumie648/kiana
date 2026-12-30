//! A device ticket carries the owner's ceiling in the reviewed contract.
//! Retrying locally or answering a planner question must not drop that ceiling.
use super::*;
use crate::agent_session::AgentSession;
use kiana_policy::PermissionMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceScope {
    pub write: bool,
    pub execute: bool,
    pub network: bool,
}

impl DeviceScope {
    pub(super) fn valid(self) -> bool {
        (!self.network || self.execute) && (!self.execute || self.write)
    }

    pub(super) fn apply(self, session: &AgentSession, cwd: &Path) -> Result<()> {
        let mode = session.permission_mode();
        if matches!(mode, None | Some(PermissionMode::BypassPermissions))
            || (self.write && mode == Some(PermissionMode::ReadOnly))
        {
            return Err("设备派工需要启用与任务匹配的本机权限策略。".into());
        }
        if self.execute {
            let sandbox = session.sandbox_resolution();
            if !sandbox.manager.is_available()
                || !sandbox.manager.sandbox_type().is_sandboxed()
                || !sandbox.policy.requires_sandbox()
                || (!self.network && sandbox.policy.network_access())
                || sandbox
                    .policy
                    .writable_roots()
                    .iter()
                    .any(|p| !p.starts_with(cwd))
            {
                return Err("当前项目的沙箱范围或网络策略无法满足设备派工限制。".into());
            }
        }
        let path = cwd.canonicalize().map_err(error)?;
        session.confine_tools_to_root(path);
        Ok(())
    }

    pub(super) fn tools(self) -> Vec<String> {
        let mut tools = vec!["read", "ls", "find", "grep"];
        if self.write {
            tools.extend(["write", "edit"]);
        }
        if self.execute {
            tools.push("bash");
        }
        tools.into_iter().map(str::to_owned).collect()
    }
}

/// Record a device handoff using the same alias binding, charter, duplicate
/// history and queue limits as a reviewed offer. Only the local mesh
/// admission layer constructs the scope and stable offer ID.
pub fn enqueue_relay(
    root: &Path,
    alias: &str,
    objective: &str,
    checks: Vec<String>,
    offer: &str,
    scope: DeviceScope,
) -> Result<String> {
    if !scope.valid() {
        return Err("Invalid device policy.".into());
    }
    queue_request(
        root,
        Request {
            delivery: None,
            alias,
            objective,
            checks,
            incoming: Some(offer),
            after: Vec::new(),
            view: None,
            team: None,
            device: Some(scope),
            origin: Vec::new(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_scope_is_persistent_and_deduplicated() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "docs").unwrap();
        let offer = create_session_id();
        let read = DeviceScope {
            write: false,
            execute: false,
            network: false,
        };
        let enqueue = |scope| {
            enqueue_relay(
                root,
                "docs",
                "verify",
                vec!["file:A exists".into()],
                &offer,
                scope,
            )
        };
        assert!(
            enqueue(DeviceScope {
                execute: true,
                ..read
            })
            .is_err()
        );
        assert_eq!(enqueue(read).unwrap(), offer);
        let state = projection::snapshot(root).unwrap();
        let ticket = &state.tickets[0];
        assert_eq!(ticket.device, Some(read));
        assert_eq!(read.tools(), ["read", "ls", "find", "grep"]);
        let mut changed = ticket.clone();
        changed.device = Some(DeviceScope {
            write: true,
            ..read
        });
        assert_ne!(
            dependencies::review_key(&state, ticket),
            dependencies::review_key(&state, &changed)
        );
        cancel(root, &offer).unwrap();
        assert!(enqueue(read).is_err());
    }
}
