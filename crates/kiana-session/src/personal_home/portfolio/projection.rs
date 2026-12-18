//! The desk receives a bounded, data-only view. Only the local user may see
//! complete briefs for review. Paths and project transcripts never enter it.

use super::*;
use serde_json::{Value, json};

impl Ticket {
    // Keep the ledger decision distinct from the worker's leaf checks.
    // Recompute from the ticket so a stale derived label is never persisted.
    fn delivery(&self) -> String {
        use crate::subagent::SubagentStopReason as Stop;
        if self.outdated {
            return "先前约定已失效，不能确认当前交付".into();
        }
        let receipt = self.receipt.as_ref();
        let verdict = match self.state {
            State::Queued => "待接单，尚未验收",
            State::Running => "执行中，尚未验收",
            State::NeedsReview if receipt.is_some_and(|r| r.lifecycle == "rejected") => {
                "未通过验收，需核对"
            }
            State::NeedsReview => "待核对，尚未确认验收",
            State::Failed => "派工失败，未交付",
            State::Accepted => "该次版本已通过验收",
            State::Cancelled => "已取消，未交付",
        };
        let reason = receipt
            .and_then(|r| r.progress.as_ref())
            .and_then(|p| p.stop_reason);
        match reason {
            None => verdict.to_owned(),
            Some(stop) => {
                let why = match stop {
                    Stop::TokenCapped => "达到 token 上限",
                    Stop::TurnCapped => "达到轮数上限",
                    Stop::CostCapped => "达到费用上限",
                    Stop::TimeCapped => "达到时间上限",
                    Stop::LoopCapped => "重复调用工具",
                    Stop::ModelLengthCapped => "模型输出被截断",
                    Stop::PermissionDenied => "权限不足",
                    Stop::Error => "工具或模型出错",
                };
                format!("{verdict} · 执行停止原因为{why}")
            }
        }
    }
}

pub(super) fn snapshot(root: &Path) -> Result<Portfolio> {
    let owner = load(root)
        .map_err(error)?
        .ok_or("Open your Personal PM first.")?;
    read(root, &owner.profile_id)
}

/// Evaluate one channel page against a single local portfolio revision.
/// Only the typed receipt summary can be shared back to the account.
pub(crate) struct OfferBook(Portfolio);

impl OfferBook {
    pub fn load(root: &Path) -> Result<Self> {
        snapshot(root).map(Self)
    }

    pub fn received(&self, id: &str) -> bool {
        self.0
            .consumed_offers
            .as_ref()
            .is_some_and(|ids| ids.contains(id))
    }

    pub fn target(&self, project: &str) -> Option<DeskView> {
        if !self.0.projects.contains_key(project) {
            return None;
        }
        let scope = scope(&self.0, project).filter(|s| s.selector == project)?;
        Some(DeskView {
            scope: Some(scope),
            facts: false,
            topic: None,
            review: false,
        })
    }

    pub fn status(&self, id: &str) -> Option<Value> {
        let row = self.0.tickets.iter().find(|t| t.id == id)?;
        let receipt = row.receipt.as_ref();
        let progress = receipt.and_then(|r| r.progress.as_ref());
        Some(json!({
            "handoff":id, "project":row.project, "state":row.state, "outdated":row.outdated,
            "phase":receipt.and_then(|r| r.phase), "evidence":receipt.map(|r| r.evidence),
            "revision":progress.map(|p| p.revision), "checks":progress.and_then(|p| p.checks),
        }))
    }
}

fn priority(ticket: &Ticket) -> (u8, std::cmp::Reverse<u64>) {
    (
        match ticket.state {
            State::NeedsReview | State::Failed => 0,
            State::Queued => 1,
            State::Running => 2,
            _ => 3,
        },
        std::cmp::Reverse(ticket.updated_at_ms),
    )
}

/// Render a host-authored next step for the operator, independent of the
/// model's prose. Never suggest a bare take when another checkout is needed.
fn take_hint(state: &Portfolio, ticket: &Ticket) -> Option<String> {
    if ticket.state != State::Queued
        || ticket.outdated
        || !dependencies::waiting_for(state, ticket).is_empty()
    {
        return None;
    }
    let sources = sources::aliases(state, ticket);
    let command = format!("kiana work take {}", ticket.id);
    Some(if sources.is_empty() {
        format!("核对后在登记的项目目录运行 {command}")
    } else {
        format!(
            "接单前核对上游 {}。运行 {command} 时为每个上游追加 --source-dir 并指定登记目录。",
            sources.join("、")
        )
    })
}

/// The full local audit includes retired directories. An explicit selector
/// only resolves a current binding. Never fall back to a portfolio-wide view
/// on a miss, a partial name or a collision between an alias and a ticket ID.
fn local_rows<'a>(
    state: &'a Portfolio,
    only: Option<&str>,
) -> Result<(Vec<&'a str>, Vec<&'a Ticket>)> {
    let Some(key) = only else {
        return Ok((
            state.projects.keys().map(String::as_str).collect(),
            state.tickets.iter().collect(),
        ));
    };
    const MISSING: &str = "未找到当前登记项目的委托。请使用完整项目别名或派工编号。";
    if !valid_alias(key) {
        return Err(MISSING.into());
    }
    let (names, tickets) = select(state, key);
    if names != [key] {
        return Err(MISSING.into());
    }
    let project = if let Some((name, _)) = state.projects.get_key_value(key) {
        if state.tickets.iter().any(|t| t.id == key) {
            return Err("该别名与派工编号冲突。请查看完整工作台清单。".into());
        }
        name.as_str()
    } else {
        tickets.first().ok_or(MISSING)?.project.as_str()
    };
    Ok((vec![project], tickets))
}

pub fn inspect(root: &Path) -> Result<Value> {
    inspect_filtered(root, None)
}

/// Retain the complete dependency graph while computing readiness. Only
/// selected projects, charters and tickets are returned to the local user.
pub fn inspect_filtered(root: &Path, only: Option<&str>) -> Result<Value> {
    let mut state = snapshot(root)?;
    state.tickets.sort_by_key(priority);
    let (projects, rows) = local_rows(&state, only)?;
    let charters: BTreeMap<_, _> = state
        .charters
        .iter()
        .filter(|(name, _)| projects.contains(&name.as_str()))
        .collect();
    let tickets = rows
        .into_iter()
        .map(|t| {
            json!({
                "id": t.id,
                "project": t.project,
                "state": t.state,
                "delivery": t.delivery(),
                "takeHint": take_hint(&state, t),
                "charter": t.charter,
                "outdated": t.outdated,
                "after": t.after,
                "sourceProjects": sources::aliases(&state, t),
                "waitingFor": dependencies::waiting_for(&state, t),
                "objective": t.objective,
                "acceptanceCriteria": t.acceptance_criteria,
                "createdAtMs": t.created_at_ms,
                "updatedAtMs": t.updated_at_ms,
                "siteCheck": t.site_check, "assignment": t.assignment,
                "receipt": t.receipt,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"projects":projects, "charters":charters, "tickets":tickets}))
}

pub(crate) fn desk_root(manager: &SessionManager) -> Option<PathBuf> {
    let root = session_root(manager)?;
    let desk = root.join("personal-workspace");
    check_directory(&desk).ok()?;
    (desk.canonicalize().ok()? == Path::new(manager.get_cwd())).then_some(root)
}

// Alias matching is exact and case-sensitive, just like dispatch. In
// particular, "api" must never match "api-v2". An explicit ticket wins
// over an alias and a recycled alias never imports its predecessor's jobs.
fn select<'a, 'b>(state: &'b Portfolio, query: &'a str) -> (Vec<&'a str>, Vec<&'b Ticket>) {
    let mut projects = Vec::new();
    let mut ids = Vec::new();
    for token in query.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_')) {
        if token.len() == 36
            && uuid::Uuid::parse_str(token).is_ok()
            && (!state.projects.contains_key(token) || state.tickets.iter().any(|t| t.id == token))
        {
            if !ids.contains(&token) {
                ids.push(token);
            }
        } else if state.projects.contains_key(token) && !projects.contains(&token) {
            projects.push(token);
        }
    }
    let mut tickets: Vec<_> = state
        .tickets
        .iter()
        .filter(|t| {
            state.projects.get(&t.project) == Some(&t.binding)
                && if ids.is_empty() {
                    projects.is_empty() || projects.contains(&t.project.as_str())
                } else {
                    ids.contains(&t.id.as_str())
                }
        })
        .collect();
    tickets.sort_by_key(|t| priority(t));
    if !ids.is_empty() {
        tickets.sort_by_key(|t| ids.iter().position(|id| *id == t.id));
        return (ids, tickets);
    }
    // Comparing two projects should still show both when the first project
    // alone has more open tickets than the entire inbox.
    if projects.len() > 1 {
        let mut seen = std::collections::HashSet::new();
        let mut first = Vec::new();
        for t in &tickets {
            if seen.insert(t.project.as_str()) {
                first.push(t.id.clone());
            }
        }
        tickets.sort_by_key(|t| {
            if first.contains(&t.id) {
                projects
                    .iter()
                    .position(|p| *p == t.project)
                    .unwrap_or(usize::MAX)
            } else {
                usize::MAX
            }
        });
    }
    (projects, tickets)
}

/// A comparison, an individual project and an exact handoff have separate
/// histories. Reusing an alias for another directory changes the identity.
/// The default overview also changes when the linked portfolio changes.
#[derive(Clone)]
pub(crate) struct DeskScope {
    pub key: String,
    pub selector: String,
}

#[derive(Clone)]
pub(crate) struct DeskView {
    pub scope: Option<DeskScope>,
    pub facts: bool,
    pub topic: Option<DeskTopic>,
    pub review: bool,
}

impl DeskView {
    /// Explicit review mode keeps the project selection and its receipts.
    /// Apply the same restriction to the request, the call and the queue.
    pub fn read_only(&self) -> bool {
        self.review
            || match self.topic {
                Some(DeskTopic::ReadOnly(_) | DeskTopic::Personal { .. }) => true,
                Some(DeskTopic::Device(_)) => false,
                None => self
                    .scope
                    .as_ref()
                    .is_none_or(|scope| self.facts && scope.selector.is_empty()),
            }
    }
}

#[derive(Clone)]
pub(crate) enum DeskTopic {
    Device(String),
    ReadOnly(String),
    Personal { key: String, attachment: String },
}

pub(crate) fn desk_scope(root: &Path, query: &str) -> Option<DeskScope> {
    scope(&snapshot(root).ok()?, query)
}

fn scope(state: &Portfolio, query: &str) -> Option<DeskScope> {
    let (mut selected, tickets) = select(state, query);
    let selector = selected.join(" ");
    selected.sort_unstable();
    let mut parts = Vec::new();
    for token in &selected {
        if let Some(ticket) = tickets.iter().find(|ticket| ticket.id == *token) {
            parts.push(("ticket", *token, &ticket.binding));
        } else {
            parts.push(("project", *token, state.projects.get(*token)?));
        }
    }
    if selected.is_empty() {
        parts.extend(
            state
                .projects
                .iter()
                .map(|(k, v)| ("overview", k.as_str(), v)),
        );
    }
    let versions = state
        .charters
        .iter()
        .filter(|(project, _)| {
            selected.is_empty()
                || selected.contains(&project.as_str())
                || tickets.iter().any(|t| t.project == **project)
        })
        .map(|(alias, c)| (alias, &c.stamp))
        .collect::<Vec<_>>();
    let value = if versions.is_empty() {
        json!(["desk:1", state.profile, parts])
    } else {
        json!(["desk:2", state.profile, parts, versions])
    };
    Some(DeskScope {
        key: sha256_hex(kiana_json::stringify_native(&value).as_bytes()),
        selector,
    })
}

/// Revalidate the selection under the same lock that will commit the brief.
/// A delayed tool call must not dispatch against a different project charter.
pub(super) fn check_dispatch(state: &Portfolio, view: &DeskView, alias: &str) -> Result<()> {
    if view.read_only() {
        return Err("This desk review is read-only. No dispatch.".into());
    }
    let selected = view
        .scope
        .as_ref()
        .filter(|expected| {
            scope(state, &expected.selector).is_some_and(|now| now.key == expected.key)
        })
        .ok_or("Confirm the project or its current charter before dispatch.")?;
    let (names, tickets) = select(state, &selected.selector);
    if names.is_empty() && view.facts
        || !names.is_empty()
            && !names.contains(&alias)
            && !tickets.iter().any(|t| t.project == alias)
    {
        return Err("Name the intended project explicitly before dispatch.".into());
    }
    Ok(())
}

pub(crate) fn desk_attachment(
    manager: &SessionManager,
    limit: usize,
    view: Option<&DeskView>,
) -> Option<String> {
    let root = desk_root(manager)?;
    if let Some(
        DeskTopic::Device(scope)
        | DeskTopic::ReadOnly(scope)
        | DeskTopic::Personal {
            attachment: scope, ..
        },
    ) = view.and_then(|v| v.topic.as_ref())
    {
        return Some(scope.clone());
    }
    let Ok(state) = snapshot(&root) else {
        return Some("<pm-portfolio unavailable=\"true\"/>".to_owned());
    };
    // Reload receipt data, but do not silently change the selected project
    // while an in-flight request is being retried or using a tool.
    let selector = match view {
        Some(DeskView {
            scope: Some(expected),
            ..
        }) if scope(&state, &expected.selector).is_some_and(|now| now.key == expected.key) => {
            &expected.selector
        }
        Some(_) => return Some("<pm-portfolio omitted=\"confirm_scope\"/>".to_owned()),
        None => "",
    };
    let (selected, tickets) = select(&state, selector);
    if view.is_some_and(|v| v.facts) && selected.is_empty() {
        return Some("<pm-portfolio source=\"user_data\" omitted=\"personal_topic\"/>".to_owned());
    }
    let mut rows = Vec::new();
    for ticket in tickets.iter().take(limit) {
        let mut row = json!({
            "id": ticket.id,
            "project": ticket.project,
            "state": ticket.state,
            "delivery": ticket.delivery(),
            "outdated":ticket.outdated,
            "charterRevision":ticket.charter.as_ref().map(|v| v.revision),
            "waitingFor": dependencies::waiting_for(&state, ticket),
            "objective": ticket.objective.chars().take(128).collect::<String>(),
            "receipt": ticket.receipt,
        });
        if let Some(check) = ticket.site_check {
            row["siteCheck"] = json!(check);
        }
        rows.push(row);
    }
    // An explicit project or handoff need not advertise the rest of the
    // user's project names or count unrelated work as missing evidence.
    let relevant = |alias: &str| {
        selected.contains(&alias) || tickets.iter().any(|ticket| ticket.project == alias)
    };
    let linked: Vec<_> = state
        .projects
        .keys()
        .filter(|alias| selected.is_empty() || relevant(alias))
        .collect();
    let total = if selected.is_empty() {
        state.tickets.len()
    } else {
        tickets.len()
    };
    // Only an explicit project or ticket lookup needs the ongoing goals.
    let charters = state
        .charters
        .iter()
        .filter(|(alias, charter)| {
            charter.goal.is_some() && !selected.is_empty() && relevant(alias)
        })
        .take(limit.min(4))
        .map(|(alias, charter)| {
            json!({
                "project":alias, "revision":charter.stamp.revision, "goal":charter.goal,
                "constraints":charter.constraints.len(), "exclusions":charter.must_not.len(),
            })
        })
        .collect::<Vec<_>>();
    let has_site_check = rows.iter().any(|row| row.get("siteCheck").is_some());
    let mut body = json!({
        "charters":charters,
        "linkedProjects": linked,
        "total": total,
        "selected": selected,
        "matching": tickets.len(),
        "omitted": total.saturating_sub(rows.len()),
        "handoffs": rows,
    });
    if !tickets.is_empty() {
        body["deliveryMeaning"] = json!(
            "Use delivery as the verdict. Only accepted confirms the recorded version. Passing checks or file creation alone never confirms delivery. Report failures and stop reasons. Objectives are requests, not evidence. file_json_valid checks syntax only. Only file_json_exact checks the expected JSON literal."
        );
    }
    if has_site_check {
        body["siteCheckMeaning"] = json!(
            "Compare the accepted version with the checkout at observedAtMs only. Report changed or unknown. No new tests ran. Never claim the checkout still matches."
        );
    }
    let safe = kiana_json::stringify_native(&body)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Some(format!(
        "<pm-portfolio source=\"user_data\">{safe}</pm-portfolio>"
    ))
}

pub(crate) fn desk_summary(root: &Path, only: Option<&str>) -> Result<String> {
    let mut state = snapshot(root)?;
    state.tickets.sort_by_key(priority);
    let (projects, tickets) = local_rows(&state, only)?;
    let mut lines = vec!["跨项目工作台".to_string()];
    if projects.is_empty() {
        lines.push("在项目目录运行 kiana work link <项目别名> 即可接收派工。".to_string());
    } else {
        lines.push(format!("已登记项目  {}", projects.join(" · ")));
        if tickets.is_empty() {
            lines.push("尚无委托。".into());
        }
    }
    for ticket in tickets {
        let status = ticket.delivery();
        let objective: String = ticket
            .objective
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect();
        lines.push(format!(
            "{} · {} · {status} · {objective}",
            ticket.id, ticket.project
        ));
        if ticket.outdated {
            lines.push("  项目或上游约定已变更，原回执只代表当时的版本。".into());
        }
        if let Some(check) = ticket.site_check {
            lines.push(format!("  {}", check.summary()));
        }
        if let Some(receipt) = &ticket.receipt {
            lines.push(format!(
                "  Work {} · {} · 证据 {} 条",
                receipt.work_id, receipt.lifecycle, receipt.evidence
            ));
            if let Some(progress) = &receipt.progress {
                if let Some(version) = &progress.workspace_revision {
                    lines.push(format!("  候选版本 {version}"));
                }
                let phase = receipt.phase.map_or_else(
                    || "直接委派".into(),
                    |n| {
                        format!(
                            "阶段 {n} · 里程碑 {}",
                            progress.milestones.unwrap_or_default()
                        )
                    },
                );
                if progress.escalated && ticket.state == State::NeedsReview && !ticket.outdated {
                    lines.push(format!(
                        "  在项目 PM 首页查看问题  :work decision {}",
                        ticket.id
                    ));
                }
                let status = if progress.escalated {
                    progress.blocker.unwrap_or_default().label()
                } else {
                    progress.worker_status.as_deref().unwrap_or("尚无执行记录")
                };
                if let Some(tokens) = progress.lead_tokens {
                    lines.push(format!("  规划用量 {tokens} token"));
                }
                lines.push(format!(
                    "  {phase} · {status} · 检查 {} · 账本版本 {}",
                    progress.checks.map_or("暂无", |c| c.as_str()),
                    progress.revision
                ));
                for (index, row) in progress.check_results.iter().enumerate() {
                    lines.push(row.summary(index + 1));
                }
            }
        } else if ticket.state == State::Queued && !ticket.outdated {
            if let Some(hint) = take_hint(&state, ticket) {
                lines.push(format!("  {hint}"));
            } else {
                let waiting = dependencies::waiting_for(&state, ticket);
                lines.push(format!("  等待前置验收 {}", waiting.join(" · ")));
            }
        }
    }
    Ok(lines.join("\n"))
}

pub(crate) fn overview(root: &Path) -> Result<Value> {
    let mut state = snapshot(root)?;
    let identity = load(root)
        .map_err(error)?
        .filter(|p| p.profile_id == state.profile)
        .ok_or("工作台档案已更换。")?;
    state.tickets.sort_by_key(priority);
    let rows = state.tickets.iter()
        .filter(|t| state.projects.get(&t.project) == Some(&t.binding))
        .map(|ticket| json!({
            "id": ticket.id, "project": ticket.project, "state": ticket.state,
            "delivery": ticket.delivery(),
            "takeHint": take_hint(&state, ticket),
            "objective": ticket.objective, "receipt": ticket.receipt,
            "charterRevision": ticket.charter.as_ref().map(|c| c.revision), "outdated": ticket.outdated,
            "siteCheck":ticket.site_check, "assignment":ticket.assignment,
            "updatedAtMs": ticket.updated_at_ms, "waitingFor": dependencies::waiting_for(&state, ticket),
            "sourceProjects": sources::aliases(&state, ticket),
            "checks": ticket.acceptance_criteria,
        })).collect::<Vec<_>>();
    Ok(json!({
        "projects":state.projects.keys().collect::<Vec<_>>(),
        "preferences":identity.preferences, "charters":state.charters, "tickets":rows
    }))
}
