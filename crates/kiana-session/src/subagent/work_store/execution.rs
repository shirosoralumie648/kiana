use super::{SUPPORTED_WORK_RECORD_VERSIONS, WORK_RECORD_VERSION, WorkRecord};
use serde::de::Error as _;

pub(super) fn validate_record_execution(record: &WorkRecord) -> Result<(), serde_json::Error> {
    if !SUPPORTED_WORK_RECORD_VERSIONS.contains(&record.version) {
        return Err(serde_json::Error::custom(
            "unsupported Work run record version",
        ));
    }
    if let Some(result) = record
        .terminal_result()
        .filter(|result| result.execution.is_some())
        && (record.version < WORK_RECORD_VERSION
            || result.work_id != record.request.work_id
            || result.run_id.as_ref() != Some(&record.run_id)
            || !result.has_consistent_execution())
    {
        return Err(serde_json::Error::custom(
            "invalid Work run execution evidence",
        ));
    }
    Ok(())
}
