//! Pure, caller-supplied verified outcomes for scoped routing. Input order is oldest to newest.
use serde::{Deserialize, Serialize};

/// A coarse task category. Mixed descriptions use the documented precedence:
/// migration, test, research, edit, then other.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Edit,
    Test,
    Research,
    Migration,
    #[default]
    Other,
}

impl TaskKind {
    /// Classify a brief using bounded English words and explicit Chinese terms.
    /// This is a deterministic heuristic, not a model judgment or authority grant.
    pub fn classify(brief: &str) -> Self {
        let lower = brief.to_lowercase();
        let words: Vec<_> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        let has = |chinese: &[&str], english: &[&str]| {
            chinese.iter().any(|term| lower.contains(term))
                || words.iter().any(|w| english.contains(w))
        };
        if has(
            &["迁移", "搬迁", "升级数据"],
            &["migrate", "migration", "migrating"],
        ) {
            Self::Migration
        } else if has(
            &["测试", "验收", "回归"],
            &["test", "tests", "testing", "verify", "verification"],
        ) {
            Self::Test
        } else if has(
            &["调研", "研究", "调查", "分析"],
            &[
                "research",
                "investigate",
                "investigation",
                "analyze",
                "analyse",
            ],
        ) {
            Self::Research
        } else if has(
            &["编辑", "修改", "修复", "实现", "开发"],
            &["edit", "editing", "fix", "repair", "implement", "refactor"],
        ) {
            Self::Edit
        } else {
            Self::Other
        }
    }
}

/// One independently verified outcome supplied by the caller; no model self-rating.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub project: String,
    /// A device or local executor identifier; its namespace is chosen by the caller.
    pub device: String,
    pub kind: TaskKind,
    pub passed: bool,
}

/// An exact fraction, avoiding float ties when ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRate {
    pub passed: usize,
    pub total: usize,
}

impl RecentRate {
    pub fn rate(self) -> f64 {
        self.passed as f64 / self.total as f64
    }
}

/// Rate for at most the latest ten matching project/category/identifier outcomes.
/// Fewer than three matches returns None; unrelated outcomes do not consume the window.
pub fn recent_rate(
    history: &[Outcome],
    project: &str,
    device: &str,
    kind: TaskKind,
) -> Option<RecentRate> {
    let mut result = RecentRate {
        passed: 0,
        total: 0,
    };
    for item in history
        .iter()
        .rev()
        .filter(|o| o.project == project && o.device == device && o.kind == kind)
        .take(10)
    {
        result.total += 1;
        result.passed += usize::from(item.passed);
    }
    (result.total >= 3).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classification_is_deterministic_and_english_is_word_bounded() {
        for (input, kind) in [
            ("修复表单", TaskKind::Edit),
            ("RUN TESTS", TaskKind::Test),
            ("调研接口", TaskKind::Research),
            ("migrate schema and test", TaskKind::Migration),
            ("contest winners", TaskKind::Other),
        ] {
            assert_eq!(TaskKind::classify(input), kind);
        }
    }
    #[test]
    fn rate_is_last_ten_matching_only_and_requires_three() {
        let mut history = Vec::new();
        for passed in [
            true, true, true, false, false, false, false, false, false, false, false, false,
        ] {
            history.push(Outcome {
                project: "p".into(),
                device: "x".into(),
                kind: TaskKind::Test,
                passed,
            });
            history.push(Outcome {
                project: "other".into(),
                device: "x".into(),
                kind: TaskKind::Test,
                passed: true,
            });
        }
        assert_eq!(
            recent_rate(&history, "p", "x", TaskKind::Test),
            Some(RecentRate {
                passed: 1,
                total: 10
            })
        );
        assert_eq!(recent_rate(&history, "p", "x", TaskKind::Edit), None);
        assert_eq!(recent_rate(&history[..4], "p", "x", TaskKind::Test), None);
    }
}

impl super::Desk {
    pub(super) fn exclude_history(&mut self, project: &str) {
        for ticket in &mut self.tickets {
            if ticket.project.as_deref() == Some(project) {
                ticket.history_excluded = true;
            }
        }
    }

    /// Versioned read-only view, separate from independent check outcomes.
    pub fn history_view(&self) -> serde_json::Value {
        let accepted: Vec<_> = self.tickets.iter().filter_map(|t| {
            let review = t.manual_review.as_ref()?;
            if review.decision != super::ReviewDecision::Accept { return None; }
            Some(serde_json::json!({"project": t.project.as_ref()?, "device": t.device.as_ref()?}))
        }).collect();
        let unknown: Vec<_> = self.tickets.iter().filter_map(|t| {
            if !matches!(t.state, super::State::NeedsReview | super::State::Failed | super::State::AcceptedManual | super::State::Reworked) { return None; }
            if t.receipt.as_ref().is_some_and(|receipt| matches!(receipt["checks"].as_str(), Some("passed" | "failed"))) { return None; }
            Some(serde_json::json!({"project": t.project.as_ref()?, "device": t.device.as_ref()?}))
        }).collect();
        let unscored_receipts: Vec<_> = self.tickets.iter().filter_map(|t| {
            if !t.history_excluded && t.receipt_received_at.is_some() { return None; }
            t.receipt.as_ref()?;
            Some(serde_json::json!({"project": t.project.as_ref()?, "device": t.device.as_ref()?}))
        }).collect();
        serde_json::json!({"version": 1, "outcomes": self.outcomes(), "retainedManualAcceptances": accepted, "retainedUnknownChecks": unknown, "unscoredRetainedReceipts": unscored_receipts})
    }

    /// Derive recommendations from current receipts each time. Replacing or
    /// deleting a receipt cannot leave a detached rating in a second database.
    pub fn outcomes(&self) -> Vec<Outcome> {
        let mut events: Vec<_> = self
            .tickets
            .iter()
            .filter_map(|ticket| {
                let project = ticket.project.as_ref()?;
                let device = ticket.device.as_ref()?;
                let receipt = ticket.receipt.as_ref()?;
                // Older snapshots have no trustworthy completion timestamp.
                let received_at = ticket.receipt_received_at?;
                if ticket.history_excluded
                    || receipt["workId"].as_i64().is_none_or(|id| id <= 0)
                    || !receipt["runId"]
                        .as_str()
                        .is_some_and(super::store::valid_id)
                {
                    return None;
                }
                let passed = match (ticket.state, receipt["checks"].as_str()) {
                    (super::State::Accepted, Some("passed")) => true,
                    (super::State::AcceptedManual | super::State::Reworked, Some("passed")) => true,
                    (
                        super::State::NeedsReview
                        | super::State::Failed
                        | super::State::AcceptedManual
                        | super::State::Reworked,
                        Some("failed"),
                    ) => false,
                    _ => return None,
                };
                Some((
                    received_at,
                    Outcome {
                        project: project.clone(),
                        device: device.clone(),
                        kind: TaskKind::classify(&ticket.objective),
                        passed,
                    },
                ))
            })
            .collect();
        events.sort_by_key(|row| row.0);
        events.into_iter().map(|row| row.1).collect()
    }
}
