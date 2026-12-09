# Slice W8-S2: `kiana-evals` — 清零全仓最后 1 处 `--check-dag` 违规 + PM v2 M0/M1 消融档位支持

## 背景与范围
- 负责 crate：`crates/kiana-evals`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。工作区包含 `crates/kiana-evals` 的既有未提交改动，**必须基于磁盘当前内容修改，严禁回退**。
- **严禁**新增外部 Cargo 依赖；**严禁**在新增或修改的生产代码中使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 2 项具体任务

### 任务 1：清零全仓最后 1 处 `--check-dag` 违规（`crates/kiana-evals/src/report.rs:82`）
- 当前 `crates/kiana-evals/src/report.rs` 第 78–204 行定义了 `mod js_number` 内的 `pub fn format_js_number(value: f64) -> String`（连同手工 `ryu` 分解代码），触发 `scripts/check_architecture.py --check-dag` 的最后 1 处失败：
  `crates/kiana-evals/src/report.rs:82: format_js_number must be defined only in crates/kiana-json/src/js_num.rs`。
- **注意精确语义差异**：
  - `kiana_json::js_num::format_js_number(value)` 遵循 ECMAScript `String(number)`（`NaN` → `"NaN"`，`Infinity` → `"Infinity"`，`NEG_INFINITY` → `"-Infinity"`，有限值含 `-0.0` → `"0"`）；
  - `report.rs` 中的 JSON 序列化需要遵循 `JSON.stringify`（`NaN` 与 `±Infinity` → `"null"`，有限值与 `kiana_json::js_num::format_js_number` 逐字一致）！
- 具体改法：
  1. 在 `report.rs` 中将 `js_number::format_js_number` 改名为 `format_json_number`（**不再定义任何名为 `fn format_js_number` 的函数**），并直接委托给 `kiana_json::js_num::format_js_number(value)` 处理所有有限值（非有限值返回 `"null".to_string()`），彻底删掉重复的手工 `ryu` 分解与指数格式化代码！
  2. `js_number::format_js_string(value)` 直接委托给 `kiana_json::js_num::format_js_number(value)`！
  3. 同步更新 `report.rs` 内所有对 `js_number::format_js_number` 的调用点与测试（保留所有黄金数值断言 100% 通过！）。
- 验证 `python3 scripts/check_architecture.py --check-dag` 返回 **`[PASS] dag`（全仓 0 违规）**！

### 任务 2：新增 PM v2 M0/M1 消融评测档位（`crates/kiana-evals/src/pm_v2_ablation.rs`）
- 在 `crates/kiana-evals/src/lib.rs` 按字母序导出 `pub mod pm_v2_ablation;`。
- 新增 `crates/kiana-evals/src/pm_v2_ablation.rs`（≤ 320 行，单函数 ≤ 80 行，0 `serde_json::to_string`，单元测试放 `crates/kiana-evals/tests/pm_v2_ablation.rs`）：
  - 与 `kiana_session::work_pm_v2`（Wave 3 W3-S1 交付）和 `work_d2_ablation.rs` 协同：
  - 定义 `PmV2AblationProfile::{BaselineLegacy, M0CacheHysteresisThinking, M1WorkbenchClm}`：
    - `BaselineLegacy`：对照组（旧版编排，无滞回/无两区 CLM）；
    - `M0CacheHysteresisThinking`：开启 M0（Anthropic ≤4 前缀缓存断点 + 子代理 `thinking_level` 继承 + 120K/40K 滞回批量清理）；
    - `M1WorkbenchClm`：在 M0 基础上开启 M1（4 角色极简主 PM `MasterPm`/`Scout`/`Builder`/`Verifier` + 两区 CLM `workbench.md` + 有界 `peek_source`/`peek_artifact`）；
  - 定义 `PmV2RunMetrics`（`profile`, `prompt_tokens`, `cached_prompt_tokens`, `output_tokens`, `task_passed`, `wall_ms`, `workbench_zone_a_stable: bool`）及聚合与晋升对比函数 `compare_pm_v2_profiles(baseline, candidate) -> PmV2AblationReport`（计算缓存命中率增量 `cache_hit_delta`、通过率增量 `pass_rate_delta`、token 节省比例，并用 `kiana_json::js_object::stringify` 输出稳定 JSON 报告）。
- 新增集成测试 `crates/kiana-evals/tests/pm_v2_ablation.rs`：
  - 验证三种 `PmV2AblationProfile` 的配置解析、与 `kiana_session::work_pm_v2` 角色/工作台契约联动（如校验两区 CLM `WorkbenchClm` 不可变 Zone A 完整性），以及 `compare_pm_v2_profiles` 的确定性指标汇总与 JSON 输出。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-evals -- --check
cargo check -p kiana-evals --all-targets
cargo clippy -p kiana-evals --lib --test pm_v2_ablation -- -D warnings
cargo nextest run -p kiana-evals --test pm_v2_ablation --lib --test-threads 4
python3 scripts/check_architecture.py
python3 scripts/check_wasm_portability.py --strict-all
```
（注意：此时如果前置波次已合入，`python3 scripts/check_architecture.py` 应当全项 **5/5 PASS**！）

完成后将详细的中文结果报告写入 `docs/plans/slices/W8-S2_result.md`。
