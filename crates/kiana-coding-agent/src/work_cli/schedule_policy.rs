//! Explicitly opt an existing reviewed task into grid recovery.
use crate::cli::setup::Output;
use crate::cron::store::{CatchUpMode, CronStore, FileCronStore};
use std::path::PathBuf;

pub(super) async fn run(args: &[String], output: &Output) -> i32 {
    if let [root, id] = args {
        let root = PathBuf::from(root);
        let id = id.clone();
        let result =
            tokio::task::spawn_blocking(move || FileCronStore::read_history_snapshot(root, &id))
                .await;
        return match result {
            Ok(Ok((Some(job), _))) => {
                output.write_line_stdout(&format!("任务 {} · 版本 {} · 计划 {:?} · 时区 {} · 下次 {:?} · pending {:?} · 策略 {:?}\n选择策略会放弃旧未认领槽位，从未来第一个网格槽位开始。", job.id, job.version, job.schedule, job.timezone, job.next_run_at, job.pending_slot, job.catch_up));
                0
            }
            Ok(Ok((None, _))) => {
                output.write_line_stderr("没有找到定时任务。");
                6
            }
            Ok(Err(error)) => {
                output.write_line_stderr(&error.to_string());
                6
            }
            Err(error) => {
                output.write_line_stderr(&error.to_string());
                6
            }
        };
    }
    let (root, id, version, mode, reason) = match args {
        [root, id, version, mode] if mode == "skip" => (root, id, version, CatchUpMode::Skip, None),
        [root, id, version, mode, reason] if mode == "once" && !reason.trim().is_empty() => {
            (root, id, version, CatchUpMode::Once, Some(reason.clone()))
        }
        _ => {
            output.write_line_stderr("用法：kiana work schedule-policy <账本目录> <任务 ID> <已核对版本> skip|once [补跑理由]");
            return 5;
        }
    };
    let Ok(version) = version.parse::<u64>() else {
        output.write_line_stderr("任务版本必须为非负整数。");
        return 5;
    };
    let root = PathBuf::from(root);
    let id = id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let store = FileCronStore::new(root)?;
        store.configure_catch_up(&id, version, mode, reason)
    })
    .await;
    match result {
        Ok(Ok(true)) => {
            output.write_line_stdout(
                "策略已保存；从保存后的首个未来网格槽位开始，旧槽位不追认或补跑。",
            );
            0
        }
        Ok(Ok(false)) => {
            output.write_line_stderr("任务版本已变化，请重新核对。");
            6
        }
        Ok(Err(error)) => {
            output.write_line_stderr(&error.to_string());
            6
        }
        Err(error) => {
            output.write_line_stderr(&error.to_string());
            6
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cron::schedule::ScheduleSpec;
    use crate::cron::store::CronJob;

    #[tokio::test]
    async fn command_shows_version_and_sets_explicit_policy() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileCronStore::new(dir.path()).unwrap();
        store
            .save_job(&CronJob::new("daily", "p", ScheduleSpec::cron("0 9 * * *")))
            .unwrap();
        let before = store.get_job("daily").unwrap().unwrap();
        let root = dir.path().display().to_string();
        let out = Output::capture();
        let policy = kiana_config::settings::load_policy::SettingsLoadPolicy {
            skip_user_project_local: false,
            read_only: true,
        };
        assert_eq!(
            crate::work_cli::run(
                &["schedule-policy".into(), root.clone(), "daily".into()],
                policy,
                &out
            )
            .await,
            0
        );
        let args = [
            root.clone(),
            "daily".into(),
            before.version.to_string(),
            "once".into(),
            "still useful".into(),
        ];
        let mut command = vec!["schedule-policy".to_string()];
        command.extend(args);
        assert_eq!(crate::work_cli::run(&command, policy, &out).await, 0);
        assert_eq!(crate::work_cli::run(&command, policy, &out).await, 6);
        let saved = store.get_job("daily").unwrap().unwrap();
        assert_eq!(saved.catch_up.unwrap().mode, CatchUpMode::Once);
    }
}
