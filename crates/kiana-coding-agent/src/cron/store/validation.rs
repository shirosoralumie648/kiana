use super::{CronJob, CronStoreError};

pub(super) fn schedule_changed(job: &CronJob, previous: Option<&CronJob>) -> bool {
    previous.is_some_and(|old| old.schedule != job.schedule || old.timezone != job.timezone)
}

pub(super) fn schedule_needs_validation(job: &CronJob, previous: Option<&CronJob>) -> bool {
    previous.map_or(true, |old| {
        schedule_changed(job, Some(old)) || (!old.enabled && job.enabled)
    })
}

pub(super) fn validate_schedule_for_store(job: &CronJob) -> Result<(), CronStoreError> {
    job.compile().map(|_| ()).map_err(|error| {
        CronStoreError::io(
            &std::path::Path::new("jobs").join(&job.id),
            std::io::Error::new(std::io::ErrorKind::InvalidInput, error.to_string()),
        )
    })
}
