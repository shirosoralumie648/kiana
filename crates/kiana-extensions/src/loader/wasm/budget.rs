use std::sync::LazyLock;
use std::time::{Duration, Instant};

use kiana_ext_api::ExtensionCapabilities;
use wasmtime::Store;

use crate::wasm_host::epoch::{ActiveStore, EpochClock};

use super::ENGINE;

const MAX_MEMORY_PAGES: u32 = 1024;
const MAX_CALL_FUEL: u64 = 50_000_000;
const MAX_TIMEOUT_MS: u64 = 5000;
const PAGE_BYTES: usize = 65_536;

static CLOCK: LazyLock<std::io::Result<EpochClock>> =
    LazyLock::new(|| EpochClock::new(ENGINE.clone()));

#[derive(Clone, Copy)]
pub(super) struct WasmBudget {
    pub(super) memory_size: usize,
    pub(super) fuel: u64,
    pub(super) timeout: Duration,
}

impl From<&ExtensionCapabilities> for WasmBudget {
    fn from(capabilities: &ExtensionCapabilities) -> Self {
        Self {
            memory_size: capabilities.memory_max_pages.min(MAX_MEMORY_PAGES) as usize * PAGE_BYTES,
            fuel: capabilities.fuel.min(MAX_CALL_FUEL),
            timeout: Duration::from_millis(capabilities.timeout_ms.min(MAX_TIMEOUT_MS)),
        }
    }
}

pub(super) struct WasmStore {
    pub(super) limits: wasmtime::StoreLimits,
    pub(super) budget: WasmBudget,
    pub(super) deadline: Instant,
}

pub(super) fn start_call(store: &mut Store<WasmStore>) -> wasmtime::Result<ActiveStore<'static>> {
    let budget = store.data().budget;
    if budget.fuel == 0 || budget.timeout.is_zero() {
        return Err(wasmtime::Error::msg(
            "WebAssembly execution requires fuel and timeout grants",
        ));
    }
    let clock = CLOCK
        .as_ref()
        .map_err(|error| wasmtime::Error::msg(error.to_string()))?;
    store.set_fuel(budget.fuel)?;
    store.set_epoch_deadline(1);
    store.data_mut().deadline = Instant::now() + budget.timeout;
    Ok(clock.enter())
}
