//! 后台收尾策略的无模型命令入口。

use super::*;

pub(super) async fn execute_closeout(session: &AgentSession, args: &str) -> Result<String, String> {
    use crate::background::{CloseoutChoice, CloseoutPolicy, CloseoutScope};
    let manager = session
        .background_task_manager()
        .ok_or("Background tasks are not enabled for this session.")?;
    let session_id = session.session_id();
    let parts: Vec<_> = args.split_whitespace().collect();
    let summary = match parts.as_slice() {
        ["closeout"] => {
            manager
                .closeout_summary(CloseoutScope::Session {
                    parent_session_id: session_id,
                })
                .await
        }
        ["closeout", "finish"] => {
            manager
                .apply_closeout(
                    &session_id,
                    CloseoutChoice::new(CloseoutPolicy::FinishStarted),
                )
                .await
        }
        ["closeout", "finish", task_id] => {
            manager.finish_task_calls(&session_id, task_id).map_err(|e| e.to_string())?;
            return Ok("仅完成已发出的请求。外部命令仍可能产生费用。".into());
        }
        ["closeout", "stop"] => {
            manager
                .apply_closeout(&session_id, CloseoutChoice::new(CloseoutPolicy::Stop))
                .await
        }
        ["closeout", "continue", minutes] => {
            let expires = expiry(minutes)?;
            manager
                .apply_closeout(
                    &session_id,
                    CloseoutChoice::new(CloseoutPolicy::Continue).with_expires_at_ms(expires),
                )
                .await
        }
        ["closeout", "continue", minutes, task_id] => {
            let expires = expiry(minutes)?;
            manager.continue_task(&session_id, task_id, expires).map_err(|e| e.to_string())?;
            return Ok(format!("任务 {} 的受管请求许可持续到 {} ms；剩余额度未知。外部进程内部调用仍不可约束。", sanitize_status_text(task_id), expires));
        }
        ["closeout", "cancel", task_id] => {
            let records = manager.list(&session_id).await.map_err(|e| e.to_string())?;
            if !records.iter().any(|record| record.task_id == *task_id) {
                return Err("未找到本会话的后台任务。".into());
            }
            let cancelled = manager.cancel(task_id).await.map_err(|e| e.to_string())?;
            return Ok(if cancelled {
                "已请求停止任务。"
            } else {
                "任务已结束。"
            }
            .to_string());
        }
        _ => {
            return Err(
                "用法：/tasks closeout [finish [任务ID] | continue <分钟> [任务ID] | stop | cancel <任务ID>]".into(),
            );
        }
    }
    .map_err(|e| e.to_string())?;
    Ok(sanitize_closeout_notice(&summary.notice))
}

fn expiry(minutes: &str) -> Result<u64, String> {
    let minutes: u64 = minutes.parse().map_err(|_| "请输入正整数分钟。")?;
    let duration = minutes
        .checked_mul(60_000)
        .filter(|n| *n > 0)
        .ok_or("请输入有效的正整数分钟。")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    u64::try_from(now)
        .ok()
        .and_then(|now| now.checked_add(duration))
        .ok_or_else(|| "截止时间超出范围。".to_string())
}

pub(crate) fn sanitize_closeout_notice(notice: &str) -> String {
    notice
        .lines()
        .map(sanitize_status_text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_requires_a_bounded_positive_duration() {
        assert!(expiry("0").is_err());
        assert!(expiry("-1").is_err());
        assert!(expiry("18446744073709551615").is_err());
        assert!(expiry("1").is_ok());
    }
}
