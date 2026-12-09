# W4-S4 任务书：`kiana-codemode` 纯结构拆解 `runtime/execution.rs`（1,975 行）

## 目标
继 Wave 1 成功将 `kiana-codemode/src/runtime/vm.rs`（2,988 行）拆解至 10 个子模块（最长 524 行）后，本切片对 `kiana-codemode` 仅存的超千行核心文件 `crates/kiana-codemode/src/runtime/execution.rs`（1,975 行）执行**纯结构移动重构**，拆分为目录模块 `crates/kiana-codemode/src/runtime/execution/{mod,...}.rs`（目标每个新生产子模块 ≤ 600 行，独立单测拆入 `tests.rs`），零逻辑改动、零公开路径破坏、零新增 warning，并**100% 保留该文件当前工作树已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE `crates/kiana-codemode/src/runtime/execution.rs`
- NEW `crates/kiana-codemode/src/runtime/execution/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W4-S4_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **100% 保留已有未提交修复**：先运行 `git diff -- crates/kiana-codemode/src/runtime/execution.rs` 确认已有修改，基于磁盘当前文件原样拆出；严禁触碰 `runtime/vm/`、`wasm.rs`、`tests/`、`Cargo.toml`、`Cargo.lock`！
3. **纯结构移动**：仅允许 `mod`/`use`/`pub use`/`pub(crate) use`、每文件顶部 2–4 行简体中文 `//!` 文档、最小 `pub(super)`。所有既有路径 100% 保持兼容！
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check` / `rustfmt --edition 2024 --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W4-S4_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-codemode/src/runtime/execution/*.rs
cargo check -p kiana-codemode --all-targets
cargo check -p kiana-codemode --all-features --all-targets
cargo clippy -p kiana-codemode --no-deps -- -D warnings
cargo nextest run -p kiana-codemode --lib --test execution --test api_surface --test deterministic --test portable --test protocol --test-threads 4
rustfmt --edition 2024 --check crates/kiana-codemode/src/runtime/execution/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-codemode/src/runtime/
```

完成后将中文结果报告写入 `docs/plans/slices/W4-S4_result.md`。
