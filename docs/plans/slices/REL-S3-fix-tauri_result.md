# REL-S3 Desktop/Tauri blocker fixes

## P0-1 · HTTP sidecar readiness

The Desktop supervisor accepts the host's nine advertised capabilities (`rpc_v3`, `workspace_fs`, `lsp_bridge`, `git_ops`, `pty_terminal`, `models`, `fleet`, `workflows`, and `charters`) and future names with the same snake_case syntax. Each name starts with a lowercase ASCII letter and consists of lowercase ASCII letters or digits in non-empty underscore-separated segments. The decoder rejects duplicate names and verifies the spawned child PID, protocol name and schema, canonical `127.0.0.1` endpoints, and a matching nonzero port for HTTP and WebSocket. [Decoder](../../../crates/kiana-desktop-core/src/sidecar/http.rs) · [Supervisor regressions](../../../crates/kiana-desktop-core/tests/http_sidecar_readiness.rs)

The headless live-sidecar test passed against the original REL-S3 executable at `/data/cargo-target/debug/kiana-host` with an isolated offline profile. It verified endpoint discovery, local origin admission, public origin rejection, restart, token rotation, and shutdown. [Live-sidecar test](../../../desktop/src-tauri/tests/live_host_backend.rs)

## P1-3 · Tauri CSP

The Rust golden matches the shipped JSON CSP byte for byte. `script-src` allows `'self'` and `'wasm-unsafe-eval'`. `connect-src` allows local IPC, loopback, and `data:` for Ghostty WASM. The policy contains zero public domains and keeps `frame-ancestors 'none'`. [Rust golden](../../../desktop/src-tauri/src/security.rs#L13) · [Shipped CSP](../../../desktop/src-tauri/tauri.conf.json)

The shell-contract test reaches its assertions after the golden equality check and fails at line 30, which expects `script-src 'self';`. Its following connection-source assertion also expects `connect-src` to end before `data:`, and its `unsafe-eval` substring check matches `'wasm-unsafe-eval'`. Updating these expectations requires write access to `shell_contract.rs`, which is outside this repair's writable paths. The headless shell smoke test and the independent policy check passed. [Shell contract](../../../desktop/src-tauri/tests/shell_contract.rs#L19)

## Verification

The requested commands ran on Linux with `COLORTERM=truecolor`, `CARGO_INCREMENTAL=0`, an empty `RUSTC_WRAPPER`, `CARGO_TARGET_DIR=/data/cargo-target`, and `CARGO_BUILD_JOBS=2`.

| Check | Result |
| --- | --- |
| `cargo fmt -p kiana-desktop-core -- --check` | PASS. |
| `cargo clippy --locked -p kiana-desktop-core --all-targets -- -D warnings` | PASS. |
| `cargo nextest run --locked -p kiana-desktop-core --test-threads 4` | PASS, 67/67 with zero skipped, including both new readiness regressions. |
| `cargo test --locked --manifest-path desktop/src-tauri/Cargo.toml --lib --test shell_contract` | Exit 101. Library tests 4 passed. Shell contract 7 passed and 1 failed on the stale expectation above. |
| `python3 scripts/check_desktop_isolation.py` | PASS. |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | PASS, 2/2. |
| `cargo test --locked --manifest-path desktop/src-tauri/Cargo.toml --test live_host_backend live_http_sidecar_restarts_and_restricts_origins -- --ignored --exact` | PASS, 1/1, with `KIANA_OFFLINE=1`, a temporary `KIANA_CODING_AGENT_DIR`, and the existing `KIANA_HOST_BIN`. |
| Independent Rust-to-JSON CSP comparison and directive checks | PASS. Byte equality, Ghostty script and connection sources, local-only URLs, and frame ancestors. |
