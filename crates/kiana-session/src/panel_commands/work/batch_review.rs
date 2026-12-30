//! Explicit batch accounting and delivery decisions.

use super::WORK_COMMAND_USAGE;
use crate::workflow::batch::VerifiedBill;

pub(super) fn batch_review_command(
    store: &crate::workflow::batch::BatchStore,
    parts: &[&str],
) -> Result<String, String> {
    match parts {
        [
            "source-review",
            batch_id,
            index,
            receipt,
            "retry",
            "confirm",
        ] => {
            let index = index
                .parse()
                .map_err(|_| "项目编号必须是整数".to_string())?;
            store
                .retry_reviewed_source(batch_id, index, receipt)
                .map_err(|error| error.to_string())?;
            Ok("已记录来源确认；若仍有其他待核对项须先处理。不会自动派工，原结果和引用会在补跑前归档。".into())
        }
        [
            "settle",
            batch_id,
            index,
            attempt,
            agent_id,
            cost,
            tokens,
            source,
            "stopped",
            "confirm",
        ] => {
            let index = index
                .parse()
                .map_err(|_| "项目编号必须是整数".to_string())?;
            let attempt = attempt
                .parse()
                .map_err(|_| "尝试编号必须是整数".to_string())?;
            let cost = cost.parse().map_err(|_| "费用必须是数字".to_string())?;
            let tokens = tokens.parse().map_err(|_| "token 必须是整数".to_string())?;
            store
                .settle_accounting(
                    batch_id,
                    index,
                    attempt,
                    agent_id,
                    VerifiedBill {
                        cost_usd: cost,
                        tokens,
                        source,
                    },
                )
                .map_err(|error| error.to_string())?;
            Ok("已记录人工核账及工作已停止的确认；不会自动重跑。".into())
        }
        [
            "manual-review",
            batch_id,
            index,
            attempt,
            receipt,
            decision,
            "confirm",
        ] => {
            let index = index
                .parse()
                .map_err(|_| "项目编号必须是整数".to_string())?;
            let attempt = attempt
                .parse()
                .map_err(|_| "尝试编号必须是整数".to_string())?;
            store
                .review_manual_delivery(batch_id, index, attempt, receipt, decision)
                .map_err(|error| error.to_string())?;
            Ok("已记录决定；不会自动重跑。".into())
        }
        ["review", batch_id, index, receipt, decision, "confirm"] => {
            let index = index
                .parse()
                .map_err(|_| "项目编号必须是整数".to_string())?;
            store
                .review_delivery(batch_id, index, receipt, decision)
                .map_err(|error| error.to_string())?;
            Ok("已记录决定；不会自动重跑。".into())
        }
        _ => Err(WORK_COMMAND_USAGE.to_string()),
    }
}
