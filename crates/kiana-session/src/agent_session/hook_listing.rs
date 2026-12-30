//! Configured hook entries, including rows excluded from the execution registry.

use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, MergedConfig};
use kiana_policy::hooks::{
    HookEvent, HookSource, HookTrust, HookTrustStatus, HooksConfig, TrustHasher,
};
use serde_json::{Value, json};

/// The reason a configured hook cannot run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookDisabledReason {
    /// A global switch disables this source.
    AllHooksDisabled,
    /// The project supplying this hook has not been trusted.
    Untrusted,
    /// The exact hook contents require approval.
    PendingApproval,
    /// The settings layer or hook configuration was rejected.
    Rejected,
}

impl HookDisabledReason {
    /// Stable label shown in the hooks panel.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllHooksDisabled => "allHooksDisabled",
            Self::Untrusted => "untrusted",
            Self::PendingApproval => "pendingApproval",
            Self::Rejected => "rejected",
        }
    }
}

/// A configured hook and its current eligibility to run.
#[derive(Debug)]
pub struct HookListingEntry {
    /// Source of this configuration.
    pub source: HookSource,
    /// Optional event matcher as configured.
    pub matcher: Option<String>,
    /// Configured handler type.
    pub handler_type: String,
    /// Configured status message or handler payload for the list.
    pub display_text: String,
    /// Full command, URL or prompt shown in the details view.
    pub payload: Option<String>,
    /// Optional handler condition as configured.
    pub condition: Option<String>,
    /// Configuration error for a rejected row, if available.
    pub rejection: Option<String>,
    /// 来自技能附带 hooks 时的技能名。
    pub skill: Option<String>,
    /// Current content hash of a valid configuration.
    pub hash: Option<String>,
    /// Eligibility gate that excluded this row, if any.
    pub disabled_reason: Option<HookDisabledReason>,
}

impl HookListingEntry {
    /// The hash the panel may submit for approval.
    pub fn pending_approval_hash(&self) -> Option<&str> {
        self.hash
            .as_deref()
            .filter(|_| self.disabled_reason == Some(HookDisabledReason::PendingApproval))
    }
}

/// All hook event groups and their configuration gates.
#[derive(Debug)]
pub struct HookListingSnapshot {
    /// Event groups in registry order, including groups without hooks.
    pub events: Vec<(HookEvent, Vec<HookListingEntry>)>,
    /// Effective global switch.
    pub disable_all_hooks: bool,
    /// Switch setting in the editable user layer.
    pub user_disable_all_hooks: bool,
    /// Source of the effective global switch.
    pub disable_all_hooks_origin: Option<ConfigLayerSource>,
    /// Whether policy has locked the global switch on.
    pub disable_all_hooks_read_only: bool,
    /// Whether policy restricts hook visibility and execution to managed sources.
    pub allow_managed_hooks_only: bool,
}

impl HookListingSnapshot {
    pub(super) fn from_settings(
        layers: &ConfigLayers,
        effective: &MergedConfig,
        project_trusted: bool,
        skill_hooks: &[(String, Value)],
    ) -> Self {
        let disable_all_hooks = effective.value()["disableAllHooks"] == true;
        let disable_all_hooks_origin = effective.origin("disableAllHooks");
        let disable_all_hooks_read_only = disable_all_hooks
            && disable_all_hooks_origin.is_some_and(ConfigLayerSource::is_policy_source);
        let allow_managed_hooks_only = effective.policy().allow_managed_hooks_only;
        let user_disable_all_hooks = layers
            .layers()
            .iter()
            .rev()
            .find(|layer| layer.source == ConfigLayerSource::User)
            .is_some_and(|layer| layer.value["disableAllHooks"] == true);
        let approved_hashes: Vec<&str> = effective.value()["hookTrust"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let trust = HookTrust::new(
            effective.value()["hooksRequireApproval"] == true,
            approved_hashes.iter().copied(),
        );
        // 技能附带的 hooks 始终要求用户按内容哈希逐条同意，与 hooksRequireApproval 无关。
        let skill_trust = HookTrust::new(true, approved_hashes.iter().copied());

        let mut sources: Vec<_> = layers
            .layers()
            .iter()
            .filter_map(|layer| {
                let source = match layer.source {
                    ConfigLayerSource::Local => HookSource::Local,
                    ConfigLayerSource::Project => HookSource::Project,
                    ConfigLayerSource::User => HookSource::User,
                    ConfigLayerSource::System
                    | ConfigLayerSource::Managed
                    | ConfigLayerSource::Enterprise => HookSource::Managed,
                    _ => return None,
                };
                let hooks = layer.value.get("hooks")?.as_object()?;
                (!allow_managed_hooks_only || source.is_managed()).then_some((layer, source, hooks))
            })
            .collect();
        sources.sort_by_key(|(layer, source, _)| (source.priority(), layer.source.precedence()));

        let gates = HookListingGates {
            trust: &trust,
            project_trusted,
            policy_disables_all: disable_all_hooks_read_only,
            disable_non_managed: disable_all_hooks,
        };
        let skill_gates = HookListingGates {
            trust: &skill_trust,
            project_trusted: true,
            policy_disables_all: disable_all_hooks_read_only,
            disable_non_managed: disable_all_hooks,
        };
        let skill_layers: Vec<(String, ConfigLayer, Value)> = if allow_managed_hooks_only {
            Vec::new()
        } else {
            skill_hooks
                .iter()
                .filter(|(_, hooks)| hooks.is_object())
                .map(|(name, hooks)| {
                    let layer =
                        ConfigLayer::new(ConfigLayerSource::User, json!({ "hooks": hooks }));
                    (name.clone(), layer, hooks.clone())
                })
                .collect()
        };
        let events = HookEvent::ALL
            .into_iter()
            .map(|event| {
                let mut entries = Vec::new();
                for (layer, source, hooks) in &sources {
                    for (name, groups) in *hooks {
                        if HookEvent::from_name(name) == Some(event) {
                            entries.extend(list_event(event, groups, layer, *source, &gates, None));
                        }
                    }
                }
                for (skill, layer, hooks) in &skill_layers {
                    if let Some(groups) = hooks.as_object() {
                        for (name, groups) in groups {
                            if HookEvent::from_name(name) == Some(event) {
                                entries.extend(list_event(
                                    event,
                                    groups,
                                    layer,
                                    HookSource::User,
                                    &skill_gates,
                                    Some(skill),
                                ));
                            }
                        }
                    }
                }
                (event, entries)
            })
            .collect();

        Self {
            events,
            disable_all_hooks,
            user_disable_all_hooks,
            disable_all_hooks_origin,
            disable_all_hooks_read_only,
            allow_managed_hooks_only,
        }
    }
}

struct HookListingGates<'a> {
    trust: &'a HookTrust<'a>,
    project_trusted: bool,
    policy_disables_all: bool,
    disable_non_managed: bool,
}

fn list_event(
    event: HookEvent,
    groups: &Value,
    layer: &ConfigLayer,
    source: HookSource,
    gates: &HookListingGates<'_>,
    skill: Option<&str>,
) -> Vec<HookListingEntry> {
    // Parse each event key independently because legacy aliases can share canonical diagnostic paths.
    let load = HooksConfig::from_value(&json!({ (event.as_str()): groups }));
    let event_path = format!("hooks.{event}");
    let groups = groups
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(groups));
    let mut entries = Vec::new();
    for (group_index, group) in groups.iter().enumerate() {
        let matcher = group.get("matcher").and_then(Value::as_str);
        let group_path = format!("{event_path}.{group_index}");
        let hooks_path = format!("{group_path}.hooks");
        let matcher_path = format!("{group_path}.matcher");
        let group_issue = load.diagnostics.iter().find(|diagnostic| {
            let path = diagnostic.path.as_str();
            path == event_path || path == group_path || path == matcher_path || path == hooks_path
        });
        let missing_handler = Value::Null;
        let handlers = group
            .get("hooks")
            .and_then(Value::as_array)
            .filter(|handlers| !handlers.is_empty() || group_issue.is_none())
            .map_or(std::slice::from_ref(&missing_handler), Vec::as_slice);
        for (handler_index, handler) in handlers.iter().enumerate() {
            let handler_path = format!("{group_path}.hooks.{handler_index}");
            let rejection = if layer.is_rejected() {
                Some("Settings layer was rejected".to_owned())
            } else {
                group_issue
                    .or_else(|| {
                        load.diagnostics.iter().find(|diagnostic| {
                            diagnostic.path == handler_path
                                || diagnostic
                                    .path
                                    .strip_prefix(&handler_path)
                                    .is_some_and(|suffix| suffix.starts_with('.'))
                        })
                    })
                    .map(|diagnostic| diagnostic.message.clone())
            };
            let hash = rejection
                .is_none()
                .then(|| TrustHasher::default().hash(event, matcher, handler))
                .flatten();
            // Policy overrides every reason. The user switch leaves each row's
            // configuration and trust issues visible.
            let disabled_reason = if gates.policy_disables_all {
                Some(HookDisabledReason::AllHooksDisabled)
            } else if rejection.is_some() {
                Some(HookDisabledReason::Rejected)
            } else {
                match gates
                    .trust
                    .check(source, gates.project_trusted, hash.as_deref())
                {
                    HookTrustStatus::UntrustedSource => Some(HookDisabledReason::Untrusted),
                    HookTrustStatus::PendingApproval => Some(HookDisabledReason::PendingApproval),
                    HookTrustStatus::Allowed if gates.disable_non_managed => {
                        Some(HookDisabledReason::AllHooksDisabled)
                    }
                    _ => None,
                }
            };
            // A malformed group has no handler. Preserve its diagnostic as a row.
            let handler_type = match handler.get("type") {
                Some(kind) => kind.as_str().unwrap_or("invalid"),
                None if handler.is_object() => "command",
                None => "invalid",
            };
            let payload_key = if handler_type == "http" {
                "url"
            } else {
                handler_type
            };
            let payload = handler
                .get(payload_key)
                .and_then(Value::as_str)
                .map(str::to_owned);
            let display_text = handler
                .get("statusMessage")
                .and_then(Value::as_str)
                .filter(|message| !message.trim().is_empty())
                .or(payload.as_deref())
                .or(rejection.as_deref())
                .unwrap_or_default()
                .to_owned();
            entries.push(HookListingEntry {
                source,
                matcher: matcher.map(str::to_owned),
                handler_type: handler_type.to_owned(),
                display_text,
                payload,
                condition: handler.get("if").and_then(Value::as_str).map(str::to_owned),
                skill: skill.map(str::to_owned),
                rejection,
                hash,
                disabled_reason,
            });
        }
    }
    entries
}
