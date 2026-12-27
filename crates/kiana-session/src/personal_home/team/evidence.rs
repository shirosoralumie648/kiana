//! Owner-facing, source-bounded evidence from a single text handoff.
use super::*;
use crate::subagent::claims::{ClaimConflictAggregator, ClaimConflictKind, ClaimRecord};

pub(super) const INPUT_BYTES: usize = 32_768;
mod inputs;
pub(super) use inputs::ObservationCheck;
const MARKER: &str = "\n```team-evidence\n";
const MAX_ROWS: usize = 32;
const MAX_CONFLICTS: usize = 32;
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Input {
    pub(super) id: String,
    pub(super) version: u32,
    pub(super) sha256: String,
    pub(super) sent_bytes: usize,
    pub(super) total_bytes: usize,
    pub(super) check: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Span {
    pub(super) input: String,
    pub(super) version: u32,
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Disposition {
    Adopted,
    Corrected,
    Disputed,
    Missing,
    Inapplicable,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt {
    input: String,
    version: u32,
    disposition: Disposition,
    source: Option<Span>,
    output: Option<[usize; 2]>,
    note: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Observation {
    id: String,
    object: String,
    version: String,
    scope: String,
    value: String,
    stance: Stance,
    source: Span,
    origin: Option<Span>,
    revises: Option<String>,
    output: Option<[usize; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stance {
    Supports,
    Refutes,
    Correction,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Declarations {
    #[serde(default)]
    inputs: Vec<Receipt>,
    #[serde(default)]
    observations: Vec<Observation>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Evidence {
    sent: Vec<Input>,
    declarations: Declarations,
    invalid_declarations: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    incoming: Vec<ObservedClaim>,
    #[serde(default, skip_serializing_if = "is_false")]
    incoming_truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ObservedClaim {
    pub(super) id: String,
    pub(super) object: String,
    pub(super) version: String,
    pub(super) scope: String,
    pub(super) value: String,
    pub(super) source: Span,
    pub(super) stance: Stance,
    pub(super) source_sha256: String,
    pub(super) observed_at: u64,
}

#[derive(Default)]
pub(super) struct HandoffEvidence {
    pub(super) sent: Vec<Input>,
    incoming: Vec<ObservedClaim>,
    incoming_truncated: bool,
}

impl HandoffEvidence {
    pub(super) fn overview(&self) -> Value {
        json!({"observations":self.incoming,"observationPairs":conflict_pairs(&self.incoming),
            "someObservationsOmitted":self.incoming_truncated})
    }
}

fn claim_records(claims: &[ObservedClaim]) -> Vec<ClaimRecord> {
    claims
        .iter()
        .map(|claim| ClaimRecord {
            worker_id: claim.source.input.clone(),
            scope_path: claim.scope.clone(),
            symbol: format!("{:?}", (&claim.object, &claim.version)),
            assertion: claim_assertion(claim),
            evidence_hash: claim.source_sha256.clone(),
            timestamp_ms: claim.observed_at,
            confidence: 0.0,
        })
        .collect()
}

fn claim_assertion(claim: &ObservedClaim) -> String {
    format!("{:?}", (claim.stance == Stance::Refutes, &claim.value))
}

fn conflict_pairs(claims: &[ObservedClaim]) -> Vec<[&str; 2]> {
    let records = claim_records(claims);
    let report = ClaimConflictAggregator::default().aggregate(&records);
    let mut pairs = Vec::new();
    for (index, left) in claims.iter().enumerate() {
        for (j, right) in claims[index + 1..].iter().enumerate() {
            let left_record = &records[index];
            let right_record = &records[index + 1 + j];
            let same_contributor = left_record.worker_id == right_record.worker_id;
            let conflict = if same_contributor {
                // The Worker aggregator compares contributors. A single report
                // can itself contain two distinct observations.
                left_record.scope_path == right_record.scope_path
                    && left_record.symbol == right_record.symbol
                    && left_record.assertion != right_record.assertion
            } else {
                report.conflicts.iter().any(|conflict| {
                    conflict
                        .kinds
                        .contains(&ClaimConflictKind::ContradictoryAssertion)
                        && ((&conflict.left == left_record && &conflict.right == right_record)
                            || (&conflict.right == left_record && &conflict.left == right_record))
                })
            };
            if conflict {
                pairs.push([left.id.as_str(), right.id.as_str()]);
                if pairs.len() == MAX_CONFLICTS {
                    return pairs;
                }
            }
        }
    }
    pairs
}

pub(super) const GUIDANCE: &str = r#"
An optional final fenced block tagged team-evidence can provide reviewable declarations. Keep the deliverable body above the fence. JSON keys:
{"inputs":[{"input":"step-id","version":1,"disposition":"adopted","source":{"input":"step-id","version":1,"start":0,"end":10},"output":[0,10],"note":"reason"}],"observations":[{"id":"local-id","object":"precise item","version":"object revision","scope":"environment or condition","value":"normalized value with unit","stance":"supports","source":{"input":"step-id","version":1,"start":0,"end":10},"origin":null,"revises":null,"output":[0,10]}]}
Use zero-based UTF-8 byte ranges, excluding the end, in actual sent source text and the deliverable body. Use the input's pinned version. List checked inputs, including missing, disputed or inapplicable, with a reason. Use corrected when you revise a claim. Use refutes or correction for contradictory evidence, and revises to identify the prior observation. Cite origin only if the supplied materials explicitly establish the same original and its location is available. Use observation output ranges to anchor claims in your own deliverable for the next recipient. Preserve distinct values by object, revision and scope. Unresolved sources and conflicts should remain visible. Do not request or use any extra tool or source."#;

fn bounded(s: &str, range: [usize; 2]) -> Option<&str> {
    (range[0] < range[1])
        .then(|| s.get(range[0]..range[1]))
        .flatten()
}

impl Run {
    pub(super) fn evidence_enabled(&self, i: usize) -> bool {
        let step = &self.flow.steps[i];
        let opted_in = |step: &Step| {
            step.project.is_empty()
                && step.instruction.lines().any(|line| {
                    let line = line.trim();
                    line == "[team-evidence]" || line.starts_with("[team-agree]")
                })
        };
        opted_in(step)
            || (step.project.is_empty()
                && self
                    .flow
                    .steps
                    .iter()
                    .any(|next| opted_in(next) && next.after.contains(&step.id)))
    }

    pub(super) fn evidence_preview(&self, step: &str) -> Result<Value> {
        let i = self.index(step)?;
        ensure(self.evidence_enabled(i), "此步骤未启用交接证据。")?;
        let (_, handoff) = self.evidence_inputs(i)?;
        Ok(json!({"inputs":handoff.sent,"incoming":handoff.overview()}))
    }

    pub(super) fn evidence_recheck(
        &self,
        step: &str,
        attempt: u32,
        key: [&str; 3],
        verified: &str,
    ) -> Result<Value> {
        ensure(
            key.iter().chain([&verified]).all(|v| label(v, 192)),
            "请指定已独立核实的对象、版本、范围和值。",
        )?;
        let record = self.evidence_delivery(step, Some(attempt))?;
        let evidence = record.evidence.as_ref().ok_or("这个交付没有实送记录。")?;
        let mut paths = Vec::new();
        for claim in &evidence.incoming {
            if [
                claim.object.as_str(),
                claim.version.as_str(),
                claim.scope.as_str(),
            ] != key
                || self.received(&evidence.sent, &claim.source).is_none()
            {
                continue;
            }
            let downstream: Vec<_> = evidence
                .declarations
                .observations
                .iter()
                .filter(|o| {
                    [o.object.as_str(), o.version.as_str(), o.scope.as_str()] == key
                        && o.source == claim.source
                        && o.output.is_some_and(|span| {
                            bounded(&record.text, span)
                                .is_some_and(|quote| quote.contains(&o.value))
                        })
                })
                .collect();
            let path = match downstream.as_slice() {
                [o] if record.edited.is_none() && o.stance != Stance::Refutes => {
                    match (
                        claim.value.as_str() == verified,
                        o.value.as_str() == verified,
                    ) {
                        (false, false) if o.value == claim.value => "recheckSource",
                        (true, false) => "recheckHandoff",
                        (false, true) if o.stance == Stance::Correction => "correctionRecorded",
                        (true, true) => "consistentWithVerification",
                        _ => "needsHumanReview",
                    }
                }
                _ => "needsHumanReview",
            };
            paths.push(json!({"claim":claim, "reportedUse":downstream, "suggestion":path}));
        }
        Ok(json!({"state":"ownerSuppliedVerification","paths":paths,
            "noLocatedPath":paths.is_empty()}))
    }

    fn evidence_delivery(&self, step: &str, attempt: Option<u32>) -> Result<&Delivery> {
        let stage = &self.stages[self.index(step)?];
        stage
            .deliveries
            .iter()
            .rev()
            .find(|d| attempt.is_none_or(|attempt| attempt == d.attempt))
            .ok_or_else(|| "没有对应的交付版本。".into())
    }

    fn sent_original(&self, input: &Input) -> Option<&str> {
        if input.id == "@reference" {
            return self
                .source
                .as_ref()
                .filter(|source| {
                    source.attempt == input.version
                        && sha256_hex(source.text.as_bytes()) == input.sha256
                })
                .map(|source| source.text.as_str());
        }
        let position = self.index(&input.id).ok()?;
        self.stages[position]
            .deliveries
            .iter()
            .filter(|d| d.attempt == input.version)
            .flat_map(|d| [Some(d.text.as_str()), d.edited.as_deref()])
            .flatten()
            .find(|body| sha256_hex(body.as_bytes()) == input.sha256)
    }

    fn received(&self, sent: &[Input], span: &Span) -> Option<&str> {
        let input = sent
            .iter()
            .find(|input| input.id == span.input && input.version == span.version)?;
        if span.end > input.sent_bytes {
            return None;
        }
        bounded(self.sent_original(input)?, [span.start, span.end])
    }

    pub(super) fn evidence_quote(
        &self,
        step: &str,
        attempt: u32,
        input: &str,
        version: u32,
        start: usize,
        end: usize,
    ) -> Result<String> {
        let d = self.evidence_delivery(step, Some(attempt))?;
        let e = d.evidence.as_ref().ok_or("这个交付没有实送记录。")?;
        self.received(
            &e.sent,
            &Span {
                input: input.into(),
                version,
                start,
                end,
            },
        )
        .map(str::to_owned)
        .ok_or_else(|| "引文超出实送范围、版本已不可用或不是 UTF-8 边界。".into())
    }

    pub(super) fn evidence_view(&self, step: &str, attempt: Option<u32>) -> Result<Value> {
        let d = self.evidence_delivery(step, attempt)?;
        let Some(e) = &d.evidence else {
            return Ok(json!({"attempt":d.attempt,"state":"notRecorded"}));
        };
        let (body, edited) = (d.text.as_str(), d.edited.is_some());
        let receipt_rows: Vec<_> = e
            .sent
            .iter()
            .map(|input| {
                let mut receipts = e.declarations.inputs.iter().filter(|r| r.input == input.id);
                let Some(receipt) = receipts.next() else {
                    return json!({"input":input,"state":"notDeclared"});
                };
                let source_ok = receipt.source.as_ref().is_some_and(|s| {
                    s.input == input.id
                        && s.version == input.version
                        && self.received(&e.sent, s).is_some()
                });
                let output_ok = receipt
                    .output
                    .is_some_and(|span| bounded(body, span).is_some());
                let used = matches!(
                    receipt.disposition,
                    Disposition::Adopted | Disposition::Corrected
                );
                let valid = receipts.next().is_none()
                    && receipt.version == input.version
                    && label(&receipt.note, 512)
                    && (!used || (source_ok && output_ok))
                    && (receipt.source.is_none() || source_ok)
                    && (receipt.output.is_none() || output_ok)
                    && (receipt.disposition != Disposition::Inapplicable || input.check.is_some());
                json!({"input":input,"state":if valid {"declared"} else {"invalidDeclaration"},
                "receipt":receipt,"refersToOriginalDraft":edited})
            })
            .collect();
        let unknown_receipts: Vec<_> = e
            .declarations
            .inputs
            .iter()
            .filter(|r| !e.sent.iter().any(|input| input.id == r.input))
            .map(|r| &r.input)
            .collect();

        let observations: Vec<_> = e
            .declarations
            .observations
            .iter()
            .filter(|o| {
                [&o.id, &o.object, &o.version, &o.scope, &o.value]
                    .into_iter()
                    .all(|s| label(s, 192))
                    && e.declarations
                        .observations
                        .iter()
                        .filter(|other| other.id == o.id)
                        .count()
                        == 1
                    && self.received(&e.sent, &o.source).is_some()
            })
            .collect();
        let mut groups: Vec<(Span, Vec<&str>)> = Vec::new();
        for o in &observations {
            // This checks that the claimed original can be recovered. It does
            // not decide that a member's interpretation is correct.
            let Some(origin) = o
                .origin
                .as_ref()
                .filter(|s| self.received(&e.sent, s).is_some())
            else {
                continue;
            };
            if let Some((_, ids)) = groups.iter_mut().find(|(span, _)| span == origin) {
                ids.push(&o.id);
            } else {
                groups.push((origin.clone(), vec![&o.id]));
            }
        }
        let mut conflicts = Vec::new();
        let mut corrections = Vec::new();
        for (index, left) in observations.iter().enumerate() {
            for right in &observations[index + 1..] {
                if left.object == right.object
                    && left.version == right.version
                    && left.scope == right.scope
                    && (left.value != right.value || left.stance != right.stance)
                {
                    conflicts.push([&left.id, &right.id]);
                }
            }
            if left.stance == Stance::Correction
                && let Some(previous) = observations.iter().find(|o| {
                    left.revises.as_deref() == Some(o.id.as_str())
                        && o.object == left.object
                        && o.id != left.id
                })
            {
                corrections.push(json!({"previous":previous,"revision":left}));
            }
        }
        Ok(
            json!({"attempt":d.attempt,"receiptState":"memberDeclaration",
            "invalidDeclarationBlock":e.invalid_declarations,"inputs":receipt_rows,"unknownInputs":unknown_receipts,
            "incomingObservations":e.incoming,"incomingConflicts":conflict_pairs(&e.incoming),
            "incomingTruncated":e.incoming_truncated,
            "observations":observations,"unlocatedObservations":e.declarations.observations.len()-observations.len(),
            "declaredOrigins":groups,"conflicts":conflicts,"corrections":corrections,
            "sourceRelationshipsUnverified":observations.iter().filter(|o| !o.origin.as_ref().is_some_and(|s| self.received(&e.sent,s).is_some())).map(|o| &o.id).collect::<Vec<_>>() }),
        )
    }
}

pub(super) fn capture(text: &mut String, handoff: HandoffEvidence) -> Evidence {
    let mut evidence = Evidence {
        sent: handoff.sent,
        incoming: handoff.incoming,
        incoming_truncated: handoff.incoming_truncated,
        declarations: Declarations::default(),
        invalid_declarations: false,
    };
    if let Some((body, tail)) = text.rsplit_once(MARKER) {
        let declaration = tail
            .strip_suffix("\n```")
            .filter(|_| !body.trim().is_empty())
            .and_then(|raw| serde_json::from_str::<Declarations>(raw).ok())
            .filter(|d| d.inputs.len() <= MAX_ROWS && d.observations.len() <= MAX_ROWS);
        if let Some(declaration) = declaration {
            evidence.declarations = declaration;
            *text = body.to_owned();
        } else {
            evidence.invalid_declarations = true;
        }
    }
    evidence
}

#[cfg(test)]
mod tests;
