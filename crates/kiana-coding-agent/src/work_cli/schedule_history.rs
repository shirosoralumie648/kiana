//! Read-only comparison of recorded schedules and execution evidence.
use crate::cli::setup::Output;
use crate::cron::store::{FileCronStore, query_history};
use crate::cron::time::{now_secs, parse_iso8601};
use std::path::PathBuf;

pub(super) async fn run(args: &[String], output: &Output) -> i32 {
    let [root, id, start, end] = args else {
        output.write_line_stderr("用法：kiana work schedule-history <账本目录> <任务 ID> <开始时间> <结束时间>（ISO 8601，结束时间不含在内）");
        return 5;
    };
    let (Ok(start), Ok(end)) = (parse_iso8601(start), parse_iso8601(end)) else {
        output.write_line_stderr("时间须为 ISO 8601 日期时间；未写偏移时按 UTC 解释。");
        return 5;
    };
    if start >= end || end > now_secs() {
        output.write_line_stderr("请选择已经过去的有效时间段。");
        return 5;
    }
    let root = PathBuf::from(root);
    let id = id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let (job, executions) =
            FileCronStore::read_history_snapshot(root, &id).map_err(|e| e.to_string())?;
        let job = job.ok_or_else(|| "没有找到定时任务。".to_string())?;
        let intervals =
            query_history(&job, &executions, start, end, now_secs()).map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        for interval in intervals {
            let heading = format!("{}–{}（Unix 秒）", interval.start, interval.end);
            match interval.revision {
                None => lines.push(format!("{heading}：安排未知（历史未覆盖）")),
                Some(revision) if !revision.enabled => {
                    let state = match revision.status {
                        crate::cron::store::CronJobStatus::Finished => "已结束",
                        crate::cron::store::CronJobStatus::Failed => "已失败并停止",
                        _ => "当时暂停",
                    };
                    lines.push(format!(
                        "{heading}：{state}；安排 {:?}，时区 {}",
                        revision.schedule, revision.timezone
                    ));
                }
                Some(revision) if !interval.reliable => lines.push(format!(
                    "{heading}：安排 {:?}，时区 {}；时段无法可靠核对",
                    revision.schedule, revision.timezone
                )),
                Some(revision) => {
                    lines.push(format!(
                        "{heading}：安排 {:?}，时区 {}，原定 {} 次",
                        revision.schedule,
                        revision.timezone,
                        interval.slots.len()
                    ));
                    for (slot, matched) in interval.slots {
                        if matched.is_empty() {
                            lines.push(format!("  {slot}：没有执行记录，原因未知"));
                        } else {
                            for record in matched {
                                lines.push(format!("  {slot}：{:?}", record.status));
                            }
                        }
                    }
                }
            }
        }
        lines.push("以下为区间内所有执行记录（计划未知时也列出）：".to_string());
        for record in executions
            .iter()
            .filter(|e| e.job_id == id && e.slot >= start && e.slot < end)
        {
            lines.push(format!("  {}：{:?}", record.slot, record.status));
        }
        Ok::<_, String>(lines.join("\n"))
    })
    .await;
    match result {
        Ok(Ok(text)) => {
            output.write_line_stdout(&text);
            0
        }
        Ok(Err(error)) => {
            output.write_line_stderr(&error);
            6
        }
        Err(error) => {
            output.write_line_stderr(&format!("读取历史失败：{error}"));
            6
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cron::ScheduleSpec;
    use crate::cron::store::{CronJob, CronStore};

    #[tokio::test]
    async fn work_history_command_reads_without_dispatch_or_ledger_writes() {
        let dir = kiana_test_support::temp::TempProject::with_prefix("kiana-work-history-");
        let store = FileCronStore::new(dir.path()).expect("store");
        let job = CronJob::new("daily", "work", ScheduleSpec::cron("0 9 * * 1-5"));
        store.save_job_at(&job, 1_699_833_599).expect("save");
        let path = dir.path().join("jobs/daily.json");
        let before = std::fs::read(&path).expect("before");
        let args = vec![
            "schedule-history".to_string(),
            dir.path().display().to_string(),
            "daily".into(),
            "2023-11-13T00:00:00Z".into(),
            "2023-11-18T00:00:00Z".into(),
        ];
        let output = Output::capture();
        let policy = kiana_config::settings::load_policy::SettingsLoadPolicy {
            skip_user_project_local: false,
            read_only: true,
        };
        assert_eq!(
            super::super::run(&args, policy, &output).await,
            0,
            "{}",
            output.captured_stderr()
        );
        assert!(output.captured_stdout().contains("原定 5 次"));
        assert!(output.captured_stdout().contains("原因未知"));
        assert_eq!(std::fs::read(path).expect("after"), before);
        assert!(store.list_executions().expect("executions").is_empty());
    }
}
