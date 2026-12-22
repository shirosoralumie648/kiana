use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use async_trait::async_trait;
use kiana_core::storage::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, JsonObject, SessionChange, Tx,
    define_doc,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::acceptance::{AcceptanceFamily, AcceptanceStatus};
use crate::agent_session::AgentSession;
use crate::durable_store::DurableSessionStore;
use crate::receipt::{ReceiptContext, canonical_workdir, load_receipt_verifying_key};
use crate::subagent::WorkId;
use crate::subagent::isolation::IsolationBackend;
use crate::subagent::work::{WorkEvidence, WorkResult};
use crate::subagent::work_store::{DurableWorkStore, WorkHeader, work_target};
use crate::work_d0::ledger::{LedgerSnapshot, ledger_target};
use crate::work_d0::types::WorkUid;

use super::{
    PairStatus, PairedCheckPlan, PairedReceiptPair, PairedReceiptRef, SampleEvidence, classify,
    receipt_sample,
};

static PAIRED_DOC: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(DocDefinition::new(
        "kiana.work_paired_checks",
        1,
        DocumentSemantics::SESSION,
    ))
});

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredCheck {
    plan: PairedCheckPlan,
    frozen_at_ms: u64,
    pair: Option<PairedReceiptPair>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedCheckView {
    pub plan: PairedCheckPlan,
    pub frozen_at_ms: u64,
    pub case_sha256: String,
    pub command: String,
    pub pair: Option<PairedReceiptPair>,
    pub baseline: Option<SampleEvidence>,
    pub candidate: Option<SampleEvidence>,
    pub regression: AcceptanceStatus,
    pub status: Option<PairStatus>,
    pub reasons: Vec<String>,
}

impl PairedCheckView {
    pub fn render(&self) -> String {
        let mut text = format!(
            "冻结样例 {:?}，内容 SHA-256 {}，冻结时间 Unix 毫秒 {}。\n基线 {:?}，输入 {}，预期 {}，目标原错误 {}。\n",
            self.plan.case_path,
            self.case_sha256,
            self.frozen_at_ms,
            self.plan.baseline_revision,
            self.plan.input,
            json(&self.plan.expected),
            json(&self.plan.target_error),
        );
        let Some(status) = self.status else {
            text.push_str("请在已获准的两个隔离 Work Run 使用以下同一命令，再导入回执引用。\n");
            text.push_str(&self.command);
            return text;
        };
        text.push_str("隔离和原审批由用户申报；宿主签名用于核对具体执行和输出。\n");
        text.push_str(&format!(
            "{}。现有回归门记录：{}。\n",
            status.label(),
            self.regression.label()
        ));
        for (label, sample, reference) in [
            (
                "基线",
                self.baseline.as_ref(),
                self.pair.as_ref().map(|pair| &pair.baseline),
            ),
            (
                "候选",
                self.candidate.as_ref(),
                self.pair.as_ref().map(|pair| &pair.candidate),
            ),
        ] {
            if let Some(sample) = sample {
                text.push_str(&format!(
                    "{label} {:?}，Run {:?}，回执 {:?} #{}，实际 {}。\n",
                    sample.revision,
                    sample.run_id,
                    sample.receipt_id,
                    sample.receipt_seq,
                    json(&sample.actual),
                ));
            } else if let Some(reference) = reference {
                text.push_str(&format!(
                    "{label} Run {:?} #{}，回执未核实。\n",
                    reference.run_id, reference.seq
                ));
            }
        }
        for reason in &self.reasons {
            text.push_str(reason);
            text.push('\n');
        }
        text.push_str("此记录只覆盖当前样例。Work 原有验收和回归门独立生效。");
        text
    }
}

fn json(value: &impl Serialize) -> String {
    kiana_json::stringify_native(&serde_json::json!(value))
}

enum Action {
    Freeze(Box<PairedCheckPlan>),
    Verify(PairedReceiptPair),
    Show,
}

impl AgentSession {
    pub async fn freeze_work_paired_check(
        &self,
        work_id: WorkId,
        plan: PairedCheckPlan,
    ) -> Result<PairedCheckView, String> {
        self.work_paired_check(work_id, Action::Freeze(Box::new(plan)))
            .await
    }

    pub async fn verify_work_paired_check(
        &self,
        work_id: WorkId,
        pair: PairedReceiptPair,
    ) -> Result<PairedCheckView, String> {
        if !pair.approved_isolation {
            return Err("Confirm the two isolated runs were covered by existing approval.".into());
        }
        if pair.baseline.run_id.trim().is_empty()
            || pair.candidate.run_id.trim().is_empty()
            || pair.baseline.run_id == pair.candidate.run_id
            || pair.baseline.seq == 0
            || pair.candidate.seq == 0
        {
            return Err("Specify distinct Work Run IDs and positive receipt sequences.".into());
        }
        self.work_paired_check(work_id, Action::Verify(pair)).await
    }

    pub async fn show_work_paired_check(&self, work_id: WorkId) -> Result<PairedCheckView, String> {
        self.work_paired_check(work_id, Action::Show).await
    }

    async fn work_paired_check(
        &self,
        work_id: WorkId,
        action: Action,
    ) -> Result<PairedCheckView, String> {
        let owner = self.session_id();
        let store = self
            .durable_work_store()
            .ok_or("Work ledger is unavailable.")?;
        let record = self
            .work_engine()
            .status_id(work_id)
            .await
            .map_err(|error| error.to_string())?;
        if !record.is_writable_by(&owner) {
            return Err("This session is not the Work owner.".into());
        }
        let expected_revision = record
            .current
            .as_ref()
            .map(|state| state.revision.0)
            .or_else(|| record.legacy.as_ref().map(|header| header.revision))
            .ok_or("Work revision is unavailable.")?;
        let source_dir = canonical_workdir(Path::new(self.session_manager().get_cwd()));
        let change = Change {
            owner: &owner,
            uid: &record.uid,
            work_id,
            v3: record.current.is_some(),
            expected_revision,
            agent_dir: self.settings_manager().agent_dir(),
            source_dir,
            action,
        };
        DurableSessionStore::new(store.root())
            .commit(&owner, &change)
            .await?
            .downcast::<PairedCheckView>()
            .map(|view| *view)
            .map_err(|_| "Unexpected paired check result.".into())
    }
}

struct Change<'a> {
    owner: &'a str,
    uid: &'a WorkUid,
    work_id: WorkId,
    v3: bool,
    expected_revision: u64,
    agent_dir: PathBuf,
    source_dir: String,
    action: Action,
}

#[async_trait]
impl SessionChange for Change<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let legacy = if self.v3 {
            let snapshot = LedgerSnapshot::decode(tx.doc(&ledger_target()).await?.value())?;
            let state = snapshot
                .works
                .get(self.uid)
                .ok_or("Work no longer exists.")?;
            if state.owner.0 != self.owner
                || state.detached
                || state.revision.0 != self.expected_revision
            {
                return Err("Work owner or revision changed. Retry the command.".into());
            }
            snapshot
                .archived_legacy()
                .map(serde_json::from_str::<JsonObject>)
                .transpose()?
                .ok_or("No durable Work Run archive is available for paired checks.")?
        } else {
            tx.doc(&work_target()).await?.value()
        };
        let header = DurableWorkStore::project_headers(self.owner, &legacy)?
            .into_iter()
            .find(|header| header.work_id == self.work_id && header.work_uid == self.uid.0)
            .ok_or("Work Run history is unavailable.")?;
        if !self.v3
            && (!header.is_writable_by(self.owner) || header.revision != self.expected_revision)
        {
            return Err("Work owner or revision changed. Retry the command.".into());
        }

        let mut document = tx.doc(&DocTarget::session(&PAIRED_DOC)).await?;
        let mut checks: BTreeMap<WorkUid, StoredCheck> =
            serde_json::from_value(Value::from_iter(document.value()))?;
        let changed = match &self.action {
            Action::Freeze(plan) => {
                if checks.contains_key(self.uid) {
                    return Err("This Work already has a frozen example.".into());
                }
                plan.freeze()?;
                checks.insert(
                    self.uid.clone(),
                    StoredCheck {
                        plan: (**plan).clone(),
                        frozen_at_ms: crate::approval_broker::now_ms(),
                        pair: None,
                    },
                );
                true
            }
            Action::Verify(pair) => {
                let stored = checks.get_mut(self.uid).ok_or("Freeze an example first.")?;
                if stored.pair.as_ref() == Some(pair) {
                    false
                } else {
                    stored.pair = Some(pair.clone());
                    true
                }
            }
            Action::Show => false,
        };
        let stored = checks
            .get(self.uid)
            .ok_or("This Work has no frozen example.")?;
        let view = evaluate(
            stored,
            &header,
            self.owner,
            &self.source_dir,
            &self.agent_dir,
        )?;
        if changed {
            let Value::Object(wire) = serde_json::to_value(checks)? else {
                return Err("Invalid paired-check document.".into());
            };
            *document.value_mut() = wire.into_iter().collect();
        }
        Ok(Box::new(view))
    }
}

fn from_history<'a>(
    header: &'a WorkHeader,
    owner: &str,
    source_dir: &str,
    reference: &PairedReceiptRef,
    frozen_at_ms: u64,
) -> Result<(&'a WorkResult, &'a WorkEvidence, &'a ReceiptContext), String> {
    let result = header
        .runs
        .get(&reference.run_id)
        .filter(|run| run.created_at_ms > frozen_at_ms)
        .and_then(|run| run.terminal_result())
        .filter(|result| {
            result
                .run_id
                .as_ref()
                .is_some_and(|run| run.0 == reference.run_id)
        })
        .ok_or("No matching terminal Work Run started after the example was frozen.")?;
    let isolation = result
        .isolation
        .as_ref()
        .filter(|isolation| isolation.backend != IsolationBackend::Shared)
        .ok_or("Work Run has no recorded isolated workspace.")?;
    let mut receipts = result
        .evidence
        .iter()
        .filter(|evidence| evidence.seq == reference.seq);
    let evidence = receipts
        .next()
        .ok_or("No receipt at the supplied sequence.")?;
    let mut scopes = result
        .receipt_scopes
        .iter()
        .filter(|scope| (scope.first_seq..=scope.last_seq).contains(&reference.seq));
    let context = &scopes
        .next()
        .ok_or("No Work receipt scope at the supplied sequence.")?
        .context;
    let workdir = canonical_workdir(Path::new(&isolation.path));
    if receipts.next().is_some()
        || scopes.next().is_some()
        || context.workdir != workdir
        || !disjoint(source_dir, &workdir)
        || context.parent_session_id != owner
        || context.work_uid.as_deref() != Some(header.work_uid.as_str())
        || context.work_id != Some(header.work_id.0)
        || context.run_id.as_deref() != Some(reference.run_id.as_str())
    {
        return Err(
            "Receipt does not bind uniquely to the requested Work, Run and isolated directory."
                .into(),
        );
    }
    Ok((result, evidence, context))
}

fn disjoint(left: &str, right: &str) -> bool {
    let left = Path::new(left);
    let right = Path::new(right);
    left.is_absolute()
        && right.is_absolute()
        && !left
            .components()
            .chain(right.components())
            .any(|part| part == std::path::Component::ParentDir)
        && !left.starts_with(right)
        && !right.starts_with(left)
}

fn regression_status(candidate: &WorkResult, frozen_command: &str) -> AcceptanceStatus {
    let Some(acceptance) = &candidate.acceptance else {
        return AcceptanceStatus::Unverified;
    };
    if acceptance.report.status == AcceptanceStatus::Failed {
        return AcceptanceStatus::Failed;
    }
    if acceptance.report.leaves.iter().any(|leaf| {
        leaf.family == AcceptanceFamily::TestsPassed
            && leaf.checked
            && leaf.holds
            && leaf
                .criterion
                .strip_prefix("tests_passed:")
                .is_some_and(|command| !frozen_command.starts_with(command.trim()))
    }) {
        acceptance.report.status
    } else {
        AcceptanceStatus::Unverified
    }
}

fn evaluate(
    stored: &StoredCheck,
    header: &WorkHeader,
    owner: &str,
    source_dir: &str,
    agent_dir: &Path,
) -> Result<PairedCheckView, String> {
    let frozen = stored.plan.freeze()?;
    let mut view = PairedCheckView {
        plan: stored.plan.clone(),
        frozen_at_ms: stored.frozen_at_ms,
        case_sha256: frozen.case_sha256.clone(),
        command: frozen.command.clone(),
        pair: stored.pair.clone(),
        baseline: None,
        candidate: None,
        regression: AcceptanceStatus::Unverified,
        status: None,
        reasons: Vec::new(),
    };
    let Some(pair) = &stored.pair else {
        return Ok(view);
    };
    view.status = Some(PairStatus::Unverified);
    if !pair.approved_isolation {
        view.reasons.push("缺少隔离审批确认。".into());
        return Ok(view);
    }
    let Ok(key) = load_receipt_verifying_key(agent_dir) else {
        view.reasons.push("无法读取宿主回执验证公钥。".into());
        return Ok(view);
    };
    let inspect = |reference| {
        let (result, evidence, context) =
            from_history(header, owner, source_dir, reference, stored.frozen_at_ms)?;
        let actual = receipt_sample(&frozen, evidence, context, &key, stored.frozen_at_ms)?;
        Ok::<_, String>((result, context, actual))
    };
    let baseline = inspect(&pair.baseline);
    let candidate = inspect(&pair.candidate);
    match &baseline {
        Ok((_, _, sample)) => view.baseline = Some(sample.clone()),
        Err(error) => view.reasons.push(format!("基线：{error}")),
    }
    match &candidate {
        Ok((result, _, sample)) => {
            view.candidate = Some(sample.clone());
            view.regression = regression_status(result, &frozen.command);
        }
        Err(error) => view.reasons.push(format!("候选：{error}")),
    }
    let (Ok((_, base_context, base_sample)), Ok((candidate, new_context, new_sample))) =
        (baseline, candidate)
    else {
        return Ok(view);
    };
    if base_sample.revision != stored.plan.baseline_revision
        || base_sample.revision == new_sample.revision
        || !disjoint(&base_context.workdir, &new_context.workdir)
    {
        view.reasons
            .push("基线版本、候选版本或两个隔离执行目录不匹配。".into());
        return Ok(view);
    }
    let base_head = base_sample.revision.strip_prefix("git:");
    let implementation_changed = candidate
        .isolation
        .as_ref()
        .and_then(|isolation| isolation.delta.as_ref())
        .is_some_and(|delta| {
            delta.base_head.as_deref() == base_head
                && delta.file_deltas.iter().any(|file| {
                    let before = base_sample.implementation_sha256.get(&file.path);
                    let after = new_sample.implementation_sha256.get(&file.path);
                    before.is_some()
                        && after.is_some()
                        && before != after
                        && file.after_sha256.as_ref() == after
                        && stored.plan.implementation_paths.contains(&file.path)
                })
        });
    view.status = Some(classify(
        &stored.plan,
        &base_sample.actual,
        &new_sample.actual,
        implementation_changed,
        view.regression,
    ));
    if !implementation_changed {
        view.reasons
            .push("候选隔离记录未提供从冻结基线起、指定实现路径的可核实文件变更。".into());
    }
    Ok(view)
}
