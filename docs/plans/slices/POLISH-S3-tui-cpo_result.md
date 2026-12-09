# Wave P3 Worker B · TUI CPO redlines

The strict CPO scan found 13 `internal-milestone` references in `kiana-interactive`. Deferred command, governance, and contract entries now point to the public Work, troubleshooting, or memory guide. Availability phases, routing, protocol requests, and localized status labels retain their previous behavior. Existing tests and the contract snapshot verify the public references.

| Source | Original finding lines | Before → after |
| --- | --- | --- |
| `workbench/operations/governance.rs` | 51, 53, 55, 57, 59, 61, 62 | 7 → 0 |
| `workbench/core/commands.rs` | 24, 26, 28 | 3 → 0 |
| `workbench/review/contract.rs` | 11, 16, 21 | 3 → 0 |

## Verification

Cargo ran with `COLORTERM=truecolor TERM=xterm-256color CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2` and `NO_COLOR` unset.

| Check | Result |
| --- | --- |
| `cargo fmt -p kiana-interactive -- --check` | Passed |
| `cargo clippy --locked -p kiana-interactive --all-targets -- -D warnings` | Passed |
| `cargo nextest run --locked -p kiana-interactive --test-threads 4` | 1,203 passed, 0 failed, 0 skipped across 119 binaries. Run ID `8829bfd5-b831-42bc-85c7-0e016c61dcc3`. |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks |
| `python3 scripts/check_i18n_catalog.py` | Passed |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | Zero findings under `crates/kiana-interactive/`. The workspace scan found 22 elsewhere and exited 1. |

SHA-256 comparisons against the pre-run copies passed for the workspace and crate manifests, lockfile, and architecture ratchet.
