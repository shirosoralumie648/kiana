//! User-mediated delivery across devices using the existing account timeline.
//! An offer is untrusted data, never a lease, receipt, tool call or approval.
//! Only local review can enqueue it. Execution requires a separate local take.

use super::{Account, AgentSession, selector, transport};
use crate::personal_home::portfolio;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod addressed;
pub(in crate::agent_session) use addressed::DeviceTarget;
mod inbox;
pub use inbox::DeviceInbox;
mod outbox;
pub(super) const PREFIX: &str = "KIANA-DESK-OFFER/1 ";
const USAGE: &str =
    "用法 :work offer <目标设备> <项目别名> <目标> --accept <验收条件> [--accept ...]";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    nonce: Uuid,
    target: String,
    project: String,
    objective: String,
    checks: Vec<String>,
}

impl Offer {
    fn validate(&self) -> Result<(), String> {
        if !transport::device_id(&self.target)
            || !portfolio::valid_alias(&self.project)
            || self.nonce.is_nil()
            || std::iter::once(&self.objective)
                .chain(&self.checks)
                .any(|s| s.chars().any(char::is_control))
        {
            return Err(USAGE.into());
        }
        portfolio::validate_brief(&self.objective, &self.checks)
    }

    fn parse(target: &str, project: &str, fields: &[&str]) -> Result<Self, String> {
        let mut parts = fields.split(|part| *part == "--accept");
        let objective = parts.next().unwrap_or_default().join(" ");
        let offer = Self {
            nonce: Uuid::new_v4(),
            target: target.into(),
            project: project.into(),
            objective,
            checks: parts.map(|p| p.join(" ")).collect(),
        };
        offer.validate()?;
        Ok(offer)
    }

    fn wire(&self) -> Result<String, String> {
        let value = serde_json::to_value(self).map_err(|_| "无法编码跨设备请求。")?;
        Ok(format!("{PREFIX}{}", kiana_json::stringify_native(&value)))
    }
}

impl AgentSession {
    pub(crate) async fn desk_transfer(&self, args: &[&str]) -> Result<String, String> {
        if !self.on_pm_home() || self.is_streaming() || self.is_compacting() {
            return Err("请在空闲的个人工作台首页操作。".into());
        }
        let root = self
            .core
            .with_session(portfolio::desk_root)
            .ok_or("请使用 kiana work desk。")?;
        let session = self.session_id();
        let account =
            Account::load(&self.core).map_err(|state| format!("工作台同步不可用 · {state:?}"))?;
        if !account.desk {
            return Err("工作台频道未启用。".into());
        }
        match args {
            ["offer", target, project, fields @ ..] => {
                if *target == account.device {
                    return Err("本机项目请使用 kiana work dispatch。".into());
                }
                let wire = Offer::parse(target, project, fields)?.wire()?;
                account.send_envelope(&wire).await.map_err(|state| {
                    format!("未确认发送 · {state:?}。请核对频道，避免重复派发。")
                })?;
                return Ok(format!(
                    "频道已收到 {} · 等待 {target} 在本机核对。",
                    selector(&wire)
                ));
            }
            ["share-result", id] => {
                let summary = portfolio::OfferBook::load(&root)?
                    .status(id)
                    .ok_or("没有这份本地派工。")?;
                let text = format!(
                    "{}{}",
                    outbox::STATUS_PREFIX,
                    kiana_json::stringify_native(&summary)
                );
                account
                    .share_note(&text)
                    .await
                    .map_err(|state| format!("未确认分享 · {state:?}"))?;
                return Ok("已分享状态摘要。验收记录留在本机。".into());
            }
            ["incoming"] | ["receive", _] => {}
            _ => return Err(USAGE.into()),
        }
        let entries = account
            .read_channel()
            .await
            .map_err(|state| format!("无法读取工作台频道 · {state:?}"))?;
        if self.session_id() != session || !account.still_authorized(&self.core) {
            return Err("会话或同步设置已改变，请重新核对。".into());
        }
        let mut lines = Vec::new();
        for entry in entries.into_iter().rev().filter(|entry| !entry.local) {
            let Some(raw) = entry.text.strip_prefix(PREFIX) else {
                continue;
            };
            let Ok(offer) = serde_json::from_str::<Offer>(raw) else {
                continue;
            };
            if offer.target != account.device || offer.validate().is_err() {
                continue;
            }
            let id = selector(&entry.text);
            if let ["receive", expected] = args {
                if *expected == id {
                    portfolio::queue(
                        &root,
                        &offer.project,
                        &offer.objective,
                        offer.checks,
                        Some(&id),
                        Vec::new(),
                        None,
                    )?;
                    return Ok(format!(
                        "{id} · 已加入本机待接单队列。请先检查 kiana work portfolio。"
                    ));
                }
            } else {
                lines.push(format!(
                    "{id} · {} → {} · {}",
                    entry.device, offer.project, offer.objective
                ));
                for check in offer.checks {
                    lines.push(format!("  验收条件  {check}"));
                }
            }
        }
        if args.len() == 2 {
            return Err("最近的频道记录中没有发给本设备的对应请求。".into());
        }
        if lines.is_empty() {
            return Ok("最近没有发给本设备的请求。".into());
        }
        Ok(lines.join("\n"))
    }
}
