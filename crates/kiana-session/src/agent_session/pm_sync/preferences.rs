//! Transfer only two presentation choices. Receiving a snapshot has no effect
//! until the user applies the exact reviewed content to a known local revision.

use super::{Account, AgentSession, selector};
use crate::personal_home::{self, MAX_INBOX, ReportStyle};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PREFIX: &str = "KIANA-DESK-PROFILE/1 ";
const USAGE: &str = "用法 :work profile share | shared | apply <编号> <本机偏好版本>";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Choices {
    nonce: Uuid,
    report: ReportStyle,
    inbox: u8,
}

impl Choices {
    fn read(text: &str) -> Option<Self> {
        let value: Self = serde_json::from_str(text.strip_prefix(PREFIX)?).ok()?;
        (!value.nonce.is_nil() && (1..=MAX_INBOX).contains(&value.inbox)).then_some(value)
    }
}

impl AgentSession {
    pub(crate) async fn desk_preferences(&self, args: &[&str]) -> Result<String, String> {
        if !self.on_pm_home() || self.is_streaming() || self.is_compacting() {
            return Err("请在空闲的个人工作台首页操作。".into());
        }
        let session = self.session_id();
        let root = self
            .core
            .with_session(personal_home::portfolio::desk_root)
            .ok_or("请使用 kiana work desk。")?;
        let profile = personal_home::load(&root)
            .map_err(|e| e.to_string())?
            .ok_or("没有本机档案。")?;
        let local = profile.preferences;
        let account =
            Account::load(&self.core).map_err(|state| format!("工作台同步不可用 · {state:?}"))?;
        if !account.desk {
            return Err("工作台频道未启用。".into());
        }
        let apply = match args {
            ["share"] => {
                let choices = Choices {
                    nonce: Uuid::new_v4(),
                    report: local.report,
                    inbox: local.inbox,
                };
                let body = serde_json::to_value(choices).map_err(|_| "无法编码偏好。")?;
                let text = format!("{PREFIX}{}", kiana_json::stringify_native(&body));
                account
                    .send_envelope(&text)
                    .await
                    .map_err(|state| format!("未确认发送 · {state:?}"))?;
                return Ok(format!("已分享汇报风格和首页条数 · {}", selector(&text)));
            }
            ["shared"] => None,
            ["apply", id, revision] => Some((*id, revision.parse::<u64>().map_err(|_| USAGE)?)),
            _ => return Err(USAGE.into()),
        };
        let entries = account
            .read_channel()
            .await
            .map_err(|state| format!("无法读取工作台频道 · {state:?}"))?;
        if self.session_id() != session
            || self.is_streaming()
            || self.is_compacting()
            || !account.still_authorized(&self.core)
        {
            return Err("会话或同步设置已改变，请重新核对。".into());
        }
        let mut lines = vec![format!(
            "本机偏好版本 {} · {} · 首页 {} 项",
            local.revision,
            local.report.as_str(),
            local.inbox
        )];
        for entry in entries.iter().rev().filter(|entry| !entry.local) {
            let Some(choices) = Choices::read(&entry.text) else {
                continue;
            };
            let id = selector(&entry.text);
            if let Some((expected, revision)) = apply {
                if id == expected {
                    return personal_home::apply_shared(
                        &root,
                        &profile.profile_id,
                        revision,
                        choices.report,
                        choices.inbox,
                    )
                    .map(|profile| profile.display())
                    .map_err(|e| e.to_string());
                }
            } else {
                lines.push(format!(
                    "{} · {} · 首页 {} 项\n  :work profile apply {id} {}",
                    entry.device,
                    choices.report.as_str(),
                    choices.inbox,
                    local.revision
                ));
            }
        }
        if apply.is_some() {
            return Err("未找到这份偏好，请用 :work profile shared 重新核对。".into());
        }
        if lines.len() == 1 {
            lines.push("最近没有其他设备分享的偏好。".into());
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_typed_choices_can_be_transferred() {
        let envelope = |report: &str, inbox: u8, extra: &str| {
            format!(
                r#"{PREFIX}{{"nonce":"{}","report":"{report}","inbox":{inbox}{extra}}}"#,
                Uuid::new_v4()
            )
        };
        assert!(Choices::read(&envelope("brief", 24, "")).is_some());
        assert!(Choices::read(&envelope("brief", 0, "")).is_none());
        assert!(Choices::read(&envelope("detailed", 25, "")).is_none());
        assert!(Choices::read(&envelope("execute", 1, "")).is_none());
        assert!(Choices::read(&envelope("balanced", 1, r#","facts":"hidden""#)).is_none());
    }
}
