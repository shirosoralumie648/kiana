//! Native WebAssembly plugin execution with per-call instances and manifest-scoped imports.
//!
//! Guests export their linear memory as `memory` to use the `kiana.config_get`, `kiana.file_read`
//! and `kiana.http_get` imports. Each import takes `(key_ptr, key_len, out_ptr, out_capacity)` as
//! four `i32` arguments. Input is UTF-8 and at most 4 KiB. An import writes bytes into the guest's
//! output buffer and returns their length as `i32`, up to 1 MiB. A missing config key returns `-1`.
//! Invalid memory ranges, denied operations and failed I/O trap. The file key is the name granted
//! in `allowed_paths`, and the HTTP key is an absolute HTTP(S) URL.

mod abi;
pub(crate) mod epoch;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use wasmtime::{Config, Engine, InstancePre, Linker, Module, Store, StoreLimitsBuilder};
use wasmtime::{UpdateDeadline, WasmParams, WasmResults};

use self::abi::{Bindings, Invocation};
use self::epoch::EpochClock;

const WASM_PAGE_BYTES: u64 = 65_536;
const WASM32_MAX_PAGES: u32 = 65_536;

/// Bytecode supplied by the host as bytes or from a local file.
#[derive(Debug, Clone)]
pub enum WasmPluginSource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// Limits and capabilities approved by the host for a plugin.
#[derive(Debug, Clone)]
pub struct WasmPluginManifest {
    pub source: WasmPluginSource,
    /// Maximum number of 64 KiB pages in the single guest linear memory.
    pub max_memory_pages: u32,
    /// End-to-end budget per invocation, including waiting for a pool slot and start functions.
    pub timeout_ms: u64,
    /// Exact hosts allowed for HTTP GET. Redirects and proxies are disabled.
    pub allowed_hosts: Vec<String>,
    /// Guest names mapped to individual host files. Contents are snapshotted at compile time.
    pub allowed_paths: BTreeMap<String, PathBuf>,
    /// Read-only values available to the guest through `kiana.config_get`.
    pub config: BTreeMap<String, String>,
}

impl WasmPluginManifest {
    /// Create a manifest with a 16 MiB memory limit, a one-second timeout and no external access.
    pub fn new(source: WasmPluginSource) -> Self {
        Self {
            source,
            max_memory_pages: 256,
            timeout_ms: 1_000,
            allowed_hosts: Vec::new(),
            allowed_paths: BTreeMap::new(),
            config: BTreeMap::new(),
        }
    }
}

/// Failures returned while configuring, compiling or invoking a plugin.
#[derive(Debug, thiserror::Error)]
pub enum WasmPluginError {
    #[error("invalid WASM plugin manifest: {0}")]
    InvalidManifest(&'static str),
    #[error("WASM plugin pool capacity must be between 1 and the semaphore limit")]
    InvalidPoolCapacity,
    #[error("WASM plugin call was cancelled")]
    Cancelled,
    #[error("WASM plugin call timed out")]
    TimedOut,
    #[error("WASM cancellation handle belongs to a different engine")]
    ForeignCancelHandle,
    #[error("WASM plugin host I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("WASM plugin worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
    #[error("WASM plugin HTTP client initialization failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("WASM plugin runtime failed: {0:#}")]
    Runtime(wasmtime::Error),
}

impl From<wasmtime::Error> for WasmPluginError {
    fn from(error: wasmtime::Error) -> Self {
        Self::Runtime(error)
    }
}

/// A shared Wasmtime engine that compiles plugins and interrupts running stores.
pub struct WasmPluginHost {
    engine: Engine,
    clock: EpochClock,
}

impl WasmPluginHost {
    pub fn new() -> Result<Arc<Self>, WasmPluginError> {
        let mut config = Config::new();
        config
            .epoch_interruption(true)
            .wasm_threads(false)
            .wasm_multi_memory(false)
            .wasm_memory64(false)
            .wasm_custom_page_sizes(false)
            .wasm_gc(false);
        let engine = Engine::new(&config)?;
        let clock = EpochClock::new(engine.clone())?;
        Ok(Arc::new(Self { engine, clock }))
    }

    /// Compile one module and resolve its host imports once for any number of instances.
    pub fn compile(
        self: &Arc<Self>,
        manifest: WasmPluginManifest,
    ) -> Result<Arc<CompiledWasmPlugin>, WasmPluginError> {
        let timeout = Duration::from_millis(manifest.timeout_ms);
        if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
            return Err(WasmPluginError::InvalidManifest(
                "timeout_ms is out of range",
            ));
        }
        let memory_bytes = usize::try_from(u64::from(manifest.max_memory_pages) * WASM_PAGE_BYTES)
            .ok()
            .filter(|_| manifest.max_memory_pages <= WASM32_MAX_PAGES)
            .ok_or(WasmPluginError::InvalidManifest(
                "max_memory_pages is out of range",
            ))?;
        let module = match manifest.source {
            WasmPluginSource::Bytes(bytes) => Module::new(&self.engine, bytes)?,
            WasmPluginSource::File(path) => Module::new(&self.engine, std::fs::read(path)?)?,
        };
        let bindings = Bindings::new(
            manifest.config,
            manifest.allowed_paths,
            manifest.allowed_hosts,
        )?;
        let mut linker = Linker::new(&self.engine);
        abi::install(&mut linker)?;
        let instance = linker.instantiate_pre(&module)?;
        Ok(Arc::new(CompiledWasmPlugin {
            host: Arc::clone(self),
            instance,
            bindings: Arc::new(bindings),
            timeout,
            memory_bytes,
        }))
    }
}

/// Precompiled guest and resolved imports. Every invocation gets a fresh store.
pub struct CompiledWasmPlugin {
    host: Arc<WasmPluginHost>,
    instance: InstancePre<Invocation>,
    bindings: Arc<Bindings>,
    timeout: Duration,
    memory_bytes: usize,
}

impl CompiledWasmPlugin {
    fn invoke<P: WasmParams, R: WasmResults>(
        &self,
        export: &str,
        arguments: P,
        runtime: Handle,
        cancel: CancellationToken,
        deadline: Instant,
    ) -> Result<R, WasmPluginError> {
        let limits = StoreLimitsBuilder::new()
            .instances(1)
            .memories(1)
            .memory_size(self.memory_bytes)
            .tables(8)
            .table_elements(65_536)
            .trap_on_grow_failure(true)
            .build();
        let invocation = Invocation::new(
            Arc::clone(&self.bindings),
            limits,
            runtime,
            cancel,
            deadline,
        );
        let mut store = Store::new(&self.host.engine, invocation);
        store.limiter(|invocation| &mut invocation.limits);
        store.epoch_deadline_callback(|hook| {
            hook.data().check().map_err(wasmtime::Error::new)?;
            Ok(UpdateDeadline::Continue(1))
        });
        let _epoch = self.host.clock.enter();
        store.set_epoch_deadline(1);
        store.data().check()?;
        let result = (|| {
            let instance = self.instance.instantiate(&mut store)?;
            let function = instance.get_typed_func::<P, R>(&mut store, export)?;
            function.call(&mut store, arguments)
        })();
        store.data().check()?;
        result.map_err(Into::into)
    }
}

/// Bounded concurrent access to isolated plugin instances over one compiled module.
#[derive(Clone)]
pub struct WasmPluginPool {
    plugin: Arc<CompiledWasmPlugin>,
    slots: Arc<Semaphore>,
}

impl WasmPluginPool {
    pub fn new(plugin: Arc<CompiledWasmPlugin>, capacity: usize) -> Result<Self, WasmPluginError> {
        if !(1..=Semaphore::MAX_PERMITS).contains(&capacity) {
            return Err(WasmPluginError::InvalidPoolCapacity);
        }
        Ok(Self {
            plugin,
            slots: Arc::new(Semaphore::new(capacity)),
        })
    }

    /// Create a handle that can cancel any calls started with it, including those waiting in the pool.
    pub fn cancel_handle(&self) -> WasmCancelHandle {
        WasmCancelHandle {
            token: CancellationToken::new(),
            engine: self.plugin.host.engine.clone(),
        }
    }

    /// Call an export with owned scalar parameters/results (or tuples of these).
    pub async fn call<P, R>(&self, export: &str, arguments: P) -> Result<R, WasmPluginError>
    where
        P: WasmParams + Send + 'static,
        R: WasmResults + Send + 'static,
    {
        self.call_with_cancel(export, arguments, &self.cancel_handle())
            .await
    }

    /// Call an export on Tokio's blocking pool, with optional cross-thread cancellation.
    /// Dropping the returned future also cancels that invocation and releases the slot after cleanup.
    pub async fn call_with_cancel<P, R>(
        &self,
        export: &str,
        arguments: P,
        cancel: &WasmCancelHandle,
    ) -> Result<R, WasmPluginError>
    where
        P: WasmParams + Send + 'static,
        R: WasmResults + Send + 'static,
    {
        if !Engine::same(&self.plugin.host.engine, &cancel.engine) {
            return Err(WasmPluginError::ForeignCancelHandle);
        }
        let deadline = Instant::now()
            .checked_add(self.plugin.timeout)
            .ok_or(WasmPluginError::TimedOut)?;
        let lease = tokio::select! {
            biased;
            _ = cancel.token.cancelled() => return Err(WasmPluginError::Cancelled),
            lease = tokio::time::timeout_at(deadline.into(), Arc::clone(&self.slots).acquire_owned()) => {
                lease.map_err(|_| WasmPluginError::TimedOut)?
                    .expect("the pool semaphore is never closed")
            }
        };
        let plugin = Arc::clone(&self.plugin);
        let export = export.to_owned();
        let runtime = Handle::current();
        let token = cancel.token.child_token();
        let _cancel_on_drop = token.clone().drop_guard();
        let (starting, started) = oneshot::channel();
        let mut worker = AbortQueuedWorker(tokio::task::spawn_blocking(move || {
            let _lease = lease;
            let _ = starting.send(());
            plugin.invoke(&export, arguments, runtime, token, deadline)
        }));
        // Wasmtime enforces the deadline once the worker starts. While Tokio is still queuing
        // it in the blocking pool, the caller must enforce the same deadline itself.
        tokio::select! {
            biased;
            _ = started => {},
            _ = cancel.token.cancelled() => return Err(WasmPluginError::Cancelled),
            _ = tokio::time::sleep_until(deadline.into()) => return Err(WasmPluginError::TimedOut),
        }
        (&mut worker.0).await?
    }
}

struct AbortQueuedWorker<T>(JoinHandle<T>);

impl<T> Drop for AbortQueuedWorker<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Thread-safe, one-way cancellation for invocations sharing this handle.
#[derive(Clone)]
pub struct WasmCancelHandle {
    token: CancellationToken,
    engine: Engine,
}

impl WasmCancelHandle {
    pub fn cancel(&self) {
        self.token.cancel();
        self.engine.increment_epoch();
    }
}

#[cfg(test)]
mod tests;
