//! 写入时读取旧内容、保持原编码与行尾、写前校验与符号链接说明。

use super::*;
use crate::diff_presenter::{DiffPresentRequest, confirm_diff};
use crate::edit_diff::{detect_line_ending, normalize_to_lf, restore_line_endings};
use crate::encoding;
use crate::read::{
    PriorReadStatus, ReadScope, file_changed_since_read_error, fingerprint_bytes,
    prior_read_verification_error, read_before_write_error, read_not_text_error,
    sandbox_denied_error,
};

pub(super) async fn load_existing_text(
    remote: Option<&crate::remote::tool_operations::RemoteToolOperations>,
    read_state: &ReadScope,
    real_path: &Path,
    prior_hash: Option<u64>,
) -> Result<(Option<String>, encoding::DetectedEncoding, Option<String>), AgentToolError> {
    let Some(expected_hash) = prior_hash else {
        return Ok((None, encoding::utf8(), None));
    };
    let stored_encoding = read_state.stored_encoding(real_path);
    let old_bytes = if let Some(remote) = remote {
        crate::read::ReadOperations::read_file(remote, real_path)
            .await
            .map_err(operation_error)?
    } else {
        tokio::fs::read(real_path).await.map_err(|error| {
            operation_error(ToolOperationError::from_io("read", real_path, error))
        })?
    };
    if fingerprint_bytes(&old_bytes) != expected_hash {
        return Err(file_changed_since_read_error(
            real_path,
            "file changed before writing",
        ));
    }
    let (text, detected) = match stored_encoding {
        Some(detected) => match encoding::decode_with(&old_bytes, detected) {
            Ok(text) => (text.into_owned(), detected),
            Err(_) => {
                let (text, detected) =
                    encoding::decode(&old_bytes, None).map_err(encoding_failure)?;
                (text.into_owned(), detected)
            }
        },
        None => {
            let (text, detected) = encoding::decode(&old_bytes, None).map_err(encoding_failure)?;
            (text.into_owned(), detected)
        }
    };
    Ok((
        Some(text),
        detected,
        Some(crate::write_evidence::digest(&old_bytes)),
    ))
}

pub(super) fn apply_line_endings(content: String, old_text: Option<&str>) -> String {
    let Some(old_text) = old_text else {
        return content;
    };
    let ending = detect_line_ending(old_text);
    restore_line_endings(&normalize_to_lf(&content), ending)
}

pub(super) fn encode_final(
    content: &str,
    old_text: Option<&str>,
    detected: encoding::DetectedEncoding,
) -> Result<Vec<u8>, AgentToolError> {
    if old_text.is_some() {
        encoding::encode_with_bom(content, detected)
            .map_err(|error| encode_failure(detected, error))
    } else {
        Ok(content.as_bytes().to_vec())
    }
}

pub(super) async fn verify_unchanged_before_write(
    remote: Option<&crate::remote::tool_operations::RemoteToolOperations>,
    read_state: &ReadScope,
    policy: &ExecutionPolicy,
    absolute_path: &Path,
    real_path: &Path,
    prior_hash: Option<u64>,
) -> Result<(), AgentToolError> {
    if let Some(remote) = remote {
        let current = check_remote_write_allowed(remote, read_state, absolute_path, policy).await?;
        if current != (real_path.to_path_buf(), prior_hash) {
            return Err(file_changed_since_read_error(
                real_path,
                "file changed before writing",
            ));
        }
    } else if let Some(expected_hash) = prior_hash {
        let current = tokio::fs::read(real_path).await.map_err(|error| {
            operation_error(ToolOperationError::from_io("read", real_path, error))
        })?;
        if fingerprint_bytes(&current) != expected_hash {
            return Err(file_changed_since_read_error(
                real_path,
                "file changed before writing",
            ));
        }
    }
    Ok(())
}

pub(super) fn maybe_append_symlink_note(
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
        append_symlink_note(result, path, real_path);
    }
}

fn encoding_failure(error: encoding::DetectError) -> AgentToolError {
    let (_, message) = encoding::detect_error(error);
    AgentToolError {
        message,
        name: None,
        stack: None,
    }
}

fn encode_failure(
    detected: encoding::DetectedEncoding,
    error: encoding::EncodeError,
) -> AgentToolError {
    AgentToolError {
        message: encoding::encode_error(detected.encoding, error),
        name: None,
        stack: None,
    }
}

fn append_symlink_note(result: &mut AgentToolResult<JsonValue>, path: &str, real_path: &Path) {
    if let Some(kiana_ai::types::UserContentBlock::Text(block)) = result.content.first_mut() {
        block.text.push_str(&format!(
            "\nNote: {path} is a symbolic link; the target file {} was modified and the link was left in place.",
            real_path.display()
        ));
    }
}

pub(super) async fn default_write_bytes<O: WriteOperations + ?Sized>(
    operations: &O,
    absolute_path: &Path,
    bytes: &[u8],
) -> Result<(), ToolOperationError> {
    let content = std::str::from_utf8(bytes).map_err(|_| {
        ToolOperationError::with_code(
            "unsupported_encoding",
            "This operation backend only supports writing UTF-8 text.",
        )
    })?;
    operations.write_file(absolute_path, content).await
}

/// 写入门禁：返回归一化后的真实路径与现有普通文件的已验证内容指纹。
///
/// 必须在 `file_mutation_queue` 的锁内调用：两个并行写同一路径时，后一个会在前一个
/// 完成后重新检查（而不是都基于同一份旧读记录）。
pub(super) fn check_write_allowed(
    policy: &ExecutionPolicy,
    read_state: &ReadScope,
    absolute_path: &Path,
) -> Result<(PathBuf, Option<u64>), AgentToolError> {
    let real_path = policy
        .resolve_write_target("write", absolute_path)
        .map_err(sandbox_denied_error)?;

    // 只有「已存在的普通文件」需要读记录。新建文件天然没有旧内容；目录/设备文件交给
    // 后续 mkdir/write 产生它们自己的错误（保持原有文案）。
    let existing_regular_file = std::fs::metadata(&real_path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false);
    let prior_hash = if existing_regular_file {
        match read_state.check_prior_read(&real_path) {
            PriorReadStatus::Fresh(record) if record.covers_all_lines() => {
                Some(record.content_hash)
            }
            PriorReadStatus::Fresh(record) => {
                return Err(crate::read::read_before_write_partial_error(
                    &real_path,
                    record.line_count,
                ));
            }
            PriorReadStatus::Missing => return Err(read_before_write_error(&real_path)),
            PriorReadStatus::Changed(reason) => {
                return Err(file_changed_since_read_error(&real_path, &reason));
            }
            PriorReadStatus::Unverifiable(reason) => {
                return Err(prior_read_verification_error(&real_path, &reason));
            }
            PriorReadStatus::NotText => return Err(read_not_text_error(&real_path)),
        }
    } else {
        None
    };
    Ok((real_path, prior_hash))
}

pub(super) async fn check_write_target(
    remote: Option<&crate::remote::tool_operations::RemoteToolOperations>,
    read_state: &ReadScope,
    absolute_path: &Path,
    policy: &ExecutionPolicy,
) -> Result<(PathBuf, Option<u64>), AgentToolError> {
    if let Some(remote) = remote {
        check_remote_write_allowed(remote, read_state, absolute_path, policy).await
    } else {
        check_write_allowed(policy, read_state, absolute_path)
    }
}

pub(super) async fn check_remote_write_allowed(
    remote: &crate::remote::tool_operations::RemoteToolOperations,
    read_state: &ReadScope,
    path: &Path,
    policy: &ExecutionPolicy,
) -> Result<(PathBuf, Option<u64>), AgentToolError> {
    let target = remote.write_target(path).await.map_err(operation_error)?;
    remote
        .check_mutation_policy(policy, &target)
        .map_err(operation_error)?;
    if !remote.file_exists(&target).await.map_err(operation_error)? {
        return Ok((target, None));
    }
    let bytes = crate::read::ReadOperations::read_file(remote, &target)
        .await
        .map_err(operation_error)?;
    match read_state.check_remote_read(&target, &bytes) {
        PriorReadStatus::Fresh(record) if record.covers_all_lines() => {
            Ok((target, Some(record.content_hash)))
        }
        PriorReadStatus::Fresh(record) => Err(crate::read::read_before_write_partial_error(
            &target,
            record.line_count,
        )),
        PriorReadStatus::Missing => Err(read_before_write_error(&target)),
        PriorReadStatus::Changed(reason) => Err(file_changed_since_read_error(&target, &reason)),
        PriorReadStatus::Unverifiable(reason) => {
            Err(prior_read_verification_error(&target, &reason))
        }
        PriorReadStatus::NotText => Err(read_not_text_error(&target)),
    }
}

impl WriteExecute {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn present_diff(
        &self,
        policy: &ExecutionPolicy,
        read_state: &ReadScope,
        absolute_path: &Path,
        real_path: &Path,
        prior_hash: Option<u64>,
        old_text: Option<&str>,
        content: String,
        signal: Option<&CancellationToken>,
    ) -> Result<(String, Option<&'static str>), AgentToolError> {
        let result = if let Some(presenter) = &self.diff_presenter {
            let file_changed = || {
                file_changed_since_read_error(
                    real_path,
                    "file changed while preparing or waiting for IDE diff confirmation",
                )
            };
            let old_content = old_text.unwrap_or("").to_owned();
            check_abort(signal)?;
            let result = confirm_diff(
                presenter.as_ref(),
                DiffPresentRequest {
                    path: real_path.to_owned(),
                    old_content,
                    new_content: content,
                    read_only: false,
                },
                signal,
            )
            .await?;
            check_abort(signal)?;
            // 等待用户期间可能出现新的文件或旧内容可能被外部改写。
            let (current_path, current_hash) =
                check_write_allowed(policy, read_state, absolute_path)?;
            if current_path != real_path || current_hash != prior_hash {
                return Err(file_changed());
            }
            result
        } else {
            (content, None)
        };

        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_write(
        &self,
        path: &str,
        fallback: Option<&'static str>,
        extra: &str,
        remote: bool,
        absolute_path: &Path,
        real_path: &Path,
        signal: Option<&CancellationToken>,
    ) -> AgentToolResult<JsonValue> {
        let mut result = crate::placeholder_guard::build_write_result(path, fallback, extra);
        maybe_append_symlink_note(&mut result, remote, absolute_path, path, real_path);
        crate::lsp::edit_diagnostics::append_diagnostics(
            self.diagnostics_on_edit.as_ref(),
            &mut result,
            [real_path],
            signal,
        )
        .await;
        result
    }
}
