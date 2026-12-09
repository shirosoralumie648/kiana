# Slice `W20-S13`: `kiana-sdk` PRD Stage 0 Quick-Win 清零（`SDK-PM-04/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-sdk/**` 与结果报告 `docs/plans/slices/W20-S13_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 7/7 WASM 严格可移植环与 Windows MSVC 交叉检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-sdk.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-sdk` 行。

## 2. 核心整改清单（`SDK-PM-04/05/06/07`）
1. **`SDK-PM-04` [Quick-Win] 消除 `TextDelta` vs `MessageUpdate` 暗坑，提供人体工学流式消费 API**：
   - 在事件类型上提供 `.text_delta() -> Option<&str>`（统一正确覆盖文本增量变体，消除误判暗坑）；提供便捷的一键 `prompt()`（收集完整文本与结果元数据）及轻量流式消费封装（如兼容现有依赖的 `futures_core::Stream` 或迭代器/流适配器，严禁修改 `Cargo.toml` 新增依赖！）。
2. **`SDK-PM-05` [Quick-Win] 降低 `KianaOptions` 与权限回调样板代码**：
   - 为 `KianaOptions` 补齐 `Debug`、`Clone`（如含不可 Clone 回调时合理使用 `Arc` 包装或兼容实现）与链式 Builder 方法；提供闭包式权限回调构造器（例如 `PermissionCallback::from_fn(...)` / `from_async_fn(...)`），将 25 行 struct + `Box::pin` 样板压缩为 1–3 行！
3. **`SDK-PM-06` [Quick-Win] 补齐 `--yes` / `--approve` 显式映射并保留成功退出时的 `stderr` 告警**：
   - 在无头 CLI 参数构建中支持显式非破坏性批准开关（替代强迫用户滑向危险的 `BypassPermissions`），并在子进程退出码为 `0` 时仍把捕获到的 `stderr` 告警保留在结果/诊断字段中，不静默吞掉。
4. **`SDK-PM-07` [Quick-Win] 完善超时与 `Drop` 取消语义**：
   - 当 `Query` / 会话句柄因超时或提前 `Drop` 时，主动发送中断/取消信号并安全终止仍在消耗 Token 的子进程任务；将 `close()` 关停超时改为可通过选项配置（保留合理默认值），并补齐单测验证。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sdk -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sdk --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sdk --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sdk --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
