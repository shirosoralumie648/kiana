//! 编辑时的编码处理、目标解析与符号链接说明。

use super::*;
use std::path::PathBuf;

use crate::encoding::{self, DetectedEncoding};
use crate::read::{PriorReadStatus, ReadScope, sandbox_denied_error};

pub(super) async fn default_write_bytes<O: EditOperations + ?Sized>(
    operations: &O,
    absolute_path: &Path,
    content: &[u8],
) -> Result<(), ToolOperationError> {
    match std::str::from_utf8(content) {
        Ok(text) => operations.write_file(absolute_path, text).await,
        Err(_) => Err(ToolOperationError::with_code(
            "unsupported_encoding",
            "This operation backend only supports writing UTF-8 text.",
        )),
    }
}

/// 统一执行策略 + realpath 归一。返回后续读写使用的真实路径。
///
/// `edit` 只修改已存在的文件，因此这里不做「路径是否存在」的判断：不存在的目标继续
/// 走 `access`/`read_file`，保持原来的 ENOENT/EACCES/EISDIR 文案。
pub(super) fn resolve_edit_target(
    policy: &ExecutionPolicy,
    absolute_path: &Path,
) -> Result<PathBuf, AgentToolError> {
    policy
        .resolve_write_target("edit", absolute_path)
        .map_err(sandbox_denied_error)
}

/// 读后写门禁的输入：上次读取记录、规范化文本基线和检测出的编码。
#[derive(Default)]
pub(super) struct EditGate {
    pub(super) record: Option<ReadRecord>,
    pub(super) content: Option<String>,
    pub(super) encoding: Option<DetectedEncoding>,
}

impl EditGate {
    pub(super) fn covers_all_lines(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(ReadRecord::covers_all_lines)
    }
}

/// 读后写门禁。只有「已存在的普通文件」需要读记录；目录/不存在路径交给后续操作报错。
pub(super) fn check_edit_gate(
    read_state: &ReadScope,
    real_path: &Path,
    display_path: &str,
) -> Result<EditGate, AgentToolError> {
    let existing_regular_file = std::fs::metadata(real_path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false);
    if !existing_regular_file {
        return Ok(EditGate::default());
    }
    let (prior, content, encoding) = read_state.edit_prior_read(real_path).into_parts();
    let record = verify_edit_baseline(prior, real_path, display_path)?;
    Ok(EditGate {
        record,
        content,
        encoding,
    })
}

pub(super) fn reject_notebook(path: &str) -> Result<(), AgentToolError> {
    if Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ipynb"))
    {
        return Err(AgentToolError {
            message: format!(
                "{path} is a Jupyter notebook (.ipynb). Use notebook_edit to edit notebook cells instead of edit."
            ),
            name: Some("EditError".to_string()),
            stack: None,
        });
    }
    Ok(())
}

pub(super) fn decode_for_edit(
    buffer: &[u8],
    buffer_hash: u64,
    record: Option<&ReadRecord>,
    stored_encoding: Option<DetectedEncoding>,
) -> Result<(String, DetectedEncoding), AgentToolError> {
    let encoding_matches_record = record.is_some_and(|record| record.content_hash == buffer_hash);
    if encoding_matches_record && let Some(detected) = stored_encoding {
        match encoding::decode_with(buffer, detected) {
            Ok(text) => Ok((text.into_owned(), detected)),
            Err(error) => Err(encoding_failure(error)),
        }
    } else {
        match encoding::decode(buffer, None) {
            Ok((text, detected)) => Ok((text.into_owned(), detected)),
            Err(error) => Err(encoding_failure(error)),
        }
    }
}

pub(super) fn encode_for_edit(
    final_text: &str,
    detected: DetectedEncoding,
) -> Result<Vec<u8>, AgentToolError> {
    encoding::encode_with_bom(final_text, detected).map_err(|error| AgentToolError {
        message: encoding::encode_error(detected.encoding, error),
        name: Some("EditError".to_string()),
        stack: None,
    })
}

pub(super) fn mark_symlink_if_needed(
    result: &mut AgentToolResult<JsonValue>,
    remote: bool,
    absolute_path: &Path,
    path: &str,
    real_path: &Path,
) {
    if !remote
        && std::fs::symlink_metadata(absolute_path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
    {
        super::result::mark_symlink_target(result, path, real_path);
    }
}

fn encoding_failure(error: encoding::DetectError) -> AgentToolError {
    let (_, message) = encoding::detect_error(error);
    AgentToolError {
        message,
        name: Some("EditError".to_string()),
        stack: None,
    }
}

pub(super) fn verify_edit_baseline(
    prior: PriorReadStatus,
    real_path: &Path,
    display_path: &str,
) -> Result<Option<ReadRecord>, AgentToolError> {
    match prior {
        PriorReadStatus::Fresh(record) => Ok(Some(record)),
        PriorReadStatus::Missing => Err(read_before_write_error(real_path)),
        PriorReadStatus::Changed(reason) => Err(multi_edit_error(MultiEditError::FileChanged {
            path: display_path.to_string(),
            reason,
        })),
        PriorReadStatus::Unverifiable(reason) => {
            Err(prior_read_verification_error(real_path, &reason))
        }
        PriorReadStatus::NotText => Err(read_not_text_error(real_path)),
    }
}

pub(super) async fn verify_remote_edit_baseline(
    remote: &crate::remote::tool_operations::RemoteToolOperations,
    operations: &dyn EditOperations,
    absolute_path: &Path,
    real_path: &Path,
    before: &[u8],
    display_path: &str,
) -> Result<(), AgentToolError> {
    let target = remote
        .write_target(absolute_path)
        .await
        .map_err(operation_error)?;
    let current = operations
        .read_file(&target)
        .await
        .map_err(operation_error)?;
    if target != real_path || fingerprint_bytes(before) != fingerprint_bytes(&current) {
        return Err(multi_edit_error(MultiEditError::FileChanged {
            path: display_path.to_owned(),
            reason: "file changed before writing the edit".to_owned(),
        }));
    }
    Ok(())
}
