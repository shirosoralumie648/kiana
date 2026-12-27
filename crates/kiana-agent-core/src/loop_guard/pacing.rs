//! 等待轮询与间隔豁免的判定辅助（#426）。

use std::time::{SystemTime, UNIX_EPOCH};

use super::LoopDetectorKind;

/// 同一动作两次调用间隔达到 60 秒视为低频巡检，不累计进死循环计数。
pub(super) const SPACED_POLL_INTERVAL_MS: u64 = 60_000;

/// `in_progress` 轮询在未改间隔时的宽免次数；超过仍按普通重复处理，避免无限快查。
pub(super) const POLL_GRACE_CALLS: u32 = 20;

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn is_spaced_poll(previous_ms: u64, current_ms: u64) -> bool {
    current_ms.saturating_sub(previous_ms) >= SPACED_POLL_INTERVAL_MS
}

/// 工具结果是否表示 CI / 任务 / 检查仍在进行中。
pub(super) fn looks_like_pending_poll(output: &str) -> bool {
    let lower = output.to_lowercase();
    [
        "\"status\":\"in_progress\"",
        "\"status\": \"in_progress\"",
        "\"state\":\"in_progress\"",
        "\"state\": \"in_progress\"",
        "status=in_progress",
        "status: in_progress",
        "\"in_progress\":true",
        "\"in_progress\": true",
        "in progress",
        "\"status\":\"pending\"",
        "\"status\": \"pending\"",
        "\"state\":\"pending\"",
        "\"state\": \"pending\"",
        "\"status\":\"queued\"",
        "\"status\": \"queued\"",
        "\"state\":\"queued\"",
        "\"state\": \"queued\"",
        "build is pending",
        "checks pending",
        "ci pending",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// 文件修改工具返回结果确实改动了内容（排除 `no changes` 这类空改）。
pub(super) fn is_effective_file_mutation(tool_name: &str, output: &str, is_error: bool) -> bool {
    if is_error {
        return false;
    }
    if !matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "edit" | "write" | "apply_patch" | "multi_edit" | "notebook_edit"
    ) {
        return false;
    }
    let lower = output.to_lowercase();
    ![
        "no changes",
        "0 replacements",
        "nothing changed",
        "unchanged",
        // `apply_patch` 对空补丁返回的成功结果是 `No files were modified.`。
        "no files were modified",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// 工具重复/停滞类检测器：第一次到停止线先发最后提醒，再重复才硬停。
pub(super) fn is_two_stage_tool_kind(kind: LoopDetectorKind) -> bool {
    use LoopDetectorKind::*;
    matches!(
        kind,
        ConsecutiveToolCalls
            | GlobalRepeatedToolCalls
            | AlternatingToolCalls
            | ReadFileLoop
            | ShellStagnation
            | ActionStagnation
            | InvalidArgumentRepeat
            | ExecutionFailureRepeat
    )
}

/// 参数摘要（截断到 120 字符），写进提醒与停止原因让用户看清停在哪个动作上。
pub(super) fn action_summary(
    tool_name: &str,
    arguments: &indexmap::IndexMap<String, serde_json::Value>,
) -> String {
    let raw = arguments
        .get("command")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
        .or_else(|| {
            arguments
                .get("path")
                .or_else(|| arguments.get("file_path"))
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            super::canonical_json(&serde_json::Value::Object(
                arguments.clone().into_iter().collect(),
            ))
        });
    let mut summary: String = raw.chars().take(120).collect();
    if raw.chars().count() > 120 {
        summary.push('…');
    }
    format!("{tool_name}({summary})")
}

pub(super) fn polling_reminder(tool_name: &str, count: u32) -> String {
    format!(
        "<loop-guard kind=\"polling\" count=\"{count}\">`{tool_name}` is polling a task that is still in progress.\nDo not busy-poll. Prefer `bash` with `background: true` (you are notified on completion) or one shell loop that sleeps and checks with a timeout (for example `for i in $(seq 1 30); do out=$(cmd); echo \"$out\" | grep -q '\"status\":\"in_progress\"' || break; sleep 5; done`). Repeats spaced at least 60s apart are not treated as a loop.</loop-guard>"
    )
}

impl super::LoopGuard {
    pub(super) fn prepare_tool_call(
        &mut self,
        key: &str,
        tool_name: &str,
        arguments: &indexmap::IndexMap<String, serde_json::Value>,
    ) -> (u64, bool) {
        let now = now_ms();
        if self
            .last_call_at
            .get(key)
            .is_some_and(|last| is_spaced_poll(*last, now))
        {
            self.epoch += 1;
            self.poll_budget.remove(key);
            self.poll_reminded.remove(key);
        }
        self.last_call_at.insert(key.to_owned(), now);
        self.action_summaries
            .entry(key.to_owned())
            .or_insert_with(|| action_summary(tool_name, arguments));
        let polling = self.poll_budget.get(key).copied().unwrap_or(0) > 0;
        if polling {
            let remaining = self.poll_budget.get_mut(key).expect("poll budget present");
            *remaining = remaining.saturating_sub(1);
            if self.poll_reminded.insert(key.to_owned()) {
                self.pending_reminder = Some(polling_reminder(tool_name, 1));
            }
        }
        (self.epoch, polling)
    }

    pub(super) fn note_tool_result(
        &mut self,
        key: &str,
        tool_name: &str,
        output: &str,
        is_error: bool,
        record_epoch: u64,
    ) {
        if record_epoch != self.epoch {
            return;
        }
        if is_effective_file_mutation(tool_name, output, is_error) {
            self.epoch += 1;
            self.warned.clear();
            self.stop_warned.clear();
            self.poll_reminded.clear();
            return;
        }
        if !is_error && looks_like_pending_poll(output) {
            // 一轮轮询宽免只在第一次拿到 pending 结果时发放；后续每次 pending
            // 结果都不能把剩余次数补回满额，否则卡住的任务会无限轮询下去。
            self.poll_budget
                .entry(key.to_owned())
                .or_insert(POLL_GRACE_CALLS);
        } else {
            // 结果完成或出错都结束这一轮轮询，下次 pending 重新发放宽免。
            self.poll_budget.remove(key);
            self.poll_reminded.remove(key);
        }
    }

    pub(super) fn decide_outcome(
        &mut self,
        detection: super::LoopDetection,
        action: Option<usize>,
    ) -> super::LoopGuardOutcome {
        use super::LoopGuardOutcome;
        let gate_key = detection_gate_key(&detection);
        // 同一次重复动作的调用检测器和结果检测器共用一次豁免：调用阶段已经
        // 用掉豁免时，这条记录上的结果检测器不再扣第二次。
        if action.is_some_and(|position| {
            self.history
                .get(position)
                .is_some_and(|record| record.resume_exempted)
        }) {
            self.warned
                .retain(|(_, warned_key)| warned_key != &gate_key);
            self.stop_warned.remove(&gate_key);
            return LoopGuardOutcome::Continue;
        }
        if let Some(remaining) = self.resume_exempt.get_mut(&gate_key)
            && *remaining > 0
        {
            *remaining -= 1;
            if let Some(record) = action.and_then(|position| self.history.get_mut(position)) {
                record.resume_exempted = true;
            }
            self.warned
                .retain(|(_, warned_key)| warned_key != &gate_key);
            self.stop_warned.remove(&gate_key);
            return LoopGuardOutcome::Continue;
        }
        if !self.config.stop_on_detection
            && detection.count >= detection.stop_at
            && is_two_stage_tool_kind(detection.kind)
            && self.stop_warned.insert(gate_key.clone())
        {
            self.pending_reminder = Some(format!(
                "<loop-guard kind=\"{}\" count=\"{}\" final-warning=\"true\">{}\nThis action was repeated {} times (stop threshold {}); the run stopped being allowed to repeat it without change. It WILL be stopped the next time it repeats. {} {}</loop-guard>",
                detection.kind.as_str(),
                detection.count,
                detection.message,
                detection.count,
                detection.stop_at,
                detection.kind.reminder(),
                pacing_wait_hint(&detection)
            ));
            return LoopGuardOutcome::Warn(detection);
        }
        if self.config.stop_on_detection || detection.count >= detection.stop_at {
            self.resume_exempt.clear();
            self.stopped = Some(detection.clone());
            LoopGuardOutcome::Stop(detection)
        } else {
            self.warn_only(detection)
        }
    }

    pub(super) fn stop_or_warn(
        &mut self,
        detection: super::LoopDetection,
        action: Option<usize>,
    ) -> super::LoopGuardOutcome {
        self.decide_outcome(detection, action)
    }
}

pub(super) fn detection_gate_key(detection: &super::LoopDetection) -> String {
    detection
        .repeat_key
        .clone()
        .unwrap_or_else(|| detection.kind.as_str().to_string())
}

fn pacing_wait_hint(detection: &super::LoopDetection) -> &'static str {
    if detection.kind == super::LoopDetectorKind::ShellStagnation
        || detection.kind == super::LoopDetectorKind::ActionStagnation
        || detection.kind == super::LoopDetectorKind::ConsecutiveToolCalls
        || detection.kind == super::LoopDetectorKind::GlobalRepeatedToolCalls
    {
        "If you are waiting on CI, a build or a background job, use `bash` with `background: true` or a sleep-and-timeout loop, or space checks at least 60s apart. If you made progress by editing files, edit first. To override a mistaken stop later, reply \"继续\"."
    } else {
        "Change the approach or explain to the user what is blocking progress."
    }
}

#[cfg(test)]
mod tests;
