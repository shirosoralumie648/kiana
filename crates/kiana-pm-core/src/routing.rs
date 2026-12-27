//! Selection is deterministic only when the user has identified one
//! eligible project/device pair. An offline or incapable named device
//! cannot silently be replaced by a different machine.
use super::*;
use kiana_protocol::mesh_sync::relay::MeshCapability;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Read,
    Write,
    Execute,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ceiling {
    pub projects: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub descriptions: std::collections::BTreeMap<String, String>,
    pub capabilities: Vec<MeshCapability>,
    pub allow_write: bool,
    pub allow_network: bool,
    /// `Some(false)` 表示执行者自检未通过，暂不接单。缺省视为就绪，
    /// 兼容旧客户端和旧登记数据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    /// 未就绪时的固定原因类别，见 `crate::reasons`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub online: bool,
    pub ceiling: Ceiling,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub project: String,
    pub device: String,
    pub name: String,
}

impl Device {
    pub fn permits(&self, access: Access, network: bool) -> bool {
        let c = &self.ceiling;
        self.online
            && c.ready != Some(false)
            && c.capabilities.contains(&MeshCapability::Filesystem)
            && (access == Access::Read || c.allow_write)
            && (access != Access::Execute || c.capabilities.contains(&MeshCapability::Shell))
            && (!network || access == Access::Execute && c.allow_network)
    }
}

pub(super) fn choices(
    devices: &[Device],
    project: Option<&str>,
    access: Access,
    network: bool,
) -> Vec<Choice> {
    let mut choices = Vec::new();
    for d in devices.iter().filter(|d| d.permits(access, network)) {
        for alias in &d.ceiling.projects {
            if valid_alias(alias) && project.is_none_or(|name| name == alias) {
                choices.push(Choice {
                    project: alias.clone(),
                    device: d.id.clone(),
                    name: d.name.clone(),
                });
            }
        }
    }
    choices.sort_unstable_by(|a, b| (&a.project, &a.device).cmp(&(&b.project, &b.device)));
    choices.dedup_by(|a, b| a.project == b.project && a.device == b.device);
    choices
}

/// Never route a project request to an unrelated checkout. Prefer an
/// exact device ID, then a unique device name, then a unique candidate.
pub fn select(
    devices: &[Device],
    project: Option<&str>,
    device: Option<&str>,
    access: Access,
    network: bool,
) -> Result<Choice, &'static str> {
    select_with_history(
        devices,
        project,
        device,
        access,
        network,
        TaskKind::Other,
        &[],
    )
}

/// Apply verified, same-project history only after the original hard filters.
/// Missing samples or a tie preserve the original selection/error behavior.
pub fn select_with_history(
    devices: &[Device],
    project: Option<&str>,
    device: Option<&str>,
    access: Access,
    network: bool,
    kind: TaskKind,
    history: &[Outcome],
) -> Result<Choice, &'static str> {
    let mut eligible = choices(devices, project, access, network);
    if let Some(requested) = device {
        let target = if devices.iter().any(|d| d.id == requested) {
            requested
        } else {
            let mut named = devices.iter().filter(|d| d.name == requested);
            let first = named.next().ok_or("device_unavailable")?;
            if named.next().is_some() {
                return Err("choose_device");
            }
            &first.id
        };
        eligible.retain(|c| c.device == target);
        if eligible.is_empty() {
            return Err("device_unavailable");
        }
    }
    match eligible.len() {
        0 => Err("no_eligible_device"),
        1 => Ok(eligible.remove(0)),
        _ if eligible.iter().all(|c| c.project == eligible[0].project) => {
            if device.is_none()
                && let Some(choice) = history_choice(&eligible, kind, history)
            {
                return Ok(choice);
            }
            Err("choose_device")
        }
        _ => Err("choose_project"),
    }
}

fn history_choice(choices: &[Choice], kind: TaskKind, history: &[Outcome]) -> Option<Choice> {
    let rates: Vec<_> = choices
        .iter()
        .map(|choice| {
            recent_rate(history, &choice.project, &choice.device, kind).map(|rate| (choice, rate))
        })
        .collect::<Option<_>>()?;
    let mut best = rates[0];
    let mut unique = true;
    for (choice, rate) in rates.into_iter().skip(1) {
        match (rate.passed * best.1.total).cmp(&(best.1.passed * rate.total)) {
            std::cmp::Ordering::Greater => {
                best = (choice, rate);
                unique = true;
            }
            std::cmp::Ordering::Equal => unique = false,
            std::cmp::Ordering::Less => {}
        }
    }
    unique.then(|| best.0.clone())
}

pub(super) fn mentions(text: &str, label: &str) -> bool {
    if label.is_empty() {
        return false;
    }
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    text.match_indices(label).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(part)
            && !text[i + label.len()..].chars().next().is_some_and(part)
    })
}

#[cfg(test)]
mod history_tests;
