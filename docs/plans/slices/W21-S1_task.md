# Slice `W21-S1`: `kiana-desktop-core` PRD Stage 0 Quick-Win 清零（`PM-05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-desktop-core/**` 与结果报告 `docs/plans/slices/W21-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-desktop-core.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §9.2 & §15.4 `kiana-desktop-core` 行。

## 2. 核心整改清单（`PM-05/06/07`）
1. **`PM-05` [Quick-Win] 修复 4 处状态错配**：
   - 用户取消操作不再错报 `E_INVALID`（改为清晰取消状态）；
   - 已是最新版本不再错报 `Downgrade`；
   - 未开启远控不再误报“并发上限 0”；
   - 超长帧不再谎称设备离线（明确提示帧超限与原因）。
2. **`PM-06` [Quick-Win] 延长 Sidecar 自动重连退避窗口并在健康恢复后重置计数**：
   - 将 Sidecar 重连从易永久“假死”的短窗口升级为合理指数退避（覆盖合盖休眠后恢复），并在连接稳定健康后重置失败重试计数，补齐休眠/多次断连恢复单测。
3. **`PM-07` [Quick-Win] 打磨诊断日志与敏感脱敏细节**：
   - 修复超长崩溃行静默消失与首行腰斩（按 UTF-8 字符边界安全保留关键头部与尾部）；
   - 修复中文标点被误吞；
   - 补齐企业代理 URL 账密（`http://user:pass@proxy`）脱敏。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-desktop-core -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-desktop-core --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-desktop-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
