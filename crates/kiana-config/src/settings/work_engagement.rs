//! Personal PM 派工偏好。设置只控制治理倾向和规划预算，不能改变权限、验收或工作区边界。

use serde_json::Value;

use super::diagnostics::SettingsDiagnostic;
use super::shell::warning;
use super::strict::FieldSchema;

const DEFAULT_PROJECT_PM_BUDGET: u64 = 16_000;
const MIN_PROJECT_PM_BUDGET: u64 = 4_000;
const MAX_PROJECT_PM_BUDGET: u64 = 64_000;

pub(super) fn work_engagement_schema() -> FieldSchema {
    FieldSchema::object([
        (
            "policy",
            FieldSchema::enum_of(&["auto", "direct", "project"]),
        ),
        (
            "projectPmBudget",
            FieldSchema::unsigned_integer(MIN_PROJECT_PM_BUDGET, MAX_PROJECT_PM_BUDGET),
        ),
    ])
}

/// Personal PM 的路由偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkEngagementPolicy {
    /// 由确定性信号自动选择。
    Auto,
    /// 尽量跳过 Project PM。
    Direct,
    /// 对 Work 派工优先经过 Project PM。
    Project,
}

impl WorkEngagementPolicy {
    /// 与设置文件及派工事件中的值一致。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Direct => "direct",
            Self::Project => "project",
        }
    }
}

/// 从用户层读取的派工设置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkEngagementSettings {
    /// 用于普通 Work 委派的路由偏好，显式指定的 Sub-PM 工作包单独处理。
    pub policy: WorkEngagementPolicy,
    /// 每次 Project PM 规划和它派出的 Worker 共享的 token 预算。
    pub project_pm_budget: u64,
}

impl Default for WorkEngagementSettings {
    fn default() -> Self {
        Self {
            policy: WorkEngagementPolicy::Auto,
            project_pm_budget: DEFAULT_PROJECT_PM_BUDGET,
        }
    }
}

pub(crate) fn parse_work_engagement_settings(
    raw: Option<&Value>,
) -> (WorkEngagementSettings, Vec<SettingsDiagnostic>) {
    let mut settings = WorkEngagementSettings::default();
    let Some(raw) = raw else {
        return (settings, Vec::new());
    };
    let Some(object) = raw.as_object() else {
        return (settings, vec![warning("workEngagement must be an object")]);
    };
    let mut diagnostics = Vec::new();
    for (key, value) in object {
        match key.as_str() {
            "policy" => match value.as_str() {
                Some("auto") => settings.policy = WorkEngagementPolicy::Auto,
                Some("direct") => settings.policy = WorkEngagementPolicy::Direct,
                Some("project") => settings.policy = WorkEngagementPolicy::Project,
                _ => diagnostics.push(warning(
                    "workEngagement.policy must be one of auto, direct or project",
                )),
            },
            "projectPmBudget" => match super::shell::nonnegative_integer(value) {
                Some(value) if (MIN_PROJECT_PM_BUDGET..=MAX_PROJECT_PM_BUDGET).contains(&value) => {
                    settings.project_pm_budget = value
                }
                _ => diagnostics.push(warning(format!(
                    "workEngagement.projectPmBudget must be an integer between {MIN_PROJECT_PM_BUDGET} and {MAX_PROJECT_PM_BUDGET}"
                ))),
            },
            _ => diagnostics.push(warning(format!(
                "workEngagement.{key} is not a recognized setting"
            ))),
        }
    }
    (settings, diagnostics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_route_policy_and_budget() {
        let (settings, diagnostics) = parse_work_engagement_settings(Some(
            &serde_json::json!({"policy":"project","projectPmBudget":32000}),
        ));
        assert_eq!(settings.policy, WorkEngagementPolicy::Project);
        assert_eq!(settings.project_pm_budget, 32000);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn invalid_values_fall_back_without_changing_the_contract() {
        let (settings, diagnostics) = parse_work_engagement_settings(Some(
            &serde_json::json!({"policy":"unsafe","projectPmBudget":1,"extra":true}),
        ));
        assert_eq!(settings, WorkEngagementSettings::default());
        assert_eq!(diagnostics.len(), 3);
    }
}
