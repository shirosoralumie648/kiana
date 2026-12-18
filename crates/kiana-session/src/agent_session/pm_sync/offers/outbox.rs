//! Read outgoing requests together with explicitly shared target updates.
//! The account timeline contains self-reports. Never import them as local
//! receipts, grant authority, or let them unblock a dependent Work.
use super::*;
use crate::acceptance::AcceptanceStatus;
use crate::agent_session::pm_sync::PmTimelineEntry;

mod progress;

pub(super) const STATUS_PREFIX: &str = "Remote status only · ";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    handoff: String,
    project: String,
    state: String,
    phase: Option<u64>,
    evidence: Option<u64>,
    revision: Option<u64>,
    checks: Option<AcceptanceStatus>,
    #[serde(default)]
    outdated: bool,
}

impl Status {
    fn matches(&self, id: &str, project: &str) -> bool {
        self.handoff == id
            && self.project == project
            && matches!(
                self.state.as_str(),
                "queued" | "running" | "accepted" | "needs_review" | "cancelled" | "failed"
            )
    }

    fn render(&self) -> String {
        let mut parts = vec![if self.outdated {
            format!("已过期（原状态 {}）", self.state)
        } else {
            self.state.clone()
        }];
        if let Some(phase) = self.phase {
            parts.push(format!("阶段 {phase}"));
        }
        if let Some(revision) = self.revision {
            parts.push(format!("账本 v{revision}"));
        }
        if let Some(checks) = self.checks {
            parts.push(format!("检查 {}", checks.as_str()));
        }
        if let Some(count) = self.evidence {
            parts.push(format!("{count} 条证据"));
        }
        parts.join(" · ")
    }
}

struct Outgoing {
    id: String,
    offer: Offer,
    update: Option<(u64, Status)>,
}

// All consumers agree on the original sender, destination and newest
// matching update. The model projection below never includes the objective.
fn outgoing(entries: &[(String, PmTimelineEntry)]) -> Vec<Outgoing> {
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, sent) in entries.iter().rev().filter(|(_, event)| event.local) {
        let Some(payload) = sent.text.strip_prefix(PREFIX) else {
            continue;
        };
        let Ok(offer) = serde_json::from_str::<Offer>(payload) else {
            continue;
        };
        let id = selector(&sent.text);
        if offer.validate().is_err() || !seen.insert(id.clone()) {
            continue;
        }
        let update = entries.iter().rev().find_map(|(device, item)| {
            if item.local || item.seq <= sent.seq || *device != offer.target {
                return None;
            }
            let raw = item.text.strip_prefix(STATUS_PREFIX)?;
            let status = serde_json::from_str::<Status>(raw).ok()?;
            status
                .matches(&id, &offer.project)
                .then_some((item.at_ms, status))
        });
        rows.push(Outgoing { id, offer, update });
    }
    rows
}

fn report(entries: &[(String, PmTimelineEntry)]) -> String {
    let mut lines = Vec::new();
    for Outgoing { id, offer, update } in outgoing(entries) {
        let state = update
            .map(|(_, status)| status.render())
            .unwrap_or_else(|| "未收到目标设备的状态摘要".to_owned());
        let goal = crate::panel_commands::sanitize_status_text(&offer.objective);
        let goal = goal.chars().take(140).collect::<String>();
        lines.push(format!(
            "{id} → {} / {} · {goal}\n  {state}",
            offer.target, offer.project
        ));
    }
    if lines.is_empty() {
        return "最近的频道记录中没有本机发出的提议。".into();
    }
    format!(
        "本机发出的提议 · 仅列远端自报，验收以项目账本为准。\n{}",
        lines.join("\n")
    )
}

impl AgentSession {
    pub fn desk_channel_enabled(&self) -> bool {
        self.on_pm_home() && Account::load(&self.core).is_ok_and(|account| account.desk)
    }

    /// This view is requested by a person. No implicit polling, posting or
    /// transmission of remote proposal contents to the selected model.
    pub async fn desk_outbox(&self) -> Result<String, String> {
        if !self.on_pm_home() || !self.core.at_personal_desk() {
            return Err("请在个人工作台首页查看。".into());
        }
        let session = self.session_id();
        let account = Account::load(&self.core).map_err(|_| "工作台频道未启用。")?;
        if !account.desk {
            return Err("工作台频道未启用。".into());
        }
        let entries = account
            .read_sources()
            .await
            .map_err(|_| "无法读取工作台频道。")?;
        if self.session_id() != session
            || !self.on_pm_home()
            || !account.still_authorized(&self.core)
        {
            return Err("会话或同步设置已改变，请重新核对。".into());
        }
        Ok(report(&entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_matching_target_status_wins_even_when_an_old_acceptance_was_superseded() {
        let wire = Offer::parse("studio", "album", &["check", "--accept", "ok"])
            .unwrap()
            .wire()
            .unwrap();
        let id = selector(&wire);
        let event = |seq, local, text: String| {
            (
                if local {
                    "laptop".into()
                } else {
                    "studio".into()
                },
                PmTimelineEntry {
                    seq,
                    at_ms: 100,
                    text,
                    device: "same name".into(),
                    local,
                },
            )
        };
        let update = |project: &str, stale: bool| {
            format!(
                "{STATUS_PREFIX}{}",
                kiana_json::stringify_native(&serde_json::json!({
                    "project":project,"handoff":id,"state":"accepted","phase":2,
                    "evidence":1,"checks":"passed","revision":4,"outdated":stale
                }))
            )
        };
        let mut events = vec![
            event(1, false, update("album", false)),
            event(2, true, wire),
        ];
        assert!(report(&events).contains("未收到"));
        events.push(event(3, false, update("album", false)));
        assert!(report(&events).contains("检查 passed"));
        events.push(event(4, false, update("album", true)));
        events.push(event(5, false, update("unrelated", false)));
        events.push(event(6, false, format!("{STATUS_PREFIX}invalid")));
        let text = report(&events);
        assert!(text.contains("已过期（原状态 accepted）"));
        assert!(!text.contains("unrelated") && !text.contains("invalid"));
    }
}
