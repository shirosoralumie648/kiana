//! Concord 在编译前按 Work 核对文件依赖。宿主提供当前授权快照和归档原件，
//! 本模块只比较字节和构造新投影，提交时一并发布现行观测、淘汰记录与索引进度。

use std::collections::{BTreeMap, BTreeSet};

use crate::work_d1::WorkspaceDigest;
use kiana_session::work_d0::observation::{
    LineRange, Observation, ObservationError, SourceDep, WorkPath,
};
use kiana_session::work_d0::{Digest, ObservationId, WorkUid};

use super::{AuthorityDigest, DependencyChange, EvidenceRevision, InvalidReason};

/// 宿主在同一个工作区和授权快照下采集的文件状态。
#[derive(Debug, Clone, Copy)]
pub enum FileState<'a> {
    Present(&'a [u8]),
    Deleted,
    PermissionRevoked,
}

/// 每条活动文件依赖都须有显式状态，缺项会使本次对账失败。
#[derive(Debug, Clone, Copy)]
pub struct TrustedFileSnapshot<'a> {
    pub work: &'a WorkUid,
    pub workspace: &'a WorkspaceDigest,
    pub authority: &'a AuthorityDigest,
    pub files: &'a BTreeMap<WorkPath, FileState<'a>>,
}

/// D0 归档中的文件原件。D0 依赖没有独立锚点字段，原件中指定范围的字节就是锚点。
pub type ArchivedSources<'a> = BTreeMap<(WorkPath, Digest), &'a [u8]>;

/// 当前 Work 的活动观测及供行级对账使用的归档。
#[derive(Debug, Clone, Copy)]
pub struct ScopedEvidence<'a> {
    state: &'a ConcordState,
    archived: &'a ArchivedSources<'a>,
}

/// 宿主持有的现行证据索引。归档中的原始观测和内容不随重戳修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConcordState {
    work: WorkUid,
    revision: EvidenceRevision,
    index_cursor: u64,
    active: BTreeMap<ObservationId, Observation>,
    evicted: BTreeMap<ObservationId, InvalidReason>,
    last_changes: Vec<DependencyChange>,
}

impl ConcordState {
    pub fn new(
        work: WorkUid,
        revision: EvidenceRevision,
        index_cursor: u64,
        observations: impl IntoIterator<Item = Observation>,
    ) -> Result<Self, ReconcileError> {
        let mut active = BTreeMap::new();
        for observation in observations {
            if observation.work != work || observation.historical {
                continue;
            }
            observation.validate()?;
            let id = observation.id.clone();
            if active.insert(id.clone(), observation).is_some() {
                return Err(ReconcileError::DuplicateObservation(id));
            }
        }
        Ok(Self {
            work,
            revision,
            index_cursor,
            active,
            evicted: BTreeMap::new(),
            last_changes: Vec::new(),
        })
    }

    pub fn scoped_evidence<'a>(&'a self, archived: &'a ArchivedSources<'a>) -> ScopedEvidence<'a> {
        ScopedEvidence {
            state: self,
            archived,
        }
    }

    pub fn revision(&self) -> EvidenceRevision {
        self.revision
    }

    pub fn index_cursor(&self) -> u64 {
        self.index_cursor
    }

    pub fn active(&self) -> &BTreeMap<ObservationId, Observation> {
        &self.active
    }

    pub fn evicted(&self) -> &BTreeMap<ObservationId, InvalidReason> {
        &self.evicted
    }

    pub fn last_changes(&self) -> &[DependencyChange] {
        &self.last_changes
    }
}

/// 与源文件和授权快照绑定的对账结果，仅暴露只读投影。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledView {
    state: ConcordState,
    workspace: WorkspaceDigest,
    authority: AuthorityDigest,
}

impl ReconciledView {
    pub fn work(&self) -> &WorkUid {
        &self.state.work
    }

    pub fn workspace(&self) -> &WorkspaceDigest {
        &self.workspace
    }

    pub fn authority(&self) -> &AuthorityDigest {
        &self.authority
    }

    pub fn revision(&self) -> EvidenceRevision {
        self.state.revision
    }

    pub fn index_cursor(&self) -> u64 {
        self.state.index_cursor
    }

    pub fn active(&self) -> &BTreeMap<ObservationId, Observation> {
        self.state.active()
    }

    pub fn evicted(&self) -> &BTreeMap<ObservationId, InvalidReason> {
        self.state.evicted()
    }

    pub fn changes(&self) -> &[DependencyChange] {
        self.state.last_changes()
    }

    /// 由独立夹具标记只受无关编辑影响的观测，避免用对账判定验证自身。
    pub fn metrics(&self, unaffected: &BTreeSet<ObservationId>) -> ReconcileMetrics {
        let mut metrics = ReconcileMetrics::default();
        for change in self.changes() {
            if let DependencyChange::Evict { observation, .. } = change {
                metrics.stale_interceptions += 1;
                metrics.false_invalidations += usize::from(unaffected.contains(observation));
            }
        }
        metrics
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileMetrics {
    pub stale_interceptions: usize,
    pub false_invalidations: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ReconcileError {
    #[error("file snapshot belongs to a different Work")]
    WorkMismatch,
    #[error("duplicate observation {0:?}")]
    DuplicateObservation(ObservationId),
    #[error("file snapshot is missing {0:?}")]
    MissingFile(WorkPath),
    #[error("archived source {path:?} at {digest} is missing")]
    MissingArchivedSource { path: WorkPath, digest: Digest },
    #[error("archived source {path:?} does not match digest {digest}")]
    ArchivedDigestMismatch { path: WorkPath, digest: Digest },
    #[error("evidence revision overflow")]
    RevisionOverflow,
    #[error("evidence index cursor overflow")]
    CursorOverflow,
    #[error(transparent)]
    Observation(#[from] ObservationError),
}

/// 构造一次完整对账。任一输入错误都使整个结果作废，宿主可重新采集快照后重试。
pub fn reconcile(
    view: ScopedEvidence<'_>,
    files: TrustedFileSnapshot<'_>,
) -> Result<ReconciledView, ReconcileError> {
    if &view.state.work != files.work {
        return Err(ReconcileError::WorkMismatch);
    }
    let mut next = view.state.clone();
    next.last_changes.clear();
    let mut digests = BTreeMap::new();
    let mut diffs = BTreeMap::new();
    for (id, observation) in view.state.active() {
        // 无权或删除可直接淘汰，且不需要打开该观测的任何归档。
        let mut unavailable = None;
        for dep in &observation.deps {
            let reason = match files.files.get(&dep.path) {
                Some(FileState::PermissionRevoked) => InvalidReason::PermissionRevoked,
                Some(FileState::Deleted) => InvalidReason::FileDeleted,
                _ => continue,
            };
            if unavailable.is_none() || reason == InvalidReason::PermissionRevoked {
                unavailable = Some(reason);
            }
        }
        let mut restamps = Vec::new();
        let mut reason = unavailable;
        if reason.is_none() {
            for (index, dep) in observation.deps.iter().enumerate() {
                let Some(FileState::Present(bytes)) = files.files.get(&dep.path) else {
                    return Err(ReconcileError::MissingFile(dep.path.clone()));
                };
                let digest = digests
                    .entry(&dep.path)
                    .or_insert_with(|| Digest::from_bytes(bytes));
                if *digest == dep.sha256 {
                    continue;
                }
                if dep.range == LineRange::WholeFile {
                    reason = Some(InvalidReason::UnknownRangeModified);
                    break;
                }
                let diff = match diffs.entry((&dep.path, &dep.sha256)) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let key = (dep.path.clone(), dep.sha256.clone());
                        let old = view.archived.get(&key).ok_or_else(|| {
                            ReconcileError::MissingArchivedSource {
                                path: key.0.clone(),
                                digest: key.1.clone(),
                            }
                        })?;
                        if Digest::from_bytes(old) != dep.sha256 {
                            return Err(ReconcileError::ArchivedDigestMismatch {
                                path: key.0,
                                digest: key.1,
                            });
                        }
                        entry.insert(LineDiff::new(old, bytes))
                    }
                };
                match diff.relocate(dep.range) {
                    Ok(range) => restamps.push((
                        index,
                        SourceDep {
                            path: dep.path.clone(),
                            sha256: digest.clone(),
                            range,
                        },
                    )),
                    Err(invalid) => {
                        reason = Some(invalid);
                        break;
                    }
                }
            }
        }
        if let Some(reason) = reason {
            next.active.remove(id);
            next.evicted.insert(id.clone(), reason);
            next.last_changes.push(DependencyChange::Evict {
                observation: id.clone(),
                reason,
            });
        } else if !restamps.is_empty() {
            let current = next
                .active
                .get_mut(id)
                .expect("active observation must exist");
            for (index, dep) in restamps {
                current.deps[index] = dep.clone();
                next.last_changes.push(DependencyChange::Restamp {
                    observation: id.clone(),
                    dep,
                });
            }
        }
    }
    if !next.last_changes.is_empty() {
        next.revision = next
            .revision
            .next()
            .ok_or(ReconcileError::RevisionOverflow)?;
        next.index_cursor = next
            .index_cursor
            .checked_add(1)
            .ok_or(ReconcileError::CursorOverflow)?;
    }
    Ok(ReconciledView {
        state: next,
        workspace: files.workspace.clone(),
        authority: files.authority.clone(),
    })
}

/// 在宿主独占索引期间重新对账，成功后一次替换状态，失败时原状态保持原样。
/// 无变更的重试保留修订号、游标和上一次已提交的变更。
pub fn apply_reconcile_atomically(
    state: &mut ConcordState,
    archived: &ArchivedSources<'_>,
    files: TrustedFileSnapshot<'_>,
) -> Result<ReconciledView, ReconcileError> {
    let reconciled = reconcile(state.scoped_evidence(archived), files)?;
    if !reconciled.changes().is_empty() {
        *state = reconciled.state.clone();
    }
    Ok(reconciled)
}

/// 精确匹配保留行终止符，支持二进制字节。首尾公共行提供已对齐的区域，
/// 中间变更区域只根据唯一的逐行字节锚点重定位。
struct LineDiff<'a> {
    old: Vec<&'a [u8]>,
    new: Vec<&'a [u8]>,
    prefix: usize,
    suffix: usize,
}

impl<'a> LineDiff<'a> {
    fn new(old: &'a [u8], new: &'a [u8]) -> Self {
        let old: Vec<_> = old.split_inclusive(|byte| *byte == b'\n').collect();
        let new: Vec<_> = new.split_inclusive(|byte| *byte == b'\n').collect();
        let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Self {
            old,
            new,
            prefix,
            suffix,
        }
    }

    fn relocate(&self, range: LineRange) -> Result<LineRange, InvalidReason> {
        let LineRange::Lines { start, end } = range else {
            return Err(InvalidReason::UnknownRangeModified);
        };
        let start = start as usize - 1;
        let end = end as usize - 1;
        let anchor = self
            .old
            .get(start..end)
            .ok_or(InvalidReason::RangeOutOfBounds)?;
        let missing = if end > self.new.len() {
            InvalidReason::RangeOutOfBounds
        } else {
            InvalidReason::LinesModified
        };
        let location = match unique_match(&self.new, anchor) {
            Ok(Some(location)) => location,
            Ok(None) => return Err(missing),
            Err(reason) => return Err(reason),
        };
        let new_end = location + anchor.len();

        // 唯一新锚点若位于公共区域，先验证它没有对应另一处旧锚点。
        let mapped_old = if new_end <= self.prefix {
            Some(location)
        } else if location >= self.new.len() - self.suffix {
            Some(self.old.len() - (self.new.len() - location))
        } else {
            None
        };
        match mapped_old {
            Some(mapped) if mapped != start => return Err(missing),
            None => {
                unique_match(&self.old, anchor)?;
            }
            _ => {}
        }
        let start = u32::try_from(location + 1).map_err(|_| InvalidReason::RangeOutOfBounds)?;
        let end = u32::try_from(new_end + 1).map_err(|_| InvalidReason::RangeOutOfBounds)?;
        Ok(LineRange::Lines { start, end })
    }
}

/// 用 KMP 扫描完整行序列，在找到第二个匹配时即停止，重叠匹配也算歧义。
fn unique_match(lines: &[&[u8]], anchor: &[&[u8]]) -> Result<Option<usize>, InvalidReason> {
    let mut borders = vec![0; anchor.len()];
    let mut matched = 0;
    for index in 1..anchor.len() {
        while matched > 0 && anchor[index] != anchor[matched] {
            matched = borders[matched - 1];
        }
        if anchor[index] == anchor[matched] {
            matched += 1;
        }
        borders[index] = matched;
    }
    matched = 0;
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        while matched > 0 && *line != anchor[matched] {
            matched = borders[matched - 1];
        }
        if *line == anchor[matched] {
            matched += 1;
            if matched == anchor.len() {
                if found.replace(index + 1 - matched).is_some() {
                    return Err(InvalidReason::RelocationAmbiguous);
                }
                matched = borders[matched - 1];
            }
        }
    }
    Ok(found)
}
