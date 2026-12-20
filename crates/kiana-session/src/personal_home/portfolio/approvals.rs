//! Local discovery for one running handoff's approval-only daemon. The
//! journal remains authoritative. Reopening a desk enumerates running
//! tickets, never pathnames or hostnames supplied by a client or the model.
use super::*;
use crate::{agent_session::AgentSession, approval_broker::ApprovalRecord};

mod editor;
pub use editor::EditorOwner;

const VERSION: u8 = 1;
const MAX_ENDPOINT_BYTES: u64 = 4096;

#[derive(Clone)]
enum Filter {
    Desk,
    Project { cwd: PathBuf },
    Ticket(String),
}

/// A desk can review its pending tickets. A project terminal only sees the
/// checkout to which it is currently bound. A mesh runner sees one ticket.
#[derive(Clone)]
pub struct ApprovalInbox {
    root: PathBuf,
    filter: Filter,
}

/// Private per-run rendezvous. Never serialize this into event, model,
/// browser or mesh payloads. The network address is always 127.0.0.1.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalEndpoint {
    version: u8,
    profile: String,
    pub ticket: String,
    pub project: String,
    pub run_id: String,
    pub work_id: i64,
    work_uid: String,
    pub port: u16,
    token: String,
}

impl ApprovalEndpoint {
    pub fn token(&self) -> &str {
        &self.token
    }

    fn matches(&self, state: &Portfolio, row: &Ticket) -> bool {
        self.version == VERSION
            && self.profile == state.profile
            && row.id == self.ticket
            && self.project == row.project
            && row.reserved_run_id.as_deref() == Some(&self.run_id)
            && row.receipt.as_ref().is_some_and(|receipt| {
                self.work_id == receipt.work_id && self.work_uid == receipt.work_uid
            })
            && self.port != 0
            && self.token.len() == 64
            && self.token.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

fn running(state: &Portfolio, ticket: &Ticket) -> bool {
    ticket.state == State::Running
        && !ticket.outdated
        && valid_offer(&ticket.id)
        && state.projects.get(&ticket.project) == Some(&ticket.binding)
}

fn locator(root: &Path, ticket: &str) -> PathBuf {
    directory(root)
        .join("approvals")
        .join(format!("{ticket}.json"))
}

fn read_endpoint(path: &Path) -> Option<ApprovalEndpoint> {
    check_directory(path.parent()?).ok()?;
    serde_json::from_slice(&private_bytes(path, MAX_ENDPOINT_BYTES).ok()?).ok()
}

impl ApprovalInbox {
    /// Only an actual Personal PM or project Work journal can opt into
    /// sibling discovery. An ordinary Agent must supply its own checkout.
    pub fn for_session(session: &AgentSession) -> Option<Self> {
        session.with_session_manager_mut(|manager| {
            if let Some(root) = desk_root(manager) {
                return Some(Self {
                    root,
                    filter: Filter::Desk,
                });
            }
            let root = session_root(manager)?;
            Some(Self::for_project(root, Path::new(manager.get_cwd())))
        })
    }

    pub fn for_project(root: PathBuf, cwd: &Path) -> Self {
        Self {
            root,
            filter: Filter::Project {
                cwd: cwd.to_owned(),
            },
        }
    }

    pub fn for_ticket(root: PathBuf, ticket: String) -> Self {
        Self {
            root,
            filter: Filter::Ticket(ticket),
        }
    }

    /// List capabilities for live reservations only. A stale registration
    /// from a crash cannot grant authority on a later Run or recycled path.
    pub fn endpoints(&self) -> Vec<ApprovalEndpoint> {
        let mut endpoints = self.ticket_endpoints();
        if let Filter::Project { cwd } = &self.filter
            && let Some(editor) = editor::live(&self.root, cwd)
        {
            endpoints.push(editor);
        }
        endpoints
    }

    fn ticket_endpoints(&self) -> Vec<ApprovalEndpoint> {
        let folder = directory(&self.root).join("approvals");
        if check_directory(&folder).is_err()
            || !fs::read_dir(&folder).is_ok_and(|mut files| files.next().is_some())
        {
            return vec![];
        }
        let Ok(state) = projection::snapshot(&self.root) else {
            return vec![];
        };
        let target = match &self.filter {
            Filter::Project { cwd } => match binding(cwd) {
                Ok(key) => Some(key),
                Err(_) => return vec![],
            },
            _ => None,
        };
        state
            .tickets
            .iter()
            .filter_map(|ticket| {
                if !running(&state, ticket)
                    || target.as_ref().is_some_and(|key| key != &ticket.binding)
                    || matches!(&self.filter, Filter::Ticket(id) if id != &ticket.id)
                {
                    return None;
                }
                let endpoint = read_endpoint(&locator(&self.root, &ticket.id))?;
                endpoint.matches(&state, ticket).then_some(endpoint)
            })
            .collect()
    }
}

/// Owned only by the running receiver. Every publication and decision
/// rechecks the project identity, Work UID and pre-reserved Run together.
pub struct TicketOwner {
    root: PathBuf,
    cwd: PathBuf,
    ticket: String,
}

impl TicketOwner {
    pub fn open(session: &AgentSession, id: &str) -> Result<Self> {
        if !valid_offer(id) {
            return Err("无效的派工编号。".into());
        }
        let root = session
            .with_session_manager_mut(|manager| session_root(manager))
            .ok_or("接单需要原项目的持久会话。")?;
        Ok(Self {
            root,
            cwd: PathBuf::from(session.session_cwd()),
            ticket: id.to_owned(),
        })
    }

    pub fn ticket(&self) -> &str {
        &self.ticket
    }

    pub fn check(&self, request: &ApprovalRecord) -> Result<String> {
        let state = projection::snapshot(&self.root)?;
        let target = binding(&self.cwd)?;
        state
            .tickets
            .iter()
            .find(|row| {
                row.id == self.ticket
                    && running(&state, row)
                    && row.binding == target
                    && row.reserved_run_id.as_deref() == Some(&request.run_id)
                    && row.receipt.as_ref().is_some_and(|receipt| {
                        request.work_id == receipt.work_id
                            && request.work_uid.as_ref() == Some(&receipt.work_uid)
                    })
            })
            .map(|row| row.project.clone())
            .ok_or_else(|| "工单或 Run 已改变。".to_owned())
    }

    pub fn publish(
        &self,
        request: &ApprovalRecord,
        port: u16,
        token: &str,
    ) -> Result<Registration> {
        let project = self.check(request)?;
        let path = locator(&self.root, &self.ticket);
        let profile = load(&self.root)
            .map_err(error)?
            .ok_or("本机身份不可用。")?
            .profile_id;
        let endpoint = ApprovalEndpoint {
            version: VERSION,
            profile,
            ticket: self.ticket.clone(),
            project,
            run_id: request.run_id.clone(),
            work_id: request.work_id,
            work_uid: request.work_uid.clone().ok_or("缺少 Work UID。")?,
            port,
            token: token.to_owned(),
        };
        private_directory(path.parent().expect("approval directory")).map_err(error)?;
        write_atomic(
            &path,
            &private_json(&endpoint).map_err(error)?,
            AtomicWriteMode::Private,
        )
        .map_err(error)?;
        Ok(Registration {
            _lock: None,
            path,
            token: token.to_owned(),
        })
    }
}

/// Unpublish a completed Run without touching a successor's registration.
pub struct Registration {
    _lock: Option<File>,
    path: PathBuf,
    token: String,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if read_endpoint(&self.path).is_some_and(|record| record.token == self.token) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
