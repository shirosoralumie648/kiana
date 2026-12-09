# Wave P4 results

Strict CPO findings fell from **22 to 0** across all 37 workspace crates. The initial findings were 4 in `kiana-coding-agent`, 7 in `kiana-host`, and 11 in `kiana-evals`.

- Routed CLI, host, and eval output through explicit writers. Kept the existing help text and `--protocol wp21` selector for compatibility. [CLI help](../../../crates/kiana-coding-agent/src/cli/args/help_template.txt) · [Host CLI](../../../crates/kiana-host/src/cli.rs) · [Eval CLI](../../../crates/kiana-evals/src/cli.rs)
- Initialized the extension host before native extensions register. The first QuickJS installation had cleared their registry entries, so session refresh could miss the late-published `mcp__perm__decide` tool even after `tools/list` succeeded. [Extension startup](../../../crates/kiana-coding-agent/src/app/extension_host.rs) · [MCP permission tests](../../../crates/kiana-coding-agent/tests/headless_permission.rs)
- Fixed the plan-recovery test's PTY synchronization. A redraw could repeat the first rejection while the second `/plan approve` was still in the composer. The fixture now waits for a complete frame showing the cleared composer before accepting the rejection and sending `/quit`. [Plan recovery test](../../../crates/kiana-coding-agent/tests/product_e2e.rs)
- Updated the `doctor --env` snapshot with five unset entries already present in the current environment registry. The focused test passed, including its credential-masking assertions. [Doctor snapshot](../../../crates/kiana-coding-agent/tests/snapshots/doctor_env.snap)

## Verification

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Exit 0 |
| `cargo clippy --locked -p kiana-coding-agent -p kiana-host -p kiana-evals --all-targets -- -D warnings` | Exit 0 |
| `cargo nextest run --locked -p kiana-coding-agent -p kiana-host -p kiana-evals --test-threads 4` | Exit 0, 1,261 passed, 0 failed, 7 skipped. Both MCP tests and the plan-recovery test passed. |
| `cargo build --locked -p kiana-coding-agent --bin kiana -p kiana-host --bin kiana-host` | Exit 0. Rebuilt `/data/cargo-target/debug/kiana` and `/data/cargo-target/debug/kiana-host` after nextest. |
| `python3 scripts/check_architecture.py` | Exit 0, 5/5 passed |
| `python3 scripts/check_cpo_redlines.py --check --strict` | Exit 0, 2,431 files scanned, 0 violations |

All Cargo commands used `COLORTERM=truecolor`, `TERM=xterm-256color`, `CARGO_INCREMENTAL=0`, `RUSTC_WRAPPER=`, `CARGO_TARGET_DIR=/data/cargo-target`, and `CARGO_BUILD_JOBS=4`, with `NO_COLOR` unset.

Nine before-and-after process comparisons found byte-identical stdout and stderr and the same exit status. They covered CLI help, host help/version/schema/invalid arguments, and eval help for the top-level, native, and Docker commands plus invalid arguments.
