# W1-S4 任务书：清理 `kiana-chord` 19 个空 TODO 骨架模块

## 目标
用户已确认多端实时同步统一收敛到 WP21 v3（`kiana-rpc-print` + `kiana-host`），不再照搬 TS 移植 Chord 分布式集群/对象/热重载层。本切片将 `kiana-chord` 精简收敛为纯已实现的底层基础库（`errors`、`wire`、`schema`、`contract`、`types`、`declare`、`registry`、`publish`、`context`、`json`、`output`、`delta`、`sqlite`、`index`），彻底清除 19 个零实现的空 TODO 占位模块。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE 空占位文件：
  - `crates/kiana-chord/src/cell.rs`
  - `crates/kiana-chord/src/cluster.rs`
  - `crates/kiana-chord/src/link.rs`
  - `crates/kiana-chord/src/loader.rs`
  - `crates/kiana-chord/src/manager.rs`
  - `crates/kiana-chord/src/node.rs`
  - `crates/kiana-chord/src/remote.rs`
  - `crates/kiana-chord/src/state.rs`
  - `crates/kiana-chord/src/watch.rs`
  - `crates/kiana-chord/src/websocket.rs`
  - `crates/kiana-chord/src/delta/draft.rs`
  - `crates/kiana-chord/src/delta/tracker.rs`
- DELETE 空占位目录（删前必须逐文件确认 100% 为空 TODO 占位，若任一文件含真实代码则保留并汇报！）：
  - `crates/kiana-chord/src/connection/`
  - `crates/kiana-chord/src/host/`
  - `crates/kiana-chord/src/object/`
  - `crates/kiana-chord/src/reload/`
  - `crates/kiana-chord/src/telemetry_sqlite/`
- EDIT `crates/kiana-chord/src/lib.rs`
- EDIT `crates/kiana-chord/src/delta/mod.rs`
- 仅当确有测试/注释引用被删模块时：EDIT `crates/kiana-chord/tests/` 对应文件
- NEW `docs/plans/slices/W1-S4_result.md`

## 硬约束
- **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git rm`（请使用普通文件系统删除 `rm` / Python `os.remove`）。
- **严禁触碰已有本地改动的文件**：`crates/kiana-chord/src/delta/pending.rs`、`crates/kiana-chord/src/output.rs`、`crates/kiana-chord/tests/output.rs` 在当前工作树有未提交修改，严禁修改或回退！
- **依赖零变化**：本切片**不修改 `crates/kiana-chord/Cargo.toml` 和根 `Cargo.lock`**（保持 `sqlite`/`sqlite-node`/`sqlite-cloudflare`/`ws` 等已有 feature 声明不破坏任何下游或 Cargo.lock；如 `ws` feature 成为待清理候选，写入报告的「后续建议」即可）。
- **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
- **统一增量编译环境**（仅跑 `kiana-chord`，严禁跑 `--workspace` 或触碰其他 crate）：
  ```bash
  export CARGO_INCREMENTAL=1
  export RUSTC_WRAPPER=
  export CARGO_TARGET_DIR=/data/cargo-target
  export CARGO_BUILD_JOBS=4
  ```

## 详细技术要求
1. 逐一检查上述 12 个单文件与 5 个目录内的全部 `.rs` 文件，确认它们均只有 `//!` 文档/TODO 注释、没有任何可执行代码/类型/函数定义；列清单记录准确删除的文件总数与路径。
2. 删除确认无实现的空骨架文件与空目录。
3. 更新 `crates/kiana-chord/src/lib.rs`：
   - 移除 15 个已删顶层 `pub mod ...;` 声明；
   - 更新顶部 `//!` 模块文档（去掉“分单元移植中的骨架 / 只有文件级文档的占位”等过时段落，简明说明 `kiana-chord` 当前保留的 14 个核心模块边界，且不再出现 `TS 源` 历史占位措辞）。
4. 更新 `crates/kiana-chord/src/delta/mod.rs`：
   - 移除 `pub mod draft;` 与 `pub mod tracker;` 声明并更新模块注释。
5. 核查 `crates/kiana-chord/src/` 内部注释与 `tests/boundary.rs` 等全部测试，确保 `cargo test --doc -p kiana-chord` 与全部单测/集成测试零失败、零新增 warning！

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S4_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt --check -p kiana-chord
cargo check -p kiana-chord --all-targets
cargo check -p kiana-chord --features sqlite-node --all-targets
cargo clippy -p kiana-chord --no-deps -- -D warnings
cargo nextest run -p kiana-chord --test-threads 4
cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
cargo test --doc -p kiana-chord
git status --short -- crates/kiana-chord/
```

完成后将中文结果报告（含完整删除文件清单、保留模块清单、验证输出）写入 `docs/plans/slices/W1-S4_result.md`。
