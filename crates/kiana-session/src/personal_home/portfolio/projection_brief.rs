//! Private report layout. Never use this full text for the model attachment.
use super::*;

pub(crate) fn desk_summary(root: &Path, only: Option<&str>, english: bool) -> Result<String> {
    Ok(local_brief(root, only, false, english)?.0)
}

/// An interactive report can offer presentation preferences after a real
/// project ticket was shown. Browsing an empty desk never counts as a report.
pub(crate) fn local_brief(
    root: &Path,
    only: Option<&str>,
    interactive: bool,
    english: bool,
) -> Result<(String, Option<String>)> {
    let mut state = snapshot(root)?;
    state.tickets.sort_by_key(priority);
    let (projects, tickets) = local_rows(&state, only)?;
    let owner = (interactive && !tickets.is_empty()).then(|| state.profile.clone());
    let style = if interactive {
        load(root)
            .map_err(error)?
            .filter(|p| p.profile_id == state.profile)
            .ok_or("工作台档案已更换。")?
            .preferences
            .report
    } else {
        ReportStyle::Balanced
    };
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
        let status = ticket.delivery(&state);
        let objective: String = ticket
            .objective
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(match style {
                ReportStyle::Brief => 60,
                ReportStyle::Balanced => 160,
                ReportStyle::Detailed => usize::MAX,
            })
            .collect();
        lines.push(format!(
            "{} · {} · {status} · {objective}",
            ticket.id, ticket.project
        ));
        if style == ReportStyle::Detailed {
            if !ticket.after.is_empty() {
                lines.push(format!("  前置工单 {}", ticket.after.join(" · ")));
            }
            for requirement in &ticket.acceptance_criteria {
                lines.push(format!("  验收要求 {requirement}"));
            }
        }
        let outstanding = coverage::outstanding(&state, ticket);
        if outstanding > 0 {
            lines.push(format!(
                "  仍有 {outstanding} 项要求未验证，请查看要求与检查。"
            ));
        }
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
                if style != ReportStyle::Brief
                    && let Some(tokens) = progress.lead_tokens
                {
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
            queued_lines(&mut lines, &state, ticket, english);
        }
    }
    Ok((lines.join("\n"), owner))
}

fn queued_lines(lines: &mut Vec<String>, state: &Portfolio, ticket: &Ticket, english: bool) {
    if let Some(hint) = take_hint(state, ticket) {
        lines.push(format!("  {hint}"));
    } else {
        let waiting = dependencies::waiting_for(state, ticket);
        let label = if english {
            "Waiting for acceptance"
        } else {
            "等待前置验收"
        };
        lines.push(format!("  {label} {}", waiting.join(" · ")));
        lines.push(waiting::explain(
            state,
            &waiting,
            english,
            waiting::View::List,
        ));
    }
}
