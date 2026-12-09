# Slice `W20-S14`: `kiana-agent-core` PRD Stage 0 Quick-Win 清零（`PM-06/07/08/09` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-agent-core/**` 与结果报告 `docs/plans/slices/W20-S14_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**严禁破坏 7/7 WASM 严格可移植环**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-agent-core.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-agent-core` 行。

## 2. 核心整改清单（`PM-06/07/08/09` + 清零 `kiana-agent-core` CPO 红线）
1. **`PM-06` [Quick-Win] 修复 `LoopGuard` 中文按字节切块误报并定制分因脱困文案**：
   - 将 `LoopGuard` 重复检测窗口从字节切分改为 Unicode 字符（`char`）安全窗口（绝不在多字节 UTF-8 边界截断或把中文短句误判为 64-char 重复），并针对“重复工具调用”、“重复文本输出”、“错误死循环”分别提供精准脱困提醒文案与硬停后可操作恢复指引。
2. **`PM-07` [Quick-Win] 未知工具报错补充相似工具名纠错建议（`Did you mean?`）**：
   - 当模型或调用方请求未知工具名时，基于编辑距离/前缀匹配从已注册工具列表中给出最相近的 1–3 个候选（`Tool 'foo' not found. Did you mean: ...?`），并保持对完全无关名称不乱推荐。
3. **`PM-08` [Quick-Win] 优化 `BudgetWarning` 人类可读时长、剩余量与一致百分比**：
   - 将墙钟毫秒格式化为人类可读时长（如 `45s`、`2m 15s`），同时展示已用/上限/剩余量与分级紧迫度，确保结构化字段（含 XML ratio 若保留）与正文百分比完全一致不自相矛盾。
4. **`PM-09` [Quick-Win] 清除 JS/TS/V8 移植残留与 `crates/kiana-agent-core/src` 全部 CPO 静态红线**：
   - 更新 `crates/kiana-agent-core/README.md` 为原生 Rust API 示例与用法，清除源码中 JS 驼峰符号提示、V8 风格报错及全部 CPO 静态红线命中（验证 `check_cpo_redlines.py --strict --json` 中 `crates/kiana-agent-core/` 为 **0**）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-agent-core -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-agent-core --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-agent-core --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
