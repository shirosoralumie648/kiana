//! Restricted source reads and in-process provenance for batch execution.

mod backend;
mod evidence;
mod safe_open;
mod stream;

pub(crate) use backend::BatchReadOperations;
pub(crate) use evidence::{ReadEvidence, with_call_id};
pub(crate) use stream::batch_evidence_stream;

/// A restricted source worker cannot create a less restricted child.
pub(super) fn reject_child(
    fleet: &super::Fleet,
    request: &super::SpawnRequest,
) -> Result<(), super::FleetError> {
    if let Some(parent) = request.parent_id
        && fleet
            .entry(parent)?
            .state
            .borrow()
            .request
            .batch_read_required
    {
        return Err(super::FleetError::Permission(
            "batch source reader cannot spawn children".into(),
        ));
    }
    Ok(())
}
