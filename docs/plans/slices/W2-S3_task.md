# W2-S3 任务书：`kiana-mcp` 纯结构拆解 `oauth/flow.rs`（5,079 行 → 目录模块）

## 目标
继 Wave 1 成功将 `kiana-mcp/src/client.rs`（3,489 行）拆解至最长 584 行后，本切片对 `kiana-mcp` 仅存的超大文件 `crates/kiana-mcp/src/oauth/flow.rs`（5,079 行）执行**纯结构移动重构**，将其拆分为职责清晰的目录模块 `crates/kiana-mcp/src/oauth/flow/{mod,...}.rs`，目标每个新生产子模块 ≤ 600 行，零逻辑改动、零公开路径破坏、零新增 warning，并**100% 保留该文件当前工作树已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-mcp/src/oauth/flow.rs`
- NEW `crates/kiana-mcp/src/oauth/flow/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W2-S3_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`（使用文件系统操作或 `/tmp` 临时 Python 脚本，完成后删除 `/tmp` 脚本）。
2. **100% 保留已有未提交修复**：先运行 `git diff -- crates/kiana-mcp/src/oauth/flow.rs` 看清已有改动，基于当前磁盘文件原样切分搬移；严禁触碰 `oauth/{callback,discovery,provider,types}.rs`、`auth_provider.rs`、`client/`、`transports/`、`tests/`、`Cargo.toml`！
3. **纯结构移动，零语义改动**：仅允许 (a) `mod`/`use`/`pub use`/`pub(crate) use`；(b) 每文件顶部 2–4 行简体中文 `//!` 模块文档；(c) 跨子模块最小 `pub(super)`。所有原有 `kiana_mcp::oauth::flow::*` 和 `crate::oauth::flow::*` 路径在 `flow/mod.rs` 100% 保留！
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check` / `rustfmt --edition 2024 --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S3_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-mcp/src/oauth/flow/*.rs
cargo check -p kiana-mcp --all-targets
cargo clippy -p kiana-mcp --no-deps -- -D warnings -A clippy::should_implement_trait
cargo nextest run -p kiana-mcp --test oauth_core --test api_surface --test client --test-threads 4
rustfmt --edition 2024 --check crates/kiana-mcp/src/oauth/flow/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-mcp/src/oauth/
```
（注：`oauth::callback` 本地 socket 测试在沙箱受限，主控会在 Gate 2 本机复跑全量 `kiana-mcp`！）

完成后将中文结果报告（含子模块行数表、重导出清单、已有本地修复保留核对、验证输出）写入 `docs/plans/slices/W2-S3_result.md`。
