//! `/goal` 的命令解析、状态栏、确认与恢复文案。
use super::*;
use crate::terminal_ui::footer::StatusItem;
use crate::terminal_ui::style::{Hint, Peach, clip};
use kiana_agent_core::budget::budget_handle;
use kiana_session::agent_session::goal::{
    GoalProtectedBaseline, environment_stop_message, goal_git_fingerprint, goal_git_snapshot,
    protected_hashes,
};
use kiana_session::agent_session_services::{budget_config_from_settings, merge_budget_config};
use std::path::Path;

/// `/goal` 的参数解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GoalCommand {
    Status,
    Pause,
    Resume,
    Cancel,
    Edit(String),
    Start(String),
}

pub(super) fn parse_goal_command(args: &str) -> GoalCommand {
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

/// 状态栏上的目标摘要；没有目标（或已取消）时不显示。
pub(super) fn goal_status_text(state: &SessionGoalState) -> Option<String> {
    let objective = clip(&state.objective, 16);
    match state.status {
        GoalStatus::None | GoalStatus::Cancelled => None,
        GoalStatus::Active => Some(format!(
            "目标 {objective} · 第 {}/{} 轮 · ${:.2}",
            state.round, state.max_rounds, state.spent_usd
        )),
        GoalStatus::Paused | GoalStatus::AwaitingConfirmation => Some(format!(
            "目标 {objective} · {} · 第 {}/{} 轮 · ${:.2}",
            state.status.label(),
            state.round,
            state.max_rounds,
            state.spent_usd
        )),
        GoalStatus::Completed => Some(format!("目标已完成 · ${:.2}", state.spent_usd)),
        GoalStatus::Stopped => Some(format!(
            "目标已停（{}） · ${:.2}",
            state.stop_reason.map(GoalStopReason::label).unwrap_or(""),
            state.spent_usd
        )),
    }
}

/// 首次确认：把模型拆出的逐条要求和将运行的检查给用户看。
pub(super) fn goal_confirmation_text(state: &SessionGoalState) -> String {
    let mut text = format!("长期目标已拆分：{}", state.objective);
    text.push_str("\n将运行以下检查：");
    for requirement in &state.requirements {
        match &requirement.check {
            Some(check) => {
                text.push_str(&format!("\n- {} → `{}`", requirement.text, check.command))
            }
            None => text.push_str(&format!("\n- {}（没有自动检查）", requirement.text)),
        }
    }
    text.push_str("\nEnter 或 /goal resume 确认并开始第 1 轮；/goal edit <新目标> 修改。");
    text
}

pub(super) fn goal_now() -> i64 {
    kiana_config::cloud::now_ms() as i64
}

impl State {
    pub(crate) fn note_turn(&mut self, turn: &serde_json::Value) {
        self.last_turn = Some(turn["status"].as_str().unwrap_or_default().to_string());
        self.last_turn_error = turn["error"]["message"].as_str().map(str::to_string);
    }
}

impl Ui {
    pub(super) fn save_goal_state(
        &self,
        state: SessionGoalState,
    ) -> Result<SessionGoalState, String> {
        self.session
            .save_goal_state(state)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn goal_status_item(&self) -> Option<StatusItem> {
        let state = self.session.goal_state();
        let text = goal_status_text(&state)?;
        let color = if state.status == GoalStatus::Active {
            Peach
        } else {
            Hint
        };
        Some(StatusItem::new(text, color, "/goal"))
    }

    pub(super) fn apply_goal_limits(&self, state: &mut SessionGoalState) {
        let settings = self.session.settings_manager().get_settings();
        if let Some(budget) = budget_config_from_settings(&settings) {
            state.tighten_budget(
                budget.max_turns,
                budget.max_wall_clock_ms,
                budget.max_cost_usd,
            );
        }
    }

    pub(super) fn capture_goal_baseline(&self, state: &mut SessionGoalState) {
        let cwd = Path::new(&self.cwd);
        let hashes = protected_hashes(state, cwd);
        let snapshot = goal_git_snapshot(cwd);
        state.last_git_state = snapshot.as_ref().map(goal_git_fingerprint);
        state.protected_baseline = Some(GoalProtectedBaseline {
            head: snapshot.as_ref().and_then(|snapshot| snapshot.head.clone()),
            changed: snapshot
                .map(|snapshot| snapshot.changed)
                .unwrap_or_default(),
            hashes,
        });
    }

    pub(super) fn show_goal_status(&mut self) {
        let state = self.session.goal_state();
        if !state.has_goal() {
            self.feed
                .note(false, "还没有长期目标。用 /goal <目标> 设定。");
            return;
        }
        let hint = match state.status {
            GoalStatus::Active => {
                if state
                    .requirements
                    .iter()
                    .any(|requirement| requirement.check.is_some())
                {
                    "下一步：本轮结束后 Kiana 会重跑检查验收并自动进入下一轮。"
                } else {
                    "下一步：本轮结束后 Kiana 会对照真实记录验收并自动进入下一轮。"
                }
            }
            GoalStatus::Paused | GoalStatus::AwaitingConfirmation => {
                "下一步：/goal resume 继续，/goal cancel 取消。"
            }
            GoalStatus::Completed => "目标已完成。",
            GoalStatus::Stopped => "目标已停止。用 /goal edit <新目标> 可重新设定。",
            GoalStatus::Cancelled => "目标已取消。用 /goal <新目标> 可重新设定。",
            GoalStatus::None => "",
        };
        self.feed
            .note(false, format!("{}\n{hint}", state.summary()));
    }

    /// 把目标剩余预算接进本轮 run：先记下原来的预算，目标结束或暂停后恢复。
    pub(super) fn arm_goal_budget(&mut self, state: &SessionGoalState) {
        if self.goal.budget_prev.is_none() {
            self.goal.budget_prev = Some(self.session.agent().budget());
        }
        let settings = self.session.settings_manager().get_settings();
        let config = merge_budget_config(
            budget_config_from_settings(&settings),
            Some(state.round_budget_config(goal_now())),
            None,
        );
        let handle = config.and_then(|config| {
            self.session
                .model()
                .map(|model| budget_handle(config, &model))
        });
        self.session.agent().set_budget(handle);
    }

    pub(super) fn restore_goal_budget(&mut self) {
        if let Some(previous) = self.goal.budget_prev.take() {
            self.session.agent().set_budget(previous);
        }
    }

    /// 发下一轮前的预算闸：时间/花费已用完就停，快到了就提示。
    pub(super) fn goal_budget_gate(&mut self, state: &SessionGoalState) -> bool {
        let now = goal_now();
        if let Some(reason) = state.budget_exhausted_before_round(now) {
            self.stop_goal(reason, "预算已用完，目标已停下。");
            return false;
        }
        if state.near_limit(now) {
            self.feed.note(
                false,
                format!(
                    "快到上限了：第 {}/{} 轮，花费 ${:.2}/${:.2}。",
                    state.round, state.max_rounds, state.spent_usd, state.max_cost_usd
                ),
            );
        }
        true
    }

    /// 这一轮失败是不是环境/认证问题；是就给出说清缺什么、怎么修的原因。
    pub(super) fn goal_environment_message(&self) -> Option<String> {
        let model = self.session.model();
        let provider = model.as_ref().map(|model| model.provider.clone());
        let configured = provider.as_ref().is_some_and(|provider| {
            self.session
                .model_runtime()
                .get_provider_auth_status(provider)
                .configured
        });
        environment_stop_message(
            provider.as_deref(),
            configured,
            self.goal.last_turn_error.as_deref(),
        )
        .or_else(|| {
            self.environment_source()
                .map(|source| format!("{source}。环境有问题，目标已停下。"))
        })
    }

    pub(super) fn goal_git_state(&self) -> Option<String> {
        goal_git_snapshot(Path::new(&self.cwd)).map(|snapshot| goal_git_fingerprint(&snapshot))
    }

    /// 重启后恢复目标状态：上次没跑完的 Active 一律降为 AwaitingConfirmation，
    /// 只提示，不自动发请求。
    pub(crate) fn restore_goal(&mut self) {
        if self.work {
            return;
        }
        let state = self.session.goal_state();
        if !state.has_goal() {
            return;
        }
        match state.status {
            GoalStatus::Active => {
                let mut state = state;
                state.status = GoalStatus::AwaitingConfirmation;
                match self.save_goal_state(state) {
                    Ok(saved) => self.feed.note(
                        false,
                        format!(
                            "上次的长期目标还在：{}\n第 {}/{} 轮 · 花费 ${:.2}\nEnter 或 /goal resume 继续；/goal cancel 取消。",
                            saved.objective, saved.round, saved.max_rounds, saved.spent_usd
                        ),
                    ),
                    Err(error) => {
                        self.goal.restore_failed = true;
                        self.feed.note(
                            true,
                            format!("{error}\n状态保存失败，可用 /goal resume 继续或 /goal cancel 取消。"),
                        );
                    }
                }
            }
            GoalStatus::AwaitingConfirmation => self.feed.note(
                false,
                format!(
                    "长期目标等待确认：{}\n第 {}/{} 轮 · 花费 ${:.2}\nEnter 或 /goal resume 继续；/goal cancel 取消。",
                    state.objective, state.round, state.max_rounds, state.spent_usd
                ),
            ),
            _ => {}
        }
    }
}
