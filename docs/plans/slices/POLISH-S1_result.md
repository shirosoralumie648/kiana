# Wave P1 result

## Changes

- Cleared all 22 scoped strict CPO findings. Kept CLI messages on their original streams and retained the exact externally visible compatibility diagnostics.
- Updated config test serializers and the keybinding fixtures and assertions for `tui.editor.expandPaste` and `tui.altScreen.toggleMouse`. Registered six environment names and the redacted MCP credential namespace.
- Exposed `SharedLspBridge` through `kiana-tools`. `LspToolOptions::shared_bridge` retains the manager used by the model-facing tool factory. A routed document keeps the same client for completion resolution and diagnostics. Editor requests preserve the server's raw result, including opaque data and rename WorkspaceEdit JSON.
- Added fake-server coverage for sharing a single server, routing all requested query methods, disk-backed synchronization and monotonic versions, and live, cached, and stable diagnostics.
- Aligned the export HTML and extension ANSI goldens with the current theme tokens and verified the embedded export JSON payloads byte for byte. Made the Bash cwd regression run under a temporary workspace root and kept both LSP timeout paths under the same structured error name.

## Scope limit

Disk-backed didOpen, didChange, didSave, and didClose use the existing client's document store and wire notifications. Unsaved editor text remains blocked within the authorized paths. The public `LspClient` document APIs read the workspace file, and its notification writer and version store are private. Sending editor text on the same connection requires an API in `kiana-lsp` that shares its document state and keeps disk reads from replacing the live editor buffer.

## Verification

All Cargo commands used `COLORTERM=truecolor TERM=xterm-256color CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`. Nextest ran with `NO_COLOR` unset.

| Check | Result |
| --- | --- |
| Strict CPO JSON | Zero findings across the seven scoped crates. The workspace scan exits 1 with 62 out-of-scope findings. |
| Strict WASM portability | 7/7 passed. |
| Architecture ratchet and serde | 2/2 passed. No `serde_json::to_string` calls in the seven crates' production sources. |
| LSP size limits | Largest file 450 production lines. Largest function 116 lines. |
| Workspace formatting | Passed `cargo fmt --all -- --check`. |
| Seven-crate all-targets Clippy with `-D warnings` | Passed. |
| Seven-crate locked nextest | 3,910 passed, zero failed, and one ignored fixture generator. Run ID `ec0a8230-1d23-4325-a24a-a674a6355390`. |

The workspace manifest, lockfile, and architecture ratchet retained their initial SHA-256 hashes.
