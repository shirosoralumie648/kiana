# Slice W11-S1: `kiana-session` — PM v2 M2a（独立 `MemoAgent` 协议）+ M2b（`Jev` 删失感知在线共形 `DecisionGate`）

## 背景与范围
- 负责 crate：`crates/kiana-session` 的 `src/work_pm_v2/` 目录（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **设计权威**：严格对照 `docs/plans/design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md` §3.1（DecisionGate）与 §3.3（Memo Agent），且新增模块**严禁使用 `std::fs`、`libc` 或裸 `SystemTime::now()`**（时钟/哈希检查由调用方注入，保持 100% 纯可移植以便随时抽入独立 `kiana-work-core` / WASM！）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一走 `kiana_json`。

## 必须完成的 2 项具体任务

### 任务 1：PM v2 M2a — 独立 `MemoAgent` 混合召回协议（`crates/kiana-session/src/work_pm_v2/memo.rs` ≤ 420 行）
- 在 `crates/kiana-session/src/work_pm_v2/mod.rs` 导出 `pub mod memo;` 与 `pub mod decision_gate;`，并扩展 `PmV2FeatureGate` 枚举以支持 `M2aMemo`、`M2bConformalGate`（保留原有 `Off`/`M0Only`/`M1WorkbenchClm` 变体及方法完全向后兼容！）。
- 实现 `memo.rs`（≤ 420 行，单函数 ≤ 90 行）：
  - 混合召回返回契约 `MemoResponse`：
    - `inline_critical_notes: Vec<String>`（短红线/踩坑，强制硬限每条 ≤ 3 行，零额外轮次直出）；
    - `structured_pointers: Vec<MemoPointer>`（每条强带 `pointer_id`、`what_is_inside`、`trigger_keywords: Vec<String>`、`expand_token_cost: usize`）；
    - `facts: Vec<MemoFact>`（含 `id`、`claim`、`source`、`freshness: FactFreshness::{Fresh, EvictedStale, Unverified}`、`trust_label: TrustLabel::{MechanicalReceipt, TrustedUser, UntrustedExternal}`）；
    - `workbench_delta_proposals: Vec<WorkbenchDeltaProposal>`；
  - `MemoRetrievalSource::{ConversationArchive, LongTermMemory, WorkLedger, ObservationTrust}`；
  - **版本保鲜物理撤出与污点透传**：给定文件当前 sha 指纹对比表，凡哈希漂移的事实自动将 `claim` 物理替换为 `[EVICTED_STALE]` 空壳并将 `freshness` 标为 `EvictedStale`；外部来源 `UntrustedExternal` 严格禁止被降级或剥离 `trust_label`；
  - **有界展开守卫**：`expand_pointer(pointer, raw_content, max_tokens)` 硬锁展开上限 `MAX_MEMO_EXPAND_TOKENS = 800`；
  - 稳定 JSON 序列化经 `kiana_json::js_object::stringify`。

### 任务 2：PM v2 M2b — 删失感知在线共形 `DecisionGate`（`crates/kiana-session/src/work_pm_v2/decision_gate.rs` ≤ 480 行）
- 实现 §3.1 完整协议（≤ 480 行，单函数 ≤ 90 行）：
  - 输入结构 `DecisionGateInput`（`event_kind`、`incoming_text`、`active_work_id`、`portfolio_summary`、`workbench_metrics`、`recent_tail_turns`）与并行四头输出 `DecisionGateOutput`（`work_routing`、`memory_recall`、`workbench_epoch`、`anomaly_guard`）；
  - 可插拔后端 `DecisionGateBackend` trait + 三种实现：
    1. `JevBackend`（已校准原生分布后端，支持在线共形预测集合）；
    2. `FastLlmBackend`（未校准降级后端，**硬禁止静默切换 Work**，强制弃权转 `<gate-hints>`）；
    3. `DeterministicOnlyBackend`（纯规则基线，仅识别显式 `/work` 命令，用于消融对照）；
  - **删失感知在线共形集合门控 `OnlineConformalCalibrator`（目标误切率 `alpha <= 0.01`）**：
    - `conformal_prediction_set(&candidates) -> Vec<WorkCandidate>`：基于在线非一致分数分位数输出预测集合 `S(x)`；
    - **写作用域切换铁律**：仅当 `backend.is_calibrated()`（即 `JevBackend`）且 `S(x).len() == 1` 时允许 `RoutingOutcome::AutoSwitch { work_id, l1_echo }`（强制生成 L1 显式回显 `[当前项目: ...]`）；一旦 `S(x).len() != 1` 或后端未校准，一律返回 `RoutingOutcome::AbstainWithHints { candidates }`（严禁静默切 Work！）；
    - **只读操作**：`memory_recall` / `anomaly_guard` 在 `confidence >= 0.75` 时放行；
    - **防沉默删失污染**：`record_feedback(sample, FeedbackObservation::{ExplicitConfirmed, ExplicitCorrected, CensoredSilence})` — 收到 `CensoredSilence`（用户未纠错）时**绝对不写入正样本校准窗**！仅显式观测样本更新校准窗。

### 测试与验收
- 新增集成测试 `crates/kiana-session/tests/pm_v2_m2_memo_gate.rs`（覆盖：短红线 ≤3 行校验、哈希漂移物理撤出正文、外部污点 `UntrustedExternal` 透传、展开 ≤800 tokens 截断、Jev 单元素共形集自动切 + L1 回显、多元素共形集弃权、FastLlm 未校准硬禁静默切、沉默删失不污染校准窗、DeterministicOnly 基线行为）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-session -- --check
cargo check -p kiana-session --all-targets
cargo clippy -p kiana-session --test pm_v2_m2_memo_gate --no-deps -- -D warnings
cargo nextest run -p kiana-session --test pm_v2_m2_memo_gate --test pm_v2_m1_workbench --test pm_v2_m0_hardening --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W11-S1_result.md`。
