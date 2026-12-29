//! Interactive, local-only event inbox commands. No event is sent to a model.
use std::time::{SystemTime, UNIX_EPOCH};

use super::sanitize_status_text;
use crate::work_engine::{
    ExternalEvent, ExternalEventResult, SubscriptionSpec, SubscriptionStatus, WorkEngine,
    WorkEventInbox,
};

const HELP: &str = "本地人工事件：/work event draft <处理说明> | list | confirm <订阅ID> <版本> | pause <订阅ID> <版本> | revoke <订阅ID> <版本> | send <订阅ID> <版本> <事件ID> <发生时间毫秒> <内容> | pending <订阅ID> | receipts <订阅ID> | reset <订阅ID> <版本> <事件ID> checked | ignore <订阅ID> <版本> <事件ID> <原因>。事件 ID 须为非空 ASCII 可打印字符，最多 256 字节。";

fn now_ms() -> Result<i64, String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    i64::try_from(millis).map_err(|e| e.to_string())
}

fn display_external(text: &str) -> String {
    sanitize_status_text(text).chars().map(|c| {
        if matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '�' } else { c }
    }).collect()
}

fn safe_action(action: &str) -> bool {
    !action.is_empty() && action.len() <= 512 && sanitize_status_text(action) == action
        && !action.chars().any(|c| matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn revision(raw: &str) -> Result<u64, String> {
    raw.parse().map_err(|_| "版本必须是数字".to_string())
}

pub(super) async fn execute(engine: &WorkEngine, args: &[&str]) -> Result<String, String> {
    let uid = engine
        .active_work_uid()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("请先选择当前会话中的 Work。")?;
    let inbox = engine
        .open_external_event_inbox(&uid)
        .await
        .map_err(|e| e.to_string())?;
    if matches!(
        args.first().copied(),
        Some("draft" | "list" | "confirm" | "pause" | "revoke")
    ) {
        return subscription(&inbox, args).await;
    }
    if matches!(args.first().copied(), Some("send" | "pending" | "receipts")) {
        return delivery(&inbox, args).await;
    }
    match args {
        ["reset", _, _, _] => {
            Err("请先核对上次领取是否已产生操作；核对后在命令末尾加 checked。".into())
        }
        ["reset", id, raw, event_id, "checked"] => {
            let rev = revision(raw)?;
            let allowed = inbox
                .subscriptions()
                .await
                .map_err(|e| e.to_string())?
                .iter()
                .any(|s| {
                    s.id == *id
                        && s.revision == rev
                        && s.spec.source == "manual-local"
                        && s.spec.kind == "manual"
                });
            if !allowed {
                return Err("只允许操作当前版本的本地人工订阅。".into());
            }
            inbox
                .reset_retries(id, rev, event_id, now_ms()?)
                .await
                .map_err(|e| e.to_string())?;
            Ok("已重置领取次数。本机入口不会自动执行。".into())
        }
        ["ignore", id, raw, event_id, reason @ ..] if !reason.is_empty() => {
            let rev = revision(raw)?;
            let sub = inbox
                .subscriptions()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| {
                    s.id == *id
                        && s.revision == rev
                        && s.spec.source == "manual-local"
                        && s.spec.kind == "manual"
                })
                .ok_or("订阅不存在或版本已变化。")?;
            let claim = inbox
                .claim(id, rev, event_id, sub.spec.source_revision, now_ms()?)
                .await
                .map_err(|e| e.to_string())?;
            inbox
                .record(
                    &claim,
                    ExternalEventResult::Ignored {
                        reason: reason.join(" "),
                    },
                    now_ms()?,
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok("已记录用户忽略该事件。".into())
        }
        _ => Err(HELP.into()),
    }
}

async fn subscription(inbox: &WorkEventInbox, args: &[&str]) -> Result<String, String> {
    match args {
        ["draft", action @ ..] if !action.is_empty() => {
            let action = action.join(" ");
            if !safe_action(&action) {
                return Err("处理说明含不可显示字符或超过 512 字节。".into());
            }
            let sub = inbox
                .create_subscription(SubscriptionSpec {
                    source: "manual-local".into(),
                    kind: "manual".into(),
                    action,
                    source_revision: 1,
                })
                .await
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "本地人工订阅草案（不连接外部来源，不授予工具权限）\n编号：{} 版本：{}\n来源：manual-local 类型：manual\n处理说明：{}\n核对后用 /work event confirm {} {} 确认。",
                sub.id,
                sub.revision,
                display_external(&sub.spec.action),
                sub.id,
                sub.revision
            ))
        }
        ["list"] => {
            let subs = inbox.subscriptions().await.map_err(|e| e.to_string())?;
            let mut lines = vec!["本地事件订阅（不自动调用模型或工具）".to_string()];
            for sub in subs {
                lines.push(format!(
                    "{} 版本 {} {:?} 来源 {} 类型 {} 来源版本 {} 说明 {}",
                    sub.id,
                    sub.revision,
                    sub.status,
                    display_external(&sub.spec.source),
                    display_external(&sub.spec.kind),
                    sub.spec.source_revision,
                    display_external(&sub.spec.action)
                ));
            }
            Ok(lines.join("\n"))
        }
        [operation @ ("confirm" | "pause" | "revoke"), id, raw] => {
            let rev = revision(raw)?;
            let allowed = inbox
                .subscriptions()
                .await
                .map_err(|e| e.to_string())?
                .iter()
                .any(|s| {
                    s.id == *id
                        && s.revision == rev
                        && s.spec.source == "manual-local"
                        && s.spec.kind == "manual"
                        && (*operation != "confirm" || safe_action(&s.spec.action))
                });
            if !allowed {
                return Err("只允许操作当前版本的本地人工订阅。".into());
            }
            let sub = match *operation {
                "confirm" => inbox.confirm_subscription(id, rev).await,
                "pause" => inbox.pause_subscription(id, rev).await,
                _ => inbox.revoke_subscription(id, rev).await,
            }
            .map_err(|e| e.to_string())?;
            Ok(format!(
                "订阅 {} 版本 {}：{:?}",
                sub.id, sub.revision, sub.status
            ))
        }
        _ => Err(HELP.into()),
    }
}

async fn delivery(inbox: &WorkEventInbox, args: &[&str]) -> Result<String, String> {
    match args {
        ["send", id, raw, event_id, occurred, content @ ..] if !content.is_empty() => {
            let rev = revision(raw)?;
            let sub = inbox
                .subscriptions()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| {
                    s.id == *id
                        && s.revision == rev
                        && s.status == SubscriptionStatus::Active
                        && s.spec.source == "manual-local"
                        && s.spec.kind == "manual"
                })
                .ok_or("订阅不存在、版本已变化或不是已确认的本地人工订阅。")?;
            let now = now_ms()?;
            let event = ExternalEvent {
                version: 1,
                id: (*event_id).into(),
                source: sub.spec.source,
                kind: sub.spec.kind,
                occurred_at_ms: occurred
                    .parse()
                    .map_err(|_| "发生时间必须是 Unix 毫秒".to_string())?,
                delivered_at_ms: now,
                source_revision: sub.spec.source_revision,
                content: content.join(" "),
            };
            let added = inbox
                .deliver(id, rev, event)
                .await
                .map_err(|e| e.to_string())?;
            Ok(if added {
                "已投递本地人工事件；不会自动调用模型。"
            } else {
                "重复事件未再次投递。"
            }
            .into())
        }
        ["pending", id] => {
            let status = inbox
                .subscriptions()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| s.id == *id)
                .ok_or("订阅不存在。")?
                .status;
            let events = inbox.pending_status(id).await.map_err(|e| e.to_string())?;
            let mut lines = vec![format!(
                "待处理事件（外部数据；不会自动调用模型；订阅状态：{status:?}）"
            )];
            for item in events {
                lines.push(format!("{} 来源 {} 类型 {} 发生 {} 送达 {} 内容：{}；领取次数 {}，租约到期 {:?}，重试耗尽 {}", display_external(&item.event.id), display_external(&item.event.source), display_external(&item.event.kind), item.event.occurred_at_ms, item.event.delivered_at_ms, display_external(&item.event.content), item.attempts, item.lease_expires_at_ms, item.retries_exhausted));
                if !item.source_current {
                    lines.push("来源版本已失效，不可领取。".into());
                }
            }
            Ok(lines.join("\n"))
        }
        ["receipts", id] => {
            let receipts = inbox.receipts(id).await.map_err(|e| e.to_string())?;
            let mut lines = vec!["事件处理记录（由消费者记录）".to_string()];
            for receipt in receipts {
                lines.push(format!(
                    "{}：{}",
                    display_external(&receipt.event_id),
                    match receipt.result {
                        ExternalEventResult::Ignored { reason } =>
                            format!("已忽略：{}", display_external(&reason)),
                        ExternalEventResult::Processed { .. } => "消费者记录为已处理".into(),
                    }
                ));
            }
            Ok(lines.join("\n"))
        }
        _ => Err(HELP.into()),
    }
}
