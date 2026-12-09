# W2-S3 结果报告

将原有 5,079 行的 `crates/kiana-mcp/src/oauth/flow.rs` 拆为 `flow/mod.rs` 和职责子模块。生产代码的函数体、签名、常量值和行为保持原样，最长生产子模块为 446 行。原模块说明正文保存在入口的块式 Rustdoc 文档中，每个源文件以两行简体中文 `//!` 开头。

## 子模块行数

| 文件 | 行数 | 职责 |
| --- | ---: | --- |
| `mod.rs` | 175 | 模块文档、声明与兼容重导出 |
| `adapter.rs` | 241 | 传输层认证适配、并发刷新与权限升级 |
| `authorization.rs` | 166 | PKCE 与授权跳转 URL |
| `client_auth.rs` | 158 | 客户端认证方式选择及凭据编码 |
| `orchestration.rs` | 446 | OAuth 主流程、分支调度与凭据失效重试 |
| `protocol_compat.rs` | 205 | 默认 HTTP 客户端、端点、URL 及 JavaScript 兼容工具 |
| `provider_contract.rs` | 184 | 凭据提供方接口和客户端标识文档 |
| `registration.rs` | 136 | 动态客户端注册 |
| `token.rs` | 310 | 令牌请求、授权码交换、刷新与权限范围 |
| `tests.rs` | 3,204 | 仅在 `cfg(test)` 下编译的原 45 个单元测试及其替身 |

## 兼容重导出

`flow/mod.rs` 显式重导出原有全部 31 个公开绑定，保留 `kiana_mcp::oauth::flow::*` 与 `crate::oauth::flow::*` 路径。外层 `oauth` 原有的 13 项重导出继续由原文件提供。

| 来源模块 | 原有公开绑定 |
| --- | --- |
| `adapter` | `adapt_oauth_provider` |
| `authorization` | `Pkce`、`StartAuthorizationOptions`、`StartAuthorizationResult`、`pkce`、`start_authorization` |
| `client_auth` | `ClientAuthMethod`、`apply_client_authentication`、`select_client_auth_method` |
| `orchestration` | `OAuthFlowOptions`、`OAuthFlowResult`、`authorize_mcp`、`run_flow` |
| `protocol_compat` | `application_type`、`loopback`、`search_params_set`、`secure_endpoint` |
| `provider_contract` | `AddClientAuthentication`、`CredentialKind`、`OAuthClientMetadataDocument`、`OAuthClientProvider` |
| `registration` | `RegisterClientOptions`、`register_client` |
| `token` | `ExchangeAuthorizationCodeOptions`、`RefreshAuthorizationOptions`、`TokenRequestOptions`、`exchange_authorization_code`、`refresh_authorization`、`step_up_scope`、`token_request`、`with_scope` |

## 工作树修复保留核对

拆分前执行了 `git diff -- crates/kiana-mcp/src/oauth/flow.rs`。原工作树差异为 18 个区块，新增 73 行、删除 11 行。搬移以磁盘上的 5,079 行原件为基线，其 SHA-256 为 `35576fbc8a155899e8d3c5df6816e85f35dd99cf7cbf9f158f53716d2ee6d881`。

| 原有本地修复 | 搬移后的落点 |
| --- | --- |
| `OAuthFlowOptions` 的授权码 `Debug` 脱敏 | `orchestration.rs` |
| `StartAuthorizationResult` 与 `Pkce` 的自定义 `Debug` 脱敏 | `authorization.rs` |
| 授权码、PKCE verifier、刷新令牌的 `Debug` 脱敏 | `token.rs` |
| `secure_endpoint` 只接受 HTTPS 与回环 HTTP | `protocol_compat.rs` |
| 授权跳转、令牌请求与动态注册保留远端目标校验 | `authorization.rs`、`token.rs`、`registration.rs` |
| 校验已缓存及新发现的授权服务器和元数据端点。在动态注册、换码、刷新、跳转时优先采用显式端点作为基址，缺省时使用授权服务器地址 | `orchestration.rs` |

逐段比对通过。生产条目与原件逐字节一致，跨子模块引用所需的 12 处 `pub(super)` 除外。单元测试保留 `oauth::flow::tests::` 路径、测试名称、替身和断言，移动时移除了外层缩进，并按格式检查调整 13 处换行或可选尾逗号。

`git status` 中 `callback.rs`、`discovery.rs`、`provider.rs` 和 `types.rs` 的修改在拆分前已经存在。本切片的文件变更限于原流程文件、替换模块及本报告。

## 指定验收命令与原始输出

六条命令均返回 0。编译检查和严格 Clippy 均未报告警告，97 个集成测试全部通过，格式差异数为 0。以下命令均在仓库根目录执行，Cargo 使用任务指定的增量环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-mcp/src/oauth/flow/*.rs`

退出码为 `0`。

```text
   241 crates/kiana-mcp/src/oauth/flow/adapter.rs
   166 crates/kiana-mcp/src/oauth/flow/authorization.rs
   158 crates/kiana-mcp/src/oauth/flow/client_auth.rs
   175 crates/kiana-mcp/src/oauth/flow/mod.rs
   446 crates/kiana-mcp/src/oauth/flow/orchestration.rs
   205 crates/kiana-mcp/src/oauth/flow/protocol_compat.rs
   184 crates/kiana-mcp/src/oauth/flow/provider_contract.rs
   136 crates/kiana-mcp/src/oauth/flow/registration.rs
  3204 crates/kiana-mcp/src/oauth/flow/tests.rs
   310 crates/kiana-mcp/src/oauth/flow/token.rs
  5225 总计
```

### 2. `cargo check -p kiana-mcp --all-targets`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 58s
```

### 3. `cargo clippy -p kiana-mcp --no-deps -- -D warnings -A clippy::should_implement_trait`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 08s
```

### 4. `cargo nextest run -p kiana-mcp --test oauth_core --test api_surface --test client --test-threads 4`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 3m 14s
────────────
 Nextest run ID e9efffb1-298f-4b14-8bac-a77981fa6c44 with nextest profile: default
    Starting 97 tests across 3 binaries
        PASS [   0.009s] ( 1/97) kiana-mcp::api_surface json_rpc_error_codes_match_the_typescript_object
        PASS [   0.009s] ( 2/97) kiana-mcp::api_surface http_error_names_status_and_messages_match_the_typescript_classes
        PASS [   0.009s] ( 3/97) kiana-mcp::api_surface exported_items_are_usable
        PASS [   0.011s] ( 4/97) kiana-mcp::api_surface mcp_error_names_and_messages_match_the_typescript_classes
        PASS [   0.008s] ( 5/97) kiana-mcp::api_surface protocol_constants_match_the_typescript_source
        PASS [   0.010s] ( 6/97) kiana-mcp::api_surface transport_and_client_defaults_match_the_typescript_source
        PASS [   0.013s] ( 7/97) kiana-mcp::client accepts_servers_that_answer_with_an_older_protocol_version
        PASS [   0.012s] ( 8/97) kiana-mcp::client answers_roots_list_and_dispatches_notifications
        PASS [   0.014s] ( 9/97) kiana-mcp::client accepts_structured_content_that_is_not_an_object
        PASS [   0.011s] (10/97) kiana-mcp::client auto_added_roots_capability_is_appended_last
        PASS [   0.026s] (11/97) kiana-mcp::client a_settled_request_does_not_cancel_its_dispatched_send
        PASS [   0.012s] (12/97) kiana-mcp::client cancelled_notification_send_failures_are_reported_to_error_listeners
        PASS [   0.013s] (13/97) kiana-mcp::client cancelled_reasons_default_to_abort_error_and_first_cancel_wins
        PASS [   0.018s] (14/97) kiana-mcp::client cancelled_notifications_match_every_typescript_reason_vector
        PASS [   0.011s] (15/97) kiana-mcp::client client_info_title_is_optional
        PASS [   0.020s] (16/97) kiana-mcp::client cancels_aborted_and_timed_out_requests
        PASS [   0.010s] (17/97) kiana-mcp::client close_is_idempotent
        PASS [   0.012s] (18/97) kiana-mcp::client close_does_not_overwrite_the_first_cancel_reason
        PASS [   0.012s] (19/97) kiana-mcp::client completed_server_requests_are_removed_from_incoming
        PASS [   0.013s] (20/97) kiana-mcp::client defaults_missing_tool_result_content_to_an_empty_list
        PASS [   0.011s] (21/97) kiana-mcp::client dropping_the_request_future_still_times_out_and_notifies_the_server
        PASS [   0.009s] (22/97) kiana-mcp::client explicit_capability_roots_values_are_not_overridden
        PASS [   0.017s] (23/97) kiana-mcp::client does_not_send_notifications_cancelled_for_a_timed_out_initialize
        PASS [   0.011s] (24/97) kiana-mcp::client explicit_null_optional_fields_survive_typed_results
        PASS [   0.011s] (25/97) kiana-mcp::client failing_roots_providers_produce_internal_error_responses
        PASS [   0.010s] (26/97) kiana-mcp::client handler_errors_become_json_rpc_error_responses
        PASS [   0.009s] (27/97) kiana-mcp::client initializes_the_connection_before_exposing_server_information
        PASS [   0.013s] (28/97) kiana-mcp::client handler_returning_null_is_serialized_as_an_empty_object
        PASS [   0.009s] (29/97) kiana-mcp::client listeners_added_during_dispatch_are_invoked
        PASS [   0.016s] (30/97) kiana-mcp::client lists_and_reads_resources
        PASS [   0.010s] (31/97) kiana-mcp::client notifications_require_a_connected_client
        PASS [   0.014s] (32/97) kiana-mcp::client non_object_params_are_spread_like_javascript
        PASS [   0.015s] (33/97) kiana-mcp::client nested_explicit_nulls_survive_typed_results
        PASS [   0.012s] (34/97) kiana-mcp::client notifies_close_listeners_once_when_the_transport_drops
        PASS [   0.010s] (35/97) kiana-mcp::client paginates_tools_and_preserves_protocol_tool_definitions
        PASS [   0.011s] (36/97) kiana-mcp::client overlapping_messages_are_classified_as_responses_first
        PASS [   0.010s] (37/97) kiana-mcp::client page_results_preserve_nested_nulls_and_drop_null_cursors
        PASS [   0.011s] (38/97) kiana-mcp::client progress_requests_carry_the_request_id_as_progress_token
        PASS [   0.012s] (39/97) kiana-mcp::client ping_handler_and_listener_errors_match_typescript
        PASS [   0.017s] (40/97) kiana-mcp::client progress_callbacks_receive_the_raw_params_object
        PASS [   0.010s] (41/97) kiana-mcp::client reports_transport_errors_without_failing_pending_requests
        PASS [   0.012s] (42/97) kiana-mcp::client renews_the_timeout_on_progress
        PASS [   0.011s] (43/97) kiana-mcp::client request_ids_are_not_consumed_by_early_failures
        PASS [   0.010s] (44/97) kiana-mcp::client requests_after_the_transport_dropped_fail_at_require_transport
        PASS [   0.011s] (45/97) kiana-mcp::client requests_are_sent_before_the_first_poll
        PASS [   0.014s] (46/97) kiana-mcp::client require_transport_messages_match_the_typescript_vectors
        PASS [   0.010s] (47/97) kiana-mcp::client returns_structured_tool_content_and_surfaces_json_rpc_errors
        PASS [   0.011s] (48/97) kiana-mcp::client roots_enable_the_roots_capability_only_when_unset
        PASS [   0.010s] (49/97) kiana-mcp::client server_requests_can_be_cancelled_by_the_server
        PASS [   0.011s] (50/97) kiana-mcp::client roots_provider_is_awaited_on_every_call
        PASS [   0.010s] (51/97) kiana-mcp::client stale_notification_disposers_clear_rebuilt_listener_sets
        PASS [   0.009s] (52/97) kiana-mcp::client throwing_error_listeners_during_close_abort_the_close_and_skip_the_transport
        PASS [   0.010s] (53/97) kiana-mcp::client success_response_send_failure_sends_an_internal_error_without_emitting
        PASS [   0.009s] (54/97) kiana-mcp::client throwing_error_listeners_escape_the_transport_close_dispatch
        PASS [   0.010s] (55/97) kiana-mcp::client unknown_server_requests_get_method_not_found
        PASS [   0.011s] (56/97) kiana-mcp::client timed_out_requests_consume_request_ids
        PASS [   0.011s] (57/97) kiana-mcp::oauth_core authorization_server_discovery_follows_a_protocol_relative_candidate
        PASS [   0.011s] (58/97) kiana-mcp::oauth_core authorization_server_discovery_reports_non_miss_failures
        PASS [   0.012s] (59/97) kiana-mcp::oauth_core authorization_server_discovery_propagates_network_type_errors
        PASS [   0.011s] (60/97) kiana-mcp::oauth_core authorization_server_discovery_returns_none_when_all_candidates_miss
        PASS [   0.013s] (61/97) kiana-mcp::oauth_core authorization_server_discovery_tries_candidates_in_order_and_skips_misses
        PASS [   0.014s] (62/97) kiana-mcp::oauth_core blob_and_file_url_semantics_match_the_typescript_golden_vectors
        PASS [   0.013s] (63/97) kiana-mcp::oauth_core discovery_urls_encode_a_caret_in_special_scheme_paths
        PASS [   0.012s] (64/97) kiana-mcp::oauth_core discovery_urls_match_the_typescript_golden_vectors
        PASS [   0.010s] (65/97) kiana-mcp::oauth_core issuer_validation_ignores_exactly_one_trailing_slash_and_can_be_skipped
        PASS [   0.012s] (66/97) kiana-mcp::oauth_core fetch_metadata_validates_headers_before_sending
        PASS [   0.016s] (67/97) kiana-mcp::oauth_core metadata_parsers_match_the_typescript_golden_vectors
        PASS [   0.016s] (68/97) kiana-mcp::oauth_core protected_resource_discovery_does_not_fall_back_for_the_root_path_or_explicit_urls
        PASS [   0.014s] (69/97) kiana-mcp::oauth_core protected_resource_discovery_headers_and_fallback
        PASS [   0.046s] (70/97) kiana-mcp::oauth_core parse_www_authenticate_matches_the_typescript_golden_vectors
        PASS [   0.054s] (71/97) kiana-mcp::oauth_core metadata_parsers_match_the_typescript_fuzz_vectors
        PASS [   0.011s] (72/97) kiana-mcp::oauth_core protected_resource_discovery_honours_the_cancellation_token
        PASS [   0.011s] (73/97) kiana-mcp::oauth_core protected_resource_discovery_keeps_a_double_slash_suffix
        PASS [   0.014s] (74/97) kiana-mcp::oauth_core protected_resource_discovery_propagates_parse_errors
        PASS [   0.009s] (75/97) kiana-mcp::oauth_core protected_resource_discovery_reports_non_ok_statuses
        PASS [   0.010s] (76/97) kiana-mcp::oauth_core protected_resource_discovery_uses_the_blob_origin_as_base
        PASS [   0.188s] (77/97) kiana-mcp::client pagination_errors_are_verbatim
        PASS [   0.010s] (78/97) kiana-mcp::oauth_core protected_resource_discovery_uses_the_path_suffix
        PASS [   0.010s] (79/97) kiana-mcp::oauth_core rejects_non_http_authorization_endpoints
        PASS [   0.011s] (80/97) kiana-mcp::oauth_core rejects_authorization_metadata_whose_issuer_does_not_match_discovery
        PASS [   0.009s] (81/97) kiana-mcp::oauth_core select_resource_rejects_metadata_without_a_usable_resource
        PASS [   0.010s] (82/97) kiana-mcp::oauth_core select_resource_matches_the_typescript_golden_vectors
        PASS [   0.009s] (83/97) kiana-mcp::oauth_core server_info_falls_back_to_the_origin_when_authorization_servers_is_empty
        PASS [   0.009s] (84/97) kiana-mcp::oauth_core server_info_falls_back_to_the_server_origin
        PASS [   0.010s] (85/97) kiana-mcp::oauth_core server_info_propagates_network_type_errors_from_resource_discovery
        PASS [   0.011s] (86/97) kiana-mcp::oauth_core server_info_keeps_the_ipv6_host_in_the_origin_fallback
        PASS [   0.010s] (87/97) kiana-mcp::oauth_core server_info_keeps_userinfo_in_the_origin_fallback
        PASS [   0.010s] (88/97) kiana-mcp::oauth_core server_info_queries_a_protocol_relative_advertised_issuer
        PASS [   0.012s] (89/97) kiana-mcp::oauth_core server_info_rejects_non_special_server_urls_with_a_type_error
        PASS [   0.012s] (90/97) kiana-mcp::oauth_core server_info_skips_resource_discovery_with_an_explicit_metadata_url
        PASS [   0.012s] (91/97) kiana-mcp::oauth_core server_info_reports_configured_metadata_document_failures
        PASS [   0.012s] (92/97) kiana-mcp::oauth_core server_info_swallows_a_non_json_metadata_body
        PASS [   0.011s] (93/97) kiana-mcp::oauth_core server_info_swallows_invalid_authorization_servers_entries
        PASS [   0.011s] (94/97) kiana-mcp::oauth_core server_info_uses_a_configured_metadata_document_as_is
        PASS [   0.012s] (95/97) kiana-mcp::oauth_core server_info_swallows_non_type_errors_from_resource_discovery
        PASS [   0.012s] (96/97) kiana-mcp::oauth_core server_info_uses_the_first_advertised_authorization_server
        PASS [   0.020s] (97/97) kiana-mcp::oauth_core url_normalization_matches_the_typescript_golden_vectors
────────────
     Summary [   0.367s] 97 tests run: 97 passed, 0 skipped
```

### 5. 格式差异计数

```bash
rustfmt --edition 2024 --check crates/kiana-mcp/src/oauth/flow/mod.rs 2>&1 | grep -c '^Diff in' || true
```

退出码为 `0`。

```text
0
```

### 6. `git status --short -- crates/kiana-mcp/src/oauth/`

退出码为 `0`。

```text
 M crates/kiana-mcp/src/oauth/callback.rs
 M crates/kiana-mcp/src/oauth/discovery.rs
 D crates/kiana-mcp/src/oauth/flow.rs
 M crates/kiana-mcp/src/oauth/provider.rs
 M crates/kiana-mcp/src/oauth/types.rs
?? crates/kiana-mcp/src/oauth/flow/
```

## 补充验收

45 个原流程单元测试全部通过。过滤器限定在 `oauth::flow::tests::`，其余 192 个库单测由过滤器跳过。回调 socket 测试由主控在 Gate 2 本机全量验收。

```bash
cargo nextest run -p kiana-mcp --lib -E 'test(oauth::flow::tests::)' --test-threads 4
```

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `test` profile [unoptimized] target(s) in 1m 52s
────────────
 Nextest run ID 7257992f-54dc-4c0d-bd66-e17b13a5d893 with nextest profile: default
    Starting 45 tests across 1 binary (192 tests skipped)
        PASS [   0.012s] ( 1/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_does_nothing_when_another_request_already_refreshed
        PASS [   0.012s] ( 2/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_completes_a_refresh_after_the_caller_is_dropped
        PASS [   0.012s] ( 3/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_asks_for_a_step_up_when_the_server_needs_more_scope
        PASS [   0.013s] ( 4/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_returns_the_access_token
        PASS [   0.012s] ( 5/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_a_failing_token_store_as_no_token
        PASS [   0.013s] ( 6/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_step_up_rejects_a_non_string_scope
        PASS [   0.012s] ( 7/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_treats_defined_non_string_tokens_as_current
        PASS [   0.009s] ( 8/45) kiana-mcp oauth::flow::tests::application_type_derives_native_from_custom_schemes_and_loopback
        PASS [   0.009s] ( 9/45) kiana-mcp oauth::flow::tests::apply_client_authentication_coerces_non_string_credentials_like_js
        PASS [   0.009s] (10/45) kiana-mcp oauth::flow::tests::apply_client_authentication_writes_basic_headers_and_form_fields
        PASS [   0.009s] (11/45) kiana-mcp oauth::flow::tests::loopback_matches_the_typescript_hostnames
        PASS [   0.009s] (12/45) kiana-mcp oauth::flow::tests::pkce_derives_the_challenge_from_the_verifier
        PASS [   0.034s] (13/45) kiana-mcp oauth::flow::tests::adapt_oauth_provider_shares_one_refresh_between_concurrent_401s
        PASS [   0.013s] (14/45) kiana-mcp oauth::flow::tests::authorize_mcp_retries_once_after_invalidating_credentials
        PASS [   0.011s] (15/45) kiana-mcp oauth::flow::tests::refresh_authorization_lets_the_server_rotate_the_refresh_token
        PASS [   0.013s] (16/45) kiana-mcp oauth::flow::tests::register_client_builds_the_dynamic_registration_body
        PASS [   0.011s] (17/45) kiana-mcp oauth::flow::tests::register_client_derives_application_type_from_the_redirect_uris
        PASS [   0.012s] (18/45) kiana-mcp oauth::flow::tests::register_client_follows_js_coercion_for_the_endpoint
        PASS [   0.010s] (19/45) kiana-mcp oauth::flow::tests::register_client_reports_non_array_redirect_uris_like_js
        PASS [   0.010s] (20/45) kiana-mcp oauth::flow::tests::register_client_reports_registration_failures
        PASS [   0.014s] (21/45) kiana-mcp oauth::flow::tests::register_client_serializes_the_body_like_json_stringify
        PASS [   0.017s] (22/45) kiana-mcp oauth::flow::tests::run_flow_discovers_registers_and_redirects
        PASS [   0.014s] (23/45) kiana-mcp oauth::flow::tests::run_flow_falls_back_when_saving_refreshed_tokens_fails
        PASS [   0.017s] (24/45) kiana-mcp oauth::flow::tests::run_flow_exchanges_a_code_only_when_iss_matches
        PASS [   0.027s] (25/45) kiana-mcp oauth::flow::tests::run_flow_falls_through_scope_sources_like_the_or_operator
        PASS [   0.019s] (26/45) kiana-mcp oauth::flow::tests::run_flow_refreshes_with_a_truthy_non_string_refresh_token
        PASS [   0.025s] (27/45) kiana-mcp oauth::flow::tests::run_flow_refreshes_and_falls_back_per_the_error_rules
        PASS [   0.023s] (28/45) kiana-mcp oauth::flow::tests::run_flow_reports_missing_or_unpersistable_client_information
        PASS [   0.016s] (29/45) kiana-mcp oauth::flow::tests::run_flow_stops_when_the_signal_aborts_without_redirecting
        PASS [   0.014s] (30/45) kiana-mcp oauth::flow::tests::run_flow_treats_a_non_boolean_iss_flag_as_truthy
        PASS [   0.015s] (31/45) kiana-mcp oauth::flow::tests::run_flow_uses_a_client_metadata_document_as_the_client_id
        PASS [   0.016s] (32/45) kiana-mcp oauth::flow::tests::run_flow_uses_a_configured_metadata_document_without_caching_discovery
        PASS [   0.013s] (33/45) kiana-mcp oauth::flow::tests::search_params_set_replaces_in_place_and_reencodes_the_query
        PASS [   0.014s] (34/45) kiana-mcp oauth::flow::tests::secure_endpoint_allows_https_and_loopback_http
        PASS [   0.015s] (35/45) kiana-mcp oauth::flow::tests::select_client_auth_method_prefers_the_hint_then_the_supported_list
        PASS [   0.016s] (36/45) kiana-mcp oauth::flow::tests::start_authorization_defaults_to_the_authorize_path
        PASS [   0.013s] (37/45) kiana-mcp oauth::flow::tests::start_authorization_follows_js_coercion_for_malformed_metadata
        PASS [   0.017s] (38/45) kiana-mcp oauth::flow::tests::start_authorization_orders_parameters_like_url_search_params
        PASS [   0.015s] (39/45) kiana-mcp oauth::flow::tests::start_authorization_rejects_unsupported_servers_and_non_http_endpoints
        PASS [   0.014s] (40/45) kiana-mcp oauth::flow::tests::step_up_scope_matches_the_typescript_vectors
        PASS [   0.014s] (41/45) kiana-mcp oauth::flow::tests::token_request_follows_js_coercion_for_malformed_metadata
        PASS [   0.013s] (42/45) kiana-mcp oauth::flow::tests::token_request_prefers_the_body_error_over_the_status
        PASS [   0.011s] (43/45) kiana-mcp oauth::flow::tests::token_request_rejects_insecure_endpoints_and_missing_basic_secrets
        PASS [   0.011s] (44/45) kiana-mcp oauth::flow::tests::token_request_sends_form_encoded_bodies_with_client_authentication
        PASS [   0.011s] (45/45) kiana-mcp oauth::flow::tests::with_scope_appends_only_a_missing_truthy_scope
────────────
     Summary [   0.167s] 45 tests run: 45 passed, 192 skipped
```

Rustdoc 构建无警告，已确认流程入口页面包含原模块说明与公开流程链接。

```bash
cargo doc -p kiana-mcp --no-deps
```

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
 Documenting kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 42s
   Generated /data/cargo-target/doc/kiana_mcp/index.html
```
