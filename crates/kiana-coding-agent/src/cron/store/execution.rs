//! Execution record construction.
use super::*;

impl CronExecution {
    /// 新建 claimed 记录。
    pub fn claimed(
        id: impl Into<String>,
        job: &CronJob,
        slot: i64,
        owner: ProcessFingerprint,
        now: i64,
    ) -> Self {
        Self {
            id: id.into(),
            job_id: job.id.clone(),
            slot,
            original_schedule: job
                .catch_up
                .as_ref()
                .filter(|policy| {
                    policy.version == 1
                        && policy.extra.is_empty()
                        && !matches!(&policy.mode, CatchUpMode::Unknown(_))
                        && policy.pending_original == Some(slot)
                        && job.pending_slot == Some(slot)
                        && policy.schedule == job.schedule
                        && policy.timezone == job.timezone
                })
                .map(|policy| ScheduledOriginV1 {
                    version: 1,
                    slot,
                    catch_up: policy.pending_catch_up,
                    reason: if policy.pending_catch_up {
                        policy.reason.clone()
                    } else {
                        None
                    },
                }),
            status: ExecutionStatus::Claimed,
            owner,
            claimed_at: now,
            started_at: None,
            finished_at: None,
            error: None,
            outcome: None,
            reason: None,
            delivery: None,
            settlement: None,
            context_evidence: None,
            attempts: 0,
        }
    }
}
