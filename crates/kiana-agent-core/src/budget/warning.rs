//! 将预算种类、实际用量和上限组合为模型提醒。比例按原始单位计算，显示时再换算百分比或时长。

use serde::{Deserialize, Serialize};

use super::BudgetKind;

/// 一次预算提醒。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetWarning {
    /// 预算种类。
    pub kind: BudgetKind,
    /// 已用比例（`used / limit`），例如 `0.73` 表示已用 73%。
    pub ratio: f64,
    /// 已用量。
    pub used: f64,
    /// 上限。
    pub limit: f64,
    /// 注入请求的提醒文本。
    pub message: String,
}

impl BudgetWarning {
    pub(super) fn new(kind: BudgetKind, ratio: f64, used: f64, limit: f64) -> Self {
        let remaining = limit - used;
        let (label, amounts) = match kind {
            BudgetKind::Turn | BudgetKind::Token => {
                let label = kind.as_str();
                let plural = if remaining == 1.0 { "" } else { "s" };
                (
                    label,
                    format!(
                        "{used:.0}/{limit:.0} {label}s, {remaining:.0} {label}{plural} remaining"
                    ),
                )
            }
            BudgetKind::Cost => (
                "cost",
                format!("${used:.4}/${limit:.4}, ${remaining:.4} remaining"),
            ),
            BudgetKind::WallClock => (
                "wall-clock",
                format!(
                    "{} / {}, {} remaining",
                    human_duration(used as u64),
                    human_duration(limit as u64),
                    human_duration(remaining as u64),
                ),
            ),
        };
        let guidance = if ratio >= 0.75 {
            "Budget is nearly exhausted. Skip further exploratory tool calls, finish essential \
             verification, and prepare your final answer."
        } else {
            "Focus on the current goal and avoid unnecessary tool calls or detours."
        };
        let percent = usage_percent(ratio);
        Self {
            kind,
            ratio,
            used,
            limit,
            message: format!("{label} budget {percent} used ({amounts}).\n{guidance}"),
        }
    }

    /// 构造提醒文本（agent loop 作为 system 消息追加）。
    pub fn reminder(&self) -> String {
        // Older serialized warnings stored the trigger threshold in `ratio`.
        let used_ratio = self.used / self.limit;
        let percent = if self.ratio == used_ratio {
            usage_percent(used_ratio)
        } else {
            format!("{:.0}%", used_ratio * 100.0)
        };
        format!(
            "<budget-warning kind=\"{}\" ratio=\"{percent}\">{}</budget-warning>",
            self.kind.as_str(),
            self.message
        )
    }
}

fn usage_percent(ratio: f64) -> String {
    // Display up to two decimals without rounding into a higher urgency or the cap.
    let rounded = (ratio * 10_000.0).round();
    let displayed = if ratio < 0.75 {
        rounded.min(7_499.0)
    } else if ratio < 1.0 {
        rounded.min(9_999.0)
    } else {
        rounded
    };
    let percent = format!("{:.2}", displayed / 100.0);
    format!("{}%", percent.trim_end_matches('0').trim_end_matches('.'))
}

fn human_duration(millis: u64) -> String {
    let minutes = millis / 60_000;
    let seconds = format!("{:.3}", (millis % 60_000) as f64 / 1_000.0);
    let seconds = seconds.trim_end_matches('0').trim_end_matches('.');
    if minutes == 0 {
        format!("{seconds}s")
    } else {
        format!("{minutes}m {seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use kiana_ai::types::UsageCost;

    use super::*;
    use crate::budget::{BudgetConfig, BudgetController};
    use kiana_ai::types::{Model, Usage};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn token_warning_reports_actual_usage_and_escalates() {
        let config = BudgetConfig::new().with_max_tokens(10_000);
        let mut controller = BudgetController::new(config, &Model::default());
        controller.record_usage(&Usage {
            total_tokens: 7_300,
            ..Usage::default()
        });
        let decision = controller.begin_turn();
        let [warning] = decision.warnings.as_slice() else {
            panic!("expected one token warning, got {decision:?}");
        };
        assert_eq!(warning.ratio, 0.73);
        assert!(warning.message.contains("73% used"));
        assert!(
            warning
                .message
                .contains("7300/10000 tokens, 2700 tokens remaining")
        );
        assert!(warning.message.contains("Focus on the current goal"));
        assert!(warning.reminder().contains("ratio=\"73%\""));

        controller.record_usage(&Usage {
            total_tokens: 900,
            ..Usage::default()
        });
        let decision = controller.begin_turn();
        let [warning] = decision.warnings.as_slice() else {
            panic!("expected one token warning, got {decision:?}");
        };
        assert_eq!(warning.ratio, 0.82);
        assert!(warning.message.contains("82% used"));
        assert!(warning.message.contains("1800 tokens remaining"));
        assert!(warning.message.contains("prepare your final answer"));
        assert!(warning.reminder().contains("ratio=\"82%\""));
        assert!(controller.begin_turn().warnings.is_empty());
    }

    #[test]
    fn warnings_report_remaining_turns_cost_and_wall_clock() {
        let config = BudgetConfig::new()
            .with_max_turns(2)
            .with_max_cost_usd(0.5)
            .with_max_wall_clock(Duration::from_secs(180));
        let started_at = Instant::now();
        let elapsed_ms = Arc::new(AtomicU64::new(0));
        let clock_ms = Arc::clone(&elapsed_ms);
        let mut controller = BudgetController::new_with_clock(
            config,
            &Model::default(),
            Arc::new(move || started_at + Duration::from_millis(clock_ms.load(Ordering::Relaxed))),
        );
        elapsed_ms.store(135_000, Ordering::Relaxed);
        controller.record_usage(&Usage {
            cost: UsageCost {
                total: 0.4,
                ..UsageCost::default()
            },
            ..Usage::default()
        });

        let decision = controller.begin_turn();
        let [turns, cost, time] = decision.warnings.as_slice() else {
            panic!("expected one warning per budget, got {decision:?}");
        };
        assert_eq!(turns.kind, BudgetKind::Turn);
        assert!(turns.message.contains("1/2 turns, 1 turn remaining"));
        assert_eq!(cost.kind, BudgetKind::Cost);
        assert!(cost.message.contains("$0.4000/$0.5000, $0.1000 remaining"));
        assert_eq!(time.kind, BudgetKind::WallClock);
        assert_eq!(time.ratio, 0.75);
        assert!(
            time.message
                .contains("75% used (2m 15s / 3m 0s, 45s remaining)")
        );
        assert!(time.reminder().contains("ratio=\"75%\""));
        assert!(time.message.contains("prepare your final answer"));
        assert!(controller.begin_turn().warnings.is_empty());
    }

    #[test]
    fn legacy_warning_renders_the_used_ratio() {
        let warning = BudgetWarning {
            kind: BudgetKind::Token,
            ratio: 0.5,
            used: 7300.0,
            limit: 10000.0,
            message: "token budget 73% used (7300/10000 tokens)".into(),
        };
        assert!(
            warning
                .reminder()
                .contains("ratio=\"73%\">token budget 73% used")
        );
    }

    #[test]
    fn warnings_keep_percentages_and_time_consistent_near_boundaries() {
        for (used, expected) in [(7_499.9, "74.99%"), (9_999.9, "99.99%")] {
            let warning = BudgetWarning::new(BudgetKind::Cost, used / 10_000.0, used, 10_000.0);
            assert!(
                warning
                    .reminder()
                    .contains(&format!("ratio=\"{expected}\""))
            );
            assert!(warning.message.contains(&format!("{expected} used")));
        }

        let warning = BudgetWarning::new(BudgetKind::WallClock, 999.0 / 1_300.0, 999.0, 1_300.0);
        assert!(warning.message.contains("0.999s / 1.3s, 0.301s remaining"));
    }
}
