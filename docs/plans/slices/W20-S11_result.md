# W20-S11 验收结果

## 整改结果

- **GAP-03**　HTTP 传输错误提供结构化分类，涵盖 DNS、TLS 证书及握手、代理连接及认证、连接拒绝或重置、超时等场景。文案包含原因、端点和下一步排查动作，例如检查 `HTTP_PROXY`、信任企业 CA 或启动本地模型服务。端点仅保留协议、主机和端口。请求头、API Key、URL 账密、路径、查询参数及片段不会进入这套传输诊断。主要适配器保留诊断并依据分类判断是否重试。
- **GAP-05**　CLI 帮助改用 `kiana-ai` 命令。终端读取密钥和手工粘贴的 OAuth 授权码时关闭回显。`auth.json` 错误包含行列号或根字段提示，原始内容保持隐藏。沿用当前工作目录的凭据路径，保存前重新读取并校验，使用原子替换，Unix 写入权限为 `0600`。
- **GAP-06**　OpenAI Responses 和 Codex 将详细度告警随回复的结构化诊断返回，按会话去重，隐藏无效配置的原值。合法 CLI 输出保留了明确的 `cpo-allow` 理由。
- **GAP-07**　Gemini 优先使用 `GEMINI_API_KEY`，缺省时使用 `GOOGLE_API_KEY`，鉴权结果记录选中的变量名。Vertex 保留 `GOOGLE_APPLICATION_CREDENTIALS` 优先级，Windows 默认路径为 `%APPDATA%\gcloud\application_default_credentials.json`。本次未新增 `KIANA_*` 环境变量。
- **GAP-10**　估算器按 Unicode 码位分别处理汉字、假名、韩文、Emoji、ASCII 文本及代码标点。常见汉字采用保守的 1.6 token/字，ASCII 正文沿用约 3.5 字符/token，服务商已上报的用量仍优先。4 万汉字的固定样例由约 11,429 token 提升至 64,000 token，回归测试确认预检可以识别超窗。这是预算估算，未用真实服务商分词器校准。
- **CPO 整改**　更新了模型目录、工具参数校验、流式协议和 OAuth 等路径的移植残留诊断。切片开始时 `crates/kiana-ai/` 有 40 处严格扫描命中，最终为 **0**。

实现依据见 [任务](W20-S11_task.md)、[产品评审](../../../reports/crate-pm-audit/kiana-ai.md)及 [主 PRD §15.2、§15.4](../../specs/KIANA_MASTER_PRD_v2.md)。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-ai -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-ai --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ai --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
python3 scripts/check_cpo_redlines.py --check --strict --json
```

| 验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-ai -- --check` | `0` | 通过 |
| `cargo clippy -p kiana-ai --all-targets -- -D warnings` | `0` | 通过 |
| `cargo nextest run -p kiana-ai --test-threads 4` | `100` | 运行 2,185 项，2,035 项通过，150 项受回环 TCP 权限限制而失败，另有 341 项被原有测试配置跳过 |
| `check_wasm_portability.py --strict-all` | `0` | 7/7 个 crate 通过，0 blockers |
| `check_architecture.py --check-ratchet --check-serde` | `1` | Serde 通过。`kiana-ai` Ratchet 零命中。全仓 Ratchet 有 13 项超限，分布为 `kiana-headless-protocol` 2 项、`kiana-sandbox` 5 项、`kiana-tui` 6 项 |
| `check_cpo_redlines.py --check` | `0` | 通过，无新增违规 |
| `check_cpo_redlines.py --check --strict --json` | `1` | `crates/kiana-ai/` **0 项**，全仓其它路径仍有 115 项 |
| 上述 Nextest 命令加精确排除过滤器 | `0` | 2,035 项全部通过。通过集合与全量运行一致，共 491 项跳过，含 150 项回环受限用例 |

指定验收尚未全部通过。全仓 Ratchet 超限位于切片可改范围之外。Linux PTY 回归验证了手工 OAuth 授权码无回显和终端回显恢复。Windows 控制台模块完成了单独交叉编译，Windows 原生控制台、实际 ADC 登录和宿主机 Ctrl+C 恢复尚待验证。

## 回环网络受限用例

沙箱禁止创建 IPv4 和 IPv6 TCP 套接字，返回 `EPERM`。其中 142 项直接显示权限错误。另有 8 项在监听失败后未收到 OAuth 授权链接。下列过滤器用二进制和完整用例名精确定位 150 项受影响测试，可在允许回环的宿主机复跑。沙箱复跑使用同一过滤器的取反表达式。

<details>
<summary>展开 150 项用例及宿主机复跑命令</summary>

```bash
loopback_filter='(
  (binary_id(=kiana-ai) & (
    test(=api::openai_codex_responses::tests::caches_the_replacement_connection_after_an_expired_entry) |
    test(=auth::oauth::openai_chatgpt::tests::close_all_connections_drops_idle_connections) |
    test(=http::reqwest_client::tests::a_broken_compressed_body_ends_with_terminated) |
    test(=http::reqwest_client::tests::an_already_cancelled_signal_fails_before_dialling) |
    test(=http::reqwest_client::tests::cancellation_after_headers_returns_the_abort_error) |
    test(=http::reqwest_client::tests::cancellation_keeps_the_abort_error_through_a_decoder) |
    test(=http::reqwest_client::tests::cancellation_returns_the_aborted_message) |
    test(=http::reqwest_client::tests::deflate_and_brotli_truncation_is_lenient_but_zstd_is_not) |
    test(=http::reqwest_client::tests::deflate_bodies_are_sniffed_between_zlib_and_raw) |
    test(=http::reqwest_client::tests::empty_body_and_no_headers_are_sent_as_is) |
    test(=http::reqwest_client::tests::gzip_bodies_are_decoded_and_the_headers_are_preserved) |
    test(=http::reqwest_client::tests::gzip_concatenated_members_are_all_decoded) |
    test(=http::reqwest_client::tests::gzip_truncated_header_is_a_lenient_end) |
    test(=http::reqwest_client::tests::gzip_with_a_corrupt_trailer_checksum_fails_with_terminated) |
    test(=http::reqwest_client::tests::gzip_with_a_truncated_trailer_still_succeeds_like_undici) |
    test(=http::reqwest_client::tests::gzip_with_trailing_garbage_fails_with_terminated) |
    test(=http::reqwest_client::tests::malformed_chunked_body_reports_terminated) |
    test(=http::reqwest_client::tests::more_than_five_content_encodings_is_rejected) |
    test(=http::reqwest_client::tests::no_content_responses_are_not_decoded) |
    test(=http::reqwest_client::tests::non_2xx_is_not_an_error_so_providers_can_read_the_error_body) |
    test(=http::reqwest_client::tests::read_timeout_client_preserves_fetch_content_decoding) |
    test(=http::reqwest_client::tests::read_timeout_stops_an_idle_sse_body_after_headers) |
    test(=http::reqwest_client::tests::requests_carry_the_node_default_headers) |
    test(=http::reqwest_client::tests::response_headers_decode_values_as_latin1) |
    test(=http::reqwest_client::tests::response_headers_follow_the_whatwg_headers_record_shape) |
    test(=http::reqwest_client::tests::sends_method_url_headers_and_body) |
    test(=http::reqwest_client::tests::timeout_also_covers_reading_the_body) |
    test(=http::reqwest_client::tests::timeout_covers_waiting_for_headers) |
    test(=http::reqwest_client::tests::truncated_plain_body_reports_terminated) |
    test(=http::reqwest_client::tests::unknown_content_encodings_pass_the_bytes_through_unchanged) |
    test(=http::reqwest_error::tests::connection_refusal_identifies_local_service_without_disclosing_credentials)
  )) |
  (binary_id(=kiana-ai::anthropic_oauth) & (
    test(=completes_login_through_the_browser_callback_and_shows_the_sign_in_page) |
    test(=falls_back_to_a_free_callback_port_when_the_preferred_port_cannot_be_bound)
  )) |
  (binary_id(=kiana-ai::bedrock_credential_chain) & (
    test(=assumes_a_role_using_source_profile_credentials) |
    test(=assumes_a_role_with_a_web_identity_token_from_the_profile) |
    test(=falls_back_to_the_ec2_instance_metadata_service) |
    test(=reads_credentials_and_region_from_the_selected_profile) |
    test(=reads_credentials_from_a_profile_credential_process) |
    test(=reports_could_not_load_credentials_from_any_providers) |
    test(=resolves_static_credentials_from_the_default_profile) |
    test(=uses_ecs_container_credentials_from_the_full_uri_with_an_authorization_token)
  )) |
  (binary_id(=kiana-ai::bedrock_http_error_shapes) & (
    test(=a_body_field_is_copied_onto_the_exception_and_surfaced_with_the_status) |
    test(=an_error_object_is_stringified_and_surfaced_with_the_status) |
    test(=empty_body_maps_to_the_synthetic_unknown_exception) |
    test(=empty_message_falls_back_to_unknown_error) |
    test(=html_body_becomes_a_syntax_error_with_the_deserialization_hint) |
    test(=json_null_maps_to_the_synthetic_unknown_exception) |
    test(=json_string_maps_to_the_synthetic_unknown_exception) |
    test(=the_body_type_field_is_sanitized_into_the_error_code) |
    test(=the_errortype_header_is_sanitized_and_picks_the_human_prefix) |
    test(=the_request_id_header_lands_in_the_diagnostic_only)
  )) |
  (binary_id(=kiana-ai::bedrock_request_body) & (
    test(=model_id_is_only_bound_to_the_url_not_the_request_body)
  )) |
  (binary_id(=kiana-ai::bedrock_response_headers) & (
    test(=forwards_raw_response_headers_to_on_response)
  )) |
  (binary_id(=kiana-ai::bedrock_retry) & (
    test(=a_500_html_body_is_retried_as_transient_and_keeps_the_syntax_error_text) |
    test(=a_retry_can_turn_a_throttle_into_a_successful_stream) |
    test(=an_invalid_max_attempts_env_fails_before_sending_like_the_sdk) |
    test(=aws_max_attempts_one_disables_retries) |
    test(=client_errors_are_not_retried) |
    test(=throttling_429_is_retried_three_times) |
    test(=transient_500_is_retried_three_times) |
    test(=transport_failures_are_retried_like_transient_errors)
  )) |
  (binary_id(=kiana-ai::bedrock_stream_errors) & (
    test(=first_frame_error_gets_the_hint_and_does_not_call_on_response) |
    test(=first_frame_modeled_exception_has_no_hint_and_no_metadata) |
    test(=first_frame_unknown_exception_is_a_plain_error_with_the_raw_payload) |
    test(=midstream_error_frame_has_no_hint_and_keeps_the_fallback_request_id) |
    test(=midstream_invalid_exception_json_has_no_hint) |
    test(=midstream_modeled_exception_keeps_only_the_fallback_request_id) |
    test(=unknown_event_types_are_skipped_without_reaching_the_callback)
  )) |
  (binary_id(=kiana-ai::google_raw_stop_reason) & (
    test(=accepts_lone_surrogate_escapes_in_streamed_chunks) |
    test(=forwards_each_sdk_chunk_in_order_before_normalizing_it) |
    test(=maps_stop_with_a_tool_call_to_tool_use) |
    test(=preserves_max_tokens_with_a_tool_call_as_length) |
    test(=preserves_raw_gemini_finish_reasons_for_errors) |
    test(=preserves_raw_vertex_finish_reasons_for_errors) |
    test(=uses_pis_user_agent_and_lets_explicit_headers_override_it)
  )) |
  (binary_id(=kiana-ai::kiana_messages) & (
    test(=a_done_event_with_a_partial_rewrite_object_is_still_honored) |
    test(=a_toolcall_end_event_without_a_tool_call_payload_is_still_honored) |
    test(=accepts_lone_surrogate_escapes_like_json_parse) |
    test(=appends_debug_one_and_reports_response_headers_via_on_response) |
    test(=errors_when_the_stream_ends_without_a_terminal_event) |
    test(=forwards_parsed_wire_events_in_order_before_converting_them) |
    test(=propagates_server_sent_error_events) |
    test(=streams_text_and_tool_calls_and_resolves_the_terminal_message) |
    test(=surfaces_backend_error_responses_with_diagnostics) |
    test(=unknown_event_types_do_not_drop_or_break_the_stream)
  )) |
  (binary_id(=kiana-ai::mistral_raw_stop_reason) & (
    test(=preserves_raw_mistral_finish_reasons_for_provider_error_stops) |
    test(=preserves_raw_mistral_finish_reasons_for_successful_stops) |
    test(=treats_unknown_mistral_finish_reasons_as_provider_error_stops)
  )) |
  (binary_id(=kiana-ai::oauth_callback_server) & (
    test(=binds_only_the_first_resolved_address_for_a_hostname) |
    test(=clamps_huge_timeouts_like_set_timeout) |
    test(=completes_only_the_first_callback) |
    test(=fails_instead_of_picking_another_port_when_the_requested_port_is_taken) |
    test(=idle_callback_connection_is_closed_at_read_deadline) |
    test(=ignores_stray_requests_and_resolves_with_the_completed_code) |
    test(=propagates_manual_prompt_failures) |
    test(=propagates_the_manual_prompt_error_when_the_callback_was_cancelled) |
    test(=rejects_the_wait_on_abort_and_on_timeout) |
    test(=rejects_the_wait_when_the_provider_redirects_with_an_error) |
    test(=reports_non_eaddrinuse_bind_failures_with_node_error_shape) |
    test(=resolves_with_undefined_after_cancel) |
    test(=returns_pasted_input_and_stops_waiting_for_the_browser) |
    test(=returns_the_browser_callback_and_aborts_the_manual_prompt) |
    test(=returns_the_callback_value_even_when_the_manual_prompt_fails_immediately) |
    test(=shows_completion_failures_on_the_page_and_rejects_the_wait) |
    test(=uses_the_redirect_host_and_skips_the_state_check_when_none_is_expected)
  )) |
  (binary_id(=kiana-ai::openai_chatgpt_oauth) & (
    test(=closes_preconnected_sockets_when_login_settles) |
    test(=registers_a_user_owned_client_and_stores_its_issued_id_and_granted_scopes) |
    test(=rejects_a_token_response_that_did_not_grant_direct_token_use) |
    test(=rejects_registration_without_an_issued_client_id) |
    test(=reports_the_fixed_port_when_it_is_in_use) |
    test(=uses_the_apps_agent_name_as_the_name_hint)
  )) |
  (binary_id(=kiana-ai::openai_codex_oauth) & (
    test(=falls_back_to_the_pasted_redirect_url_when_the_fixed_callback_port_is_taken)
  )) |
  (binary_id(=kiana-ai::openai_codex_stream) & (
    test(=closes_one_shot_websockets_when_cache_retention_is_none) |
    test(=errors_when_a_websocket_is_idle_after_the_stream_started) |
    test(=falls_back_to_sse_when_a_websocket_is_idle_before_the_first_event) |
    test(=falls_back_to_sse_when_websocket_connect_does_not_open_before_the_connect_timeout) |
    test(=forwards_auto_transport_and_raw_provider_events_from_stream_simple) |
    test(=ignores_empty_websocket_frames) |
    test(=reconnects_once_when_the_websocket_connection_limit_is_reached_before_output) |
    test(=recovers_a_missing_cached_websocket_continuation_via_sse) |
    test(=recovers_a_missing_cached_websocket_continuation_via_websocket) |
    test(=releases_the_websocket_cache_entry_when_sending_the_request_fails) |
    test(=reports_json_null_websocket_frames_as_protocol_errors) |
    test(=scopes_cached_websockets_to_the_authenticated_account) |
    test(=sends_only_response_input_deltas_in_websocket_cached_mode) |
    test(=streams_websocket_responses)
  )) |
  (binary_id(=kiana-ai::openai_sdk_transport_semantics) & (
    test(=azure_does_not_follow_redirects_and_keeps_the_api_key_local) |
    test(=completions_keeps_streaming_after_timeout_ms_elapsed) |
    test(=responses_keeps_streaming_after_timeout_ms_elapsed)
  )) |
  (binary_id(=kiana-ai::openrouter_oauth) & (
    test(=accepts_a_bare_authorization_code_from_the_manual_prompt) |
    test(=accepts_a_pasted_query_string_with_a_leading_question_mark) |
    test(=allows_only_one_token_exchange_for_a_callback) |
    test(=closes_the_pending_callback_when_login_is_cancelled) |
    test(=empty_error_details_do_not_add_a_suffix) |
    test(=fails_login_when_the_manual_prompt_is_cancelled) |
    test(=mints_a_key_from_a_pasted_redirect_url_when_the_loopback_callback_never_arrives) |
    test(=rejects_a_successful_response_that_does_not_contain_a_key) |
    test(=rejects_empty_manual_input_without_exchanging_a_code) |
    test(=reports_token_exchange_failures_through_both_the_callback_page_and_login) |
    test(=runs_pkce_on_a_one_shot_loopback_callback_and_exchanges_the_code_for_a_permanent_api_key) |
    test(=uses_the_configured_oauth_callback_host)
  )) |
  (binary_id(=kiana-ai::openrouter_user_models) & (
    test(=keeps_only_the_keys_chat_models_with_the_keys_limits_and_prices) |
    test(=keeps_the_catalog_cost_for_falsy_pricing_values) |
    test(=returns_the_catalog_unchanged_when_the_endpoint_rejects_the_key_or_is_missing)
  )) |
  (binary_id(=kiana-ai::provider_error_body_passthrough) & (
    test(=surfaces_the_http_body_reason_instead_of_the_opaque_sdk_message)
  )) |
  (binary_id(=kiana-ai::provider_error_body_regression) & (
    test(=bedrock_http_403_surfaces_the_gateway_body_instead_of_unknown_unknown_error) |
    test(=bedrock_http_validation_error_preserves_the_sdk_validation_message)
  )) |
  (binary_id(=kiana-ai::radius_oauth) & (
    test(=exchanges_the_browser_callback_code_before_showing_the_sign_in_page)
  )) |
  (binary_id(=kiana-ai::radius_provider) & (
    test(=exposes_no_models_when_the_organization_disabled_all_of_them) |
    test(=replaces_the_static_public_catalog_with_refreshed_models)
  ))
)'
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ai --test-threads 4 -E "$loopback_filter"
```

</details>

## 修改范围

仓库改动限于 `crates/kiana-ai/**` 和本报告。根目录与 `kiana-ai` 的两个 `Cargo.toml` 及 `Cargo.lock` 的 SHA-256 在执行前后相同。未执行 Git 写操作。生产及 wire 路径继续使用 `kiana-json`。
