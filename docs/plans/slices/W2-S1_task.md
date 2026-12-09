# W2-S1 任务书：`kiana-durable` 替换禁用 `serde_json::to_string` 并纯结构拆解 `harness/scheduler.rs`（6,209 行）

## 目标
本切片独占 `crates/kiana-durable/src/harness/registry.rs` 与 `crates/kiana-durable/src/harness/scheduler.rs`，完成两件事：
1. **消除非测试 `serde_json::to_string`（Phase 0 门禁清零）**：
   - 将 `crates/kiana-durable/src/harness/registry.rs:401-402` 的 `serde_json::to_string(&serde_json::Value::String(key.clone()))` 替换为 `kiana_json::js_string::js_quote(&key)`；
   - 审计整个 `crates/kiana-durable/src/` 生产代码区，确保 0 处 `serde_json::to_string` / `serde_json::to_string_pretty`；
2. **纯结构拆解 `crates/kiana-durable/src/harness/scheduler.rs`（6,209 行 → 目录模块）**：
   - 拆分为职责清晰的目录模块 `crates/kiana-durable/src/harness/scheduler/{mod,...}.rs`，目标每个新生产子模块 ≤ 600 行（且新函数 ≤ 120 行；纯搬移的既有大函数保持原样，绝不改逻辑），零公开路径破坏、零语义改动、零新增 warning；
   - **完整保留 `scheduler.rs` 当前工作树中已有的未提交修复**！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-durable/src/harness/registry.rs`
- DELETE（转目录模块后移除原单文件）`crates/kiana-durable/src/harness/scheduler.rs`
- NEW `crates/kiana-durable/src/harness/scheduler/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W2-S1_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`（使用普通文件系统操作或 `/tmp` 下临时 Python 脚本切分，完成后删除 `/tmp` 脚本）。
2. **完整保留本地未提交修改**：先 `git diff -- crates/kiana-durable/src/harness/scheduler.rs` 核清已有修改，切分时基于当前磁盘文件原样搬移；严禁触碰 `crates/kiana-durable/` 其他已有本地改动的文件（`agent.rs`、`compaction.rs`、`live.rs`、`tests/`、`Cargo.toml` 等）！
3. **依赖零变化**：`kiana-durable` 已依赖 `kiana-json`，严禁修改 `Cargo.toml` / `Cargo.lock`。
4. **纯结构移动**：`scheduler.rs` 仅允许：(a) 新增 `mod`/`use`/`pub use`/`pub(crate) use`；(b) 每文件顶部 2–4 行简体中文 `//!` 文档；(c) 跨子模块所需最小 `pub(super)`。所有原有 `pub` / `pub(crate)` 路径必须在 `scheduler/mod.rs` 保持 100% 兼容！
5. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check` / `rustfmt --edition 2024 --check`，新增或修改行手工按 100 列 rustfmt 风格对齐。
6. **统一增量编译环境**（与其他 5 路 Rust worker 共享热缓存，严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S1_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

rg -n "serde_json::to_string" crates/kiana-durable/src/ || echo "CLEAN: zero hits"
wc -l crates/kiana-durable/src/harness/scheduler/*.rs
cargo check -p kiana-durable --all-targets
cargo clippy -p kiana-durable --no-deps -- -D warnings || cargo clippy -p kiana-durable --no-deps
cargo nextest run -p kiana-durable --lib --test harness_lifecycle --test harness_events --test harness_conversations --test harness_task_graph --test-threads 4
rustfmt --edition 2024 --check crates/kiana-durable/src/harness/registry.rs crates/kiana-durable/src/harness/scheduler/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-durable/src/harness/
```

完成后将中文结果报告（含子模块行数表、已有本地改动保留核对、全部验证原始输出）写入 `docs/plans/slices/W2-S1_result.md`。
