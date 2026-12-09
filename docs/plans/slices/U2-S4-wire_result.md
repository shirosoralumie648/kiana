# U2-S4-wire live Desktop Workbench

## Live mounts

| Surface | Workbench entry point and live data |
| --- | --- |
| `SplitContainer`, `MonacoHost`, `editorStore` | Project Files, search results, and evidence links open files or reveal locations in the editor. Each visited Space keeps its own tabs, pins, splits, and unsaved buffers. Live `workspace.fs_changed` and `cockpit.file_touch` events reach the owning editor store. ETag conflicts retain the local draft and disk revision. `Cmd/Ctrl+L` quotes the selection in the composer, and `Cmd/Ctrl+I` opens a rewrite request bound to its `file_range` anchor. |
| `lspBridge`, `StructurePanel`, `ProblemsVerifyPanel` | `Alt+7` opens Structure and reveals symbols in Monaco. `Alt+6` opens Problems & Verification with active Space diagnostics, one-click anchored repair when diagnostics are available, and current Work verification. |
| `SearchEverywhere`, `WorkspaceSearch` | The toolbar and the JetBrains 300 ms double-Shift gesture open Search Everywhere. Results come from the live tree, workspace symbols, Work list, and shell actions and settings. `Cmd/Ctrl+Shift+F/R` opens workspace find or replace. Applying or undoing a replacement refreshes the affected editor and workspace. |
| `ChangesDiffPanel` | The bottom Changes drawer and editor Diff tab share a single panel with unified and split views. The daemon supplies Git status, diffs, hunk actions, undo, blame, and commit with Secret Shield. Batched inline comments send deduplicated `diff_hunk` anchors to the active session. File-specific footprint events add Work attribution and verification. |
| `FourLayerAcceptance` | Review, Problems & Verification, and the command layout display run and receipt state, explicit Build and Unit Test evidence when supplied, independent verification, and acceptance. The live projection reads `acceptance.get` and resolves advertised verifier evidence through `detail.read`. A receipt of Submitted alone never produces Accepted. Failed checks, stale candidates, and spec/test conflicts withhold Accepted. |
| `ContextXRayPanel` | The active Space receives its live `cockpit.context_xray` report with token buckets, cache hits, and all seven reported System Prompt layers. Pinning and memory exclusion use the daemon's context routes in the Space that owns the session. |
| `keymapStore` | The toolbar switches between JetBrains and VS Code and saves the scheme. Global actions drive search, editor navigation, and drawers. `Cmd/Ctrl+Shift+1/2/3` use the U2-S3 layout bindings for IDE focus, Dual focus, and Multi-Work command, respectively. The layout selector saves the chosen preset as well. |

## Verification

| Command | Result |
| --- | --- |
| `cd desktop/ui && npm run build && npm test && npm run check:branding` | Exit 0. Vite rebuilt `dist` and reported chunks over 500 kB. 86 Node tests and 72 Vitest tests passed. Branding reported `OK: 0 upstream branding or telemetry matches in src or dist.` |
| `python3 scripts/check_desktop_isolation.py` | Exit 0. `OK: desktop remains isolated` |
| `python3 scripts/check_i18n_catalog.py` | Exit 0. `OK: i18n catalogs agree` |
| `npm run test:components -- tests/live_workbench.test.tsx` from `desktop/ui` | 3 passed. Covers the live editor and event routing, search and keymap switching, Structure, Git and Context X-Ray controls, and the acceptance evidence gate. The daemon fixture injects a diagnostic to exercise the repair request. |
| `PLAYWRIGHT_BROWSERS_PATH=/tmp/kiana-u1s3-playwright npm run test:e2e -- tests/e2e/live-daemon.spec.ts --grep 'Workbench renders real diff' --output /tmp/kiana-wire-playwright.OWpf9t` from `desktop/ui`, with an existing daemon binary | 1 passed in 29.8 seconds. Exercised real Monaco, Git diff, PTY, and reconnect at 1280×720. The draft and diff layout survived daemon restart, and Save wrote the draft to disk. Zero Solid ownership warnings or page errors. |

The live daemon currently omits separate Build and Unit Test results, so the panel labels those checks as unreported when evidence is absent. The live LSP bridge exposes the daemon's advertised capabilities. Completion, type definition, diagnostics, semantic rename, and quick-fix discovery are unavailable from that host today. Agent footprints lack the revision-bound Git hunk ID needed for direct gutter reversal. The local desktop RPC has no `/compact` or `/handoff` mutation. Browser verification used the staged daemon. Native Tauri interaction and the effect of context mutations on the next model request remain unverified.
