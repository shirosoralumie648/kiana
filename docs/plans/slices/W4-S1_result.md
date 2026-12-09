# W4-S1 结果报告

## 结论

规定的七项命令均已逐条执行。格式检查、全目标编译检查和严格 Clippy 通过。规定的 Nextest 运行了 50 项，49 项通过，其中包括全部 6 项新增集成测试和原有 FIFO 淘汰测试。既有 OTLP 单测在创建 IPv4 TCP socket 时收到沙箱返回的 `PermissionDenied`，Nextest 退出码为 `100`。补充运行仅排除该测试，其余 49 项全部通过。[失败位置](../../../crates/kiana-telemetry/src/otel/exporter.rs#L1080)

规定的文本扫描命中了 `json.rs` 第 13 行的既有文档注释。仓库架构守卫的词法检查确认 `kiana-telemetry` 生产代码中此类序列化调用为 0。[既有注释](../../../crates/kiana-telemetry/src/json.rs#L13)

## 交付内容

- 统一内存身份注册表相关注释，明确最多保留 4096 条 carrier，超出时按 FIFO 淘汰最早登记的条目。原工作树内的 `IndexMap` 实现、淘汰逻辑和回归测试均已保留。[模块注释](../../../crates/kiana-telemetry/src/memory.rs#L77) · [crate 说明](../../../crates/kiana-telemetry/src/lib.rs#L75)
- 公开 `privacy_pipelines`，默认档位为 `Essential`。临时访客的全部记录按 `Off` 处理，直接返回 `None`。汇总事件名采用固定的管道名，白名单保留符合类型约束的错误码、版本、平台和非负整数 token 计数。用量计费在各开启档位均使用汇总，聚合由调用方完成。[导出入口](../../../crates/kiana-telemetry/src/privacy_pipelines.rs#L81)
- 明细出口递归检查事件名、属性键和值，包括嵌套对象、数组和敏感请求头。Bearer、API key 等凭据替换为 `[REDACTED]`，本机绝对路径替换为 `<local-path>`。嵌套深度达到 8 的容器替换为 `null`，与 Worker 的深度上限一致。输出采用云端事件字段名，JSON 使用 `kiana_json::js_object::stringify`。[脱敏模块](../../../crates/kiana-telemetry/src/privacy_pipelines.rs) · [集成测试](../../../crates/kiana-telemetry/tests/privacy_pipelines.rs)
- 新生产文件共 311 行，最长函数 46 行。零新增 Cargo 依赖，使用工作树已有的 `regex` 和 `kiana-json`。WASM 默认静态门禁通过。改动限于任务书列出的 5 个文件，改动前后核对了 Cargo 清单、锁文件和受保护的既有遥测改动。Git 只执行了只读操作。

| 隐私档位 | 产品指标 | 崩溃诊断 | 用量计费 | 代理审计 |
| --- | --- | --- | --- | --- |
| `Off` | 关闭 | 关闭 | 关闭 | 关闭 |
| `Essential`（默认） | 关闭 | 脱敏汇总 | 脱敏汇总 | 关闭 |
| `Diagnostics` | 脱敏明细 | 脱敏明细 | 脱敏汇总 | 关闭 |
| `Full` | 脱敏明细 | 脱敏明细 | 脱敏汇总 | 脱敏明细 |

## 规定验收命令及原始输出

以下为交付版本的命令输出，按任务书顺序记录。Cargo 命令继承任务要求的环境变量，Git 状态查询另外设置了 `GIT_OPTIONAL_LOCKS=0`。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-telemetry/src/privacy_pipelines.rs`

退出码 `0`。

```text
311 crates/kiana-telemetry/src/privacy_pipelines.rs
```

### 2. `rg -n "serde_json::to_string" crates/kiana-telemetry/src/ || echo "CLEAN: zero hits"`

退出码 `0`。

```text
crates/kiana-telemetry/src/json.rs:13://! 快照只用于测试/黄金文件断言。直接对 `Recorded*` / `Stored*` 调用 `serde_json::to_string`
```

### 3. `cargo fmt --check -p kiana-telemetry`

退出码 `0`。 原始输出为空。

```text
```

### 4. `cargo check -p kiana-telemetry --all-targets`

退出码 `0`。

```text
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.58s
```

### 5. `cargo clippy -p kiana-telemetry --no-deps -- -D warnings || cargo clippy -p kiana-telemetry --no-deps`

退出码 `0`。 严格检查通过，未触发备用命令。

```text
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.98s
```

### 6. `cargo nextest run -p kiana-telemetry --test privacy_pipelines --lib --test-threads 4`

退出码 `100`。

```text
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Finished `test` profile [unoptimized] target(s) in 2.59s
────────────
 Nextest run ID dd60837a-65cc-46a1-b12c-7df33a3ba45b with nextest profile: default
    Starting 50 tests across 2 binaries
        PASS [   0.009s] ( 1/50) kiana-telemetry capture::tests::only_true_enables_capture
        PASS [   0.010s] ( 2/50) kiana-telemetry capture::tests::disabled_never_returns_content
        PASS [   0.017s] ( 3/50) kiana-telemetry capture::tests::enabled_capture_scrubs_token_values_and_secret_headers
        PASS [   0.011s] ( 4/50) kiana-telemetry jsjson::tests::nested_array_join_matches_javascript
        PASS [   0.023s] ( 5/50) kiana-telemetry jsjson::tests::differential_against_json_parse
        PASS [   0.028s] ( 6/50) kiana-telemetry jsjson::tests::differential_fuzz_against_json_parse
        PASS [   0.012s] ( 7/50) kiana-telemetry jsjson::tests::parses_like_json_parse
        PASS [   0.013s] ( 8/50) kiana-telemetry jsjson::tests::string_conversion_matches_javascript
        PASS [   0.011s] ( 9/50) kiana-telemetry jsval::tests::integer_keys_move_to_the_front_and_keep_ascending_order
        PASS [   0.013s] (10/50) kiana-telemetry jsval::tests::js_number_from_str_matches_number_constructor
        PASS [   0.013s] (11/50) kiana-telemetry jsval::tests::long_hex_literal_matches_v8_bits
        PASS [   0.014s] (12/50) kiana-telemetry jsval::tests::radix_edge_lengths
        PASS [   0.018s] (13/50) kiana-telemetry jsval::tests::radix_literals_are_correctly_rounded_like_v8
        PASS [   0.010s] (14/50) kiana-telemetry names::tests::metric_names_are_unique_and_namespaced
        PASS [   0.013s] (15/50) kiana-telemetry names::tests::tool_names_are_reduced_to_low_cardinality_kinds
        PASS [   0.012s] (16/50) kiana-telemetry otel::convert::tests::attribute_arrays_keep_their_shape
        PASS [   0.011s] (17/50) kiana-telemetry otel::convert::tests::ids_are_deterministic_and_non_zero
        PASS [   0.014s] (18/50) kiana-telemetry otel::convert::tests::maps_metrics_by_kind
        PASS [   0.044s] (19/50) kiana-telemetry memory::context_registry_evicts_oldest_carriers
        PASS [   0.015s] (20/50) kiana-telemetry otel::convert::tests::maps_parent_and_child_spans_into_one_trace
        PASS [   0.012s] (21/50) kiana-telemetry otel::exporter::tests::debug_omits_endpoint_and_headers
        PASS [   0.018s] (22/50) kiana-telemetry otel::exporter::tests::configured_ca_must_be_loadable
        PASS [   0.011s] (23/50) kiana-telemetry otel::exporter::tests::grpc_urls_use_the_collector_service_paths
        PASS [   0.015s] (24/50) kiana-telemetry otel::exporter::tests::grpc_status_is_read_from_trailers
        PASS [   0.011s] (25/50) kiana-telemetry otel::exporter::tests::protocol_parsing_is_forgiving_and_defaults_to_protobuf
        PASS [   0.016s] (26/50) kiana-telemetry otel::exporter::tests::signal_urls_follow_the_otel_http_convention
        PASS [   0.041s] (27/50) kiana-telemetry otel::exporter::tests::enqueue_and_flush_keep_counts
        PASS [   0.011s] (28/50) kiana-telemetry otel::proto::tests::grpc_frame_has_the_five_byte_prefix
        FAIL [   0.016s] (29/50) kiana-telemetry otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking
  stdout ───

    running 1 test
    test otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking ... FAILED

    failures:

    failures:
        otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 43 filtered out; finished in 0.00s

  stderr ───

    thread 'otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking' (937) panicked at crates/kiana-telemetry/src/otel/exporter.rs:1080:54:
    called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.012s] (30/50) kiana-telemetry otel::proto::tests::metrics_and_logs_encode_non_empty_payloads
        PASS [   0.011s] (31/50) kiana-telemetry otel::proto::tests::varints_follow_the_protobuf_encoding
        PASS [   0.012s] (32/50) kiana-telemetry otel::proto::tests::trace_request_encodes_nested_spans_and_attributes
        PASS [   0.012s] (33/50) kiana-telemetry otel::types::tests::any_value_uses_the_proto_json_camel_case_shape
        PASS [   0.181s] (34/50) kiana-telemetry jsjson::tests::deep_nesting_parses_without_recursion
        PASS [   0.012s] (35/50) kiana-telemetry otel::types::tests::enums_serialize_to_otlp_constants
        PASS [   0.012s] (36/50) kiana-telemetry otel::types::tests::optional_fields_are_omitted_not_null
        PASS [   0.015s] (37/50) kiana-telemetry w3c::tests::child_shares_the_trace_id_and_gets_a_new_span_id
        PASS [   0.010s] (38/50) kiana-telemetry w3c::tests::parses_and_formats_the_w3c_sample
        PASS [   0.011s] (39/50) kiana-telemetry w3c::tests::injects_and_extracts_lowercase_keys_only
        PASS [   0.011s] (40/50) kiana-telemetry w3c::tests::env_pairs_follow_the_uppercase_otel_names
        PASS [   0.010s] (41/50) kiana-telemetry w3c::tests::rejects_missing_or_invalid_traceparent
        PASS [   0.012s] (42/50) kiana-telemetry w3c::tests::random_ids_are_non_zero_and_hex_shaped
        PASS [   0.010s] (43/50) kiana-telemetry w3c::tests::rejects_invalid_traceparents
        PASS [   0.010s] (44/50) kiana-telemetry w3c::tests::tracestate_validation_is_conservative
        PASS [   0.012s] (45/50) kiana-telemetry::privacy_pipelines ephemeral_guest_uses_off_semantics_at_every_tier
        PASS [   0.027s] (46/50) kiana-telemetry::privacy_pipelines enabled_billing_stays_aggregated_and_summary_labels_are_scrubbed
        PASS [   0.030s] (47/50) kiana-telemetry::privacy_pipelines default_essential_exports_only_typed_summary_fields
        PASS [   0.029s] (48/50) kiana-telemetry::privacy_pipelines export_json_uses_javascript_key_order_number_and_string_encoding
        PASS [   0.049s] (49/50) kiana-telemetry::privacy_pipelines enabled_detail_pipelines_scrub_secrets_and_paths_recursively
        PASS [   0.027s] (50/50) kiana-telemetry::privacy_pipelines pipeline_matrix_also_controls_export_admission
────────────
     Summary [   0.259s] 50 tests run: 49 passed, 1 failed, 0 skipped
        FAIL [   0.016s] (29/50) kiana-telemetry otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking
error: test run failed
```

### 7. `git status --short -- crates/kiana-telemetry/`

退出码 `0`。

```text
 M crates/kiana-telemetry/Cargo.toml
 M crates/kiana-telemetry/src/capture.rs
 M crates/kiana-telemetry/src/lib.rs
 M crates/kiana-telemetry/src/memory.rs
 M crates/kiana-telemetry/src/otel/exporter.rs
 M crates/kiana-telemetry/tests/otlp_export.rs
?? crates/kiana-telemetry/src/privacy_pipelines.rs
?? crates/kiana-telemetry/tests/privacy_pipelines.rs
```

## 补充验证及原始输出

### 1. `python3 scripts/check_wasm_portability.py`

退出码 `0`。

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[WARN] kiana-ai (advisory, blockers=1)
  crates/kiana-ai/Cargo.toml [dependencies]: libc
[PASS] kiana-agent-core (advisory, blockers=0)
[PASS] kiana-compaction (advisory, blockers=0)
[PASS] kiana-session-core (advisory, blockers=0)
[PASS] kiana-sdk (advisory, blockers=0)
WASM portability checks: PASS (default)
```

### 2. `cargo nextest run -p kiana-telemetry --test privacy_pipelines --lib --test-threads 4 -E 'not test(=otel::exporter::tests::unreachable_exporter_returns_an_error_without_panicking)'`

退出码 `0`。

```text
    Finished `test` profile [unoptimized] target(s) in 0.35s
────────────
 Nextest run ID 8c66d8aa-89c2-40f6-bbb2-f71a682fc58c with nextest profile: default
    Starting 49 tests across 2 binaries (1 test skipped)
        PASS [   0.010s] ( 1/49) kiana-telemetry capture::tests::disabled_never_returns_content
        PASS [   0.011s] ( 2/49) kiana-telemetry capture::tests::only_true_enables_capture
        PASS [   0.016s] ( 3/49) kiana-telemetry capture::tests::enabled_capture_scrubs_token_values_and_secret_headers
        PASS [   0.013s] ( 4/49) kiana-telemetry jsjson::tests::nested_array_join_matches_javascript
        PASS [   0.021s] ( 5/49) kiana-telemetry jsjson::tests::differential_against_json_parse
        PASS [   0.024s] ( 6/49) kiana-telemetry jsjson::tests::differential_fuzz_against_json_parse
        PASS [   0.010s] ( 7/49) kiana-telemetry jsjson::tests::string_conversion_matches_javascript
        PASS [   0.011s] ( 8/49) kiana-telemetry jsjson::tests::parses_like_json_parse
        PASS [   0.012s] ( 9/49) kiana-telemetry jsval::tests::integer_keys_move_to_the_front_and_keep_ascending_order
        PASS [   0.010s] (10/49) kiana-telemetry jsval::tests::long_hex_literal_matches_v8_bits
        PASS [   0.011s] (11/49) kiana-telemetry jsval::tests::js_number_from_str_matches_number_constructor
        PASS [   0.010s] (12/49) kiana-telemetry jsval::tests::radix_edge_lengths
        PASS [   0.010s] (13/49) kiana-telemetry names::tests::metric_names_are_unique_and_namespaced
        PASS [   0.017s] (14/49) kiana-telemetry jsval::tests::radix_literals_are_correctly_rounded_like_v8
        PASS [   0.010s] (15/49) kiana-telemetry otel::convert::tests::attribute_arrays_keep_their_shape
        PASS [   0.011s] (16/49) kiana-telemetry names::tests::tool_names_are_reduced_to_low_cardinality_kinds
        PASS [   0.011s] (17/49) kiana-telemetry otel::convert::tests::ids_are_deterministic_and_non_zero
        PASS [   0.011s] (18/49) kiana-telemetry otel::convert::tests::maps_metrics_by_kind
        PASS [   0.047s] (19/49) kiana-telemetry memory::context_registry_evicts_oldest_carriers
        PASS [   0.012s] (20/49) kiana-telemetry otel::exporter::tests::configured_ca_must_be_loadable
        PASS [   0.012s] (21/49) kiana-telemetry otel::convert::tests::maps_parent_and_child_spans_into_one_trace
        PASS [   0.011s] (22/49) kiana-telemetry otel::exporter::tests::debug_omits_endpoint_and_headers
        PASS [   0.009s] (23/49) kiana-telemetry otel::exporter::tests::grpc_status_is_read_from_trailers
        PASS [   0.010s] (24/49) kiana-telemetry otel::exporter::tests::grpc_urls_use_the_collector_service_paths
        PASS [   0.009s] (25/49) kiana-telemetry otel::exporter::tests::protocol_parsing_is_forgiving_and_defaults_to_protobuf
        PASS [   0.009s] (26/49) kiana-telemetry otel::proto::tests::grpc_frame_has_the_five_byte_prefix
        PASS [   0.008s] (27/49) kiana-telemetry otel::exporter::tests::signal_urls_follow_the_otel_http_convention
        PASS [   0.030s] (28/49) kiana-telemetry otel::exporter::tests::enqueue_and_flush_keep_counts
        PASS [   0.011s] (29/49) kiana-telemetry otel::proto::tests::trace_request_encodes_nested_spans_and_attributes
        PASS [   0.009s] (30/49) kiana-telemetry otel::proto::tests::varints_follow_the_protobuf_encoding
        PASS [   0.012s] (31/49) kiana-telemetry otel::proto::tests::metrics_and_logs_encode_non_empty_payloads
        PASS [   0.010s] (32/49) kiana-telemetry otel::types::tests::enums_serialize_to_otlp_constants
        PASS [   0.011s] (33/49) kiana-telemetry otel::types::tests::any_value_uses_the_proto_json_camel_case_shape
        PASS [   0.014s] (34/49) kiana-telemetry otel::types::tests::optional_fields_are_omitted_not_null
        PASS [   0.010s] (35/49) kiana-telemetry w3c::tests::child_shares_the_trace_id_and_gets_a_new_span_id
        PASS [   0.011s] (36/49) kiana-telemetry w3c::tests::env_pairs_follow_the_uppercase_otel_names
        PASS [   0.010s] (37/49) kiana-telemetry w3c::tests::injects_and_extracts_lowercase_keys_only
        PASS [   0.010s] (38/49) kiana-telemetry w3c::tests::random_ids_are_non_zero_and_hex_shaped
        PASS [   0.011s] (39/49) kiana-telemetry w3c::tests::parses_and_formats_the_w3c_sample
        PASS [   0.010s] (40/49) kiana-telemetry w3c::tests::rejects_invalid_traceparents
        PASS [   0.010s] (41/49) kiana-telemetry w3c::tests::tracestate_validation_is_conservative
        PASS [   0.010s] (42/49) kiana-telemetry w3c::tests::rejects_missing_or_invalid_traceparent
        PASS [   0.027s] (43/49) kiana-telemetry::privacy_pipelines default_essential_exports_only_typed_summary_fields
        PASS [   0.022s] (44/49) kiana-telemetry::privacy_pipelines enabled_billing_stays_aggregated_and_summary_labels_are_scrubbed
        PASS [   0.211s] (45/49) kiana-telemetry jsjson::tests::deep_nesting_parses_without_recursion
        PASS [   0.011s] (46/49) kiana-telemetry::privacy_pipelines ephemeral_guest_uses_off_semantics_at_every_tier
        PASS [   0.039s] (47/49) kiana-telemetry::privacy_pipelines enabled_detail_pipelines_scrub_secrets_and_paths_recursively
        PASS [   0.023s] (48/49) kiana-telemetry::privacy_pipelines export_json_uses_javascript_key_order_number_and_string_encoding
        PASS [   0.021s] (49/49) kiana-telemetry::privacy_pipelines pipeline_matrix_also_controls_export_admission
────────────
     Summary [   0.233s] 49 tests run: 49 passed, 1 skipped
```

### 3. 用架构守卫核对行数、最长函数和生产代码序列化调用

退出码 `0`。

```text
{'prod_lines': 311, 'max_fn_lines': 46, 'inline_test_lines': 0}
serde serializer calls in kiana-telemetry production code: 0
```
