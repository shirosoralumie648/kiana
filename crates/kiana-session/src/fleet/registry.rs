//! Fleet role discovery and editing. Workspace trust is supplied by the session host.

mod definition;
mod storage;

use std::collections::{BTreeMap, btree_map::Entry};
use std::io;
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{LockError, LockGuard};
use kiana_config::settings::SettingsManager;

pub use definition::{RoleDefinition, RoleHarness};

/// Role layers in ascending precedence. Native workspace roles override Claude imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoleSource {
    Builtin,
    User,
    Claude,
    Project,
}

/// Write target for a role edit. Built-in roles and compatibility imports are read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleScope {
    User,
    Project,
}

impl RoleScope {
    fn source(self) -> RoleSource {
        match self {
            Self::User => RoleSource::User,
            Self::Project => RoleSource::Project,
        }
    }
}

/// A fully resolved role with its storage provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleEntry {
    pub role: RoleDefinition,
    pub source: RoleSource,
    pub path: Option<PathBuf>,
}

/// A role or directory that failed to load. Other valid roles remain available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDiagnostic {
    pub path: PathBuf,
    pub message: String,
}

/// Role configuration or storage errors returned by the registry.
#[derive(Debug, thiserror::Error)]
pub enum RoleRegistryError {
    #[error("workspace trust is required to edit project roles")]
    UntrustedWorkspace,
    #[error("no user agent directory is available")]
    UserDirectoryUnavailable,
    #[error("invalid role definition: {0}")]
    InvalidRole(String),
    #[error("role {0:?} already exists in the requested scope")]
    AlreadyExists(String),
    #[error("role {0:?} was not found in the requested scope")]
    NotFound(String),
    #[error("more than one file defines role {id:?} in the requested scope")]
    Ambiguous { id: String },
    #[error("could not acquire role registry lock {path}: {source}")]
    Lock {
        path: PathBuf,
        #[source]
        source: LockError,
    },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl RoleRegistryError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

/// Roles refresh on lookup, including edits that preserve a file's size or modification time.
/// The host owns the trust decision and can update it without replacing the registry.
#[derive(Debug)]
pub struct RoleRegistry {
    workspace: PathBuf,
    user_agent_dir: Option<PathBuf>,
    workspace_trusted: bool,
    session_trust: Option<SettingsManager>,
    layers: BTreeMap<RoleSource, BTreeMap<String, RoleEntry>>,
    duplicates: Vec<(RoleSource, String)>,
    diagnostics: Vec<RoleDiagnostic>,
}

impl RoleRegistry {
    /// Use an explicit directory for the user role layer, independent of the workspace.
    pub fn new(
        workspace: impl Into<PathBuf>,
        user_agent_dir: impl Into<PathBuf>,
        workspace_trusted: bool,
    ) -> Self {
        Self::with_user_directory(
            workspace.into(),
            Some(user_agent_dir.into()),
            workspace_trusted,
        )
    }

    /// Use the standard `~/.kiana/agents` user role directory.
    pub fn for_workspace(workspace: impl Into<PathBuf>, workspace_trusted: bool) -> Self {
        let user_agent_dir = std::env::home_dir().map(|home| home.join(".kiana/agents"));
        Self::with_user_directory(workspace.into(), user_agent_dir, workspace_trusted)
    }

    fn with_user_directory(
        workspace: PathBuf,
        user_agent_dir: Option<PathBuf>,
        workspace_trusted: bool,
    ) -> Self {
        Self {
            workspace: workspace.canonicalize().unwrap_or(workspace),
            user_agent_dir,
            workspace_trusted,
            session_trust: None,
            layers: BTreeMap::new(),
            duplicates: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Consult the session's current project trust before every lookup and edit.
    /// The local trust setting can restrict access independently of the session.
    pub fn with_session_trust(mut self, settings: SettingsManager) -> Self {
        self.session_trust = Some(settings);
        self
    }

    /// Updates whether project-defined roles can participate in discovery.
    pub fn set_workspace_trusted(&mut self, trusted: bool) {
        self.workspace_trusted = trusted;
        self.reload();
    }

    fn project_trusted(&self) -> bool {
        self.workspace_trusted
            && self
                .session_trust
                .as_ref()
                .is_none_or(SettingsManager::is_project_trusted)
    }

    /// Refresh all role layers and replace the most recent diagnostics.
    pub fn reload(&mut self) {
        self.layers.clear();
        self.duplicates.clear();
        self.diagnostics.clear();
        for role in definition::builtin_roles() {
            self.insert(RoleSource::Builtin, None, role);
        }
        if let Some(directory) = self.user_agent_dir.clone() {
            self.load_layer(RoleSource::User, &directory);
        }
        if self.project_trusted() {
            for (source, directory) in [
                (RoleSource::Claude, ".claude"),
                (RoleSource::Project, ".kiana"),
            ] {
                let workspace = self.workspace.clone();
                match storage::project_directory(&workspace, directory, false) {
                    Ok(path) => self.load_layer(source, &path),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => self.warn(&workspace.join(directory).join("agents"), error),
                }
            }
        }
    }

    /// Resolves a role identifier to its effective definition.
    pub fn get(&mut self, id: &str) -> Option<RoleDefinition> {
        self.resolve(id).map(|entry| entry.role)
    }

    /// Resolves a role identifier together with its source.
    pub fn resolve(&mut self, id: &str) -> Option<RoleEntry> {
        self.reload();
        self.layers
            .values()
            .rev()
            .find_map(|layer| layer.get(id).cloned())
    }

    /// List the effective roles in ID order.
    pub fn list(&mut self) -> Vec<RoleEntry> {
        self.reload();
        let mut roles = BTreeMap::new();
        for layer in self.layers.values() {
            roles.extend(layer.iter());
        }
        roles.into_values().cloned().collect()
    }

    /// Returns diagnostics from the latest role discovery pass.
    pub fn diagnostics(&self) -> &[RoleDiagnostic] {
        &self.diagnostics
    }

    /// Create a project Markdown role or user JSON role. A higher layer may shadow it.
    pub fn create(
        &mut self,
        scope: RoleScope,
        role: &RoleDefinition,
    ) -> Result<PathBuf, RoleRegistryError> {
        role.validate()?;
        let directory = self.write_directory(scope, true)?;
        let _lock = storage::lock(&directory)?;
        self.reload();
        self.check_scope(scope)?;
        if self.layer_entry(scope, &role.id).is_some() {
            return Err(RoleRegistryError::AlreadyExists(role.id.clone()));
        }
        let extension = match scope {
            RoleScope::User => "json",
            RoleScope::Project => "md",
        };
        let path = directory.join(format!("{}.{extension}", role.id));
        let encoded = storage::encode(&path, role)?;
        storage::create_role(&path, &encoded).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                RoleRegistryError::AlreadyExists(role.id.clone())
            } else {
                RoleRegistryError::io(&path, error)
            }
        })?;
        self.reload();
        Ok(path)
    }

    /// Replace an existing native role in its current file and format.
    pub fn update(
        &mut self,
        scope: RoleScope,
        role: &RoleDefinition,
    ) -> Result<PathBuf, RoleRegistryError> {
        role.validate()?;
        let (path, _lock) = self.edit_path(scope, &role.id)?;
        let encoded = storage::encode(&path, role)?;
        storage::replace_role(&path, &encoded, scope)
            .map_err(|error| RoleRegistryError::io(&path, error))?;
        self.reload();
        Ok(path)
    }

    /// Remove a role from the chosen scope. A lower layer with the same ID becomes visible.
    pub fn delete(&mut self, scope: RoleScope, id: &str) -> Result<(), RoleRegistryError> {
        let (path, _lock) = self.edit_path(scope, id)?;
        std::fs::remove_file(&path).map_err(|error| RoleRegistryError::io(&path, error))?;
        self.reload();
        Ok(())
    }

    fn edit_path(
        &mut self,
        scope: RoleScope,
        id: &str,
    ) -> Result<(PathBuf, LockGuard), RoleRegistryError> {
        let directory = self
            .write_directory(scope, false)
            .map_err(|error| match error {
                RoleRegistryError::Io { source, .. }
                    if source.kind() == io::ErrorKind::NotFound =>
                {
                    RoleRegistryError::NotFound(id.to_owned())
                }
                error => error,
            })?;
        let lock = storage::lock(&directory)?;
        self.reload();
        self.check_scope(scope)?;
        if self
            .duplicates
            .iter()
            .any(|(source, duplicate)| *source == scope.source() && duplicate == id)
        {
            return Err(RoleRegistryError::Ambiguous { id: id.to_owned() });
        }
        let path = self
            .layer_entry(scope, id)
            .and_then(|entry| entry.path.as_ref())
            .ok_or_else(|| RoleRegistryError::NotFound(id.to_owned()))?;
        if path.parent() != Some(directory.as_path()) {
            return Err(RoleRegistryError::io(
                path,
                io::Error::new(io::ErrorKind::PermissionDenied, "role directory changed"),
            ));
        }
        Ok((path.clone(), lock))
    }

    fn check_scope(&self, scope: RoleScope) -> Result<(), RoleRegistryError> {
        match scope {
            RoleScope::Project if !self.project_trusted() => {
                Err(RoleRegistryError::UntrustedWorkspace)
            }
            RoleScope::User if self.user_agent_dir.is_none() => {
                Err(RoleRegistryError::UserDirectoryUnavailable)
            }
            _ => Ok(()),
        }
    }

    fn write_directory(
        &self,
        scope: RoleScope,
        create: bool,
    ) -> Result<PathBuf, RoleRegistryError> {
        self.check_scope(scope)?;
        match scope {
            RoleScope::User => {
                let path = self
                    .user_agent_dir
                    .as_ref()
                    .ok_or(RoleRegistryError::UserDirectoryUnavailable)?;
                if create {
                    std::fs::create_dir_all(path)
                        .map_err(|error| RoleRegistryError::io(path, error))?;
                }
                path.canonicalize()
                    .map_err(|error| RoleRegistryError::io(path, error))
            }
            RoleScope::Project => storage::project_directory(&self.workspace, ".kiana", create)
                .map_err(|error| {
                    RoleRegistryError::io(&self.workspace.join(".kiana/agents"), error)
                }),
        }
    }

    fn layer_entry(&self, scope: RoleScope, id: &str) -> Option<&RoleEntry> {
        self.layers.get(&scope.source())?.get(id)
    }

    fn load_layer(&mut self, source: RoleSource, path: &Path) {
        let (paths, diagnostics) = storage::role_paths(source, path);
        self.diagnostics.extend(diagnostics);
        for path in paths {
            match storage::read_role(source, &path) {
                Ok(role) => self.insert(source, Some(path), role),
                Err(error) => self.warn(&path, error),
            }
        }
    }

    fn insert(&mut self, source: RoleSource, path: Option<PathBuf>, role: RoleDefinition) {
        match self
            .layers
            .entry(source)
            .or_default()
            .entry(role.id.clone())
        {
            Entry::Vacant(entry) => {
                entry.insert(RoleEntry { role, source, path });
            }
            Entry::Occupied(entry) => {
                let first = entry.get().path.as_deref().map(Path::display);
                let message = match first {
                    Some(first) => {
                        format!("duplicate role {:?} already loaded from {first}", role.id)
                    }
                    None => format!("duplicate role {:?}", role.id),
                };
                self.duplicates.push((source, role.id));
                if let Some(path) = path {
                    self.warn(&path, message);
                }
            }
        }
    }

    fn warn(&mut self, path: &Path, message: impl ToString) {
        self.diagnostics.push(RoleDiagnostic {
            path: path.to_owned(),
            message: message.to_string(),
        });
    }
}
