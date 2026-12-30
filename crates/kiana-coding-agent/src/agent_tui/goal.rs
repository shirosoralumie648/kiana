//! `/goal` 长期目标的 TUI 交互：子命令、重启确认、自动续跑与状态栏。
use super::*;
use kiana_session::agent_session::goal::{
    GoalEvidence, GoalStatus, GoalStopReason, SessionGoalState, collect_goal_evidence,
    current_protected_violations, draft_goal_requirements, merge_draft_requirements,
};
use std::path::Path;
use tokio_util::sync::CancellationToken;
mod text;
use text::*;

/// 一个会话里正在进行的 goal 轮次交接状态（不持久化）。
#[derive(Default)]
pub(super) struct State {
    /// 正在后台跑的验收任务（spawn_local）。
    pub(super) job: Option<tokio::task::JoinHandle<(Vec<GoalEvidence>, f64)>>,
    /// 已取消、还没被回收的验收任务：等它真的退出才放行下一轮。
    pub(super) aborted: Option<tokio::task::JoinHandle<(Vec<GoalEvidence>, f64)>>,
    /// 验收完、下一轮已经排好，等门槛满足就发。
    pub(super) next_round: Option<u32>,
    /// 上一轮 `turn/completed` 的 status，等 `finish_after_settled` 消费。
    pub(super) last_turn: Option<String>,
    pub(super) last_turn_error: Option<String>,
    /// 上一轮是被用户直接拒绝结束的。
    pub(super) rejected: bool,
    /// 重启时把 Active 降级成 AwaitingConfirmation 失败，内存里仍按待确认处理。
    pub(super) restore_failed: bool,
    /// 正在跑的验收任务的取消令牌。
    pub(super) cancel: Option<CancellationToken>,
    /// 接进目标轮次前的原预算句柄，目标停下或结束时恢复。
    pub(super) budget_prev: Option<Option<kiana_agent_core::budget::BudgetHandle>>,
}

impl State {
    fn output_limited(&self) -> bool {
        self.last_turn.as_deref() == Some("failed")
            && self
                .last_turn_error
                .as_deref()
                .is_some_and(crate::terminal_ui::events::is_output_limit)
    }

    pub(super) fn pending(&self) -> bool {
        self.job.is_some()
            || self.aborted.is_some()
            || self.next_round.is_some()
            || self.last_turn.is_some()
    }

    /// 清空轮次交接状态，但保留还没回收的取消任务。
    pub(super) fn reset(&mut self) {
        let aborted = self.aborted.take();
        let budget_prev = self.budget_prev.take();
        *self = Self {
            aborted,
            budget_prev,
            ..Self::default()
        };
    }

    /// 验收任务还在跑时拒绝会改动会话的其他命令。
    pub(super) fn ensure_idle(&self) -> Result<(), String> {
        if self.job.is_some() || self.aborted.is_some() {
            return Err("目标验收仍在运行，请稍候。".into());
        }
        Ok(())
    }

    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.pending().then(|| now + Duration::from_millis(25))
    }
}

// A paused turn skips the usual evidence check. Settle the same session
// cost before saving so that /goal resume sees only the remaining budget.
fn settle_paused_turn(state: &mut SessionGoalState, total_cost: f64) {
    state.record_spent(total_cost);
    state.status = GoalStatus::Paused;
}

impl Ui {
    pub(super) async fn goal(&mut self, rpc: &mut Rpc, args: &str) -> Result<(), String> {
        if self.work {
            return Err("请在 Agent 标签使用 /goal。".into());
        }
        match parse_goal_command(args) {
            GoalCommand::Status => {
                self.show_goal_status();
                Ok(())
            }
            GoalCommand::Pause => self.pause_goal(),
            GoalCommand::Resume => self.resume_goal(rpc).await,
            GoalCommand::Cancel => self.cancel_goal(),
            GoalCommand::Edit(objective) => self.edit_goal(rpc, &objective).await,
            GoalCommand::Start(objective) => self.start_goal(rpc, &objective).await,
        }
    }

    async fn start_goal(&mut self, rpc: &mut Rpc, objective: &str) -> Result<(), String> {
        let objective = objective.trim();
        if objective.is_empty() {
            return Err("用法：/goal <目标>（/goal 查看状态）。".into());
        }
        let existing = self.session.goal_state();
        if existing.is_live() {
            return Err(
                "已有进行中的目标。用 /goal edit <新目标> 修改，或 /goal cancel 取消。".into(),
            );
        }
        self.idle()?;
        self.ensure_writable()?;
        let mut state = SessionGoalState::new(objective, goal_now());
        state.revision = existing.revision;
        let local = state.requirements.clone();
        if let Some((requirements, cost)) =
            draft_goal_requirements(&self.session, objective, None).await
        {
            state.requirements = merge_draft_requirements(&local, requirements);
            state.add_aux_cost(cost);
        }
        self.apply_goal_limits(&mut state);
        state.set_cost_baseline(self.session.get_session_stats().cost);
        self.capture_goal_baseline(&mut state);
        if state.has_unconfirmed_checks() {
            state.status = GoalStatus::AwaitingConfirmation;
            let saved = self.save_goal_state(state)?;
            self.goal.reset();
            self.feed.note(false, goal_confirmation_text(&saved));
            return Ok(());
        }
        state.checks_confirmed = true;
        let saved = self.save_goal_state(state)?;
        self.goal.reset();
        self.feed.note(
            false,
            format!(
                "长期目标已设定：{}\n每轮结束后 Kiana 会按自动检查重跑验收；没有自动检查的会对照真实记录判断。 /goal 看状态 · /goal pause 暂停 · /goal cancel 取消",
                saved.objective
            ),
        );
        if !self.goal_budget_gate(&saved) {
            return Ok(());
        }
        self.arm_goal_budget(&saved);
        match self.send(rpc, &saved.round_prompt()).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.pause_goal_after_turn(
                    "发送失败，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
                );
                Err(error)
            }
        }
    }

    fn pause_goal(&mut self) -> Result<(), String> {
        let mut state = self.session.goal_state();
        if !state.has_goal() {
            return Err("还没有长期目标。用 /goal <目标> 设定。".into());
        }
        if !state.is_live() {
            return Err("目标已经结束，不能暂停。".into());
        }
        if state.status == GoalStatus::Paused {
            self.feed.note(false, "目标已暂停。按 /goal resume 继续。");
            return Ok(());
        }
        self.cancel_goal_job();
        state.status = GoalStatus::Paused;
        let saved = self.save_goal_state(state)?;
        self.goal.next_round = None;
        if self.events.active() || !self.steering.is_empty() {
            self.interrupt();
            self.notice = "正在停止…".into();
        }
        self.feed.note(
            false,
            format!(
                "目标已暂停（第 {}/{} 轮）。按 /goal resume 继续，/goal cancel 取消。",
                saved.round, saved.max_rounds
            ),
        );
        Ok(())
    }

    pub(super) async fn resume_goal(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        let mut state = self.session.goal_state();
        if !state.has_goal() {
            return Err("还没有长期目标。用 /goal <目标> 设定。".into());
        }
        if state.status == GoalStatus::Active && !self.goal.restore_failed {
            return Err("目标正在进行中。".into());
        }
        if state.status != GoalStatus::Active
            && !matches!(
                state.status,
                GoalStatus::Paused | GoalStatus::AwaitingConfirmation
            )
        {
            return Err("这个目标已经结束。用 /goal <新目标> 重新设定。".into());
        }
        self.idle()?;
        self.ensure_writable()?;
        state.status = GoalStatus::Active;
        state.stop_reason = None;
        state.stop_message = None;
        state.checks_confirmed = true;
        let saved = self.save_goal_state(state)?;
        self.goal.restore_failed = false;
        self.goal.last_turn = None;
        self.goal.rejected = false;
        self.goal.next_round = None;
        self.feed.note(
            false,
            format!("继续目标：第 {}/{} 轮", saved.round, saved.max_rounds),
        );
        if !self.goal_budget_gate(&saved) {
            return Ok(());
        }
        self.arm_goal_budget(&saved);
        match self.send(rpc, &saved.round_prompt()).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.pause_goal_after_turn(
                    "发送失败，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
                );
                Err(error)
            }
        }
    }

    fn cancel_goal(&mut self) -> Result<(), String> {
        let mut state = self.session.goal_state();
        if !state.has_goal() {
            return Err("还没有长期目标。".into());
        }
        if matches!(state.status, GoalStatus::Completed | GoalStatus::Cancelled) {
            self.feed.note(false, "目标已经结束。");
            return Ok(());
        }
        self.cancel_goal_job();
        state.status = GoalStatus::Cancelled;
        state.stop_reason = None;
        state.stop_message = None;
        state.final_report = Some(state.build_final_report());
        let saved = self.save_goal_state(state)?;
        self.goal.restore_failed = false;
        self.goal.next_round = None;
        if self.events.active() || !self.steering.is_empty() {
            self.interrupt();
            self.notice = "正在停止…".into();
        }
        self.feed
            .note(false, saved.final_report.unwrap_or_default());
        Ok(())
    }

    async fn edit_goal(&mut self, rpc: &mut Rpc, objective: &str) -> Result<(), String> {
        let objective = objective.trim();
        if objective.is_empty() {
            return Err("用法：/goal edit <新目标>。".into());
        }
        let old = self.session.goal_state();
        if !old.has_goal() {
            return self.start_goal(rpc, objective).await;
        }
        self.idle()?;
        self.ensure_writable()?;
        self.cancel_goal_job();
        let mut state = SessionGoalState::new(objective, goal_now());
        state.goal_id = old.goal_id;
        state.created_at = old.created_at;
        state.revision = old.revision;
        let local = state.requirements.clone();
        if let Some((requirements, cost)) =
            draft_goal_requirements(&self.session, objective, None).await
        {
            state.requirements = merge_draft_requirements(&local, requirements);
            state.add_aux_cost(cost);
        }
        self.apply_goal_limits(&mut state);
        state.set_cost_baseline(self.session.get_session_stats().cost);
        self.capture_goal_baseline(&mut state);
        if state.has_unconfirmed_checks() {
            state.status = GoalStatus::AwaitingConfirmation;
            let saved = self.save_goal_state(state)?;
            self.goal.reset();
            self.feed.note(false, goal_confirmation_text(&saved));
            return Ok(());
        }
        state.checks_confirmed = true;
        let saved = self.save_goal_state(state)?;
        self.goal.reset();
        self.feed.note(
            false,
            format!("目标已改为：{}\n从第 1 轮重新开始。", saved.objective),
        );
        if !self.goal_budget_gate(&saved) {
            return Ok(());
        }
        self.arm_goal_budget(&saved);
        match self.send(rpc, &saved.round_prompt()).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.pause_goal_after_turn(
                    "发送失败，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
                );
                Err(error)
            }
        }
    }

    pub(super) fn goal_awaiting_confirmation(&self) -> bool {
        self.session.goal_state().status == GoalStatus::AwaitingConfirmation
            || self.goal.restore_failed
    }

    /// 自动续跑的门槛：和 composer 的发送门槛一致，另加 goal 专属的暂停条件。
    fn goal_ready(&self) -> bool {
        !self.work
            && !self.events.active()
            && self.compaction.is_none()
            && self.steering.is_empty()
            && self.bash.running.is_none()
            && !self.bash.mode
            && !self.overlay_open()
            && self.approval.is_none()
            && self.dialogs.is_empty()
            && self.interruption.is_none()
            && self.picker.is_none()
            && self.exit.is_none()
            && self.queue.is_empty()
    }

    fn start_goal_check(&mut self, state: SessionGoalState) {
        let session = self.session.clone();
        let token = CancellationToken::new();
        let child = token.clone();
        let (round, max_rounds) = (state.round, state.max_rounds);
        let job = tokio::task::spawn_local(async move {
            collect_goal_evidence(&session, &state, &child).await
        });
        self.goal.cancel = Some(token);
        self.goal.job = Some(job);
        self.feed
            .note(false, format!("第 {round}/{max_rounds} 轮结束，正在验收…"));
    }

    fn cancel_goal_job(&mut self) {
        if let Some(token) = self.goal.cancel.take() {
            token.cancel();
        }
        if let Some(job) = self.goal.job.take() {
            job.abort();
            self.goal.aborted = Some(job);
        }
    }

    fn pause_goal_after_turn(&mut self, message: &str) {
        let mut state = self.session.goal_state();
        if state.status != GoalStatus::Active {
            return;
        }
        settle_paused_turn(&mut state, self.session.get_session_stats().cost);
        match self.save_goal_state(state) {
            Ok(_) => self.feed.note(false, message),
            Err(error) => self.feed.note(true, error),
        }
    }

    fn stop_goal(&mut self, reason: GoalStopReason, message: &str) {
        let mut state = self.session.goal_state();
        if state.status != GoalStatus::Active {
            return;
        }
        state.status = GoalStatus::Stopped;
        state.stop_reason = Some(reason);
        state.stop_message = Some(message.to_string());
        state.final_report = Some(state.build_final_report());
        let report = state.final_report.clone().unwrap_or_default();
        match self.save_goal_state(state) {
            Ok(_) => self.feed.note(false, format!("{message}\n{report}")),
            Err(error) => self.feed.note(true, error),
        }
    }

    /// `finish_after_settled` 的末尾钩子：一轮结束后验收并决定下一轮。
    /// 返回是否推进了状态；没推进（比如界面暂时不空）时调用方下一帧再试。
    pub(super) async fn advance_goal(&mut self, rpc: &mut Rpc) -> bool {
        if self.goal.rejected {
            self.goal.rejected = false;
            self.goal.next_round = None;
            self.goal.last_turn = None;
            self.pause_goal_after_turn(
                "本轮被用户拒绝，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
            );
            return true;
        }
        let state = self.session.goal_state();
        if state.status != GoalStatus::Active {
            self.goal.next_round = None;
            return self.goal.last_turn.take().is_some();
        }
        if self.goal.output_limited() {
            self.goal.next_round = None;
            self.goal.last_turn = None;
            self.pause_goal_after_turn(
                "达到单次输出上限，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
            );
            return true;
        }
        if self.goal.last_turn.as_deref() == Some("interrupted") {
            self.goal.last_turn = None;
            self.pause_goal_after_turn(
                "本轮已停止，目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
            );
            return true;
        }
        if self.goal.last_turn.as_deref() == Some("failed")
            && let Some(message) = self.goal_environment_message()
        {
            self.goal.last_turn = None;
            self.stop_goal(GoalStopReason::Environment, &message);
            return true;
        }
        if self.goal.next_round.is_some() {
            return self.try_send_goal_round(rpc).await;
        }
        if self.goal.last_turn.is_none() || self.work || self.goal.job.is_some() {
            return false;
        }
        if !self.goal_ready() {
            return false;
        }
        self.goal.last_turn = None;
        self.start_goal_check(state);
        true
    }

    /// 验收任务完成后推进状态：完成 → 完成；到上限/停滞 → 停；否则下一轮。
    pub(super) async fn poll_goal(&mut self, rpc: &mut Rpc) -> io::Result<bool> {
        if self.goal.budget_prev.is_some() && self.session.goal_state().status != GoalStatus::Active
        {
            self.restore_goal_budget();
        }
        if let Some(job) = self.goal.aborted.take() {
            if let Err(error) = job.await {
                self.feed
                    .note(true, format!("验收任务没有正常结束：{error}"));
            }
            return Ok(true);
        }
        if self.goal.job.as_ref().is_some_and(|job| !job.is_finished()) {
            return Ok(false);
        }
        if self.goal.job.is_none() {
            if self.goal.last_turn.is_some() {
                return Ok(self.advance_goal(rpc).await);
            }
            let next = self.goal.next_round.is_some();
            return Ok(next && self.try_send_goal_round(rpc).await);
        }
        let job = self.goal.job.take().expect("goal job");
        self.goal.cancel = None;
        let (evidence, aux_cost) = match job.await {
            Ok(evidence) => evidence,
            Err(error) => {
                self.feed.note(true, format!("验收任务失败：{error}"));
                let mut state = self.session.goal_state();
                if state.status == GoalStatus::Active {
                    state.status = GoalStatus::Paused;
                    state.final_report = Some(state.build_final_report());
                    match self.save_goal_state(state) {
                        Ok(_) => self.feed.note(
                            false,
                            "目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
                        ),
                        Err(error) => self.feed.note(true, error),
                    }
                }
                return Ok(true);
            }
        };
        let mut state = self.session.goal_state();
        if state.status != GoalStatus::Active {
            return Ok(true);
        }
        let now = goal_now();
        state.record_spent(self.session.get_session_stats().cost);
        state.add_aux_cost(aux_cost);
        state.protected_violations = current_protected_violations(&state, Path::new(&self.cwd));
        state.record_evidence(evidence, now, self.goal_git_state().as_deref());
        if state.all_requirements_passed() {
            state.status = GoalStatus::Completed;
            state.stop_reason = None;
            state.final_report = Some(state.build_final_report());
            let report = state.final_report.clone().unwrap_or_default();
            match self.save_goal_state(state) {
                Ok(_) => self
                    .feed
                    .note(false, format!("目标完成，全部要求都有证据通过。\n{report}")),
                Err(error) => self.feed.note(true, error),
            }
            return Ok(true);
        }
        if let Some(reason) = state.budget_stop(now) {
            state.status = GoalStatus::Stopped;
            state.stop_reason = Some(reason);
            state.final_report = Some(state.build_final_report());
            let report = state.final_report.clone().unwrap_or_default();
            match self.save_goal_state(state) {
                Ok(_) => self.feed.note(
                    false,
                    format!("目标已停下（{}）。\n{report}", reason.label()),
                ),
                Err(error) => self.feed.note(true, error),
            }
            return Ok(true);
        }
        if state.stalled() {
            state.status = GoalStatus::Stopped;
            state.stop_reason = Some(GoalStopReason::NoProgress);
            state.final_report = Some(state.build_final_report());
            let report = state.final_report.clone().unwrap_or_default();
            match self.save_goal_state(state) {
                Ok(_) => self
                    .feed
                    .note(false, format!("连续几轮没有进展，目标已停下。\n{report}")),
                Err(error) => self.feed.note(true, error),
            }
            return Ok(true);
        }
        state.round = state.round.saturating_add(1);
        let saved = match self.save_goal_state(state.clone()) {
            Ok(saved) => saved,
            Err(error) => {
                self.feed.note(true, error);
                state.status = GoalStatus::Paused;
                state.final_report = Some(state.build_final_report());
                if let Err(error) = self.save_goal_state(state) {
                    self.feed.note(true, error);
                }
                return Ok(true);
            }
        };
        self.goal.next_round = Some(saved.round);
        Ok(true)
    }

    async fn try_send_goal_round(&mut self, rpc: &mut Rpc) -> bool {
        if self.goal.next_round.is_none() || !self.goal_ready() || self.goal.rejected {
            return false;
        }
        self.goal.next_round = None;
        let state = self.session.goal_state();
        if state.status != GoalStatus::Active {
            return true;
        }
        self.goal.last_turn = None;
        if !self.goal_budget_gate(&state) {
            return true;
        }
        self.arm_goal_budget(&state);
        match self.send(rpc, &state.round_prompt()).await {
            Ok(()) => {
                self.feed.note(
                    false,
                    format!("继续目标：第 {}/{} 轮", state.round, state.max_rounds),
                );
                true
            }
            Err(error) => {
                self.feed.note(true, error);
                let mut state = self.session.goal_state();
                if state.status == GoalStatus::Active {
                    state.status = GoalStatus::Paused;
                    state.final_report = Some(state.build_final_report());
                    match self.save_goal_state(state) {
                        Ok(_) => self.feed.note(
                            false,
                            "目标已暂停。按 /goal resume 继续，/goal cancel 取消。",
                        ),
                        Err(error) => self.feed.note(true, error),
                    }
                }
                true
            }
        }
    }
}

#[cfg(test)]
mod tests;

impl Drop for Ui {
    fn drop(&mut self) {
        self.cancel_goal_job();
        if let Some(job) = self.goal.aborted.take() {
            job.abort();
        }
        self.restore_goal_budget();
    }
}
