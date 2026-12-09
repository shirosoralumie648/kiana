# Slice `W21-S12a`: `kiana-rpc-print` PRD Stage 0 残影清零与 SSE/控制面打磨（`PM-05/06/07` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-rpc-print/**` 与结果报告 `docs/plans/slices/W21-S12a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-rpc-print.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2 & §15.4 `kiana-rpc-print` 行。

## 2. 核心整改清单（`PM-05/06/07` + 清零 `kiana-rpc-print` 全部 18 处 CPO 静态红线 + 下游测试对齐）
1. **`PM-05` [Quick-Win] 彻底清零伪造 `(node:PID)` 警告与 V8 TypeError 残影**：
   - 清除 `rpc_mode/ui.rs`、`rpc_mode/js_values.rs`、`rpc_mode/server/commands/prompt.rs`、`print_mode.rs` 等位置全部伪造 `(node:PID)` 告警与 `Cannot read properties of` / V8 风格 TypeError；改为原生清晰 Rust/Kiana 诊断文案。
2. **`PM-06` [Quick-Win] V3 与 HTTP 控制面错误补充可读 `message` 并区分 Origin 拒收与 Token 无效**：
   - 为 V3 与 HTTP 错误响应统一补齐人类可读 `message` 字段（保留原 `code` 兼容）；当 `Origin` 校验失败时明确返回 `origin_rejected` / 对应清晰文案，不再误报 Token 无效。
3. **`PM-07` [Quick-Win] Daemon SSE/WS 细节打磨与 `-o` POSIX 尾换行**：
   - SSE 响应头补齐 `X-Accel-Buffering: no`（防 Nginx 等反代缓冲）并尊重重连 `Last-Event-ID`；优化轮询抖动；`-o` 文件输出补齐 POSIX 尾换行（若非空且无尾换行）。
4. **清零 `crates/kiana-rpc-print/src/**` 全部 18 处 CPO 静态红线命中**：
   - 清除/合规治理 `daemon/control.rs`、`daemon/gateway.rs`、`daemon.rs`、`print_mode.rs`、`rpc_mode/session_events.rs`、`rpc_mode/ui.rs` 等处的裸 `eprintln!`（库侧改为结构化日志/诊断回调，仅保留真正面向 stderr 的受控输出写入器并杜绝直接宏污染）；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-rpc-print/` 违规数为 **0**！
5. **对齐 `W20-S9` & `W24-S1` 下游兼容**：
   - 补齐宿主中构造 `kiana_headless_protocol::ResultObject` 的 Rust 字面量以适配 `W24-S1` 新增的可选字段（`error_code`/`error_category`/`exit_code`/`duration_ms`），确保编译零错误；
   - 核对并更新 `tests/headless_result_and_stream.rs#L1075`（现在输出行列号与脱敏预览，不再回显原始敏感行）与 `tests/stdio_control.rs#L369`（`allow` 现合法支持省略 `updatedInput`）。

## 3. 验收命令（全部必须退出 0；若沙箱禁回环 TCP，请标明受限用例由主控宿主机复跑）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-rpc-print -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-rpc-print --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-rpc-print --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
