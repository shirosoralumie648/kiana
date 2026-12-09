# W3-S1 任务书：`kiana-session` 落地 PM v2 M0 收口（思考档位继承 + 滞回水位清理）与 PM v2 M1 核心（极简主 PM · 两区 CLM `workbench.md` · `peek_source`/`peek_artifact`）

## 目标
本切片独占 `crates/kiana-session`，一次性完成 `docs/plans/design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md` 的 **M0 收口** 与 **M1 核心引擎**：
1. **PM v2 M0 修复 1 — 子代理思考档位继承（`crates/kiana-session/src/subagent/runner.rs:239`）**：
   - 检查 `SubagentRunOptions`、`SubagentRuntime`、`AgentDefinition`（是否有 `effort`/`thinking_level` 字段）以及父会话 `AgentSession` 的 `thinking_level` 来源；
   - 给 `SubagentRunOptions` 增加 `pub thinking_level: Option<kiana_ai::types::ThinkingLevel>`（默认 `None` 或继承），在所有构造 `SubagentRunOptions` 的位置（检查 `crates/kiana-session/src/` 全仓构造点！）按以下优先级解析并透传给 `AgentInitialState.thinking_level`：
     1. 显式 `options.thinking_level`；
     2. `AgentDefinition` 角色定义里的思考档位（若有）；
     3. 继承父会话当前的 `thinking_level`（经模型 reasoning 能力安全钳制，不破坏非 reasoning 模型）；
     4. 均无时为 `None`；
   - 新增集成测试 `crates/kiana-session/tests/pm_v2_m0_hardening.rs` 覆盖：① 子代理默认继承父会话 `thinking_level` 并送达 `stream_fn`；② 显式 override 优先于父会话档位。
2. **PM v2 M0 修复 2 — 滞回高低水位批量清理保前缀缓存（`crates/kiana-session/src/agent_session/plan_artifacts.rs:228-234`）**：
   - 将 `enforce_aggregate_tool_result_budget` 从逐轮 `50_000` 单阈值调用切换为调用 `kiana_compaction::pruning::plan_aggregate_tool_result_budget_hysteresis`（使用 `DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS` = `120_000` 与 `DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS` = `40_000`）；
   - 核查既有 `crates/kiana-session/tests/` 中是否已有断言旧 `50_000` 阈值的用例（如有，先核实测试意图并在必要时同步更新或说明），并在 `tests/pm_v2_m0_hardening.rs` 验证：总量在 40K–120K 间增长时零 `ContextEdit` 改写、超过 120K 时单次批量回落到 ≤40K！
3. **PM v2 M1 核心引擎 — 新增独立模块 `crates/kiana-session/src/work_pm_v2/`（全部新文件 ≤ 600 行、新函数 ≤ 120 行、零 `serde_json::to_string`！）**：
   - `work_pm_v2/mod.rs`：导出入口 + `PmV2FeatureGate`（消融开关 `Off` / `M0Only` / `M1WorkbenchClm`，默认受控切换，不破坏既有单 Agent / Work v1 行为）；
   - `work_pm_v2/roles.rs`：基于同一内核 Prompt 差异化的 4 个角色模板与权限边界：`MasterPm`、`Scout`（只读探索）、`Builder`（受限修改）、`Verifier`（独立只读验收，禁止改生产代码）；
   - `work_pm_v2/workbench_clm.rs`：两区 CLM `workbench.md` 状态机与渲染器：
     - **Zone A（冻结契约与不可变决策区）**：GoalContract、硬约束、`must_not`、已锁定事实与决策哈希，一旦冻结前缀逐字节稳定；
     - **Zone B（滚动工作台区）**：当前子任务状态、Artifact 指针、待核验发现，强制有界字符/token 预算与确定性裁剪；
     - 支持 `RequestAttestation`（记录 Zone A hash、ledger revision、编译模式，防过期前缀漂移）；
   - `work_pm_v2/peek.rs`：有界只读检视工具 `peek_source`（按 path + line range 有界读取、拒绝目录穿越 `..` / 越出工作区根 / 超大输出截断）与 `peek_artifact`（按 artifact_id/path 有界分段读取并返回来源校验摘要 `PeekReceipt`）；
   - 在 `crates/kiana-session/src/lib.rs` 导出 `pub mod work_pm_v2;`，并新建集成测试 `crates/kiana-session/tests/pm_v2_m1_workbench.rs` 完整验证 4 角色模板边界、Zone A 不可变前缀哈希、Zone B 有界滚动、RequestAttestation 校验以及 `peek_source`/`peek_artifact` 安全边界（含路径穿越拒绝）！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-session/src/lib.rs`（仅新增 `pub mod work_pm_v2;`）
- EDIT `crates/kiana-session/src/subagent/runner.rs` 及 `crates/kiana-session/src/` 内构造 `SubagentRunOptions` 的直接关联点（严禁破坏已有未提交修复！）
- EDIT `crates/kiana-session/src/agent_session/plan_artifacts.rs`
- NEW `crates/kiana-session/src/work_pm_v2/{mod,roles,workbench_clm,peek}.rs`
- NEW `crates/kiana-session/tests/pm_v2_m0_hardening.rs`
- NEW `crates/kiana-session/tests/pm_v2_m1_workbench.rs`
- （仅若既有测试硬编码 50K 阈值失败才微调对应测试，并在报告说明）
- NEW `docs/plans/slices/W3-S1_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **保留 `kiana-session` 已有本地改动**：改动前先检查 `git diff -- crates/kiana-session/src/`，严禁回退已有修复；严禁修改 `Cargo.toml`、`Cargo.lock` 或其他 crate！
3. **严格遵守平衡档体积红线与 JSON 约束**：新建生产文件 ≤ 600 行、新函数 ≤ 120 行、零 `serde_json::to_string`（统一 `kiana_json`）。
4. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
5. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S1_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-session/src/work_pm_v2/*.rs
rg -n "serde_json::to_string" crates/kiana-session/src/work_pm_v2/ crates/kiana-session/src/subagent/runner.rs crates/kiana-session/src/agent_session/plan_artifacts.rs || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-session
cargo check -p kiana-session --all-targets
cargo nextest run -p kiana-session --test pm_v2_m0_hardening --test pm_v2_m1_workbench --test-threads 4
cargo nextest run -p kiana-session --lib --test-threads 4
git status --short -- crates/kiana-session/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S1_result.md`。
