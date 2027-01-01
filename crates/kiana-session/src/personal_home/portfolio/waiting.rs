//! Local display only. The caller supplies the IDs from its own gate.
//! Never include another project's objective, alias or receipt in a filtered view.
use super::*;
use crate::acceptance::AcceptanceStatus;

pub(super) enum View {
    Card,
    List,
}

pub(super) fn explain(state: &Portfolio, ids: &[String], english: bool, view: View) -> String {
    let mut lines = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let current = state
            .tickets
            .iter()
            .find(|t| t.id == *id && state.projects.get(&t.project) == Some(&t.binding));
        let (zh, en) = current.map_or(
            ("找不到当前登记的原工单", "Original ticket unavailable"),
            |t| reason(state, t),
        );
        let label = match view {
            View::List => id.clone(),
            View::Card if english => format!("Prerequisite {}", index + 1),
            View::Card => format!("前置 {}", index + 1),
        };
        lines.push(format!("{label} · {}", if english { en } else { zh }));
    }
    if !ids.is_empty() {
        let hint = match (view, english) {
            (View::Card, true) => "Press T for IDs. View original: /work portfolio <ticket-id>",
            (View::Card, false) => "按 T 查看编号。查原工单：/work portfolio <前置编号>",
            (View::List, true) => "View original: /work portfolio <ticket-id>",
            (View::List, false) => "查原工单：/work portfolio <前置编号>",
        };
        lines.push(hint.into());
    }
    lines.join("\n")
}

fn reason(state: &Portfolio, t: &Ticket) -> (&'static str, &'static str) {
    if t.outdated || t.site_check.is_some_and(|s| s.observed_change()) {
        return (
            "约定或版本已变更，需重新核对",
            "Terms or version changed. Review again.",
        );
    }
    let receipt = t.receipt.as_ref();
    let progress = receipt.and_then(|r| r.progress.as_ref());
    if progress.is_some_and(|p| {
        p.checks == Some(AcceptanceStatus::Failed)
            || p.check_results
                .iter()
                .any(|c| c.status == AcceptanceStatus::Failed)
    }) {
        return (
            "检查失败，项目未验收",
            "Checks failed. Project acceptance pending.",
        );
    }
    match t.state {
        State::AcceptedManual if t.desk_confirmed(state) && t.manual_review(state).is_some() => (
            "由你在个人工作台收下，项目尚未验收",
            "You accepted this on your desk. Project acceptance is still pending.",
        ),
        State::AcceptedManual => (
            "人工记录无法核实，项目验收未确认",
            "Manual record unverifiable. Project acceptance unknown.",
        ),
        State::Queued => ("尚未接单", "Not started"),
        State::Running => ("执行中", "In progress"),
        State::Failed => ("派工失败，未交付", "Dispatch failed. No delivery."),
        State::Reworked => ("已退回返工", "Returned for rework"),
        State::Cancelled => ("已取消", "Cancelled"),
        State::NeedsReview
            if progress.is_some_and(|p| p.checks == Some(AcceptanceStatus::Unverified)) =>
        {
            (
                "检查未验证，项目未验收",
                "Checks unverified. Project acceptance pending.",
            )
        }
        State::NeedsReview if receipt.is_some_and(|r| r.lifecycle == "rejected") => {
            ("项目验收未通过", "Project rejected this delivery")
        }
        State::NeedsReview => (
            "待核对，项目验收未确认",
            "Review needed. Project acceptance unconfirmed.",
        ),
        // Watches also check checkout versions and source compatibility.
        State::Accepted => (
            "需核对前置版本和来源",
            "Check prerequisite versions and sources",
        ),
    }
}
