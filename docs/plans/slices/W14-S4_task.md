# Slice W14-S4: `kiana-telemetry` — 清零 2 项 P0 (`TEL-001/002`) + OTLP 规范重试/有界内存/W3C 校验修复 (`TEL-003/005/006`)

## 背景与范围
- 负责 crate：`crates/kiana-telemetry`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% WASM 可移植 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-telemetry.md`（重点 `TEL-001`、`TEL-002`、`TEL-003`、`TEL-004`、`TEL-005`、`TEL-006`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`TEL-001` [P0]：修复 OTLP Protobuf `HistogramDataPoint` 三处致命线协议错误**
   - 修复 `crates/kiana-telemetry/src/otel/proto.rs:288-311` (`encode_histogram_point`)：
     - tag 4 (`count`) 改为 `fixed64`（`write_fixed64_field`，不再误用 varint）；
     - tag 6 (`bucket_counts`) 改为 `packed fixed64`（`write_packed_fixed64s`）；
     - tag 7 (`explicit_bounds`) 改为 `packed double`（`write_packed_doubles`）；
     - 按需补齐 tag 11/12 (`min`/`max`) 与 `Span.links`/`flags`；
   - 新增完整的 wire-level 字节解包测试（手写严格 protobuf wire decoder 逐 tag、逐 wire-type 校验 `HistogramDataPoint` 二进制输出！）。
2. **`TEL-002` [P0]：将 `privacy_pipelines` 全面接入生产 `OtlpExporter` 三信号路径 + 封堵 `log.body` 泄露**
   - 将 `privacy_pipelines.rs` 中的 `is_sensitive_key`、`redact_text`（多厂商凭据、URL 密码、内联 kv 密钥）与可配置路径擦除接入 `OtlpExporter` 的 traces/metrics/logs 发送路径，消除死代码孤岛；
   - 在 `send_logs` 中强制对 `log.body` 应用 `ContentCapture` 门禁、隐私脱敏与截断，截断时统一补写 `truncated=true` 标记；出站鉴权头标记 sensitive 避免日志回显。
3. **`TEL-003`/`005`/`006` [P1]：修复 OTLP 重试语义、内存泄漏与 W3C 校验**
   - 修正 `otel/exporter.rs` 重试分类（HTTP 429/502/503/504 + `Retry-After`、gRPC `UNAVAILABLE`/`DEADLINE_EXCEEDED`/`RESOURCE_EXHAUSTED` + 指数退避 + 失败计数 `ExportFailed` 不提前清零）；
   - 为 `InMemoryTelemetryContext`（无导出器路径）施加 spans/metrics/logs 统一有界淘汰上限（修复取消 span 永久驻留泄漏）；
   - 修正 `w3c.rs` 严格拒绝大写 hex / `+1`、`tracestate` 合法 `@` 多租户键与值内空格，并引入基础 `Sampler` trait（`AlwaysOn`/`AlwaysOff`/`TraceIdRatioBased`/`ParentBased`）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-telemetry -- --check
cargo check -p kiana-telemetry --all-targets
cargo clippy -p kiana-telemetry --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-telemetry --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S4_result.md`。
