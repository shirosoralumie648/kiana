//! Local trigger cursors advance atomically with the new run. No daemon
//! outside the user's open Work host and no replay of a historical backlog.
use super::*;
use chrono::{DateTime, Local};

const CHANGED: &str = "关联项目或约定已变更，请核对后重新启用触发器。";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Clock {
    day: String,
    seen: BTreeSet<String>,
    pins: BTreeMap<String, String>,
    pub(super) blocked: Option<String>,
}

fn key(team: &Team, flow: &Flow) -> String {
    format!("{}/{}", team.id, flow.id)
}

fn pins(root: &Path, flow: &Flow) -> Result<BTreeMap<String, String>> {
    let mut names = flow
        .steps
        .iter()
        .map(|s| &s.project)
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>();
    if let Trigger::Accepted { project } = &flow.trigger {
        names.insert(project);
    }
    names
        .into_iter()
        .map(|p| Ok((p.to_owned(), portfolio::team_pin(root, p)?)))
        .collect()
}

impl Clock {
    fn arm(root: &Path, flow: &Flow, local: DateTime<Local>) -> Result<Self> {
        let mut clock = Self {
            day: String::new(),
            seen: BTreeSet::new(),
            pins: pins(root, flow)?,
            blocked: None,
        };
        match &flow.trigger {
            Trigger::Daily { at } if local.format("%H:%M").to_string() >= *at => {
                clock.day = local.date_naive().to_string();
            }
            Trigger::Accepted { project } => {
                clock.seen = portfolio::trigger_events(root, project)?
                    .into_iter()
                    .collect();
            }
            _ => {}
        }
        Ok(clock)
    }

    fn event(
        &mut self,
        root: &Path,
        flow: &Flow,
        local: DateTime<Local>,
    ) -> Result<Option<String>> {
        let today = local.date_naive().to_string();
        if matches!(&flow.trigger, Trigger::Daily{at} if self.day>=today || local.format("%H:%M").to_string()<*at)
        {
            return Ok(None);
        }
        if self.pins != pins(root, flow)? {
            return Err(CHANGED.into());
        }
        Ok(match &flow.trigger {
            Trigger::Manual => None,
            Trigger::Daily { at } => {
                self.day = today.clone();
                Some(format!("每日 {at} · {today}"))
            }
            Trigger::Accepted { project } => {
                let available = portfolio::trigger_events(root, project)?;
                let Some(id) = available.iter().find(|id| !self.seen.contains(*id)) else {
                    return Ok(None);
                };
                self.seen.retain(|id| available.contains(id));
                self.seen.insert(id.clone());
                Some(format!("项目 {project} 验收通过 · {id}"))
            }
        })
    }
}

impl Board {
    pub fn trigger_alert(&self, team: &str, flow: &str) -> Option<&str> {
        self.clocks
            .get(&format!("{team}/{flow}"))?
            .blocked
            .as_deref()
    }

    pub(super) fn rearm(&mut self, root: &Path, id: &str, flow: &str) -> Result<String> {
        let team = self.team(id)?;
        let f = team.flow(flow)?;
        ensure(
            f.trigger != Trigger::Manual && self.trigger_alert(id, flow).is_some(),
            "该流程没有需要重新启用的触发器。",
        )?;
        let cursor = Clock::arm(root, f, Local::now())?;
        self.clocks.insert(key(team, f), cursor);
        Ok(flow.into())
    }

    pub(super) fn validate_clocks(&self) -> Result<()> {
        let mut count = 0;
        for team in &self.teams {
            for f in team.flows.iter().filter(|f| f.trigger != Trigger::Manual) {
                let c = self.clocks.get(&key(team, f)).ok_or("流程缺少触发记录。")?;
                count += 1;
                ensure(
                    c.blocked.as_ref().is_none_or(|s| s.len() <= 256)
                        && c.seen.iter().all(|id| uuid::Uuid::parse_str(id).is_ok())
                        && c.pins.keys().all(|k| team.projects.contains(k))
                        && c.pins
                            .values()
                            .all(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                        && (c.day.is_empty()
                            || chrono::NaiveDate::parse_from_str(&c.day, "%Y-%m-%d").is_ok()),
                    "流程触发记录无效。",
                )?;
            }
        }
        ensure(count == self.clocks.len(), "触发器缺少关联流程。")
    }

    pub(super) fn disarm(&mut self, id: &str) {
        let prefix = format!("{id}/");
        self.clocks.retain(|k, _| !k.starts_with(&prefix));
    }

    pub(super) fn arm(&mut self, root: &Path, t: &Team) -> Result<()> {
        let mut clocks = vec![];
        for f in t.flows.iter().filter(|f| f.trigger != Trigger::Manual) {
            let k = key(t, f);
            let existing = self.team(&t.id).is_ok_and(|old| old.flows.contains(f));
            let clock = match self.clocks.get(&k) {
                Some(c) if existing => {
                    // A change to an unrelated member must never rebind an automatic dispatch.
                    let mut old = c.clone();
                    if c.pins != pins(root, f)? {
                        old.blocked = Some(CHANGED.to_owned());
                    }
                    old
                }
                _ => Clock::arm(root, f, Local::now())?,
            };
            clocks.push((k, clock));
        }
        self.disarm(&t.id);
        self.clocks.extend(clocks);
        Ok(())
    }

    /// Work on a copy during polling. Persist only if a cursor actually fires
    /// or an enrollment problem needs the owner's attention.
    pub(super) fn fire(&mut self, root: &Path, local: DateTime<Local>) -> bool {
        let mut changed = false;
        // Spread simultaneous large schedules across ticks. Unclaimed
        // events keep their cursor, including when the board is nearly full.
        let mut budget = 768 * 1024usize;
        for t in &self.teams {
            for f in &t.flows {
                let Some(c) = self.clocks.get_mut(&key(t, f)) else {
                    continue;
                };
                if c.blocked.is_some() {
                    continue;
                }
                let mut next = c.clone();
                let event = match next.event(root, f, local) {
                    Ok(None) => continue,
                    Ok(Some(origin)) => origin,
                    Err(e) => {
                        c.blocked = Some(short(&e, 256));
                        changed = true;
                        continue;
                    }
                };
                if self.runs.len() >= 128 || self.runs.iter().filter(|r| r.live()).count() >= 16 {
                    c.blocked = Some("运行队列已满，请整理任务后重新启用触发器。".into());
                } else {
                    match Run::create(root, t, f.clone(), "", event) {
                        Ok(r) if r.projects == next.pins => {
                            let bytes = size(&r).unwrap_or(MAX_FILE);
                            if budget < bytes {
                                return changed;
                            }
                            budget -= bytes;
                            self.runs.push(r);
                            *c = next;
                        }
                        _ => c.blocked = Some("项目已变更，请核对流程后重新启用。".into()),
                    }
                }
                changed = true;
            }
        }
        changed
    }
}
