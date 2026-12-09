# Slice W12-S2: `kiana-interactive` — 清零 `--lib` Clippy `-D warnings` 与 9 处既有 Rustdoc 断链警告

## 背景与范围
- 负责 crate：`crates/kiana-interactive`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string`。

## 必须完成的任务
1. 检查并清零 `cargo clippy -p kiana-interactive --lib --no-deps -- -D warnings` 与 `--features easter-egg --lib --no-deps -- -D warnings` 的全部告警（退出码 0！）。
2. 修复 Wave 7 报告已定位的 9 处既有 Rustdoc 断链/私有链接诊断（位于 `approval_mode_indicator.rs:23`、`bash_execution.rs:21`、`tasks_dialog.rs:86,478,1606`、`external_editor.rs:26`、`interactive_mode/commands/diff.rs:21,43,44`），使默认构建与 `--features easter-egg` 下的 `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --no-deps` **均退出码 0（零警告）**！
3. 确保不增加任何既有文件的生产行数超过 `.config/arch-ratchet.json` 基线。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-interactive -- --check
cargo check -p kiana-interactive --all-targets
cargo check -p kiana-interactive --features easter-egg --all-targets
cargo clippy -p kiana-interactive --lib --no-deps -- -D warnings
cargo clippy -p kiana-interactive --features easter-egg --lib --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --no-deps
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --features easter-egg --no-deps
cargo nextest run -p kiana-interactive --lib --test public_api --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W12-S2_result.md`。
