# Slice `W25-S2`: `kiana-telemetry` Stage 3A 全量闭环（隐私档位自查、Langfuse/Jaeger OTLP 兼容性与 `telemetry test` 预检、可读 `render_trace` 与 Chrome Trace 导出 · `PM-01/02/03/07/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-telemetry/**` 与结果报告 `docs/plans/slices/W25-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**严禁破坏 7/7 WASM 严格可移植环**（`check_wasm_portability.py --strict-all` 必须 0 blockers）！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-telemetry.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.4 & §15.4 `kiana-telemetry` 行。

## 2. 核心整改清单（`PM-01/02/03/07/08/09/10` 全清 + 清零 `crates/kiana-telemetry/` 全部 CPO 红线）
1. **`PM-01` [Must-Have] 隐私档位与有效采集配置自查视图**：
   - 提供结构化与人类可读 `TelemetryPrivacySummary` / `describe_effective_config()`，明确列示当前隐私档位（`off`/`essential`/`standard`/`full`）、4 条信号管道开关状态、生效端点（脱敏）、内容捕获策略与关闭命令。
2. **`PM-02` [Must-Have] 修复 Langfuse/Jaeger/OTLP 真实 401/404 痛点并补齐 `telemetry test` 预检引擎**：
   - 正确对 `OTEL_EXPORTER_OTLP_HEADERS` 中的百分号编码值执行 URL 解码（修 Langfuse Basic Auth 等 401 问题）；
   - 按实际配置信号（traces/logs/metrics）独立路由与发包，避免向仅开 traces 的接收端发 logs/metrics 触发 404 噪音；修正 gRPC 状态校验逻辑；
   - 提供库级 `run_otlp_preflight()`（供 `kiana telemetry test` 调用），发送受控诊断探针并返回清晰三段式连通报告（endpoint、协议、状态码、脱敏响应、耗时与修复建议）。
3. **`PM-03` [Must-Have] 升级 `render_trace` 为人类可读耗时/成本瓶颈摘要**：
   - 将 `render_trace` 升级为清晰的层级树 + 耗时占比条 + Top 慢操作与 Token/成本瓶颈归因摘要（同时兼容既有结构化字段），告别原始调试 dump。
4. **`PM-07/08/09/10` [Should/Nice-to-Have] Span 成本属性、采样/压缩与本地 Chrome Trace 导出**：
   - 在 GenAI Span 上标准挂载成本/缓存命中属性；支持可配置采样器（`AlwaysOn`/`AlwaysOff`/`TraceIdRatio`）与轻量 gzip 压缩选项（仅复用已有依赖，严禁改 `Cargo.toml`）；
   - 提供本地 Chrome Trace Event JSON（`chrome://tracing` / Perfetto 兼容）导出函数（统一经 `kiana-json` 序列化）；
   - 清零 `crates/kiana-telemetry/src/**` 全部 CPO 静态红线命中（如 `memory.rs` 剩余 1 处，目标 **0**！）。

## 3. 验收命令（全部必须退出 0；若沙箱禁回环 TCP，请列出受限用例由主控宿主机实网复跑）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-telemetry -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-telemetry --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-telemetry --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
