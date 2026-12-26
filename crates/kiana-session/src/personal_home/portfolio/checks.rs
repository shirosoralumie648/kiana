//! One entry per frozen criterion, in the original order. A worker's
//! terminal checks describe that Run. Only the independent decision can
//! accept a delivery. Do not copy a path, test command or detail from a leaf.

use crate::acceptance::{AcceptanceFamily, AcceptanceReport, AcceptanceStatus};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckResult {
    pub(super) family: AcceptanceFamily,
    pub(super) status: AcceptanceStatus,
}

impl CheckResult {
    pub(super) fn summary(self, number: usize) -> String {
        let check = match self.family {
            AcceptanceFamily::FileExists => "文件存在",
            AcceptanceFamily::FileNonEmpty => "文件非空",
            AcceptanceFamily::FileJsonValid => "JSON 格式",
            AcceptanceFamily::FileJsonExact => "JSON 内容精确匹配",
            AcceptanceFamily::FileCsvColumns => "CSV 列名",
            AcceptanceFamily::FileWritten => "文件写入",
            AcceptanceFamily::TestsPassed => "测试命令",
            AcceptanceFamily::RunAnswered => "执行并回答",
            AcceptanceFamily::Undecidable => "人工核对",
        };
        format!("  第 {number} 项 · {check} · {}", self.status.label())
    }
}

pub(super) fn consistent(
    rows: &[CheckResult],
    count: usize,
    status: Option<AcceptanceStatus>,
) -> bool {
    !rows.is_empty()
        && rows.len() == count
        && Some(AcceptanceStatus::combine(rows.iter().map(|row| row.status))) == status
}

pub(super) fn summarize(report: &AcceptanceReport, criteria: &[String]) -> Vec<CheckResult> {
    // Briefs are limited to 512 bytes, so the evaluator's 512-character
    // truncation cannot hide a difference. Never guess the mapping by kind.
    if !report
        .leaves
        .iter()
        .map(|leaf| leaf.criterion.as_str())
        .eq(criteria.iter().map(|criterion| criterion.trim()))
    {
        return Vec::new();
    }
    let rows = report
        .leaves
        .iter()
        .map(|leaf| CheckResult {
            family: leaf.family,
            status: leaf.status(),
        })
        .collect::<Vec<_>>();
    if consistent(&rows, criteria.len(), Some(report.status)) {
        rows
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acceptance::{AcceptanceContext, evaluate_acceptance};

    #[test]
    fn checklist_is_ordered_and_has_no_project_text() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("PRIVATE"), "invalid").unwrap();
        let mut criteria = vec![
            " file:PRIVATE exists ".to_string(),
            "file:PRIVATE json-valid".to_string(),
            "a human must review PRIVATE".to_string(),
        ];
        let mut report = evaluate_acceptance(&criteria, &AcceptanceContext::new(root.path(), &[]));
        let checks = summarize(&report, &criteria);
        assert_eq!(
            serde_json::json!(checks),
            serde_json::json!([
                {"family":"file_exists","status":"passed"},
                {"family":"file_json_valid","status":"failed"},
                {"family":"undecidable","status":"unverified"}
            ])
        );
        assert!(!consistent(&checks, 2, Some(report.status)));
        assert!(!consistent(&checks, 3, Some(AcceptanceStatus::Unverified)));
        criteria.swap(0, 1);
        assert!(summarize(&report, &criteria).is_empty());
        criteria.swap(0, 1);
        report.status = AcceptanceStatus::Passed;
        assert!(summarize(&report, &criteria).is_empty());
    }
}
