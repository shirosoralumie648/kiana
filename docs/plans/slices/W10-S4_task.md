# Slice W10-S4: `kiana-durable` — `src/testing/storage_conformance.rs` 纯结构拆分 + `--lib` Clippy `-D warnings` 清零

## 背景与范围
- 负责 crate：`crates/kiana-durable`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-durable/src/testing/storage_conformance.rs` 存在既有本地改动，**必须基于磁盘当前内容拆分并 100% 保留**！
- **严禁**引入新依赖；**严禁**在生产代码中使用 `serde_json::to_string`。

## 必须完成的 2 项具体任务

### 任务 1：纯结构拆分 `crates/kiana-durable/src/testing/storage_conformance.rs`（4,187 行 → 子模块目录）
- 将 `crates/kiana-durable/src/testing/storage_conformance.rs` 转为目录模块 `crates/kiana-durable/src/testing/storage_conformance/`（删除旧单文件，创建 `mod.rs` 及按测试族拆分的清晰子模块）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**，每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_durable::testing::storage_conformance::*` 公开 API 与全部存储一致性测试行为不变。

### 任务 2：清零 `kiana-durable --lib` 全部 Clippy `-D warnings` 告警
- 修复 `cargo clippy -p kiana-durable --lib --no-deps -- -D warnings` 下的全部告警（含 Wave 7 报告提到的 2 处 `doc_lazy_continuation`、5 处 `doc_overindented_list_items` 与库内 3 处 `disallowed_methods` 如有），使 `cargo clippy -p kiana-durable --lib --no-deps -- -D warnings` **退出码 0（零警告）**！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-durable -- --check
cargo check -p kiana-durable --all-targets
cargo clippy -p kiana-durable --lib --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps
cargo nextest run -p kiana-durable --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W10-S4_result.md`。
