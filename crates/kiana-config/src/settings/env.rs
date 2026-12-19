//! Immutable process input and the settings environment selected for one session.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;

use indexmap::IndexMap;
use tokio_util::sync::CancellationToken;

use crate::resolve_config_value::{
    CommandExecutionPolicy, ConfigEnv, get_config_value_env_var_names, is_command_config_value,
    resolve_config_value, resolve_config_value_async,
};

use super::env_registry::{EnvAliasResolver, EnvClass};
use super::key_path::child_key_path;
use super::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, ordered_layers};
use super::strict::{SettingsRecord, StrictDiagnostic, StrictDiagnosticKind};

const RESERVED_NAMES: &[&str] = &[
    "KIANA_SESSION_ID",
    "KIANA_SESSION_FILE",
    "KIANA_PROVIDER",
    "KIANA_MODEL",
    "KIANA_REASONING_LEVEL",
    "KIANA_INTERNAL_DISPATCH_LIMITS",
];

const UNTRUSTED_DENIED_NAMES: &[&str] = &[
    // Executable lookup, startup files, and interpreter configuration.
    "PATH",
    "PATHEXT",
    "BASH_ENV",
    "ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "IFS",
    "CDPATH",
    "COMSPEC",
    "SHELL",
    "HOME",
    "USERPROFILE",
    "PYTHONHOME",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "RUBYLIB",
    "RUBYOPT",
    "PERL5LIB",
    "PERL5OPT",
    "PHP_INI_SCAN_DIR",
    // Proxies and certificate trust.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "FTP_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "GIT_SSL_NO_VERIFY",
    // Credentials and provider routing.
    "API_KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "CREDENTIAL",
    "CREDENTIALS",
    "DATABASE_URL",
    "REDIS_URL",
    "MONGODB_URI",
    "DOCKER_AUTH_CONFIG",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "SSH_AUTH_SOCK",
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_BEARER_TOKEN_BEDROCK",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "CLOUD_ML_REGION",
];

const UNTRUSTED_DENIED_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "BASH_FUNC_",
    "GIT_CONFIG_",
    "KIANA_",
    "NODE_",
    "OTEL_",
    "CLAUDE_CODE_",
    "ANTHROPIC_",
    "OPENAI_",
    "AZURE_OPENAI_",
    "VERTEX_REGION_CLAUDE_",
];

// Match the credential name patterns used to scrub the inherited bash environment.
const UNTRUSTED_CREDENTIAL_FRAGMENTS: &[&str] =
    &["_KEY", "_TOKEN", "_SECRET", "_PASSWORD", "_CREDENTIAL"];

const UNTRUSTED_DENIED_SUFFIXES: &[&str] = &["_BASE_URL", "_API_BASE"];

/// Immutable UTF-8 environment used by configuration and its consumers.
#[derive(Clone, Default)]
pub struct EnvSnapshot(ConfigEnv);

impl EnvSnapshot {
    /// Capture variables representable as UTF-8 names and values.
    pub fn from_process() -> Self {
        Self::from_map(
            std::env::vars_os()
                .filter_map(|(name, value)| {
                    Some((name.into_string().ok()?, value.into_string().ok()?))
                })
                .collect(),
        )
    }

    /// Use an explicit environment snapshot.
    pub fn from_map(variables: ConfigEnv) -> Self {
        Self(variables)
    }

    /// Get a captured value, preserving the distinction between empty and absent.
    pub fn get(&self, name: &str) -> Option<&str> {
        let value = self.0.get(name).map(String::as_str);
        #[cfg(windows)]
        let value = value.or_else(|| {
            self.iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        });
        value
    }

    /// Iterate over captured names and values.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

/// Settings variables and provenance, resolved before starting session consumers.
#[derive(Clone, Default)]
pub struct EffectiveEnv {
    variables: ConfigEnv,
    child_overrides: IndexMap<String, Option<String>>,
    origins: IndexMap<String, ConfigLayerSource>,
    diagnostics: Vec<StrictDiagnostic>,
    trusted: HashSet<String>,
}

struct EnvCandidate<'a> {
    layer: &'a ConfigLayer,
    config: String,
    trusted: bool,
    command_policy: CommandExecutionPolicy,
}

impl EffectiveEnv {
    /// Resolve literals and templates when the caller does not await helpers.
    pub fn from_layers(
        layers: &ConfigLayers,
        profile_defined_in: Option<ConfigLayerSource>,
        snapshot: &EnvSnapshot,
    ) -> Self {
        let (mut effective, candidates) = Self::candidates(layers, profile_defined_in);
        for (name, candidate) in candidates {
            if is_command_config_value(&candidate.config) {
                effective.warn(
                    candidate.layer,
                    &name,
                    "command templates require asynchronous resolution",
                );
                continue;
            }
            let value = resolve_config_value(&candidate.config, Some(&snapshot.0));
            effective.apply_candidate(name, candidate, value);
        }
        effective
    }

    /// Resolve the selected environment asynchronously, including trusted helpers.
    pub async fn from_layers_async(
        layers: &ConfigLayers,
        profile_defined_in: Option<ConfigLayerSource>,
        snapshot: &EnvSnapshot,
        cancellation: Option<&CancellationToken>,
    ) -> Self {
        let (mut effective, candidates) = Self::candidates(layers, profile_defined_in);
        for (name, candidate) in candidates {
            let value = resolve_config_value_async(
                &candidate.config,
                Some(&snapshot.0),
                candidate.command_policy,
                cancellation,
            )
            .await;
            effective.apply_candidate(name, candidate, value);
        }
        effective
    }

    fn candidates(
        layers: &ConfigLayers,
        profile_defined_in: Option<ConfigLayerSource>,
    ) -> (Self, IndexMap<String, EnvCandidate<'_>>) {
        let mut effective = Self::default();
        let mut candidates = IndexMap::new();
        let mut aliases = EnvAliasResolver::default();
        for layer in ordered_layers(layers.layers()) {
            if layer.field_error_count() != 0 {
                continue;
            }
            let Some(entries) = layer
                .value
                .get("env")
                .cloned()
                .and_then(|env| SettingsRecord::Env.normalize(env))
            else {
                continue;
            };
            for (name, value) in entries {
                // Treat case variants the same so Windows cannot reintroduce a hard switch.
                let (spec, alias_warning) = aliases.resolve(&name.to_ascii_uppercase());
                if let Some(warning) = alias_warning {
                    effective.diagnostics.push(StrictDiagnostic::new(
                        layer
                            .path
                            .clone()
                            .unwrap_or_else(|| PathBuf::from("<memory>")),
                        child_key_path("env", &name),
                        StrictDiagnosticKind::DeprecatedKey,
                        warning,
                    ));
                }
                if spec.is_some_and(|spec| spec.class == EnvClass::B) {
                    effective.warn(
                        layer,
                        &name,
                        "B-class environment switches can only be set in the process environment",
                    );
                    continue;
                }
                let value = value
                    .as_str()
                    .expect("env record normalization yields strings");
                let trusted = if layer.source == ConfigLayerSource::Profile {
                    profile_defined_in.is_some_and(source_is_trusted)
                        && layer
                            .profile_env_defined_in
                            .get(&name)
                            .is_none_or(|source| source_is_trusted(*source))
                } else {
                    source_is_trusted(layer.source)
                };

                // The settings syntax also accepts `$!command`; keep the shared resolver's
                // `$!` escape unchanged outside this boundary.
                let config = if value.starts_with("$!") {
                    &value[1..]
                } else {
                    value
                };
                let source = if layer.source == ConfigLayerSource::Profile {
                    profile_defined_in
                        .filter(|source| {
                            CommandExecutionPolicy::for_source(*source).allows_commands()
                        })
                        .map(|source| {
                            layer
                                .profile_env_defined_in
                                .get(&name)
                                .copied()
                                .unwrap_or(source)
                        })
                } else {
                    Some(layer.source)
                };
                let command_policy = source
                    .map(CommandExecutionPolicy::for_source)
                    .unwrap_or_default();
                let reason = if RESERVED_NAMES
                    .iter()
                    .any(|reserved| reserved.eq_ignore_ascii_case(&name))
                {
                    Some("the name is reserved for session metadata")
                } else if !trusted && untrusted_denied(&name) {
                    Some("this name is restricted to trusted settings sources")
                } else if is_command_config_value(config) && !command_policy.allows_commands() {
                    Some("command templates require a trusted settings source")
                } else if !trusted
                    && get_config_value_env_var_names(config)
                        .iter()
                        .any(|name| untrusted_denied(name))
                {
                    Some("the template refers to a restricted environment variable")
                } else if config.contains('\0') {
                    Some("the value contains a NUL character")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    effective.warn(layer, &name, reason);
                } else {
                    candidates.insert(
                        name,
                        EnvCandidate {
                            layer,
                            config: config.to_owned(),
                            trusted,
                            command_policy,
                        },
                    );
                }
            }
        }

        (effective, candidates)
    }

    fn apply_candidate(
        &mut self,
        name: String,
        candidate: EnvCandidate<'_>,
        value: Option<String>,
    ) {
        let Some(value) = value else {
            let reason = if is_command_config_value(&candidate.config) {
                "the command failed, returned no output, or exceeded its timeout"
            } else {
                "a template environment variable is missing"
            };
            self.warn(candidate.layer, &name, reason);
            return;
        };
        if value.contains('\0') {
            self.warn(
                candidate.layer,
                &name,
                "the resolved value contains a NUL character",
            );
            return;
        }
        self.origins
            .insert(child_key_path("env", &name), candidate.layer.source);
        if candidate.trusted {
            self.trusted.insert(name.clone());
        }
        self.variables.insert(name, value);
    }

    /// Origins indexed by settings key path, such as `env.PATH`.
    pub fn origins(&self) -> &IndexMap<String, ConfigLayerSource> {
        &self.origins
    }

    /// Diagnostics about skipped settings variables.
    pub fn diagnostics(&self) -> &[StrictDiagnostic] {
        &self.diagnostics
    }

    /// Overrides supplied to model authentication.
    pub fn auth_overlay(&self) -> ConfigEnv {
        self.variables
            .iter()
            .filter(|(name, _)| self.trusted.contains(*name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// Overrides supplied to child processes.
    pub fn child_env(&self) -> ConfigEnv {
        self.variables.clone()
    }

    /// Apply per-session additions and removals after assembling the shell environment.
    pub fn with_child_overrides(mut self, overrides: IndexMap<String, Option<String>>) -> Self {
        self.child_overrides = overrides;
        self
    }

    pub fn child_overrides(&self) -> &IndexMap<String, Option<String>> {
        &self.child_overrides
    }

    /// Display variable names, origins and byte lengths in name order.
    pub fn masked(&self) -> Vec<String> {
        let mut variables: Vec<_> = self.variables.iter().collect();
        variables.sort_unstable_by_key(|(name, _)| *name);
        variables
            .into_iter()
            .map(|(name, value)| {
                let source = self.origins[&child_key_path("env", name)];
                let name = name.escape_debug();
                format!(
                    "{name}=*** (origin={}, len={})",
                    source.as_str(),
                    value.len()
                )
            })
            .collect()
    }

    fn warn(&mut self, layer: &ConfigLayer, name: &str, reason: &str) {
        let mut diagnostic = StrictDiagnostic::new(
            layer
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("<memory>")),
            child_key_path("env", name),
            StrictDiagnosticKind::InvalidValue,
            format!(
                "ignored {} settings environment entry because {reason}",
                layer.source
            ),
        );
        diagnostic.suggestion = Some("Review the environment entry in its source settings.".into());
        self.diagnostics.push(diagnostic);
    }
}

impl fmt::Debug for EffectiveEnv {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EffectiveEnv")
            .field("variables", &self.masked())
            .field("diagnostics", &self.diagnostics)
            .finish()
    }
}

pub(super) fn source_is_trusted(source: ConfigLayerSource) -> bool {
    matches!(
        source,
        ConfigLayerSource::System
            | ConfigLayerSource::Managed
            | ConfigLayerSource::Enterprise
            | ConfigLayerSource::User
            | ConfigLayerSource::CliFlag
            | ConfigLayerSource::Session
    )
}

fn untrusted_denied(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    UNTRUSTED_DENIED_NAMES.contains(&name.as_str())
        || UNTRUSTED_DENIED_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || UNTRUSTED_DENIED_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
        || UNTRUSTED_CREDENTIAL_FRAGMENTS
            .iter()
            .any(|fragment| name.contains(fragment))
}
