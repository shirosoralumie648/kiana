# Slice `W20-S12`: `kiana-chord` PRD Stage 0 Quick-Win 清零（`CHORD-PM-05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-chord/**` 与结果报告 `docs/plans/slices/W20-S12_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-chord.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-chord` 行。

## 2. 核心整改清单（`CHORD-PM-05/06/07` + 清零 `kiana-chord` CPO 红线）
1. **`CHORD-PM-05` [Quick-Win] 修复 `Frame::validate` 误报字段名并补检 `resync.m`**：
   - 修复 `hold.at`、`call.member`、`state.m` 为空时统一误报 `"name must not be empty"` 的问题，改为精确字段名（如 `"hold.at must not be empty"` 等）；补齐 `resync.m` 非空校验与单元测试。
2. **`CHORD-PM-06` [Quick-Win] 订阅句柄支持 RAII 自动退订并根治 `StaticRegistryView::subscribe` 首次回调自死锁**：
   - 为订阅句柄实现 `Drop`（或提供显式 RAII `SubscriptionGuard` 并在现有订阅句柄上支持安全自动退订，同时兼容显式 `.unsubscribe()` 幂等调用不重复报错），并修复 `StaticRegistryView::subscribe` 持有锁时触发首次回调导致同线程再入自死锁的隐患；补齐并发/再入单测。
3. **`CHORD-PM-07` [Quick-Win] 契约 Token、跨版本绑定与 SQLite 迁移报错补充明细与可操作建议**：
   - 在契约校验、版本不匹配及 SQLite 迁移报错中保留精确版本号/表名/路径/冲突字段与下一步可操作指引（三段式人话报错），严禁丢失上下文。
4. **清零 `crates/kiana-chord/src/**` 全部 CPO 静态红线命中**（包括 `schema/diagnostics.rs` 中的 `schema is false` 等移植残影）：
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-chord/` 剩余违规数为 **0**。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-chord -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --features sqlite-node --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --test-threads 4
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
