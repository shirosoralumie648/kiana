# W2-S4 任务书：`kiana-compaction` 滞回高低水位批量清理（PM v2 M0 底座）+ 纯结构拆解 `compaction.rs`（2,905 行）

## 目标
本切片独占 `crates/kiana-compaction/src/pruning.rs` 与 `crates/kiana-compaction/src/compaction.rs`，完成两件事：
1. **PM v2 M0 底座：高/低水位滞回批量清理接口（`crates/kiana-compaction/src/pruning.rs`）**：
   - 在 `pruning.rs` 中新增 `plan_aggregate_tool_result_budget_hysteresis` 公开函数（并导出到 crate 既有公开面，同时新增常量 `DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS: u64 = 120_000`、`DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS: u64 = 40_000`）：
     - 签名：`pub fn plan_aggregate_tool_result_budget_hysteresis(entries: &[SessionEntry], replacements: &HashMap<String, JsonValue>, high_water_tokens: u64, low_water_tokens: u64, store: Option<&ArtifactStore>, config: &PruneConfig) -> AggregateClearPlan`；
     - 语义：
       - 计算当前有效（计入 `replacements` 投影后）的 tool-result 总 token 数 `total`；
       - 当 `total <= high_water_tokens` 时，**直接返回空 `cleared`（零 `ContextEdit` 写入，保证历史前缀逐字节不可变，KV Prefix Cache 命中率 ≥ 95%）**；
       - 仅当 `total > high_water_tokens` 时，在单次调用内将最旧的可清除 tool-result 批量清除至 `tokens_after <= effective_low`（其中 `effective_low = low_water_tokens.min(high_water_tokens)`），一次性腾出充足缓存稳定窗口；
     - 既有 `plan_aggregate_tool_result_budget_with_replacements(..., max_tokens, ...)` 委托调用 `plan_aggregate_tool_result_budget_hysteresis(..., max_tokens, max_tokens, ...)`，100% 保持全部既有单测与语义兼容！
   - 在 `crates/kiana-compaction/tests/pruning_hysteresis.rs`（新建集成测试文件，避免撑大 `pruning.rs` 内联测试！）中编写完整回归测试：
     1. 总量在 `low_water` 与 `high_water` 之间跨多轮递增 → 始终 `cleared.is_empty()`（前缀零改写）；
     2. 跨过 `high_water` 时单次批量清理回落至 `<= low_water`；
     3. 清理后将 `cleared` 写入 `replacements` 再追加多轮工具输出（未再触 `high_water`）→ 再次保持 `cleared.is_empty()`；
     4. `low_water > high_water` 防御钳制与兼容旧 `max_tokens` 单阈值委托。
2. **纯结构拆解 `crates/kiana-compaction/src/compaction.rs`（2,905 行 → 目录模块）**：
   - 将 `compaction.rs`（当前工作树无未提交修改）纯结构拆分为 `crates/kiana-compaction/src/compaction/{mod,...}.rs`，目标每个新生产子模块 ≤ 600 行，零逻辑改动、零公开路径破坏、零新增 warning！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-compaction/src/pruning.rs`
- DELETE（转目录模块后移除原单文件）`crates/kiana-compaction/src/compaction.rs`
- NEW `crates/kiana-compaction/src/compaction/mod.rs` 及各职责子模块 `.rs`
- NEW `crates/kiana-compaction/tests/pruning_hysteresis.rs`
- NEW `docs/plans/slices/W2-S4_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **严禁触碰已有本地改动的文件**：`crates/kiana-compaction/src/pipeline.rs` 与 `crates/kiana-compaction/tests/pipeline.rs`、`Cargo.toml`、`Cargo.lock` 严禁修改！
3. **禁止使用 `serde_json::to_string`**，新增函数 ≤ 120 行，新建生产文件 ≤ 600 行。
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S4_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-compaction/src/compaction/*.rs crates/kiana-compaction/src/pruning.rs
cargo fmt --check -p kiana-compaction
cargo check -p kiana-compaction --all-targets
cargo clippy -p kiana-compaction --no-deps -- -D warnings || cargo clippy -p kiana-compaction --no-deps
cargo nextest run -p kiana-compaction --test-threads 4
git status --short -- crates/kiana-compaction/
```

完成后将中文结果报告写入 `docs/plans/slices/W2-S4_result.md`。
