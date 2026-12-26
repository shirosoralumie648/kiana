//! 建任务时的脚本试跑：各用一个“应该叫醒”和“应该跳过”的样例检查脚本判断。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::runner::SessionJobDispatcher;
use super::script_protocol::{ScriptDecision, ScriptProtocol};
use super::store::CronJob;

static DRY_RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 一个试跑样例：脚本会通过环境变量拿到样例名和上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunSample {
    /// 样例名，写入 `KIANA_CRON_DRY_RUN_SAMPLE`。
    pub name: String,
    /// 期望脚本给出的判断。
    pub expected_decision: ScriptDecision,
    /// 样例上下文，写入 `KIANA_CRON_DRY_RUN_CONTEXT`。
    pub context: String,
}

impl DryRunSample {
    /// 构造“应该叫醒”的样例。
    pub fn wake(name: impl Into<String>, context: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            expected_decision: ScriptDecision::Wake,
            context: context.into(),
        }
    }

    /// 构造“应该跳过”的样例。
    pub fn skip(name: impl Into<String>, context: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            expected_decision: ScriptDecision::Skip,
            context: context.into(),
        }
    }
}

/// 单个样例的试跑结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunSampleResult {
    /// 样例名。
    pub name: String,
    /// 期望判断。
    pub expected_decision: ScriptDecision,
    /// 脚本实际给出的判断；不是约定 JSON 或执行失败时为 `None`。
    pub actual_decision: Option<ScriptDecision>,
    /// 脚本给出的 `payload` 文本。
    pub payload: Option<String>,
    /// 脚本是否要求结束任务。
    pub finish: bool,
    /// 脚本给出的原因。
    pub reason: Option<String>,
    /// 实际判断是否与期望一致（叫醒样例还要求带 `payload`）。
    pub correct: bool,
    /// 执行失败或输出不符合约定时的说明。
    pub error: Option<String>,
    /// 脚本原始输出（成功执行时）。
    pub output: Option<String>,
}

/// 两个样例的试跑报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunReport {
    /// 各样例结果，顺序与输入一致。
    pub samples: Vec<DryRunSampleResult>,
    /// 是否两个样例都判断正确。
    pub all_correct: bool,
}

impl SessionJobDispatcher {
    /// 用两个样例（恰好一个 `wake`、一个 `skip`）各跑一次脚本，不改任务账本。
    ///
    /// 每个样例使用独立的临时状态目录（位于 cron 状态根目录下，跑完删除），
    /// 并注入 `KIANA_CRON_DRY_RUN_SAMPLE` / `KIANA_CRON_DRY_RUN_CONTEXT`。
    pub async fn dry_run_samples(
        &self,
        job: &CronJob,
        samples: &[DryRunSample],
    ) -> Result<DryRunReport, String> {
        let wake_count = samples
            .iter()
            .filter(|sample| sample.expected_decision == ScriptDecision::Wake)
            .count();
        let skip_count = samples
            .iter()
            .filter(|sample| sample.expected_decision == ScriptDecision::Skip)
            .count();
        if samples.len() != 2 || wake_count != 1 || skip_count != 1 {
            return Err("dry-run needs exactly two samples: one wake and one skip".to_string());
        }
        job.validate(self.managed_script_dir())
            .map_err(|error| error.to_string())?;
        if job.script.is_none() {
            return Err("job has no managed script to dry-run".to_string());
        }
        let state_root = self
            .state_root()
            .ok_or_else(|| "no cron state directory is configured".to_string())?
            .to_path_buf();
        super::security_fs::ensure_private_directory(&state_root)
            .map_err(|error| format!("cannot prepare cron state directory: {error}"))?;
        let workdir = self.resolve_workdir(job)?;
        let mut results = Vec::with_capacity(samples.len());
        for sample in samples {
            let directory = dry_run_directory(&state_root, &job.id);
            super::security_fs::ensure_private_directory(&directory).map_err(|error| {
                format!(
                    "cannot prepare dry-run state directory {}: {error}",
                    directory.display()
                )
            })?;
            let extra_env = vec![
                ("KIANA_CRON_DRY_RUN_SAMPLE".to_string(), sample.name.clone()),
                (
                    "KIANA_CRON_DRY_RUN_CONTEXT".to_string(),
                    sample.context.clone(),
                ),
            ];
            let script_result = self
                .run_script_in(job, &workdir, Some(&directory), &extra_env)
                .await;
            let cleanup = std::fs::remove_dir_all(&directory).map_err(|error| {
                format!(
                    "cannot remove dry-run state directory {}: {error}",
                    directory.display()
                )
            });
            if let Err(cleanup_error) = cleanup {
                return Err(match script_result {
                    Err(script_error) => format!("{script_error}; {cleanup_error}"),
                    Ok(_) => cleanup_error,
                });
            }
            match script_result {
                Ok(script) => results.push(sample_result(sample, script)),
                Err(error) => results.push(failed_sample(sample, error)),
            }
        }
        let all_correct = results.iter().all(|result| result.correct);
        Ok(DryRunReport {
            samples: results,
            all_correct,
        })
    }
}

fn dry_run_directory(state_root: &std::path::Path, job_id: &str) -> PathBuf {
    let counter = DRY_RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    state_root.join(format!("dry-run-{job_id}-{}-{counter}", std::process::id()))
}

fn failed_sample(sample: &DryRunSample, error: String) -> DryRunSampleResult {
    DryRunSampleResult {
        name: sample.name.clone(),
        expected_decision: sample.expected_decision,
        actual_decision: None,
        payload: None,
        finish: false,
        reason: None,
        correct: false,
        error: Some(error),
        output: None,
    }
}

fn sample_result(
    sample: &DryRunSample,
    script: Option<super::runner::ScriptRun>,
) -> DryRunSampleResult {
    let Some(run) = script else {
        return failed_sample(sample, "job has no managed script to dry-run".to_string());
    };
    let Some(protocol) = run.protocol else {
        return DryRunSampleResult {
            name: sample.name.clone(),
            expected_decision: sample.expected_decision,
            actual_decision: None,
            payload: None,
            finish: false,
            reason: None,
            correct: false,
            error: Some("script output is not the cron JSON protocol".to_string()),
            output: Some(run.text),
        };
    };
    let ScriptProtocol {
        decision,
        finish,
        reason,
        ..
    } = &protocol;
    let payload = protocol.payload_text();
    let correct = *decision == sample.expected_decision
        && (*decision != ScriptDecision::Wake || payload.is_some());
    DryRunSampleResult {
        name: sample.name.clone(),
        expected_decision: sample.expected_decision,
        actual_decision: Some(*decision),
        payload,
        finish: *finish,
        reason: reason.clone(),
        correct,
        error: None,
        output: Some(run.text),
    }
}
