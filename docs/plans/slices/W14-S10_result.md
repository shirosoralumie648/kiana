# W14-S10 实施与验收报告

`kiana-headless-protocol` 已实现 HP-01～06 的协议层改动。最终五条验收命令均通过，Nextest 共 30 项通过。现有 CLI 的外部 stdio 取消分发仍依赖旧消息类型，详见下文。

## 协议改动

| 编号 | 实现与验证 |
| --- | --- |
| HP-01 | 导出 `PROTOCOL_VERSION = "1.0"`。控制请求的 `initialize` 子类型携带客户端版本闭区间、可选客户端信息、希望过滤的事件和请求行上限。`InitializeRequest::negotiate` 按数值比较 `major.minor`，检查版本交集，返回选定版本、服务端支持范围、能力标志和有效行上限。无交集时返回 `UnsupportedVersion` 及服务端版本范围。回归测试覆盖非法格式、反向区间、版本不兼容和行上限协商。[初始化协议](../../../crates/kiana-headless-protocol/src/control/initialize.rs) |
| HP-02 | `StreamEvent` 按 `type` 区分会话头、运行和轮次、文本和思考增量、工具阶段、子代理、用量、Work，以及初始化、重试、限流与压缩事件。已知事件可带查询 ID、子代理运行 ID 和时间戳，旧 `message_update` 信封里的增量也可类型化解析。未知类型保留整个原始 JSON 对象，已知类型的畸形负载返回解码错误。[事件定义](../../../crates/kiana-headless-protocol/src/event.rs) · [事件测试](../../../crates/kiana-headless-protocol/tests/stream_events.rs) |
| HP-03 | `parse_stream_input_line` 一次解析即产生 `StreamInputMessage::ControlCancelRequest`。`requestId` 只在控制帧及适用的响应信封归一化，`request_id` 优先。新增输入消息的规范编码，测试覆盖两种字段拼写、缺失与无效 ID、用户字段的归一化边界和文本块往返。[输入协议](../../../crates/kiana-headless-protocol/src/stream_input.rs) · [控制协议测试](../../../crates/kiana-headless-protocol/tests/control_stream_protocol.rs) |
| HP-04 | `JsonlLineReader` 和 `pump_jsonl` 使用默认 8 MiB 原始字节上限，计数排除 LF 与一个尾随 CR。`push_bytes_checked` 对每条超限帧报告一次 `LineTooLong`，丢弃至下一个 LF 后继续。分帧对输入块按 LF 单次切分，完成的行直接移出缓冲，跨块 UTF-8 解码语义沿用既有实现。旧无错误返回的读取接口跳过超限帧，`pump_jsonl` 遇到首个超限帧返回携带 `LineReadError` 的 `InvalidData`。测试覆盖 CRLF、跨块越界、同块恢复、无 LF 的超长输入、无效 UTF-8 和批量短行。[JSONL 实现](../../../crates/kiana-headless-protocol/src/jsonl.rs) · [JSONL 测试](../../../crates/kiana-headless-protocol/tests/jsonl_roundtrip.rs) |
| HP-05 | `ErrorInfo` 包含 `code`、`message`、`retryable`、`retry_after_ms`、`http_status` 和 `details`，错误码由 `ProtocolErrorCode` 提供。初始化协商、运行结束、重试、限流及子代理错误可携带结构化数据。原有控制失败帧仍使用文本 `error`。[错误模型](../../../crates/kiana-headless-protocol/src/error.rs) |
| HP-06 | `export_protocol_schema()` 复用预置 `schemars`，生成经 `kiana_json` 稳定序列化的 Draft 2020-12 契约，包含 32 个 `$defs`，可按类型引用。快照锁定完整定义，集成测试核对 Schema 元数据、引用、权限线字段与双向编解码。ADR-018 的 11 键顺序及预算结果尾部 `budget` 通过既有成功和预算样本的逐字节断言。[Schema 导出](../../../crates/kiana-headless-protocol/src/schema.rs) · [Schema 测试](../../../crates/kiana-headless-protocol/tests/protocol_schema.rs) · [Schema 快照](../../../crates/kiana-headless-protocol/tests/snapshots/protocol_schema__protocol_schema_snapshot.snap) |

## 范围和兼容性

- 本次写入限于 `crates/kiana-headless-protocol` 源码、测试、快照和本报告。复用已有 `schemars` 依赖声明，未执行 Git 写操作。根 `Cargo.toml` 和 `Cargo.lock` 的 SHA-256 实施前后相同。
- 读取现有 CLI 分发代码确认，它只会在 `Unknown { msg_type: "control_cancel_request" }` 分支转发取消。切换到一等取消类型后，现有分发会落入默认分支，外部 stdio 取消不会被转发。该调用点位于任务禁止修改的 `kiana-rpc-print`。CLI 和 SDK 的初始化协商、Work 等新事件的生产接线也位于各自的 crate，本次验收覆盖协议层。[现有 CLI 分发](../../../crates/kiana-rpc-print/src/headless_stream.rs#L200-L238)
- 用同一架构脚本的函数复查本 crate 的 11 个生产 Rust 文件和 5 个集成测试文件。Ratchet 与 Serde 均通过，最长生产文件为 466 行，最长生产函数为 57 行，`event.rs` 为 233 行。

## 验收命令与输出

各命令使用任务指定的环境 `CARGO_INCREMENTAL=1`、空 `RUSTC_WRAPPER`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_BUILD_JOBS=4`。

```text
$ cargo fmt -p kiana-headless-protocol -- --check
Exit code: 0
```

```text
$ cargo check -p kiana-headless-protocol --all-targets
    Blocking waiting for file lock on build directory
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 23.37s
Exit code: 0
```

```text
$ cargo clippy -p kiana-headless-protocol --all-targets --no-deps -- -D warnings
    Blocking waiting for file lock on build directory
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 14.93s
Exit code: 0
```

```text
$ cargo nextest run -p kiana-headless-protocol --test-threads 4
    Blocking waiting for file lock on build directory
    Finished `test` profile [unoptimized] target(s) in 14.70s
────────────
 Nextest run ID 3d506688-3c5b-4eee-9f7a-6aeb60f1fa8e with nextest profile: default
    Starting 30 tests across 6 binaries
        PASS [   0.012s] ( 1/30) kiana-headless-protocol jsonl::tests::serialize_json_line_appends_one_lf
        PASS [   0.013s] ( 2/30) kiana-headless-protocol::control_stream_protocol cancellation_is_typed_and_aliases_are_control_only
        PASS [   0.018s] ( 3/30) kiana-headless-protocol jsonl::tests::reader_strips_exactly_one_cr
        PASS [   0.019s] ( 4/30) kiana-headless-protocol::control_stream_protocol control_protocol_tolerance
        PASS [   0.020s] ( 5/30) kiana-headless-protocol::control_stream_protocol control_wire_messages_roundtrip
        PASS [   0.014s] ( 6/30) kiana-headless-protocol::control_stream_protocol initialize_reports_invalid_and_incompatible_requests
        PASS [   0.020s] ( 7/30) kiana-headless-protocol::control_stream_protocol initialize_negotiates_version_capabilities_and_line_size
        PASS [   0.016s] ( 8/30) kiana-headless-protocol::control_stream_protocol permission_prompt_outcome_wire_contract
        PASS [   0.010s] ( 9/30) kiana-headless-protocol::jsonl_roundtrip byte_limit_counts_original_input_including_unfinished_utf8
        PASS [   0.015s] (10/30) kiana-headless-protocol::jsonl_roundtrip checked_reader_reports_one_error_per_frame_and_recovers_across_chunks
        PASS [   0.020s] (11/30) kiana-headless-protocol::jsonl_roundtrip byte_limit_excludes_only_one_trailing_cr_and_the_lf
        PASS [   0.021s] (12/30) kiana-headless-protocol::control_stream_protocol stream_input_parse_valid_and_invalid_lines
        PASS [   0.016s] (13/30) kiana-headless-protocol::jsonl_roundtrip jsonl_reader_roundtrip
        PASS [   0.014s] (14/30) kiana-headless-protocol::jsonl_roundtrip mixed_inputs_keep_deferred_decoder_bytes_after_text
        PASS [   0.028s] (15/30) kiana-headless-protocol::jsonl_roundtrip reader_extracts_many_small_frames_and_keeps_the_unfinished_tail
        PASS [   0.029s] (16/30) kiana-headless-protocol::protocol_schema permission_schema_and_serde_use_existing_wire_names
        PASS [   0.022s] (17/30) kiana-headless-protocol::protocol_schema result_schema_and_serde_preserve_adr_018
        PASS [   0.009s] (18/30) kiana-headless-protocol::result_protocol result_budget_exact
        PASS [   0.012s] (19/30) kiana-headless-protocol::result_protocol result_key_order_denials_and_number_normalization
        PASS [   0.036s] (20/30) kiana-headless-protocol::protocol_schema schema_exports_core_contracts_with_resolvable_references
        PASS [   0.011s] (21/30) kiana-headless-protocol::result_protocol result_rejects_invalid_wire_fields
        PASS [   0.010s] (22/30) kiana-headless-protocol::result_protocol result_success_exact
        PASS [   0.092s] (23/30) kiana-headless-protocol::jsonl_roundtrip pump_returns_invalid_data_for_an_overlong_default_frame
        PASS [   0.012s] (24/30) kiana-headless-protocol::stream_events future_events_preserve_the_original_object_and_malformed_known_events_fail
        PASS [   0.014s] (25/30) kiana-headless-protocol::result_protocol stop_reason_all_eleven_variants_and_null
        PASS [   0.010s] (26/30) kiana-headless-protocol::stream_events init_and_retry_events_expose_version_and_structured_error
        PASS [   0.010s] (27/30) kiana-headless-protocol::stream_events session_run_and_turn_events_use_the_existing_wire_tags
        PASS [   0.011s] (28/30) kiana-headless-protocol::stream_events text_and_thinking_deltas_round_trip_standalone_and_inside_message_update
        PASS [   0.013s] (29/30) kiana-headless-protocol::stream_events tool_subagent_usage_and_work_events_round_trip
        PASS [   0.238s] (30/30) kiana-headless-protocol::protocol_schema protocol_schema_snapshot
────────────
     Summary [   0.305s] 30 tests run: 30 passed, 0 skipped
Exit code: 0
```

```text
$ python3 scripts/check_architecture.py --check-ratchet --check-serde
[PASS] ratchet (scanned_files=1882, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1882)
Architecture checks: PASS (2/2)
Exit code: 0
```

### 复跑记录

首次 Clippy 报告 Schema 辅助枚举的变体大小差异过大，退出码为 101。将较大的辅助变体装箱后重跑通过，Schema 快照通过且无需更新。共享工作区在实施前与首次验收中曾报告其他 crate 的 Ratchet 超限，最终复跑通过。本次改动限定在目标 crate 和本报告。

```text
$ sha256sum Cargo.toml Cargo.lock
d302d8c8f1bf5ae1d76d4fcab4e4259ee46de3b71fb6b196f2917cfa27447afe  Cargo.toml
e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21  Cargo.lock
```
