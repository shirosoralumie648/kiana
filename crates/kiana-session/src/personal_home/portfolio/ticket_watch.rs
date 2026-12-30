//! Local read-only review entry points for explicitly watched handoffs.
use super::*;

const MAX_HISTORY: usize = 32;
const STALE: &str = "工单或前置验收已变更。请重新核对工作台。";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct TicketAcceptedVersion {
    pub ticket: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TicketUnlockNotice {
    pub id: String,
    pub project: String,
    pub objective: String,
    pub event: String,
    pub prerequisites: Vec<TicketAcceptedVersion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TicketUnlockGroup {
    /// Accepted versions that caused the observed transition.
    pub prerequisites: Vec<TicketAcceptedVersion>,
    pub unlocked: Vec<TicketUnlockNotice>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Watch {
    binding: String,
    waiting: Vec<String>,
    active: Option<String>,
    queued: bool,
    changed: Vec<String>,
    seen: BTreeSet<String>,
}

enum Gate {
    Gone,
    Waiting(Vec<String>),
    Ready(Vec<TicketAcceptedVersion>),
}

fn gate(state: &Portfolio, id: &str, binding: &str) -> Gate {
    let Ok(ticket) = execution::queued(state, binding, id) else {
        return Gate::Gone;
    };
    if ticket.after.is_empty() {
        return Gate::Gone;
    }
    let mut waiting = dependencies::waiting_for(state, ticket);
    let mut versions = Vec::new();
    for prior in state
        .tickets
        .iter()
        .filter(|row| ticket.after.contains(&row.id))
    {
        if waiting.contains(&prior.id) {
            continue;
        }
        let progress = prior.receipt.as_ref().and_then(|r| r.progress.as_ref());
        if prior.site_check.is_some_and(|site| site.observed_change()) {
            waiting.push(prior.id.clone());
            continue;
        }
        match progress {
            Some(p) if state.projects.get(&prior.project) == Some(&prior.binding) => {
                versions.push(TicketAcceptedVersion {
                    ticket: prior.id.clone(),
                    revision: p.revision,
                });
            }
            _ => waiting.push(prior.id.clone()),
        }
    }
    if waiting.is_empty()
        && (dependencies::required_revision(state, ticket).is_err()
            || sources::required(state, ticket).is_err())
    {
        waiting.clone_from(&ticket.after);
    }
    if !waiting.is_empty() {
        waiting.sort();
        Gate::Waiting(waiting)
    } else {
        versions.sort();
        Gate::Ready(versions)
    }
}

fn key(state: &Portfolio, id: &str, binding: &str, versions: &[TicketAcceptedVersion]) -> String {
    let accepted: Vec<_> = versions
        .iter()
        .map(|version| {
            let prior = state
                .tickets
                .iter()
                .find(|row| row.id == version.ticket)
                .expect("gate built the ready versions from these tickets");
            let receipt = prior
                .receipt
                .as_ref()
                .expect("readiness requires a receipt");
            let progress = receipt
                .progress
                .as_ref()
                .expect("readiness requires a version");
            (
                &prior.id,
                &prior.binding,
                &receipt.work_uid,
                &receipt.run_id,
                progress.revision,
                &progress.workspace_revision,
            )
        })
        .collect();
    let payload = serde_json::json!([
        "kiana:ticket-watch:v1",
        state.profile,
        id,
        binding,
        accepted
    ]);
    sha256_hex(kiana_json::stringify_native(&payload).as_bytes())
}

pub(super) fn valid(state: &Portfolio) -> bool {
    let hex = |value: &str| value.len() == 64 && value.bytes().all(|ch| ch.is_ascii_hexdigit());
    state.ticket_watches.len() <= MAX_TICKETS
        && state.ticket_watches.iter().all(|(id, watch)| {
            valid_offer(id)
                && hex(&watch.binding)
                && watch.waiting.len() <= 8
                && watch.changed.len() <= 8
                && watch
                    .waiting
                    .iter()
                    .chain(&watch.changed)
                    .all(|id| valid_offer(id))
                && watch.seen.len() <= MAX_HISTORY
                && watch.seen.iter().all(|key| hex(key))
                && watch
                    .active
                    .as_ref()
                    .is_none_or(|key| watch.seen.contains(key))
                && (!watch.queued || watch.active.is_some())
        })
}

pub(super) fn observe(state: &mut Portfolio) {
    let mut watches = std::mem::take(&mut state.ticket_watches);
    watches.retain(|id, watch| match gate(state, id, &watch.binding) {
        Gate::Gone => false,
        Gate::Waiting(waiting) => {
            watch.waiting = waiting;
            watch.active = None;
            watch.queued = false;
            watch.changed.clear();
            true
        }
        Gate::Ready(versions) => {
            let current = key(state, id, &watch.binding, &versions);
            if watch.active.as_ref() != Some(&current) {
                watch.active = None;
                watch.queued = false;
                watch.changed.clear();
                if !watch.waiting.is_empty()
                    && watch.seen.len() < MAX_HISTORY
                    && watch.seen.insert(current.clone())
                {
                    watch.active = Some(current);
                    watch.queued = true;
                    watch.changed = std::mem::take(&mut watch.waiting);
                }
            }
            watch.waiting.clear();
            true
        }
    });
    state.ticket_watches = watches;
}

pub fn watch_ticket(root: &Path, id: &str, enabled: bool) -> Result<()> {
    update(root, |state| {
        if !enabled {
            if state.ticket_watches.remove(id).is_none() {
                return Err("该工单未被关注。".into());
            }
            return Ok(());
        }
        if state.ticket_watches.contains_key(id) {
            return Ok(());
        }
        let ticket = state.tickets.iter().find(|row| row.id == id).ok_or(STALE)?;
        let binding = ticket.binding.clone();
        let (waiting, seen) = match gate(state, id, &binding) {
            Gate::Gone => return Err("只能关注仍在排队且具有前置条件的工单。".into()),
            Gate::Waiting(waiting) => (waiting, BTreeSet::new()),
            Gate::Ready(versions) => (
                Vec::new(),
                BTreeSet::from([key(state, id, &binding, &versions)]),
            ),
        };
        state.ticket_watches.insert(
            id.into(),
            Watch {
                binding,
                waiting,
                active: None,
                queued: false,
                changed: Vec::new(),
                seen,
            },
        );
        Ok(())
    })
}

fn collect(
    state: &Portfolio,
    project: Option<&str>,
    include: &BTreeSet<String>,
) -> Vec<TicketUnlockGroup> {
    let mut groups: BTreeMap<Vec<TicketAcceptedVersion>, Vec<TicketUnlockNotice>> = BTreeMap::new();
    for ticket in &state.tickets {
        if project.is_some_and(|name| name != ticket.project) {
            continue;
        }
        let Some(watch) = state
            .ticket_watches
            .get(&ticket.id)
            .filter(|w| w.queued || w.active.as_ref().is_some_and(|v| include.contains(v)))
        else {
            continue;
        };
        let (Some(event), Gate::Ready(versions)) =
            (&watch.active, gate(state, &ticket.id, &watch.binding))
        else {
            continue;
        };
        if *event != key(state, &ticket.id, &watch.binding, &versions) {
            continue;
        }
        let accepted_now = versions
            .iter()
            .filter(|v| watch.changed.contains(&v.ticket))
            .cloned()
            .collect();
        groups
            .entry(accepted_now)
            .or_default()
            .push(TicketUnlockNotice {
                id: ticket.id.clone(),
                project: ticket.project.clone(),
                objective: ticket.objective.clone(),
                event: event.clone(),
                prerequisites: versions,
            });
    }
    groups
        .into_iter()
        .map(|(prerequisites, unlocked)| TicketUnlockGroup {
            prerequisites,
            unlocked,
        })
        .collect()
}

/// Claim pending notices only. Opening or polling this view never claims Work.
pub fn poll_ticket_unlocks(root: &Path, project: Option<&str>) -> Result<Vec<TicketUnlockGroup>> {
    refresh_ticket_unlocks(root, project, None, &BTreeSet::new())
}

/// Revalidate the whole visible set against one ledger snapshot. A second
/// read under the writer lock is needed only to claim a new event.
pub(crate) fn refresh_ticket_unlocks(
    root: &Path,
    project: Option<&str>,
    owner: Option<&str>,
    visible: &BTreeSet<String>,
) -> Result<Vec<TicketUnlockGroup>> {
    let check = |state: &Portfolio| {
        if owner.is_some_and(|owner| state.profile != owner) {
            return Err(STALE.to_owned());
        }
        Ok(collect(state, project, visible))
    };
    let snapshot = projection::snapshot(root)?;
    let current = check(&snapshot)?;
    if current
        .iter()
        .flat_map(|group| &group.unlocked)
        .all(|notice| !snapshot.ticket_watches[&notice.id].queued)
    {
        return Ok(current);
    }
    update(root, |state| {
        let groups = check(state)?;
        for notice in groups.iter().flat_map(|group| &group.unlocked) {
            state
                .ticket_watches
                .get_mut(&notice.id)
                .expect("collect only emits notices for watches in this snapshot")
                .queued = false;
        }
        Ok(groups)
    })
}

/// Open the same preview used by a manually selected existing dispatch.
/// No claim key, project-directory permission, or source authorization is inherited.
pub fn review_ticket_unlock(root: &Path, id: &str, event: &str) -> Result<DispatchCard> {
    let state = projection::snapshot(root)?;
    let watch = state.ticket_watches.get(id).ok_or(STALE)?;
    let Gate::Ready(versions) = gate(&state, id, &watch.binding) else {
        return Err(STALE.into());
    };
    if watch.active.as_deref() != Some(event) || event != key(&state, id, &watch.binding, &versions)
    {
        return Err(STALE.into());
    }
    DispatchCard::existing_in(&state, id, None)
}

pub fn ticket_watch_command(root: &Path, args: &[&str]) -> Result<String> {
    match args {
        [verb @ ("watch" | "unwatch"), id] => {
            watch_ticket(root, id, *verb == "watch")?;
            Ok(format!(
                "{}工单 {id}。",
                if *verb == "watch" {
                    "已关注"
                } else {
                    "已取消关注"
                }
            ))
        }
        ["watches"] => {
            let state = projection::snapshot(root)?;
            let mut rows = vec!["关注的工单".to_owned()];
            for ticket in &state.tickets {
                let Some(watch) = state.ticket_watches.get(&ticket.id) else {
                    continue;
                };
                let label = match gate(&state, &ticket.id, &watch.binding) {
                    Gate::Gone => continue,
                    Gate::Waiting(ids) => format!("等待前置验收 {}", ids.join("、")),
                    Gate::Ready(versions) => format!(
                        "可复核 · {}",
                        versions
                            .iter()
                            .map(|v| format!("{} 第 {} 版", v.ticket, v.revision))
                            .collect::<Vec<_>>()
                            .join("、")
                    ),
                };
                rows.push(format!(
                    "{} · {} · {} · {}",
                    ticket.id, ticket.project, label, ticket.objective
                ));
            }
            Ok(rows.join("\n"))
        }
        _ => Err("用法：/work watch <工单编号> | /work unwatch <工单编号> | /work watches".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, id: &str, revision: Option<u64>) {
        update(root, |state| {
            let row = state.tickets.iter_mut().find(|row| row.id == id).unwrap();
            let Some(revision) = revision else {
                // The real site report can invalidate the current checkout basis
                // while preserving an Accepted handoff and its activity history.
                row.site_check = Some(serde_json::from_value(serde_json::json!({
                    "observedAtMs": 1, "status": "changed",
                })).unwrap());
                return Ok(());
            };
            row.state = State::Accepted;
            row.site_check = None;
            row.receipt = Some(serde_json::from_value(serde_json::json!({
                "workId": 1, "workUid": "source-work", "runId": "run-source",
                "lifecycle": "accepted", "evidence": 0, "phase": null,
                "progress": {"revision": revision, "workspaceRevision": "git:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "milestones": null, "escalated": false,
                    "workerStatus": "success", "checks": null, "workerTokens": null, "toolCalls": null}
            })).unwrap());
            Ok(())
        }).unwrap();
    }

    fn fixture(root: &Path) -> (String, String, String, String) {
        for alias in ["upstream", "desk", "others"] {
            let project = root.join(alias);
            fs::create_dir(&project).unwrap();
            link(root, &project, alias).unwrap();
        }
        let checks = || vec!["Review the local receipt".to_owned()];
        let left = enqueue(root, "upstream", "Sales data", checks()).unwrap();
        let right = enqueue(root, "upstream", "Refund list", checks()).unwrap();
        let deps = || vec![left.clone(), right.clone()];
        let first = enqueue_after(root, "desk", "Monthly figures", checks(), deps()).unwrap();
        let second = enqueue_after(root, "desk", "Monthly appendix", checks(), deps()).unwrap();
        (left, right, first, second)
    }

    #[test]
    fn groups_last_acceptance_and_rechecks_stale_links_without_claiming() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (left, right, first, second) = fixture(root);
        ticket_watch_command(root, &["watch", &first]).unwrap();
        ticket_watch_command(root, &["watch", &second]).unwrap();
        assert!(
            ticket_watch_command(root, &["watches"])
                .unwrap()
                .contains("等待前置验收")
        );
        put(root, &left, Some(1));
        assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
        put(root, &right, Some(3));
        assert!(
            poll_ticket_unlocks(root, Some("others"))
                .unwrap()
                .is_empty()
        );
        let groups = poll_ticket_unlocks(root, Some("desk")).unwrap();
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.unlocked.len(), 2);
        assert_eq!(
            group.prerequisites,
            [TicketAcceptedVersion {
                ticket: right,
                revision: 3
            }]
        );
        let notice = group.unlocked.iter().find(|row| row.id == first).unwrap();
        assert_eq!(notice.prerequisites.len(), 2);
        let visible = BTreeSet::from([notice.event.clone()]);
        let owner = projection::snapshot(root).unwrap().profile;
        assert!(refresh_ticket_unlocks(root, None, Some("other-profile"), &visible).is_err());
        let current = refresh_ticket_unlocks(root, None, Some(&owner), &visible).unwrap();
        assert_eq!(current[0].unlocked, [notice.clone()]);
        let repeated = refresh_ticket_unlocks(root, None, Some(&owner), &visible).unwrap();
        assert_eq!(repeated[0].unlocked, [notice.clone()]);
        let watched = ticket_watch_command(root, &["watches"]).unwrap();
        assert!(watched.contains("第 3 版") && watched.contains("第 1 版"));
        assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
        let preview = review_ticket_unlock(root, &first, &notice.event).unwrap();
        assert_eq!(preview.sources(), ["upstream"]);
        for row in &projection::snapshot(root).unwrap().tickets[2..] {
            assert_eq!(row.state, State::Queued);
            assert!(row.reserved_run_id.is_none());
        }
        put(root, &left, None);
        assert!(
            refresh_ticket_unlocks(root, None, Some(&owner), &visible)
                .unwrap()
                .is_empty()
        );
        // A successful empty revalidation withdraws the old entry. Supplying
        // the retained event again cannot make the stale event visible.
        assert!(
            refresh_ticket_unlocks(root, None, Some(&owner), &visible)
                .unwrap()
                .is_empty()
        );
        assert!(review_ticket_unlock(root, &first, &notice.event).is_err());
        put(root, &left, Some(1));
        assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
        put(root, &left, None);
        put(root, &left, Some(4));
        let next = poll_ticket_unlocks(root, None).unwrap();
        assert_eq!(
            next[0].prerequisites,
            [TicketAcceptedVersion {
                ticket: left,
                revision: 4
            }]
        );
        let update = next[0].unlocked.iter().find(|row| row.id == first).unwrap();
        assert_ne!(update.event, notice.event);
        assert!(review_ticket_unlock(root, &first, &notice.event).is_err());
        review_ticket_unlock(root, &first, &update.event).unwrap();
        cancel(root, &first).unwrap();
        assert!(review_ticket_unlock(root, &first, &update.event).is_err());
    }

    #[test]
    fn watching_stock_ready_rows_is_quiet_and_unwatch_withdraws_pending_events() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (left, right, first, second) = fixture(root);
        put(root, &left, Some(1));
        put(root, &right, Some(1));
        watch_ticket(root, &first, true).unwrap();
        assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
        put(root, &right, None);
        watch_ticket(root, &second, true).unwrap();
        put(root, &right, Some(2));
        ticket_watch_command(root, &["unwatch", &second]).unwrap();
        let groups = poll_ticket_unlocks(root, None).unwrap();
        assert_eq!(groups[0].unlocked.len(), 1);
        assert_eq!(groups[0].unlocked[0].id, first);
        assert!(poll_ticket_unlocks(root, None).unwrap().is_empty());
    }
}
