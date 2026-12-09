# Slice `M0-S1`: 动态可配置模型层（增量 Patch + 逐条容错）与彻底修复 Thinking / 真 Ultra 塌陷

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `crates/kiana-ai/**`
  - `crates/kiana-config/src/models/**`
  - `crates/kiana-config/tests/**`（仅新增/更新模型配置测试）
  - `docs/plans/slices/M0-S1_result.md`
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock`、`crates/kiana-ai/data/**` 静态种子哈希清单、或其他 crate；禁止任何 `git` 写操作；生产/wire 路径禁止 `serde_json::to_string`（统一 `kiana-json`）；严守 `check_architecture.py --check-ratchet`（新文件 ≤ 600 行、单函数 ≤ 120 行，不超既有基线）与 7/7 WASM 严格可移植。
- **权威依据**：
  - `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md` §2（模块 A：动态可配置模型层与真 Ultra）
  - `reports/crate-pm-audit/kiana-ai.md` GAP-04 / GAP-09

## 2. 核心整改清单
1. **彻底修复 Thinking 静默升档与 `Xhigh` / `Max`（Ultra）预算塌陷（`crates/kiana-ai`）**：
   - 在 `crates/kiana-ai/src/api/simple_options.rs`：
     - 停止在 `clamp_reasoning` / `thinking_budget_for_level` 中把 `ThinkingLevel::Xhigh` 和 `ThinkingLevel::Max` 硬编码压扁回 `ThinkingLevel::High`；
     - 为 6 档提供独立可配默认预算阶梯（`minimal: 1_024`, `low: 2_048`, `medium: 8_192`, `high: 16_384`, `xhigh: 32_768`, `max: 65_536`，允许被模型自定义 `ThinkingBudgets` 覆写并自动受 `max_tokens` 与剩余上下文夹取）；
     - 核查并确保 Anthropic / OpenAI Responses / OpenAI Completions / Google 适配器正确透传 `xhigh` / `max` 及其预算，不再默默回退 `high`（同时检查并更新受影响的旧单测）。
   - 在 `crates/kiana-ai/src/models/thinking.rs`：
     - 新增 `ThinkingClampInfo { requested, effective, clamped, reason }` 与 `clamp_thinking_level_with_info()`，实行**保守向下钳制**（仅当请求非 `Off` 且向下方向只剩 `Off` 时才选最低可用推理档，绝不静默向上升档），保留向后兼容签名并在 `kiana-ai` 导出。
2. **动态可配置模型层（增量 Patch 覆写 + 逐条容错 + `models.d/*.json` 合并，`crates/kiana-config/src/models/`）**：
   - 保留现有 `models.json` 严格测试行为兼容入口，同时新增/升级宽松增量加载路径：
     - 支持 `mode: "override"`（增量 Patch：只覆写指定的 `contextWindow`/`maxTokens`/`cost`/`thinking`/`headers`/`baseUrl`/`compat`/`extraBody`，无需抄整份模型定义）与 `mode: "define"`（极简定义新模型，仅需 `id` + `api` + `baseUrl`）；
     - 支持加载同目录下 `models.d/*.json`（按文件名排序合并，后加载覆写先加载）；
     - **逐条容错**：单个 provider 或单个 model 条目校验失败时，记录结构化条目级诊断告警并跳过该坏条目，**其余合法自定义条目与内置种子模型 100% 保留可用**，废除“一条写错全份归零”；
     - 保留 `extraBody` / 未知扩展参数透传能力与每模型自定义 `thinkingBudgets` / `thinkingLevelMap`。
3. **全面单测覆盖（覆盖 `MAW-01` 与 `MAW-03` 核心断言）**：
   - 增量 Patch 只改 2 字段即生效 + 坏条目隔离不伤好条目；
   - `high` / `xhigh` / `max` 预算与线缆参数严格阶梯递增、无塌陷；
   - 保守向下钳制与 `clamped: true` 显式回报、零静默升档；
   - 7/7 WASM 严格可移植通过。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-ai -p kiana-config -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-ai -p kiana-config --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ai -p kiana-config --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
将完整实现、关键改动位置与验收实测结果写入 `docs/plans/slices/M0-S1_result.md`。
