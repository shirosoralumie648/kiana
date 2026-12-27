//! `-p` 无头模式下的 `/goal` 长期目标：子命令与多轮驱动。

use super::*;
use kiana_agent_core::budget::budget_handle;
use kiana_session::agent_session::goal::{
    GoalProtectedBaseline, GoalStatus, GoalStopReason, SessionGoalState, collect_goal_evidence,
    current_protected_violations, draft_goal_requirements, environment_stop_message,
    goal_git_fingerprint, goal_git_snapshot, merge_draft_requirements, protected_hashes,
};
use kiana_session::agent_session_services::{budget_config_from_settings, merge_budget_config};
use std::path::Path;

/// 目标轮次期间装上的预算句柄；离开 `run_goal_loop` 时恢复原来的。
struct GoalBudgetGuard {
    agent: kiana_agent_core::Agent,
    previous: Option<kiana_agent_core::budget::BudgetHandle>,
}

impl Drop for GoalBudgetGuard {
    fn drop(&mut self) {
        self.agent.set_budget(self.previous.take());
    }
}

/// `/goal` 的参数解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
enum GoalCommand {
    Status,
    Pause,
    Resume,
    Cancel,
    Edit(String),
    Start(String),
}

fn parse_goal_command(args: &str) -> GoalCommand {
    let args = args.trim();
    if args.is_empty() || args == "status" {
        return GoalCommand::Status;
    }
    let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    match word {
        "pause" => GoalCommand::Pause,
        "resume" => GoalCommand::Resume,
        "cancel" | "off" => GoalCommand::Cancel,
        "edit" => GoalCommand::Edit(rest.trim().to_string()),
        _ => GoalCommand::Start(args.to_string()),
    }
}

fn goal_now() -> i64 {
    kiana_config::cloud::now_ms() as i64
}

fn goal_state(session: &dyn PrintSession) -> SessionGoalState {
    session.goal_state().unwrap_or_default()
}

fn goal_session_budget_stop(session: &dyn PrintSession) -> Option<BudgetStopReason> {
    let budget = session.agent()?.budget()?;
    lock(&budget).stop_reason()
}

/// 本轮 turn 失败时的可读原因：能归到环境/认证就给对应说明，否则退回通用提示。
fn goal_turn_failure_message(session: &dyn PrintSession) -> String {
    let error = session.messages().iter().rev().find_map(|message| {
        if message.role() != "assistant" {
            return None;
        }
        match message {
            AgentMessage::Standard(Message::Assistant(assistant)) => assistant
                .error_message
                .clone()
                .filter(|message| !message.is_empty()),
            AgentMessage::Custom(object) => object
                .get("errorMessage")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .map(str::to_string),
            _ => None,
        }
    });
    let agent_session = session.agent_session();
    let provider = agent_session.model().map(|model| model.provider.clone());
    let configured = provider.as_ref().is_some_and(|provider| {
        agent_session
            .model_runtime()
            .get_provider_auth_status(provider)
            .configured
    });
    environment_stop_message(provider.as_deref(), configured, error.as_deref()).unwrap_or_else(
        || {
            error
                .as_deref()
                .and_then(kiana_core::provider_diagnostic::hint)
                .unwrap_or_else(|| "本轮请求失败，目标已停下。".to_string())
        },
    )
}

impl PrintRun {
    pub(super) async fn goal_command(
        &self,
        session: &dyn PrintSession,
        args: &str,
        interrupt: Option<&CancellationToken>,
    ) -> Result<i32, String> {
        match parse_goal_command(args) {
            GoalCommand::Status => {
                let state = goal_state(session);
                if state.has_goal() {
                    self.goal_write(session, &format!("{}\n", state.summary()));
                } else {
                    self.goal_write(session, "还没有长期目标。用 /goal <目标> 设定。\n");
                }
                Ok(0)
            }
            GoalCommand::Pause => self.pause_goal(session),
            GoalCommand::Resume => self.resume_goal(session, interrupt).await,
            GoalCommand::Cancel => self.cancel_goal(session),
            GoalCommand::Edit(objective) => self.edit_goal(session, &objective, interrupt).await,
            GoalCommand::Start(objective) => self.start_goal(session, &objective, interrupt).await,
        }
    }

    fn goal_error(&self, message: &str) -> Result<i32, String> {
        self.errors.write_line(message);
        Ok(2)
    }

    /// `/goal` 的输出：文本模式原样写，JSON 模式写一行结果记录（不改 JSON 契约）。
    fn goal_write(&self, session: &dyn PrintSession, text: &str) {
        if self.mode == PrintOutputMode::Text {
            self.io.write_raw(text);
        } else {
            let result = panel_result(
                session.session_id(),
                text.trim_end().to_string(),
                self.shared.query_id(),
            );
            self.io.write_raw(&result.to_json_line());
        }
    }

    fn arm_goal_budget(&self, session: &dyn PrintSession, state: &SessionGoalState) {
        let Some(agent) = session.agent() else {
            return;
        };
        let settings = session.agent_session().settings_manager().get_settings();
        let config = merge_budget_config(
            budget_config_from_settings(&settings),
            Some(state.round_budget_config(goal_now())),
            None,
        );
        agent.set_budget(config.map(|config| budget_handle(config, &agent.model())));
    }

    fn apply_goal_limits(&self, session: &dyn PrintSession, state: &mut SessionGoalState) {
        let settings = session.agent_session().settings_manager().get_settings();
        if let Some(budget) = budget_config_from_settings(&settings) {
            state.tighten_budget(
                budget.max_turns,
                budget.max_wall_clock_ms,
                budget.max_cost_usd,
            );
        }
    }

    fn capture_goal_baseline(&self, session: &dyn PrintSession, state: &mut SessionGoalState) {
        let cwd = session.agent_session().session_cwd();
        let hashes = protected_hashes(state, Path::new(&cwd));
        let snapshot = goal_git_snapshot(Path::new(&cwd));
        state.last_git_state = snapshot.as_ref().map(goal_git_fingerprint);
        state.protected_baseline = Some(GoalProtectedBaseline {
            head: snapshot.as_ref().and_then(|snapshot| snapshot.head.clone()),
            changed: snapshot
                .map(|snapshot| snapshot.changed)
                .unwrap_or_default(),
            hashes,
        });
    }

    async fn start_goal(
        &self,
        session: &dyn PrintSession,
        objective: &str,
        interrupt: Option<&CancellationToken>,
    ) -> Result<i32, String> {
        let objective = objective.trim();
        if objective.is_empty() {
            return self.goal_error("用法：/goal <目标>（/goal 查看状态）。");
        }
        if goal_state(session).is_live() {
            return self.goal_error(
                "已有进行中的目标。用 /goal edit <新目标> 修改，或 /goal cancel 取消。",
            );
        }
        let mut state = SessionGoalState::new(objective, goal_now());
        state.revision = goal_state(session).revision;
        let local = state.requirements.clone();
        let agent_session = session.agent_session();
        if let Some((requirements, cost)) =
            draft_goal_requirements(&agent_session, objective, interrupt).await
        {
            state.requirements = merge_draft_requirements(&local, requirements);
            state.add_aux_cost(cost);
        }
        self.apply_goal_limits(session, &mut state);
        state.set_cost_baseline(session.session_stats().cost);
        self.capture_goal_baseline(session, &mut state);
        // `-p` 下 `/goal <目标>` 视为确认：直接执行模型提议的检查命令。
        state.checks_confirmed = true;
        let saved = session.save_goal_state(state)?;
        self.goal_write(
            session,
            &format!(
                "长期目标已设定：{}\n每轮结束后 Kiana 会按自动检查重跑验收；没有自动检查的会对照真实记录判断。 /goal 看状态 · /goal pause 暂停 · /goal cancel 取消\n",
                saved.objective
            ),
        );
        self.run_goal_loop(session, saved, interrupt).await
    }

    fn pause_goal(&self, session: &dyn PrintSession) -> Result<i32, String> {
        let mut state = goal_state(session);
        if !state.has_goal() {
            return self.goal_error("还没有长期目标。用 /goal <目标> 设定。");
        }
        if !state.is_live() {
            return self.goal_error("目标已经结束，不能暂停。");
        }
        if state.status == GoalStatus::Paused {
            self.goal_write(session, "目标已暂停。按 /goal resume 继续。\n");
            return Ok(0);
        }
        state.status = GoalStatus::Paused;
        let saved = session.save_goal_state(state)?;
        self.goal_write(
            session,
            &format!(
                "目标已暂停（第 {}/{} 轮）。按 /goal resume 继续，/goal cancel 取消。\n",
                saved.round, saved.max_rounds
            ),
        );
        Ok(0)
    }

    async fn resume_goal(
        &self,
        session: &dyn PrintSession,
        interrupt: Option<&CancellationToken>,
    ) -> Result<i32, String> {
        let mut state = goal_state(session);
        if !state.has_goal() {
            return self.goal_error("还没有长期目标。用 /goal <目标> 设定。");
        }
        if !matches!(
            state.status,
            GoalStatus::Active | GoalStatus::Paused | GoalStatus::AwaitingConfirmation
        ) {
            return self.goal_error("这个目标已经结束。用 /goal <新目标> 重新设定。");
        }
        state.status = GoalStatus::Active;
        state.stop_reason = None;
        state.stop_message = None;
        state.checks_confirmed = true;
        let saved = session.save_goal_state(state)?;
        self.goal_write(
            session,
            &format!("继续目标：第 {}/{} 轮\n", saved.round, saved.max_rounds),
        );
        self.run_goal_loop(session, saved, interrupt).await
    }

    fn cancel_goal(&self, session: &dyn PrintSession) -> Result<i32, String> {
        let mut state = goal_state(session);
        if !state.has_goal() {
            return self.goal_error("还没有长期目标。");
        }
        if matches!(state.status, GoalStatus::Completed | GoalStatus::Cancelled) {
            self.goal_write(session, "目标已经结束。\n");
            return Ok(0);
        }
        state.status = GoalStatus::Cancelled;
        state.stop_reason = None;
        state.stop_message = None;
        state.final_report = Some(state.build_final_report());
        let saved = session.save_goal_state(state)?;
        self.goal_write(
            session,
            &format!("{}\n", saved.final_report.unwrap_or_default()),
        );
        Ok(0)
    }

    async fn edit_goal(
        &self,
        session: &dyn PrintSession,
        objective: &str,
        interrupt: Option<&CancellationToken>,
    ) -> Result<i32, String> {
        let objective = objective.trim();
        if objective.is_empty() {
            return self.goal_error("用法：/goal edit <新目标>。");
        }
        let old = goal_state(session);
        if !old.has_goal() {
            return self.start_goal(session, objective, interrupt).await;
        }
        let mut state = SessionGoalState::new(objective, goal_now());
        state.goal_id = old.goal_id;
        state.created_at = old.created_at;
        state.revision = old.revision;
        let local = state.requirements.clone();
        let agent_session = session.agent_session();
        if let Some((requirements, cost)) =
            draft_goal_requirements(&agent_session, objective, interrupt).await
        {
            state.requirements = merge_draft_requirements(&local, requirements);
            state.add_aux_cost(cost);
        }
        self.apply_goal_limits(session, &mut state);
        state.set_cost_baseline(session.session_stats().cost);
        self.capture_goal_baseline(session, &mut state);
        state.checks_confirmed = true;
        let saved = session.save_goal_state(state)?;
        self.goal_write(
            session,
            &format!("目标已改为：{}\n从第 1 轮重新开始。\n", saved.objective),
        );
        self.run_goal_loop(session, saved, interrupt).await
    }

    fn goal_stop_for_interrupt(
        &self,
        session: &dyn PrintSession,
        state: &SessionGoalState,
        interrupt: Option<&CancellationToken>,
    ) -> Option<Result<i32, String>> {
        if interrupt.is_some_and(CancellationToken::is_cancelled) {
            return Some(self.finish_goal_cancelled(session, state.clone()));
        }
        if self.shared.signal_triggered.load(Ordering::SeqCst) {
            return Some(self.finish_goal_stopped(
                session,
                state.clone(),
                GoalStopReason::Environment,
                Some("收到信号，目标已停下。"),
            ));
        }
        None
    }

    async fn run_goal_loop(
        &self,
        session: &dyn PrintSession,
        mut state: SessionGoalState,
        interrupt: Option<&CancellationToken>,
    ) -> Result<i32, String> {
        let token = interrupt.cloned().unwrap_or_default();
        let _guard = session.agent().map(|agent| {
            let previous = agent.budget();
            GoalBudgetGuard { agent, previous }
        });
        loop {
            if let Some(outcome) = self.goal_stop_for_interrupt(session, &state, interrupt) {
                return outcome;
            }
            let now = goal_now();
            if let Some(reason) = state.budget_exhausted_before_round(now) {
                return self.finish_goal_stopped(session, state, reason, None);
            }
            if state.near_limit(now) {
                self.goal_write(
                    session,
                    &format!(
                        "快到上限了：第 {}/{} 轮，花费 ${:.2}/${:.2}。\n",
                        state.round, state.max_rounds, state.spent_usd, state.max_cost_usd
                    ),
                );
            }
            self.arm_goal_budget(session, &state);
            if let Err(error) = session
                .prompt(state.round_prompt(), PromptOptions::default())
                .await
            {
                if let Some(outcome) = self.goal_stop_for_interrupt(session, &state, interrupt) {
                    return outcome;
                }
                let message = terminal_prompt_error(&error);
                return self.finish_goal_stopped(
                    session,
                    state,
                    GoalStopReason::Environment,
                    Some(&message),
                );
            }
            let turn_exit = self.text_exit()?;
            if let Some(reason) = goal_session_budget_stop(session) {
                let goal_reason = match reason {
                    BudgetStopReason::TurnCapped => GoalStopReason::Rounds,
                    BudgetStopReason::TimeCapped => GoalStopReason::Time,
                    BudgetStopReason::CostCapped | BudgetStopReason::TokenCapped => {
                        GoalStopReason::Cost
                    }
                };
                return self.finish_goal_stopped(session, state, goal_reason, None);
            }
            if turn_exit != 0 {
                if let Some(outcome) = self.goal_stop_for_interrupt(session, &state, interrupt) {
                    return outcome;
                }
                if session
                    .messages()
                    .iter()
                    .rev()
                    .find(|message| message.role() == "assistant")
                    .is_some_and(is_loop_guard_stop_message)
                {
                    return self.finish_goal_stopped(
                        session,
                        state,
                        GoalStopReason::NoProgress,
                        Some("模型触发了循环保护，目标已停下。"),
                    );
                }
                let message = goal_turn_failure_message(session);
                return self.finish_goal_stopped(
                    session,
                    state,
                    GoalStopReason::Environment,
                    Some(&message),
                );
            }
            let now = goal_now();
            let cwd = session.agent_session().session_cwd();
            state.protected_violations = current_protected_violations(&state, Path::new(&cwd));
            let (evidence, aux_cost) =
                collect_goal_evidence(&session.agent_session(), &state, &token).await;
            if let Some(outcome) = self.goal_stop_for_interrupt(session, &state, interrupt) {
                return outcome;
            }
            state.record_spent(session.session_stats().cost);
            state.add_aux_cost(aux_cost);
            let git_state =
                goal_git_snapshot(Path::new(&cwd)).map(|snapshot| goal_git_fingerprint(&snapshot));
            state.record_evidence(evidence, now, git_state.as_deref());
            if state.all_requirements_passed() {
                state.status = GoalStatus::Completed;
                state.stop_reason = None;
                state.stop_message = None;
                state.final_report = Some(state.build_final_report());
                let report = state.final_report.clone().unwrap_or_default();
                session.save_goal_state(state)?;
                self.goal_write(
                    session,
                    &format!("目标完成，全部要求都有证据通过。\n{report}\n"),
                );
                return Ok(0);
            }
            if let Some(reason) = state.budget_stop(now) {
                return self.finish_goal_stopped(session, state, reason, None);
            }
            if state.stalled() {
                return self.finish_goal_stopped(session, state, GoalStopReason::NoProgress, None);
            }
            state.round = state.round.saturating_add(1);
            state = session.save_goal_state(state)?;
        }
    }

    fn finish_goal_cancelled(
        &self,
        session: &dyn PrintSession,
        mut state: SessionGoalState,
    ) -> Result<i32, String> {
        state.status = GoalStatus::Cancelled;
        state.stop_reason = None;
        state.stop_message = None;
        state.final_report = Some(state.build_final_report());
        let report = state.final_report.clone().unwrap_or_default();
        session.save_goal_state(state)?;
        self.goal_write(session, &format!("目标已取消。\n{report}\n"));
        Ok(1)
    }

    fn finish_goal_stopped(
        &self,
        session: &dyn PrintSession,
        mut state: SessionGoalState,
        reason: GoalStopReason,
        message: Option<&str>,
    ) -> Result<i32, String> {
        state.status = GoalStatus::Stopped;
        state.stop_reason = Some(reason);
        state.stop_message = message.map(str::to_string);
        state.final_report = Some(state.build_final_report());
        let report = state.final_report.clone().unwrap_or_default();
        session.save_goal_state(state)?;
        if let Some(message) = message {
            self.errors.write_line(message);
        }
        self.goal_write(
            session,
            &format!("目标已停下（{}）。\n{report}\n", reason.label()),
        );
        Ok(1)
    }
}
