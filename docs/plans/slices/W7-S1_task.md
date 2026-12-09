# Slice W7-S1: `kiana-compaction` — `src/pruning.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-compaction`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-compaction/src/pruning.rs` 当前包含 Wave 2（W2-S4）新增的高/低水位滞回函数 `plan_aggregate_tool_result_budget_hysteresis` 及既有未提交本地改动，**必须基于磁盘上当前最新内容完整保留全部逻辑、常量、签名、错误语义与注释**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-compaction/src/pruning.rs`（1,280 行 → 子模块目录）
- 将 `crates/kiana-compaction/src/pruning.rs` 转为目录模块 `crates/kiana-compaction/src/pruning/`（删除旧单文件 `src/pruning.rs`，创建 `src/pruning/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 提取到 `src/pruning/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_compaction::pruning::*` 与 `kiana_compaction::*` 公开及 `pub(crate)` 签名（含 `DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS`、`DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS`、`plan_aggregate_tool_result_budget_hysteresis` 等）不变；
  - 所有新建/修改文件零 `rustfmt` 差异、零 `clippy` 警告、零 `cargo doc` 断链警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-compaction -- --check
cargo check -p kiana-compaction --all-targets
cargo clippy -p kiana-compaction --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-compaction --no-deps
cargo nextest run -p kiana-compaction --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-S1_result.md`。
