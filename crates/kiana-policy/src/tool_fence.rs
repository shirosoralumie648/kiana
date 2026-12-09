//! Per-task authorization and call budgets built from host-pinned tool definitions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolEffect {
    ReadOnly,
    Write,
    Execute,
    Network,
    ExternalSideEffect,
}

/// Security metadata supplied by the host. Third-party tool descriptions do not enter the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedToolManifest {
    pub tool: String,
    pub effect: ToolEffect,
    pub sensitive_keys: BTreeSet<String>,
}

/// Provenance established by the host for an actual argument value.
/// A tool response can supply data for `ToolDerived` only through an authenticated result binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamProvenance {
    UserAttested,
    ToolDerived { source_tool: String, field: String },
    Untrusted,
}

#[derive(Clone, PartialEq, Eq)]
pub struct BoundParameter {
    pub value: Value,
    pub provenance: ParamProvenance,
}

/// A host-issued capability for a tool and an exact binding for each sensitive argument.
pub struct CapabilityGrant {
    pub id: String,
    pub tool: String,
    pub calls: u32,
    pub bindings: BTreeMap<String, BoundParameter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallBudget {
    pub free: u32,
    pub held: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolFenceError {
    DuplicateManifest,
    DuplicateCapability,
    InvalidBindings,
    UnknownTool,
    UnknownCapability,
    EffectMismatch,
    NoMatchingCapability,
    BudgetExhausted,
    LedgerUnavailable,
}

impl std::fmt::Display for ToolFenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::DuplicateManifest => "duplicate pinned tool manifest",
            Self::DuplicateCapability => "duplicate capability ID",
            Self::InvalidBindings => {
                "capability requires trusted bindings for all sensitive arguments"
            }
            Self::UnknownTool => "tool has no pinned manifest",
            Self::UnknownCapability => "unknown capability ID",
            Self::EffectMismatch => "requested effect differs from the pinned tool effect",
            Self::NoMatchingCapability => {
                "no capability matches the argument values and provenance"
            }
            Self::BudgetExhausted => "call budget exhausted for matching capabilities",
            Self::LedgerUnavailable => "capability ledger is unavailable",
        })
    }
}

impl std::error::Error for ToolFenceError {}

struct Capability {
    tool: String,
    bindings: BTreeMap<String, BoundParameter>,
    budget: CallBudget,
}

/// A host creates one ledger per task. The manifests and grants cannot be extended by tool calls.
pub struct CapabilityLedger {
    manifests: BTreeMap<String, PinnedToolManifest>,
    capabilities: Mutex<BTreeMap<String, Capability>>,
}

impl CapabilityLedger {
    pub fn new(
        manifests: impl IntoIterator<Item = PinnedToolManifest>,
        grants: impl IntoIterator<Item = CapabilityGrant>,
    ) -> Result<Self, ToolFenceError> {
        let mut pinned = BTreeMap::new();
        for manifest in manifests {
            if pinned.insert(manifest.tool.clone(), manifest).is_some() {
                return Err(ToolFenceError::DuplicateManifest);
            }
        }
        let mut capabilities = BTreeMap::new();
        for grant in grants {
            let manifest = pinned.get(&grant.tool).ok_or(ToolFenceError::UnknownTool)?;
            if !manifest.sensitive_keys.iter().eq(grant.bindings.keys())
                || grant
                    .bindings
                    .values()
                    .any(|binding| binding.provenance == ParamProvenance::Untrusted)
            {
                return Err(ToolFenceError::InvalidBindings);
            }
            let capability = Capability {
                tool: grant.tool,
                bindings: grant.bindings,
                budget: CallBudget {
                    free: grant.calls,
                    held: 0,
                },
            };
            if capabilities.insert(grant.id, capability).is_some() {
                return Err(ToolFenceError::DuplicateCapability);
            }
        }
        Ok(Self {
            manifests: pinned,
            capabilities: Mutex::new(capabilities),
        })
    }

    /// Reserve one call after checking the effect, actual argument values and host evidence.
    /// Keep the arguments borrowed until the dispatcher has consumed the checked call.
    pub fn reserve<'a>(
        &'a self,
        tool: &'a str,
        effect: ToolEffect,
        arguments: &'a BTreeMap<String, Value>,
        provenance: &BTreeMap<String, ParamProvenance>,
    ) -> Result<CallReservation<'a>, ToolFenceError> {
        let manifest = self
            .manifests
            .get(tool)
            .ok_or(ToolFenceError::UnknownTool)?;
        if manifest.effect != effect {
            return Err(ToolFenceError::EffectMismatch);
        }

        let mut capabilities = self
            .capabilities
            .lock()
            .map_err(|_| ToolFenceError::LedgerUnavailable)?;
        let mut matches = capabilities
            .iter_mut()
            .filter(|(_, capability)| {
                capability.tool == tool
                    && capability.bindings.iter().all(|(key, binding)| {
                        arguments.get(key) == Some(&binding.value)
                            && provenance.get(key) == Some(&binding.provenance)
                    })
            })
            .peekable();
        if matches.peek().is_none() {
            return Err(ToolFenceError::NoMatchingCapability);
        }
        let (id, capability) = matches
            .find(|(_, capability)| capability.budget.free > 0)
            .ok_or(ToolFenceError::BudgetExhausted)?;
        capability.budget.free -= 1;
        capability.budget.held += 1;

        Ok(CallReservation {
            ledger: self,
            capability_id: id.clone(),
            call: Some(AuthorizedToolCall {
                tool,
                effect,
                arguments,
            }),
        })
    }

    pub fn budget(&self, capability_id: &str) -> Result<CallBudget, ToolFenceError> {
        let capabilities = self
            .capabilities
            .lock()
            .map_err(|_| ToolFenceError::LedgerUnavailable)?;
        capabilities
            .get(capability_id)
            .map(|capability| capability.budget)
            .ok_or(ToolFenceError::UnknownCapability)
    }

    fn settle(&self, capability_id: &str, refund: bool) -> Result<(), ToolFenceError> {
        let mut capabilities = self
            .capabilities
            .lock()
            .map_err(|_| ToolFenceError::LedgerUnavailable)?;
        let capability = capabilities
            .get_mut(capability_id)
            .ok_or(ToolFenceError::UnknownCapability)?;
        capability.budget.held -= 1;
        if refund {
            capability.budget.free += 1;
        }
        Ok(())
    }
}

/// A single-use reservation. Dropping it before consumption releases the held budget.
#[must_use]
pub struct CallReservation<'a> {
    ledger: &'a CapabilityLedger,
    capability_id: String,
    call: Option<AuthorizedToolCall<'a>>,
}

impl<'a> CallReservation<'a> {
    /// Charge the call immediately before dispatch, even if the eventual outcome is unknown.
    pub fn consume(mut self) -> Result<AuthorizedToolCall<'a>, ToolFenceError> {
        self.ledger.settle(&self.capability_id, false)?;
        Ok(self.call.take().expect("reservation owns its call"))
    }

    pub fn cancel(self) {
        drop(self);
    }
}

impl Drop for CallReservation<'_> {
    fn drop(&mut self) {
        if self.call.is_some() {
            // A poisoned ledger rejects every subsequent reservation.
            let _ = self.ledger.settle(&self.capability_id, true);
        }
    }
}

/// The exact invocation endorsed by a consumed reservation.
pub struct AuthorizedToolCall<'a> {
    tool: &'a str,
    effect: ToolEffect,
    arguments: &'a BTreeMap<String, Value>,
}

impl<'a> AuthorizedToolCall<'a> {
    pub fn tool(&self) -> &'a str {
        self.tool
    }

    pub fn effect(&self) -> ToolEffect {
        self.effect
    }

    pub fn arguments(self) -> &'a BTreeMap<String, Value> {
        self.arguments
    }
}
