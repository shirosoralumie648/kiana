# Wave P3 Worker A result

- Cleared all 18 strict CPO findings in `kiana-rpc-print`. CLI and daemon diagnostics keep their original output streams and legacy RPC compatibility messages keep their original bytes.
- The authenticated HTTP and WebSocket LSP routes share the startup session's manager. Other trusted Spaces retain a manager built from their resolved settings, which a matching agent session also reuses. Both routes support open, change, save, and close notifications, completion and item resolution, hover, definition, type definition, implementation, references, document and workspace symbols, prepare rename, rename, and code actions. Rename and code-action edits that leave the Space return `403 E_PATH_OUTSIDE_WORKSPACE`.
- WebSocket diagnostics relay server pushes and replay cached or settled reports after document synchronization. Pull-based servers receive bounded retries while indexing. Monaco displays the resulting markers and clickable entries under Alt+6, and routes completion, type definition, rename, and code actions through the same bridge.
- Document synchronization uses saved file contents. POLISH-S2 exposes disk-backed lifecycle methods, so the daemon cannot forward unsaved Monaco text through the shared manager within this slice. Monaco applies supported text edits as drafts using the existing save flow.

## Verification

Cargo used the requested environment and shared target. The largest LSP bridge file has 337 production lines and the longest production function has 90 lines.

| Check | Result |
| --- | --- |
| `cargo fmt -p kiana-rpc-print -- --check` | Passed. |
| `cargo clippy --locked -p kiana-rpc-print --all-targets -- -D warnings` | Passed. |
| `cargo nextest run --locked -p kiana-rpc-print --test-threads 4` | 344 passed, 0 failed, 26 skipped. Run ID `9d80295f-6da7-47d0-800e-12f124ccc63f`. |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks. |
| `python3 scripts/check_desktop_isolation.py` and `python3 scripts/check_i18n_catalog.py` | Passed. |
| `npm run build`, `npm test`, and `npm run check:branding` | Passed. 86 Node tests and 79 Vitest tests. The Alt+6 regression covers click navigation, split lifetime, diagnostics clearing, and late reports. |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | 18 to 0 findings in `kiana-rpc-print`. The workspace scan reports 22 findings outside this slice. |
| Legacy host LSP smoke and synthetic wire smoke | Passed against the rebuilt host. The default and alternate trusted Spaces each used one server PID across HTTP and WebSocket. The smokes covered document sync, live diagnostics, and out-of-Space rename rejection on both transports. |
| Playwright REL-S3 Journey 3 | Passed 3/3 against the rebuilt host and production desktop UI. rust-analyzer 1.99.1 launched once. F12, workspace symbols, and stale ETag recovery passed. Alt+6 displayed a button with `expected u32, found &'static str` at `main.rs:5:18`. |

[Journey 3 Problems screenshot](/tmp/kiana-polish-s3-verify.dhwQae/evidence/rel-s3-journeys-1-3-REL-S3-befc2-P-and-protects-a-stale-ETag/journey-3-problems.png)
