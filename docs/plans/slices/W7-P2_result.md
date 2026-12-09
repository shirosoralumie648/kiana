# W7-P2 结果报告

已完成 `kiana-mcp` 协议类型的纯结构拆分。五条指定验收命令均已执行，格式、全目标编译、严格 rustdoc 和架构检查通过。整库单元测试为 222 项通过、15 项失败，失败来自沙箱对本机 TCP 监听的限制。迁出的 6 项协议单元测试全部通过，补充的 24 项集成测试全部通过。

## 变更与兼容性

- 删除 2,992 行的 `crates/kiana-mcp/src/protocol_types.rs`，改由 [protocol_types/mod.rs](../../../crates/kiana-mcp/src/protocol_types/mod.rs) 作为入口。8 个私有子模块按职责持有类型、实现与转换逻辑。
- 对照拆分前源码逐名核验了 60 个顶层公开符号。原公开签名、字段与 serde 属性、已知键表、宽松反序列化宏的类型覆盖均保留，`kiana_mcp::protocol_types::*`、crate 根以及 `protocol::content` / `protocol::types` 的原有导入路径继续可用。跨子模块所需的内部辅助项使用 `pub(super)`。
- 原 `#[cfg(test)]` 入口改为文件模块，6 项测试的名称、测试体和断言完整保留。源码写入范围限于 `protocol_types` 拆分路径，报告单独写入本文件。依赖清单及锁文件校验值一致。拆分目录中的四类禁用 `serde_json` 调用均为 0，执行的 Git 命令均为只读操作。
- 在 `PromptRole::from_str` 上添加单项 `clippy::should_implement_trait` 豁免，保留既有公开返回类型 `Option<Self>`。

## 架构指标

文件行数采用物理行数，函数长度使用仓库架构检查器的签名起始行至闭合花括号口径。最大生产文件 514 行，最长生产函数 47 行。

| 文件 | 职责 | 文件行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块文档与公开导出入口 | 135 | 0 |
| `session_messages.rs` | 协议版本、握手、能力与会话通知 | 472 | 36 |
| `tools.rs` | 工具定义、分页与调用结果 | 300 | 47 |
| `prompts.rs` | 提示模板、参数、角色、消息与结果 | 280 | 40 |
| `resources.rs` | 资源描述、模板、分页与读取内容 | 433 | 42 |
| `content.rs` | 内容载荷、注解与内容块分派 | 514 | 37 |
| `llm.rs` | MCP 内容到模型内容的转换 | 426 | 42 |
| `lenient.rs` | 宽松反序列化字段规则、已知键和共享宏 | 259 | 14 |
| `json_serde.rs` | JS 数字的 serde 桥与 JSON 对象别名 | 74 | 14 |
| `tests.rs` | 从原内联模块迁出的 6 项测试 | 195 | 豁免 |

## 指定验收记录

所有命令使用任务要求的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `cargo fmt -p kiana-mcp -- --check`

退出码 `0`。无标准输出或标准错误。

### 2. `cargo check -p kiana-mcp --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 13s
```

### 3. `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-mcp --no-deps`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 22.97s
   Generated /data/cargo-target/doc/kiana_mcp/index.html
```

### 4. `cargo nextest run -p kiana-mcp --lib --test-threads 4`

退出码 `100`。

```text
Summary [   1.098s] 237 tests run: 222 passed, 15 failed, 0 skipped
```

15 项失败均来自 `oauth::callback::tests`。其中 14 项报告 `listen EACCES: permission denied 127.0.0.1:0`，1 项创建预占端口的监听器时报告 `PermissionDenied`。另用 Python 标准库的 TCP 监听探针分别检查 `127.0.0.1` 和 `::1`，两个地址都得到 `PermissionError (errno=1): Operation not permitted`。当前沙箱下的整库 nextest 验收未通过。

<details>
<summary>展开完整 nextest 输出</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 1m 46s
────────────
 Nextest run ID 05595ba6-459e-4fbf-97f5-775fc95d4236 with nextest profile: default
    Starting 237 tests across 1 binary
        PASS [   0.013s] (  1/237) kiana-mcp auth_provider::tests::content_type_is_split_and_lowercased
        PASS [   0.014s] (  2/237) kiana-mcp auth_provider::tests::form_encoding_matches_url_search_params
        PASS [   0.016s] (  3/237) kiana-mcp auth_provider::tests::headers_iterate_sorted_by_lowercase_name
        PASS [   0.017s] (  4/237) kiana-mcp auth_provider::tests::fetch_response_reads_text_and_json
        PASS [   0.010s] (  5/237) kiana-mcp auth_provider::tests::js_headers_from_pairs_appends_case_insensitive_duplicates
        PASS [   0.012s] (  6/237) kiana-mcp auth_provider::tests::js_headers_match_whatwg_bytestring_and_error_messages
        PASS [   0.015s] (  7/237) kiana-mcp auth_provider::tests::js_headers_append_joins_with_comma_space
        PASS [   0.014s] (  8/237) kiana-mcp auth_provider::tests::js_headers_reject_invalid_names_and_values
        PASS [   0.010s] (  9/237) kiana-mcp auth_provider::tests::js_headers_set_is_case_insensitive_and_keeps_position
        PASS [   0.013s] ( 10/237) kiana-mcp auth_provider::tests::js_headers_trim_only_outer_whitespace
        PASS [   0.012s] ( 11/237) kiana-mcp auth_provider::tests::redirect_validation_rechecks_scheme_and_downgrade
        PASS [   0.016s] ( 12/237) kiana-mcp auth_provider::tests::loopback_hosts_are_recognised
        PASS [   0.012s] ( 13/237) kiana-mcp auth_provider::tests::response_header_bytes_decode_as_latin1
        PASS [   0.017s] ( 14/237) kiana-mcp auth_provider::tests::transport_error_names_match_typescript
        PASS [   0.018s] ( 15/237) kiana-mcp auth_provider::tests::restricted_addresses_apply_to_redirects_and_dns_results
        PASS [   0.013s] ( 16/237) kiana-mcp client::tests::call_tool_content_null_is_invalid_but_missing_is_empty
        PASS [   0.016s] ( 17/237) kiana-mcp client::tests::abort_reason_matches_the_typescript_table
        PASS [   0.011s] ( 18/237) kiana-mcp client::tests::list_page_treats_null_and_empty_cursor_as_the_end
        PASS [   0.011s] ( 19/237) kiana-mcp client::tests::initialize_result_validation_is_verbatim
        PASS [   0.011s] ( 20/237) kiana-mcp client::tests::fractional_timeouts_are_truncated_like_node
        PASS [   0.015s] ( 21/237) kiana-mcp client::tests::list_page_validation_errors_are_verbatim
        PASS [   0.012s] ( 22/237) kiana-mcp client::tests::oversized_timeouts_are_clamped_to_one_millisecond
        PASS [   0.012s] ( 23/237) kiana-mcp client::tests::read_resource_validation_errors_are_verbatim
        PASS [   0.013s] ( 24/237) kiana-mcp client::tests::progress_message_merges_meta_and_token
        PASS [   0.019s] ( 25/237) kiana-mcp client::tests::request_messages_keep_typescript_key_order
        PASS [   0.012s] ( 26/237) kiana-mcp client::tests::resource_name_falls_back_to_the_uri
        PASS [   0.018s] ( 27/237) kiana-mcp client::tests::request_options_builders_are_chainable
        PASS [   0.011s] ( 28/237) kiana-mcp client::tests::timeouts_without_a_timer
        PASS [   0.022s] ( 29/237) kiana-mcp client::tests::timeout_error_message_is_verbatim
        PASS [   0.013s] ( 30/237) kiana-mcp jsonrpc::classification_tests::client_order_is_response_first
        PASS [   0.017s] ( 31/237) kiana-mcp jsonrpc::classification_tests::id_must_be_finite_for_requests_and_responses
        PASS [   0.014s] ( 32/237) kiana-mcp jsonrpc::classification_tests::raw_parse_preserves_unknown_keys_and_key_order
        PASS [   0.015s] ( 33/237) kiana-mcp jsonrpc::classification_tests::response_ids_serialize_as_js_numbers
        PASS [   0.018s] ( 34/237) kiana-mcp jsonrpc::classification_tests::result_and_error_together_is_no_response
        PASS [   0.011s] ( 35/237) kiana-mcp jsonrpc::deserialize_tests::derived_path_rejects_result_and_error_together
        PASS [   0.014s] ( 36/237) kiana-mcp jsonrpc::classification_tests::string_ids_round_trip
        PASS [   0.011s] ( 37/237) kiana-mcp jsonrpc::deserialize_tests::explicit_null_params_are_preserved
        PASS [   0.019s] ( 38/237) kiana-mcp jsonrpc::deserialize_tests::deserialize_uses_the_documented_classification_order
        PASS [   0.014s] ( 39/237) kiana-mcp jsonrpc::same_value_zero_tests::ids_work_as_hash_map_keys
        PASS [   0.015s] ( 40/237) kiana-mcp jsonrpc::same_value_zero_tests::nan_equals_nan
        PASS [   0.010s] ( 41/237) kiana-mcp jsonrpc::same_value_zero_tests::negative_zero_equals_positive_zero_and_hashes_equal
        PASS [   0.011s] ( 42/237) kiana-mcp jsonrpc::tests::classifies_messages_like_typescript
        PASS [   0.017s] ( 43/237) kiana-mcp jsonrpc::same_value_zero_tests::number_one_differs_from_string_one
        PASS [   0.015s] ( 44/237) kiana-mcp jsonrpc::tests::invalid_message_throws_invalid_request
        PASS [   0.022s] ( 45/237) kiana-mcp jsonrpc::tests::abort_error_name_is_plain_abort
        PASS [   0.012s] ( 46/237) kiana-mcp jsonrpc::to_error_tests::error_constructors_keep_typescript_messages
        PASS [   0.018s] ( 47/237) kiana-mcp jsonrpc::to_error_tests::string_of_values_matches_ecmascript
        PASS [   0.014s] ( 48/237) kiana-mcp jsonrpc::to_error_tests::to_error_wraps_the_message_as_a_plain_error
        FAIL [   0.012s] ( 49/237) kiana-mcp oauth::callback::tests::a_duplicate_state_is_rejected_synchronously
  stdout ───

    running 1 test
    test oauth::callback::tests::a_duplicate_state_is_rejected_synchronously ... FAILED

    failures:

    failures:
        oauth::callback::tests::a_duplicate_state_is_rejected_synchronously

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::a_duplicate_state_is_rejected_synchronously' (580) panicked at crates/kiana-mcp/src/oauth/callback.rs:1238:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.012s] ( 50/237) kiana-mcp oauth::callback::tests::bind_failure_matches_the_node_messages
        PASS [   0.014s] ( 51/237) kiana-mcp oauth::callback::tests::callback_addresses_must_be_loopback
        FAIL [   0.017s] ( 52/237) kiana-mcp oauth::callback::tests::binding_an_occupied_port_reports_the_node_error
  stdout ───

    running 1 test
    test oauth::callback::tests::binding_an_occupied_port_reports_the_node_error ... FAILED

    failures:

    failures:
        oauth::callback::tests::binding_an_occupied_port_reports_the_node_error

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::binding_an_occupied_port_reports_the_node_error' (586) panicked at crates/kiana-mcp/src/oauth/callback.rs:1279:69:
    blocker: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] ( 53/237) kiana-mcp oauth::callback::tests::close_rejects_pending_callbacks
  stdout ───

    running 1 test
    test oauth::callback::tests::close_rejects_pending_callbacks ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_rejects_pending_callbacks

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_rejects_pending_callbacks' (588) panicked at crates/kiana-mcp/src/oauth/callback.rs:1252:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.018s] ( 54/237) kiana-mcp oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones
  stdout ───

    running 1 test
    test oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones' (590) panicked at crates/kiana-mcp/src/oauth/callback.rs:1669:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] ( 55/237) kiana-mcp oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler
  stdout ───

    running 1 test
    test oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler ... FAILED

    failures:

    failures:
        oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler' (594) panicked at crates/kiana-mcp/src/oauth/callback.rs:1469:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.016s] ( 56/237) kiana-mcp oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line
  stdout ───

    running 1 test
    test oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line' (595) panicked at crates/kiana-mcp/src/oauth/callback.rs:1617:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.017s] ( 57/237) kiana-mcp oauth::callback::tests::head_responses_have_no_content_length
  stdout ───

    running 1 test
    test oauth::callback::tests::head_responses_have_no_content_length ... FAILED

    failures:

    failures:
        oauth::callback::tests::head_responses_have_no_content_length

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::head_responses_have_no_content_length' (598) panicked at crates/kiana-mcp/src/oauth/callback.rs:1353:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.015s] ( 58/237) kiana-mcp oauth::callback::tests::node_timeout_ms_clamps_like_set_timeout
        PASS [   0.018s] ( 59/237) kiana-mcp oauth::callback::tests::plain_text_pages_match_the_browser_text
        FAIL [   0.014s] ( 60/237) kiana-mcp oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback
  stdout ───

    running 1 test
    test oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback ... FAILED

    failures:

    failures:
        oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback' (602) panicked at crates/kiana-mcp/src/oauth/callback.rs:1205:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.022s] ( 61/237) kiana-mcp oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1
  stdout ───

    running 1 test
    test oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1 ... FAILED

    failures:

    failures:
        oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1' (605) panicked at crates/kiana-mcp/src/oauth/callback.rs:1414:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.017s] ( 62/237) kiana-mcp oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon
  stdout ───

    running 1 test
    test oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon ... FAILED

    failures:

    failures:
        oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon' (604) panicked at crates/kiana-mcp/src/oauth/callback.rs:1219:10:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.014s] ( 63/237) kiana-mcp oauth::callback::tests::request_line_shapes_match_llhttp
  stdout ───

    running 1 test
    test oauth::callback::tests::request_line_shapes_match_llhttp ... FAILED

    failures:

    failures:
        oauth::callback::tests::request_line_shapes_match_llhttp

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::request_line_shapes_match_llhttp' (610) panicked at crates/kiana-mcp/src/oauth/callback.rs:1494:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] ( 64/237) kiana-mcp oauth::callback::tests::the_second_close_reports_server_not_running
  stdout ───

    running 1 test
    test oauth::callback::tests::the_second_close_reports_server_not_running ... FAILED

    failures:

    failures:
        oauth::callback::tests::the_second_close_reports_server_not_running

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::the_second_close_reports_server_not_running' (611) panicked at crates/kiana-mcp/src/oauth/callback.rs:1342:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.017s] ( 65/237) kiana-mcp oauth::callback::tests::the_timeout_rejects_the_callback
  stdout ───

    running 1 test
    test oauth::callback::tests::the_timeout_rejects_the_callback ... FAILED

    failures:

    failures:
        oauth::callback::tests::the_timeout_rejects_the_callback

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::the_timeout_rejects_the_callback' (612) panicked at crates/kiana-mcp/src/oauth/callback.rs:1266:10:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.019s] ( 66/237) kiana-mcp oauth::callback::tests::request_target_forms_match_llhttp
  stdout ───

    running 1 test
    test oauth::callback::tests::request_target_forms_match_llhttp ... FAILED

    failures:

    failures:
        oauth::callback::tests::request_target_forms_match_llhttp

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::request_target_forms_match_llhttp' (615) panicked at crates/kiana-mcp/src/oauth/callback.rs:1551:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.011s] ( 67/237) kiana-mcp oauth::discovery::js_url::tests::parse_encodes_a_caret_in_hierarchical_paths
        FAIL [   0.016s] ( 68/237) kiana-mcp oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error
  stdout ───

    running 1 test
    test oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error ... FAILED

    failures:

    failures:
        oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error' (619) panicked at crates/kiana-mcp/src/oauth/callback.rs:1437:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.017s] ( 69/237) kiana-mcp oauth::discovery::js_url::tests::parse_rejects_relative_and_malformed_inputs
        PASS [   0.024s] ( 70/237) kiana-mcp oauth::discovery::js_url::tests::parse_matches_whatwg_for_ordinary_urls
        PASS [   0.020s] ( 71/237) kiana-mcp oauth::discovery::js_url::tests::parse_relative_implements_protocol_relative_references
        PASS [   0.016s] ( 72/237) kiana-mcp oauth::discovery::tests::discovery_misses_are_4xx_and_502
        PASS [   0.018s] ( 73/237) kiana-mcp oauth::discovery::tests::discovery_urls_follow_the_well_known_rules
        PASS [   0.019s] ( 74/237) kiana-mcp oauth::discovery::tests::field_returns_none_for_empty_quoted_values
        PASS [   0.017s] ( 75/237) kiana-mcp oauth::discovery::tests::path_suffix_strips_exactly_one_trailing_slash
        PASS [   0.015s] ( 76/237) kiana-mcp oauth::discovery::tests::resource_url_from_server_url_drops_the_fragment
        PASS [   0.018s] ( 77/237) kiana-mcp oauth::discovery::tests::select_resource_compares_origin_then_path_prefix
        PASS [   0.013s] ( 78/237) kiana-mcp oauth::discovery::tests::www_authenticate_handles_null_and_empty_headers
        PASS [   0.018s] ( 79/237) kiana-mcp oauth::discovery::tests::trim_one_trailing_slash_removes_exactly_one
        PASS [   0.021s] ( 80/237) kiana-mcp oauth::discovery::tests::select_resource_does_not_match_partial_segments
        PASS [   0.015s] ( 81/237) kiana-mcp oauth::discovery::tests::www_authenticate_vectors_match_the_ts_implementation
        PASS [   0.015s] ( 82/237) kiana-mcp oauth::errors::tests::conversion_to_transport_error_keeps_names_and_messages
        PASS [   0.016s] ( 83/237) kiana-mcp oauth::errors::tests::failure_envelope_maps_names_and_instanceof_checks
        PASS [   0.014s] ( 84/237) kiana-mcp oauth::errors::tests::issuer_mismatch_formats_missing_issuers_as_none
        PASS [   0.011s] ( 85/237) kiana-mcp oauth::errors::tests::remaining_messages_are_verbatim
        PASS [   0.015s] ( 86/237) kiana-mcp oauth::errors::tests::oauth_error_falls_back_to_the_code_for_an_empty_message
        PASS [   0.013s] ( 87/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_completes_a_refresh_after_the_caller_is_dropped
        PASS [   0.012s] ( 88/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_returns_the_access_token
        PASS [   0.020s] ( 89/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_asks_for_a_step_up_when_the_server_needs_more_scope
        PASS [   0.019s] ( 90/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_does_nothing_when_another_request_already_refreshed
        PASS [   0.013s] ( 91/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_a_failing_token_store_as_no_token
        PASS [   0.013s] ( 92/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_defined_non_string_tokens_as_current
        PASS [   0.024s] ( 93/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_step_up_rejects_a_non_string_scope
        PASS [   0.011s] ( 94/237) kiana-mcp oauth::flow::tests::application_type_derives_native_from_custom_schemes_and_loopback
        PASS [   0.034s] ( 95/237) kiana-mcp oauth::flow::tests::adapt_oauth_provider_shares_one_refresh_between_concurrent_401s
        PASS [   0.013s] ( 96/237) kiana-mcp oauth::flow::tests::apply_client_authentication_coerces_non_string_credentials_like_js
        PASS [   0.015s] ( 97/237) kiana-mcp oauth::flow::tests::apply_client_authentication_writes_basic_headers_and_form_fields
        PASS [   0.012s] ( 98/237) kiana-mcp oauth::flow::tests::loopback_matches_the_typescript_hostnames
        PASS [   0.013s] ( 99/237) kiana-mcp oauth::flow::tests::pkce_derives_the_challenge_from_the_verifier
        PASS [   0.021s] (100/237) kiana-mcp oauth::flow::tests::authorize_mcp_retries_once_after_invalidating_credentials
        PASS [   0.015s] (101/237) kiana-mcp oauth::flow::tests::register_client_builds_the_dynamic_registration_body
        PASS [   0.018s] (102/237) kiana-mcp oauth::flow::tests::refresh_authorization_lets_the_server_rotate_the_refresh_token
        PASS [   0.017s] (103/237) kiana-mcp oauth::flow::tests::register_client_follows_js_coercion_for_the_endpoint
        PASS [   0.021s] (104/237) kiana-mcp oauth::flow::tests::register_client_derives_application_type_from_the_redirect_uris
        PASS [   0.014s] (105/237) kiana-mcp oauth::flow::tests::register_client_reports_registration_failures
        PASS [   0.016s] (106/237) kiana-mcp oauth::flow::tests::register_client_reports_non_array_redirect_uris_like_js
        PASS [   0.011s] (107/237) kiana-mcp oauth::flow::tests::register_client_serializes_the_body_like_json_stringify
        PASS [   0.016s] (108/237) kiana-mcp oauth::flow::tests::run_flow_exchanges_a_code_only_when_iss_matches
        PASS [   0.015s] (109/237) kiana-mcp oauth::flow::tests::run_flow_falls_back_when_saving_refreshed_tokens_fails
        PASS [   0.023s] (110/237) kiana-mcp oauth::flow::tests::run_flow_discovers_registers_and_redirects
        PASS [   0.019s] (111/237) kiana-mcp oauth::flow::tests::run_flow_falls_through_scope_sources_like_the_or_operator
        PASS [   0.014s] (112/237) kiana-mcp oauth::flow::tests::run_flow_refreshes_with_a_truthy_non_string_refresh_token
        PASS [   0.011s] (113/237) kiana-mcp oauth::flow::tests::run_flow_reports_missing_or_unpersistable_client_information
        PASS [   0.015s] (114/237) kiana-mcp oauth::flow::tests::run_flow_refreshes_and_falls_back_per_the_error_rules
        PASS [   0.017s] (115/237) kiana-mcp oauth::flow::tests::run_flow_stops_when_the_signal_aborts_without_redirecting
        PASS [   0.018s] (116/237) kiana-mcp oauth::flow::tests::run_flow_treats_a_non_boolean_iss_flag_as_truthy
        PASS [   0.019s] (117/237) kiana-mcp oauth::flow::tests::run_flow_uses_a_client_metadata_document_as_the_client_id
        PASS [   0.021s] (118/237) kiana-mcp oauth::flow::tests::run_flow_uses_a_configured_metadata_document_without_caching_discovery
        PASS [   0.013s] (119/237) kiana-mcp oauth::flow::tests::secure_endpoint_allows_https_and_loopback_http
        PASS [   0.022s] (120/237) kiana-mcp oauth::flow::tests::search_params_set_replaces_in_place_and_reencodes_the_query
        PASS [   0.015s] (121/237) kiana-mcp oauth::flow::tests::select_client_auth_method_prefers_the_hint_then_the_supported_list
        PASS [   0.024s] (122/237) kiana-mcp oauth::flow::tests::start_authorization_defaults_to_the_authorize_path
        PASS [   0.017s] (123/237) kiana-mcp oauth::flow::tests::start_authorization_follows_js_coercion_for_malformed_metadata
        PASS [   0.021s] (124/237) kiana-mcp oauth::flow::tests::start_authorization_rejects_unsupported_servers_and_non_http_endpoints
        PASS [   0.024s] (125/237) kiana-mcp oauth::flow::tests::start_authorization_orders_parameters_like_url_search_params
        PASS [   0.016s] (126/237) kiana-mcp oauth::flow::tests::step_up_scope_matches_the_typescript_vectors
        PASS [   0.015s] (127/237) kiana-mcp oauth::flow::tests::token_request_follows_js_coercion_for_malformed_metadata
        PASS [   0.015s] (128/237) kiana-mcp oauth::flow::tests::token_request_rejects_insecure_endpoints_and_missing_basic_secrets
        PASS [   0.023s] (129/237) kiana-mcp oauth::flow::tests::token_request_prefers_the_body_error_over_the_status
        PASS [   0.017s] (130/237) kiana-mcp oauth::flow::tests::with_scope_appends_only_a_missing_truthy_scope
        PASS [   0.020s] (131/237) kiana-mcp oauth::flow::tests::token_request_sends_form_encoded_bodies_with_client_authentication
        PASS [   0.019s] (132/237) kiana-mcp oauth::provider::tests::a_failed_write_poisons_the_chain
        PASS [   0.014s] (133/237) kiana-mcp oauth::provider::tests::client_secret_post_is_the_default_auth_method_with_a_secret
        PASS [   0.020s] (134/237) kiana-mcp oauth::provider::tests::a_missing_code_verifier_is_an_error
        PASS [   0.019s] (135/237) kiana-mcp oauth::provider::tests::an_invalid_server_url_is_a_type_error
        PASS [   0.013s] (136/237) kiana-mcp oauth::provider::tests::configured_clients_are_immutable
        PASS [   0.018s] (137/237) kiana-mcp oauth::provider::tests::deleted_keys_are_appended_again_at_the_end
        PASS [   0.014s] (138/237) kiana-mcp oauth::provider::tests::explicit_nulls_survive_read_modify_write
        PASS [   0.027s] (139/237) kiana-mcp oauth::provider::tests::credentials_are_bound_to_the_server_url
        PASS [   0.031s] (140/237) kiana-mcp oauth::provider::tests::explicit_client_metadata_fields_are_kept
        PASS [   0.017s] (141/237) kiana-mcp oauth::provider::tests::invalidate_credentials_clears_the_expected_parts
        PASS [   0.019s] (142/237) kiana-mcp oauth::provider::tests::matches_the_typescript_provider_golden
        PASS [   0.018s] (143/237) kiana-mcp oauth::provider::tests::memory_store_deep_clones_on_load_and_save
        PASS [   0.016s] (144/237) kiana-mcp oauth::provider::tests::state_serializes_with_camel_case_and_omits_missing_fields
        PASS [   0.020s] (145/237) kiana-mcp oauth::provider::tests::the_state_is_generated_once_and_persisted
        PASS [   0.016s] (146/237) kiana-mcp oauth::provider::tests::tokens_expire_at_follows_js_expires_in_coercion
        PASS [   0.029s] (147/237) kiana-mcp oauth::provider::tests::normalizes_the_server_url_and_client_metadata
        PASS [   0.016s] (148/237) kiana-mcp oauth::provider::tests::unknown_nested_discovery_fields_survive_read_modify_write
        PASS [   0.020s] (149/237) kiana-mcp oauth::provider::tests::unknown_state_fields_survive_read_modify_write
        PASS [   0.022s] (150/237) kiana-mcp oauth::types::tests::authorization_server_metadata_rejects_insecure_or_malformed_endpoints
        PASS [   0.024s] (151/237) kiana-mcp oauth::types::tests::authorization_server_metadata_requires_response_types
        PASS [   0.021s] (152/237) kiana-mcp oauth::types::tests::authorization_server_metadata_validates_in_ts_order
        PASS [   0.015s] (153/237) kiana-mcp oauth::types::tests::client_information_fills_redirect_uris_and_keeps_metadata
        PASS [   0.019s] (154/237) kiana-mcp oauth::types::tests::challenge_serializes_like_json_stringify
        PASS [   0.018s] (155/237) kiana-mcp oauth::types::tests::credential_debug_never_includes_secret_values
        PASS [   0.018s] (156/237) kiana-mcp oauth::types::tests::discovery_state_and_server_info_use_camel_case_keys
        PASS [   0.011s] (157/237) kiana-mcp oauth::types::tests::empty_strings_throw_for_string_arrays_but_not_for_scalars
        PASS [   0.012s] (158/237) kiana-mcp oauth::types::tests::non_finite_numbers_and_lone_surrogates_follow_the_forced_deviations
        PASS [   0.013s] (159/237) kiana-mcp oauth::types::tests::oauth_tokens_convert_expires_in_with_js_number_semantics
        PASS [   0.014s] (160/237) kiana-mcp oauth::types::tests::oauth_tokens_require_access_token_and_token_type
        PASS [   0.028s] (161/237) kiana-mcp oauth::types::tests::numbers_are_stored_with_js_semantics
        PASS [   0.023s] (162/237) kiana-mcp oauth::types::tests::parsers_handle_degenerate_inputs
        PASS [   0.011s] (163/237) kiana-mcp protocol_types::tests::call_tool_result_distinguishes_missing_and_null_structured_content
        PASS [   0.016s] (164/237) kiana-mcp oauth::types::tests::scalar_helpers_follow_the_ts_absence_rules
        PASS [   0.029s] (165/237) kiana-mcp oauth::types::tests::protected_resource_metadata_keeps_unknown_fields_and_js_key_order
        PASS [   0.025s] (166/237) kiana-mcp oauth::types::tests::protected_resource_metadata_rejects_non_http_and_malformed_urls
        PASS [   0.016s] (167/237) kiana-mcp protocol_types::tests::initialize_result_carries_instructions_optional
        PASS [   0.016s] (168/237) kiana-mcp protocol_types::tests::resource_contents_prefers_text_branch
        PASS [   0.016s] (169/237) kiana-mcp protocol_types::tests::protocol_structs_are_as_lenient_as_the_typescript_interfaces
        PASS [   0.016s] (170/237) kiana-mcp protocol_types::tests::protocol_versions_match_typescript
        PASS [   0.011s] (171/237) kiana-mcp protocol_types::tests::tool_round_trips_unknown_fields
        PASS [   0.021s] (172/237) kiana-mcp testing::tests::the_pair_round_trips_in_both_directions
        PASS [   0.015s] (173/237) kiana-mcp testing::tests::the_transport_can_be_used_as_a_trait_object
        PASS [   0.024s] (174/237) kiana-mcp testing::tests::emit_error_is_reachable_from_the_testing_surface
        PASS [   0.027s] (175/237) kiana-mcp testing::tests::a_server_can_answer_a_request_over_the_pair
        PASS [   0.013s] (176/237) kiana-mcp transports::in_memory::tests::a_failing_close_listener_propagates_and_leaves_the_peer_open
        PASS [   0.012s] (177/237) kiana-mcp transports::in_memory::tests::a_listener_never_runs_on_the_senders_stack
        PASS [   0.011s] (178/237) kiana-mcp transports::in_memory::tests::a_listener_that_sends_to_itself_is_delivered_after_the_current_emit
        PASS [   0.017s] (179/237) kiana-mcp transports::in_memory::tests::a_listener_error_does_not_fail_send_and_later_messages_still_arrive
        PASS [   0.011s] (180/237) kiana-mcp transports::in_memory::tests::a_panicking_listener_does_not_fail_send_and_later_messages_still_arrive
        PASS [   0.013s] (181/237) kiana-mcp transports::in_memory::tests::a_one_way_link_delivers_and_close_propagates_along_it
        PASS [   0.015s] (182/237) kiana-mcp transports::in_memory::tests::a_message_listener_can_close_the_transport
        PASS [   0.021s] (183/237) kiana-mcp transports::in_memory::tests::a_reply_sent_from_a_listener_is_delivered_after_the_current_emit
        PASS [   0.018s] (184/237) kiana-mcp transports::in_memory::tests::a_transport_can_connect_to_itself
        PASS [   0.023s] (185/237) kiana-mcp transports::in_memory::tests::awaiting_send_observes_the_message_already_delivered
        PASS [   0.018s] (186/237) kiana-mcp transports::in_memory::tests::clone_shares_the_same_transport_state
        PASS [   0.018s] (187/237) kiana-mcp transports::in_memory::tests::close_closes_the_peer_recursively_and_emits_close_once
        PASS [   0.017s] (188/237) kiana-mcp transports::in_memory::tests::close_of_a_never_started_transport_emits_close_once
        PASS [   0.014s] (189/237) kiana-mcp transports::in_memory::tests::close_reaches_a_peer_whose_handle_was_dropped
        PASS [   0.015s] (190/237) kiana-mcp transports::in_memory::tests::closing_the_pair_releases_the_peer_cycle
        PASS [   0.011s] (191/237) kiana-mcp transports::in_memory::tests::closing_the_peer_also_closes_the_sender
        PASS [   0.010s] (192/237) kiana-mcp transports::in_memory::tests::connect_peer_after_close_still_reports_the_duplicate_peer_error
        PASS [   0.067s] (193/237) kiana-mcp transports::in_memory::tests::bidirectional_sends_from_two_threads_do_not_deadlock
        PASS [   0.011s] (194/237) kiana-mcp transports::in_memory::tests::connect_peer_twice_errors_with_the_typescript_message
        PASS [   0.065s] (195/237) kiana-mcp transports::in_memory::tests::concurrent_senders_never_run_listeners_concurrently
        PASS [   0.043s] (196/237) kiana-mcp transports::in_memory::tests::delivery_precedes_close_after_an_awaited_send
        PASS [   0.014s] (197/237) kiana-mcp transports::in_memory::tests::dropping_an_unclosed_pair_releases_both_transports
        PASS [   0.016s] (198/237) kiana-mcp transports::in_memory::tests::dropping_the_peer_handle_keeps_sending_to_its_listeners
        PASS [   0.014s] (199/237) kiana-mcp transports::in_memory::tests::emit_error_propagates_listener_errors
        PASS [   0.018s] (200/237) kiana-mcp transports::in_memory::tests::emit_error_dispatches_to_error_listeners
        PASS [   0.081s] (201/237) kiana-mcp transports::in_memory::tests::delivery_is_deterministic_on_a_multi_thread_runtime
        PASS [   0.012s] (202/237) kiana-mcp transports::in_memory::tests::pair_delivers_messages_in_send_order
        PASS [   0.013s] (203/237) kiana-mcp transports::in_memory::tests::send_requires_a_started_peer
        PASS [   0.016s] (204/237) kiana-mcp transports::in_memory::tests::pending_messages_are_dropped_when_a_listener_closes_the_transport
        PASS [   0.012s] (205/237) kiana-mcp transports::in_memory::tests::start_twice_is_a_no_op_and_start_after_close_fails
        PASS [   0.014s] (206/237) kiana-mcp transports::in_memory::tests::transport_object_sends_with_aborted_options
        PASS [   0.019s] (207/237) kiana-mcp transports::in_memory::tests::send_without_a_peer_reports_the_peer_message
        PASS [   0.012s] (208/237) kiana-mcp transports::stdio::env_policy_tests::computed_env_settings_env_before_options_env
        PASS [   0.011s] (209/237) kiana-mcp transports::stdio::env_policy_tests::debug_omits_child_environment_values
        PASS [   0.011s] (210/237) kiana-mcp transports::stdio::env_policy_tests::default_policy_keeps_whitelisted_and_learns_lc_vars
        PASS [   0.013s] (211/237) kiana-mcp transports::stdio::env_policy_tests::default_policy_strips_credentials_even_if_pattern_like
        PASS [   0.012s] (212/237) kiana-mcp transports::stdio::env_policy_tests::explicit_env_entries_override_the_strip_list
        PASS [   0.016s] (213/237) kiana-mcp transports::stdio::env_policy_tests::extra_allow_is_exact_match_only
        PASS [   0.012s] (214/237) kiana-mcp transports::stdio::env_policy_tests::settings_env_reserved_names_dropped
        PASS [   0.013s] (215/237) kiana-mcp transports::stdio::env_policy_tests::stdio_default_line_limit_is_eight_mib
        PASS [   0.018s] (216/237) kiana-mcp transports::streamable_http::tests::describe_http_failure_truncates_at_utf16_boundaries
        PASS [   0.023s] (217/237) kiana-mcp transports::streamable_http::tests::content_type_uses_javascript_trim_and_lowercase
        PASS [   0.016s] (218/237) kiana-mcp transports::streamable_http::tests::invalid_urls_are_type_errors_with_the_node_message
        PASS [   0.019s] (219/237) kiana-mcp transports::streamable_http::tests::needs_authorization_matches_the_insufficient_scope_challenge
        PASS [   0.017s] (220/237) kiana-mcp transports::streamable_http::tests::node_timeout_clamps_delays
        PASS [   0.023s] (221/237) kiana-mcp transports::streamable_http::tests::needs_authorization_uses_javascript_whitespace_for_the_challenge_boundary
        PASS [   0.011s] (222/237) kiana-mcp transports::streamable_http::tests::transport_constants_match_the_typescript_source
        PASS [   0.021s] (223/237) kiana-mcp transports::streamable_http::tests::retry_field_accepts_only_ascii_digits
        PASS [   0.230s] (224/237) kiana-mcp transports::in_memory::tests::concurrent_senders_never_lose_or_strand_a_message
        PASS [   0.015s] (225/237) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_text_decoder
        PASS [   0.018s] (226/237) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_text_decoder_on_generated_vectors
        PASS [   0.012s] (227/237) kiana-mcp transports::tests::a_listener_that_removes_itself_does_not_skip_its_successor
        PASS [   0.020s] (228/237) kiana-mcp transports::streamable_http::tests::utf8_decoder_matches_the_node_chunk_and_bom_rules
        PASS [   0.012s] (229/237) kiana-mcp transports::tests::emit_close_fires_at_most_once
        PASS [   0.013s] (230/237) kiana-mcp transports::tests::emit_message_calls_listeners_in_registration_order
        PASS [   0.017s] (231/237) kiana-mcp transports::tests::error_listeners_receive_the_normalized_error
        PASS [   0.064s] (232/237) kiana-mcp transports::streamable_http::tests::reconnect_delay_follows_the_typescript_formula
        PASS [   0.012s] (233/237) kiana-mcp transports::tests::listener_errors_propagate_and_stop_the_loop
        PASS [   0.018s] (234/237) kiana-mcp transports::tests::listeners_added_during_an_emit_run_in_the_same_emit
        PASS [   0.013s] (235/237) kiana-mcp transports::tests::unsubscribe_takes_effect_immediately_even_mid_emit
        PASS [   0.021s] (236/237) kiana-mcp transports::tests::send_options_report_aborts
        PASS [   0.019s] (237/237) kiana-mcp transports::trait_tests::transport_trait_is_object_safe_and_delivers_messages
────────────
     Summary [   1.098s] 237 tests run: 222 passed, 15 failed, 0 skipped
        FAIL [   0.012s] ( 49/237) kiana-mcp oauth::callback::tests::a_duplicate_state_is_rejected_synchronously
        FAIL [   0.017s] ( 52/237) kiana-mcp oauth::callback::tests::binding_an_occupied_port_reports_the_node_error
        FAIL [   0.015s] ( 53/237) kiana-mcp oauth::callback::tests::close_rejects_pending_callbacks
        FAIL [   0.018s] ( 54/237) kiana-mcp oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones
        FAIL [   0.013s] ( 55/237) kiana-mcp oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler
        FAIL [   0.016s] ( 56/237) kiana-mcp oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line
        FAIL [   0.017s] ( 57/237) kiana-mcp oauth::callback::tests::head_responses_have_no_content_length
        FAIL [   0.014s] ( 60/237) kiana-mcp oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback
        FAIL [   0.022s] ( 61/237) kiana-mcp oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1
        FAIL [   0.017s] ( 62/237) kiana-mcp oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon
        FAIL [   0.014s] ( 63/237) kiana-mcp oauth::callback::tests::request_line_shapes_match_llhttp
        FAIL [   0.013s] ( 64/237) kiana-mcp oauth::callback::tests::the_second_close_reports_server_not_running
        FAIL [   0.017s] ( 65/237) kiana-mcp oauth::callback::tests::the_timeout_rejects_the_callback
        FAIL [   0.019s] ( 66/237) kiana-mcp oauth::callback::tests::request_target_forms_match_llhttp
        FAIL [   0.016s] ( 68/237) kiana-mcp oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error
error: test run failed
```

</details>

### 5. `python3 scripts/check_architecture.py --check-ratchet`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

## 补充验收

- `cargo clippy -p kiana-mcp --all-targets --no-deps --message-format=json -- -W clippy::too_many_lines` 退出码 `0`。按 Cargo JSON 诊断的源位置（含宏展开）核对，拆分目录共有 `0` 条诊断。其余路径报告了 `15` 条警告记录。
- `cargo nextest run -p kiana-mcp --test api_surface --test content --test wire --test-threads 4` 退出码 `0`，覆盖公开 API、内容转换与线格式。

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 21s
Summary [   0.067s] 24 tests run: 24 passed, 0 skipped
```
