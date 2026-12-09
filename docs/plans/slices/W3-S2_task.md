# W3-S2 任务书：`kiana-builtin-extensions` 清理空骨架 `codemode/worker.rs` + 纯结构拆解 `mcp/index.rs`（5,574 行）

## 目标
本切片独占 `crates/kiana-builtin-extensions`，完成两件事：
1. **清除空文档骨架（Phase 0 `--check-hygiene` 门禁清零 #1）**：
   - 删除 `crates/kiana-builtin-extensions/src/codemode/worker.rs`（纯 `//!` 空模块，零代码引用）；
   - 从 `crates/kiana-builtin-extensions/src/codemode/mod.rs` 移除 `pub mod worker;` 及过时说明；
2. **纯结构拆解 `crates/kiana-builtin-extensions/src/mcp/index.rs`（5,574 行 → 目录模块）**：
   - 将 `mcp/index.rs` 纯结构拆分为职责清晰的目录模块 `crates/kiana-builtin-extensions/src/mcp/index/{mod,...}.rs`，目标每个新生产子模块 ≤ 600 行（独立单测拆进 `tests.rs`），零逻辑改动、零公开路径破坏、零新增 warning；
   - **100% 保留 `mcp/index.rs` 当前工作树已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE `crates/kiana-builtin-extensions/src/codemode/worker.rs`
- EDIT `crates/kiana-builtin-extensions/src/codemode/mod.rs`
- DELETE（转目录模块后移除原单文件）`crates/kiana-builtin-extensions/src/mcp/index.rs`
- NEW `crates/kiana-builtin-extensions/src/mcp/index/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W3-S2_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`（使用文件系统操作或 `/tmp` 临时 Python 脚本，完成后删除 `/tmp` 脚本）。
2. **100% 保留已有未提交修复**：先运行 `git diff -- crates/kiana-builtin-extensions/src/mcp/index.rs` 核清已有修改，基于磁盘当前文件原样拆出；严禁触碰 `Cargo.toml`、`Cargo.lock`、`codemode/execute.rs`、`llama/ui.rs`、`mcp/oauth.rs`、`mcp/ui.rs` 等已有本地修改的文件！
3. **纯结构移动**：仅允许 `mod`/`use`/`pub use`/`pub(crate) use`、顶部 2–4 行简体中文 `//!` 文档、最小 `pub(super)`。所有 `kiana_builtin_extensions::mcp::index::*` 与 `kiana_builtin_extensions::mcp::*` 公开路径 100% 兼容！
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check` / `rustfmt --edition 2024 --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S2_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-builtin-extensions/src/mcp/index/*.rs
cargo check -p kiana-builtin-extensions --all-targets
cargo clippy -p kiana-builtin-extensions --no-deps -- -D warnings || cargo clippy -p kiana-builtin-extensions --no-deps
cargo nextest run -p kiana-builtin-extensions --lib --test-threads 4
rustfmt --edition 2024 --check crates/kiana-builtin-extensions/src/codemode/mod.rs crates/kiana-builtin-extensions/src/mcp/index/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-builtin-extensions/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S2_result.md`。
