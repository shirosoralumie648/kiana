# W20-S6 验收结果

## 整改结果

- **MCP-PM-04**　默认请求使用 `User-Agent: kiana-mcp/0.1.0`，版本来自构建元数据，显式请求头仍可覆盖默认值。已移除自动添加的 `Sec-Fetch-Mode: cors`。stdio、HTTP/SSE、OAuth、工具结果校验、协议协商和请求超时的相关错误补齐原因、上下文与下一步操作。保留结构化错误类别、JSON-RPC 错误码、系统错误码和重试判定所需字段。解析和配置校验诊断省略原始响应体、认证头值和 URL 凭据。
- **MCP-PM-05**　OAuth 回调默认提供支持深浅色的成功与失败 HTML。成功回调返回 `200`，授权拒绝、无效状态和缺失授权码返回 `400`，未知路径返回 `404`。默认和自定义页统一附加 `Cache-Control: no-store`、`Pragma: no-cache` 与 `Referrer-Policy: no-referrer`。内置页对失败详情做 HTML 转义。
- **MCP-PM-05**　`OAuthCallbackServer::listen_with_candidate_ports` 按顺序尝试首选端口和备选端口，并保留绑定后的监听器。显式 `localhost` 在同一端口监听所有可用的回环地址族。未配置重定向主机时，URL 使用实际监听的数字地址，IPv6 URI 使用一对方括号。端口池由调用方提供，现有固定端口入口仍可使用服务商已登记的回调 URI。
- **MCP-PM-06**　默认握手发送 `clientInfo.name = "kiana-mcp"` 与构建版本，保留显式填写的客户端标识。Streamable HTTP 在构造传输时验证含主机的绝对 `http://` 或 `https://` URL，并在配置错误时给出修正指引。MCP 请求、进度续期、OAuth 回调与 stdio 关闭定时器的超大有限延迟饱和到 `2,147,483,647` 毫秒。

实现依据见 [任务文档](W20-S6_task.md)、[crate 产品评审](../../../reports/crate-pm-audit/kiana-mcp.md)及 [PRD §15.4](../../specs/KIANA_MASTER_PRD_v2.md)。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-mcp -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-mcp --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-mcp --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-mcp -- --check` | `0` | 通过 |
| `cargo clippy -p kiana-mcp --all-targets -- -D warnings` | `0` | 通过 |
| `cargo nextest run -p kiana-mcp --test-threads 4` | `100` | 执行 473 项，410 项通过，63 项因回环 TCP 权限失败 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | Ratchet 和 Serde 检查均通过 |
| `cargo nextest run -p kiana-mcp --test-threads 4 -E "$slice_filter"` | `0` | 410 项全部通过，精确排除 63 项受限用例 |

新增或扩充的回归用例覆盖默认 `User-Agent` 与显式覆盖、OAuth 回调 `400` 和防缓存头、成功与失败 HTML 及转义、候选端口顺序及回退、IPv4/IPv6 地址选择、默认握手标识、前置 URL 校验、超大超时边界及延迟答复。无 socket 的逻辑测试覆盖回调响应、地址选择及端口顺序，实际绑定和浏览器 HTTP 交互由宿主机复验。

## 沙箱受限用例和过滤复跑

当前沙箱创建 IPv4/IPv6 回环 TCP socket 会返回 `EPERM`。全量日志中的 63 项失败均发生在创建或绑定回环监听器时，其中 47 项直接报告 `Operation not permitted`，16 项经 OAuth 监听错误报告 `permission denied`。任务要求在宿主机实网复跑全量用例。

以下过滤器以测试二进制和完整用例名精确定位受限项。受限数量为库单测 19 项、`fetch` 7 项、`oauth` 12 项、`streamable_http` 25 项。已核对过滤后执行的用例集合与全量运行中通过的 410 项完全一致，保留了 `oauth_core` 中与受限用例同名的测试。

<details>
<summary>展开完整复跑命令和 63 项用例</summary>

```bash
slice_filter='not (
  (binary_id(=kiana-mcp) & (
    test(=auth_provider::address_policy::tests::http_proxy_configuration_forwards_the_request) |
    test(=oauth::callback::tests::a_duplicate_state_is_rejected_synchronously) |
    test(=oauth::callback::tests::binding_an_occupied_fixed_port_reports_context_and_next_steps) |
    test(=oauth::callback::tests::candidate_pool_skips_occupied_ports_and_advertises_the_live_listener) |
    test(=oauth::callback::tests::close_closes_idle_connections_and_waits_for_in_flight_ones) |
    test(=oauth::callback::tests::close_rejects_pending_callbacks) |
    test(=oauth::callback::tests::close_waits_for_a_connection_that_only_started_its_request_line) |
    test(=oauth::callback::tests::connect_gets_no_response_and_never_reaches_the_handler) |
    test(=oauth::callback::tests::head_responses_have_no_content_length) |
    test(=oauth::callback::tests::localhost_redirect_reserves_each_supported_family_on_the_same_port) |
    test(=oauth::callback::tests::non_utf8_request_bytes_are_decoded_as_latin1) |
    test(=oauth::callback::tests::redirect_host_is_bracketed_when_it_contains_a_colon) |
    test(=oauth::callback::tests::redirect_url_defaults_to_127_0_0_1_and_callback) |
    test(=oauth::callback::tests::request_line_shapes_match_llhttp) |
    test(=oauth::callback::tests::request_target_forms_match_llhttp) |
    test(=oauth::callback::tests::the_second_close_reports_server_not_running) |
    test(=oauth::callback::tests::the_timeout_rejects_the_callback) |
    test(=oauth::callback::tests::unavailable_ipv6_loopback_falls_back_to_ipv4) |
    test(=oauth::callback::tests::unknown_method_tokens_get_the_node_parse_error)
  )) |
  (binary_id(=kiana-mcp::fetch) & (
    test(=explicit_accept_encoding_still_decodes_gzip_responses) |
    test(=non_ok_statuses_are_returned_not_raised) |
    test(=posts_json_and_reads_the_response) |
    test(=request_headers_use_native_defaults_and_allow_overrides) |
    test(=status_text_is_the_reason_phrase_from_the_status_line) |
    test(=timeout_and_cancellation_surface_as_errors) |
    test(=timeout_covers_response_body_reads)
  )) |
  (binary_id(=kiana-mcp::oauth) & (
    test(=asks_for_authorization_instead_of_refreshing_when_the_server_needs_more_scope) |
    test(=discovers_registers_authorizes_with_pkce_and_refreshes_on_401) |
    test(=exchanges_a_code_only_when_its_iss_parameter_names_the_authorization_server) |
    test(=registers_with_an_application_type_derived_from_the_redirect_uris_unless_one_is_set) |
    test(=rejects_a_response_on_another_path_than_the_expected_one) |
    test(=rejects_authorization_metadata_whose_issuer_does_not_match_discovery) |
    test(=rejects_non_http_authorization_endpoints_which_the_platform_url_handler_would_launch) |
    test(=renders_a_private_html_success_page_by_default) |
    test(=renders_pages_through_render_page) |
    test(=shares_one_refresh_between_concurrent_401s_when_refresh_tokens_rotate) |
    test(=stops_when_its_signal_aborts_without_falling_back_to_a_redirect) |
    test(=uses_a_configured_authorization_server_metadata_document_as_is)
  )) |
  (binary_id(=kiana-mcp::streamable_http) & (
    test(=a_203_challenge_with_nel_before_the_error_parameter_is_not_a_retryable_403) |
    test(=a_content_type_ending_in_nel_is_not_trimmed_like_javascript) |
    test(=a_get_stream_without_a_body_is_a_non_retryable_content_type_error) |
    test(=a_null_body_json_response_is_a_syntax_error_like_response_json) |
    test(=a_response_stream_without_a_body_is_an_unsupported_content_type_error) |
    test(=an_empty_protocol_version_omits_the_header_like_a_falsy_javascript_field) |
    test(=calls_fetch_without_a_receiver) |
    test(=classifies_an_expired_established_session) |
    test(=classifies_authentication_failures) |
    test(=closes_the_session_with_the_last_request_s_token_without_asking_the_auth_provider) |
    test(=closing_an_open_get_stream_emits_no_dropped_error) |
    test(=does_not_retry_a_401_when_the_provider_has_no_on_unauthorized_handler) |
    test(=does_not_retry_requests_that_were_cancelled_while_authorization_was_recovering) |
    test(=fails_a_request_whose_response_stream_ends_without_an_answer) |
    test(=fails_only_the_request_whose_sse_stream_breaks) |
    test(=handles_json_and_sse_responses_with_session_and_protocol_headers) |
    test(=hands_401_and_insufficient_scope_403_responses_to_the_auth_provider_with_the_rejected_token) |
    test(=header_order_and_replacement_match_the_whatwg_headers_layer) |
    test(=includes_the_response_body_in_http_errors) |
    test(=opens_the_get_stream_after_initialization_and_sends_last_event_id_only_when_resuming) |
    test(=reconnects_the_get_stream_after_it_drops) |
    test(=rejects_a_request_the_server_accepts_without_a_response) |
    test(=resumes_a_response_stream_the_server_closed_before_answering) |
    test(=start_and_send_failures_use_the_typescript_messages) |
    test(=unsupported_content_types_and_get_content_types_use_the_typescript_messages)
  ))
)'
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-mcp --test-threads 4 -E "$slice_filter"
```

</details>

## 改动范围及跨 crate 兼容性

本次改动限定在 `crates/kiana-mcp/**` 与本报告。执行前后的三个相关 Cargo 文件哈希一致，未执行 Git 写操作。生产路径的 JSON 序列化由 `kiana-json` 负责。

静态核对发现 `kiana-builtin-extensions` 中两项范围外测试仍逐字断言旧诊断。`mcp_command` 期待 `spawn … ENOENT`，`mcp_connections` 期待简写 `Invalid URL`。这些断言涉及有意更新的显示文本，属于后续跨 crate 验收项。[mcp_command.rs](../../../crates/kiana-builtin-extensions/tests/mcp_command.rs#L124)、[mcp_connections.rs](../../../crates/kiana-builtin-extensions/tests/mcp_connections.rs#L580)
