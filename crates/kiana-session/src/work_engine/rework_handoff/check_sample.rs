//! 用户同意后保存的本地检查样例：只含列名、预期顺序和虚构数据，可预览、可删除、可复测。
//!
//! 样例只保存在本地 Work 账本目录下，不上传原表，也不自动修改长期规则。

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::work_d0::WorkUid;

use super::super::{WorkEngine, WorkEngineError};

const SAMPLE_VERSION: u32 = 1;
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
    pub(crate) consent: bool,
}

/// 预览结果，明确说明需要同意以及本地边界。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckSamplePreview {
    pub(crate) draft: CheckSampleDraft,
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
    pub(crate) local_only: bool,
    pub(crate) created_at_ms: u64,
}

fn sample_version() -> u32 {
    SAMPLE_VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckSampleFile {
    #[serde(default = "sample_version")]
    version: u32,
    #[serde(default)]
    samples: Vec<CheckSample>,
}

impl Default for CheckSampleFile {
    fn default() -> Self {
        Self {
            version: SAMPLE_VERSION,
            samples: Vec::new(),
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
    /// 预览本地检查样例，不写盘。
    pub(crate) async fn preview_check_sample(
        &self,
        uid: &WorkUid,
        draft: CheckSampleDraft,
    ) -> Result<CheckSamplePreview, WorkEngineError> {
        self.writable_work_header(uid).await?;
        preview_check_sample_draft(draft)
    }

    /// 用户明确同意后保存本地检查样例。
    pub(crate) async fn save_check_sample(
        &self,
        uid: &WorkUid,
        request: CheckSampleSaveRequest,
    ) -> Result<CheckSample, WorkEngineError> {
        self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        save_check_sample_file(
            &root,
            &session,
            uid,
            request.sample,
            request.consent,
            crate::approval_broker::now_ms(),
        )
    }

    /// 列出当前会话保存的本地检查样例。
    pub(crate) async fn list_check_samples(
        &self,
        uid: &WorkUid,
    ) -> Result<Vec<CheckSample>, WorkEngineError> {
        self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        list_check_samples_file(&root, &session)
    }

    /// 删除一条本地检查样例。
    pub(crate) async fn delete_check_sample(
        &self,
        uid: &WorkUid,
        sample_id: &str,
    ) -> Result<bool, WorkEngineError> {
        self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        delete_check_sample_file(&root, &session, sample_id)
    }

    /// 用保存的样例复测一个新交付的列顺序和虚构数据。
    pub(crate) async fn retest_check_sample(
        &self,
        uid: &WorkUid,
        sample_id: &str,
        candidate: CheckSampleCandidate,
    ) -> Result<CheckSampleResult, WorkEngineError> {
        self.writable_work_header(uid).await?;
        let root = self.ledger()?.root().to_path_buf();
        let session = self.session().session_id();
        retest_check_sample_file(&root, &session, sample_id, &candidate)
    }
}

pub(super) fn samples_path(root: &Path, session: &str) -> PathBuf {
    let key = crate::subagent::result::sha256_json(&serde_json::json!([session]));
    root.join(format!("rework-check-samples-{key}.json"))
}

fn load_samples_file(root: &Path, session: &str) -> Result<CheckSampleFile, WorkEngineError> {
    let path = samples_path(root, session);
    match super::super::storage::read_text(&path, MAX_SAMPLE_FILE_BYTES) {
        Ok(data) => {
            let file: CheckSampleFile = serde_json::from_str(&data).map_err(|_| {
                WorkEngineError::State("The local check sample file is invalid.".into())
            })?;
            if file.version != SAMPLE_VERSION {
                return Err(WorkEngineError::State(
                    "The local check sample file version is unsupported.".into(),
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

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn normalize_draft(draft: CheckSampleDraft) -> CheckSampleDraft {
    CheckSampleDraft {
        name: draft.name.trim().to_owned(),
        columns: draft
            .columns
            .into_iter()
            .map(|column| column.trim().to_owned())
            .collect(),
        expected_order: draft
            .expected_order
            .into_iter()
            .map(|column| column.trim().to_owned())
            .collect(),
        fictional_data: draft.fictional_data,
        source_run_id: draft
            .source_run_id
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        source_delivery_version: draft
            .source_delivery_version
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    }
}

fn validate_draft(draft: &CheckSampleDraft) -> Result<(), WorkEngineError> {
    if draft.name.is_empty()
        || draft.name.chars().count() > MAX_NAME_CHARS
        || has_control(&draft.name)
    {
        return Err(WorkEngineError::Invalid(format!(
            "Sample name must be 1..{MAX_NAME_CHARS} visible characters."
        )));
    }
    if draft.columns.is_empty() || draft.columns.len() > MAX_COLUMNS {
        return Err(WorkEngineError::Invalid(format!(
            "Sample columns must contain 1..{MAX_COLUMNS} names."
        )));
    }
    let mut columns = BTreeSet::new();
    for column in &draft.columns {
        if column.is_empty() || column.chars().count() > MAX_COLUMN_CHARS || has_control(column) {
            return Err(WorkEngineError::Invalid(format!(
                "Sample column names must be 1..{MAX_COLUMN_CHARS} visible characters."
            )));
        }
        if !columns.insert(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "Duplicate sample column '{column}'."
            )));
        }
    }
    if draft.expected_order.len() != draft.columns.len() {
        return Err(WorkEngineError::Invalid(
            "expectedOrder must list every column exactly once.".into(),
        ));
    }
    let mut expected = BTreeSet::new();
    for column in &draft.expected_order {
        if !columns.contains(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "expectedOrder contains unknown column '{column}'."
            )));
        }
        if !expected.insert(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "Duplicate expectedOrder column '{column}'."
            )));
        }
    }
    if draft.fictional_data.len() > MAX_ROWS {
        return Err(WorkEngineError::Invalid(format!(
            "Sample fictional data must have at most {MAX_ROWS} rows."
        )));
    }
    for row in &draft.fictional_data {
        if row.is_empty() {
            return Err(WorkEngineError::Invalid(
                "Sample fictional data row must not be empty.".into(),
            ));
        }
        for (key, value) in row {
            if key.is_empty() || key.chars().count() > MAX_COLUMN_CHARS || has_control(key) {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data column names must be 1..{MAX_COLUMN_CHARS} visible characters."
                )));
            }
            if !columns.contains(key.as_str()) {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data column '{key}' is not in columns."
                )));
            }
            let encoded = kiana_json::stringify_native(value);
            if encoded.chars().count() > MAX_CELL_CHARS {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data value for '{key}' exceeds {MAX_CELL_CHARS} characters."
                )));
            }
        }
    }
    for (label, value) in [
        ("sourceRunId", &draft.source_run_id),
        ("sourceDeliveryVersion", &draft.source_delivery_version),
    ] {
        if let Some(value) = value
            && (value.is_empty() || value.chars().count() > MAX_COLUMN_CHARS || has_control(value))
        {
            return Err(WorkEngineError::Invalid(format!(
                "{label} must be 1..{MAX_COLUMN_CHARS} visible characters when present."
            )));
        }
    }
    Ok(())
}

pub(super) fn preview_check_sample_draft(
    draft: CheckSampleDraft,
) -> Result<CheckSamplePreview, WorkEngineError> {
    let draft = normalize_draft(draft);
    validate_draft(&draft)?;
    let text = format!(
        "本地检查样例预览：名称“{}”，列 {} 个，预期顺序：{}，虚构数据 {} 行。保存前需要你明确同意。只保存在本地，不上传原表，不自动修改长期规则。",
        draft.name,
        draft.columns.len(),
        draft.expected_order.join(" → "),
        draft.fictional_data.len(),
    );
    Ok(CheckSamplePreview {
        draft,
        requires_consent: true,
        saved: false,
        local_only: true,
        uploads_original_table: false,
        changes_long_term_rules: false,
        text,
    })
}

pub(super) fn save_check_sample_file(
    root: &Path,
    session: &str,
    work_uid: &WorkUid,
    draft: CheckSampleDraft,
    consent: bool,
    now_ms: u64,
) -> Result<CheckSample, WorkEngineError> {
    if !consent {
        return Err(WorkEngineError::Refused(
            "Saving a local check sample requires explicit consent after preview.".into(),
        ));
    }
    let draft = normalize_draft(draft);
    validate_draft(&draft)?;
    let path = samples_path(root, session);
    let _lock = kiana_core::file_lock::FileLock::acquire_with_timeout(
        path.with_extension("lock"),
        Duration::from_secs(2),
    )?;
    let mut file = load_samples_file(root, session)?;
    if file.samples.len() >= MAX_SAMPLES {
        return Err(WorkEngineError::Invalid(format!(
            "At most {MAX_SAMPLES} local check samples are kept."
        )));
    }
    let sample = CheckSample {
        id: uuid::Uuid::new_v4().to_string(),
        work_uid: work_uid.as_str().to_owned(),
        name: draft.name,
        columns: draft.columns,
        expected_order: draft.expected_order,
        fictional_data: draft.fictional_data,
        source_run_id: draft.source_run_id,
        source_delivery_version: draft.source_delivery_version,
        local_only: true,
        created_at_ms: now_ms,
    };
    file.samples.push(sample.clone());
    persist_samples_file(root, session, &file)?;
    Ok(sample)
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
    let _lock = kiana_core::file_lock::FileLock::acquire_with_timeout(
        path.with_extension("lock"),
        Duration::from_secs(2),
    )?;
    let mut file = load_samples_file(root, session)?;
    let before = file.samples.len();
    file.samples.retain(|sample| sample.id != sample_id);
    if file.samples.len() == before {
        return Ok(false);
    }
    if file.samples.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    } else {
        persist_samples_file(root, session, &file)?;
    }
    Ok(true)
}

pub(super) fn retest_check_sample_file(
    root: &Path,
    session: &str,
    sample_id: &str,
    candidate: &CheckSampleCandidate,
) -> Result<CheckSampleResult, WorkEngineError> {
    let file = load_samples_file(root, session)?;
    let sample = file
        .samples
        .iter()
        .find(|sample| sample.id == sample_id)
        .ok_or_else(|| {
            WorkEngineError::NotFound(format!("Unknown local check sample '{sample_id}'."))
        })?;
    Ok(retest_check_sample_value(sample, candidate))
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
