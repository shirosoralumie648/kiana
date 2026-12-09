use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use kiana_ext_api::ExtensionCapabilities;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use wasmtime::{Caller, Linker, Memory, StoreLimits};

use super::WasmPluginError;
use crate::loader::js_host::network::check_url;

mod http;

const MAX_KEY_BYTES: usize = 4_096;
const MAX_HOST_BYTES: usize = 1 << 20;

pub(super) struct Bindings {
    config: BTreeMap<String, String>,
    files: BTreeMap<String, Vec<u8>>,
    network: Arc<ExtensionCapabilities>,
    http: Option<reqwest::Client>,
}

impl Bindings {
    pub(super) fn new(
        config: BTreeMap<String, String>,
        paths: BTreeMap<String, PathBuf>,
        allowed_hosts: Vec<String>,
    ) -> Result<Self, WasmPluginError> {
        let mut files = BTreeMap::new();
        for (key, path) in paths {
            files.insert(key, snapshot_file(&path)?);
        }
        let network = Arc::new(ExtensionCapabilities {
            allowed_hosts,
            ..ExtensionCapabilities::default()
        });
        let http = (!network.allowed_hosts.is_empty())
            .then(|| http::client(Arc::clone(&network)))
            .transpose()?;
        Ok(Self {
            config,
            files,
            network,
            http,
        })
    }
}

fn snapshot_file(path: &Path) -> Result<Vec<u8>, WasmPluginError> {
    // Open read-only regular files configured by the trusted host at compile time. On Unix,
    // O_NONBLOCK also prevents potentially blocking on a FIFO substituted before opening.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || info.len() > MAX_HOST_BYTES as u64 {
        return Err(WasmPluginError::InvalidManifest(
            "allowed_paths must refer to regular files of at most 1 MiB",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_HOST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_HOST_BYTES {
        return Err(WasmPluginError::InvalidManifest(
            "allowed file exceeds 1 MiB",
        ));
    }
    Ok(bytes)
}

pub(super) struct Invocation {
    bindings: Arc<Bindings>,
    pub(super) limits: StoreLimits,
    runtime: Handle,
    cancel: CancellationToken,
    deadline: Instant,
}

impl Invocation {
    pub(super) fn new(
        bindings: Arc<Bindings>,
        limits: StoreLimits,
        runtime: Handle,
        cancel: CancellationToken,
        deadline: Instant,
    ) -> Self {
        Self {
            bindings,
            limits,
            runtime,
            cancel,
            deadline,
        }
    }

    pub(super) fn check(&self) -> Result<(), WasmPluginError> {
        if self.cancel.is_cancelled() {
            return Err(WasmPluginError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(WasmPluginError::TimedOut);
        }
        Ok(())
    }
}

pub(super) fn install(linker: &mut Linker<Invocation>) -> wasmtime::Result<()> {
    linker.func_wrap("kiana", "config_get", config_get)?;
    linker.func_wrap("kiana", "file_read", file_read)?;
    linker.func_wrap("kiana", "http_get", http_get)?;
    Ok(())
}

fn config_get(
    mut caller: Caller<'_, Invocation>,
    key_ptr: i32,
    key_len: i32,
    out_ptr: i32,
    out_capacity: i32,
) -> wasmtime::Result<i32> {
    let memory = guest_memory(&mut caller)?;
    let key = guest_text(memory, &caller, key_ptr, key_len)?;
    let bindings = Arc::clone(&caller.data().bindings);
    match bindings.config.get(key) {
        Some(value) => write_result(memory, &mut caller, out_ptr, out_capacity, value.as_bytes()),
        None => Ok(-1),
    }
}

fn file_read(
    mut caller: Caller<'_, Invocation>,
    key_ptr: i32,
    key_len: i32,
    out_ptr: i32,
    out_capacity: i32,
) -> wasmtime::Result<i32> {
    let memory = guest_memory(&mut caller)?;
    let name = guest_text(memory, &caller, key_ptr, key_len)?;
    let bindings = Arc::clone(&caller.data().bindings);
    let bytes = bindings
        .files
        .get(name)
        .ok_or_else(|| wasmtime::format_err!("WASM plugin file is not allowed"))?;
    write_result(memory, &mut caller, out_ptr, out_capacity, bytes)
}

fn http_get(
    mut caller: Caller<'_, Invocation>,
    url_ptr: i32,
    url_len: i32,
    out_ptr: i32,
    out_capacity: i32,
) -> wasmtime::Result<i32> {
    let memory = guest_memory(&mut caller)?;
    let target = guest_text(memory, &caller, url_ptr, url_len)?;
    let state = caller.data();
    let url = http::parse_target(target)?;
    check_url(&state.bindings.network, false, &url)
        .map_err(|_| wasmtime::format_err!("WASM plugin HTTP host is not allowed"))?;
    let client = state
        .bindings
        .http
        .as_ref()
        .ok_or_else(|| wasmtime::format_err!("WASM plugin HTTP is disabled"))?;
    let bytes = state.runtime.block_on(async {
        tokio::select! {
            biased;
            _ = state.cancel.cancelled() => Err(wasmtime::Error::new(WasmPluginError::Cancelled)),
            result = tokio::time::timeout_at(state.deadline.into(), http::get(client, url)) => {
                result.map_err(|_| wasmtime::Error::new(WasmPluginError::TimedOut))?
            }
        }
    })?;
    write_result(memory, &mut caller, out_ptr, out_capacity, &bytes)
}

fn guest_memory(caller: &mut Caller<'_, Invocation>) -> wasmtime::Result<Memory> {
    caller.data().check().map_err(wasmtime::Error::new)?;
    caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
        .ok_or_else(|| wasmtime::format_err!("WASM plugin ABI requires a memory export"))
}

fn guest_text<'a>(
    memory: Memory,
    caller: &'a Caller<'_, Invocation>,
    ptr: i32,
    len: i32,
) -> wasmtime::Result<&'a str> {
    let len = usize::try_from(len)
        .ok()
        .filter(|len| *len <= MAX_KEY_BYTES)
        .ok_or_else(|| wasmtime::format_err!("invalid WASM plugin ABI text length"))?;
    let start = ptr as u32 as usize;
    let input = start
        .checked_add(len)
        .and_then(|end| memory.data(caller).get(start..end))
        .ok_or_else(|| wasmtime::format_err!("WASM plugin ABI text is outside linear memory"))?;
    std::str::from_utf8(input).map_err(wasmtime::Error::new)
}

fn write_result(
    memory: Memory,
    caller: &mut Caller<'_, Invocation>,
    ptr: i32,
    capacity: i32,
    bytes: &[u8],
) -> wasmtime::Result<i32> {
    let capacity = usize::try_from(capacity).map_err(wasmtime::Error::new)?;
    if bytes.len() > capacity.min(MAX_HOST_BYTES) {
        wasmtime::bail!("WASM plugin ABI output exceeds the buffer or host limit");
    }
    memory
        .write(caller, ptr as u32 as usize, bytes)
        .map_err(wasmtime::Error::new)?;
    i32::try_from(bytes.len()).map_err(wasmtime::Error::new)
}
