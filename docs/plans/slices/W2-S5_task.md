# W2-S5 任务书：`kiana-hooks` 纯结构拆解 `runner.rs`（1,355 行 → 目录模块）

## 目标
对 `crates/kiana-hooks/src/runner.rs`（1,355 行，目前是 `kiana-hooks` 唯一超千行生产文件）进行**纯结构移动重构**，拆分为职责清晰的目录模块 `crates/kiana-hooks/src/runner/{mod,...}.rs`（例如 `mod.rs`、`registry.rs`、`execute.rs`、`async_hooks.rs`、`audit_merge.rs` 等，每个新生产子模块 ≤ 600 行，新函数不超标），零逻辑改动、零公开 API 破坏、零新增 warning，并**100% 保留该文件当前工作树已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-hooks/src/runner.rs`
- NEW `crates/kiana-hooks/src/runner/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W2-S5_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **100% 保留已有未提交修复**：先运行 `git diff -- crates/kiana-hooks/src/runner.rs` 确认已有改动，基于当前磁盘文件原样拆出；严禁修改 `command.rs`、`http.rs`、`ssrf.rs`、`tests/`、`Cargo.toml`、`Cargo.lock`！
3. **纯结构移动，零语义改动**：仅允许 `mod`/`use`/`pub use`/`pub(crate) use`、顶部 2–4 行简体中文 `//!` 文档、最小 `pub(super)`。`kiana_hooks::runner::*` 与 `kiana_hooks::*` 所有公开路径 100% 保持不变。
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S5_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-hooks/src/runner/*.rs
cargo fmt --check -p kiana-hooks
cargo check -p kiana-hooks --all-targets
cargo clippy -p kiana-hooks --no-deps -- -D warnings
cargo nextest run -p kiana-hooks --lib --test hooks_if --test hooks_once --test hooks_config_v2 --test hooks_event_matrix --test-threads 4
git status --short -- crates/kiana-hooks/src/
```
（注：`tests/hooks_integration.rs` 含本地 HTTP socket 用例在沙箱受限，主控会在 Gate 2 本机复跑全量 `kiana-hooks`！）

完成后将中文结果报告写入 `docs/plans/slices/W2-S5_result.md`。
