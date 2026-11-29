//! 实体化审查发现，并生成展示内容和修复提示。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::subagent::stages::ReviewGateSummary;

pub const INVALID_FINDINGS: &str = "reviewer returned no parsable findings";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewSeverity {
    Error,
    Warning,
    Info,
}

impl ReviewSeverity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub severity: ReviewSeverity,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

impl ReviewFinding {
    fn to_json(&self) -> Value {
        let mut value = json!({"severity": self.severity.as_str(), "summary": self.summary});
        if let Some(file) = &self.file {
            value["file"] = Value::from(file.as_str());
        }
        if let Some(line) = self.line {
            value["line"] = Value::from(line);
        }
        value
    }
}

pub(super) fn findings_json(findings: &[ReviewFinding]) -> Value {
    Value::Array(findings.iter().map(ReviewFinding::to_json).collect())
}

pub(crate) fn gate_summary(findings: &[ReviewFinding]) -> ReviewGateSummary {
    let mut summary = ReviewGateSummary::default();
    summary.observe(&findings_json(findings));
    summary
}

pub fn parse_review_findings(text: &str) -> Result<Vec<ReviewFinding>, &'static str> {
    #[derive(Deserialize)]
    struct ReviewerOutput {
        findings: Vec<ReviewFinding>,
    }

    let text = text.trim();
    let body = ["```json\n", "```json\r\n", "```\n", "```\r\n"]
        .into_iter()
        .find_map(|prefix| text.strip_prefix(prefix)?.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str::<ReviewerOutput>(body)
        .ok()
        .filter(|output| valid_findings(&output.findings))
        .map(|output| output.findings)
        .ok_or(INVALID_FINDINGS)
}

pub(super) fn valid_findings(findings: &[ReviewFinding]) -> bool {
    findings
        .iter()
        .all(|finding| !finding.summary.trim().is_empty())
}

pub(crate) fn format_findings(findings: &[ReviewFinding]) -> String {
    findings
        .iter()
        .map(|finding| {
            let location = match (&finding.file, finding.line) {
                (Some(file), Some(line)) => format!("{file}:{line}: "),
                (Some(file), None) => format!("{file}: "),
                (None, _) => String::new(),
            };
            format!(
                "[{}] {location}{}",
                finding.severity.as_str(),
                finding.summary
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
