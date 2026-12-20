//! Projects the writable subset of settings and applies scoped version guards.

use kiana_config::settings::editor::{descriptors, version};
use kiana_config::settings::{
    FingerprintExpectation, PROJECT_NOT_TRUSTED_WRITE_MESSAGE, SettingsScope, SettingsValueError,
};
use kiana_session_core::work_protocol::hello::{
    ConfigChanged, ConfigGet, ConfigResponse, ConfigSet, VersionApplied,
};

use super::*;

const SETTINGS: [(&str, &str); 2] = [
    ("auto_compaction", "compaction.enabled"),
    ("auto_retry", "retry.enabled"),
];

impl LiveAdapter {
    pub(super) async fn read_config(
        &self,
        session: Option<&AgentSession>,
        request: ConfigGet,
    ) -> ProtocolResult<ReadData> {
        let scope = request.scope.as_deref().map(settings_scope).transpose()?;
        let mut response = ConfigResponse {
            schema_version: SCHEMA_VERSION,
            work_ledger_schema: self.ledger_schema().await?,
            version: 0,
            values: Default::default(),
        };
        if let Some(session) = session {
            let settings = session.settings_manager();
            let version_scope = scope.unwrap_or(SettingsScope::Global);
            let fingerprint = settings
                .fingerprint_of_file(version_scope)
                .map_err(settings_error)?;
            for (key, path) in SETTINGS {
                if request
                    .key
                    .as_deref()
                    .is_some_and(|requested| requested != key)
                {
                    continue;
                }
                let setting = match scope {
                    Some(scope) => settings.get_key_info(path, Some(scope)).value,
                    None if key == "auto_compaction" => {
                        Some(json!(settings.get_compaction_enabled()))
                    }
                    None => Some(json!(settings.get_retry_enabled())),
                };
                if let Some(setting) = setting.filter(Value::is_boolean) {
                    response.values.insert(key.into(), setting);
                }
            }
            // Opt-in projection only. The ordinary config.get wire shape and
            // administrative write capabilities remain unchanged.
            if request.key.as_deref() == Some("editor") && scope.is_none() {
                response.values.insert(
                    "editor".into(),
                    descriptors(
                        &settings,
                        session.permission_mode(),
                        session.plan_state().plan_mode,
                    ),
                );
            }
            let actual = settings
                .fingerprint_of_file(version_scope)
                .map_err(settings_error)?;
            if fingerprint != actual {
                return Err(version_conflict(actual.as_deref()));
            }
            response.version = version(fingerprint.as_deref());
        }
        Ok(ReadData::View(value(response)?))
    }

    pub(super) fn set_config(
        &self,
        request: ConfigSet,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let scope = settings_scope(&request.scope)?;
        let (_, path) = SETTINGS
            .iter()
            .find(|(key, _)| *key == request.key)
            .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
        if !request.value.is_boolean() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let settings = self.session()?.settings_manager();
        let fingerprint = settings
            .fingerprint_of_file(scope)
            .map_err(settings_error)?;
        if request
            .expected_version
            .is_some_and(|expected| expected != version(fingerprint.as_deref()))
        {
            return Err(version_conflict(fingerprint.as_deref()));
        }
        let expectation = fingerprint.map_or(
            FingerprintExpectation::Absent,
            FingerprintExpectation::Sha256,
        );
        check_cancelled(context.cancellation)?;
        let outcome = settings
            .set_value(scope, path, request.value, &expectation)
            .map_err(settings_error)?;
        let version = version(outcome.fingerprint.as_deref());
        let result = value(VersionApplied { version })?;
        let fact = if outcome.modified {
            Some(Fact {
                event_type: "config.changed",
                work: None,
                payload: value(ConfigChanged {
                    scope: request.scope,
                    key: request.key,
                    version,
                })?,
            })
        } else {
            None
        };
        Ok(Mutation { result, fact })
    }
}

fn settings_scope(scope: &str) -> ProtocolResult<SettingsScope> {
    match scope {
        "global" => Ok(SettingsScope::Global),
        "project" => Ok(SettingsScope::Project),
        "local" => Ok(SettingsScope::Local),
        _ => Err(wire_error(ErrorCode::InvalidParams)),
    }
}

fn version_conflict(fingerprint: Option<&str>) -> ProtocolError {
    ProtocolError::with_data(
        ErrorCode::Conflict,
        json!({"version": version(fingerprint)}),
    )
}

fn settings_error(error: SettingsValueError) -> ProtocolError {
    if let Some(actual) = error.conflict_actual_fingerprint() {
        return version_conflict(actual);
    }
    if error.message() == PROJECT_NOT_TRUSTED_WRITE_MESSAGE {
        return wire_error(ErrorCode::CapabilityDenied);
    }
    wire_error(ErrorCode::InvalidParams)
}
