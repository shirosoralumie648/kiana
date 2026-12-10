//! Thread-local runtime bootstrap shared by embedding hosts.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use kiana_config::logging::{LogLevel, log};
use kiana_ext_api::ExtensionCapabilities;

use crate::loader::js_host::JsHostConfig;
use crate::{EngineConfig, ExtensionHost};

type HostSlot = RefCell<Option<ExtensionHost>>;
/// A shared slot for the current thread’s extension generation.
pub type Host = Rc<HostSlot>;

thread_local! {
    // Extension loading and callback dispatch use the current thread's generation.
    static HOST: RefCell<Weak<HostSlot>> = const { RefCell::new(Weak::new()) };
}

/// Return the current thread’s slot, creating an empty slot if needed.
pub fn host_handle() -> Host {
    HOST.with(|slot| {
        if let Some(host) = slot.borrow().upgrade() {
            return host;
        }
        let host = Rc::default();
        *slot.borrow_mut() = Rc::downgrade(&host);
        host
    })
}

/// Opaque RAII guard keeping the thread-local extension runtime installed for embedding hosts.
pub struct HostExtensionRuntime {
    _host: Host,
}

/// Ensure the thread-local JS extension runtime is initialized and return an RAII guard.
pub fn ensure_extension_runtime() -> Result<HostExtensionRuntime, String> {
    Ok(HostExtensionRuntime {
        _host: require_host()?,
    })
}

/// Return the current thread’s initialized host slot.
pub fn require_host() -> Result<Host, String> {
    let host = host_handle();
    initialize(&mut host.borrow_mut())?;
    Ok(host)
}

fn canonical_or_absolute(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .ok()
        .or_else(|| {
            let parent = path.parent()?;
            let name = path.file_name()?;
            Some(std::fs::canonicalize(parent).ok()?.join(name))
        })
        .or_else(|| std::path::absolute(path).ok())
        .filter(|resolved| resolved.is_absolute())
}

/// Build the default capability policy for the workspace and user extension roots.
pub fn default_js_host_config(cwd: Option<&Path>, agent_dir: Option<&Path>) -> JsHostConfig {
    let cwd_root = cwd.and_then(canonical_or_absolute).or_else(|| {
        std::env::current_dir()
            .ok()
            .and_then(|dir| canonical_or_absolute(&dir))
    });
    let extensions_root = agent_dir
        .map(|dir| dir.join("extensions"))
        .or_else(|| Some(kiana_core::config::get_agent_dir().join("extensions")))
        .and_then(|path| canonical_or_absolute(&path));
    let mut fs_read_roots = Vec::new();
    if let Some(root) = &cwd_root {
        fs_read_roots.push(root.clone());
    }
    if let Some(root) = extensions_root
        && !fs_read_roots.contains(&root)
    {
        fs_read_roots.push(root);
    }
    let fs_write_roots = cwd_root.iter().cloned().collect();
    let mut config = JsHostConfig::default();
    config.capabilities = ExtensionCapabilities {
        shell_exec: false,
        fs_read_roots,
        fs_write_roots,
        allowed_hosts: vec![
            "127.0.0.1".to_owned(),
            "::1".to_owned(),
            "localhost".to_owned(),
        ],
        provider_intercept: false,
        provider_register: true,
        mcp_register: false,
        terminal_raw_input: false,
        session_mutate: true,
        env_read: false,
        memory_max_pages: 1024,
        fuel: 50_000_000,
        timeout_ms: 30_000,
    };
    config.virtual_cwd = cwd_root;
    config
}

fn initialize(slot: &mut Option<ExtensionHost>) -> Result<(), String> {
    initialize_with_config(slot, default_js_host_config(None, None))
}

/// Initialize an empty host slot with the embedding host’s JS policy.
pub fn initialize_with_config(
    slot: &mut Option<ExtensionHost>,
    js_host: JsHostConfig,
) -> Result<(), String> {
    if slot.is_none() {
        match ExtensionHost::with_js_host_config(EngineConfig::default(), js_host) {
            Ok(host) => *slot = Some(host),
            Err(error) => {
                log(
                    LogLevel::Warn,
                    "kiana::extension_host",
                    &format!("operation=initialize error={error}"),
                );
                return Err(error.to_string());
            }
        }
    }
    Ok(())
}
