# W10-S5 结果报告

已基于磁盘中的 2,165 行 `provider.rs` 完成纯结构拆分。严格库 Clippy 零告警。六条指定命令均已执行，五条退出 0。OAuth Nextest 执行了全部 117 个匹配用例，其中 102 个通过，包含全部 18 个 provider 用例。15 个 callback 用例因沙箱限制回环 TCP 监听而失败，完整 OAuth 验收待宿主机复跑。

## 拆分与等价性

| 文件 | 职责 | 文件行数 | 最长生产函数 |
| --- | --- | ---: | ---: |
| [mod.rs](../../../crates/kiana-mcp/src/oauth/provider/mod.rs) | 模块文档、原路径下的公开类型和 trait、子模块声明 | 270 | 无函数体 |
| [client.rs](../../../crates/kiana-mcp/src/oauth/provider/client.rs) | 构造选项、客户端元数据、配置的客户端、重定向回调和 `OAuthClientProvider` 实现 | 296 | 39 |
| [credentials.rs](../../../crates/kiana-mcp/src/oauth/provider/credentials.rs) | OAuth `state`、令牌、PKCE verifier、凭据失效和发现缓存 | 186 | 29 |
| [state.rs](../../../crates/kiana-mcp/src/oauth/provider/state.rs) | 持久化状态的序列化、键序和显式 `null` 处理 | 306 | 74 |
| [store.rs](../../../crates/kiana-mcp/src/oauth/provider/store.rs) | 内存存储、服务器 URL 归属检查和串行写链 | 97 | 24 |
| [tests.rs](../../../crates/kiana-mcp/src/oauth/provider/tests.rs) | 迁出的原有单元测试 | 1,070（纯测试） | 不适用 |

拆分基线取自工作区当时的磁盘内容，SHA-256 为 `2c5e28d3964b94e38db9be962fe948110ca5fef3f699be1ca41b7c6616c99e3a`。移除旧单文件后，对照该版本逐项复核。排除格式、内部可见性标记及测试夹具相对路径的迁移后，89 个函数的签名与函数体一致，355 条原注释逐条保留，47 条公开声明及字段行完全一致，18 个测试的名称与属性完全一致。黄金测试继续读取原夹具。

公开类型继续在 `kiana_mcp::oauth::provider` 定义，原有 `kiana_mcp::oauth` 再导出和 `kiana_mcp` crate 根的导出清单均保持原样。跨子模块的辅助项使用 `pub(super)`，作用域限定在 `provider` 内。已有的 `McpOAuthState` 手写脱敏 `Debug` 原样保留。OAuth 状态生成后先持久化再返回，凭据继续按规范化服务器 URL 逐字隔离，写链锁范围、读写失败处理、凭据失效、令牌时效及未知 JSON 字段的保留行为均与原版一致。

源代码改动限于旧 `provider.rs` 与新 `provider/`。验收前后核对了根 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-mcp/Cargo.toml` 的 SHA-256，三者一致。未执行 Git 写操作，未引入依赖，迁入源码未调用 `serde_json::to_string`。

## 指定验收

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-mcp -- --check` | 0 | 通过，命令无输出 |
| `cargo check -p kiana-mcp --all-targets` | 0 | 最终复跑通过，无警告 |
| `cargo clippy -p kiana-mcp --lib --no-deps -- -D warnings` | 0 | 通过，零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-mcp --no-deps` | 0 | 通过，已生成库文档 |
| `cargo nextest run -p kiana-mcp --lib oauth --test-threads 4` | 100 | 117 个执行，102 个通过，15 个失败，另有 120 个被过滤 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 棘轮与 serde 均通过，扫描 1,776 个文件 |

拆分前同一条严格库 Clippy 命令已退出 0。Wave 7 记录的 6 条来自全目标检查，分别位于 `tests/content.rs` 和 `src/auth_provider.rs` 的 `#[cfg(test)]` 模块，均处于本次 `--lib` 编译范围之外。最终库检查通过时未新增 Clippy 抑制项。

15 个失败全部属于 `oauth::callback::tests`。其中 14 个报 `listen EACCES: permission denied 127.0.0.1:0`，另一个在尝试绑定临时端口时返回 `PermissionDenied`（`Operation not permitted`）。宿主机仍需用原命令全量复跑 OAuth 测试。

## 命令原始输出


### 格式

标准输出与标准错误均为空。

### 全目标编译

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.70s
```

### 严格库 Clippy

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 25.87s
```

### 严格 Rustdoc

```text
    Blocking waiting for file lock on build directory
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
 Documenting kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 10.58s
   Generated /data/cargo-target/doc/kiana_mcp/index.html
```

### OAuth Nextest

<details>
<summary>展开完整 Nextest 输出</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 37.47s
────────────
 Nextest run ID 295bddc9-3fcd-4598-b403-303dc760beb8 with nextest profile: default
    Starting 117 tests across 1 binary (120 tests skipped)
        PASS [   0.011s] (  1/117) kiana-mcp oauth::callback::tests::callback_addresses_must_be_loopback
        FAIL [   0.012s] (  2/117) kiana-mcp oauth::callback::tests::binding_an_occupied_port_reports_the_node_error
  stdout ───

    running 1 test
    test oauth::callback::tests::binding_an_occupied_port_reports_the_node_error ... FAILED

    failures:

    failures:
        oauth::callback::tests::binding_an_occupied_port_reports_the_node_error

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::binding_an_occupied_port_reports_the_node_error' (718) panicked at crates/kiana-mcp/src/oauth/callback.rs:1279:69:
    blocker: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.013s] (  3/117) kiana-mcp oauth::callback::tests::bind_failure_matches_the_node_messages
        FAIL [   0.012s] (  4/117) kiana-mcp oauth::callback::tests::a_duplicate_state_is_rejected_synchronously
  stdout ───

    running 1 test
    test oauth::callback::tests::a_duplicate_state_is_rejected_synchronously ... FAILED

    failures:

    failures:
        oauth::callback::tests::a_duplicate_state_is_rejected_synchronously

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::a_duplicate_state_is_rejected_synchronously' (720) panicked at crates/kiana-mcp/src/oauth/callback.rs:1238:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] (  5/117) kiana-mcp oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones
  stdout ───

    running 1 test
    test oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones' (727) panicked at crates/kiana-mcp/src/oauth/callback.rs:1669:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] (  6/117) kiana-mcp oauth::callback::tests::close_rejects_pending_callbacks
  stdout ───

    running 1 test
    test oauth::callback::tests::close_rejects_pending_callbacks ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_rejects_pending_callbacks

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_rejects_pending_callbacks' (726) panicked at crates/kiana-mcp/src/oauth/callback.rs:1252:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] (  7/117) kiana-mcp oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line
  stdout ───

    running 1 test
    test oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line ... FAILED

    failures:

    failures:
        oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line' (728) panicked at crates/kiana-mcp/src/oauth/callback.rs:1617:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (  8/117) kiana-mcp oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler
  stdout ───

    running 1 test
    test oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler ... FAILED

    failures:

    failures:
        oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler' (732) panicked at crates/kiana-mcp/src/oauth/callback.rs:1469:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.010s] (  9/117) kiana-mcp oauth::callback::tests::head_responses_have_no_content_length
  stdout ───

    running 1 test
    test oauth::callback::tests::head_responses_have_no_content_length ... FAILED

    failures:

    failures:
        oauth::callback::tests::head_responses_have_no_content_length

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::head_responses_have_no_content_length' (734) panicked at crates/kiana-mcp/src/oauth/callback.rs:1353:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.009s] ( 10/117) kiana-mcp oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1
  stdout ───

    running 1 test
    test oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1 ... FAILED

    failures:

    failures:
        oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1' (735) panicked at crates/kiana-mcp/src/oauth/callback.rs:1414:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.011s] ( 11/117) kiana-mcp oauth::callback::tests::node_timeout_ms_clamps_like_set_timeout
        PASS [   0.012s] ( 12/117) kiana-mcp oauth::callback::tests::plain_text_pages_match_the_browser_text
        FAIL [   0.010s] ( 13/117) kiana-mcp oauth::callback::tests::request_line_shapes_match_llhttp
  stdout ───

    running 1 test
    test oauth::callback::tests::request_line_shapes_match_llhttp ... FAILED

    failures:

    failures:
        oauth::callback::tests::request_line_shapes_match_llhttp

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::request_line_shapes_match_llhttp' (741) panicked at crates/kiana-mcp/src/oauth/callback.rs:1494:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] ( 14/117) kiana-mcp oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon
  stdout ───

    running 1 test
    test oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon ... FAILED

    failures:

    failures:
        oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon' (743) panicked at crates/kiana-mcp/src/oauth/callback.rs:1219:10:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] ( 15/117) kiana-mcp oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback
  stdout ───

    running 1 test
    test oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback ... FAILED

    failures:

    failures:
        oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback' (744) panicked at crates/kiana-mcp/src/oauth/callback.rs:1205:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.009s] ( 16/117) kiana-mcp oauth::callback::tests::the_second_close_reports_server_not_running
  stdout ───

    running 1 test
    test oauth::callback::tests::the_second_close_reports_server_not_running ... FAILED

    failures:

    failures:
        oauth::callback::tests::the_second_close_reports_server_not_running

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::the_second_close_reports_server_not_running' (748) panicked at crates/kiana-mcp/src/oauth/callback.rs:1342:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] ( 17/117) kiana-mcp oauth::callback::tests::request_target_forms_match_llhttp
  stdout ───

    running 1 test
    test oauth::callback::tests::request_target_forms_match_llhttp ... FAILED

    failures:

    failures:
        oauth::callback::tests::request_target_forms_match_llhttp

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::request_target_forms_match_llhttp' (749) panicked at crates/kiana-mcp/src/oauth/callback.rs:1551:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.010s] ( 18/117) kiana-mcp oauth::callback::tests::the_timeout_rejects_the_callback
  stdout ───

    running 1 test
    test oauth::callback::tests::the_timeout_rejects_the_callback ... FAILED

    failures:

    failures:
        oauth::callback::tests::the_timeout_rejects_the_callback

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::the_timeout_rejects_the_callback' (750) panicked at crates/kiana-mcp/src/oauth/callback.rs:1266:10:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] ( 19/117) kiana-mcp oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error
  stdout ───

    running 1 test
    test oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error ... FAILED

    failures:

    failures:
        oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 236 filtered out; finished in 0.00s

  stderr ───

    thread 'oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error' (754) panicked at crates/kiana-mcp/src/oauth/callback.rs:1437:14:
    listen: Error("listen EACCES: permission denied 127.0.0.1:0")
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.009s] ( 20/117) kiana-mcp oauth::discovery::js_url::tests::parse_rejects_relative_and_malformed_inputs
        PASS [   0.010s] ( 21/117) kiana-mcp oauth::discovery::js_url::tests::parse_encodes_a_caret_in_hierarchical_paths
        PASS [   0.010s] ( 22/117) kiana-mcp oauth::discovery::js_url::tests::parse_matches_whatwg_for_ordinary_urls
        PASS [   0.009s] ( 23/117) kiana-mcp oauth::discovery::js_url::tests::parse_relative_implements_protocol_relative_references
        PASS [   0.009s] ( 24/117) kiana-mcp oauth::discovery::tests::discovery_misses_are_4xx_and_502
        PASS [   0.010s] ( 25/117) kiana-mcp oauth::discovery::tests::discovery_urls_follow_the_well_known_rules
        PASS [   0.013s] ( 26/117) kiana-mcp oauth::discovery::tests::field_returns_none_for_empty_quoted_values
        PASS [   0.010s] ( 27/117) kiana-mcp oauth::discovery::tests::path_suffix_strips_exactly_one_trailing_slash
        PASS [   0.010s] ( 28/117) kiana-mcp oauth::discovery::tests::resource_url_from_server_url_drops_the_fragment
        PASS [   0.010s] ( 29/117) kiana-mcp oauth::discovery::tests::select_resource_compares_origin_then_path_prefix
        PASS [   0.009s] ( 30/117) kiana-mcp oauth::discovery::tests::trim_one_trailing_slash_removes_exactly_one
        PASS [   0.010s] ( 31/117) kiana-mcp oauth::discovery::tests::select_resource_does_not_match_partial_segments
        PASS [   0.012s] ( 32/117) kiana-mcp oauth::discovery::tests::www_authenticate_handles_null_and_empty_headers
        PASS [   0.013s] ( 33/117) kiana-mcp oauth::discovery::tests::www_authenticate_vectors_match_the_ts_implementation
        PASS [   0.010s] ( 34/117) kiana-mcp oauth::errors::tests::conversion_to_transport_error_keeps_names_and_messages
        PASS [   0.010s] ( 35/117) kiana-mcp oauth::errors::tests::failure_envelope_maps_names_and_instanceof_checks
        PASS [   0.010s] ( 36/117) kiana-mcp oauth::errors::tests::oauth_error_falls_back_to_the_code_for_an_empty_message
        PASS [   0.012s] ( 37/117) kiana-mcp oauth::errors::tests::remaining_messages_are_verbatim
        PASS [   0.014s] ( 38/117) kiana-mcp oauth::errors::tests::issuer_mismatch_formats_missing_issuers_as_none
        PASS [   0.013s] ( 39/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_asks_for_a_step_up_when_the_server_needs_more_scope
        PASS [   0.014s] ( 40/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_completes_a_refresh_after_the_caller_is_dropped
        PASS [   0.014s] ( 41/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_does_nothing_when_another_request_already_refreshed
        PASS [   0.014s] ( 42/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_returns_the_access_token
        PASS [   0.015s] ( 43/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_a_failing_token_store_as_no_token
        PASS [   0.018s] ( 44/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_step_up_rejects_a_non_string_scope
        PASS [   0.016s] ( 45/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_defined_non_string_tokens_as_current
        PASS [   0.034s] ( 46/117) kiana-mcp oauth::flow::tests::adapt_oauth_provider_shares_one_refresh_between_concurrent_401s
        PASS [   0.011s] ( 47/117) kiana-mcp oauth::flow::tests::application_type_derives_native_from_custom_schemes_and_loopback
        PASS [   0.013s] ( 48/117) kiana-mcp oauth::flow::tests::apply_client_authentication_coerces_non_string_credentials_like_js
        PASS [   0.014s] ( 49/117) kiana-mcp oauth::flow::tests::apply_client_authentication_writes_basic_headers_and_form_fields
        PASS [   0.015s] ( 50/117) kiana-mcp oauth::flow::tests::authorize_mcp_retries_once_after_invalidating_credentials
        PASS [   0.011s] ( 51/117) kiana-mcp oauth::flow::tests::loopback_matches_the_typescript_hostnames
        PASS [   0.012s] ( 52/117) kiana-mcp oauth::flow::tests::pkce_derives_the_challenge_from_the_verifier
        PASS [   0.016s] ( 53/117) kiana-mcp oauth::flow::tests::refresh_authorization_lets_the_server_rotate_the_refresh_token
        PASS [   0.013s] ( 54/117) kiana-mcp oauth::flow::tests::register_client_builds_the_dynamic_registration_body
        PASS [   0.014s] ( 55/117) kiana-mcp oauth::flow::tests::register_client_derives_application_type_from_the_redirect_uris
        PASS [   0.011s] ( 56/117) kiana-mcp oauth::flow::tests::register_client_follows_js_coercion_for_the_endpoint
        PASS [   0.011s] ( 57/117) kiana-mcp oauth::flow::tests::register_client_reports_registration_failures
        PASS [   0.013s] ( 58/117) kiana-mcp oauth::flow::tests::register_client_reports_non_array_redirect_uris_like_js
        PASS [   0.012s] ( 59/117) kiana-mcp oauth::flow::tests::run_flow_discovers_registers_and_redirects
        PASS [   0.014s] ( 60/117) kiana-mcp oauth::flow::tests::register_client_serializes_the_body_like_json_stringify
        PASS [   0.011s] ( 61/117) kiana-mcp oauth::flow::tests::run_flow_falls_back_when_saving_refreshed_tokens_fails
        PASS [   0.017s] ( 62/117) kiana-mcp oauth::flow::tests::run_flow_exchanges_a_code_only_when_iss_matches
        PASS [   0.016s] ( 63/117) kiana-mcp oauth::flow::tests::run_flow_falls_through_scope_sources_like_the_or_operator
        PASS [   0.015s] ( 64/117) kiana-mcp oauth::flow::tests::run_flow_refreshes_and_falls_back_per_the_error_rules
        PASS [   0.015s] ( 65/117) kiana-mcp oauth::flow::tests::run_flow_refreshes_with_a_truthy_non_string_refresh_token
        PASS [   0.013s] ( 66/117) kiana-mcp oauth::flow::tests::run_flow_reports_missing_or_unpersistable_client_information
        PASS [   0.012s] ( 67/117) kiana-mcp oauth::flow::tests::run_flow_stops_when_the_signal_aborts_without_redirecting
        PASS [   0.017s] ( 68/117) kiana-mcp oauth::flow::tests::run_flow_treats_a_non_boolean_iss_flag_as_truthy
        PASS [   0.011s] ( 69/117) kiana-mcp oauth::flow::tests::search_params_set_replaces_in_place_and_reencodes_the_query
        PASS [   0.017s] ( 70/117) kiana-mcp oauth::flow::tests::run_flow_uses_a_client_metadata_document_as_the_client_id
        PASS [   0.015s] ( 71/117) kiana-mcp oauth::flow::tests::run_flow_uses_a_configured_metadata_document_without_caching_discovery
        PASS [   0.012s] ( 72/117) kiana-mcp oauth::flow::tests::secure_endpoint_allows_https_and_loopback_http
        PASS [   0.010s] ( 73/117) kiana-mcp oauth::flow::tests::select_client_auth_method_prefers_the_hint_then_the_supported_list
        PASS [   0.010s] ( 74/117) kiana-mcp oauth::flow::tests::start_authorization_follows_js_coercion_for_malformed_metadata
        PASS [   0.017s] ( 75/117) kiana-mcp oauth::flow::tests::start_authorization_defaults_to_the_authorize_path
        PASS [   0.009s] ( 76/117) kiana-mcp oauth::flow::tests::step_up_scope_matches_the_typescript_vectors
        PASS [   0.015s] ( 77/117) kiana-mcp oauth::flow::tests::start_authorization_orders_parameters_like_url_search_params
        PASS [   0.016s] ( 78/117) kiana-mcp oauth::flow::tests::start_authorization_rejects_unsupported_servers_and_non_http_endpoints
        PASS [   0.012s] ( 79/117) kiana-mcp oauth::flow::tests::token_request_follows_js_coercion_for_malformed_metadata
        PASS [   0.011s] ( 80/117) kiana-mcp oauth::flow::tests::token_request_rejects_insecure_endpoints_and_missing_basic_secrets
        PASS [   0.013s] ( 81/117) kiana-mcp oauth::flow::tests::token_request_prefers_the_body_error_over_the_status
        PASS [   0.011s] ( 82/117) kiana-mcp oauth::flow::tests::token_request_sends_form_encoded_bodies_with_client_authentication
        PASS [   0.010s] ( 83/117) kiana-mcp oauth::flow::tests::with_scope_appends_only_a_missing_truthy_scope
        PASS [   0.010s] ( 84/117) kiana-mcp oauth::provider::tests::a_failed_write_poisons_the_chain
        PASS [   0.013s] ( 85/117) kiana-mcp oauth::provider::tests::a_missing_code_verifier_is_an_error
        PASS [   0.012s] ( 86/117) kiana-mcp oauth::provider::tests::an_invalid_server_url_is_a_type_error
        PASS [   0.010s] ( 87/117) kiana-mcp oauth::provider::tests::client_secret_post_is_the_default_auth_method_with_a_secret
        PASS [   0.009s] ( 88/117) kiana-mcp oauth::provider::tests::configured_clients_are_immutable
        PASS [   0.009s] ( 89/117) kiana-mcp oauth::provider::tests::explicit_client_metadata_fields_are_kept
        PASS [   0.011s] ( 90/117) kiana-mcp oauth::provider::tests::credentials_are_bound_to_the_server_url
        PASS [   0.011s] ( 91/117) kiana-mcp oauth::provider::tests::deleted_keys_are_appended_again_at_the_end
        PASS [   0.011s] ( 92/117) kiana-mcp oauth::provider::tests::explicit_nulls_survive_read_modify_write
        PASS [   0.012s] ( 93/117) kiana-mcp oauth::provider::tests::matches_the_typescript_provider_golden
        PASS [   0.013s] ( 94/117) kiana-mcp oauth::provider::tests::invalidate_credentials_clears_the_expected_parts
        PASS [   0.010s] ( 95/117) kiana-mcp oauth::provider::tests::normalizes_the_server_url_and_client_metadata
        PASS [   0.012s] ( 96/117) kiana-mcp oauth::provider::tests::memory_store_deep_clones_on_load_and_save
        PASS [   0.011s] ( 97/117) kiana-mcp oauth::provider::tests::the_state_is_generated_once_and_persisted
        PASS [   0.011s] ( 98/117) kiana-mcp oauth::provider::tests::tokens_expire_at_follows_js_expires_in_coercion
        PASS [   0.013s] ( 99/117) kiana-mcp oauth::provider::tests::state_serializes_with_camel_case_and_omits_missing_fields
        PASS [   0.012s] (100/117) kiana-mcp oauth::provider::tests::unknown_nested_discovery_fields_survive_read_modify_write
        PASS [   0.011s] (101/117) kiana-mcp oauth::types::tests::authorization_server_metadata_requires_response_types
        PASS [   0.011s] (102/117) kiana-mcp oauth::types::tests::authorization_server_metadata_validates_in_ts_order
        PASS [   0.012s] (103/117) kiana-mcp oauth::provider::tests::unknown_state_fields_survive_read_modify_write
        PASS [   0.016s] (104/117) kiana-mcp oauth::types::tests::authorization_server_metadata_rejects_insecure_or_malformed_endpoints
        PASS [   0.010s] (105/117) kiana-mcp oauth::types::tests::challenge_serializes_like_json_stringify
        PASS [   0.010s] (106/117) kiana-mcp oauth::types::tests::credential_debug_never_includes_secret_values
        PASS [   0.011s] (107/117) kiana-mcp oauth::types::tests::client_information_fills_redirect_uris_and_keeps_metadata
        PASS [   0.011s] (108/117) kiana-mcp oauth::types::tests::discovery_state_and_server_info_use_camel_case_keys
        PASS [   0.010s] (109/117) kiana-mcp oauth::types::tests::empty_strings_throw_for_string_arrays_but_not_for_scalars
        PASS [   0.011s] (110/117) kiana-mcp oauth::types::tests::numbers_are_stored_with_js_semantics
        PASS [   0.012s] (111/117) kiana-mcp oauth::types::tests::non_finite_numbers_and_lone_surrogates_follow_the_forced_deviations
        PASS [   0.010s] (112/117) kiana-mcp oauth::types::tests::oauth_tokens_convert_expires_in_with_js_number_semantics
        PASS [   0.009s] (113/117) kiana-mcp oauth::types::tests::oauth_tokens_require_access_token_and_token_type
        PASS [   0.010s] (114/117) kiana-mcp oauth::types::tests::protected_resource_metadata_keeps_unknown_fields_and_js_key_order
        PASS [   0.010s] (115/117) kiana-mcp oauth::types::tests::protected_resource_metadata_rejects_non_http_and_malformed_urls
        PASS [   0.017s] (116/117) kiana-mcp oauth::types::tests::parsers_handle_degenerate_inputs
        PASS [   0.010s] (117/117) kiana-mcp oauth::types::tests::scalar_helpers_follow_the_ts_absence_rules
────────────
     Summary [   0.366s] 117 tests run: 102 passed, 15 failed, 120 skipped
        FAIL [   0.012s] (  2/117) kiana-mcp oauth::callback::tests::binding_an_occupied_port_reports_the_node_error
        FAIL [   0.012s] (  4/117) kiana-mcp oauth::callback::tests::a_duplicate_state_is_rejected_synchronously
        FAIL [   0.011s] (  5/117) kiana-mcp oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones
        FAIL [   0.011s] (  6/117) kiana-mcp oauth::callback::tests::close_rejects_pending_callbacks
        FAIL [   0.011s] (  7/117) kiana-mcp oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line
        FAIL [   0.015s] (  8/117) kiana-mcp oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler
        FAIL [   0.010s] (  9/117) kiana-mcp oauth::callback::tests::head_responses_have_no_content_length
        FAIL [   0.009s] ( 10/117) kiana-mcp oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1
        FAIL [   0.010s] ( 13/117) kiana-mcp oauth::callback::tests::request_line_shapes_match_llhttp
        FAIL [   0.012s] ( 14/117) kiana-mcp oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon
        FAIL [   0.013s] ( 15/117) kiana-mcp oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback
        FAIL [   0.009s] ( 16/117) kiana-mcp oauth::callback::tests::the_second_close_reports_server_not_running
        FAIL [   0.011s] ( 17/117) kiana-mcp oauth::callback::tests::request_target_forms_match_llhttp
        FAIL [   0.010s] ( 18/117) kiana-mcp oauth::callback::tests::the_timeout_rejects_the_callback
        FAIL [   0.011s] ( 19/117) kiana-mcp oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error
error: test run failed
```

</details>

### 架构棘轮与 serde

```text
[PASS] ratchet (scanned_files=1776, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1776)
Architecture checks: PASS (2/2)
```

## 补充公开 API 验证

`cargo nextest run -p kiana-mcp --test api_surface --test-threads 4` 退出 0，6 个用例全部通过。

```text
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 9.33s
────────────
 Nextest run ID ae859ca0-a09c-467f-9359-cdad4ccce056 with nextest profile: default
    Starting 6 tests across 1 binary
        PASS [   0.011s] (1/6) kiana-mcp::api_surface http_error_names_status_and_messages_match_the_typescript_classes
        PASS [   0.011s] (2/6) kiana-mcp::api_surface mcp_error_names_and_messages_match_the_typescript_classes
        PASS [   0.011s] (3/6) kiana-mcp::api_surface exported_items_are_usable
        PASS [   0.011s] (4/6) kiana-mcp::api_surface json_rpc_error_codes_match_the_typescript_object
        PASS [   0.021s] (5/6) kiana-mcp::api_surface protocol_constants_match_the_typescript_source
        PASS [   0.021s] (6/6) kiana-mcp::api_surface transport_and_client_defaults_match_the_typescript_source
────────────
     Summary [   0.033s] 6 tests run: 6 passed, 0 skipped
```
