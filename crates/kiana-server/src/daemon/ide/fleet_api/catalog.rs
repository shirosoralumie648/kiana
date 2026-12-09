//! Fleet role and charter catalog operations exposed through the IDE API.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use hyper::{Method, StatusCode};
use kiana_session::agent_session::AgentSession;
use kiana_session::fleet::FleetAuthority;
use kiana_session::fleet::registry::{
    RoleDefinition, RoleEntry, RoleRegistry, RoleRegistryError, RoleScope, RoleSource,
};
use kiana_session::role_charter::{MAX_ROLE_CHARTER_TOKENS, RoleCharter};
use kiana_session::work_engine::{WorkCharter, WorkEngine, WorkEngineError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::EventChannel;

use super::SpaceFeed;

use super::{IdeError, engine_error, wire_error};
use crate::daemon::transport::ide::parse;

pub(super) struct Catalog {
    registry: RefCell<RoleRegistry>,
    authority: FleetAuthority,
    engine: WorkEngine,
    charters: RefCell<BTreeMap<String, CharterView>>,
}

#[derive(Clone)]
pub(super) struct CharterView {
    pub(super) charter: RoleCharter,
    pub(super) estimated_tokens: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PutRole {
    Project(RoleDefinition),
    Scoped(ScopedRole),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopedRole {
    role: RoleDefinition,
    scope: Scope,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
    Project,
    User,
}

impl From<Scope> for RoleScope {
    fn from(value: Scope) -> Self {
        match value {
            Scope::Project => RoleScope::Project,
            Scope::User => RoleScope::User,
        }
    }
}

impl Catalog {
    pub(super) fn new(root: &Path, session: &AgentSession, engine: WorkEngine) -> Self {
        let registry =
            RoleRegistry::for_workspace(root, true).with_session_trust(session.settings_manager());
        Self {
            authority: engine.authority(),
            engine,
            registry: RefCell::new(registry),
            charters: RefCell::default(),
        }
    }

    pub(super) fn authority(&self) -> &FleetAuthority {
        &self.authority
    }

    pub(super) fn definition(&self, id: &str) -> Result<RoleDefinition, IdeError> {
        self.registry
            .borrow_mut()
            .get(id)
            .ok_or_else(|| IdeError::not_found("Unknown agent role"))
    }

    pub(super) fn agents(&self) -> Value {
        let agents = self
            .registry
            .borrow_mut()
            .list()
            .into_iter()
            .map(role_wire)
            .collect::<Vec<_>>();
        json!({"agents": agents})
    }

    pub(super) fn role(&self, method: &Method, id: &str, body: &[u8]) -> Result<Value, IdeError> {
        let mut registry = self.registry.borrow_mut();
        match *method {
            Method::GET => {}
            Method::PUT => {
                let (scope, role) = match parse(body)? {
                    PutRole::Project(role) => (RoleScope::Project, role),
                    PutRole::Scoped(scoped) => (scoped.scope.into(), scoped.role),
                };
                if id != role.id {
                    return Err(IdeError::invalid(
                        "Agent role ID does not match the endpoint",
                    ));
                }
                match registry.update(scope, &role) {
                    Ok(_) => {}
                    Err(RoleRegistryError::NotFound(_)) => {
                        registry.create(scope, &role).map_err(registry_error)?;
                    }
                    Err(error) => return Err(registry_error(error)),
                }
            }
            Method::DELETE => {
                let entry = registry
                    .resolve(id)
                    .ok_or_else(|| IdeError::not_found("Unknown agent role"))?;
                let scope = match entry.source {
                    RoleSource::User => RoleScope::User,
                    RoleSource::Project => RoleScope::Project,
                    RoleSource::Builtin | RoleSource::Claude => {
                        return Err(IdeError::new(
                            StatusCode::FORBIDDEN,
                            "E_FLEET_PERMISSION",
                            "This agent role is read-only",
                        ));
                    }
                };
                registry.delete(scope, id).map_err(registry_error)?;
                return Ok(json!({"deleted": true}));
            }
            _ => unreachable!("method was validated by the router"),
        }
        registry
            .resolve(id)
            .map(role_wire)
            .ok_or_else(|| IdeError::not_found("Unknown agent role"))
    }

    pub(super) fn charters(&self) -> Result<Value, IdeError> {
        let mut ids: BTreeSet<_> = self
            .engine
            .charter_ids()
            .map_err(engine_error)?
            .into_iter()
            .collect();
        ids.extend(self.charters.borrow().keys().cloned());
        Ok(json!({"ids": ids}))
    }

    pub(super) fn charter(
        &self,
        method: &Method,
        id: &str,
        body: &[u8],
        feed: &SpaceFeed,
    ) -> Result<Value, IdeError> {
        if *method == Method::PUT {
            let charter: RoleCharter = parse(body)?;
            if id != charter.charter_id {
                return Err(IdeError::invalid("Charter ID does not match the endpoint"));
            }
            if charter.base_template == "master-pm" {
                return Err(IdeError::new(
                    StatusCode::FORBIDDEN,
                    "E_FLEET_PERMISSION",
                    "The Master PM role is locked",
                ));
            }
            self.definition(&charter.base_template)
                .map_err(|_| IdeError::invalid("Unknown charter base template"))?;
            self.require_charter_identity(&charter)?;
            let view = CharterView::from(self.engine.set_charter(charter).map_err(engine_error)?);
            let value = view.wire();
            self.issued(view, feed);
            return Ok(value);
        }
        self.load_charter(id).map(|view| view.wire())
    }

    pub(super) fn validate(
        &self,
        charter: RoleCharter,
        role: &RoleDefinition,
    ) -> Result<CharterView, IdeError> {
        if charter.base_template != role.id {
            return Err(wire_error(
                StatusCode::FORBIDDEN,
                "E_FLEET_PERMISSION",
                "Charter base template does not match the dispatch role",
            ));
        }
        self.require_charter_identity(&charter)?;
        self.engine
            .validate_charter(charter)
            .map(CharterView::from)
            .map_err(engine_error)
    }

    fn require_charter_identity(&self, charter: &RoleCharter) -> Result<(), IdeError> {
        if let Some(previous) = self.charters.borrow().get(&charter.charter_id)
            && (previous.charter.issued_by != charter.issued_by
                || previous.charter.base_template != charter.base_template)
        {
            return Err(IdeError::new(
                StatusCode::FORBIDDEN,
                "E_FLEET_PERMISSION",
                "An issued charter must retain its issuer and base template",
            ));
        }
        Ok(())
    }

    pub(super) fn issued(&self, view: CharterView, feed: &SpaceFeed) {
        let id = view.charter.charter_id.clone();
        let mut charters = self.charters.borrow_mut();
        if charters
            .get(&id)
            .is_some_and(|old| old.charter == view.charter)
        {
            return;
        }
        let mut wire = view.wire();
        wire["charter_id"] = json!(id);
        charters.insert(id, view);
        feed.publish(EventChannel::Durable, "charter.issued", wire);
    }

    pub(super) fn saved_charter(&self, id: &str) -> Result<RoleCharter, IdeError> {
        Ok(self.load_charter(id)?.charter)
    }

    fn load_charter(&self, id: &str) -> Result<CharterView, IdeError> {
        match self.engine.charter(id) {
            Ok(view) => Ok(view.into()),
            Err(WorkEngineError::NotFound(_)) => self
                .charters
                .borrow()
                .get(id)
                .cloned()
                .ok_or_else(|| IdeError::not_found("Unknown role charter")),
            Err(error) => Err(engine_error(error)),
        }
    }
}

impl From<WorkCharter> for CharterView {
    fn from(view: WorkCharter) -> Self {
        Self {
            charter: view.charter,
            estimated_tokens: view.estimated_tokens,
        }
    }
}

impl CharterView {
    fn wire(&self) -> Value {
        json!({
            "charter": self.charter,
            "estimated_tokens": self.estimated_tokens,
            "token_limit": MAX_ROLE_CHARTER_TOKENS,
        })
    }
}

fn role_wire(entry: RoleEntry) -> Value {
    let source = match entry.source {
        RoleSource::Builtin => "builtin",
        RoleSource::User => "user",
        RoleSource::Claude => "claude",
        RoleSource::Project => "project",
    };
    json!({"role": entry.role, "source": source})
}

fn registry_error(error: RoleRegistryError) -> IdeError {
    let (status, code) = match error {
        RoleRegistryError::AlreadyExists(_) | RoleRegistryError::Ambiguous { .. } => {
            (StatusCode::CONFLICT, "E_FLEET_ROLE_CONFLICT")
        }
        RoleRegistryError::NotFound(_) => (StatusCode::NOT_FOUND, "E_NOT_FOUND"),
        RoleRegistryError::UntrustedWorkspace | RoleRegistryError::UserDirectoryUnavailable => {
            (StatusCode::FORBIDDEN, "E_FLEET_PERMISSION")
        }
        RoleRegistryError::InvalidRole(_) => (StatusCode::BAD_REQUEST, "E_INVALID_PARAMS"),
        RoleRegistryError::Io { .. } | RoleRegistryError::Lock { .. } => {
            return IdeError::internal();
        }
    };
    wire_error(status, code, error)
}
