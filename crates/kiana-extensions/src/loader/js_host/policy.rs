use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use kiana_ext_api::{ExtensionCapabilities, ExtensionCapability, check_capability};
use rquickjs::Ctx;

use super::error;

const DEFAULT_DECOMPRESS_BYTES: u64 = 8 * 1024 * 1024;
const COMPAT_DECOMPRESS_BYTES: u64 = 64 * 1024 * 1024;

/// Host-approved native capabilities for an extension generation.
///
/// Host configuration must come from an authorization decision. An extension's
/// `ExtensionCapabilityManifest` describes a request and does not grant access.
#[derive(Debug, Clone)]
pub struct JsHostConfig {
    /// Capabilities granted after the host reviews the extension manifest.
    pub capabilities: ExtensionCapabilities,
    /// Environment keys visible when the grant also enables environment reads.
    pub allowed_env_keys: Vec<String>,
    /// Largest decompressed result, in bytes.
    pub max_decompress_bytes: u64,
    /// Initial virtual working directory, or the host's directory when installed.
    pub virtual_cwd: Option<PathBuf>,
    pub(super) trusted_compatibility: bool,
}

impl Default for JsHostConfig {
    fn default() -> Self {
        Self {
            capabilities: ExtensionCapabilities::default(),
            allowed_env_keys: Vec::new(),
            max_decompress_bytes: DEFAULT_DECOMPRESS_BYTES,
            virtual_cwd: None,
            trusted_compatibility: false,
        }
    }
}

impl JsHostConfig {
    /// Whether the embedding host selected compatibility for trusted extensions.
    pub fn is_trusted_compatibility(&self) -> bool {
        self.trusted_compatibility
    }

    pub(crate) fn allows_env_key(&self, key: &str) -> bool {
        environment_key_allowed(self, key)
    }

    /// Preserves the ambient filesystem and ordinary environment expected by
    /// explicitly trusted internal fixtures. Metadata endpoints stay blocked.
    pub fn trusted_compatibility() -> Self {
        Self {
            capabilities: ExtensionCapabilities {
                shell_exec: true,
                provider_intercept: true,
                provider_register: true,
                mcp_register: true,
                terminal_raw_input: true,
                session_mutate: true,
                env_read: true,
                memory_max_pages: u32::MAX,
                fuel: u64::MAX,
                timeout_ms: u64::MAX,
                ..ExtensionCapabilities::default()
            },
            max_decompress_bytes: COMPAT_DECOMPRESS_BYTES,
            trusted_compatibility: true,
            ..Self::default()
        }
    }
}

pub(super) struct HostPolicy {
    pub(super) config: Arc<JsHostConfig>,
    initial_cwd: PathBuf,
    virtual_cwds: RefCell<HashMap<String, PathBuf>>,
}

impl HostPolicy {
    pub(super) fn new(mut config: JsHostConfig) -> Self {
        let default_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let initial_cwd = config
            .virtual_cwd
            .take()
            .map(|path| default_cwd.join(path))
            .unwrap_or(default_cwd);
        Self {
            config: Arc::new(config),
            initial_cwd,
            virtual_cwds: RefCell::default(),
        }
    }

    pub(super) fn fs_access(&self, principal: &str) -> FsAccess {
        FsAccess {
            config: Arc::clone(&self.config),
            cwd: self
                .virtual_cwds
                .borrow()
                .get(principal)
                .unwrap_or(&self.initial_cwd)
                .clone(),
        }
    }

    pub(super) fn chdir(&self, principal: String, path: &str) -> io::Result<()> {
        let access = self.fs_access(&principal);
        let path = access.checked_path(path, Access::Read, true)?;
        let path = path.canonicalize()?;
        if !self.config.trusted_compatibility {
            access.check(&path, Access::Read)?;
        }
        if !path.is_dir() {
            return Err(io::Error::new(ErrorKind::NotADirectory, "not a directory"));
        }
        self.virtual_cwds.borrow_mut().insert(principal, path);
        Ok(())
    }
}

/// QuickJS provides the bytecode filename directly, without using the JS
/// Error stack or accepting a principal supplied in a host-call payload.
pub(super) fn principal(ctx: &Ctx<'_>) -> String {
    let mut principal = String::new();
    for frame in 0..64 {
        let Some(name) = ctx
            .script_or_module_name(frame)
            .and_then(|atom| atom.to_string().ok())
        else {
            continue;
        };
        if let Some((module, version)) = name.rsplit_once("?v=")
            && Path::new(module).is_absolute()
            && let Some((generation, entry)) = version.split_once('-')
            && let (Ok(generation), Ok(entry)) = (generation.parse::<u64>(), entry.parse::<u64>())
        {
            return format!("v:{generation}-{entry}");
        }
        if principal.is_empty() && Path::new(&name).is_absolute() {
            principal = name;
        }
    }
    principal
}

pub(super) fn environment_key_allowed(config: &JsHostConfig, key: &str) -> bool {
    if check_capability(&config.capabilities, ExtensionCapability::EnvRead).is_err() {
        return false;
    }
    let key_upper = key.to_ascii_uppercase();
    let sensitive = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
        .into_iter()
        .any(|suffix| key_upper.ends_with(suffix))
        || ["AWS_", "ANTHROPIC_", "OPENAI_"]
            .into_iter()
            .any(|prefix| key_upper.starts_with(prefix));
    !sensitive
        && (config.trusted_compatibility
            || config.allowed_env_keys.iter().any(|candidate| {
                if cfg!(windows) {
                    key.eq_ignore_ascii_case(candidate)
                } else {
                    key == candidate
                }
            }))
}

#[derive(Clone, Copy)]
pub(crate) enum Access {
    Read,
    Write,
}

pub(crate) struct FsAccess {
    pub(super) config: Arc<JsHostConfig>,
    pub(super) cwd: PathBuf,
}

impl FsAccess {
    pub(crate) fn for_tools(config: &Arc<JsHostConfig>, cwd: Option<PathBuf>) -> Self {
        Self {
            config: Arc::clone(config),
            cwd: cwd
                .or_else(|| config.virtual_cwd.clone())
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))),
        }
    }

    fn check(&self, path: &Path, access: Access) -> io::Result<()> {
        let capability = match access {
            Access::Read => ExtensionCapability::FsRead(path),
            Access::Write => ExtensionCapability::FsWrite(path),
        };
        check_capability(&self.config.capabilities, capability)
            .map_err(|error| io::Error::new(ErrorKind::PermissionDenied, error))
    }

    pub(super) fn checked_path(
        &self,
        input: &str,
        access: Access,
        follow_final: bool,
    ) -> io::Result<PathBuf> {
        let path = self.cwd.join(input);
        if self.config.trusted_compatibility {
            return Ok(path);
        }
        // Check the real target even for an operation that acts on the link itself.
        let resolved = resolved_target(&path)?;
        self.check(&resolved, access)?;
        if !follow_final && let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let entry = resolved_target(parent)?.join(name);
            self.check(&entry, access)?;
            return Ok(entry);
        }
        Ok(resolved)
    }

    pub(crate) fn checked_path_text(
        &self,
        path: &str,
        access: Access,
        follow_final: bool,
    ) -> io::Result<String> {
        self.checked_path(path, access, follow_final)?
            .into_os_string()
            .into_string()
            .map_err(|_| io::Error::new(ErrorKind::InvalidData, "canonical path is not Unicode"))
    }

    pub(super) fn with_parent<T>(
        &self,
        path: &Path,
        action: impl FnOnce(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        #[cfg(target_os = "linux")]
        if !self.config.trusted_compatibility
            && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        {
            let parent = pin_directory(parent)?;
            return action(&descriptor_path(&parent).join(name));
        }
        action(path)
    }

    pub(super) fn open_file(
        &self,
        path: &str,
        options: &mut std::fs::OpenOptions,
    ) -> io::Result<std::fs::File> {
        #[cfg(target_os = "linux")]
        if !self.config.trusted_compatibility {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        self.with_parent(Path::new(path), |entry| options.open(entry))
    }

    pub(super) fn with_existing<T>(
        &self,
        path: &Path,
        action: impl FnOnce(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        #[cfg(target_os = "linux")]
        if !self.config.trusted_compatibility {
            use std::os::unix::fs::OpenOptionsExt as _;
            return self.with_parent(path, |entry| {
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
                    .open(entry)?;
                if file.metadata()?.file_type().is_symlink() {
                    return Err(io::Error::new(ErrorKind::PermissionDenied, "path changed"));
                }
                action(&descriptor_path(&file))
            });
        }
        action(path)
    }

    pub(super) fn make_directory(&self, path: &Path, recursive: bool, mode: u32) -> io::Result<()> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        #[cfg(target_os = "linux")]
        if !self.config.trusted_compatibility && recursive {
            let mut existing = path;
            let mut missing = Vec::new();
            while let Err(error) = pin_directory(existing) {
                if error.kind() != ErrorKind::NotFound {
                    return Err(error);
                }
                self.check(existing, Access::Write)?;
                missing.push(existing);
                existing = existing.parent().ok_or(error)?;
            }
            for directory in missing.into_iter().rev() {
                match self.with_parent(directory, |entry| builder.create(entry)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        pin_directory(directory)?;
                    }
                    Err(error) => return Err(error),
                }
            }
            return Ok(());
        }
        builder.recursive(recursive);
        self.with_parent(path, |entry| builder.create(entry))
    }

    pub(super) fn prepare_fs_args(
        &self,
        operation: &str,
        args: &mut serde_json::Value,
    ) -> Result<(), serde_json::Value> {
        use Access::{Read, Write};
        let checks: &[(usize, Access, bool)] = match operation {
            "readFile" | "exists" | "readdir" | "stat" | "access" | "realpath" => {
                &[(0, Read, true)]
            }
            "lstat" | "readlink" => &[(0, Read, false)],
            "writeFile" | "appendFile" | "mkdir" | "chmod" | "utimes" => &[(0, Write, true)],
            "unlink" | "rmdir" | "rm" => &[(0, Write, false)],
            "rename" => &[(0, Write, false), (1, Write, false)],
            "copyFile" => &[(0, Read, true), (1, Write, true)],
            "symlink" => &[(1, Write, false)],
            _ => &[],
        };
        for (index, access, follow_final) in checks.iter().copied() {
            let original = args[index].as_str().unwrap_or_default();
            let resolved = self
                .checked_path_text(original, access, follow_final)
                .map_err(|failure| error::io_error(operation, original, &failure))?;
            if let Some(slot) = args.get_mut(index) {
                *slot = serde_json::Value::String(resolved);
            }
        }
        if operation == "symlink" && !self.config.trusted_compatibility {
            let target = args[0].as_str().unwrap_or_default();
            let link = args[1].as_str().unwrap_or_default();
            let parent = Path::new(link).parent().unwrap_or(&self.cwd);
            let resolved = resolved_target(&parent.join(target))
                .map_err(|failure| error::io_error(operation, target, &failure))?;
            self.check(&resolved, Read)
                .map_err(|failure| error::io_error(operation, target, &failure))?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn descriptor_path(file: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd as _;
    Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
}

/// Retain each already-open directory while resolving the next component.
/// Linux rejects a symlink that appears after the policy's canonicalization.
#[cfg(target_os = "linux")]
fn pin_directory(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW);
    let mut directory = options.open("/")?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = options.open(descriptor_path(&directory).join(name))?;
            }
            _ => {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "invalid canonical path",
                ));
            }
        }
    }
    Ok(directory)
}

/// Resolve the existing prefix so that creation can use a checked location.
/// A dangling symlink and parent traversal through a missing directory fail closed.
pub(super) fn resolved_target(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(resolved) => return Ok(resolved),
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Err(error) => {
                let Some(Component::Normal(name)) = existing.components().next_back() else {
                    return Err(error);
                };
                missing.push(name);
                existing = existing.parent().ok_or(error)?;
            }
        }
    }
    let mut resolved = existing.canonicalize()?;
    for component in missing.into_iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_filtered_even_when_listed() {
        let mut config = JsHostConfig::default();
        config.capabilities.env_read = true;
        config.allowed_env_keys = [
            "PATH",
            "EXAMPLE_KEY",
            "EXAMPLE_TOKEN",
            "example_secret",
            "EXAMPLE_PASSWORD",
            "AWS_REGION",
            "ANTHROPIC_ACCOUNT",
            "OPENAI_KEY_CUSTOM",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert!(config.allows_env_key("PATH"));
        assert!(!config.allows_env_key("HOME"));
        for key in &config.allowed_env_keys[1..] {
            assert!(!config.allows_env_key(key), "{key}");
        }
    }
}
