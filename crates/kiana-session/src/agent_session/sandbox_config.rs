//! Resolve sandbox settings, policy limits and backend availability from one input snapshot.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use kiana_config::settings::layers::{ConfigLayerSource, ConfigLayers};
use kiana_config::settings::{
    DiagnosticKind, SandboxSettings, SettingsDiagnostic, deduplicate_diagnostics,
    parse_sandbox_value,
};
use kiana_permissions::PermissionMode;
use kiana_sandbox::{
    ExecutionPolicy, RelayedChild, SandboxCommand, SandboxDegradation, SandboxError,
    SandboxManager, SandboxPolicy, SandboxType, SpawnOptions, default_protected_subpaths,
};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

pub use kiana_config::settings::{
    SandboxBackendSetting as SandboxBackend, SandboxModeSetting as SandboxMode,
};

const MODE_KEY: &str = "sandbox.mode";
const BACKEND_KEY: &str = "sandbox.backend";
const BWRAP_KEY: &str = "sandbox.bwrapPath";
const PROTECT_KEY: &str = "sandbox.filesystem.protectDefaults";
const ROOTS_KEY: &str = "sandbox.filesystem.writableRoots";
const SUBPATHS_KEY: &str = "sandbox.filesystem.readOnlySubpaths";
const NETWORK_KEY: &str = "sandbox.network.enabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxPlatform {
    Linux,
    Macos,
    Windows,
    Other,
}

impl SandboxPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Windows => "windows",
            Self::Other => "other",
        }
    }

    pub fn current() -> Self {
        match std::env::consts::OS {
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

/// Backend capabilities. Tests can supply this snapshot without probing the host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxProbe {
    pub bwrap: Option<PathBuf>,
    pub landlock_supported: bool,
    pub seatbelt: Option<PathBuf>,
}

impl SandboxProbe {
    /// Probe the host using the caller's selected bubblewrap override and then PATH.
    pub fn probe_current(bwrap_override: Option<&Path>) -> Self {
        match SandboxPlatform::current() {
            #[cfg(target_os = "linux")]
            SandboxPlatform::Linux => {
                let path = std::env::var_os("PATH");
                let bwrap = bwrap_override
                    .map(Path::to_path_buf)
                    .into_iter()
                    .chain(
                        path.iter()
                            .flat_map(std::env::split_paths)
                            .map(|directory| directory.join("bwrap")),
                    )
                    .filter(|path| path.is_file())
                    .filter_map(|path| path.canonicalize().ok())
                    .find(|path| probe_bwrap(path));
                let landlock_supported = SandboxManager::with_type(
                    SandboxType::LinuxLandlock,
                    SandboxPolicy::read_only(),
                    "/",
                )
                .is_ok();
                Self {
                    bwrap,
                    landlock_supported,
                    seatbelt: None,
                }
            }
            SandboxPlatform::Macos => {
                let seatbelt = Path::new("/usr/bin/sandbox-exec");
                Self {
                    seatbelt: seatbelt.is_file().then(|| seatbelt.to_path_buf()),
                    ..Self::default()
                }
            }
            _ => {
                let _ = bwrap_override;
                Self::default()
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn probe_bwrap(path: &Path) -> bool {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let Some(program) = ["/bin/true", "/usr/bin/true"]
        .into_iter()
        .find(|program| Path::new(program).is_file())
    else {
        return false;
    };
    let Ok(mut child) = Command::new(path)
        .args([
            "--die-with-parent",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--unshare-user",
            "--unshare-pid",
            "--unshare-ipc",
            "--cap-drop",
            "ALL",
            "--",
            program,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxEnvSnapshot {
    pub sandbox: Option<OsString>,
    pub policy: Option<OsString>,
    pub bwrap: Option<OsString>,
}

impl SandboxEnvSnapshot {
    pub fn from_env() -> Self {
        Self {
            sandbox: std::env::var_os("KIANA_SANDBOX"),
            policy: std::env::var_os("KIANA_SANDBOX_POLICY"),
            bwrap: std::env::var_os("KIANA_BWRAP"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxSessionOverride {
    pub mode: Option<SandboxMode>,
    pub backend: Option<SandboxBackend>,
}

#[derive(Clone, Debug)]
pub struct SandboxResolveInputs {
    pub cwd: PathBuf,
    pub workspace_roots: Vec<PathBuf>,
    pub additional_roots: Vec<PathBuf>,
    pub session_override: SandboxSessionOverride,
    pub env: SandboxEnvSnapshot,
    pub platform: SandboxPlatform,
    pub probe: SandboxProbe,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxPolicyConflict {
    pub key: String,
    pub winner: ConfigLayerSource,
    pub loser: ConfigLayerSource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatusDegradation {
    pub expected: &'static str,
    pub actual: &'static str,
    #[serde(serialize_with = "serialize_status_paths")]
    pub unprotected_subpaths: Vec<PathBuf>,
}

fn serialize_status_paths<S: Serializer>(
    paths: &[PathBuf],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(paths.iter().map(|path| path.to_string_lossy()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatus {
    pub available: bool,
    pub backend: &'static str,
    pub degradation: Option<SandboxStatusDegradation>,
    pub mode: &'static str,
    pub platform: &'static str,
    pub reason: Option<String>,
    pub requested_backend: &'static str,
    pub requested_mode: &'static str,
}

impl SandboxStatus {
    pub fn to_canonical_json(&self) -> String {
        let value = serde_json::to_value(self).expect("sandbox status is JSON serializable");
        kiana_json::stringify(&kiana_json::sort_js_keys(&value))
    }
}

#[derive(Clone, Debug)]
pub struct SandboxResolution {
    pub policy: SandboxPolicy,
    pub execution_policy: ExecutionPolicy,
    pub manager: ResolvedSandboxManager,
    pub status: SandboxStatus,
    pub origins: IndexMap<String, ConfigLayerSource>,
    pub policy_conflicts: Vec<SandboxPolicyConflict>,
    pub diagnostics: Vec<SettingsDiagnostic>,
    pub explicit_config: bool,
}

#[derive(Clone, Debug)]
enum SelectedBackend {
    Disabled { explicit: bool },
    Bubblewrap(PathBuf),
    Landlock { degraded: bool },
    Seatbelt(PathBuf),
    Unavailable(String),
    Unsupported { name: &'static str, reason: String },
}

/// A backend selection bound to the resolved policy. Launches use the native manager
/// only when its current API can honor that selection.
#[derive(Clone, Debug)]
pub struct ResolvedSandboxManager {
    policy: SandboxPolicy,
    cwd: PathBuf,
    backend: SelectedBackend,
    degradation: Option<SandboxDegradation>,
}

impl ResolvedSandboxManager {
    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn sandbox_type(&self) -> SandboxType {
        match self.backend {
            SelectedBackend::Bubblewrap(_) => SandboxType::LinuxBubblewrap,
            SelectedBackend::Landlock { .. } => SandboxType::LinuxLandlock,
            SelectedBackend::Seatbelt(_) => SandboxType::MacosSeatbelt,
            _ => SandboxType::None,
        }
    }

    /// Availability according to the supplied probe snapshot.
    pub fn is_available(&self) -> bool {
        self.unavailable_reason().is_none()
    }

    pub fn explicitly_disabled(&self) -> bool {
        matches!(self.backend, SelectedBackend::Disabled { explicit: true })
    }

    pub fn enforces_read_only_subpaths(&self) -> bool {
        matches!(
            self.backend,
            SelectedBackend::Bubblewrap(_) | SelectedBackend::Seatbelt(_)
        )
    }

    pub fn degradation(&self) -> Option<&SandboxDegradation> {
        self.degradation.as_ref()
    }

    fn unavailable_reason(&self) -> Option<&str> {
        match &self.backend {
            SelectedBackend::Unavailable(reason) | SelectedBackend::Unsupported { reason, .. } => {
                Some(reason)
            }
            _ => None,
        }
    }

    /// Construct an executable manager through the current sandbox crate API.
    pub fn native_manager(&self) -> Result<SandboxManager, SandboxError> {
        let unavailable = |reason: String| SandboxError::Unavailable {
            policy: self.policy.label(),
            reason,
        };
        match &self.backend {
            SelectedBackend::Unavailable(reason) => return Err(unavailable(reason.clone())),
            SelectedBackend::Unsupported { name, .. } => {
                return Err(SandboxError::Unsupported(name));
            }
            SelectedBackend::Seatbelt(path) => {
                // S5 will supply the constructor for an already selected Seatbelt executable.
                return Err(unavailable(format!(
                    "Seatbelt at {} requires the Seatbelt runtime",
                    path.display()
                )));
            }
            _ => {}
        }

        let manager =
            SandboxManager::with_type(self.sandbox_type(), self.policy.clone(), self.cwd.clone())?;
        if let SelectedBackend::Bubblewrap(expected) = &self.backend {
            // The current native constructor probes again without accepting a path.
            let actual = manager.wrap_command("/bin/true", &[])?.program;
            if Path::new(&actual) != expected {
                return Err(unavailable(format!(
                    "resolved bubblewrap path {} differs from native path {actual}",
                    expected.display()
                )));
            }
        }
        Ok(manager)
    }

    pub fn wrap_command(
        &self,
        program: &str,
        args: &[String],
    ) -> Result<SandboxCommand, SandboxError> {
        self.native_manager()?.wrap_command(program, args)
    }

    pub fn spawn(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
    ) -> Result<tokio::process::Child, SandboxError> {
        self.native_manager()?.spawn(program, args, options)
    }

    pub fn spawn_relayed(
        &self,
        program: &str,
        args: &[String],
        options: &SpawnOptions,
    ) -> Result<RelayedChild, SandboxError> {
        self.native_manager()?.spawn_relayed(program, args, options)
    }
}

pub fn resolve_sandbox(
    layers: &ConfigLayers,
    permission: PermissionMode,
    inputs: &SandboxResolveInputs,
) -> SandboxResolution {
    let cwd = std::path::absolute(&inputs.cwd).unwrap_or_else(|_| inputs.cwd.clone());
    let mut diagnostics = Vec::new();
    let mut origins = IndexMap::new();
    let (mut settings, merge_error) = match layers.resolve() {
        Ok(merged) => {
            origins.extend(
                merged
                    .origins()
                    .iter()
                    .filter(|(key, _)| key.as_str() == "sandbox" || key.starts_with("sandbox."))
                    .map(|(key, source)| (key.clone(), *source)),
            );
            for key in [ROOTS_KEY, SUBPATHS_KEY] {
                if let Some(source) = merged.origin(key) {
                    origins.insert(key.to_owned(), source);
                }
            }
            let (settings, validation) = parse_sandbox_value(merged.value().get("sandbox"));
            diagnostics.extend(validation);
            (settings, None)
        }
        Err(error) => {
            let reason = format!("sandbox configuration could not be merged: {error}");
            report(&mut diagnostics, DiagnosticKind::Error, reason.clone());
            (SandboxSettings::default(), Some(reason))
        }
    };

    let mut explicit_config =
        inputs.session_override.mode.is_some() || inputs.session_override.backend.is_some();
    let mut ordered = layers.layers().iter().collect::<Vec<_>>();
    ordered.sort_by_key(|layer| layer.source.precedence());
    let mut declarations = Vec::new();
    for layer in ordered {
        if let Some(value) = layer.value.get("sandbox") {
            explicit_config = true;
            diagnostics.extend(parse_sandbox_value(Some(value)).1);
            declarations.push((layer.source, value));
        }
    }

    let mut policy_conflicts = Vec::new();
    let mut restrictions = Restrictions {
        origins: &mut origins,
        conflicts: &mut policy_conflicts,
        diagnostics: &mut diagnostics,
    };
    let requested_mode = restrictions.mode(
        settings.mode,
        &declarations,
        inputs.session_override.mode,
        permission,
    );
    let mut requested_backend = restrictions.backend(
        settings.backend,
        &declarations,
        inputs.session_override.backend,
    );
    let mut mode = effective_mode(requested_mode, permission, &mut diagnostics);
    let mut backend = requested_backend;
    if backend == SandboxBackend::None && mode != SandboxMode::DangerFullAccess {
        let requirement = if permission == PermissionMode::ReadOnly {
            "permission mode read-only".to_owned()
        } else {
            format!("{MODE_KEY}={}", mode_name(mode))
        };
        report(
            &mut diagnostics,
            DiagnosticKind::Error,
            format!("{BACKEND_KEY}=none is rejected: {requirement} requires a sandbox"),
        );
        backend = SandboxBackend::Auto;
    }

    let legacy = read_legacy_env(&inputs.env, explicit_config, &mut diagnostics);
    let mut requested_mode = requested_mode;
    if let Some(legacy_backend) = legacy.backend {
        requested_backend = legacy_backend;
        backend = legacy_backend;
        origins.insert(BACKEND_KEY.to_owned(), ConfigLayerSource::EnvDefault);
        if backend == SandboxBackend::None && permission == PermissionMode::ReadOnly {
            report(
                &mut diagnostics,
                DiagnosticKind::Warning,
                "KIANA_SANDBOX=none overrides permission mode read-only",
            );
        }
    }
    if let Some(legacy_mode) = legacy.mode
        && !matches!(
            permission,
            PermissionMode::ReadOnly | PermissionMode::BypassPermissions
        )
    {
        requested_mode = legacy_mode;
        mode = legacy_mode;
        origins.insert(MODE_KEY.to_owned(), ConfigLayerSource::EnvDefault);
    }

    let selected = if let Some(reason) = merge_error.or(legacy.invalid_policy) {
        mode = SandboxMode::ReadOnly;
        SelectedBackend::Unavailable(reason)
    } else {
        select_backend(mode, backend, settings.bwrap_path.as_deref(), inputs)
    };
    if !explicit_config
        && let SelectedBackend::Bubblewrap(path) = &selected
        && let Some(override_path) = inputs.env.bwrap.as_deref()
        && paths_match(Path::new(override_path), path)
    {
        origins.insert(BWRAP_KEY.to_owned(), ConfigLayerSource::EnvDefault);
    }

    if let Some(source) = explicit_bool(&declarations, &["filesystem", "protectDefaults"], true) {
        settings.filesystem.protect_defaults = true;
        origins.insert(PROTECT_KEY.to_owned(), source);
    }
    if let Some(source) = explicit_bool(&declarations, &["network", "enabled"], false) {
        settings.network.enabled = false;
        origins.insert(NETWORK_KEY.to_owned(), source);
    }

    let policy = expand_policy(mode, settings, &cwd, inputs, &mut diagnostics);
    let degradation = matches!(selected, SelectedBackend::Landlock { degraded: true }).then(|| {
        SandboxDegradation {
            policy: policy.label(),
            expected: SandboxType::LinuxBubblewrap,
            actual: SandboxType::LinuxLandlock,
            unprotected_subpaths: policy.read_only_subpaths().to_vec(),
        }
    });
    let manager = ResolvedSandboxManager {
        policy: policy.clone(),
        cwd: cwd.clone(),
        backend: selected,
        degradation,
    };
    let available = manager.is_available();
    let status = SandboxStatus {
        available,
        backend: if available {
            manager.sandbox_type().as_str()
        } else {
            "unavailable"
        },
        degradation: manager
            .degradation()
            .map(|degradation| SandboxStatusDegradation {
                expected: degradation.expected.as_str(),
                actual: degradation.actual.as_str(),
                unprotected_subpaths: degradation.unprotected_subpaths.clone(),
            }),
        mode: policy.label(),
        platform: inputs.platform.as_str(),
        reason: manager.unavailable_reason().map(str::to_owned).or_else(|| {
            manager
                .explicitly_disabled()
                .then(|| "sandbox explicitly disabled".to_owned())
        }),
        requested_backend: backend_name(requested_backend),
        requested_mode: mode_name(requested_mode),
    };

    origins.sort_keys();
    let mut diagnostics = deduplicate_diagnostics(&diagnostics);
    diagnostics.sort_by(|left, right| diagnostic_order(left).cmp(&diagnostic_order(right)));
    SandboxResolution {
        execution_policy: ExecutionPolicy::new(policy.clone(), cwd),
        policy,
        manager,
        status,
        origins,
        policy_conflicts,
        diagnostics,
        explicit_config,
    }
}

type Declarations<'a> = [(ConfigLayerSource, &'a Value)];

struct Restrictions<'a> {
    origins: &'a mut IndexMap<String, ConfigLayerSource>,
    conflicts: &'a mut Vec<SandboxPolicyConflict>,
    diagnostics: &'a mut Vec<SettingsDiagnostic>,
}

impl Restrictions<'_> {
    fn mode(
        &mut self,
        merged: SandboxMode,
        declarations: &Declarations<'_>,
        session: Option<SandboxMode>,
        permission: PermissionMode,
    ) -> SandboxMode {
        let candidates = declared_settings::<SandboxMode>(declarations, "mode")
            .chain(session.map(|mode| (ConfigLayerSource::Session, mode)));
        let mut strongest: Option<(ConfigLayerSource, SandboxMode, u8)> = None;
        for (source, mode) in candidates {
            let Some(rank) = mode_rank(mode) else {
                continue;
            };
            if let Some((winner, _, strongest_rank)) = strongest {
                if rank > strongest_rank {
                    self.conflict(MODE_KEY, winner, source);
                    continue;
                }
                if rank == strongest_rank && winner.is_policy_source() && !source.is_policy_source()
                {
                    continue;
                }
            }
            strongest = Some((source, mode, rank));
        }
        let requested = session.unwrap_or(merged);
        if let Some((source, mode, rank)) = strongest
            && (requested != SandboxMode::Auto
                || !self.origins.contains_key(MODE_KEY) && session.is_none()
                || mode_rank(default_mode(permission))
                    .is_none_or(|default_rank| default_rank >= rank))
        {
            self.origins.insert(MODE_KEY.to_owned(), source);
            return mode;
        }
        if session.is_some() {
            self.origins
                .insert(MODE_KEY.to_owned(), ConfigLayerSource::Session);
        }
        requested
    }

    fn backend(
        &mut self,
        merged: SandboxBackend,
        declarations: &Declarations<'_>,
        session: Option<SandboxBackend>,
    ) -> SandboxBackend {
        let candidates = || declared_settings::<SandboxBackend>(declarations, "backend");
        if let Some((winner, backend)) = candidates()
            .filter(|(source, _)| source.is_policy_source())
            .last()
        {
            for (source, requested) in
                candidates().chain(session.map(|backend| (ConfigLayerSource::Session, backend)))
            {
                if source > winner && requested != backend {
                    self.conflict(BACKEND_KEY, winner, source);
                }
            }
            self.origins.insert(BACKEND_KEY.to_owned(), winner);
            backend
        } else if let Some(backend) = session {
            self.origins
                .insert(BACKEND_KEY.to_owned(), ConfigLayerSource::Session);
            backend
        } else {
            merged
        }
    }

    fn conflict(&mut self, key: &str, winner: ConfigLayerSource, loser: ConfigLayerSource) {
        let policy_layer = winner.is_policy_source();
        if policy_layer {
            let conflict = SandboxPolicyConflict {
                key: key.to_owned(),
                winner,
                loser,
            };
            if !self.conflicts.contains(&conflict) {
                self.conflicts.push(conflict);
            }
        }
        report(
            self.diagnostics,
            if policy_layer {
                DiagnosticKind::Error
            } else {
                DiagnosticKind::Warning
            },
            format!(
                "{key} from the {} layer is ignored because the {} layer sets a stricter policy",
                loser.as_str(),
                winner.as_str()
            ),
        );
    }
}

fn declared_settings<'a, T: Deserialize<'a>>(
    declarations: &'a Declarations<'a>,
    field: &'static str,
) -> impl Iterator<Item = (ConfigLayerSource, T)> + 'a {
    declarations.iter().filter_map(move |(source, value)| {
        T::deserialize(value.get(field)?)
            .ok()
            .map(|parsed| (*source, parsed))
    })
}

fn explicit_bool(
    declarations: &Declarations<'_>,
    path: &[&str],
    wanted: bool,
) -> Option<ConfigLayerSource> {
    declarations.iter().rev().find_map(|(source, value)| {
        let value = path
            .iter()
            .try_fold(*value, |value, field| value.get(*field))?;
        (value.as_bool() == Some(wanted)).then_some(*source)
    })
}

fn mode_rank(mode: SandboxMode) -> Option<u8> {
    match mode {
        SandboxMode::ReadOnly => Some(0),
        SandboxMode::WorkspaceWrite => Some(1),
        SandboxMode::DangerFullAccess => Some(2),
        SandboxMode::Auto => None,
    }
}

fn mode_name(mode: SandboxMode) -> &'static str {
    match mode {
        SandboxMode::Auto => "auto",
        SandboxMode::ReadOnly => "read-only",
        SandboxMode::WorkspaceWrite => "workspace-write",
        SandboxMode::DangerFullAccess => "danger-full-access",
    }
}

fn backend_name(backend: SandboxBackend) -> &'static str {
    match backend {
        SandboxBackend::Auto => "auto",
        SandboxBackend::Bubblewrap => "bubblewrap",
        SandboxBackend::Landlock => "landlock",
        SandboxBackend::Seatbelt => "seatbelt",
        SandboxBackend::None => "none",
    }
}

fn effective_mode(
    requested: SandboxMode,
    permission: PermissionMode,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> SandboxMode {
    if permission == PermissionMode::ReadOnly {
        if matches!(
            requested,
            SandboxMode::WorkspaceWrite | SandboxMode::DangerFullAccess
        ) {
            report(
                diagnostics,
                DiagnosticKind::Error,
                format!(
                    "{MODE_KEY}={} is ignored: permission mode read-only caps the sandbox",
                    mode_name(requested)
                ),
            );
        }
        return SandboxMode::ReadOnly;
    }

    match requested {
        SandboxMode::Auto => default_mode(permission),
        SandboxMode::DangerFullAccess => {
            report(
                diagnostics,
                DiagnosticKind::Warning,
                "sandbox.mode=danger-full-access explicitly disables OS isolation; permission rules still apply",
            );
            requested
        }
        _ => requested,
    }
}

fn default_mode(permission: PermissionMode) -> SandboxMode {
    match permission {
        PermissionMode::Workspace | PermissionMode::AcceptEdits => SandboxMode::WorkspaceWrite,
        // The read-only cap is applied separately to preserve its diagnostics.
        _ => SandboxMode::DangerFullAccess,
    }
}

#[derive(Default)]
struct LegacyEnv {
    mode: Option<SandboxMode>,
    backend: Option<SandboxBackend>,
    invalid_policy: Option<String>,
}

fn read_legacy_env(
    env: &SandboxEnvSnapshot,
    explicit_config: bool,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> LegacyEnv {
    let mut legacy = LegacyEnv::default();
    for (raw, variable, key) in [
        (&env.sandbox, "KIANA_SANDBOX", BACKEND_KEY),
        (&env.policy, "KIANA_SANDBOX_POLICY", MODE_KEY),
        (&env.bwrap, "KIANA_BWRAP", BWRAP_KEY),
    ] {
        if let Some(raw) = raw
            && (explicit_config || !raw.to_str().is_some_and(|text| text.trim().is_empty()))
        {
            let ignored = if explicit_config {
                " (ignored because sandbox configuration is explicit)"
            } else {
                ""
            };
            report(
                diagnostics,
                DiagnosticKind::Warning,
                format!("{variable} is deprecated; use {key}{ignored}"),
            );
        }
    }
    if explicit_config {
        return legacy;
    }

    legacy.backend = env.sandbox.as_ref().and_then(|raw| {
        let text = raw.to_str()?.trim();
        if text.is_empty() {
            return None;
        }
        Some(match text.to_ascii_lowercase().as_str() {
            "none" | "off" | "disabled" | "false" => SandboxBackend::None,
            "bwrap" | "bubblewrap" => SandboxBackend::Bubblewrap,
            "landlock" => SandboxBackend::Landlock,
            _ => SandboxBackend::Auto,
        })
    });
    if legacy.backend == Some(SandboxBackend::None) {
        return legacy;
    }
    if let Some(raw) = &env.policy {
        let expected = "expected read-only, workspace-write, or danger-full-access (set KIANA_SANDBOX=none to run unsandboxed)";
        let mode = match raw.to_str() {
            Some(text) => match text.trim().to_ascii_lowercase().as_str() {
                "" => Ok(None),
                "read-only" | "readonly" => Ok(Some(SandboxMode::ReadOnly)),
                "workspace-write" | "workspace" => Ok(Some(SandboxMode::WorkspaceWrite)),
                "danger-full-access" | "danger" | "none" | "off" | "disabled" => {
                    Ok(Some(SandboxMode::DangerFullAccess))
                }
                _ => Err(format!(
                    "unrecognized KIANA_SANDBOX_POLICY value {:?}; {expected}",
                    text.trim()
                )),
            },
            None => Err(format!(
                "KIANA_SANDBOX_POLICY is not valid UTF-8; {expected}"
            )),
        };
        match mode {
            Ok(mode) => legacy.mode = mode,
            Err(reason) => {
                report(diagnostics, DiagnosticKind::Error, reason.clone());
                legacy.invalid_policy = Some(reason);
            }
        }
    }
    legacy
}

fn select_backend(
    mode: SandboxMode,
    backend: SandboxBackend,
    bwrap_override: Option<&Path>,
    inputs: &SandboxResolveInputs,
) -> SelectedBackend {
    use SandboxBackend::{Auto, Bubblewrap, Landlock, Seatbelt};

    if mode == SandboxMode::DangerFullAccess || backend == SandboxBackend::None {
        return SelectedBackend::Disabled {
            explicit: backend == SandboxBackend::None,
        };
    }
    let probe = &inputs.probe;
    let bwrap = || {
        probe
            .bwrap
            .as_ref()
            .filter(|path| bwrap_override.is_none_or(|requested| paths_match(requested, path)))
    };
    let available_bwrap = || bwrap().cloned().map(SelectedBackend::Bubblewrap);
    let available_seatbelt = || probe.seatbelt.clone().map(SelectedBackend::Seatbelt);
    let unavailable = |message: &str| SelectedBackend::Unavailable(message.to_owned());
    let unsupported = |reason: String| SelectedBackend::Unsupported {
        name: match backend {
            Bubblewrap => SandboxType::LinuxBubblewrap.as_str(),
            Landlock => SandboxType::LinuxLandlock.as_str(),
            Seatbelt => SandboxType::MacosSeatbelt.as_str(),
            _ => backend_name(backend),
        },
        reason,
    };

    match (inputs.platform, backend) {
        (SandboxPlatform::Linux, Auto) => available_bwrap()
            .or_else(|| probe.landlock_supported.then_some(SelectedBackend::Landlock { degraded: true }))
            .unwrap_or_else(|| unavailable("bubblewrap and Landlock are unavailable; install bubblewrap or explicitly select --no-sandbox")),
        (SandboxPlatform::Linux, Bubblewrap) => available_bwrap()
            .unwrap_or_else(|| unavailable("bubblewrap was not found or its user-namespace probe failed")),
        (SandboxPlatform::Linux, Landlock) if probe.landlock_supported => {
            SelectedBackend::Landlock { degraded: false }
        }
        (SandboxPlatform::Linux, Landlock) => unavailable("the running kernel does not support the requested Landlock isolation"),
        (SandboxPlatform::Linux, Seatbelt) => unavailable("seatbelt is only available on macOS"),
        (SandboxPlatform::Macos, Auto | Seatbelt) => available_seatbelt()
            .unwrap_or_else(|| unavailable("Seatbelt is unavailable: /usr/bin/sandbox-exec was not found")),
        (SandboxPlatform::Macos, _) => unsupported(format!("{} is not supported on macOS", backend_name(backend))),
        (platform, backend) => {
            let reason = format!(
                "OS sandboxing is not supported on {}; use WSL2 or explicitly select sandbox.mode=danger-full-access or --no-sandbox",
                platform.as_str()
            );
            if backend == Auto {
                SelectedBackend::Unavailable(reason)
            } else {
                unsupported(reason)
            }
        }
    }
}

fn paths_match(requested: &Path, probed: &Path) -> bool {
    requested == probed
        || requested
            .canonicalize()
            .is_ok_and(|canonical| canonical == probed)
}

fn expand_policy(
    mode: SandboxMode,
    settings: SandboxSettings,
    cwd: &Path,
    inputs: &SandboxResolveInputs,
    diagnostics: &mut Vec<SettingsDiagnostic>,
) -> SandboxPolicy {
    let network_access = settings.network.enabled;
    match mode {
        SandboxMode::ReadOnly => SandboxPolicy::ReadOnly { network_access },
        SandboxMode::DangerFullAccess => SandboxPolicy::danger_full_access(),
        SandboxMode::WorkspaceWrite => {
            let mut writable_roots: Vec<_> = inputs
                .workspace_roots
                .iter()
                .chain(&inputs.additional_roots)
                .chain(&settings.filesystem.writable_roots)
                .map(|root| {
                    if root.is_absolute() {
                        root.clone()
                    } else {
                        cwd.join(root)
                    }
                })
                .collect();
            writable_roots.sort();
            writable_roots.dedup();
            writable_roots.retain(|root| {
                if root.is_dir() {
                    return true;
                }
                report(
                    diagnostics,
                    DiagnosticKind::Warning,
                    format!("{ROOTS_KEY} directory {root:?} does not exist or is not a directory"),
                );
                false
            });
            if writable_roots.is_empty() {
                writable_roots.push(cwd.to_path_buf());
            }
            let mut read_only_subpaths = settings.filesystem.read_only_subpaths;
            if settings.filesystem.protect_defaults {
                read_only_subpaths.extend(
                    writable_roots
                        .iter()
                        .flat_map(|root| default_protected_subpaths(root)),
                );
            }
            read_only_subpaths.sort();
            read_only_subpaths.dedup();
            SandboxPolicy::WorkspaceWrite {
                writable_roots,
                read_only_subpaths,
                network_access,
            }
        }
        SandboxMode::Auto => unreachable!("the mode was resolved before expanding the policy"),
    }
}

fn report(
    diagnostics: &mut Vec<SettingsDiagnostic>,
    kind: DiagnosticKind,
    message: impl Into<String>,
) {
    diagnostics.push(SettingsDiagnostic {
        kind,
        message: message.into(),
    });
}

fn diagnostic_order(diagnostic: &SettingsDiagnostic) -> (&str, &str, &str) {
    let message = diagnostic.message.as_str();
    let key = if let Some(path) = message.strip_prefix("unknown setting ") {
        path
    } else if message.starts_with("KIANA_SANDBOX_POLICY")
        || message.starts_with("unrecognized KIANA_SANDBOX_POLICY")
    {
        MODE_KEY
    } else if message.starts_with("KIANA_SANDBOX") {
        BACKEND_KEY
    } else if message.starts_with("KIANA_BWRAP") {
        BWRAP_KEY
    } else {
        message.split([' ', '=']).next().unwrap_or("sandbox")
    };
    (key, diagnostic.kind.as_str(), message)
}
