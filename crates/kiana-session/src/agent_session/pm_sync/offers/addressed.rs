//! An explicitly addressed desk turn can prepare one cross-device offer.
//! The model never picks the device, receives channel credentials or posts.
//! Even an invalid address reserves the turn, avoiding a same-name local job.

use super::*;
use crate::agent_session::Core;

#[derive(Clone)]
pub(in crate::agent_session) struct DeviceTarget {
    device: String,
    project: String,
    profile: [u8; 32],
    nonce: Uuid,
}

// Only the start of a manual message counts. A URL, a file path in the
// objective, or a mention pulled from history cannot address a device.
fn address(query: &str) -> Option<(&str, &str)> {
    let raw = query.trim_start();
    let text = raw.strip_prefix('请').unwrap_or(raw).trim_start();
    let rest = text
        .strip_prefix("派给")
        .or_else(|| text.strip_prefix("交给"))
        .or_else(|| text.strip_prefix("委托"))
        .or_else(|| text.strip_prefix("delegate "))?;
    let head = rest
        .trim_start()
        .split(|ch: char| ch.is_whitespace() || "，。；：、！？,:;!?".contains(ch))
        .next()?;
    head.split_once('/')
}

pub(in crate::agent_session) struct ReviewedPost {
    account: Account,
    wire: String,
}

impl ReviewedPost {
    pub(in crate::agent_session) async fn publish(self) -> Result<String, String> {
        let id = selector(&self.wire);
        self.account
            .send_envelope(&self.wire)
            .await
            .map_err(|_| format!("未确认发送 {id}。请核对跨设备提议记录，避免重复发送。"))?;
        Ok(id)
    }
}

impl DeviceTarget {
    pub(in crate::agent_session) fn select(core: &Core, query: &str) -> Option<Result<Self, ()>> {
        let (device, project) = address(query)?;
        let Ok(account) = Account::load(core) else {
            return Some(Err(()));
        };
        if !account.desk
            || !transport::device_id(device)
            || device == account.device
            || !portfolio::valid_alias(project)
        {
            return Some(Err(()));
        }
        Some(Ok(Self {
            device: device.to_owned(),
            project: project.to_owned(),
            profile: account.profile,
            nonce: Uuid::new_v4(),
        }))
    }

    pub(in crate::agent_session) fn device(&self) -> &str {
        &self.device
    }

    pub(in crate::agent_session) fn attachment(&self) -> String {
        // ASCII allow-lists on both fields. The account, local portfolio
        // and any previous messages are deliberately absent from this turn.
        format!(
            "<pm-portfolio selected=\"{}\" device=\"{}\" mode=\"remote_draft\">The user explicitly addressed this device and project. Use dispatch_project with this exact project alias and no after to prepare one proposal for user review. Nothing can be posted or executed by a tool. No local project or old context applies.</pm-portfolio>",
            self.project, self.device
        )
    }

    pub(in crate::agent_session) fn prepare(
        &self,
        core: &Core,
        project: &str,
        objective: &str,
        checks: &[String],
    ) -> Result<ReviewedPost, String> {
        if project != self.project {
            return Err("Use the exact project named in the user's device address.".into());
        }
        let account = Account::load(core)
            .ok()
            .filter(|a| a.desk && a.profile == self.profile && a.device != self.device)
            .ok_or("账号频道已更改，请重新核对设备。")?;
        let offer = Offer {
            nonce: self.nonce,
            target: self.device.clone(),
            project: self.project.clone(),
            objective: objective.to_owned(),
            checks: checks.to_vec(),
        };
        offer.validate()?;
        let wire = offer.wire()?;
        if !account.can_send_envelope(&wire) {
            return Err("提议含敏感字段或内容过长，请修改后再核对。".into());
        }
        Ok(ReviewedPost { account, wire })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_leading_device_address_selects_a_remote_turn() {
        for input in [
            "派给 studio/gallery 检查文档",
            " 请派给studio/gallery，检查文档",
            "delegate studio/gallery verify",
        ] {
            assert_eq!(address(input), Some(("studio", "gallery")));
        }
        for input in [
            "派给 gallery 检查 src/file",
            "看看 studio/gallery",
            "re: delegate studio/gallery",
            "继续",
        ] {
            assert_eq!(address(input), None);
        }
        // A malformed target must stay out of local dispatch as well.
        for input in [
            "派给 /gallery 工作",
            "派给 studio/ 工作",
            "派给 studio/a/b 工作",
        ] {
            let (device, project) = address(input).unwrap();
            assert!(!transport::device_id(device) || !portfolio::valid_alias(project));
        }
    }
}
