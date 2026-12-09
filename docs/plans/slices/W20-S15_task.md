# Slice `W20-S15`: `kiana-durable` PRD Stage 0 高危默认修复与 Quick-Win 清零（`PM-DUR-04/05/06` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-durable/**` 与结果报告 `docs/plans/slices/W20-S15_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-durable.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.3 Pack 0.3 & §15.4 `kiana-durable` 行。

## 2. 核心整改清单（`PM-DUR-04/05/06` + 清零 `kiana-durable` CPO 红线）
1. **`PM-DUR-04` [Quick-Win / 高危默认修复] `JsonlStorageOptions` 默认开启 `fsync: true`**：
   - 将 `JsonlStorageOptions::default()` 的 `fsync` 改为 `true`（杜绝“号称 durable 却默认不刷盘、宿主机断电丢最近记录”），同时保留显式设置 `fsync: false` 的性能测试/临时模式开关，并更新相关单测与文档断言。
2. **`PM-DUR-05` [Quick-Win / 高危默认修复] `read` 等纯只读工具默认 `ReplayPolicy::Safe`**：
   - 审核并修正内置默认工具重放策略表，将确定性/纯只读工具（`read`、`glob`、`grep`、`ls`、`find` 等无副作用只读查询工具）默认设为 `ReplayPolicy::Safe`，避免崩溃恢复时把只读读取误判为需人工核对的副作用操作；同时确保写入/执行类工具（`bash`、`edit`、`write` 等）严格维持保守非自动重放策略。
3. **`PM-DUR-06` [Quick-Win] 彻底清除 JS/TS 移植报错残影与全部 CPO 静态红线**：
   - 排查并清零 `crates/kiana-durable/src/**`（含 `harness/inbox.rs`、`storage/memory.rs`、`storage/sqlite/storage.rs` 等全部 10 处 CPO 静态红线命中）中的 JS/TS 风格错误提示与裸输出，统一改为清晰可操作的 Rust 三段式人话报错。
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-durable/` 剩余违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-durable -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-durable --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-durable --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
