# Slice W9-S2: `kiana-sandbox` — 清零 Clippy `-D warnings` + Linux/Windows 交叉与回归验收

## 背景与范围
- 负责 crate：`crates/kiana-sandbox`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-sandbox/src/spawn.rs` 当前存在既有未提交本地改动（`M crates/kiana-sandbox/src/spawn.rs`），**必须基于磁盘当前内容做最小精准修改，严禁回退任何既有修复**！

## 必须完成的任务
- 修复 `crates/kiana-sandbox/src/spawn.rs:146` 的 `clippy::collapsible_if`（合并嵌套 `if let Some(fd) = status_fd` 与内层 `if` 条件，100% 保持 `dup2` / `fcntl` 语义与错误返回顺序不变）。
- 检查并清零 `crates/kiana-sandbox` 在 `--lib --bins` 和 `--all-targets` 下的全部 Clippy `-D warnings` 告警及 `RUSTDOCFLAGS="-D warnings"` 断链警告。
- 同时通过 Linux 全目标检查与 `x86_64-pc-windows-msvc` 交叉编译检查（零警告！）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-sandbox -- --check
cargo check -p kiana-sandbox --all-targets
cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc
cargo clippy -p kiana-sandbox --all-targets --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-sandbox --no-deps
cargo nextest run -p kiana-sandbox --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S2_result.md`。
