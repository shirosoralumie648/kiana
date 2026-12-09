# W23-S1 result

## Implementation

| Item | Result |
| --- | --- |
| CM-01 | The native QuickJS loader persists and authenticates Cranelift artifacts in the private Linux user cache. The key covers the Wasm and prelude SHA-256 digests, Cranelift version, Wasmtime compilation compatibility fingerprint, and the stack profile. Writers serialize cache fills and publish via atomic rename. Invalid or inaccessible entries fall back to Wasm compilation. The worker profile is loaded eagerly and the inline profile on demand. `warm_quickjs_wasm` reports cache checking, compilation on a miss, and readiness. Native worker and inline executions start the script clock at VM readiness. |
| CM-02 | `inspect_codemode_source` reports direct JavaScript tool property keys, dynamic access, source options, and direct `store` usage before launching a VM. `execute_with_events` emits preparation, readiness, console output, tool start, and tool finish events. The scan is lexical. Runtime tool registration and authorization still apply. |
| CM-03 | Automatic execution admits calls into a bounded FIFO once all 32 default slots are occupied. The default total cap is 1,024. Queued requests count toward the total. Cancellation clears the queue and stops waiting for active tools. Deterministic `start` forwards requests to the caller's scheduler and retains total-budget enforcement. |
| CM-08 | The shared prelude retains bounded head and tail output with an omission marker. The head streams during execution and the retained tail flushes at completion. Truncation preserves the return value and a successful script's entire `store()` write set. The source token budget uses an estimate of four UTF-16 code units per token. |
| CM-09 | Tool schema rendering drops tags and field descriptions before falling back to a bounded summary of top-level fields, prioritizing required fields. Tools with CJK and hyphenated names keep exact property keys. Ambiguous aliases identify the exact names, and discovery retains each registered tool. |
| CM-10 | `await sleep(ms)` uses a cancellable host timer, with a 30-second per-call ceiling and the remaining script budget. Deterministic replay rejects this real-time helper. |

Native disk caching requires Linux AF_ALG and private user cache storage. Other environments compile from Wasm. Remote adapters can relay VM readiness and opt into live output through `execute_with_lifecycle`. Legacy remote adapters retain their batched exchange and start timing at dispatch.

## Measured warm Cranelift disk-cache latency

Linux 6.8.0-138-generic, x86_64, Intel Xeon Skylake. The benchmark gave each sample a new process and reused one isolated XDG cache. It timed the standard default-profile loader after Tokio runtime creation, including engine setup, cache lookup, authentication, and Wasmtime deserialization. Every warm sample reported readiness without a compilation stage.

| Cold fill (ms) | Warm loads (ms) | Warm median (ms) | Warm range (ms) |
| ---: | --- | ---: | --- |
| 19,179.520 | 33.209, 26.785, 24.396, 25.117, 25.031 | **25.117** | **24.396–33.209** |

All five fresh-process warm loads met the **50 ms** target. This timing covers the default worker profile and excludes process and script startup.

```bash
CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo test --locked -p kiana-codemode --lib wasm::disk_cache::tests::measures_embedded_quickjs_disk_cache -- --ignored --nocapture
```

## Verification

Cargo commands used `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`. Dependency-resolving commands used `--locked`.

| Command | Result |
| --- | --- |
| `cargo fmt -p kiana-codemode -- --check` | Passed |
| `cargo clippy --locked -p kiana-codemode --all-targets -- -D warnings` | Passed |
| `cargo nextest run --locked -p kiana-codemode --test-threads 4 --status-level fail` | 384 passed. The ignored cache benchmark ran separately and passed. |
| `cargo check --locked -p kiana-codemode --no-default-features` | Passed |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed |
| `python3 scripts/check_cpo_redlines.py --check` | Passed, zero new workspace findings |
| `python3 scripts/check_cpo_redlines.py --strict --json`, filtered to `crates/kiana-codemode/` | **0 strict violations**. The raw workspace-wide strict command reported 100 findings in other crates. |

This slice verifies crate behavior and local performance. The separate product-level PTC-01 token-savings and approval evaluation requires CLI and provider evidence.
