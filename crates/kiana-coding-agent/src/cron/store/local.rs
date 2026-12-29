use super::*;

/// Local 计划槽位的持久化格式，版本 1。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalScheduleV1 {
    /// 格式版本；不认识的版本不能派发。
    pub version: u8,
    /// 生成下一槽位时使用的规则。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSpec>,
    /// 生成下一槽位时的东向偏移（分钟）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_minutes: Option<i32>,
}

impl CronJob {
    pub(in crate::cron) fn local_snapshot(
        &self,
        compiled: &CompiledSchedule,
    ) -> Option<LocalScheduleV1> {
        if self.timezone.trim().eq_ignore_ascii_case("local") {
            if let CompiledSchedule::Cron { timezone, .. } = compiled {
                return Some(LocalScheduleV1 {
                    version: 1,
                    schedule: Some(self.schedule.clone()),
                    offset_minutes: Some(timezone.minutes()),
                });
            }
        }
        None
    }
}

/// Rebuild only the exact legacy version the caller reviewed.
pub(super) fn confirm_legacy_local<S: CronStore + ?Sized>(
    store: &S,
    id: &str,
    expected_version: u64,
    now: i64,
) -> Result<bool, CronError> {
    let Some(mut job) = store.get_job(id)? else {
        return Err(CronError::JobNotFound(id.to_string()));
    };
    if job.version != expected_version {
        return Ok(false);
    }
    if !store.supports_fenced_execution_start() {
        return Err(CronError::InvalidJob(
            "store does not support fenced execution start".into(),
        ));
    }
    if !job.enabled
        || job.pending_slot.is_some()
        || job.next_run_at.is_none()
        || job.local_schedule.is_some()
        || !job.timezone.trim().eq_ignore_ascii_case("local")
        || !matches!(job.compile()?, CompiledSchedule::Cron { .. })
    {
        return Err(CronError::InvalidJob(
            "job is not an eligible unclaimed legacy Local cron".into(),
        ));
    }
    if store
        .list_executions()?
        .iter()
        .any(|execution| execution.job_id == id && execution.status.is_active())
    {
        return Err(CronError::InvalidJob("job has an active execution".into()));
    }
    job.next_run_at = None;
    job.initialize_schedule(now)?;
    if job.next_run_at.is_none() || job.local_schedule.is_none() {
        return Err(CronError::InvalidJob(
            "could not initialize Local schedule".into(),
        ));
    }
    Ok(store.compare_and_swap_job(expected_version, &job)?)
}
