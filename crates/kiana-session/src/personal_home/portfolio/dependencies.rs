//! Dependencies order reviewed briefs, without granting permission, importing
//! any upstream text, or implying that an artifact is present downstream.

use super::*;

// On disk every edge points backwards in insertion order. Checking the
// prefix during deserialization also rejects cycles, dangling and self edges.
pub(super) fn valid_after(after: &[String], exists: impl Fn(&str) -> bool) -> bool {
    after.len() <= 8
        && after.windows(2).all(|pair| pair[0] < pair[1])
        && after.iter().all(|id| exists(id))
}

pub(super) fn waiting_for(state: &Portfolio, ticket: &Ticket) -> Vec<String> {
    ticket
        .after
        .iter()
        .filter(|id| {
            !state
                .tickets
                .iter()
                .any(|t| t.id == **id && t.state == State::Accepted && !t.outdated)
        })
        .cloned()
        .collect()
}

pub(super) fn exact_revision(ticket: &Ticket) -> Option<&str> {
    ticket
        .receipt
        .as_ref()?
        .progress
        .as_ref()?
        .workspace_revision
        .as_deref()
        .filter(|value| !value.ends_with("+dirty"))
}

/// Direct predecessors from this same checkout bind a candidate version.
/// Other projects are checked separately in `sources`.
pub(super) fn required_revision<'a>(
    state: &'a Portfolio,
    ticket: &Ticket,
) -> Result<Option<&'a str>> {
    let mut required = None;
    for prior in state
        .tickets
        .iter()
        .filter(|t| t.binding == ticket.binding && ticket.after.contains(&t.id))
    {
        let revision = exact_revision(prior).ok_or(
            "An accepted predecessor has no exact checkout version. Review its original Work.",
        )?;
        if required.is_some_and(|value| value != revision) {
            return Err("Predecessors require different versions of this checkout. Review the integration order.".into());
        }
        required = Some(revision);
    }
    Ok(required)
}

/// A per-launch directory selection. Its opaque identity pins the original
/// directory and local profile even if the alias is later registered again.
#[derive(PartialEq, Eq)]
pub struct ProjectLink {
    pub alias: String,
    pub(super) target: String,
    pub(super) profile: String,
}

pub fn project_link(root: &Path, cwd: &Path) -> Result<ProjectLink> {
    let state = projection::snapshot(root)?;
    let target = binding(cwd)?;
    let alias = state
        .projects
        .into_iter()
        .find_map(|(name, value)| (value == target).then_some(name))
        .ok_or("Choose a directory already registered with kiana work link.")?;
    Ok(ProjectLink {
        alias,
        target,
        profile: state.profile,
    })
}

/// The worker compares this digest again under the claim lock. Only the
/// immutable brief and its policy are pinned. A predecessor may finish in
/// between the preview and its follower's wave.
pub(super) fn review_key(state: &Portfolio, ticket: &Ticket) -> String {
    let data = serde_json::json!([
        "kiana:handoff-review:v1",
        state.profile,
        ticket,
        state.charters.get(&ticket.project)
    ]);
    sha256_hex(kiana_json::stringify_native(&data).as_bytes())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchStep {
    pub review_key: String,
    pub project: String,
    /// Direct external sources only. This does not authorize any paths.
    pub source_projects: Vec<String>,
    /// One-based execution wave. Only an accepted predecessor unblocks a claim.
    pub wave: usize,
    /// Positions in the caller's list. Do not proceed after an ambiguous exit,
    /// even if some other claimant has meanwhile completed the same ticket.
    pub predecessors: Vec<usize>,
}

/// Separate package directories inside a single worktree still share the
/// index and HEAD. Locate that boundary without running anything at preflight.
/// A linked worktree uses a .git file instead of a directory.
fn checkout(path: &Path) -> Result<Option<PathBuf>> {
    for directory in path.ancestors() {
        match directory.join(".git").symlink_metadata() {
            Ok(_) => return Ok(Some(directory.to_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Cannot check the project's worktree boundary.".into()),
        }
    }
    Ok(None)
}

/// Review all jobs against one snapshot. This never claims work. Project
/// processes always revalidate each dependency under the portfolio lock.
pub fn review_batch(root: &Path, jobs: &[(&str, &Path)]) -> Result<Vec<BatchStep>> {
    if !(1..=4).contains(&jobs.len()) {
        return Err("Choose one to four handoffs.".into());
    }
    let state = projection::snapshot(root)?;
    let mut targets = Vec::new();
    let mut paths = Vec::new();
    let mut checkouts = Vec::new();
    for (i, &(id, cwd)) in jobs.iter().enumerate() {
        if jobs[..i].iter().any(|(prev, _)| *prev == id) {
            return Err("Choose each handoff only once.".into());
        }
        let path = cwd.canonicalize().map_err(error)?;
        let target = binding(&path)?;
        execution::queued(&state, &target, id)?;
        checkouts.push(checkout(&path)?);
        paths.push(path);
        targets.push(target);
    }
    // Process in append order. Every unmet prerequisite must be explicitly
    // selected by the user. This also works for jobs supplied in reverse order.
    let mut waves = vec![0usize; jobs.len()];
    let mut ancestors = vec![Vec::new(); jobs.len()];
    let mut ordered = Vec::new();
    for ticket in &state.tickets {
        let Some(i) = jobs.iter().position(|(id, _)| *id == ticket.id) else {
            continue;
        };
        let mut predecessors = Vec::new();
        let mut wave = 1;
        let mut parents = Vec::new();
        for pending in waiting_for(&state, ticket) {
            let previous = jobs
                .iter()
                .position(|(id, _)| *id == pending)
                .ok_or_else(|| {
                    format!("Awaiting accepted handoff {pending}. Review work portfolio.")
                })?;
            predecessors.push(previous);
            wave = wave.max(waves[previous] + 1);
            parents.extend_from_slice(&ancestors[previous]);
            parents.push(previous);
        }
        for (j, other) in paths.iter().enumerate() {
            if waves[j] == 0 {
                continue;
            }
            if paths[i] == *other && parents.contains(&j) {
                continue;
            }
            if targets[i] == targets[j]
                || paths[i].starts_with(other)
                || other.starts_with(&paths[i])
                || checkouts[i].is_some() && checkouts[i] == checkouts[j]
            {
                return Err("Use separate worktrees or explicitly ordered handoffs in the same project directory.".into());
            }
        }
        waves[i] = wave;
        ancestors[i] = parents;
        ordered.push((
            i,
            BatchStep {
                review_key: review_key(&state, ticket),
                project: ticket.project.clone(),
                source_projects: sources::aliases(&state, ticket),
                wave,
                predecessors,
            },
        ));
    }
    ordered.sort_by_key(|(i, _)| *i);
    for (_, step) in &ordered {
        if ordered.iter().any(|(_, other)| {
            other.wave == step.wave && step.source_projects.contains(&other.project)
        }) {
            return Err("A job in the same wave could change an upstream project. Order the handoffs explicitly.".into());
        }
    }
    Ok(ordered.into_iter().map(|(_, step)| step).collect())
}
