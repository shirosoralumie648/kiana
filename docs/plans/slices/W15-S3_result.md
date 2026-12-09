# W15-S3 实施与验收结果

**SDK-001、SDK-002、SDK-004 和 SDK-005 的本切片改动已落实。** 7 条指定命令均已执行，6 条通过。全仓架构检查报告了切片范围外的 7 项超限，SDK 专项架构检查通过。Linux 运行了 44 项测试，全部通过。

实施前完整阅读了 `docs/plans/slices/W15-S3_task.md`、`reports/crate-gap-audit/kiana-sdk.md` 和 ADR-018。写入范围为 `crates/kiana-sdk` 与本报告。根 `Cargo.toml` 和 `Cargo.lock` 的 SHA-256 在实施前后相同。SDK 沿用现有依赖，未执行 Git 写操作。

## 实施结果

### SDK-001 权限回调和 stdout 故障处理

- 使用 `FutureExt::catch_unwind` 捕获 `PermissionHandler::decide` 构造 future 时及轮询期间的 panic。对应请求收到 `ControlResponse::Error`，同一查询及后续查询可以继续。权限取消和迟到响应抑制仍走原有处理路径。
- 子进程监督任务同时等待 stdout 任务和子进程退出。stdout I/O 失败、读取任务异常或完整 JSONL 帧损坏时，立即唤醒等待中的查询和控制请求并触发进程回收。收到 EOF 但进程继续存活时，最多等 250 毫秒确认退出，再报告协议错误并回收进程。子进程异常退出截断最后一帧时保留可用的退出状态和 stderr 诊断。
- 回归覆盖同步与异步回调 panic、注入 stdout I/O 错误、完整帧损坏，以及 stdout 已关闭但仍等待 stdin 的子进程。用例验证查询与控制等待能结束，并检查子进程已回收。

### SDK-002 关闭与 ADR-018

- 关闭要求收到与本次 `end_session` 请求 ID 对应的成功确认。无读错误且通过正常退出路径回收时，退出码 0 返回成功，退出码 1 还要求最后交付给查询的 `ResultObject.is_error()` 为 `true`。错误退出会保留退出码及 stderr。进程监督同时记录终止升级，防止 Windows 强制终止产生的退出码 1 被当成正常失败轮次。
- 回归覆盖普通关闭、失败轮次、中断、在途中关闭、确认缺失或不匹配、最近一轮状态更新，以及读取失败、信号和强制终止。用本次构建的 SDK 驱动现有 Linux `kiana` 二进制，空闲关闭退出 0，预算耗尽、在途关闭和中断轮次退出 1 后，四条路径的 `close()` 均返回 `Ok(())`。

### SDK-004 网关、Mesh 与 Step-Up

- 主站、备用站及构造请求头均校验基址。基址使用 HTTPS，明文 HTTP 只接受显式的 `localhost`、`127.0.0.1` 和 `[::1]`。拒绝用户信息、含糊的主机写法和非法端口。DNS 主机使用 ASCII 标签，国际化域名可传 Punycode。请求头 `to_json()` 仅输出非敏感元数据。传输显式读取 `as_pairs()` 时才取得 Bearer 值。
- Windows 本地路径在解析前和使用解析结果时校验，拒绝 UNC、VerbatimUNC、非本地设备前缀，以及带尾部点或空格的组件，覆盖会被路径迭代器归一化的单点组件。
- `MeshFrame` 和 `E2eeEnvelope` 的线协议入口为 `from_json()` 和 `to_json()`。入站在解析前按原始 UTF-8 字节检查 64 KiB 上限，出站校验编码长度。E2EE 信封校验 Base64 编码、32 字节临时公钥、12 字节 nonce、至少 16 字节的密文，以及密文上限和序号。原始 JSON 字节数由这两个线协议入口校验。
- Step-Up 对设备、操作摘要和 nonce 执行不按内容提前退出的比较。挑战字段长度随挑战公开。字段不匹配统一返回 `Mismatch`，第 5 次失败将挑战永久锁定为 `AttemptsExhausted`。成功消费及超时仍为终态。

### SDK-005 强类型选项和事件

- `KianaOptions` 增加继续、指定会话恢复、分叉、内存会话及临时会话模式，以及会话 ID 与目录、四种预算、沙箱、权限规则、工具过滤、系统提示、推理档位和离线选项。新增字段默认沿用现有 CLI 配置。`KianaClient::resume()` 使用无交互的 `--session`，`KianaClient::fork()` 使用 `--fork`。已有 `Default` 或结构体更新写法继续适用，逐一列出旧字段的 Rust 结构体字面量需补 `..KianaOptions::default()`。
- 保留原有 `ProtocolEvent` 和 `Query::next_event()`。新接口 `Query::next_typed_event()` 及 `TypedProtocolEvent` 复用 `kiana_headless_protocol::event::StreamEvent`。未来未知事件保留原始 JSON。已知事件的载荷不合规时，本次类型化读取给出协议错误，仍可继续读取后续帧。

## 验收环境与退出码

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-sdk -- --check` | 0 | 通过，无输出 |
| `cargo check -p kiana-sdk --all-targets` | 0 | 通过 |
| `cargo check -p kiana-sdk --target x86_64-pc-windows-msvc` | 0 | 通过 |
| `cargo clippy -p kiana-sdk --all-targets --no-deps -- -D warnings` | 0 | 通过 |
| `cargo nextest run -p kiana-sdk --test-threads 4` | 0 | 44 项通过，0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 serde 通过，其他 crate 共 7 项超限 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 通过，7 个 crate 均为 0 blockers |

实施前同一条全仓架构命令扫描 1,883 个文件，返回 0。最终扫描 1,896 个文件，超限均位于 `kiana-ai` 和 `kiana-mcp`。复用同一检查器和 `.config/arch-ratchet.json` 单独扫描 SDK 的 16 个 Rust 文件，ratchet 和 serde 均通过。SDK 中最长生产文件为 512 行，最长生产函数为 65 行，低于任务的 600 行和 120 行上限。

## 验收原始输出

### `cargo fmt -p kiana-sdk -- --check`

标准输出和标准错误均为空。

### `cargo check -p kiana-sdk --all-targets`

```text
    Checking kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.59s
```

### `cargo check -p kiana-sdk --target x86_64-pc-windows-msvc`

```text
    Checking kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.44s
```

### `cargo clippy -p kiana-sdk --all-targets --no-deps -- -D warnings`

```text
    Checking kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.92s
```

### `cargo nextest run -p kiana-sdk --test-threads 4`

<details>
<summary>44 项测试的完整输出</summary>

```text
   Compiling kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `test` profile [unoptimized] target(s) in 3.44s
────────────
 Nextest run ID e1b711b4-d4c8-4c78-9884-2b7260aeec59 with nextest profile: default
    Starting 44 tests across 4 binaries
        PASS [   0.010s] ( 1/44) kiana-sdk options::tests::default_does_not_override_cli_settings
        PASS [   0.010s] ( 2/44) kiana-sdk process::supervisor::tests::escalated_shutdown_cannot_accept_a_normally_encoded_exit_code
        PASS [   0.009s] ( 3/44) kiana-sdk options::tests::session_modes_use_headless_cli_arguments
        PASS [   0.012s] ( 4/44) kiana-sdk options::tests::common_options_are_forwarded_as_argv
        PASS [   0.013s] ( 5/44) kiana-sdk query::tests::known_stream_event_fields_are_typed_and_validated
        PASS [   0.015s] ( 6/44) kiana-sdk process::tests::stdout_io_error_notifies_query_and_control_and_triggers_reaping
        PASS [   0.014s] ( 7/44) kiana-sdk::client sdk_child_killed
        PASS [   0.019s] ( 8/44) kiana-sdk::client dropped_query_does_not_consume_the_next_turn
        PASS [   0.017s] ( 9/44) kiana-sdk::client sdk_permission_cancel
        PASS [   0.021s] (10/44) kiana-sdk::client sdk_permission_callback
        PASS [   0.017s] (11/44) kiana-sdk::client sdk_query_events_errors
        PASS [   0.014s] (12/44) kiana-sdk::client sdk_structured_multi_turn
        PASS [   0.014s] (13/44) kiana-sdk::client stderr_tail_preserves_the_end_and_reports_truncation
        PASS [   0.016s] (14/44) kiana-sdk::client sdk_reads_typed_events_and_preserves_future_events
        PASS [   0.009s] (15/44) kiana-sdk::cloud_mesh_contracts cloud_upload_requires_local_opt_in_and_the_exact_project_scope
        PASS [   0.008s] (16/44) kiana-sdk::cloud_mesh_contracts device_record_requires_current_enrollment_and_well_formed_key
        PASS [   0.010s] (17/44) kiana-sdk::cloud_mesh_contracts e2ee_accepts_only_advancing_authenticated_sequences
        PASS [   0.012s] (18/44) kiana-sdk::cloud_mesh_contracts e2ee_json_fixes_algorithm_and_rejects_nonportable_sequence
        PASS [   0.011s] (19/44) kiana-sdk::cloud_mesh_contracts gateway_allows_plain_http_only_for_explicit_development_loopbacks
        PASS [   0.012s] (20/44) kiana-sdk::cloud_mesh_contracts gateway_cooldown_does_not_reopen_early_at_the_clock_limit
        PASS [   0.012s] (21/44) kiana-sdk::cloud_mesh_contracts gateway_fails_over_in_order_and_reopens_at_exact_deadline
        PASS [   0.032s] (22/44) kiana-sdk::cloud_mesh_contracts e2ee_rejects_invalid_base64_and_enforces_decoded_field_lengths
        PASS [   0.011s] (23/44) kiana-sdk::cloud_mesh_contracts gateway_rejects_duplicate_endpoints_and_unsafe_request_values
        PASS [   0.012s] (24/44) kiana-sdk::cloud_mesh_contracts gateway_headers_payload_and_quota_use_canonical_json
        PASS [   0.010s] (25/44) kiana-sdk::cloud_mesh_contracts guest_blocks_persistence_and_requires_cleanup_at_expiry_or_exit
        PASS [   0.011s] (26/44) kiana-sdk::cloud_mesh_contracts mesh_clips_permissions_paths_and_tools_to_receiving_device_policy
        PASS [   0.011s] (27/44) kiana-sdk::cloud_mesh_contracts mesh_drops_path_permissions_when_no_safe_match_exists
        PASS [   0.009s] (28/44) kiana-sdk::cloud_mesh_contracts step_up_expiration_is_terminal_after_the_deadline
        PASS [   0.016s] (29/44) kiana-sdk::cloud_mesh_contracts mesh_frame_cap_counts_original_and_serialized_utf8_bytes
        PASS [   0.013s] (30/44) kiana-sdk::cloud_mesh_contracts mesh_frames_encode_all_eight_variants_and_round_trip
        PASS [   0.009s] (31/44) kiana-sdk::cloud_mesh_contracts step_up_is_bound_to_device_action_and_nonce_and_consumed_once
        PASS [   0.010s] (32/44) kiana-sdk::cloud_mesh_contracts sync_cas_reports_conflicts_and_keeps_tombstone_revision
        PASS [   0.012s] (33/44) kiana-sdk::cloud_mesh_contracts step_up_locks_on_the_last_failed_attempt
        PASS [   0.009s] (34/44) kiana-sdk::cloud_mesh_contracts sync_encoding_preserves_js_order_precision_and_live_nulls
        PASS [   0.010s] (35/44) kiana-sdk::cloud_mesh_contracts sync_merge_and_encoding_reject_malformed_envelopes
        PASS [   0.019s] (36/44) kiana-sdk::lifecycle acknowledged_exit_one_accepts_failed_interrupted_and_inflight_turns
        PASS [   0.016s] (37/44) kiana-sdk::lifecycle exit_one_requires_a_matching_ack_and_the_latest_delivered_result_to_be_failed
        PASS [   0.018s] (38/44) kiana-sdk::lifecycle exit_zero_requires_end_session_success
        PASS [   0.026s] (39/44) kiana-sdk::lifecycle invalid_stdout_frame_fails_pending_query_and_control
        PASS [   0.017s] (40/44) kiana-sdk::lifecycle matching_ack_does_not_mask_signal_or_stdout_error
        PASS [   0.015s] (41/44) kiana-sdk::lifecycle permission_panics_reject_the_request_and_keep_the_query_alive
        PASS [   0.274s] (42/44) kiana-sdk::lifecycle closed_stdout_reaps_a_child_still_waiting_on_stdin
        PASS [   5.014s] (43/44) kiana-sdk::lifecycle exit_one_after_sigterm_escalation_is_not_graceful
        PASS [   7.028s] (44/44) kiana-sdk::client sdk_interrupt_close
────────────
     Summary [   7.053s] 44 tests run: 44 passed, 0 skipped
```

</details>

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

```text
[FAIL] ratchet (scanned_files=1896, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-ai/src/api/openai_codex_responses.rs: inline_test_lines 2251 exceeds limit 2246
  crates/kiana-ai/src/http/reqwest_client.rs: prod_lines 1103 exceeds limit 1075
  crates/kiana-ai/src/model_catalog.rs: prod_lines 10263 exceeds limit 10255
  crates/kiana-ai/src/request_policy/cache.rs: inline_test_lines 229 exceeds limit 228
  crates/kiana-mcp/src/oauth/discovery.rs: prod_lines 1143 exceeds limit 1106
  crates/kiana-mcp/src/oauth/discovery.rs: max_fn_lines 101 exceeds limit 99
  crates/kiana-mcp/src/oauth/flow/orchestration.rs: prod_lines 451 exceeds limit 446
[PASS] serde (scanned_files=1896)
Architecture checks: FAIL (1/2)
```

### `python3 scripts/check_wasm_portability.py --strict-all`

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

## 补充验证

### Windows 全目标交叉编译

`cargo check -p kiana-sdk --target x86_64-pc-windows-msvc --all-targets` 返回 0，覆盖 Windows 专用路径用例编译。运行时测试在 Linux 上执行。

```text
    Checking kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.83s
```

### SDK 专项架构检查

```text
SDK ratchet: PASS (16 files)
SDK serde: PASS (16 files)
crates/kiana-sdk/src/client.rs 111 production lines, 18 longest function lines
crates/kiana-sdk/src/error.rs 48 production lines, 20 longest function lines
crates/kiana-sdk/src/gateway.rs 305 production lines, 29 longest function lines
crates/kiana-sdk/src/identity.rs 354 production lines, 36 longest function lines
crates/kiana-sdk/src/lib.rs 44 production lines, 0 longest function lines
crates/kiana-sdk/src/mesh.rs 474 production lines, 58 longest function lines
crates/kiana-sdk/src/options.rs 267 production lines, 57 longest function lines
crates/kiana-sdk/src/permission.rs 134 production lines, 26 longest function lines
crates/kiana-sdk/src/process/supervisor.rs 175 production lines, 40 longest function lines
crates/kiana-sdk/src/process/tests.rs 0 production lines, 0 longest function lines
crates/kiana-sdk/src/process.rs 512 production lines, 65 longest function lines
crates/kiana-sdk/src/query.rs 96 production lines, 11 longest function lines
crates/kiana-sdk/src/sync.rs 213 production lines, 20 longest function lines
```

### 现有 Linux CLI 二进制联调

通过隔离的临时配置和有限的轮次预算运行 `/data/cargo-target/debug/kiana`。该二进制的构建产物时间为 2026-12-02 19:48 CST。前四行记录直接发送 JSONL 后的结果、确认与退出码，后四行记录本次构建的 SDK 通过公开接口驱动同一 CLI 的结果。命令返回 0。

```text
   Compiling kiana-sdk v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sdk)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.98s
idle: exit=0, result=None, ack=smoke_close/success
failed turn: exit=1, result=(True, 'error_budget', 'timeCapped'), ack=smoke_close/success
in-flight close: exit=1, result=(True, 'error_during_execution', 'aborted'), ack=smoke_close/success
interrupted turn: exit=1, result=(True, 'error_during_execution', 'aborted'), ack=smoke_close/success
SDK idle: close=Ok(())
SDK failed turn: close=Ok(()), is_error=true, stop_reason=timeCapped
SDK in-flight close: close=Ok(()), is_error=true, stop_reason=aborted
SDK interrupted turn: close=Ok(()), is_error=true, stop_reason=aborted
```

### 根文件 SHA-256 校验

```text
d302d8c8f1bf5ae1d76d4fcab4e4259ee46de3b71fb6b196f2917cfa27447afe  Cargo.toml
e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21  Cargo.lock
```
