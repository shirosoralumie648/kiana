//! Verify direct predecessors in other projects at the receiving boundary.
//! Only the operator supplies paths. No path, diff or file body becomes part
//! of the portfolio, the planner's instructions or an acceptance receipt.
use super::*;

pub const UPSTREAM_REVIEW: &str = "请核对直接上游的项目、验收版本和运行状态。跨项目接单或答复时用 --source-dir <已登记的上游目录> 指定原工作区。";

fn external<'a>(state: &'a Portfolio, ticket: &'a Ticket) -> impl Iterator<Item = &'a Ticket> {
    state
        .tickets
        .iter()
        .filter(move |prior| ticket.after.contains(&prior.id) && ticket.binding != prior.binding)
}

pub(super) fn aliases(state: &Portfolio, ticket: &Ticket) -> Vec<String> {
    external(state, ticket)
        .map(|prior| prior.project.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Needed by the host to select only the registered locations relevant to
/// an answer. The actual claim always derives its own prerequisites again.
pub fn source_projects(root: &Path, id: &str) -> Result<Vec<String>> {
    let state = projection::snapshot(root)?;
    let ticket = state
        .tickets
        .iter()
        .find(|t| t.id == id)
        .ok_or(UPSTREAM_REVIEW)?;
    Ok(aliases(&state, ticket))
}

// Keyed by the registration identity, never by a path from model output.
type Versions = BTreeMap<String, String>;

pub(super) fn required(state: &Portfolio, ticket: &Ticket) -> Result<Versions> {
    let mut versions = Versions::new();
    for prior in external(state, ticket) {
        if prior.state != State::Accepted
            || prior.outdated
            || state.projects.get(&prior.project) != Some(&prior.binding)
        {
            return Err(UPSTREAM_REVIEW.into());
        }
        let version = dependencies::exact_revision(prior).ok_or(UPSTREAM_REVIEW)?;
        if versions
            .insert(prior.binding.clone(), version.into())
            .is_some_and(|old| old != version)
        {
            return Err(UPSTREAM_REVIEW.into());
        }
    }
    // An in-flight assignment can still change its own checkout. Likewise
    // don't admit a writer while another local claim uses this project.
    if state
        .tickets
        .iter()
        .filter(|t| t.state == State::Running)
        .any(|active| {
            versions.contains_key(&active.binding)
                || external(state, active).any(|prior| prior.binding == ticket.binding)
        })
    {
        return Err(UPSTREAM_REVIEW.into());
    }
    Ok(versions)
}

pub(super) struct Verified {
    expected: Versions,
    directories: Vec<(PathBuf, String)>,
}

impl Verified {
    /// Hash the user-selected checkouts outside the write lock. Only visit
    /// a location after matching its actual path and directory identity.
    pub(super) async fn observe(root: &Path, ticket: &Ticket, dirs: &[PathBuf]) -> Result<Self> {
        let state = projection::snapshot(root)?;
        let expected = required(&state, ticket)?;
        if dirs.len() != expected.len() {
            return Err(UPSTREAM_REVIEW.into());
        }
        let mut directories = Vec::new();
        let mut remaining = expected.clone();
        for dir in dirs {
            let path = dir.canonicalize().map_err(|_| UPSTREAM_REVIEW)?;
            let key = binding(&path).map_err(|_| UPSTREAM_REVIEW)?;
            let revision = remaining.remove(&key).ok_or(UPSTREAM_REVIEW)?;
            if crate::receipt::git_workspace_revision(&path).await.as_ref() != Some(&revision) {
                return Err(UPSTREAM_REVIEW.into());
            }
            directories.push((path, key));
        }
        Ok(Self {
            expected,
            directories,
        })
    }

    /// Check again under the same lock that promotes the ticket to Running.
    pub(super) fn confirm(&self, state: &Portfolio, ticket: &Ticket) -> Result<()> {
        if required(state, ticket)? != self.expected
            || self
                .directories
                .iter()
                .any(|(path, key)| binding(path).as_ref() != Ok(key))
        {
            return Err(UPSTREAM_REVIEW.into());
        }
        Ok(())
    }
}
