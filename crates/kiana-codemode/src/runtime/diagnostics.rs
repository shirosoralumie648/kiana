use super::protocol::CallTarget;

pub(super) const MEMORY_FAILURE: &str = "Sandbox memory limit exceeded";
pub(super) const MICROTASK_FAILURE: &str = "JavaScript microtask failed";
pub(super) const STALLED_PROMISE: &str = "The script is waiting on a promise that can never settle";

#[cfg(feature = "wasm")]
pub(super) const WASM_MEMORY_LIMIT_BYTES: usize = 256 << 20;

#[derive(Clone)]
pub(super) struct CallSite {
    pub(super) id: u64,
    pub(super) target: CallTarget,
    pub(super) name: String,
}

impl std::fmt::Display for CallSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.target {
            CallTarget::Tool => "tool",
            CallTarget::Global => "global",
        };
        write!(f, "{kind} {:?} (call #{})", self.name, self.id)
    }
}

#[cfg(feature = "wasm")]
pub(super) fn memory_limit_message(configured_limit: Option<u32>) -> String {
    let bytes = configured_limit
        .map(|limit| (limit as usize).min(WASM_MEMORY_LIMIT_BYTES))
        .unwrap_or(WASM_MEMORY_LIMIT_BYTES);
    let limit = if bytes > 0 && bytes.is_multiple_of(1 << 20) {
        format!("{} MiB", bytes >> 20)
    } else {
        format!("{bytes} bytes")
    };
    format!("{MEMORY_FAILURE} ({limit}).")
}
