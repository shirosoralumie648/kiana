//! A user asks the receiving host to compare a checkout with prior verdicts.
//! This observation has no authority over acceptance, claims or execution.
//! Only the time and comparison survive, never the current Git hash or files.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Match {
    Same,
    Changed,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SiteCheck {
    observed_at_ms: u64,
    status: Match,
}

impl SiteCheck {
    pub(super) fn observed_change(&self) -> bool {
        self.status == Match::Changed
    }

    pub(super) fn inconclusive(&self) -> bool {
        self.status == Match::Unknown
    }

    pub(super) fn valid(&self, t: &Ticket) -> bool {
        t.state == State::Accepted
            && self.observed_at_ms > 0
            && self.observed_at_ms <= i64::MAX as u64
            && (self.status == Match::Unknown || dependencies::exact_revision(t).is_some())
    }

    pub fn summary(&self) -> String {
        let when = chrono::DateTime::from_timestamp_millis(self.observed_at_ms as i64)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%F %T %:z")
                    .to_string()
            })
            .unwrap_or_else(|| "时间未知".to_owned());
        let status = match self.status {
            Match::Same => "版本一致",
            Match::Changed => "版本已变化",
            Match::Unknown => "无法确认版本",
        };
        format!("上次现场核对 · {when} · {status}")
    }
}

// Discard old comparisons as soon as this local queue admits a writer, or
// the underlying assignment becomes obsolete. External edits are observable
// only on a later user-initiated comparison.
pub(super) fn invalidate(state: &mut Portfolio) {
    let running: BTreeSet<_> = state
        .tickets
        .iter()
        .filter(|t| t.state == State::Running)
        .map(|t| t.binding.clone())
        .collect();
    for t in &mut state.tickets {
        if t.outdated || running.contains(&t.binding) {
            t.site_check = None;
        }
    }
}

const STALE: &str = "项目登记、工作或验收记录有变化，请在原项目空闲时重新核对。";

fn eligible(t: &Ticket, link: &ProjectLink) -> bool {
    !t.outdated && t.state == State::Accepted && t.project == link.alias && t.binding == link.target
}

// Compare the exact project snapshot on either side of the Git read. A
// second observer or a short-lived Run must not be overwritten by a late read.
fn basis(state: &Portfolio, link: &ProjectLink, cwd: &Path) -> Result<Vec<String>> {
    if link.profile != state.profile
        || state.projects.get(&link.alias) != Some(&link.target)
        || binding(cwd)? != link.target
        || state
            .tickets
            .iter()
            .any(|t| t.state == State::Running && t.binding == link.target)
    {
        return Err(STALE.into());
    }
    if !state.tickets.iter().any(|t| eligible(t, link)) {
        return Err("该项目尚无适用的验收记录。".into());
    }
    Ok(state
        .tickets
        .iter()
        .filter(|t| t.project == link.alias && !t.outdated)
        .map(|t| dependencies::review_key(state, t))
        .collect())
}

/// Project-local summary. The CLI exposes the same comparison to scripts.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteReport {
    project: String,
    observed_at_ms: u64,
    results: Vec<ReportItem>,
}

#[derive(Serialize)]
struct ReportItem {
    id: String,
    status: Match,
}

impl SiteReport {
    pub fn summary(&self) -> String {
        let mut lines = vec![format!(
            "{} · 对比本次 Git 版本与原验收记录，未重新运行检查。",
            self.project
        )];
        for row in &self.results {
            let check = SiteCheck {
                observed_at_ms: self.observed_at_ms,
                status: row.status,
            };
            lines.push(format!("{} · {}", row.id, check.summary()));
        }
        lines.join("\n")
    }
}

/// Compare approved results for exactly the directory selected by the local
/// operator. The portfolio lock never covers Git or a model invocation.
pub async fn report_site(root: &Path, cwd: &Path, link: &ProjectLink) -> Result<SiteReport> {
    let current = basis(&projection::snapshot(root)?, link, cwd)?;
    let observed_at_ms = timestamp();
    let revision = crate::receipt::git_workspace_revision(cwd).await;
    update(root, |state| {
        if basis(state, link, cwd)? != current {
            return Err(STALE.into());
        }
        let mut results = Vec::new();
        for ticket in state.tickets.iter_mut().filter(|t| eligible(t, link)) {
            let status = match (dependencies::exact_revision(ticket), revision.as_deref()) {
                (Some(previous), Some(now)) if previous == now => Match::Same,
                (Some(_), Some(_)) => Match::Changed,
                _ => Match::Unknown,
            };
            ticket.site_check = Some(SiteCheck {
                observed_at_ms,
                status,
            });
            results.push(ReportItem {
                id: ticket.id.clone(),
                status,
            });
        }
        Ok(SiteReport {
            project: link.alias.clone(),
            observed_at_ms,
            results,
        })
    })
}
