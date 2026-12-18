//! 仅在阶段期限严格早于 Work 期限时设置阶段计时器。先记录超时原因再触发取消。

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::AgentSession;

impl AgentSession {
    pub(super) fn start_stage_timer(
        &self,
        name: &str,
        seconds: Option<u64>,
        work_deadline: Option<Instant>,
        stage_cancel: &CancellationToken,
        stage_timed_out: &Arc<AtomicBool>,
    ) -> Option<JoinHandle<()>> {
        let seconds = seconds?;
        let Some(deadline) = Instant::now().checked_add(Duration::from_secs(seconds)) else {
            self.record_continuity_diagnostic(format!(
                "stage `{name}` timeout {seconds}s exceeds the clock range; running without a stage deadline"
            ));
            return None;
        };
        if !Self::stage_deadline_precedes_work(deadline, work_deadline) {
            return None;
        }
        let timed_out = Arc::clone(stage_timed_out);
        let token = stage_cancel.clone();
        Some(tokio::spawn(async move {
            tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
            timed_out.store(true, Ordering::SeqCst);
            token.cancel();
        }))
    }

    /// stage 预算定时器是否真的决定了终态。
    ///
    /// stage 定时器只为**严格早于** Work 截止时间的预算 arm（见 `run_staged_work`），
    /// 因此两个定时器落在同一 Instant 时不会互相改写终态归属。定时器取消与 stage
    /// 收尾仍会竞争：已经 `Completed` 的运行（取消生效前已收尾）与 Work 级取消
    /// （host cancel / Work deadline）都优先于 stage 超时，否则会把成功结果或宿主
    /// 主动取消改写成 `TimedOut`，并丢掉已产出的 artifact。
    pub(in crate::agent_session) fn stage_deadline_won(
        stage_timed_out: bool,
        work_cancelled: bool,
        terminal: crate::subagent::SubagentTerminal,
    ) -> bool {
        stage_timed_out
            && !work_cancelled
            && terminal != crate::subagent::SubagentTerminal::Completed
    }

    /// stage 预算是否严格早于 Work 截止时间（没有 Work 截止时间时总是由 stage 决定）。
    ///
    /// 相等也不行：两个定时器在同一 Instant 到期时谁先被调度取决于运行时，stage
    /// 先跑会把 Work 级超时改写成 stage 的 reason 与预算归属。
    pub(in crate::agent_session) fn stage_deadline_precedes_work(
        stage_deadline: std::time::Instant,
        work_deadline: Option<std::time::Instant>,
    ) -> bool {
        work_deadline.is_none_or(|work| stage_deadline < work)
    }
}
