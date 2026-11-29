//! WP-D0 观测、来源定位与原始证据归档。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::types::{ArchiveId, Digest, EvidenceRef, ObservationId, WorkUid, canonical_json_digest};
use crate::work_context::WorkContextCheckpoint;

/// 观测校验或归档检索失败。
#[derive(Debug, thiserror::Error)]
pub enum ObservationError {
    #[error("invalid Work path: {0:?}")]
    InvalidPath(PathBuf),
    #[error("path escapes the Work root: {0:?}")]
    PathEscape(PathBuf),
    #[error("could not resolve Work path {path:?}: {source}")]
    PathResolution {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid line range [{start}, {end}): expected 1 <= start < end")]
    InvalidLineRange { start: u32, end: u32 },
    #[error("invalid observation: {0}")]
    InvalidObservation(String),
    #[error("invalid evidence reference: {0}")]
    InvalidEvidence(String),
    #[error("invalid source digest: {0}")]
    InvalidSourceDigest(String),
    #[error("Work mismatch: requested {requested}, found {actual}")]
    CrossWork { requested: WorkUid, actual: WorkUid },
    #[error("observation ID {id:?} is already registered for Work {work}")]
    DuplicateObservation { work: WorkUid, id: ObservationId },
    #[error("archive entry {0:?} is missing")]
    MissingArchive(ArchiveId),
    #[error("archive entry {0:?} refers to a different evidence ID")]
    EvidenceIdMismatch(ArchiveId),
    #[error("evidence length mismatch: expected {expected}, got {actual}")]
    LengthMismatch { expected: u64, actual: u64 },
    #[error("digest mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: Digest, actual: Digest },
    #[error("source {path:?} with digest {digest} is missing from the Work archive")]
    MissingSource { path: WorkPath, digest: Digest },
}

/// 相对于 Work 根目录的 UTF-8 路径，分隔符固定为 `/`。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct WorkPath(String);

impl WorkPath {
    /// 校验当前文件系统中每个已存在的前缀，允许根目录内尚未创建的文件。
    pub fn normalize(work_root: &Path, candidate: &Path) -> Result<Self, ObservationError> {
        let invalid_path = || ObservationError::InvalidPath(candidate.to_owned());
        let path_escape = || ObservationError::PathEscape(candidate.to_owned());
        let candidate_text = candidate.to_str().ok_or_else(invalid_path)?;
        if candidate_text.is_empty() || candidate_text.contains('\0') {
            return Err(invalid_path());
        }
        if candidate
            .components()
            .any(|part| part == Component::ParentDir)
        {
            return Err(path_escape());
        }

        let root = work_root
            .canonicalize()
            .map_err(|source| ObservationError::PathResolution {
                path: work_root.to_owned(),
                source,
            })?;
        if !root.is_dir() {
            return Err(ObservationError::InvalidPath(work_root.to_owned()));
        }
        let relative = if candidate.is_absolute() {
            candidate
                .strip_prefix(work_root)
                .or_else(|_| candidate.strip_prefix(&root))
                .map_err(|_| path_escape())?
        } else {
            candidate
        };

        let mut parts = Vec::new();
        let mut prefix = root.clone();
        let mut resolves_to_root = true;
        for component in relative.components() {
            let part = match component {
                Component::CurDir => continue,
                Component::Normal(part) => part,
                _ => return Err(path_escape()),
            };
            let text = part.to_str().ok_or_else(invalid_path)?;
            if text.contains('\\') {
                return Err(invalid_path());
            }
            parts.push(text);
            prefix.push(part);

            // 先检查链接本身，避免把悬空链接当作普通的缺失路径。
            let resolution_error = |source| ObservationError::PathResolution {
                path: prefix.clone(),
                source,
            };
            match fs::symlink_metadata(&prefix) {
                Ok(_) => {
                    let resolved = prefix.canonicalize().map_err(resolution_error)?;
                    if !resolved.starts_with(&root) {
                        return Err(path_escape());
                    }
                    resolves_to_root = resolved == root;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => resolves_to_root = false,
                Err(error) => return Err(resolution_error(error)),
            }
        }
        if resolves_to_root {
            return Err(invalid_path());
        }
        Ok(Self(parts.join("/")))
    }

    /// 返回规范化后的相对路径。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 一基、半开的行范围，或显式的整文件范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineRange {
    Lines { start: u32, end: u32 },
    WholeFile,
}

impl LineRange {
    /// 构造 `[start, end)`。
    pub fn new(start: u32, end: u32) -> Result<Self, ObservationError> {
        let range = Self::Lines { start, end };
        range.validate()?;
        Ok(range)
    }

    /// 校验直接构造的行范围。
    pub fn validate(&self) -> Result<(), ObservationError> {
        if let Self::Lines { start, end } = *self
            && (start == 0 || end <= start)
        {
            return Err(ObservationError::InvalidLineRange { start, end });
        }
        Ok(())
    }
}

/// 观测所依赖的文件摘要和读取范围。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDep {
    pub path: WorkPath,
    pub sha256: Digest,
    pub range: LineRange,
}

impl SourceDep {
    /// 路径在构造时校验，此处复核摘要格式和行范围。
    pub fn validate(&self) -> Result<(), ObservationError> {
        Digest::parse(self.sha256.as_str()).map_err(ObservationError::InvalidSourceDigest)?;
        self.range.validate()
    }
}

/// 与所属 Work 和原始证据绑定的观测。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub id: ObservationId,
    pub work: WorkUid,
    pub deps: Vec<SourceDep>,
    pub raw: EvidenceRef,
    pub archive: Option<ArchiveId>,
    pub historical: bool,
}

impl Observation {
    /// 校验观测、原件引用和来源元数据。
    pub fn validate(&self) -> Result<(), ObservationError> {
        if self.raw.work != self.work {
            return Err(cross_work(&self.work, &self.raw.work));
        }
        self.raw
            .validate()
            .map_err(ObservationError::InvalidEvidence)?;
        ObservationId::new(self.id.as_str()).map_err(ObservationError::InvalidObservation)?;
        for dep in &self.deps {
            dep.validate()?;
        }
        Ok(())
    }
}

/// 旧上下文 checkpoint 仅用于历史候选，保留摘要及其覆盖的条目身份。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoricalCheckpointCandidate {
    pub checkpoint: WorkContextCheckpoint,
    pub historical: bool,
}

impl HistoricalCheckpointCandidate {
    /// 返回旧摘要所覆盖的会话条目 ID，保持原有顺序。
    pub fn covered_entry_ids(&self) -> &[String] {
        &self.checkpoint.covered_entry_ids
    }
}

impl From<WorkContextCheckpoint> for HistoricalCheckpointCandidate {
    fn from(checkpoint: WorkContextCheckpoint) -> Self {
        Self {
            checkpoint,
            historical: true,
        }
    }
}

impl From<&WorkContextCheckpoint> for HistoricalCheckpointCandidate {
    fn from(checkpoint: &WorkContextCheckpoint) -> Self {
        Self::from(checkpoint.clone())
    }
}

/// 按 Work 隔离的只读观测查询接口。
pub trait ObservationRegistry {
    fn get(&self, work: &WorkUid, id: &ObservationId) -> Option<&Observation>;
    fn list_for_work(&self, work: &WorkUid) -> Vec<&Observation>;
}

/// 归档地址绑定 Work、证据 ID 和内容摘要；同一 Work 内的字节按摘要去重。
#[derive(Debug, Default)]
pub struct ContentAddressedArchive {
    entries: BTreeMap<ArchiveId, EvidenceRef>,
    blobs: BTreeMap<WorkUid, BTreeMap<Digest, Vec<u8>>>,
}

impl ContentAddressedArchive {
    /// 保存原始字节，返回可重复寻址的归档 ID 和原件引用。
    pub fn store(
        &mut self,
        work: &WorkUid,
        id: impl Into<String>,
        bytes: impl AsRef<[u8]>,
    ) -> Result<(ArchiveId, EvidenceRef), ObservationError> {
        let bytes = bytes.as_ref();
        let raw = EvidenceRef {
            id: id.into(),
            work: work.clone(),
            sha256: Digest::from_bytes(bytes),
            byte_len: bytes.len() as u64,
            media_type: None,
        };
        raw.validate().map_err(ObservationError::InvalidEvidence)?;
        let address = serde_json::json!([work, raw.id, raw.sha256]);
        let archive_id = ArchiveId(canonical_json_digest(&address).0);
        self.blobs
            .entry(work.clone())
            .or_default()
            .entry(raw.sha256.clone())
            .or_insert_with(|| bytes.to_vec());
        self.entries
            .entry(archive_id.clone())
            .or_insert_with(|| raw.clone());
        Ok((archive_id, raw))
    }

    /// 校验 Work 归属并重新计算原始字节的摘要。
    pub fn load_verified(
        &self,
        work: &WorkUid,
        archive_id: &ArchiveId,
        expected: &EvidenceRef,
    ) -> Result<Vec<u8>, ObservationError> {
        self.verified_bytes(work, archive_id, expected)
            .map(<[u8]>::to_vec)
    }

    fn verified_bytes(
        &self,
        work: &WorkUid,
        archive_id: &ArchiveId,
        expected: &EvidenceRef,
    ) -> Result<&[u8], ObservationError> {
        if &expected.work != work {
            return Err(cross_work(work, &expected.work));
        }
        expected
            .validate()
            .map_err(ObservationError::InvalidEvidence)?;
        let missing = || ObservationError::MissingArchive(archive_id.clone());
        let entry = self.entries.get(archive_id).ok_or_else(missing)?;
        if &entry.work != work {
            return Err(cross_work(work, &entry.work));
        }
        if entry.id != expected.id {
            return Err(ObservationError::EvidenceIdMismatch(archive_id.clone()));
        }
        let bytes = self.blob(work, &entry.sha256).ok_or_else(missing)?;
        let actual = Digest::from_bytes(bytes);
        for digest in [&entry.sha256, &expected.sha256] {
            if &actual != digest {
                return Err(ObservationError::DigestMismatch {
                    expected: digest.clone(),
                    actual,
                });
            }
        }
        let actual = bytes.len() as u64;
        if actual != expected.byte_len {
            return Err(ObservationError::LengthMismatch {
                expected: expected.byte_len,
                actual,
            });
        }
        Ok(bytes)
    }

    fn blob(&self, work: &WorkUid, digest: &Digest) -> Option<&[u8]> {
        self.blobs.get(work)?.get(digest).map(Vec::as_slice)
    }

    fn verify_source(&self, work: &WorkUid, dep: &SourceDep) -> Result<(), ObservationError> {
        let bytes =
            self.blob(work, &dep.sha256)
                .ok_or_else(|| ObservationError::MissingSource {
                    path: dep.path.clone(),
                    digest: dep.sha256.clone(),
                })?;
        let actual = Digest::from_bytes(bytes);
        if actual != dep.sha256 {
            return Err(ObservationError::DigestMismatch {
                expected: dep.sha256.clone(),
                actual,
            });
        }
        Ok(())
    }
}

fn cross_work(requested: &WorkUid, actual: &WorkUid) -> ObservationError {
    ObservationError::CrossWork {
        requested: requested.clone(),
        actual: actual.clone(),
    }
}

/// 以内存保存按 Work 和稳定 ID 分组的观测。
#[derive(Debug, Default)]
pub struct InMemoryObservationRegistry {
    observations: BTreeMap<WorkUid, BTreeMap<ObservationId, Observation>>,
}

impl InMemoryObservationRegistry {
    /// 注册观测；若引用归档，则验证同一 Work 下的原件和所有来源字节。
    /// 独立于原件的来源字节须先通过 `ContentAddressedArchive::store` 保存。
    pub fn register(
        &mut self,
        obs: Observation,
        archive: Option<&ContentAddressedArchive>,
    ) -> Result<(), ObservationError> {
        obs.validate()?;
        if let Some(archive_id) = &obs.archive {
            let archive =
                archive.ok_or_else(|| ObservationError::MissingArchive(archive_id.clone()))?;
            archive.verified_bytes(&obs.work, archive_id, &obs.raw)?;
            for dep in &obs.deps {
                archive.verify_source(&obs.work, dep)?;
            }
        }
        if let Some(existing) = self.get(&obs.work, &obs.id) {
            if existing == &obs {
                return Ok(());
            }
            return Err(ObservationError::DuplicateObservation {
                work: obs.work,
                id: obs.id,
            });
        }
        self.observations
            .entry(obs.work.clone())
            .or_default()
            .insert(obs.id.clone(), obs);
        Ok(())
    }
}

impl ObservationRegistry for InMemoryObservationRegistry {
    fn get(&self, work: &WorkUid, id: &ObservationId) -> Option<&Observation> {
        self.observations.get(work)?.get(id)
    }

    fn list_for_work(&self, work: &WorkUid) -> Vec<&Observation> {
        self.observations
            .get(work)
            .into_iter()
            .flat_map(BTreeMap::values)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_d0_observation_archive_detects_tampered_blob() {
        let work = WorkUid("work".into());
        let mut archive = ContentAddressedArchive::default();
        let (id, raw) = archive.store(&work, "raw", b"original").unwrap();
        archive
            .blobs
            .get_mut(&work)
            .unwrap()
            .insert(raw.sha256.clone(), b"modified".to_vec());

        assert!(matches!(
            archive.load_verified(&work, &id, &raw),
            Err(ObservationError::DigestMismatch { .. })
        ));
    }
}
