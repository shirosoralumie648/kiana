# U3-S2 TUI cockpit

## Delivered

| Component | Interactive behavior |
| --- | --- |
| Mission Pulse | Renders the current mode, goal or plan phase, status, requested and effective effort, elapsed time, and available usage and cost in one width-bounded row. |
| ExecCell | Groups consecutive read, grep, find/glob, list, and read-only LSP calls around ordinary tool boundaries. `Alt+O` toggles details for the latest group. The existing tool expansion shortcut also expands grouped calls. |
| DecisionCard | Renders structured decisions, alternatives, evidence locations, and stale evidence. `Alt+S` opens correction for the latest available decision or plan step. While the Inspector is open, `s` also opens correction. Correction uses the session steering path. |
| Inspector | `Ctrl+B` opens the right drawer at 110 columns. Arrow keys switch or scroll Plan, Changes, Acceptance, and Context. Acceptance tracks evidence and verdicts independently of submission. Context uses the latest observed request and exposes five context buckets and seven prompt layers. `/context inspect` opens a text view on narrower terminals. |
| BottomPane | Chooses first-run model setup, permission approval, clarification, correction, or the composer in that order. Raw `y`, `a` where offered, `n`, and `Tab` work without CSI-u. `Tab` opens a reason field and sends the rejection through the same approval responder. The previous prompt and composer draft resume when higher-priority input closes. |
| Command palette | `Ctrl+K` opens fuzzy search for model and theme choices, modes, settings and configuration, sessions and Work, tasks, permissions, hooks, MCP, memory, Context, and review commands. Theme navigation previews the selection and restores the previous theme on cancel. |

All six components use the U3-S1 theme surface. The implementation consumes all eight optional tokens and adds English and Simplified Chinese catalog entries.

Ordinary sessions use the terminal main screen by default. The live Pulse heads the input dock there, so repeated updates stay out of native transcript scrollback. The alternate-screen layout puts the Pulse above the transcript and Inspector. `Ctrl+B`, `Ctrl+K`, `/diff --fullscreen [path]`, and the palette’s release-notes reader enter the alternate screen as needed. Full-screen diffs use paired columns at 110 columns and switch to the unified view below that width. Explicit full-screen configuration remains available.

`/release-notes all` text and JSON snapshots now lock in descending SemVer order. Invalid-argument coverage checks the rejected flag and the accepted syntax.

The suite also needed existing expectations aligned with the expanded theme catalog, current hotkeys, `/memory` panel wrapping, hook validation and help text, and terminal notification framing. The plan approval test now checks that approvals resolve in order before the clarification becomes active again.

## Scope notes

- The palette invokes existing flows for settings, the conversation tree, session management, permissions, and tasks. Those flows remain usable through the palette and still depend on the selectors scheduled for U3-S3.
- The in-place setup runs when `InteractiveMode` starts without a usable model. Eligible first launches can still pass through the earlier standalone CLI wizard before `InteractiveMode` is created.
- The Changes drawer reports uncommitted workspace changes. Context cache usage depends on a provider usage event. Decision staleness follows upstream stale flags and successful edit or patch events observed by the session.
- The PTY check uses a simulated tmux terminal profile with a single passthrough layer. Both the shared notification formatter and the Workbench capability wrapper can add a passthrough layer when the process inherits `TMUX`. That combination remains outside this slice's writable production paths.

## Verification

All Cargo commands used the requested environment.

```sh
export COLORTERM=truecolor CARGO_INCREMENTAL=0 RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4
```

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed |
| `cargo clippy --locked -p kiana-interactive --all-targets -- -D warnings` | Passed |
| `cargo nextest run --locked -p kiana-interactive --test-threads 4` | 1,280 passed across 124 binaries, 0 skipped |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks across 2,368 Rust files |
| `python3 scripts/check_i18n_catalog.py` | Passed |
| `python3 scripts/check_cpo_redlines.py --check` | Passed with 0 new findings and 85 existing findings |

Among the new production files, the largest file has 596 production lines, the longest function has 89 lines, and the largest inline test section has 76 lines. The new cockpit production paths contain no `serde_json::to_string` calls.

The successful nextest run was `899f7231-3025-4b22-9e34-56b4a7d70889` and took 190.460 seconds. The full run used `TERM=xterm-256color` with `NO_COLOR` unset. The host's inherited `TERM=dumb` and `NO_COLOR=1` disabled styling expected by existing ANSI-specific tests. All nine focused cockpit unit tests passed separately with `NO_COLOR=1`.

The focused terminal integration tests passed for legacy-key rejection with a Unicode reason, clarification resumption, and alternate-screen focus and draft restoration. Both timeline integration tests and all four release-notes tests passed.

The work stayed in the authorized paths. Git queries were read-only.
