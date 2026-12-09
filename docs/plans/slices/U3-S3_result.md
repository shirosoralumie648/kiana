# U3-S3 TUI selector retirement and terminal checks

## Routes

The interactive routes share the cockpit editor slot. Closing a panel restores the composer and its draft. Approval prompts continue to use BottomPane and take priority over ordinary panel input.

| Previous selector | Entry points | Actions on the replacement route |
| --- | --- | --- |
| Settings | `/settings`, `/config`, and the Settings and Configuration palette entries | The audit mapped 43 top-level settings (41 without image support) and five specialized nested rows. Search, Enter and Space, cancellation, live updates, fixed and automatic themes with preview and restore, per-model thinking, and warnings use the same settings callbacks. |
| Configuration | In-session `/config`, the Configuration palette entry, and standalone `kiana config` | The in-session alias uses the settings panel. The standalone cockpit resource page keeps grouped search, arrows, paging, Tab to switch scopes with the search intact, Enter and Space to change a resource, and Esc or Ctrl+C to close. Project controls retain inherit, enable, and disable states. |
| Conversation tree | `/tree`, the Conversation tree palette entry, the configured `app.session.tree` binding, and double Escape when configured for tree navigation | Search, move and page, navigate a branch, fold and unfold, choose any of the five filters directly or cycle in both directions, copy a message, edit or clear a label, and toggle label timestamps. The host handles branch summaries, cancellation, and draft restoration. |
| Sessions | `/resume`, the Switch session palette entry, the configured `app.session.resume` binding, and standalone `--resume` | Tab switches between current-directory and all sessions. Search retains text, quoted tokens, and regex. The compact rows keep move and page, all three sort modes, name and path toggles, preview via configurable keys including legacy Right, resume, rename where available, confirmed trash, and active-session protection. |
| Permissions | `/permissions` and the Permissions palette entry | Tab, Shift+Tab, or arrow keys switch the Allow, Ask, Deny, and Workspace tabs. Navigation and paging, `/` filter, `m` mode, `r` refresh, rule and workspace-directory add or removal, scoped writes, and confirmation remain available. The approval prompt supports legacy input and Tab rejection with a reason through BottomPane. |
| Tasks | `/tasks` and the Tasks palette entry | Search and navigate tasks, inspect details with Enter or Tab, refresh with `r`, cancel with `c`, and inspect, scroll, or reload the bounded output tail. |

Removed the 3D animation engine and its fallback, Armin, the Earendil announcement, and the `/arminsayshi` and `/dementedelves` handlers. The crate no longer compiles or exports the announcement asset module. The asset source and image are outside this slice's writable paths. The inert `easter-egg` Cargo feature remains declared in the protected crate manifest.

The REL-S4 workflow assertions cover the current signed packaging and distribution check. The positive fixture test uses the release checker's maintained self-test, including its portable installer inspection substitute. The missing-changelog fixture exercises the archive checker directly. Other tests still use the older files as CLI self-update fixtures.

## Strict CPO scope conflict

The CPO baseline check passed with zero new findings. The strict scan found 13 existing findings in the interactive crate after the startup model-scope message moved to the terminal output path. There were zero strict findings in the allowed interactive production paths.

| Protected source | Strict findings |
| --- | ---: |
| [Workbench command documentation](../../../crates/kiana-interactive/src/workbench/core/commands.rs#L24) | 3 |
| [Workbench governance documentation](../../../crates/kiana-interactive/src/workbench/operations/governance.rs#L51) | 7 |
| [Workbench review contract](../../../crates/kiana-interactive/src/workbench/review/contract.rs#L11) | 3 |

The zero-finding crate-wide requirement conflicts with the writable path list. All 13 entries are internal milestone references in `workbench/**`. The strict scan therefore exits 1.

## Terminal and CJK regression coverage

The integration tests drive the Cargo-built `kiana` executable through a Unix pseudoterminal. They use temporary settings and working directories, offline startup, and a fixture model configuration. The multiplexer case simulates both TERM profiles. The keyboard case uses a local mock provider and checks the tool result the provider receives.

| Case | Evidence expected from the child |
| --- | --- |
| `TERM=xterm-256color`, `COLORTERM=truecolor` | A complete frame with RGB SGR and a working Ctrl+K palette |
| `TERM=xterm` | A complete frame using the basic 16-color SGR palette |
| `NO_COLOR=1` | No color SGR in the complete frame |
| `TERM=dumb` | A usable monochrome frame |
| 60×20 | Width-bounded composer and palette |
| tmux and screen | Indexed color under both simulated TERM profiles |
| Legacy non-CSI-u input | Tab opens the denial reason field. The reason reaches the provider in the denied tool result and the command's sentinel file is absent. |

The CJK tests check a 60-column composer with committed Unicode text, verify hardware cursor columns across two double-width characters, and check that the diff highlights only the changed Chinese tokens in aligned numbered rows. The cursor check covers terminal placement for committed text. [PTY regressions](../../../crates/kiana-coding-agent/tests/u3_terminal.rs#L70) · [Chinese word-diff test](../../../crates/kiana-coding-agent/tests/u3_cjk_diff.rs#L5)

## Compiled binary startup measurements

Measured the Cargo-linked test-profile `kiana` executable at `/data/cargo-target/debug/kiana` (410,216,144 bytes, SHA-256 `9540db9a29103ad9e711f6494be1105c89e7ddac907963c8d198b1e9740983cc`). The profile is unoptimized, with test debuginfo stripped. The host was Linux 6.8.0-138-generic x86_64, KVM with 16 Intel Xeon Skylake vCPUs, and an ext4 target volume. The load averages at the start were 16.10, 9.10, and 6.44 while the full coding-agent build was linking.

| Measure | Samples in ms | Median | Target |
| --- | --- | ---: | ---: |
| Cold `kiana --help` | 424.240, 128.470, 162.581, 132.934, 141.314 | 141.314 ms | <15 ms, missed |
| Warm `kiana --help` | 18.903, 19.950, 20.739, 20.746, 21.592, 21.765, 21.886, 22.199, 22.909, 23.754 | 21.679 ms | <15 ms, missed |
| First usable TUI frame | 2845.926, 2911.162, 2924.103, 3214.081, 5147.349 | 2924.103 ms | <100 ms, missed |

Help runs were timed from just before spawn through process exit and collection of the usage output. Linux reported 0 of 100,151 executable pages resident after the file-specific cache eviction before all five cold samples. Shared libraries and other file caches retained their normal state. The warm samples were taken after priming the executable. Each TUI sample used a fresh temporary configuration and a 100×30 PTY. The timestamp ended when the first complete synchronized frame showed both the configured model and the composer. The measurement includes process startup and readiness of the interactive view.

The Cargo-built harness ran only the ignored benchmark test. An earlier run with a one-minute load average of 5.21 reported medians of 90.253 ms cold help, 21.085 ms warm help, and 2814.254 ms for the first frame. It asserts successful CLI output and a usable frame and reports the timing targets separately, so host load and storage timing do not make the functional suite flaky. These numbers characterize the test-profile binary on this host. [Startup benchmark](../../../crates/kiana-coding-agent/tests/u3_terminal.rs#L305) · [First-frame predicate](../../../crates/kiana-coding-agent/tests/u3_terminal_support/mod.rs#L209)

## Byte and code-size accounting

Counts compare the starting working tree with the finished source and test paths. They include the removed golden fixtures and the new integration tests. The six original selector files occupied 699,023 bytes before any replacements. The source-only reduction was 598,850 bytes, and the net reduction across source and tests was 1,574,476 bytes.

| Path group | Before | After | Bytes saved |
| --- | ---: | ---: | ---: |
| `crates/kiana-interactive/src` | 4,248,543 | 3,649,693 | 598,850 |
| `crates/kiana-interactive/tests` | 2,667,927 | 1,667,600 | 1,000,327 |
| `crates/kiana-coding-agent/tests` | 1,145,729 | 1,170,430 | −24,701 |

The architecture scanner's maxima across 28 new production Rust files were 580 production lines, 115 lines per function, and 31 inline test lines. The interactive production source has zero `serde_json::to_string` or `serde_json::to_string_pretty` calls.

## Verification

All Cargo commands used `COLORTERM=truecolor`, `TERM=xterm-256color`, `CARGO_INCREMENTAL=0`, an empty `RUSTC_WRAPPER`, `CARGO_TARGET_DIR=/data/cargo-target`, and `CARGO_BUILD_JOBS=4`. The normal suite environment omitted `NO_COLOR`. The matrix set it in the relevant child process.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed |
| `cargo clippy --locked -p kiana-interactive -p kiana-coding-agent --all-targets -- -D warnings` | Passed |
| `cargo nextest run --locked -p kiana-interactive --test-threads 4 --no-fail-fast` | 1,203 passed, 0 skipped. Run `43a4db62-a21e-4e39-a8c7-bc523faa0f25`. |
| Focused tree and session history nextest | 17 passed, 0 skipped. Run `ceb6ed7b-054b-456a-8115-7809fe36e00d`. |
| Focused terminal matrix and CJK nextest | 4 passed. Run `36d759cc-f6b2-419d-a959-45e26f904bac`. The benchmark ran separately. |
| `cargo nextest run --locked -p kiana-coding-agent --test-threads 4 --no-fail-fast` | 955 passed, 2 failed, 7 skipped. Run `c82e4839-9282-40a0-bdfe-f69cddc0d227`. All four release fixture tests passed. |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks across 2,413 Rust files |
| `python3 scripts/check_i18n_catalog.py` | Passed |
| `python3 scripts/check_cpo_redlines.py --check` | Passed with 84 existing workspace findings and zero new findings |

The first full coding-agent run exposed fixture drift in addition to the MCP failures. Stream diagnostics now assert the current redacted preview and field errors. The budget fixture leaves time for the first provider request and then deliberately holds its response past the deadline. Memory fixtures use temporary roots and preserve the default-path read-only assertion. The plan recovery PTY waits for the command echo and leaves a keystroke gap before Enter. These fixture changes passed their focused runs. The initial memory fixture run wrote some test state under the default home metadata path. Three project-memory roots named in its failed-case output were still present when checked.

The two remaining failures are `permission_mcp_startup_discovers_fixture_tools` and `permission_mcp_allow_deny_hidden_and_invalid_results`. The current CLI reads the fixture's `tools/list` response with `decide`, reaches the late registration call, and refreshes the session registry. The MCP tool is absent from the registry candidates and host lookup reports no MCP tools. The Dec 1 cached CLI finds the tool with the same fixture and arguments. The production publication path is outside the slice's writable paths. [MCP permission lookup](../../../crates/kiana-coding-agent/src/app/mcp_permissions.rs#L24) · [Headless MCP tests](../../../crates/kiana-coding-agent/tests/headless_permission.rs#L593)
