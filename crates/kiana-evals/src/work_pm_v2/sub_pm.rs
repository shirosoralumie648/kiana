//! Sub-PM dispatch, frozen interface contracts, and combined acceptance.

use std::collections::{BTreeMap, BTreeSet};

use crate::work_d3::composite::CompositeAcceptanceEngine;
use crate::work_d3::incumbent::CurrentAcceptanceContext;
use crate::work_d3::verifier::{ConflictGate, IndependentHostVerifier};
use crate::work_d3::{
    AcceptanceProjection, CompositeRevision, ReceiptId, ValidatedVerdict, VerificationReceipt,
    VerificationRequest, VerifierError, WorkspaceDigest,
};
use kiana_session::work_d0::{CommitError, WorkRevision};

pub const MAX_SUB_PM_DEPTH: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubPmSlice {
    pub slice_id: String,
    /// Repository-relative write roots with `/` or `\\` as separators. The host must resolve
    /// filesystem aliases and enforce these roots at execution. Empty means read-only.
    pub writable_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SubPmDelegationError {
    #[error("Sub-PM depth {depth} is outside 1..={MAX_SUB_PM_DEPTH}")]
    InvalidDepth { depth: u8 },
    #[error("Sub-PM delegation requires at least one slice")]
    NoSlices,
    #[error("invalid or duplicate Sub-PM slice ID {slice_id:?}")]
    InvalidSliceId { slice_id: String },
    #[error("invalid repository-relative writable path {path:?} in slice {slice_id:?}")]
    InvalidWritablePath { slice_id: String, path: String },
    #[error("unknown parent Sub-PM slice {parent_slice_id:?}")]
    UnknownParentSlice { parent_slice_id: String },
    #[error(
        "writable path {path:?} in slice {slice_id:?} is outside parent slice {parent_slice_id:?}"
    )]
    WritablePathOutsideParent {
        parent_slice_id: String,
        slice_id: String,
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubPmDispatchMode {
    Parallel,
    SingleBuilderSerial { reason: SerialFallbackReason },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialFallbackReason {
    SingleSlice,
    OverlappingWritablePaths {
        first_slice: String,
        second_slice: String,
    },
    MissingExecutableContractTest,
}

#[derive(Debug)]
pub struct SubPmDelegation {
    depth: u8,
    slices: Vec<SubPmSlice>,
    overlap: Option<SerialFallbackReason>,
}

impl SubPmDelegation {
    pub fn new(depth: u8, slices: Vec<SubPmSlice>) -> Result<Self, SubPmDelegationError> {
        if !(1..=MAX_SUB_PM_DEPTH).contains(&depth) {
            return Err(SubPmDelegationError::InvalidDepth { depth });
        }
        if slices.is_empty() {
            return Err(SubPmDelegationError::NoSlices);
        }
        let overlap = check_write_roots(&slices)?;
        Ok(Self {
            depth,
            slices,
            overlap,
        })
    }

    pub fn depth(&self) -> u8 {
        self.depth
    }

    pub fn slices(&self) -> &[SubPmSlice] {
        &self.slices
    }

    /// Subdivide one slice without expanding its authorized write roots.
    pub fn child(
        &self,
        parent_slice_id: &str,
        slices: Vec<SubPmSlice>,
    ) -> Result<Self, SubPmDelegationError> {
        let child = Self::new(self.depth + 1, slices)?;
        let parent = self
            .slices
            .iter()
            .find(|slice| slice.slice_id == parent_slice_id)
            .ok_or_else(|| SubPmDelegationError::UnknownParentSlice {
                parent_slice_id: parent_slice_id.into(),
            })?;
        let parent_roots: Vec<_> = parent
            .writable_paths
            .iter()
            .filter_map(|path| portable_path_components(path))
            .collect();
        for slice in &child.slices {
            for path in &slice.writable_paths {
                let inside_parent = portable_path_components(path)
                    .is_some_and(|root| parent_roots.iter().any(|parent| root.starts_with(parent)));
                if !inside_parent {
                    return Err(SubPmDelegationError::WritablePathOutsideParent {
                        parent_slice_id: parent_slice_id.into(),
                        slice_id: slice.slice_id.clone(),
                        path: path.clone(),
                    });
                }
            }
        }
        Ok(child)
    }

    pub fn dispatch_mode(&self, contract: &ParallelContractGate) -> SubPmDispatchMode {
        let reason = if let Some(overlap) = &self.overlap {
            overlap.clone()
        } else if self.slices.len() == 1 {
            SerialFallbackReason::SingleSlice
        } else if contract.language_kind() == ContractLanguageKind::Dynamic
            && contract.executable_tests().is_empty()
        {
            SerialFallbackReason::MissingExecutableContractTest
        } else {
            return SubPmDispatchMode::Parallel;
        };
        SubPmDispatchMode::SingleBuilderSerial { reason }
    }
}

fn check_write_roots(
    slices: &[SubPmSlice],
) -> Result<Option<SerialFallbackReason>, SubPmDelegationError> {
    let mut slice_ids = BTreeSet::new();
    let mut previous_roots: Vec<(&str, Vec<String>)> = Vec::new();
    let mut overlap = None;
    for slice in slices {
        let id = slice.slice_id.as_str();
        if id.trim().is_empty() || !slice_ids.insert(id) {
            return Err(SubPmDelegationError::InvalidSliceId {
                slice_id: id.into(),
            });
        }
        for path in &slice.writable_paths {
            let components = portable_path_components(path).ok_or_else(|| {
                SubPmDelegationError::InvalidWritablePath {
                    slice_id: id.into(),
                    path: path.clone(),
                }
            })?;
            if overlap.is_some() {
                continue;
            }
            // Case variants can overlap on insensitive filesystems. Authorization still
            // compares exact components so it cannot expand a root on sensitive filesystems.
            let root: Vec<_> = components.into_iter().map(str::to_uppercase).collect();
            if let Some((other, _)) = previous_roots.iter().find(|(other, previous)| {
                *other != id && (root.starts_with(previous) || previous.starts_with(&root))
            }) {
                overlap = Some(SerialFallbackReason::OverlappingWritablePaths {
                    first_slice: (*other).into(),
                    second_slice: id.into(),
                });
            }
            previous_roots.push((id, root));
        }
    }
    Ok(overlap)
}

fn portable_path_components(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.starts_with(['/', '\\']) || path.contains([':', '\0']) {
        return None;
    }
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        // Reject parent traversal and Windows trailing-dot/space aliases.
        .map(|part| (!part.ends_with(['.', ' '])).then_some(part))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractLanguageKind {
    StaticTyped,
    Dynamic,
}

/// Canonical qualified identities and signatures from the authoritative symbol extractor.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SymbolManifest(BTreeMap<String, String>);

impl SymbolManifest {
    pub fn new(signatures: BTreeMap<String, String>) -> Self {
        Self(signatures)
    }
}

/// A trusted mainline cross-module test registered before parallel dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutableContractTest(Vec<String>);

impl ExecutableContractTest {
    /// Capture a program and its arguments for direct execution by the host.
    pub fn new(command: Vec<String>) -> Result<Self, ParallelContractError> {
        if command
            .first()
            .is_none_or(|program| program.trim().is_empty())
            || command.iter().any(|arg| arg.contains('\0'))
        {
            return Err(ParallelContractError::InvalidExecutableContractTest);
        }
        Ok(Self(command))
    }

    pub fn command(&self) -> &[String] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParallelContractError {
    #[error("an executable contract test requires a valid program and arguments")]
    InvalidExecutableContractTest,
    #[error("symbol verification requires a static contract")]
    NotStaticContract,
    #[error("candidate changed or removed frozen symbol {symbol:?}")]
    FrozenSymbolChanged { symbol: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FrozenContract {
    Static(SymbolManifest),
    Dynamic(Vec<ExecutableContractTest>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParallelContractGate(FrozenContract);

impl ParallelContractGate {
    /// Keep the Zone A manifest fixed across every candidate check.
    pub fn new_static(frozen_symbols: SymbolManifest) -> Self {
        Self(FrozenContract::Static(frozen_symbols))
    }

    pub fn new_dynamic(tests: Vec<ExecutableContractTest>) -> Self {
        Self(FrozenContract::Dynamic(tests))
    }

    pub fn language_kind(&self) -> ContractLanguageKind {
        match self.0 {
            FrozenContract::Static(_) => ContractLanguageKind::StaticTyped,
            FrozenContract::Dynamic(_) => ContractLanguageKind::Dynamic,
        }
    }

    pub fn executable_tests(&self) -> &[ExecutableContractTest] {
        match &self.0 {
            FrozenContract::Static(_) => &[],
            FrozenContract::Dynamic(tests) => tests,
        }
    }

    pub(super) fn frozen_symbol_entries(&self) -> Option<&BTreeMap<String, String>> {
        match &self.0 {
            FrozenContract::Static(frozen) => Some(&frozen.0),
            FrozenContract::Dynamic(_) => None,
        }
    }

    /// Run before merging a static candidate. Additional export identities are allowed.
    pub fn check_candidate_symbols(
        &self,
        candidate: &SymbolManifest,
    ) -> Result<(), ParallelContractError> {
        let frozen = self
            .frozen_symbol_entries()
            .ok_or(ParallelContractError::NotStaticContract)?;
        for (symbol, signature) in frozen {
            if candidate.0.get(symbol) != Some(signature) {
                return Err(ParallelContractError::FrozenSymbolChanged {
                    symbol: symbol.clone(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositeVerificationState {
    Pending,
    Passed { receipt_id: ReceiptId },
    Failed { receipt_id: ReceiptId },
}

#[derive(Debug, thiserror::Error)]
pub enum CompositeVerificationError {
    #[error(transparent)]
    Verifier(#[from] VerifierError),
    #[error(transparent)]
    Commit(#[from] CommitError),
    #[error("composite acceptance is blocked by a conflict in the frozen intent")]
    FrozenIntentConflict,
    #[error("receipt request differs from the frozen composite verification request")]
    FrozenRequestMismatch,
}

/// Completion is derived from an authentic independent verdict for the frozen merged tree.
pub struct CompositeVerification {
    engine: CompositeAcceptanceEngine,
    frozen_request: VerificationRequest,
    work_revision: WorkRevision,
    frozen_intent_conflict: bool,
}

impl CompositeVerification {
    /// Freeze the exact merged-tree request, including its test suite and environment.
    /// The host includes any registered dynamic smoke tests in that suite.
    pub fn new(
        composite: CompositeRevision,
        frozen_request: VerificationRequest,
        work_revision: WorkRevision,
    ) -> Self {
        Self {
            engine: CompositeAcceptanceEngine::new(
                composite,
                frozen_request.profile.clone(),
                work_revision,
            ),
            frozen_request,
            work_revision,
            frozen_intent_conflict: false,
        }
    }

    pub fn context(&self) -> &CurrentAcceptanceContext {
        self.engine.context()
    }

    pub fn state(&self) -> CompositeVerificationState {
        match self.engine.projection() {
            AcceptanceProjection::Accepted { receipt } => CompositeVerificationState::Passed {
                receipt_id: receipt.clone(),
            },
            AcceptanceProjection::Rejected { receipt }
            | AcceptanceProjection::SpecTestConflict { receipt } => {
                CompositeVerificationState::Failed {
                    receipt_id: receipt.clone(),
                }
            }
            AcceptanceProjection::Unverified { .. }
            | AcceptanceProjection::UserAcceptedUnverified { .. } => {
                CompositeVerificationState::Pending
            }
        }
    }

    pub fn can_declare_complete(&self) -> bool {
        matches!(
            self.engine.projection(),
            AcceptanceProjection::Accepted { .. }
        )
    }

    pub fn advance_workspace_base(&mut self, base: WorkspaceDigest) -> Result<(), CommitError> {
        self.work_revision = self
            .engine
            .advance_workspace_base(self.work_revision, base)?;
        Ok(())
    }

    pub fn apply_receipt(
        &mut self,
        host: &IndependentHostVerifier<'_>,
        request: VerificationRequest,
        receipt: VerificationReceipt,
    ) -> Result<CompositeVerificationState, CompositeVerificationError> {
        if request != self.frozen_request {
            return Err(CompositeVerificationError::FrozenRequestMismatch);
        }
        if self.frozen_intent_conflict {
            return Err(CompositeVerificationError::FrozenIntentConflict);
        }
        let current = self.engine.context().clone();
        let projection = ConflictGate::new(current.work.clone(), current.intent)
            .apply_receipt(host, &request, &receipt)?;
        let committed = self.engine.apply_verdict(
            &current,
            self.work_revision,
            ValidatedVerdict {
                request,
                receipt,
                projection,
                score: None,
            },
        )?;
        self.work_revision = committed.work_revision;
        self.frozen_intent_conflict = matches!(
            committed.projection,
            AcceptanceProjection::SpecTestConflict { .. }
        );
        Ok(self.state())
    }
}
