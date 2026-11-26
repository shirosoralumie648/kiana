//! Profile discovery and inheritance over the raw configuration layers.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::env::source_is_trusted;
use super::key_path::child_key_path;
use super::layers::{ConfigLayerSource, ConfigLayers, merge_profile_overlay, ordered_layers};
use super::migrations::migrate_settings;
use super::strict::{SettingsRecord, StrictDiagnostic, StrictDiagnosticKind};

const MAX_PROFILE_DEPTH: usize = 8;

/// The source of a profile selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileSelectorOrigin {
    Flag,
    Env,
}

/// The requested profile and how it was selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSelector {
    pub name: String,
    pub origin: ProfileSelectorOrigin,
}

impl ProfileSelector {
    /// An explicit flag takes precedence over a nonempty environment value.
    pub fn from_inputs(flag: Option<String>, env: Option<String>) -> Option<Self> {
        if let Some(name) = flag {
            return Some(Self {
                name,
                origin: ProfileSelectorOrigin::Flag,
            });
        }
        env.filter(|name| !name.is_empty()).map(|name| Self {
            name,
            origin: ProfileSelectorOrigin::Env,
        })
    }
}

/// The winning raw definition of a named profile.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileEntry {
    pub value: Value,
    pub defined_in: ConfigLayerSource,
    pub path: Option<PathBuf>,
}

/// The selected settings and metadata after inheritance.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedProfile {
    pub name: String,
    pub value: Value,
    pub defined_in: ConfigLayerSource,
    pub path: Option<PathBuf>,
    pub diagnostics: Vec<StrictDiagnostic>,
    pub(super) env_defined_in: HashMap<String, ConfigLayerSource>,
    pub(super) default_tools_start_from_empty: bool,
}

/// A selection or inheritance error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("unknown profile {0:?}")]
    UnknownProfile(String),
    #[error("profile extends unknown profile: {name:?} (from {from:?})")]
    UnknownParent { name: String, from: String },
    #[error("profile extends cycle: {}", .0.join(" -> "))]
    Cycle(Vec<String>),
    #[error("profile extends depth exceeds {MAX_PROFILE_DEPTH}: {}", .0.join(" -> "))]
    Depth(Vec<String>),
    #[error("profile {0:?} must be an object")]
    InvalidBody(String),
    #[error("profile extends must be a string or an array of strings (from {0:?})")]
    InvalidExtends(String),
}

/// One raw definition per profile name, with whole entries replaced by later layers.
#[derive(Debug, Default)]
pub struct ProfileCatalog {
    entries: HashMap<String, ProfileEntry>,
}

impl ProfileCatalog {
    /// Inspect each layer's raw profile definitions in merge order.
    pub fn from_layers(layers: &ConfigLayers) -> Self {
        let mut catalog = Self::default();
        for layer in ordered_layers(layers.layers()) {
            if let Some(entries) = layer.value.get("profiles").and_then(Value::as_object) {
                for (name, value) in entries {
                    catalog.entries.insert(
                        name.clone(),
                        ProfileEntry {
                            value: value.clone(),
                            defined_in: layer.source,
                            path: layer.path.clone(),
                        },
                    );
                }
            }
        }
        catalog
    }

    /// Resolve parents in declaration order, then apply the selected profile.
    pub fn resolve_profile(&self, name: &str) -> Result<ResolvedProfile, ProfileError> {
        let (name, entry) = self
            .entries
            .get_key_value(name)
            .ok_or_else(|| ProfileError::UnknownProfile(name.to_owned()))?;
        let mut resolver = ProfileResolver {
            catalog: self,
            chain: Vec::new(),
            cache: HashMap::new(),
            diagnosed: HashSet::new(),
            diagnostics: Vec::new(),
        };
        let resolved = resolver.resolve(name)?;
        Ok(ResolvedProfile {
            name: name.clone(),
            value: resolved.value,
            defined_in: entry.defined_in,
            path: entry.path.clone(),
            diagnostics: resolver.diagnostics,
            env_defined_in: resolved.env_defined_in,
            default_tools_start_from_empty: resolved.default_tools_start_from_empty,
        })
    }
}

struct ProfileResolver<'a> {
    catalog: &'a ProfileCatalog,
    chain: Vec<&'a str>,
    // A subtree that fits at one depth may be too deep under another parent.
    cache: HashMap<(&'a str, usize), ProfileOverlay>,
    diagnosed: HashSet<&'a str>,
    diagnostics: Vec<StrictDiagnostic>,
}

#[derive(Clone)]
struct ProfileOverlay {
    value: Value,
    env_defined_in: HashMap<String, ConfigLayerSource>,
    default_tools_start_from_empty: bool,
}

impl<'a> ProfileResolver<'a> {
    fn resolve(&mut self, name: &'a str) -> Result<ProfileOverlay, ProfileError> {
        if let Some(start) = self.chain.iter().position(|current| *current == name) {
            return Err(ProfileError::Cycle(
                self.chain[start..]
                    .iter()
                    .copied()
                    .chain([name])
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        let depth = self.chain.len() + 1;
        if depth > MAX_PROFILE_DEPTH {
            return Err(ProfileError::Depth(
                self.chain
                    .iter()
                    .copied()
                    .chain([name])
                    .map(str::to_owned)
                    .collect(),
            ));
        }
        if let Some(value) = self.cache.get(&(name, depth)) {
            return Ok(value.clone());
        }

        let entry = &self.catalog.entries[name];
        let body = entry
            .value
            .as_object()
            .ok_or_else(|| ProfileError::InvalidBody(name.to_owned()))?;
        let parents = match body.get("extends") {
            None => &[],
            Some(extends @ Value::String(_)) => std::slice::from_ref(extends),
            Some(Value::Array(parents)) => parents.as_slice(),
            Some(_) => return Err(ProfileError::InvalidExtends(name.to_owned())),
        };

        self.chain.push(name);
        let mut value = Value::Object(Map::new());
        let mut env_defined_in = HashMap::new();
        let mut default_tools_start_from_empty = false;
        for parent in parents {
            let parent = parent
                .as_str()
                .ok_or_else(|| ProfileError::InvalidExtends(name.to_owned()))?;
            if !self.catalog.entries.contains_key(parent) {
                return Err(ProfileError::UnknownParent {
                    name: parent.to_owned(),
                    from: name.to_owned(),
                });
            }
            let parent = self.resolve(parent)?;
            merge_profile_overlay(
                &mut value,
                &parent.value,
                &mut default_tools_start_from_empty,
                parent.default_tools_start_from_empty,
            );
            env_defined_in.extend(parent.env_defined_in);
        }
        self.chain.pop();

        let mut body = body.clone();
        body.shift_remove("extends");
        let first_visit = self.diagnosed.insert(name);
        for key in ["profiles", "$schema", "settingsVersion"] {
            if body.shift_remove(key).is_some() && first_visit {
                let path = child_key_path(&child_key_path("profiles", name), key);
                self.diagnostics.push(StrictDiagnostic::new(
                    entry
                        .path
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("<memory>")),
                    path,
                    StrictDiagnosticKind::ProfileForbiddenKey,
                    format!("ignored forbidden profile key {key:?}"),
                ));
            }
        }
        let mut own = Value::Object(body);
        migrate_settings(&mut own).expect("a profile body has been checked to be an object");
        merge_profile_overlay(&mut value, &own, &mut default_tools_start_from_empty, false);
        if let Some(entries) = own
            .get("env")
            .cloned()
            .and_then(|env| SettingsRecord::Env.normalize(env))
        {
            env_defined_in.extend(
                entries
                    .into_iter()
                    .map(|(name, _)| (name, entry.defined_in)),
            );
        }
        // An untrusted profile also controls which parents contribute entries.
        if !source_is_trusted(entry.defined_in) {
            for source in env_defined_in.values_mut() {
                *source = entry.defined_in;
            }
        }
        let resolved = ProfileOverlay {
            value,
            env_defined_in,
            default_tools_start_from_empty,
        };
        self.cache.insert((name, depth), resolved.clone());
        Ok(resolved)
    }
}
