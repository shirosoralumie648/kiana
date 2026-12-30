//! Read-only comparison between the original brief and the current receipt.
//! Do not persist these rows or pass them to the acceptance reducer.
use super::{Quote, State, Ticket, charter::Charter, checks::CheckResult};
use crate::acceptance::{AcceptanceFamily, AcceptanceStatus};
use serde::Serialize;

mod matching;

#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    Verified,
    Uncovered,
    Unavailable,
    Failed,
    Stale,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Pending => "已有检查，待执行",
            Self::Verified => "已验证",
            Self::Uncovered => "未覆盖",
            Self::Unavailable => "无法验证",
            Self::Failed => "对应检查失败",
            Self::Stale => "回执已过期",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Row {
    requirement: String,
    status: Status,
    label: &'static str,
    reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    check_number: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clause: Option<String>,
}

struct Evidence<'a> {
    preview: bool,
    stale: bool,
    accepted: bool,
    leaves: &'a [CheckResult],
    findings: &'a [crate::work_d0::control::protection::Finding],
}

impl Evidence<'_> {
    fn prohibition(&self, number: usize, text: &str) -> Row {
        let id = format!("must-not-{number}");
        let finding = self.findings.iter().find(|f| f.clause_id.as_str() == id);
        let protected = text.strip_prefix("protect-file:").or_else(|| {
            (text == crate::work_d0::control::protection::TEST_FILES).then_some("测试文件")
        });
        let (status, why) = if self.stale {
            (Status::Stale, reason(Status::Stale, text))
        } else if self.preview && protected.is_some() {
            (
                Status::Pending,
                "将在开工前保存基线，并在验收时核对文件是否新增、删除或发生内容变化。",
            )
        } else if let Some(f) = finding {
            let (outcome, _, why) = f.outcome.result();
            match outcome {
                "holds" if self.accepted && protected.is_some() => (Status::Verified, why),
                "failed" => (Status::Failed, why),
                "holds" => (Status::Unavailable, reason(Status::Unavailable, text)),
                _ => (Status::Unavailable, why),
            }
        } else {
            (
                Status::Unavailable,
                "还没有本条的独立核验结果。自然语言约定需独立复核。",
            )
        };
        Row {
            requirement: protected.map_or_else(
                || format!("禁止事项 · {text}"),
                |p| format!("保护文件 · {p}"),
            ),
            clause: Some(
                finding
                    .map(|f| format!("{id} · 意图 v{}", f.intent))
                    .unwrap_or(id),
            ),
            status,
            label: status.label(),
            reason: why,
            check_number: None,
        }
    }

    fn status(&self, matched: Option<(usize, AcceptanceFamily)>) -> Status {
        use Status::*;
        let Some((i, family)) = matched else {
            return Uncovered;
        };
        if self.stale {
            return Stale;
        }
        if self.preview {
            return Pending;
        }
        let Some(leaf) = self.leaves.get(i).filter(|l| l.family == family) else {
            return Unavailable;
        };
        match leaf.status {
            AcceptanceStatus::Passed if self.accepted => Verified,
            AcceptanceStatus::Failed => Failed,
            _ => Unavailable,
        }
    }
}

fn reason(status: Status, requirement: &str) -> &'static str {
    match status {
        Status::Uncovered
            if ["改前", "修改前", "变更前", "before "]
                .iter()
                .any(|p| requirement.contains(p)) =>
        {
            "缺少改前复现证据，改后通过不能证明改前失败。"
        }
        Status::Uncovered
            if ["true", "false", "必须为", "等于", "字段"]
                .iter()
                .any(|p| requirement.contains(p)) =>
        {
            "未核对这个字段值。若完整 JSON 已约定，建议用 json-exact 匹配。"
        }
        Status::Uncovered => "未找到可确定对应的条件，请补充明确检查或人工核对。",
        Status::Unavailable => "检查不可用、版本不明、结果不完整或本次交付尚未独立验收。",
        Status::Stale => "项目或交付版本已变，更早的回执不能用于当前版本。",
        Status::Failed => "请核对所列条件、文件和本次执行记录。仅凭失败无法确定原因。",
        Status::Pending => "派工后再查看本次执行的独立验收结果。",
        Status::Verified => "所列条件已通过，证据仅对应本次交付的记录版本。",
    }
}

struct Clause<'a> {
    text: &'a str,
    file: Option<&'a str>,
    negative: bool,
}

fn sentence_clauses<'a>(text: &'a str, file: Option<&'a str>, clauses: &mut Vec<Clause<'a>>) {
    let positive = |text| Clause {
        text,
        file,
        negative: false,
    };
    for sentence in text.split(['\n', '。', '；', ';', '，']) {
        let sentence = sentence.trim().trim_start_matches("追加要求：").trim();
        if sentence.is_empty() {
            continue;
        }
        if ["改前", "修改前", "变更前"]
            .iter()
            .any(|p| sentence.contains(p))
            && ["改后", "修改后", "变更后"]
                .iter()
                .any(|p| sentence.contains(p))
        {
            clauses.extend(sentence.split('、').map(positive));
        } else {
            clauses.push(positive(sentence));
        }
    }
}

fn compare(
    objective: &str,
    origin: &[Quote],
    checks: &[String],
    charter: Option<&Charter>,
    delivery: Option<&super::plan::Delivery>,
    evidence: Evidence<'_>,
) -> Vec<Row> {
    let sources = std::iter::once(objective)
        .chain(origin.iter().map(|quote| quote.text.as_str()))
        .chain(delivery.map(|d| d.deliverable.as_str()));
    let context = sources.clone().collect::<Vec<_>>().join("\n");
    let shared = matching::mentioned_json(&context);
    let mut clauses = Vec::new();
    for source in sources {
        let file = matching::mentioned_json(source).or(shared);
        sentence_clauses(source, file, &mut clauses);
    }
    let mut seen = std::collections::BTreeSet::new();
    clauses.retain(|c| {
        (c.file.is_none() && matching::implicit_field(c.text))
            || seen.insert((c.text.trim(), c.file))
    });
    if let Some(items) = delivery.and_then(|plan| plan.user_exclusions.as_ref()) {
        clauses.retain(|clause| !items.iter().any(|item| item == clause.text));
    }
    // The charter and all prohibitions are frozen independently, including duplicates.
    let negative = |text| Clause {
        text,
        file: None,
        negative: true,
    };
    if let Some(c) = charter {
        clauses.extend(c.constraints.iter().map(|text| Clause {
            text,
            file: matching::mentioned_json(text).or(shared),
            negative: false,
        }));
        clauses.extend(c.must_not.iter().map(|s| negative(s)));
    }
    if let Some(d) = delivery {
        clauses.extend(d.frozen().into_iter().map(negative));
    }
    let mut clause_number = 0;
    let omitted = clauses.len() > 32;
    let mut rows: Vec<_> = clauses
        .into_iter()
        .take(32)
        .map(
            |Clause {
                 text,
                 file,
                 negative,
             }| {
                if negative {
                    clause_number += 1;
                    return evidence.prohibition(clause_number, text);
                }
                let matched = matching::find(text, checks, file);
                let status = evidence.status(matched);
                Row {
                    requirement: text.to_string(),
                    clause: None,
                    status,
                    label: status.label(),
                    reason: reason(status, text),
                    check_number: matched.map(|(i, _)| i + 1),
                }
            },
        )
        .collect();
    if omitted {
        rows.push(Row {
            requirement: "其余要求".into(),
            status: Status::Uncovered,
            label: Status::Uncovered.label(),
            reason: "仅展示前 32 条，请对照任务书人工核对其余要求。",
            check_number: None,
            clause: None,
        });
    }
    rows
}

pub(super) fn preview(
    objective: &str,
    origin: &[Quote],
    checks: &[String],
    charter: Option<&Charter>,
    delivery: Option<&super::plan::Delivery>,
) -> Vec<Row> {
    compare(
        objective,
        origin,
        checks,
        charter,
        delivery,
        Evidence {
            preview: true,
            stale: false,
            accepted: false,
            leaves: &[],
            findings: &[],
        },
    )
}

pub(super) fn for_ticket(state: &super::Portfolio, ticket: &Ticket) -> Vec<Row> {
    let receipt = ticket
        .receipt
        .as_ref()
        .filter(|r| r.run_id.as_ref().is_some_and(|s| !s.is_empty()));
    let progress = receipt.and_then(|r| r.progress.as_ref());
    let leaves = progress
        .filter(|p| p.check_results.len() == ticket.acceptance_criteria.len())
        .map_or(&[][..], |p| p.check_results.as_slice());
    let accepted = ticket.state == State::Accepted
        && !ticket.site_check.is_some_and(|site| site.inconclusive())
        && super::dependencies::exact_revision(ticket).is_some()
        && receipt.is_some_and(|r| r.lifecycle == "accepted")
        && progress.is_some_and(|p| p.checks == Some(AcceptanceStatus::Passed));
    compare(
        &ticket.objective,
        &ticket.origin,
        &ticket.acceptance_criteria,
        state
            .charters
            .get(&ticket.project)
            .filter(|c| Some(&c.stamp) == ticket.charter.as_ref()),
        ticket.delivery.as_ref(),
        Evidence {
            preview: ticket.state.active(),
            stale: ticket.outdated || ticket.site_check.is_some_and(|site| site.observed_change()),
            accepted,
            leaves,
            findings: progress.map_or(&[], |p| p.prohibitions.as_slice()),
        },
    )
}

/// Give PM a count only. This is never an input to grading or routing.
pub(super) fn outstanding(state: &super::Portfolio, ticket: &Ticket) -> usize {
    for_ticket(state, ticket)
        .iter()
        .filter(|r| r.status != Status::Verified)
        .count()
}

#[cfg(test)]
mod tests;
