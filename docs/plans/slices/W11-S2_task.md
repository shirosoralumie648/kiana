# Slice W11-S2: `kiana-session` — PM v2 M2c（解耦 `Sub-PM` + 符号契约门控）+ M3（Always-On 静默分级 + 防毒自进化 `SkillCard`）

## 背景与范围
- 负责 crate：`crates/kiana-session`（`src/work_pm_v2/` 新增 M2c/M3 模块 + 顺带清零 `kiana-session` 既有 17 处 lib Clippy 告警；**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **设计权威**：严格对照 `docs/plans/design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md` §3.4（Sub-PM + 符号/动态契约门控）与 §3.5（Always-On 静默分级 + 防毒自进化 `SkillCard` 五重防呆）；新增模块**严禁使用 `std::fs`、`libc` 或裸 `SystemTime::now()`**（100% 纯可移植！）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一走 `kiana_json`。

## 必须完成的 3 个纯可移植模块（并扩展 `PmV2FeatureGate` 支持 `M2cSubPm` 与 `M3AlwaysOnSkillCard`）

### 模块 1：PM v2 M2c — 解耦 `Sub-PM` 与并行合并冲突门控（`crates/kiana-session/src/work_pm_v2/sub_pm.rs` ≤ 420 行）
- `SubPmDelegation`：硬限嵌套深度 `MAX_SUB_PM_DEPTH = 2`（`depth = 1` 起步，拒绝 `> 2`）、校验写域互斥（多并行 `SubPmSlice` 禁止重叠 `writable_paths`，发现重叠强制降级为单 Builder 串行）；
- `ParallelContractGate`：
  - **静态强类型语言（`ContractLanguageKind::StaticTyped`）**：比对 Zone A 冻结的 `SymbolManifest`（导出函数/类型签名集合）与候选分支变更后签名集，出现任何私改冻结符号即硬拒合入；
  - **动态语言（`ContractLanguageKind::Dynamic`）**：并行前必须登记至少 1 条可执行跨模块契约冒烟测试 `ExecutableContractTest`；若缺失则硬拦截并行派工并要求退回单 Builder 串行；
  - **合并后组合验收铁律**：标记 `CompositeVerificationState::{Pending, Passed { receipt_id }, Failed { receipt_id }}`，未获得独立 Verifier 组合通过回执前禁止宣告完成！

### 模块 2：PM v2 M3-A — Always-On 事件过滤、批次合并与三级安静度（`crates/kiana-session/src/work_pm_v2/always_on.rs` ≤ 350 行）
- `BackgroundEventFilter`：纯 Rust 本地规则过滤与批次合并（把高频子代理进度/重复告警折叠为一个批次，不把原始噪音流直灌主 PM）；
- `QuietTier::{L0SilentLedger, L1MicroEcho, L2InterruptOwner}`：
  - `L0`：普通子代理进度/可自愈小错 → 仅记账、零打扰；
  - `L1`：批次里程碑交卷 / Jev 单元素自动切项目 → 非侵入角标/首行回显；
  - `L2`：不可逆副作用 / 规格真冲突 / 预算告警 / Conformal 写操作弃权 → 须满足 `expected_benefit > interruption_cost` 且通过同阻塞点冷却去重（`cooldown_ms`，外部传入 `now_ms: u64`，同一 `blocker_key` 冷却期内绝不重复催问！）。

### 模块 3：PM v2 M3-B — 防毒自进化 `SkillCard` 五重防呆（`crates/kiana-session/src/work_pm_v2/skill_card.rs` ≤ 450 行）
- 严格落地 §3.5.2 五重防呆：
  1. **零自由字符串脱敏通道（防 Declassification Bypass / Label Creep）**：自动经验提取输入 `StructuredOutcomeSignal` 仅接受闭合枚举与整数/哈希（`exit_code: i32`、`FailureKind` 固定枚举、`ToolKind` 序列、`outcome_delta_bp: i32`、`dependency_fingerprint_sha256`），**结构上无任何自由自然语言字段**；外部带污点文本自动抽取硬拒绝，自由文本策略修改必须经老板显式 `OwnerSanitizedApproval`；
  2. **Verifier 门控 + 两阶段转正**：新卡强制进入 `SkillCardLifecycle::Candidate`，仅在独立 Verifier 认证的 **≥ 2 个不同 `task_id`** 实证净收益后才能 `promote_to_active`，无确定性测试信号的任务硬拒绝自动入规则库；连续失败自动降权 `Retired` 并支持一键回滚；
  3. **路由防撞车与版本绑定**：每张卡强制非空 `applies_when` 与 `excludes_when`（排他边界），查重比对既有相似卡；区分 `SkillScope::Global`（上限 **10 条**）与 `SkillScope::RepoScoped { repo_id, dep_fingerprint }`（每仓上限 **20 条**，依赖指纹变化时自动标 `NeedsRevalidation`）。

### 任务 4：顺带清零 `kiana-session --lib` 全部 17 处既有 Clippy `-D warnings` 告警
- W11-S1 已精确定位 `kiana-session` 库中的 17 处既有 Clippy 告警（`agent_session/setup.rs:520` `result_large_err`、`core_init.rs:1031` `collapsible_if`、`permissions_api.rs:21` `type_complexity`、`recovery_protocol.rs:1281` `too_many_arguments`、`integrations/review/mod.rs:26` `double_must_use`、`subagent/runner.rs:519` `collapsible_if`、`subagent/runtime.rs:410` `type_complexity`、`work_context.rs:77` `double_ended_iterator_last`、`work_d3/verifier.rs:58,77` `double_must_use`、`work_d4/egress.rs:251,308,332,343,425` `large_enum_variant`/`result_large_err`、`work_d4/types.rs:178` `large_enum_variant`、`work_ops.rs:813` `unnecessary_sort_by`）。
- 请在不破坏任何公开 API 签名且不超出 `.config/arch-ratchet.json` 单文件行数基线的前提下全部清零（对于改动签名会影响外部调用方的大枚举/大错误/参数数量及 `#[async_trait]` 生成的 `double_must_use`，请使用局部最小作用域 `#[allow(clippy::...)]` 并注意不要增加超线文件行数；`collapsible_if`、`next_back()`、`sort_by_key`、私有 `type` 别名请直接惯用修复），确保 `cargo clippy -p kiana-session --lib --test pm_v2_m2c_m3 --test pm_v2_m2_memo_gate --no-deps -- -D warnings` **退出码 0（零警告）**！

### 测试与验收
- 新增集成测试 `crates/kiana-session/tests/pm_v2_m2c_m3.rs`（覆盖：`depth > 2` 拒绝、写域重叠退回串行、静态冻结符号私改拦截、动态语言无契约冒烟测试禁并行、Always-On 批次合并与 L0/L1/L2 冷却去重、`SkillCard` 五重防呆：无自由字符串通道、无确定性信号拒入库、单任务不晋升/双不同任务 Verifier 转正、连续失败自动退役、依赖指纹漂移标待复核、Global 10 / Repo 20 限容）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-session -- --check
cargo check -p kiana-session --all-targets
cargo clippy -p kiana-session --lib --test pm_v2_m2c_m3 --test pm_v2_m2_memo_gate --no-deps -- -D warnings
cargo nextest run -p kiana-session --test pm_v2_m2c_m3 --test pm_v2_m2_memo_gate --test pm_v2_m1_workbench --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W11-S2_result.md`。
