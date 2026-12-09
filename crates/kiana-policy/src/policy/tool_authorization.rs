use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::cedar_engine::{
    CedarEngine, CedarPrincipal, Context, Entities, tool_action, tool_resource,
};
use crate::oap_passport::OapPassport;
use crate::{PermissionRequest, RuleDecision};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuthorizationSettings {
    principal: Option<String>,
    cedar: Option<CedarSettings>,
    oap: Option<OapSettings>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CedarSettings {
    policy: Option<String>,
    policy_file: Option<PathBuf>,
    managed_forbids: Option<String>,
    managed_forbids_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OapSettings {
    passport: Option<OapPassport>,
    passport_file: Option<PathBuf>,
    trusted_issuers: BTreeMap<String, String>,
}

pub(super) struct ToolAuthorization {
    principal: CedarPrincipal,
    cedar: Option<CedarGate>,
    oap: Option<OapGate>,
}

impl std::fmt::Debug for ToolAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolAuthorization")
            .field("principal", &self.principal)
            .field("cedar_enabled", &self.cedar.is_some())
            .field("oap_enabled", &self.oap.is_some())
            .finish()
    }
}

impl ToolAuthorization {
    pub(super) fn from_settings(value: &Value) -> Result<Self, String> {
        if ["principal", "cedar", "oap"]
            .iter()
            .any(|field| value.get(field).is_some_and(Value::is_null))
        {
            return Err("Cedar/OAP fields must have a value when configured".to_owned());
        }
        let settings: AuthorizationSettings = serde_json::from_value(value.clone())
            .map_err(|_| "invalid Cedar/OAP settings object".to_owned())?;
        if settings.cedar.is_none() && settings.oap.is_none() {
            return Err("specify a Cedar policy or an OAP passport".to_owned());
        }
        let principal = settings.principal.unwrap_or_else(|| "lead".to_owned());
        if principal.trim().is_empty() {
            return Err("tool caller principal must be nonempty".to_owned());
        }
        Ok(Self {
            principal: CedarPrincipal::LeadAgent(principal),
            cedar: settings.cedar.map(CedarSettings::load).transpose()?,
            oap: settings.oap.map(OapSettings::load).transpose()?,
        })
    }

    pub(super) fn check(
        &self,
        caller: Option<&CedarPrincipal>,
        request: &PermissionRequest,
    ) -> Result<(), String> {
        let mut principal = caller.unwrap_or(&self.principal);
        if let Some(oap) = &self.oap {
            principal = oap.check(principal, request)?;
        }
        if let Some(cedar) = &self.cedar {
            cedar.check(principal, request)?;
        }
        Ok(())
    }
}

struct CedarGate {
    engine: CedarEngine,
    require_permit: bool,
}

impl CedarSettings {
    fn load(self) -> Result<CedarGate, String> {
        let policy = read_source("policy", self.policy, self.policy_file)?;
        let managed = read_source(
            "managedForbids",
            self.managed_forbids,
            self.managed_forbids_file,
        )?;
        if policy.is_none() && managed.is_none() {
            return Err("no Cedar policy source was configured".to_owned());
        }
        let engine = CedarEngine::from_policy_text(
            managed.as_deref().unwrap_or_default(),
            policy.as_deref().unwrap_or_default(),
            Entities::empty(),
        )
        .map_err(|error| error.to_string())?;
        Ok(CedarGate {
            engine,
            require_permit: policy.is_some(),
        })
    }
}

impl CedarGate {
    fn check(&self, principal: &CedarPrincipal, request: &PermissionRequest) -> Result<(), String> {
        let context = tool_context(request)
            .ok_or_else(|| "Cedar could not represent the tool context".to_owned())?;
        let result = self.engine.evaluate_request(
            principal,
            tool_action(request.action.as_str()),
            tool_resource(&request.tool_name),
            context,
            self.require_permit,
        );
        if !result.errors.is_empty() {
            return Err(format!(
                "Cedar policy evaluation failed ({})",
                result.errors.join("; ")
            ));
        }
        if result.decision == RuleDecision::Allow {
            return Ok(());
        }
        if result.determining_policy_ids.is_empty() {
            return Err("Cedar policy has no matching permit".to_owned());
        }
        Err(format!(
            "Cedar policy forbids this tool call (policies: {})",
            result.determining_policy_ids.join(", ")
        ))
    }
}

fn tool_context(request: &PermissionRequest) -> Option<Context> {
    let paths = request
        .paths
        .iter()
        .map(|path| path.to_str())
        .collect::<Option<Vec<_>>>()?;
    let read_paths = request
        .read_paths
        .iter()
        .map(|path| path.to_str())
        .collect::<Option<Vec<_>>>()?;
    let context = json!({
        "analysisIncomplete": request.analysis_incomplete,
        "builtin": request.builtin,
        "cwd": request.cwd.to_str()?,
        "hosts": request.hosts,
        "network": request.network,
        "paths": paths,
        "readPaths": read_paths,
    });
    Context::from_json_value(context, None).ok()
}

struct OapGate {
    passport: OapPassport,
    trusted_issuers: BTreeMap<String, VerifyingKey>,
}

impl OapSettings {
    fn load(self) -> Result<OapGate, String> {
        let passport = match (self.passport, self.passport_file) {
            (Some(passport), None) => passport,
            (None, Some(path)) => {
                let content = read_file("passportFile", &path)?;
                serde_json::from_str(&content)
                    .map_err(|_| "invalid OAP passport file".to_owned())?
            }
            _ => return Err("configure exactly one of OAP passport and passportFile".to_owned()),
        };
        let trusted_issuers = self
            .trusted_issuers
            .into_iter()
            .map(|(issuer, key)| {
                let mut bytes = [0; 32];
                hex::decode_to_slice(key, &mut bytes)
                    .map_err(|_| "invalid OAP issuer public key".to_owned())?;
                let key = VerifyingKey::from_bytes(&bytes)
                    .map_err(|_| "invalid OAP issuer public key".to_owned())?;
                if issuer.trim().is_empty() {
                    return Err("OAP issuer ID must be nonempty".to_owned());
                }
                Ok((issuer, key))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        if trusted_issuers.is_empty() {
            return Err("OAP requires at least one trusted issuer public key".to_owned());
        }
        Ok(OapGate {
            passport,
            trusted_issuers,
        })
    }
}

impl OapGate {
    fn check(
        &self,
        principal: &CedarPrincipal,
        request: &PermissionRequest,
    ) -> Result<&CedarPrincipal, String> {
        let key = self
            .trusted_issuers
            .get(self.passport.issuer())
            .ok_or_else(|| "OAP passport issuer is not trusted".to_owned())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "OAP cannot establish the current time".to_owned())?
            .as_secs();
        let claims = self
            .passport
            .verify(key, principal, now)
            .map_err(|error| format!("OAP {error}"))?;
        if !claims.allows(request) {
            return Err(format!(
                "OAP passport scope does not authorize '{}' ({})",
                request.tool_name,
                request.action.as_str()
            ));
        }
        Ok(&claims.principal)
    }
}

fn read_source(
    field: &str,
    inline: Option<String>,
    file: Option<PathBuf>,
) -> Result<Option<String>, String> {
    match (inline, file) {
        (Some(_), Some(_)) => Err(format!(
            "configure only one of Cedar {field} and {field}File"
        )),
        (Some(source), None) => Ok(Some(source)),
        (None, Some(path)) => read_file(&format!("{field}File"), &path).map(Some),
        (None, None) => Ok(None),
    }
}

fn read_file(field: &str, path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err(format!(
            "authorization {field} requires an absolute host path"
        ));
    }
    std::fs::read_to_string(path).map_err(|error| {
        format!(
            "cannot read authorization {field} at {} ({})",
            path.display(),
            error.kind()
        )
    })
}
