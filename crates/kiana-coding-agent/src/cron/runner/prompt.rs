//! Construct scheduler-owned time context separately from user and script text.
use super::*;

pub(super) fn cron_run_prompt_with_job(job: &CronJob, slot: i64, turn_started_at: i64) -> String {
    let policy = job.catch_up.as_ref().filter(|policy| {
        policy.version == 1
            && policy.extra.is_empty()
            && !matches!(&policy.mode, super::super::store::CatchUpMode::Unknown(_))
            && policy.schedule == job.schedule
            && policy.timezone == job.timezone
            && job.pending_slot == Some(slot)
            && policy.pending_original == Some(slot)
    });
    let mut prompt = if policy.is_some() {
        cron_run_prompt_inner(&job.prompt, slot, turn_started_at, &job.timezone, true)
    } else {
        cron_run_prompt(&job.prompt, slot, turn_started_at, &job.timezone)
    };
    if let Some(policy) = policy {
        let reason = if policy.pending_catch_up {
            policy.reason.as_deref().unwrap_or("")
        } else {
            "normal scheduled execution"
        };
        let offset = job
            .local_schedule
            .as_ref()
            .filter(|snapshot| {
                snapshot.version == 1 && snapshot.schedule.as_ref() == Some(&job.schedule)
            })
            .and_then(|snapshot| snapshot.offset_minutes)
            .map(|minutes| minutes.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let context = format!(
            "original_scheduled_epoch_seconds: {slot}\noriginal_scheduled_utc: {}\nlocal_offset_minutes: {offset}\ncatch_up: {}\nreason: {reason}",
            super::super::time::format_iso8601(slot),
            policy.pending_catch_up
        );
        append_xml_data(&mut prompt, "cron-original-schedule", &context);
    }
    prompt
}

pub(in crate::cron) fn cron_run_prompt(
    prompt: &str,
    slot: i64,
    turn_started_at: i64,
    timezone: &str,
) -> String {
    cron_run_prompt_inner(prompt, slot, turn_started_at, timezone, false)
}

fn cron_run_prompt_inner(
    prompt: &str,
    slot: i64,
    turn_started_at: i64,
    timezone: &str,
    trusted: bool,
) -> String {
    let slot_utc = super::super::time::format_iso8601(slot);
    let started_utc = super::super::time::format_iso8601(turn_started_at);
    let provenance = if trusted {
        "original schedule is recorded below"
    } else {
        "original scheduled time is unknown"
    };
    let context = format!(
        "scheduled_slot_epoch_seconds: {slot}\nscheduled_slot_utc: {slot_utc}\nturn_started_at_epoch_seconds: {turn_started_at}\nturn_started_at_utc: {started_utc}\nconfigured_job_timezone: {timezone}\nslot_provenance: scheduler slot; {provenance}\ntime_interpretation: use the requested time basis; do not assume the slot is the original schedule"
    );
    let mut prompt = prompt.to_owned();
    append_xml_data(&mut prompt, "cron-run-context", &context);
    prompt
}
