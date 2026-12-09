//! Stable diagnostic codes used in support bundles.

use kiana_session_core::work_protocol::errors::ErrorCode;

use super::{Check, CheckStatus};

/// Codes returned by the IDE Local Daemon HTTP routes.
pub(super) const IDE_LOCAL_CODES: &[&str] = &[
    "E_BUSY",
    "E_CONFLICT",
    "E_CONTEXT_CAPACITY",
    "E_DIRECTORY_NOT_EMPTY",
    "E_ETAG_CONFLICT",
    "E_FILE_CHANGED",
    "E_FILE_ENCODING",
    "E_FILE_TOO_LARGE",
    "E_FLEET_BUSY",
    "E_FLEET_MAILBOX_FULL",
    "E_FLEET_PERMISSION",
    "E_FLEET_RESTORED",
    "E_FLEET_ROLE_CONFLICT",
    "E_GIT",
    "E_GIT_CONFLICT",
    "E_GIT_OUTPUT_LIMIT",
    "E_INVALID_PARAMS",
    "E_INVALID_WORKFLOW",
    "E_IO",
    "E_LSP_METHOD_UNSUPPORTED",
    "E_LSP_UNAVAILABLE",
    "E_METHOD_NOT_ALLOWED",
    "E_MODEL_CONFIG_BUSY",
    "E_MODEL_CONFIG_UNREADABLE",
    "E_MODEL_CONFIG_WRITE",
    "E_MODEL_DISCOVERY",
    "E_MODEL_REFRESH",
    "E_NOT_FOUND",
    "E_NOT_SUPPORTED",
    "E_PATH_EXISTS",
    "E_PATH_OUTSIDE_WORKSPACE",
    "E_PERMISSION_DENIED",
    "E_PROTOCOL_VERSION",
    "E_PROVIDER_EXISTS",
    "E_RATE_LIMITED",
    "E_REPLACE_LIMIT",
    "E_REPLACE_ROLLBACK_FAILED",
    "E_SEARCH_OUTPUT_LIMIT",
    "E_SECRET_DETECTED",
    "E_SESSION_BUSY",
    "E_SPACE_SESSION_UNAVAILABLE",
    "E_TOKEN_INVALID",
    "E_UNAVAILABLE",
    "E_WORKFLOW_NODE",
    "E_WORKFLOW_STATE",
    "E_WORKSPACE_UNTRUSTED",
    "E_WORK_BUDGET",
    "E_WORK_CHARTER",
    "E_WORK_CONTRACT_CONFLICT",
    "E_WORK_INVALID",
    "E_WORK_PERMISSION",
    "E_WORK_PLAN_CONFLICT",
    "E_WORK_UNAVAILABLE",
];

const CHECK_CODES: &[(&[&str], CheckStatus, &str)] = &[
    (&["auth"], CheckStatus::Warn, "E_MODEL_AUTH_MISSING"),
    (&["auth"], CheckStatus::Fail, "E_MODEL_AUTH_INVALID"),
    (
        &["settings.global", "settings.project"],
        CheckStatus::Fail,
        "E_SETTINGS_UNAVAILABLE",
    ),
    (&["models"], CheckStatus::Fail, "E_MODELS_UNAVAILABLE"),
    (
        &["session_dir"],
        CheckStatus::Fail,
        "E_SESSION_DIR_UNAVAILABLE",
    ),
    (&["sandbox"], CheckStatus::Fail, "E_SANDBOX_DENIED"),
    (
        &["updates"],
        CheckStatus::Fail,
        "E_UPDATE_INSTALL_UNWRITABLE",
    ),
    (&["updates"], CheckStatus::Warn, "E_UPDATE_CHECK_FAILED"),
    (
        &["work_protocol_fixture"],
        CheckStatus::Fail,
        "E_PROTOCOL_FIXTURE_INVALID",
    ),
    (&["daemon"], CheckStatus::Fail, "E_DAEMON_HANDSHAKE_FAILED"),
    (&["sidecar"], CheckStatus::Fail, "E_HOST_DISCONNECTED"),
    (&["lsp"], CheckStatus::Warn, "E_LSP_NOT_FOUND"),
    (&["lsp"], CheckStatus::Fail, "E_LSP_NOT_FOUND"),
    (&["redaction"], CheckStatus::Warn, "E_SECRET_DETECTED"),
];

pub(super) fn for_check(check: &Check) -> Option<&'static str> {
    CHECK_CODES
        .iter()
        .find(|(names, status, _)| *status == check.status && names.contains(&check.name))
        .map(|(_, _, code)| *code)
}

pub(super) fn doctor_codes() -> impl Iterator<Item = &'static str> {
    CHECK_CODES.iter().map(|(_, _, code)| *code)
}

/// Extract exact codes from a redacted log without incorporating arbitrary log text.
pub(super) fn from_log_line(line: &str) -> impl Iterator<Item = &'static str> {
    line.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|word| word.starts_with("E_"))
        .filter_map(|word| {
            IDE_LOCAL_CODES
                .iter()
                .copied()
                .chain(doctor_codes())
                .chain(ErrorCode::ALL.iter().map(|code| code.as_str()))
                .find(|code| *code == word)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_code_extraction_matches_whole_known_codes() {
        let log = r#"NotE_TOKEN_INVALID E_TOKEN_INVALID_EXTRA E_USER_INPUT {"code":"E_ETAG_CONFLICT"} [E_ALREADY_INITIALIZED] E_DAEMON_HANDSHAKE_FAILED:"#;
        assert_eq!(
            from_log_line(log).collect::<Vec<_>>(),
            [
                "E_ETAG_CONFLICT",
                "E_ALREADY_INITIALIZED",
                "E_DAEMON_HANDSHAKE_FAILED"
            ]
        );
    }
}
