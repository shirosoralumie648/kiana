# Slice `W20-S18b`: `kiana-config` PRD Stage 0 Quick-Win 清零（`PM-04/05/06` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-config/**` 与结果报告 `docs/plans/slices/W20-S18b_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-config.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-config` 行。

## 2. 核心整改清单（`PM-04/05/06` + 清零 `kiana-config` 全部 10 处 CPO 静态红线）
1. **`PM-04` [Quick-Win] 修正登录引导文案**：
   - 删除指向不存在本地文档路径的死链，改为指向真实可用的非交互登录命令（如 `kiana login`）及可复制的常用环境变量示例（如 `ANTHROPIC_API_KEY`、`OPENAI_API_KEY` 等）。
2. **`PM-05` [Quick-Win] 保留 `strict.rs` 单键精确诊断并统一报错语种**：
   - 修复单键配置校验把 `strict.rs` 已计算出的期望类型、枚举范围和合法示例丢弃的问题，完整透出精确诊断并消除中英文混杂。
3. **`PM-06` [Quick-Win] `keybindings.json` 改坏绝不静默归零**：
   - 修复 `keybindings.json` 存在语法错误、未知动作或大小写偏差时直接归零冲掉有效快捷键的缺陷：宽容匹配键位大小写，遇到无效文件时保留上一次有效快捷键表并返回明确诊断告警（含路径与行/列或键名提示），仅在首次冷启无历史有效配置时回落默认键位并上报告警。
4. **清零 `crates/kiana-config/src/**` 全部 10 处 CPO 静态红线命中**：
   - 清除 `auth/keyring/auto.rs`、`auth/keyring/cache.rs`、`auth/keyring/mod.rs`、`models/resolver.rs` 中的库内裸 `eprintln!`/`println!`（改为结构化诊断/tracing 或返回告警）；
   - 清除 `auth/storage.rs` 中的 3 处 `Cannot read properties of` 移植报错残影；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-config/` 剩余违规数为 **0**！
   - 同步在 `crates/kiana-config/src/settings/env_registry.rs` 按字母序登记 `W22-S2`（`kiana-tui`）新增的两个生产环境变量 `KIANA_NOTIFICATIONS` 与 `KIANA_REDUCED_MOTION`（以及本片中如有新增的任何 `KIANA_*` 字面量），确保 `cargo nextest run -p kiana-config --test env_registry` 100% 通过！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-config -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-config --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-config --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
