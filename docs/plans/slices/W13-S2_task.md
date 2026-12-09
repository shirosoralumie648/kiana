# Slice W13-S2: `kiana-evals` — 补齐 PM v2 M2a/M2b/M2c/M3 全档位消融支持 + 清零全部 Clippy `-D warnings` 告警

## 背景与范围
- 负责 crate：`crates/kiana-evals`（**在 W11-S1/W11-S2 与 W13-S1 完成后执行；严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 2 项具体任务

### 任务 1：扩展 `crates/kiana-evals/src/pm_v2_ablation.rs` 覆盖 PM v2 全单因子递进消融阶梯
- 对齐 `kiana_session::work_pm_v2::PmV2FeatureGate` 新增的 `M2aMemo`、`M2bConformalGate`、`M2cSubPm`、`M3AlwaysOnSkillCard` 档位：
  - 在 `PmV2AblationProfile` 新增 `M2aMemoAgent`、`M2bConformalDecisionGate`、`M2cSubPmContract`、`M3AlwaysOnSkillCard`；
  - 扩展 `PmV2RunMetrics` 与 `PmV2ProfileMetrics` 记录：误切率（`wrong_switch_count` / `routing_decisions` → `wrong_switch_rate` 检验 ≤ 1% 门禁）、弃权率（`abstain_count`）、`SkillCard` 投毒拦截计数与多任务净收益判定 `passes_promotion_gate(&PmV2AblationReport)`；
  - 保持 `pm_v2_ablation.rs` ≤ 320 行、单函数 ≤ 80 行、0 `serde_json::to_string`；
  - 扩展 `crates/kiana-evals/tests/pm_v2_ablation.rs` 覆盖完整 M0 → M1 → M2a → M2b → M2c → M3 阶梯消融与晋升门禁（含误切率 > 1% 自动拦截晋升！）。

### 任务 2：清零 `kiana-evals --lib --bins` 全部 5 处既有 Clippy `-D warnings` 告警
- 修复 W8-S2 已定位的 5 处告警（`docker.rs:29–30` 与 `harness.rs:635` 的 `doc_lazy_continuation`、`native.rs:540` 的 `double_must_use`、`work_d2_ablation.rs:1526` 的 `arc_with_non_send_sync`），使 `cargo clippy -p kiana-evals --lib --bins --no-deps -- -D warnings` **退出码 0（零警告）**！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-evals -- --check
cargo check -p kiana-evals --all-targets
cargo clippy -p kiana-evals --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-evals --test pm_v2_ablation --test report --test work_d2_ablation --lib --test-threads 4
python3 scripts/check_architecture.py
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W13-S2_result.md`。
