//! 将 Personal PM 的任务意图归一化为可解释的短任务或项目治理路由。
//!
//! 普通 Work 和后台运行只标识归属与交付方式。已有 Project PM 决策时，先延续
//! 该项目的治理建议，再应用用户偏好与执行能力限制，避免短指令丢失项目上下文。

use kiana_config::settings::{WorkEngagementPolicy, WorkEngagementSettings};
use serde_json::{Value, json};

pub(super) const ROUTE_ENTRY: &str = "kiana.work.engagement_route";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EngagementDecision {
    /// The deterministic classifier result before the user's PM preference.
    recommended: EngagementMode,
    /// The effective route after applying the user preference.
    mode: EngagementMode,
    policy: WorkEngagementPolicy,
    project_pm_budget: u64,
    pub(super) worker: Option<&'static str>,
    reasons: Vec<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngagementMode {
    Agent,
    Direct,
    Project,
}

impl EngagementDecision {
    pub(super) fn is_project(&self) -> bool {
        self.mode == EngagementMode::Project
    }

    pub(super) fn project_budget(&self) -> u64 {
        self.project_pm_budget
    }

    /// The caller verified owner, Work UID and revision against a recorded
    /// decision. A short follow-up must not have to repeat the original brief.
    pub(super) fn with_project_history(mut self, known_project: bool) -> Self {
        if known_project && self.recommended != EngagementMode::Agent {
            self.reasons.push("existing_project");
            self.recommended = EngagementMode::Project;
            self.mode = self.recommended;
        }
        self
    }

    pub(super) fn with_preferences(mut self, settings: WorkEngagementSettings) -> Self {
        self.policy = settings.policy;
        self.project_pm_budget = settings.project_pm_budget;
        self.mode = if self.reasons.contains(&"sub_pm") {
            // An explicit package is already an authorization contract. The
            // general Personal PM preference cannot silently rewrite it.
            self.recommended
        } else {
            match settings.policy {
                WorkEngagementPolicy::Auto => self.recommended,
                WorkEngagementPolicy::Direct if self.recommended == EngagementMode::Project => {
                    self.reasons.push("user_policy_direct");
                    EngagementMode::Direct
                }
                WorkEngagementPolicy::Project if self.recommended == EngagementMode::Direct => {
                    self.reasons.push("user_policy_project");
                    EngagementMode::Project
                }
                _ => self.recommended,
            }
        };
        self
    }

    pub(super) fn constrain_for_request(mut self, resumable: bool, supported_worker: bool) -> Self {
        if self.mode == EngagementMode::Project
            && !self.reasons.contains(&"sub_pm")
            && (resumable || !supported_worker)
        {
            self.mode = EngagementMode::Direct;
            self.reasons.push("route_capability_constraint");
        }
        self
    }

    pub(super) fn details(&self, is_pm: bool) -> Value {
        json!({
            "recommendation": match self.recommended {
                EngagementMode::Agent => "agent_delegation",
                EngagementMode::Direct => "direct_worker",
                EngagementMode::Project => "project_governance",
            },
            "executionPath": if !is_pm {
                "agent_subagent"
            } else {
                "single_worker_work"
            },
            "effectiveRoute": match self.mode {
                EngagementMode::Agent => "agent_delegation",
                EngagementMode::Direct => "direct_worker",
                EngagementMode::Project => "project_governance",
            },
            "policy": match self.policy {
                WorkEngagementPolicy::Auto => "auto",
                WorkEngagementPolicy::Direct => "direct",
                WorkEngagementPolicy::Project => "project",
            },
            "projectPmBudget": self.project_pm_budget,
            "workerByHistory": self.worker,
            "reasons": self.reasons,
            "policyVersion": "engagement-v2",
        })
    }
}

/// 根据请求的治理信号做第一次路由。
pub(super) fn classify(
    description: &str,
    prompt: &str,
    acceptance_criteria: &[String],
    is_pm: bool,
    has_existing_work: bool,
    has_sub_pm: bool,
    run_in_background: bool,
) -> EngagementDecision {
    if !is_pm {
        return EngagementDecision {
            recommended: EngagementMode::Agent,
            mode: EngagementMode::Agent,
            policy: WorkEngagementPolicy::Auto,
            project_pm_budget: WorkEngagementSettings::default().project_pm_budget,
            worker: None,
            reasons: vec!["agent_mode"],
        };
    }

    let text = format!("{description}\n{prompt}").to_lowercase();
    let mut reasons = Vec::new();

    if has_existing_work {
        reasons.push("existing_work");
    }
    if has_sub_pm {
        reasons.push("sub_pm");
    }
    if run_in_background {
        reasons.push("background_run");
    }
    if acceptance_criteria.len() > 2 {
        reasons.push("multiple_acceptance_criteria");
    }
    if text.chars().count() > 1_000 {
        reasons.push("long_objective");
    }
    if contains_long_horizon_signal(&text) {
        reasons.push("long_horizon_signal");
    }

    // Existing Work supplies ownership and context. It does not, by itself,
    // justify inserting a Project PM layer into a short, self-contained task.
    // Background is a delivery mode. It does not imply a long-lived project
    // by itself, otherwise every queued one-file check would pay for a lead.
    let needs_governance = reasons
        .iter()
        .any(|reason| !matches!(*reason, "existing_work" | "background_run"));
    let mode = if needs_governance {
        EngagementMode::Project
    } else {
        EngagementMode::Direct
    };
    EngagementDecision {
        recommended: mode,
        mode,
        policy: WorkEngagementPolicy::Auto,
        project_pm_budget: WorkEngagementSettings::default().project_pm_budget,
        worker: None,
        reasons,
    }
}

fn contains_long_horizon_signal(text: &str) -> bool {
    // Match explicit governance language. A bare `project`/`team` token is
    // too noisy for ordinary coding prompts (and `steam` used to match
    // `team`), so English signals use word boundaries and Chinese signals
    // describe an operation or a duration.
    [
        "长期",
        "持续",
        "里程碑",
        "多阶段",
        "团队",
        "跨设备",
        "多台",
        "多代理",
        "并行",
        "定期",
        "维护",
        "项目管理",
        "项目治理",
        "项目计划",
        "项目交付",
        "项目维护",
        "管理项目",
        "整个项目",
        "继续项目",
        "阶段交付",
        "阶段计划",
        "发布流程",
        "迁移方案",
        "回滚方案",
        "公司化",
    ]
    .iter()
    .any(|signal| text.contains(signal))
        || [
            "workflow",
            "milestone",
            "multi-stage",
            "cross-device",
            "multi-agent",
            "long-running",
            "continuous",
            "project-management",
            "project governance",
            "project plan",
            "release process",
            "migration plan",
            "rollback plan",
        ]
        .iter()
        .any(|signal| contains_ascii_phrase(text, signal))
}

fn contains_ascii_phrase(text: &str, phrase: &str) -> bool {
    let Some(mut offset) = text.find(phrase) else {
        return false;
    };
    while let Some(index) = text[offset..].find(phrase) {
        let start = offset + index;
        let end = start + phrase.len();
        let boundary = |byte: Option<u8>| byte.is_none_or(|value| !value.is_ascii_alphanumeric());
        if boundary(
            start
                .checked_sub(1)
                .and_then(|i| text.as_bytes().get(i).copied()),
        ) && boundary(text.as_bytes().get(end).copied())
        {
            return true;
        }
        offset = end;
        if offset >= text.len() {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use kiana_config::settings::{WorkEngagementPolicy, WorkEngagementSettings};

    use super::{EngagementMode, classify};

    #[test]
    fn short_self_contained_request_is_direct() {
        let decision = classify(
            "修复一个测试",
            "运行 cargo test 并修复失败",
            &["测试通过".into()],
            true,
            false,
            false,
            false,
        );
        assert_eq!(decision.mode, EngagementMode::Direct);
        assert!(decision.reasons.is_empty());
    }

    #[test]
    fn long_horizon_upgrades_an_existing_background_work() {
        let decision = classify("继续项目", "完成发布前迁移", &[], true, true, false, true);
        assert_eq!(decision.mode, EngagementMode::Project);
        assert!(decision.reasons.contains(&"existing_work"));
        assert!(decision.reasons.contains(&"background_run"));
        assert!(decision.reasons.contains(&"long_horizon_signal"));
    }

    #[test]
    fn existing_work_alone_keeps_a_short_task_direct() {
        let decision = classify(
            "修复一个测试",
            "运行 cargo test 并修复失败",
            &["测试通过".into()],
            true,
            true,
            false,
            false,
        );
        assert_eq!(decision.mode, EngagementMode::Direct);
        assert_eq!(decision.reasons, vec!["existing_work"]);
    }

    #[test]
    fn many_acceptance_checks_require_governance() {
        let criteria = vec!["a".into(), "b".into(), "c".into()];
        let decision = classify("小任务", "完成", &criteria, true, false, false, false);
        assert_eq!(decision.mode, EngagementMode::Project);
        assert_eq!(decision.reasons, vec!["multiple_acceptance_criteria"]);
    }

    #[test]
    fn agent_mode_is_not_a_work_route() {
        let decision = classify(
            "发布项目",
            "长期维护跨设备流程",
            &[],
            false,
            false,
            true,
            true,
        );
        assert_eq!(decision.mode, EngagementMode::Agent);
        assert_eq!(decision.reasons, vec!["agent_mode"]);
    }

    #[test]
    fn details_separate_recommendation_from_actual_execution_path() {
        let decision = classify("发布流程", "执行迁移方案", &[], true, false, false, false);
        let details = decision.details(true);
        assert_eq!(details["recommendation"], "project_governance");
        assert_eq!(details["executionPath"], "single_worker_work");
        assert_eq!(details["policyVersion"], "engagement-v2");
    }

    #[test]
    fn user_policy_changes_effective_route_but_preserves_recommendation() {
        let project = classify("发布流程", "执行迁移方案", &[], true, false, false, false)
            .with_preferences(WorkEngagementSettings {
                policy: WorkEngagementPolicy::Direct,
                project_pm_budget: 24000,
            });
        assert_eq!(project.mode, EngagementMode::Direct);
        assert_eq!(project.project_budget(), 24000);
        let details = project.details(true);
        assert_eq!(details["recommendation"], "project_governance");
        assert_eq!(details["effectiveRoute"], "direct_worker");
        assert_eq!(details["policy"], "direct");

        let direct = classify(
            "修复一个测试",
            "运行 cargo test",
            &[],
            true,
            false,
            false,
            false,
        )
        .with_preferences(WorkEngagementSettings {
            policy: WorkEngagementPolicy::Project,
            project_pm_budget: 20000,
        });
        assert!(direct.is_project());
        assert_eq!(direct.details(true)["effectiveRoute"], "project_governance");
    }

    #[test]
    fn explicit_sub_pm_contract_is_not_rewritten_by_personal_policy() {
        let decision = classify("短任务", "检查一个文件", &[], true, false, true, false)
            .with_preferences(WorkEngagementSettings {
                policy: WorkEngagementPolicy::Direct,
                project_pm_budget: 24000,
            });
        assert_eq!(decision.mode, EngagementMode::Project);
        assert_eq!(decision.project_budget(), 24000);
    }

    #[test]
    fn ordinary_project_word_and_steam_do_not_upgrade_a_short_request() {
        for prompt in [
            "fix the project test",
            "inspect the steam adapter",
            "run the team fixture",
        ] {
            let decision = classify("small fix", prompt, &[], true, false, false, false);
            assert_eq!(decision.mode, EngagementMode::Direct, "{prompt}");
        }
    }

    #[test]
    fn explicit_project_management_language_upgrades() {
        let decision = classify(
            "project management",
            "prepare a multi-stage migration plan",
            &[],
            true,
            false,
            false,
            false,
        );
        assert_eq!(decision.mode, EngagementMode::Project);
    }
}
