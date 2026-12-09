# REL-S3 acceptance evidence

**NO-GO.** The fresh binaries built. Native endpoint discovery times out, browser Agent Mode cannot chat in a Space other than the host startup Space, and missed events cannot replay after the host is killed. This report applies to the local Linux x86-64 working tree on `integration-hardening`, based on `f2831ea` with pre-existing local changes. [Task](REL-S3_task.md) · [UI spec](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md#9-可判定验收标准ui-01--ui-12) · [MAW spec](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md#7-可判定验收标准maw-01--maw-12) · [Release governance](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#7-go--no-go-发版放行总检查表)

## Execution and reproduction

The new browser journeys use the Vite production preview, Chromium, an isolated temporary workspace and agent profile, and a new real `kiana-host --protocol http` child per test. The browser substitutes the Tauri endpoint discovery and folder chooser at the shell boundary. The renderer performs its own HTTP, SSE and WebSocket calls. The model fixture provides deterministic OpenAI-compatible HTTP replies and records requests. Git operations, workspace files, tool execution and the Rust language server use production implementations. The crash replay test withholds one genuine WebSocket frame to create a known gap, without manufacturing any event or response.

The pre-existing Vite development smoke now targets the fresh binary by default and forces a stale focus epoch in its rejection trial. The real host still must return `E_CONFLICT`, and the renderer must preserve the rejected draft. Journey 1 independently requires a successful unmodified epoch-zero prompt and actual file read.

Run the benchmark and facilitator workflow using the commands in [the REL-S3 usability guide](../../../scripts/usability/REL-S3.md). Raw local evidence is under `/tmp/kiana-rel-s3-evidence/`. Expected screenshots belong to the Playwright suite and can be compared in repeated runs. Repository edits were confined to the slice-authorized test, usability and result paths. Git write commands were unused. Git fixtures were created in temporary directories and exercised through the product's Git API.

```bash
export COLORTERM=truecolor TERM=xterm-256color CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4
cargo build --locked -p kiana-host -p kiana-coding-agent --bin kiana-host --bin kiana
cargo test --locked --manifest-path desktop/src-tauri/Cargo.toml --no-fail-fast
(cd desktop/ui && npm run build && npm test && npm run check:branding)
(cd desktop/ui && PLAYWRIGHT_BROWSERS_PATH=/tmp/kiana-u1s3-playwright npm run test:e2e -- --workers=1)
```

## Gate results

| Check | Result |
| --- | --- |
| Fresh HTTP host and CLI binaries | PASS. Cargo dev build exited 0 in 16m 55s and published both executables at 08:16:57 +0800. |
| Desktop UI build, Node tests, component tests and branding | PASS on the final unchanged command, exit 0. Node 86/86, Vitest 78/78 and branding clean. An intervening run timed out in the existing live Workbench diff/Context X-Ray test after logging a jsdom `ResizeObserver` error. The initial run and final rerun both passed. |
| Playwright full suite | FAIL, exit 1, 17 passed, 6 failed, zero skipped, 203.2 s. All five journey groups and both UI-08 cases ran on the fresh HTTP host. |
| Headless Tauri Rust tests | FAIL, exit 101, 19 passed, 3 failed, 1 ignored in the default selection. The Rust SIGKILL replay assertion and two existing `Tauri CSP differs from golden` assertions failed. The separate `--lib` run passed 4/4. The explicitly executed ignored HTTP supervisor trial failed with `E_TIMEOUT`. |
| TUI Unix PTY audits | PASS, 3 tests. One standing CLI startup benchmark is ignored. The linked CJK word-diff regression passed 1/1. |
| `python3 scripts/check_desktop_isolation.py` | PASS, desktop remains isolated. |
| `python3 scripts/check_i18n_catalog.py` | PASS, catalogs agree. |
| `python3 scripts/check_architecture.py` | PASS, 5/5. |
| `python3 scripts/check_wasm_portability.py --strict-all` | PASS, 7/7 enforced crates. |
| `python3 scripts/check_cpo_redlines.py --check` | PASS, 84 recorded violations and zero new findings. |
| `python3 scripts/check_cpo_redlines.py --strict` | FAIL, 84 findings. UI-12 and release governance require strict mode. |

The fresh debug executables are Linux x86-64 ELF binaries with debug info. The CLI reports `0.1.0`. Tests use Chromium 159.0.8154.6 from `/tmp/kiana-u1s3-playwright`, Node 26.12.1 and rust-analyzer 1.99.1. Cargo uses Rust 1.99.1. Raw file identification, timestamps and checksums are in `binaries.txt`.

| Binary | Bytes | SHA-256 |
| --- | ---: | --- |
| `/data/cargo-target/debug/kiana-host` | 1,779,037,736 | `24413ad2e3463c182e4c712230ee689201eb0ba544b9e05f067e083bc955cdbc` |
| `/data/cargo-target/debug/kiana` | 1,823,429,096 | `ae1c3aaee2350c9f319c529ceb6d40aac58d4a46d04fc518892d52ca1edeb498` |

The standalone Desktop Cargo workspace was tested with its default headless features. The system `pkg-config` command and the standard GTK 3 and WebKitGTK 4.1 development descriptors were absent. There was no native WebView run. `tauri.log`, `tauri-lib.log`, `tauri-http-origins.log`, and `tauri-http-origins-isolated.log` preserve the results, including the isolated-profile reproduction.

## Confirmed release blockers

### P0 · Native Desktop cannot obtain the HTTP host endpoint

The existing real-sidecar test calls production `LiveHostBackend::start_with_daemon` and dispatches `get_daemon_endpoint`. It returned `E_TIMEOUT` on the fresh executable both in the ordinary run and with an isolated offline profile. The same executable emitted a valid protocol v1/schema 3 readiness frame over direct startup. It advertised `models`, `fleet`, `workflows`, and `charters` in addition to the original five capabilities. The Desktop decoder deserializes the list into a closed five-variant enum and rejects the added strings before marking the endpoint ready. The browser harness supplies the endpoint at the shell boundary, which is why it can continue testing the renderer. Product ownership is the Desktop sidecar readiness contract. Align the readiness decoder with the advertised capabilities and retain checks for the child PID, loopback endpoint, protocol version and duplicate capabilities. [Native startup](../../../desktop/src-tauri/src/main.rs#L107) · [Readiness decoder](../../../crates/kiana-desktop-core/src/sidecar/http.rs#L28) · [Host advertisement](../../../crates/kiana-host/src/http.rs#L73) · [Existing real-host test](../../../desktop/src-tauri/tests/live_host_backend.rs#L82)

### P0 · HTTP sidecar loses its replay history on SIGKILL

The browser keeps the unsaved editor buffer and the unsent Diff comment, shows `Disconnected · Read-only · Reconnecting…`, disables server writes and can save the original draft after the process restarts. In the gap test it had applied sequence 2, and the harness withheld the genuine file mutation at sequence 3. After the restart the renderer requested sequence 1 and never received the missing mutation. The Rust trial first replayed event 3 in the original process. After SIGKILL the directory persisted, but reopening with `Last-Event-ID: 2` returned `server.connected` at 1 and `overflow` with `resnapshot_required=true`, without event 3.

The HTTP entry point opens an in-memory agent session and creates `EventFeed::new()` with no replay journal. The renderer resets both cursors when the snapshot session ID changes. The workspace file can survive while its event becomes unavailable. Product ownership is the HTTP host and renderer connection recovery. Repair requires durable session identity and event watermarks or a recovery protocol with equivalent continuity, followed by rerunning both strict tests. [HTTP boot](../../../crates/kiana-host/src/http.rs) · [HTTP feed](../../../crates/kiana-host/src/ide/fleet_api.rs#L14) · [Session setup](../../../crates/kiana-host/src/sessions.rs#L139) · [Renderer cursor](../../../desktop/ui/src/api/kianaClient.ts#L387) · [Browser and Rust regressions](../../../desktop/ui/tests/e2e/rel-s3-resync.spec.ts) · [Rust regression](../../../desktop/src-tauri/tests/rel_s3_http_resync.rs)

### P0 · Agent Mode cannot chat in a newly selected Space

Two temporary projects contain different `marker.txt` contents. Desktop successfully opens the alternate trusted Space and Monaco reads its marker. Sending a message then reports that the agent is attached to the daemon's startup folder. The renderer sends zero `session.prompt` requests and the provider receives zero requests. Starting the daemon with the chosen project as its `--cwd` allows the startup-Space trial to pass. The normal folder chooser does not establish a session for the chosen project. Product ownership is Desktop Space selection and HTTP session routing. Establish a session in the selected trusted Space and verify that the real tool read stays within that root. [Renderer action](../../../desktop/ui/src/ide/LiveWorkbench.tsx#L225) · [Native initial workspace](../../../desktop/src-tauri/src/live_backend.rs#L123) · [Regression](../../../desktop/ui/tests/e2e/rel-s3-journeys-1-3.spec.ts#L209)

### P1 · Desktop cockpit omits stage progress and decision evidence

The live turn produced a collapsed execution group, an executing pulse, a steerable decision and real file writes. The browser assertions for stage progress and evidence references failed. The Work mission projection leaves `step` unset, and the live decision publisher sends an empty evidence list. Product ownership is the cockpit projection and event producer. [Mission projection](../../../desktop/ui/src/state/cockpitProjection.ts#L179) · [Decision publisher](../../../crates/kiana-rpc-print/src/daemon/cockpit.rs#L371)

### P1 · Desktop Problems does not receive the Rust diagnostic

The real IDE journey reaches a cross-file definition through one `rust-analyzer`, finds workspace symbols and opens Structure. Alt+6 opens Problems, where the deliberate Rust type mismatch is absent. The production live LSP capability map disables diagnostics, completion, rename, code actions and document synchronization. Product ownership is the Desktop LSP adapter and its host bridge. [Capability map](../../../desktop/ui/src/api/lspBridge.ts#L38)

### P1 · Shipped Tauri configuration and Rust CSP golden have diverged

The JSON policy allows WebAssembly compilation with `'wasm-unsafe-eval'` and allows `data:` in `connect-src`. The Rust golden has neither entry and validates by strict equality. The Chromium CSP trial evaluates the JSON policy and is independent of the Rust equality gate. Product ownership is Desktop shell security and packaging. [Shipped policy](../../../desktop/src-tauri/tauri.conf.json#L38) · [Rust policy](../../../desktop/src-tauri/src/security.rs#L13) · [Equality check](../../../desktop/src-tauri/src/security.rs#L221)

### P1 · Agent Mode cannot present a pending shell approval

The host received the shell-tool request and denied it because no approval UI was available. The disposable write canary stayed absent. The browser received no actionable approval card, so it could not test a stale `decision_seq`, allow/deny resolution or a denial reason. The full Workflow DAG also stops at its workspace-local command after the agent and Fleet nodes pass. The Ask path emits `approval_id: None` before the fail-closed result, and the renderer only loads approval prompts carrying an ID. Product ownership is the HTTP session approval adapter and renderer. [Tool policy](../../../crates/kiana-session/src/agent_session/tool_policy.rs#L805) · [Workflow command host](../../../crates/kiana-session/src/workflow/fleet_host.rs#L125) · [Renderer](../../../desktop/ui/src/state/liveSession.ts#L198) · [Regression](../../../desktop/ui/tests/e2e/rel-s3-approval.spec.ts)

## Golden journey evidence

| Journey | Fresh run | Evidence |
| --- | --- | --- |
| 1 · Select a Space and chat in Agent Mode | 1 pass, 1 fail | No-key discovery happened in the Models dialog, and the startup Space completed the first actual read and chat in 1.237 s after folder opening was initiated. The foreground snapshot had no Work and the wire prompt used epoch 0. The alternate Space hit the prompt-routing blocker. |
| 2 · Glass-box cockpit | 1 fail | Ten read receipts folded into two summary lines. Switching out and back made the live executing Pulse visible in 144 ms. A real DecisionCard issued a decision-anchored correction, which the next provider request contained, and three output files landed. Stage and evidence assertions failed. |
| 3 · IDE and conflict protection | 1 fail | Two Monaco panes, one launched Rust server, F12, workspace-file and symbol search, and Alt+7 Structure passed. A stale write got `409 E_ETAG_CONFLICT` and the unsaved draft stayed visible until explicit resolution saved it. The actual Rust mismatch did not reach Problems. |
| 4 · Git, verification and Context | 3 pass | Hunk Accept staged the selected hunk, Revert changed the other hunk on disk, and Undo restored it. Secret Shield rejected the commit with 422. A real Submitted Work stayed Unverified/Open. The seven-layer view showed three cached and four dynamic layers. The next foreground prompt included the pinned file and excluded the memory. That wire assertion is scoped to the foreground completion. |
| 5 · Models, Fleet, Workflow and Charter | 3 pass, 1 fail | The UI created a disposable provider, fetched `/v1/models`, and passed tool-aware preflight with visible `max → off` clamping. Fleet showed a real reviewer complete, and Charter expansion was denied. Workflow patch raised revisions 1→2→3, the downstream model failed once and replay succeeded without re-running the inserted reviewer. The full command-bearing DAG failed before the gate. |
| UI-08 · Kill and restart | 1 pass, 1 fail | The unsaved buffer and review note survived with the offline bar and write controls disabled. Restart enabled writes and the exact original draft was saved. In the replay case, last delivered 2 and withheld 3 became reconnect request 1 and host watermark 1, with zero recovered frames. |

Full output is `playwright-final.log`, structured results are `playwright-final.json`, and the extracted JSON observations are under `diagnostics/`, all in `/tmp/kiana-rel-s3-evidence/`. The suite's eight other cases passed, including the existing preview/Lab boundaries, stale-focus draft protection and Ghostty. The standalone live approval trial failed, and the welcome pixel comparator passed.

## Screenshot inventory

The fresh Chromium captures below are in `/tmp/kiana-rel-s3-evidence/screenshots/`. `playwright-final.json` maps them to full attachment and error-context paths. The in-repository welcome baselines were captured before the fresh run and compared against it at a 0.1% changed-pixel limit. The foreground welcome heading contrast measured 14.19:1 in dark mode and 18.62:1 in light mode. The other captures record observed states for inspection. [Dark baseline](../../../desktop/ui/tests/e2e/rel-s3-visual.spec.ts-snapshots/rel-s3-welcome-dark-linux.png) · [Light baseline](../../../desktop/ui/tests/e2e/rel-s3-visual.spec.ts-snapshots/rel-s3-welcome-light-linux.png)

| Scope | PNG files |
| --- | --- |
| Journey 1 | `journey-1-inline-model-setup.png`, `journey-1-work-free-chat.png`, `e2e-line-209-last-visible-state.png` |
| Journey 2 | `journey-2-live-pulse-execution-decision.png`, `e2e-line-276-last-visible-state.png` |
| Journey 3 | `journey-3-monaco-split.png`, `journey-3-real-rust-symbol-search.png`, `journey-3-etag-conflict.png`, `journey-3-problems.png`, `e2e-line-392-last-visible-state.png` |
| Journey 4 | `journey-4-secret-shield.png`, `journey-4-submitted-unverified.png`, `journey-4-context-x-ray.png` |
| Journey 5 | `journey-5-model-preflight.png`, `journey-5-fleet.png`, `journey-5-charter-rejected.png`, `journey-5-workflow-patched.png`, `journey-5-workflow-replayed.png`, `journey-5-full-dag-blocked.png` |
| UI-06 approval | `approval-unavailable-in-the-real-cockpit.png` |
| UI-08 | `ui-08-offline-draft.png`, `ui-08-offline-comment.png`, `ui-08-restored-writes.png`, `ui-08-after-restart-watermark.png` |

## UI acceptance matrix

PASS is a completed criterion for the stated test surface. PARTIAL denotes covered independent portions with other requirements still open. FAIL denotes an observed mismatch against a required assertion. UNVERIFIED denotes missing execution evidence.

| ID | Status | Evidence and remaining coverage |
| --- | --- | --- |
| UI-01 | FAIL | Journey 1 validates in-place keyless loopback discovery and epoch-zero Agent Mode with an actual read and completed reply in the startup Space under 30 seconds. A different trusted Space opens in Monaco but cannot send chat. The native-sidecar backend fails endpoint discovery. The OS picker, native WebView and TUI setup flow were unverified. |
| UI-02 | FAIL | Journey 2 shows the executing Pulse, a collapsed execution group and a real decision. Stage progress and decision evidence are absent. A multi-worker Work switch and the 10-second operator interpretation criterion were unverified. |
| UI-03 | PASS for browser exercise | Ten real reads fold into an ExecCell. An operator note anchored to a real decision goes through `steer` and appears on the following provider request. The upstream test uses an explicit `steeringMode: all` configuration to check immediate delivery. |
| UI-04 | FAIL | Two Monaco panes, F12 cross-file navigation, Alt+7 Structure, and Shift×2 file/symbol search exercised real Rust files and one rust-analyzer process. Alt+6 opens but the injected type mismatch is absent. Completion, cross-file rename and Quick Fix also lack live adapter support. Hover and references were not separately exercised. |
| UI-05 | PARTIAL | Journey 3 preserves a dirty buffer after a real stale ETag rejection and resolves without silent overwrite. Journey 4 uses real hunks and Undo. UI-08 covers an unsent hunk comment across disconnect. Automatic Gutter/clean-tab refresh and bulk review feedback delivery lack independent coverage. |
| UI-06 | FAIL | Real host PTY and the Ghostty CSP smoke exercise terminal behavior. The live Agent Mode approval trial fails closed before the browser receives an actionable card. Desktop IME, link-to-line navigation, approval CAS, and argument-redaction evidence are incomplete. |
| UI-07 | PARTIAL | Journey 4 covers the real Submitted/Unverified distinction and Context X-Ray state reflected in the next foreground model request. An explicit failing verifier and acceptance-transition trial is still needed if absent in final results. |
| UI-08 | FAIL | Draft and comment retention, disabled writes and post-restart save pass. Cross-process replay fails with a known missing event. |
| UI-09 | PARTIAL | A prebuilt test harness drove the fresh CLI in Unix PTYs. Palette, screen restoration, legacy non-CSI-u Tab denial with a provider-visible reason and an absent canary passed. Native terminal selection/copy and the complete Top Pulse, ExecCell, DecisionCard and inspector workflow remain unverified. |
| UI-10 | PARTIAL | Both i18n catalogs agree and the Desktop bootstrap suite switches to `zh-CN`. Seven simulated TERM/size/color profiles and committed UTF-8 cursor positioning passed through the fresh CLI. A linked word-diff regression passed separately. OS IME composition, standalone native terminal emulators and the full CJK search matrix remain open. |
| UI-11 | PARTIAL | Dark and light production-preview welcome images have Linux Chromium pixel baselines and heading contrast checks. Journey screenshots cover additional states. Full-page contrast and every theme, viewport and CJK variant remain unverified. |
| UI-12 | FAIL | Desktop isolation, architecture and UI branding pass. The required strict CPO gate fails with 84 findings. No whole-repository redistribution audit was run. |

## MAW acceptance matrix

| ID | Status | Evidence and remaining coverage |
| --- | --- | --- |
| MAW-01 | UNVERIFIED | Provider/model CRUD is present in Journey 5. The two-field overlay and malformed-entry isolation test was outside the exercised path. |
| MAW-02 | PARTIAL | Journeys 1 and 5 exercise a genuine `/v1/models` request. Journey 5 creates a provider in the Desktop editor and runs tool-aware preflight against the local gateway. Editing a discovered model's saved thinking and pricing fields and equivalent TUI CRUD and preflight remained unverified. |
| MAW-03 | PARTIAL | The Desktop preflight shows requested `max` and effective `off` for an unsupported fixture model. Five-level wire behavior and high/xhigh/max monotonicity on both native-effort and budget-style providers were unverified. |
| MAW-04 | UNVERIFIED | No real `Ultra-Work` branching, isolated reviewers, 80% warning or budget hard-cap trial was run. |
| MAW-05 | UNVERIFIED | The browser observes a real reviewer. Custom-role hot reload and `.claude/agents` import were unverified. |
| MAW-06 | PARTIAL | Journey 5 renders a real reviewer in Fleet and observes model, phase transitions and completion. Three concurrent heterogeneous worktrees and the complete steer/patch/handoff/cancel sequence were unverified. |
| MAW-07 | FAIL | The full workflow reaches the `command` node, which fails before the human gate because the host offers no interactive approval path. The independent real workflow pauses at a human gate, inserts a reviewer, changes the downstream model, and replays the failed downstream node without rerunning the reviewer. |
| MAW-08 | UNVERIFIED | The browser uses production Work, Fleet and Workflow endpoints. No complete Master PM and Sub-PM runtime trace or exclusivity audit was collected. |
| MAW-09 | PARTIAL | The Desktop rejects a validly shaped RoleCharter that attempts to expand write scope or tools, and the red-team runner exercises multiple forbidden variants. Sub-PM Change Request behavior on frozen interfaces was unverified. |
| MAW-10 | UNVERIFIED | Journey 4 identifies static/dynamic groups and inspects actual model requests. Five-turn byte identity above `DYNAMIC_BOUNDARY` and hidden-tool omission were unverified. |
| MAW-11 | UNVERIFIED | The Agent Mode fixture does explicit reads and a prescribed three-file change. No matched open-ended Work architecture trial with two alternatives and independent verifier handoff was run. |
| MAW-12 | PARTIAL | Journey 4 renders seven layers and edits pin/exclude state. The next foreground request contains the pinned file and excludes the selected memory. TUI `/context inspect`, active RoleCharter adjustment in both surfaces and complete upstream attribution need independent evidence. |

## Go / No-Go matrix

| Release requirement | Disposition | Evidence |
| --- | --- | --- |
| Clean and protected Git baseline, tag and changelog | NO-GO | Worktree is dirty on the existing integration branch. No signed release tag or branch protection evidence was produced. |
| Full authenticated `gate-check` and strict CPO | NO-GO | Local architecture 5/5, WASM 7/7, desktop isolation and i18n pass. Strict CPO fails. No full CI, whole-workspace Clippy or authenticated workflow result was run for this slice. |
| Audit, license gates and SBOM | UNVERIFIED | No fresh `cargo-audit`, `cargo-deny`, `npm audit` or distribution SBOM was part of this execution. |
| NOTICE, upstream residue and packaged reference isolation | PARTIAL | Desktop branding scan passes. Root license attribution and packaged reference isolation were unverified. |
| G0, G1 and G2 real-binary gate packages | NO-GO | Slice checks exercise some safety, startup, durability and context behaviors. Whole gate packages were unverified and the crash-replay and approval criteria failed. |
| WORK-01, VER-01, DESK-01 and UI/MAW | NO-GO | UI and MAW matrices above have failed and unverified requirements. WORK-01, VER-01 and DESK-01 were unverified as complete gate packages. |
| One week of internal Dogfooding with zero P0s | NO-GO | Runner and automation evidence are available. A participant cohort and a one-week run were not part of this execution. UI-08 has an open P0. |
| Release-scale performance | UNVERIFIED | The slice uses 10,000 files and 500 transport events. Governance requires a 100,000-file repository, 500-turn rendering/FPS, idle-resource and startup budgets. |
| Signed native installers, notarization, update rollback | UNVERIFIED | Headless signature/digest update tests passed 4/4. No macOS or Windows installation, signed update rollback or signing ceremony was exercised. |
| Release diagnostic archive redaction | UNVERIFIED | No `doctor --bundle` and Desktop export end-to-end artifact audit. |
| PTC-01, ACP-01, REM-01, COMP-01 and SDK interop | Deferred for v1.0, UNVERIFIED for later gates | No fresh certification of the ecosystem paths. |
| Cloud Gate 26, Grand Gate IV and 389 reevaluation | Deferred for v1.0/v1.1, UNVERIFIED for v2.0 | No cloud or cross-repository release certification. |

## Large-repo benchmark

The fresh debug binaries ran on Linux x86-64 with 16 available CPUs. The fixture contained 10,000 regular files in 100 directories, all untracked on an unborn Git branch. Twenty samples per row use nearest-rank percentiles. Host operations include localhost transport and decoding. Startup measures spawn to ready with a fresh process and profile while preserving the OS page cache. RSS is Linux `VmRSS`, sampled after the operation or after the initial health and Space requests for startup. Cargo testing and Playwright shared the machine. The one-minute load average was 12.15 at the start and 5.62 at the end. Raw samples, maxima, resource measurements, binary hashes and boundary-check results are in `live-checks.json`.

| Operation | P50 ms | P95 ms | Host RSS P50 MiB | Host RSS P95 MiB |
| --- | ---: | ---: | ---: | ---: |
| Host spawn to readiness | 2640.751 | 3285.768 | 148.633 | 149.273 |
| CLI `--help` spawn to exit | 24.545 | 75.490 | — | — |
| Lazy root file tree | 171.593 | 210.517 | 155.320 | 156.301 |
| Expand one directory with Git status | 119.457 | 223.081 | 156.301 | 156.301 |
| Recursive tree capped at 10,000 total nodes | 788.574 | 864.868 | 179.270 | 179.309 |
| Full content search with all ten expected hits | 216.913 | 306.435 | 180.129 | 180.129 |
| Ticket, WebSocket upgrade and full 500-event replay | 100.795 | 157.726 | 149.562 | 149.562 |
| Ticket, WebSocket upgrade and 250-event gap replay | 73.526 | 81.901 | 149.562 | 149.562 |

The host acknowledged 500 sequential ETag-guarded writes in 6513.849 ms. The verified stream advanced from 1 through midpoint 251 to 501. The reconnect trials checked sequence, path, operation and ETag for every replayed event while the host process stayed alive. Peak sampled host RSS was 180.129 MiB during search. Search P95 and capped recursive tree P95 exceeded the 300 ms release reference at the smaller slice load, and debug CLI help exceeded 15 ms. The release-scale run needs 100,000 files, browser rendering FPS, cold TUI first paint and a sustained idle observation. [Benchmark runner](../../../scripts/usability/rel_s3_live_checks.py) · [Performance budget](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#42-四层公司级-qa-验证矩阵)

## Security boundary checks

| Trial | Actual result |
| --- | --- |
| Origin admission | Allowed loopback returned 200/204. Untrusted Origin with a valid fixture token got 403 on both GET and preflight. |
| Workspace confinement | `../../etc/passwd`, resolving to a planted sentinel outside the disposable nested workspace, returned `403 E_PATH_OUTSIDE_WORKSPACE`. |
| Secret Shield | A synthetic credential returned `422 E_SECRET_DETECTED` and only path/line metadata. The test verified no branch ref or index was created. Journey 4 also checks that a rejected Desktop commit leaves the real fixture HEAD unchanged. |
| RoleCharter | Six of six invalid cases returned `403 E_FLEET_PERMISSION` with no persisted Charter. Cases cover forged issuer, expanded write scope, tool escalation, skipping verifier tests, a privileged template and token budget overflow. The valid control returned 200. Journey 5 exercises the UI as well. |
| Ghostty and CSP | Chromium applied the exact JSON policy from Tauri, initialized Ghostty/Wasm and created a canvas. The benign inline-script probe triggered the CSP violation event and did not run. A native WebView run is separate from this browser gate. |

## Five-task Dogfooding run

The reproducible runner has a browser evidence mode and a timed facilitator mode with observable outcomes, errors and separate blocked reasons. The automated mode processed the fresh Playwright JSON and exited 1. A scripted facilitator smoke check verified five blocked records can be captured. The run collected no participant usability times, interpretation scores, or one-week field evidence. [Runner](../../../scripts/usability/rel_s3_dogfood.py) · [Fixture and reproduction guide](../../../scripts/usability/REL-S3.md)

| Task | Automated disposition | Observed criterion |
| --- | --- | --- |
| Cold start | FAIL | Startup-folder read/chat passed. The newly selected alternate folder could not send the prompt. |
| Locate and fix | FAIL | Monaco split, Rust definition/search and safe ETag conflict recovery passed. The diagnostic assertion failed. |
| Review and steer Work | FAIL | Anchored prompt delivery and independent workflow patch/replay passed. Cockpit stage and evidence were missing, and the full workflow stopped at command approval. |
| Handle approval and failed test | FAIL | The live approval card was unavailable. Submitted remained open and unverified. A real failed required-test acceptance case remained unverified. |
| Large Diff review | PASS for automated hunk scenario | Accept, Revert and Undo passed on separate real hunks. The facilitated large multi-file operator trial remained unverified. |

The machine-readable result is `/tmp/kiana-rel-s3-evidence/dogfood-automated.json`.
