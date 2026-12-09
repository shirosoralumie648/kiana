# M0-S2 result

## Implementation

- The model runtime discovers gateway catalogs through the provider’s model-list endpoint. `models-store.json` records each endpoint’s ETag and fetch time, reuses entries after `304`, restores entries on startup, and serves the last usable catalog during an outage. Discovered models merge between the seed catalog and the user’s model patches. [Gateway discovery](../../../crates/kiana-config/src/models/remote_catalog/gateway.rs), [runtime catalog integration](../../../crates/kiana-config/src/models/runtime/discovery.rs)
- Preflight sends a short streaming inference request through the production adapter. It checks for the first model packet and optionally requires the provider to stream the sentinel tool call. It reports the requested effort, the observed effective effort, any token budget and warnings. When the provider accepts the wire request without confirming its internal effort, the result identifies that limit. [Preflight](../../../crates/kiana-config/src/models/remote_catalog/preflight.rs)
- The authenticated Local Daemon serves catalog, provider CRUD, discovery and preflight routes. Provider edits merge into the writable `models.json` and preserve untouched values. A saved edit serializes the document as formatted JSON, so existing JSONC comments are dropped. The public catalog reports sources, diagnostics and effective budgets. Successful preflight publishes the durable `model.effort_applied` event. [REST handlers](../../../crates/kiana-rpc-print/src/daemon/ide/models_api.rs)
- Desktop Settings exposes provider and model edits, discovery and preflight, including the six reasoning budgets, token limits, rates and `extraBody`. In the TUI, open **Ctrl+K → Switch model** to filter model rows, view sources, use **Tab** to select the requested effort, **Ctrl+D** to discover, and **Ctrl+P** to preflight. The TUI displays completed jobs on redraw and supports model switching through the existing selection action. [Desktop Settings](../../../desktop/ui/src/ide/settings/ModelsSettings.tsx), [TUI model manager](../../../crates/kiana-interactive/src/cockpit/model_manager.rs)
- The HTTP daemon admits epoch-zero Agent Mode chat without a Work lease through the existing authorization, idempotency and turn lifecycle. Focused requests continue through the Work epoch check. The Tauri CSP adds `wasm-unsafe-eval` to `script-src` and `data:` to `connect-src` for the bundled Ghostty module. [Local control](../../../crates/kiana-rpc-print/src/daemon/local_control.rs), [Tauri configuration](../../../desktop/src-tauri/tauri.conf.json)

## Acceptance evidence

- `maw_02_loopback_discovery_crud_preflight_and_effort_event` drove a real `kiana-host` process against an OpenAI-compatible loopback server. For a request at `max`, the fixture captured `high` and a 3,000-token budget in the gateway request, received the sentinel tool call, and checked the matching preflight response and durable event. It also verified provider and model edits, ETag reuse, restart and offline replay, credential redaction, and provider deletion. [MAW-02 integration fixture](../../../crates/kiana-host/tests/http_models.py)
- `http_agent_chat_without_work_keeps_focused_epoch_cas` opened an HTTP session with no Work focus, sent `session.prompt`, received an actual loopback assistant reply over SSE, and verified retry idempotency. It then focused a real V3 Work and confirmed that an epoch-zero request receives `focus_epoch_mismatch`. [Agent Mode integration fixture](../../../crates/kiana-host/tests/http_agent_chat.rs)
- The Desktop component test exercises the live Settings entry against mocked authenticated daemon responses. The Playwright test loads the actual Ghostty module under the checked-in Tauri CSP and checks that it attaches a canvas in Chromium. [Settings test](../../../desktop/ui/tests/unit/models_settings.test.tsx), [Ghostty CSP test](../../../desktop/ui/tests/e2e/ghostty-csp.spec.ts)

## Verification

Rust commands ran with `COLORTERM=truecolor`, `CARGO_INCREMENTAL=0`, an empty `RUSTC_WRAPPER`, `CARGO_TARGET_DIR=/data/cargo-target`, and `CARGO_BUILD_JOBS=4`.
The final nextest runs also used `TERM=xterm-256color` and unset the inherited `NO_COLOR`, so the rendering goldens exercised truecolor.

| Check | Result |
| --- | --- |
| `cargo fmt --all --check` | Passed |
| `cargo clippy --locked -p kiana-host -p kiana-rpc-print -p kiana-interactive --all-targets -- -D warnings` | Passed |
| `cargo clippy --locked -p kiana-config --lib` with the 20 model, catalog and provider test targets and `-D warnings` | Passed. The existing `settings_manager_bug.rs` serializer lints are outside this Clippy scope. |
| Focused `cargo nextest run` across `kiana-config`, `kiana-host`, `kiana-rpc-print` and `kiana-interactive` | 6 passed, including the two real-host tests, gateway cache and native-provider tests, and TUI palette tests. |
| Full `cargo nextest run --locked -p kiana-config -p kiana-host -p kiana-rpc-print -p kiana-interactive --no-fail-fast` | 2,724 passed, 10 failed, 27 skipped. All 10 failures are the existing config checks described below. |
| `npm run build && npm test && npm run check:branding` in `desktop/ui` | Passed, including 86 Node tests and 74 component tests. Vite reported its chunk-size warning. |
| `npm run test:e2e -- tests/e2e/ghostty-csp.spec.ts --reporter=line` in `desktop/ui`, with `PLAYWRIGHT_BROWSERS_PATH=/tmp/kiana-u1s3-playwright` | 1 passed in Chromium headless |
| `python3 scripts/check_desktop_isolation.py` | Passed |
| `python3 scripts/check_i18n_catalog.py` | Passed |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks |
| `python3 scripts/check_cpo_redlines.py --check` | Passed with zero new violations |

## Full-suite baseline failures

- Nine keybinding tests expect counts, default tables or a schema that predate `tui.editor.expandPaste` and `tui.altScreen.toggleMouse`. The keybinding source and inline count test are outside this slice’s writable paths. [TUI keybinding definitions](../../../crates/kiana-tui/src/keybindings.rs), [config keybinding tests](../../../crates/kiana-config/tests/keybindings.rs)
- The environment registry scan finds six pre-existing unregistered literals across the SDK, codemode, memory, sandbox, and TUI sources. They are `KIANA_BIN`, `KIANA_CODEMODE_WARM_CACHE_PROBE`, `KIANA_DISABLE_MEMORY`, `KIANA_MCP_`, `KIANA_NOTIFICATIONS`, and `KIANA_REDUCED_MOTION`. [Environment registry test](../../../crates/kiana-config/tests/env_registry.rs)
