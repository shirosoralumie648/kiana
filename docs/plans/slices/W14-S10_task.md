# Slice W14-S10: `kiana-headless-protocol` — 全面补齐 `HP-01~06`（有界防 OOM JSONL、版本协商、强类型流事件、结构化错误与 `schemars` Schema 导出）

## 背景与范围
- 负责 crate：`crates/kiana-headless-protocol`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`schemars = "=1.2.3"` 已预置在本 crate 依赖中）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-headless-protocol.md`（重点 `HP-01`~`06`）。
- **建筑约束**：严禁破坏既有 ADR-018 11 键 `ResultObject` 契约！新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`HP-04` [P1 · 防 OOM 安全]：为 `JsonlLineReader` / `pump_jsonl` 增加行长度上限与 O(N) 线性消费**
   - 新增 `DEFAULT_MAX_LINE_BYTES: usize = 8 * 1024 * 1024`（对齐 v3 `8 MiB`）、`JsonlLineReader::with_max_line_bytes(usize)` 与 `push_bytes_checked`（返回 `Vec<Result<String, LineReadError>>`，超限时丢弃至下一个 `\n` 防断帧/OOM）；
   - 消除 `take_lines()` 循环内反复 `drain(..=index)` 的 O(M²) 内存搬移（改为单次线性切分 + 一次性清理已消费前缀）。
2. **`HP-03` [P1]：`StreamInputMessage` 一等支持 `ControlCancelRequest`**
   - 新增 `StreamInputMessage::ControlCancelRequest(ControlCancelRequest)` 并在 `parse_stream_input_line` 中原生解析；
   - 将 `normalize_request_id_aliases` 严格收敛到控制消息分支，不误改普通用户消息字段。
3. **`HP-01`/`02`/`05` [P1]：版本协商、强类型 `StreamEvent` 联合体与机器可读 `ErrorInfo`**
   - 导出 `PROTOCOL_VERSION = "1.0"`；扩展 `ControlRequestPayload::Initialize(InitializeRequest)` 与 `InitializeResponse`（版本范围 + 服务端能力标志）；
   - 新增纯数据模块 `crates/kiana-headless-protocol/src/event.rs`（≤ 280 行）：定义 `#[serde(tag = "type")]` 强类型 `StreamEvent`（涵盖会话头、运行/轮次生命周期、`TextDelta`、`ThinkingDelta`、`ToolStart`/`ToolProgress`/`ToolEnd`、`SubagentEvent`、`UsageUpdate`、`WorkEvent` 与 `Unknown { event_type, raw }` 兜底）；
   - 新增结构化错误模型 `ErrorInfo { code: ProtocolErrorCode, message, retryable, retry_after_ms, http_status, details }`。
4. **`HP-06` [P1]：基于 `schemars` 为核心协议类型生成 JSON Schema Draft 2020-12 导出函数与契约快照测试**
   - 为核心协议类型派生 `schemars::JsonSchema` 并新增 `export_protocol_schema() -> serde_json::Value`（经 `kiana_json` 稳定序列化）及完整集成测试校验 Schema 完整性与往返编解码！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-headless-protocol -- --check
cargo check -p kiana-headless-protocol --all-targets
cargo clippy -p kiana-headless-protocol --all-targets --no-deps -- -D warnings
cargo nextest run -p kiana-headless-protocol --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S10_result.md`。
