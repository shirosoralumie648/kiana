# U1-S1 local HTTP daemon

`kiana-host --protocol http` serves the Local IDE protocol on a loopback IP. The first stdout line is the `kiana-local-http-v1` readiness frame with the bound HTTP and WebSocket URLs, host PID, schema 3, and the capability list defined in the slice. The daemon reads its bearer credential from the named environment variable and removes it from the host environment before starting the runtime. WP21 and ACP continue to use stdio.

The HTTP host reuses the daemon control plane, pairing, health, one-use event tickets, replay, and live WebSocket and SSE delivery. Both stream transports accept `from_seq` and report when a client needs a fresh snapshot. The IDE routes authenticate requests before resolving workspace paths. Browser requests accept loopback and Tauri origins. `/events` and terminal WebSockets accept bearer authorization or a short-lived, origin-bound ticket. Requests that supply a bearer token in the URL are refused.

- Spaces register local directories and report branch, linked-worktree status, and workspace trust. Tree reads include Git status and the Agent footprint field. File reads expose an ETag and a bounded preview. Saves compare the disk revision and replace the file atomically, with a 409 response containing the current disk revision and content when the ETag is stale. Successful file mutations emit `workspace.fs_changed`.
- Filesystem routes reject escapes and protected Git metadata with `403 E_PATH_OUTSIDE_WORKSPACE`. Linux filesystem operations anchor paths with directory descriptors. Git status and grouped diff run read-only commands and include parsed hunks.
- Trusted Spaces can start interactive PTY sessions with input, output, resizing, interruption, and exit notifications. The terminal inherits an environment allowlist and uses the selected workspace sandbox. Pending and attached sessions have bounded capacity and are cleaned up on expiry, disconnect, or shutdown.
- The event feed projects tool lifecycle cells and recorded approval or steering decisions. `steer` validates decision, plan-step, diff-hunk, and file-range anchors and passes the references to the existing steering queue for the host session.
- The desktop runtime supervises the HTTP sidecar and exposes `get_daemon_endpoint` and `pick_folder` to the main window. Each launch gets a fresh 32-byte random token. The existing WP21 desktop connection remains available for the current UI. The WebView CSP permits the loopback daemon, native IPC, and the Monaco worker and style sources.

## Scope and platform details

- The live agent session belongs to the host startup directory. Opening additional Spaces registers their filesystem and Git roots. The HTTP session is in memory.
- Worktree creation is deferred. The `work:<uid>` diff scope has no Work-specific changes to return in this slice. The advertised `lsp_bridge` capability follows the specified readiness frame. The LSP route is outside this slice.
- Interactive PTY support requires Linux Bubblewrap or macOS Seatbelt. Windows, Linux configurations that select Landlock, and background task attachment have no PTY implementation in this slice. File deletion supports regular entries and directory trees, with protection for nested Git metadata. Non-Linux filesystem handling revalidates the canonical path before applying operations and lacks Linux descriptor anchoring.
- The native picker uses AppleScript on macOS, Windows Forms on Windows, and Zenity or KDialog on Linux. The desktop manifest's default build passed. The graphical `tauri-runtime` feature could not be compiled on this machine because `pkg-config` and the GTK/WebKit development metadata were absent.

## Verification

Every Cargo command used `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`.

| Command | Result |
| --- | --- |
| `cargo fmt -p kiana-host -p kiana-rpc-print -p kiana-desktop-core -- --check` | Passed |
| `cargo clippy -p kiana-host -p kiana-rpc-print -p kiana-desktop-core --all-targets -- -D warnings` | `cargo clippy: No issues found` |
| `cargo nextest run -p kiana-host -p kiana-rpc-print -p kiana-desktop-core --test-threads 4` | 427 passed, 26 skipped |
| `cargo check --manifest-path desktop/src-tauri/Cargo.toml` | Passed |
| `python3 scripts/check_desktop_isolation.py` | `OK: desktop remains isolated` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `Architecture checks: PASS (2/2)` |
| `python3 scripts/check_cpo_redlines.py --check` | `PASS`, zero new violations |
| `cargo build --locked -p kiana-host --bin kiana-host` | Passed |
| `python3 crates/kiana-host/tests/http_live.py /data/cargo-target/debug/kiana-host` | Passed |
| Desktop `live_host_backend` test `live_http_sidecar_restarts_and_restricts_origins` with the rebuilt host | 1 passed |

The real-process smoke test used a temporary workspace and a read-only Git test fixture. It checked the raw JSONL bytes, both wildcard bind rejections, one-use pairing, Bearer and Origin checks, CORS, v3 negotiation and anchored steering, file preview and path confinement, ETag conflict, Git hunks, WebSocket and SSE replay, and PTY input, resize, exit status, and isolation from daemon credentials and the host PID namespace.

```text
PASS exact real-process handshake and non-loopback bind rejection
PASS local pairing and single-use code
PASS health, bearer and Origin checks, CORS, v3 handshake and anchored steer
PASS Space metadata, Git status/diff, atomic save, ETag conflict, file ops, path isolation, WS and SSE replay
PASS PTY ticket, cwd confinement, input/output, resize, secret filtering and exit status
```

A second real-process test used the bare HTTP command and confirmed that a read-only v3 negotiation rejects a later `steer` request.

The desktop integration test exercised `get_daemon_endpoint` through the desktop command dispatcher. It confirmed the three native Tauri origins, rejection of a public origin, token rotation at restart, rejection of the old token, and listener shutdown.

The architecture scan found a maximum of 513 production lines, 104 lines in a function, and 52 inline test lines across the daemon modules and the new or updated host and sidecar modules checked for the slice. It found zero prohibited serde wire calls. Root `Cargo.toml`, both workspace lockfiles, and the architecture baseline matched their initial hashes. Existing changes outside the slice were present when work started.
