//! 单 Work 内组合与分叉候选各自提交独立验收。

use serde::Serialize;
use serde_json::json;

use kiana_session::work_d0::types::{CommitError, Digest, WorkRevision, canonical_json_digest};

use super::incumbent::{
    CurrentAcceptanceContext, IncumbentLedger, VerdictCommitReceipt, apply_verdict_for_artifacts,
    encode_wire,
};
use super::types::{
    AcceptanceProjection, CompositeRevision, DivergedCandidate, ValidatedVerdict,
    VerifierProfileDigest, WorkspaceDigest,
};

const PROJECTION_VERSION: u32 = 1;

/// 组合身份绑定有序成分和合并树。意图修订用十进制字符串保留完整精度。
pub fn compute_composite_digest(composite: &CompositeRevision) -> Digest {
    canonical_json_digest(&json!({
        "schemaVersion": 1,
        "work": composite.work,
        "revision": composite.revision,
        "componentRevisions": composite.component_revisions,
        "base": composite.base,
        "mergedTree": composite.merged_tree,
        "intent": composite.intent.0.to_string(),
        "spec": composite.spec,
    }))
}

pub struct CompositeAcceptanceEngine {
    composite: CompositeRevision,
    frozen: CurrentAcceptanceContext,
    ledger: IncumbentLedger,
}

impl CompositeAcceptanceEngine {
    /// 按组合修订开启独立验收，状态从等待验收开始。
    pub fn new(
        composite: CompositeRevision,
        profile: VerifierProfileDigest,
        work_revision: WorkRevision,
    ) -> Self {
        let frozen = CurrentAcceptanceContext {
            work: composite.work.clone(),
            candidate: composite.revision.clone(),
            spec: composite.spec.clone(),
            intent: composite.intent,
            base: composite.base.clone(),
            profile,
        };
        Self {
            composite,
            ledger: IncumbentLedger::new(frozen.clone(), work_revision),
            frozen,
        }
    }

    pub fn context(&self) -> &CurrentAcceptanceContext {
        self.ledger.context()
    }

    pub fn projection(&self) -> &AcceptanceProjection {
        self.ledger.projection()
    }

    pub fn historical_receipts(&self) -> &[ValidatedVerdict] {
        self.ledger.historical_receipts()
    }

    /// 更新当前基线。合并树及其冻结基线继续指向原组合修订。
    pub fn advance_workspace_base(
        &mut self,
        expected: WorkRevision,
        base: WorkspaceDigest,
    ) -> Result<WorkRevision, CommitError> {
        let mut current = self.context().clone();
        current.base = base;
        self.ledger.advance_context(expected, current)
    }

    pub fn apply_verdict(
        &mut self,
        current: &CurrentAcceptanceContext,
        expected_work_rev: WorkRevision,
        record: ValidatedVerdict,
    ) -> Result<VerdictCommitReceipt, CommitError> {
        apply_verdict_for_artifacts(
            &mut self.ledger,
            current,
            expected_work_rev,
            record,
            Some((&self.frozen, &self.composite.merged_tree)),
        )
    }

    pub fn encode_projection(&self) -> Result<String, CommitError> {
        encode_projection(ProjectionGolden::Composite {
            composite: &self.composite,
            composite_digest: compute_composite_digest(&self.composite),
            task: (&self.ledger).into(),
        })
    }
}

/// 分叉输入中的分支身份可复用，各分支的状态由各自的独立裁决决定。
pub struct DivergedAcceptancePair {
    branches: [BranchAcceptance; 2],
}

struct BranchAcceptance {
    candidate: DivergedCandidate,
    ledger: IncumbentLedger,
}

impl DivergedAcceptancePair {
    pub fn new(
        left: DivergedCandidate,
        right: DivergedCandidate,
        frozen: &CurrentAcceptanceContext,
        work_revision: WorkRevision,
    ) -> Result<Self, CommitError> {
        if left.work != frozen.work
            || right.work != frozen.work
            || left.revision == right.revision
            || left.branch_id == right.branch_id
            || left.branch_id.trim().is_empty()
            || right.branch_id.trim().is_empty()
        {
            return Err(CommitError::InvalidChange(
                "diverged candidates require distinct branches and revisions within one work"
                    .into(),
            ));
        }
        Ok(Self {
            branches: [left, right].map(|mut candidate| {
                let mut context = frozen.clone();
                context.candidate = candidate.revision.clone();
                context.base = candidate.base.clone();
                let ledger = IncumbentLedger::new(context, work_revision);
                candidate.projection = ledger.projection().clone();
                BranchAcceptance { candidate, ledger }
            }),
        })
    }

    pub fn branch(&self, branch_id: &str) -> Option<&DivergedCandidate> {
        self.branches
            .iter()
            .find(|branch| branch.candidate.branch_id == branch_id)
            .map(|branch| &branch.candidate)
    }

    pub fn branch_context(&self, branch_id: &str) -> Option<&CurrentAcceptanceContext> {
        self.branches
            .iter()
            .find(|branch| branch.candidate.branch_id == branch_id)
            .map(|branch| branch.ledger.context())
    }

    pub fn apply_verdict(
        &mut self,
        branch_id: &str,
        current: &CurrentAcceptanceContext,
        expected_work_rev: WorkRevision,
        record: ValidatedVerdict,
    ) -> Result<VerdictCommitReceipt, CommitError> {
        let branch = self
            .branches
            .iter_mut()
            .find(|branch| branch.candidate.branch_id == branch_id)
            .ok_or_else(|| CommitError::InvalidTransition("unknown diverged branch".into()))?;
        let frozen = branch.ledger.context().clone();
        let committed = apply_verdict_for_artifacts(
            &mut branch.ledger,
            current,
            expected_work_rev,
            record,
            Some((&frozen, &branch.candidate.artifacts)),
        )?;
        branch.candidate.projection = committed.projection.clone();
        Ok(committed)
    }

    pub fn encode_projection(&self) -> Result<String, CommitError> {
        let branches = self.branches.each_ref().map(|branch| BranchGolden {
            candidate: &branch.candidate,
            spec: &branch.ledger.context().spec,
            intent: branch.ledger.context().intent,
            profile: &branch.ledger.context().profile,
            work_revision: branch.ledger.work_revision(),
        });
        encode_projection(ProjectionGolden::Diverged { branches })
    }
}

pub fn encode_task_projection(ledger: &IncumbentLedger) -> Result<String, CommitError> {
    encode_projection(ProjectionGolden::Task {
        task: ledger.into(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskGolden<'a> {
    context: &'a CurrentAcceptanceContext,
    work_revision: WorkRevision,
    projection: &'a AcceptanceProjection,
}

impl<'a> From<&'a IncumbentLedger> for TaskGolden<'a> {
    fn from(ledger: &'a IncumbentLedger) -> Self {
        Self {
            context: ledger.context(),
            work_revision: ledger.work_revision(),
            projection: ledger.projection(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BranchGolden<'a> {
    candidate: &'a DivergedCandidate,
    spec: &'a super::types::FrozenSpecDigest,
    intent: kiana_session::work_d0::types::IntentRevision,
    profile: &'a VerifierProfileDigest,
    work_revision: WorkRevision,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum ProjectionGolden<'a> {
    Task {
        task: TaskGolden<'a>,
    },
    Composite {
        composite: &'a CompositeRevision,
        composite_digest: Digest,
        task: TaskGolden<'a>,
    },
    Diverged {
        branches: [BranchGolden<'a>; 2],
    },
}

fn encode_projection(projection: ProjectionGolden<'_>) -> Result<String, CommitError> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct VersionedProjection<'a> {
        schema_version: u32,
        #[serde(flatten)]
        projection: ProjectionGolden<'a>,
    }

    encode_wire(&VersionedProjection {
        schema_version: PROJECTION_VERSION,
        projection,
    })
}
