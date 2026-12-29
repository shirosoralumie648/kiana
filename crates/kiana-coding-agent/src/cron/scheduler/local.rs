use super::*;

impl<S: CronStore> CronScheduler<S> {
    pub(super) async fn prepare_local(
        &self,
        mut job: CronJob,
        compiled: &mut CompiledSchedule,
        report: &mut TickReport,
    ) -> Result<Option<CronJob>, CronError> {
        let local_cron = job.timezone.trim().eq_ignore_ascii_case("local")
            && matches!(&*compiled, CompiledSchedule::Cron { .. });
        // Direct edits of the task file bypass the store's update path. Never
        // apply an old slot to a newly edited schedule or a different timezone.
        if job.pending_slot.is_none()
            && job.next_run_at.is_some()
            && job.local_schedule.as_ref().is_some_and(|snapshot| {
                !local_cron || snapshot.schedule.as_ref() != Some(&job.schedule)
            })
        {
            Self::local_review(&job, report);
            return Ok(None);
        }
        if local_cron {
            let Some(current_offset) = (self.local_offset)() else {
                report
                    .skipped
                    .push(format!("{}: Local offset unavailable", job.id));
                return Ok(None);
            };
            if let CompiledSchedule::Cron { timezone, .. } = &mut *compiled {
                *timezone = current_offset;
            }
            if job.pending_slot.is_some() {
                // Pending belongs to the old rule. Finish its recovery before
                // translating the next unclaimed slot.
                if let Some(snapshot) = &job.local_schedule
                    && snapshot.version == 1
                    && let Some(offset) =
                        snapshot.offset_minutes.and_then(FixedOffset::from_minutes)
                    && let CompiledSchedule::Cron { timezone, .. } = &mut *compiled
                {
                    *timezone = offset;
                }
            } else if job.next_run_at.is_some() {
                let Some(snapshot) = job
                    .local_schedule
                    .as_ref()
                    .filter(|s| s.version == 1)
                    .and_then(|s| s.offset_minutes.and_then(FixedOffset::from_minutes))
                else {
                    Self::local_review(&job, report);
                    return Ok(None);
                };
                if snapshot != current_offset {
                    let mut updated = job.clone();
                    updated.next_run_at = job.next_run_at.and_then(|slot| {
                        slot.checked_add(snapshot.seconds())?
                            .checked_sub(current_offset.seconds())
                    });
                    if updated.next_run_at.is_none() {
                        report
                            .skipped
                            .push(format!("{}: Local slot overflow", job.id));
                        return Ok(None);
                    }
                    if let Some(policy) = &mut updated.catch_up {
                        policy.next_original = updated.next_run_at;
                    }
                    updated.local_schedule = updated.local_snapshot(compiled);
                    let Some(saved) = self.compare_and_swap_job(updated).await? else {
                        report.skipped.push(job.id);
                        return Ok(None);
                    };
                    job = saved;
                }
            }
        }
        Ok(Some(job))
    }
    pub(super) fn tick_error(error: CronError, warnings: &[String]) -> CronError {
        if warnings.is_empty() {
            error
        } else {
            CronError::TickWithWarnings {
                warnings: warnings.join("; "),
                source: Box::new(error),
            }
        }
    }

    pub(super) fn review_warning(job: &CronJob) -> Option<String> {
        if !job.enabled || job.pending_slot.is_some() || job.next_run_at.is_none() {
            return None;
        }
        let compiled = job.compile().ok()?;
        let local_cron = job.timezone.trim().eq_ignore_ascii_case("local")
            && matches!(compiled, CompiledSchedule::Cron { .. });
        let needs_review = match &job.local_schedule {
            Some(snapshot) => {
                !local_cron
                    || snapshot.version != 1
                    || snapshot.schedule.as_ref() != Some(&job.schedule)
                    || snapshot
                        .offset_minutes
                        .and_then(FixedOffset::from_minutes)
                        .is_none()
            }
            None => local_cron,
        };
        needs_review.then(|| format!(
            "定时任务 {} 的 Local 时区信息缺失、版本未知或规则已修改；请检查历史，停止调度器后清除该任务文件的 nextRunAt 并重启", job.id
        ))
    }

    pub(super) fn warn_if_no_next(job: &CronJob, report: &mut TickReport) {
        if job.next_run_at.is_none() {
            report
                .warnings
                .push(format!("{}: no representable next schedule slot", job.id));
        }
    }

    fn local_review(job: &CronJob, report: &mut TickReport) {
        if let Some(warning) = Self::review_warning(job)
            && !report.warnings.contains(&warning)
        {
            report.warnings.push(warning);
        }
        report.skipped.push(format!(
            "{}: Local schedule needs review; clear nextRunAt after review",
            job.id
        ));
    }
}
