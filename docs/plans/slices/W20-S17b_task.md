# Slice `W20-S17b`: `kiana-session-core` PRD Stage 0 Quick-Win 清零（`PM-04/05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-session-core/**` 与结果报告 `docs/plans/slices/W20-S17b_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-session-core.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-session-core` 行。

## 2. 核心整改清单（`PM-04/05/06/07` + 清零 `kiana-session-core` CPO 红线）
1. **`PM-04` [Quick-Win] 会话加载/损坏/越界报错改为三段式人话诊断**：
   - 统一 `kiana-session-core` 面向用户的报错文案，提供明确原因、会话文件路径/行号上下文及下一步可操作修复建议，清除 `session_manager/listing_info.rs` 中的 `Cannot read properties of` 等全部 CPO 静态红线残影（目标 `crates/kiana-session-core/` 违规 **0**）。
2. **`PM-05` [Quick-Win] 为 `doctor` / `repair` 提供无副作用干跑预览（Dry-Run Preview）**：
   - 补齐干跑模式或预览报告结构，在真正改写或截断坏行前清晰列出将修复的文件、坏行号、保留条目数与备份位置，降低用户误操作风险。
3. **`PM-06` [Quick-Win] 修复 `/stats` 时区错天与坏文件定位**：
   - 将按天聚合统计修复为支持本地时区偏移（避免 UTC 跨午夜把当天统计错算到昨天/明天），并在扫描遇到坏会话文件时记录并回报精确损坏文件路径而非静默吞错。
4. **`PM-07` [Quick-Win] 自动清理保护命名会话并引入 `.trash` 软删除缓冲**：
   - 清理策略默认跳过并保护用户显式命名（`/name` 或 `custom_name`）的会话（除非显式强制指定），默认将待清理会话移入同根 `.trash` 回收目录并记录清理摘要，支持安全找回。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-session-core -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-session-core --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-session-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
