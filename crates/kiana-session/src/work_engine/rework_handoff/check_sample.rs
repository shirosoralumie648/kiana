//! 用户同意后保存的本地检查样例：只含列名、预期顺序和虚构数据，可预览、可删除、可复测。
//!
//! 样例只保存在本地 Work 账本目录下，不上传原表，也不自动修改长期规则。

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::work_d0::WorkUid;

use super::super::{WorkEngine, WorkEngineError};

mod draft;
mod preview;
pub(super) use draft::preview_check_sample_draft;
use draft::{normalize_draft, source_run_digest, validate_draft};
pub(super) use preview::{
    SamplePreviewContext, SampleSaveContext, preview_check_sample_file, save_check_sample_file,
};

const SAMPLE_VERSION: u32 = 2;
const LEGACY_SAMPLE_VERSION: u32 = 1;
const MAX_SAMPLE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SAMPLES: usize = 128;
const MAX_COLUMNS: usize = 64;
const MAX_ROWS: usize = 200;
const MAX_NAME_CHARS: usize = 128;
const MAX_COLUMN_CHARS: usize = 128;
const MAX_CELL_CHARS: usize = 512;

/// 保存前的样例草稿。预览和保存使用同一份结构。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSampleDraft {
    pub(crate) name: String,
    pub(crate) columns: Vec<String>,
    pub(crate) expected_order: Vec<String>,
    #[serde(default)]
    pub(crate) fictional_data: Vec<BTreeMap<String, Value>>,
    #[serde(default)]
    pub(crate) source_run_id: Option<String>,
    #[serde(default)]
    pub(crate) source_delivery_version: Option<String>,
}

/// 保存样例的请求：必须在预览之后带上明确同意。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSampleSaveRequest {
    pub(crate) sample: CheckSampleDraft,
    pub(crate) preview_id: String,
    pub(crate) consent: bool,
}

/// 预览结果，明确说明需要同意以及本地边界。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSamplePreview {
    pub(crate) draft: CheckSampleDraft,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) preview_id: Option<String>,
    pub(crate) work_revision_at_preview: Option<u64>,
    pub(crate) source_run_known_at_preview: bool,
    pub(crate) source_run_result_digest: Option<String>,
    pub(crate) source_version_verified: bool,
    pub(crate) shared_within_session: bool,
    pub(crate) requires_consent: bool,
    pub(crate) saved: bool,
    pub(crate) local_only: bool,
    pub(crate) uploads_original_table: bool,
    pub(crate) changes_long_term_rules: bool,
    pub(crate) text: String,
}

/// 已保存的本地检查样例。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSample {
    pub(crate) id: String,
    pub(crate) work_uid: String,
    pub(crate) name: String,
    pub(crate) columns: Vec<String>,
    pub(crate) expected_order: Vec<String>,
    pub(crate) fictional_data: Vec<BTreeMap<String, Value>>,
    pub(crate) source_run_id: Option<String>,
    pub(crate) source_delivery_version: Option<String>,
    #[serde(default)]
    pub(crate) source_run_known_at_save: bool,
    #[serde(default)]
    pub(crate) work_revision_at_save: Option<u64>,
    #[serde(default)]
    pub(crate) source_run_result_digest_at_save: Option<String>,
    #[serde(default)]
    pub(crate) source_version_verified: bool,
    #[serde(default = "shared_by_default")]
    pub(crate) shared_within_session: bool,
    pub(crate) local_only: bool,
    pub(crate) created_at_ms: u64,
}

fn sample_version() -> u32 {
    LEGACY_SAMPLE_VERSION
}

fn shared_by_default() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckSampleFile {
    #[serde(default = "sample_version")]
    version: u32,
    #[serde(default)]
    samples: Vec<CheckSample>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    previews: Vec<preview::PreviewReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    completed_previews: Vec<preview::CompletedPreview>,
}

impl Default for CheckSampleFile {
    fn default() -> Self {
        Self {
            version: SAMPLE_VERSION,
            samples: Vec::new(),
            previews: Vec::new(),
            completed_previews: Vec::new(),
        }
    }
}

/// 复测时传入的新交付列顺序和虚构数据。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckSampleCandidate {
    #[serde(default)]
    pub(crate) columns: Vec<String>,
    #[serde(default)]
    pub(crate) rows: Vec<BTreeMap<String, Value>>,
}

/// 一次复测的结果。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSampleResult {
    pub(crate) sample_id: String,
    pub(crate) passed: bool,
    pub(crate) expected_order: Vec<String>,
    pub(crate) actual_order: Vec<String>,
    pub(crate) mismatches: Vec<String>,
    pub(crate) text: String,
}

impl WorkEngine {
    /// 预览本地检查样例；仅持久化有界的预览凭据，不保存草稿内容。
    pub(crate) async fn preview_check_sample(
        &self,
        uid: &WorkUid,
        draft: CheckSampleDraft,
    ) -> Result<CheckSamplePreview, WorkEngineError> {
        self.ensure_execution()?;
        let work = uid.clone();
        super::owner_guard::with_owner(self, uid, move |header, session, root| {
            let mut result = preview_check_sample_draft(draft)?;
            let source_digest = source_run_digest(&header, &result.draft)?;
            result.source_run_known_at_preview = source_digest.is_some();
            result.source_run_result_digest = source_digest.clone();
            result.work_revision_at_preview = Some(header.revision);
            result.preview_id = Some(preview_check_sample_file(
                &root,
                &session,
                SamplePreviewContext {
                    uid: &work,
                    owner_epoch: header.owner_epoch,
                    work_revision: header.revision,
                    source_run_digest: source_digest.as_deref(),
                    now_ms: crate::approval_broker::now_ms(),
                },
                &result.draft,
            )?);
            Ok(result)
        })
        .await
    }

    /// 用户明确同意后保存本地检查样例。
    pub(crate) async fn save_check_sample(
        &self,
        uid: &WorkUid,
        request: CheckSampleSaveRequest,
    ) -> Result<CheckSample, WorkEngineError> {
        self.ensure_execution()?;
        let work = uid.clone();
        super::owner_guard::with_owner(self, uid, move |header, session, root| {
            let CheckSampleSaveRequest {
                sample,
                preview_id,
                consent,
            } = request;
            let draft = normalize_draft(sample);
            validate_draft(&draft)?;
            let source_run_digest = source_run_digest(&header, &draft)?;
            save_check_sample_file(
                &root,
                &session,
                SampleSaveContext {
                    uid: &work,
                    owner_epoch: header.owner_epoch,
                    work_revision: header.revision,
                    source_run_digest,
                    now_ms: crate::approval_broker::now_ms(),
                },
                CheckSampleSaveRequest {
                    sample: draft,
                    preview_id,
                    consent,
                },
            )
        })
        .await
    }

    /// 列出当前会话保存的本地检查样例。
    pub(crate) async fn list_check_samples(
        &self,
        uid: &WorkUid,
    ) -> Result<Vec<CheckSample>, WorkEngineError> {
        super::owner_guard::with_owner(self, uid, move |_, session, root| {
            list_check_samples_file(&root, &session)
        })
        .await
    }

    /// 删除一条本地检查样例。
    pub(crate) async fn delete_check_sample(
        &self,
        uid: &WorkUid,
        sample_id: &str,
    ) -> Result<bool, WorkEngineError> {
        self.ensure_execution()?;
        let id = sample_id.to_owned();
        super::owner_guard::with_owner(self, uid, move |_, session, root| {
            delete_check_sample_file(&root, &session, &id)
        })
        .await
    }

    /// 用保存的样例复测一个新交付的列顺序和虚构数据。
    pub(crate) async fn retest_check_sample(
        &self,
        uid: &WorkUid,
        sample_id: &str,
        candidate: CheckSampleCandidate,
    ) -> Result<CheckSampleResult, WorkEngineError> {
        let id = sample_id.to_owned();
        let sample = super::owner_guard::with_owner(self, uid, move |_, session, root| {
            lookup_check_sample_file(&root, &session, &id)
        })
        .await?;
        Ok(retest_check_sample_value(&sample, &candidate))
    }
}

pub(super) fn samples_path(root: &Path, session: &str) -> PathBuf {
    let key = crate::subagent::result::sha256_json(&serde_json::json!([session]));
    root.join(format!("rework-check-samples-{key}.json"))
}

fn try_sample_lock(path: &Path) -> Result<kiana_core::file_lock::FileLock, WorkEngineError> {
    kiana_core::file_lock::FileLock::try_acquire_exclusive(path.with_extension("lock"))?
        .ok_or_else(|| WorkEngineError::Refused("The local sample store is busy; retry.".into()))
}

fn load_samples_file(root: &Path, session: &str) -> Result<CheckSampleFile, WorkEngineError> {
    let path = samples_path(root, session);
    match super::super::storage::read_text(&path, MAX_SAMPLE_FILE_BYTES) {
        Ok(data) => {
            let mut file: CheckSampleFile = serde_json::from_str(&data).map_err(|_| {
                WorkEngineError::State("The local check sample file is invalid.".into())
            })?;
            match file.version {
                LEGACY_SAMPLE_VERSION
                    if file.previews.is_empty() && file.completed_previews.is_empty() =>
                {
                    file.version = SAMPLE_VERSION;
                }
                LEGACY_SAMPLE_VERSION => {
                    return Err(WorkEngineError::State(
                        "Legacy sample files cannot contain preview metadata.".into(),
                    ));
                }
                SAMPLE_VERSION => {}
                _ => {
                    return Err(WorkEngineError::State(
                        "The local check sample file version is unsupported.".into(),
                    ));
                }
            }
            if file.samples.iter().any(|sample| {
                sample.source_version_verified
                    || !sample.shared_within_session
                    || (sample.source_run_known_at_save
                        && (sample.source_run_id.is_none()
                            || sample.work_revision_at_save.is_none()
                            || sample.source_run_result_digest_at_save.is_none()))
                    || (!sample.source_run_known_at_save
                        && sample.source_run_result_digest_at_save.is_some())
                    || sample
                        .source_run_result_digest_at_save
                        .as_ref()
                        .is_some_and(|digest| {
                            digest.len() != 64
                                || !digest.bytes().all(|byte| {
                                    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                                })
                        })
            }) {
                return Err(WorkEngineError::State(
                    "The local sample source metadata is inconsistent.".into(),
                ));
            }
            Ok(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(CheckSampleFile::default()),
        Err(error) => Err(error.into()),
    }
}

fn persist_samples_file(
    root: &Path,
    session: &str,
    file: &CheckSampleFile,
) -> Result<(), WorkEngineError> {
    let path = samples_path(root, session);
    let value = serde_json::to_value(file).map_err(io::Error::other)?;
    let encoded = kiana_json::stringify_native(&value);
    if encoded.len() as u64 > MAX_SAMPLE_FILE_BYTES {
        return Err(WorkEngineError::Invalid(
            "Local check samples exceed their storage budget.".into(),
        ));
    }
    kiana_config::atomic_file::write_atomic(
        &path,
        encoded.as_bytes(),
        kiana_config::atomic_file::AtomicWriteMode::Private,
    )?;
    Ok(())
}

pub(super) fn list_check_samples_file(
    root: &Path,
    session: &str,
) -> Result<Vec<CheckSample>, WorkEngineError> {
    Ok(load_samples_file(root, session)?.samples)
}

pub(super) fn delete_check_sample_file(
    root: &Path,
    session: &str,
    sample_id: &str,
) -> Result<bool, WorkEngineError> {
    let path = samples_path(root, session);
    let _lock = try_sample_lock(&path)?;
    let mut file = load_samples_file(root, session)?;
    let before = file.samples.len();
    file.samples.retain(|sample| sample.id != sample_id);
    if file.samples.len() == before {
        return Ok(false);
    }
    file.completed_previews
        .retain(|item| item.sample_id != sample_id);
    // Atomic replacement and directory sync make removal durable. Keep an
    // empty versioned file instead of unlinking without a durable directory sync.
    persist_samples_file(root, session, &file)?;
    Ok(true)
}

pub(super) fn lookup_check_sample_file(
    root: &Path,
    session: &str,
    sample_id: &str,
) -> Result<CheckSample, WorkEngineError> {
    let file = load_samples_file(root, session)?;
    file.samples
        .into_iter()
        .find(|sample| sample.id == sample_id)
        .ok_or_else(|| {
            WorkEngineError::NotFound(format!("Unknown local check sample '{sample_id}'."))
        })
}

pub(super) fn retest_check_sample_value(
    sample: &CheckSample,
    candidate: &CheckSampleCandidate,
) -> CheckSampleResult {
    let actual_order: Vec<String> = candidate
        .columns
        .iter()
        .map(|column| column.trim().to_owned())
        .collect();
    let mut mismatches = Vec::new();
    if actual_order != sample.expected_order {
        mismatches.push(format!(
            "列顺序与预期不一致：预期 [{}]，实际 [{}]",
            sample.expected_order.join(", "),
            actual_order.join(", ")
        ));
    }
    for column in &sample.expected_order {
        if !actual_order.iter().any(|actual| actual == column) {
            mismatches.push(format!("缺少预期列：{column}"));
        }
    }
    for column in &actual_order {
        if !sample
            .expected_order
            .iter()
            .any(|expected| expected == column)
        {
            mismatches.push(format!("出现未预期的列：{column}"));
        }
    }
    for (index, row) in candidate.rows.iter().enumerate() {
        for column in &actual_order {
            if !row.contains_key(column) {
                mismatches.push(format!("第 {} 行缺少列：{column}", index + 1));
            }
        }
        for key in row.keys() {
            if !actual_order.iter().any(|actual| actual == key) {
                mismatches.push(format!("第 {} 行出现未预期的列：{key}", index + 1));
            }
        }
    }
    let passed = mismatches.is_empty();
    let text = if passed {
        "复测结果：通过。列顺序与预期一致。".to_owned()
    } else {
        format!("复测结果：失败（{}）。", mismatches.join("；"))
    };
    CheckSampleResult {
        sample_id: sample.id.clone(),
        passed,
        expected_order: sample.expected_order.clone(),
        actual_order,
        mismatches,
        text,
    }
}
