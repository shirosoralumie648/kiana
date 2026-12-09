# W16-S8 执行结果

2026 年 12 月 3 日（北京时间）。已完整阅读切片任务和 `reports/crate-gap-audit/kiana-ext-api.md`，完成 `kiana-ext-api` 内的能力门控、危险审批回退、结构化错误和可选事件补丁契约。生产加载器、TUI 装饰器和事件派发器的接线受单 crate 范围以及下游编译兼容要求限制。两项 P0 仍不能按生产路径清零。

## 实现与回归覆盖

| 审计项 | 实现 | 回归覆盖 |
| --- | --- | --- |
| `EXTAPI-001` | `ExtensionCapabilityManifest` 为扩展申请声明，`ExtensionCapabilities` 表示能力及上限。缺省声明的布尔能力全关闭，路径与主机列表为空，内存页、fuel 和超时上限均为零。项目扩展适用同一默认值。`check_capability` 校验宿主批准的能力、规范路径组成、精确主机和资源上限。`CapabilityCheckedExtensionApi` 在转发敏感操作前检查授权，限制 shell 超时，并让事件回调只收到事件数据。 | 缺省和部分清单、未知字段、读写目录隔离、精确主机匹配、预算上限、先检查再调用宿主、未绑定上下文、敏感订阅及 stdio MCP 注册门控。 |
| `EXTAPI-002` | 危险卡在通用选择器中把 `Reject` 放在首项。`permission_card_with_options` 支持取消和整个流程的超时，向选择和输入子对话框传递信号。装饰器可通过对象安全的 `dialog_delegate` 转发 `plan_approval`、`ask_user`、`permission_card` 及其带选项入口。 | 危险卡焦点、展示前取消、主菜单及两个后续阶段的取消、超时后向子对话框发出关闭信号，以及测试装饰器对请求、选项和结果的完整转发。 |
| `EXTAPI-003` | 公开 `thiserror` 错误类型 `ExtensionApiError`，包含 `StaleInstance`、`NotInitialized`、`InvalidSchema`、`DuplicateRegistration`、`CapabilityDenied` 和 `Serialization`。新边界使用结构化错误报告授权、初始化和无效订阅错误，JSON 转换错误保留原始错误链。 | 可按变体匹配授权拒绝及初始化错误，清单解析错误可追溯到原始 serde 错误。 |
| `EXTAPI-004` | 新增 `ToolCallEventResultWithPatch` 和 `BeforeAgentStartEventResultWithPatch`。可选 `updated_input` 和 `system_prompt_options` 分别整体替换原入参对象和归一化提示选项。两字段默认 `None` 且序列化时省略，旧结构体仍可用原来的字段字面量构造。 | 旧 JSON 读取与等价输出、缺省字段省略、显式补丁往返及无效输入类型。 |

## 生产接线与兼容边界

- Rust 加载器仍直接交付 `LoaderExtensionApi`，JS 使用独立的 `exec` 绑定。新门控需要宿主在交付 API、执行进程、访问文件、连接网络和应用运行时预算时接入。旧执行和注册错误继续遵循现有实现。 [Rust 加载入口](../../../crates/kiana-extensions/src/loader/load_single.rs#L256) · [JS 执行绑定](../../../crates/kiana-extensions/src/loader/host_actions.rs#L200)
- 生产 `UiPromptContext` 在 `kiana-extensions` 内包装真实 UI，当前 trait 实现没有提供对话委托。它走通用审批回退时会采用危险卡默认拒绝的顺序，真实 TUI 审批组件与提问、计划审批的转发仍需宿主接线。本次转发回归验证的是契约层的测试装饰器。 [生产包装入口](../../../crates/kiana-extensions/src/runner/mod.rs#L1632) · [生产装饰器](../../../crates/kiana-extensions/src/runner/ui_prompt.rs#L559)
- 下游使用全字段结构体字面量及 `ExtensionEventResult` 的穷尽匹配。直接往旧结构体增加可选字段或往结果枚举添加变体都会破坏现有源码编译，因此本次选用兼容的结果类型。生产派发器仍需读取并应用新补丁。 [下游字面量](../../../crates/kiana-builtin-extensions/src/mcp/index/install.rs#L146) · [结果转换](../../../crates/kiana-extensions/src/runner/dispatch.rs#L858) · [JS 派发](../../../crates/kiana-extensions/js/dispatch.js#L575)

## 文件范围与架构基线

编辑范围为 `crates/kiana-ext-api` 和本报告。保留了工作区原有的 UI 工厂类型和 JSON 输出调整。未执行 Git 写命令。任务开始时和验收后的根 `Cargo.toml`、`Cargo.lock` SHA-256 分别一致。新增代码沿用现有依赖，未引入 `serde_json::to_string` 调用。

| 生产源文件 | 生产行数 | 最长函数行数 | 适用上限（生产行数 / 函数行数） |
| --- | ---: | ---: | ---: |
| `lib.rs` | 156 | 0 | 600 / 120 |
| `events.rs` | 3,667 | 61 | 3,695 / 61 |
| `ui.rs` | 837 | 56 | 879 / 80 |
| `capabilities.rs` | 151 | 39 | 240 / 120 |
| `capability_boundary.rs` | 232 | 46 | 600 / 120 |
| `error.rs` | 25 | 0 | 600 / 120 |
| `events/result_patches.rs` | 89 | 9 | 600 / 120 |
| `ui/permission_card.rs` | 115 | 34 | 600 / 120 |

## 验收命令与原始输出

验收环境为 Linux x86_64、Cargo 1.99.1、cargo-nextest 0.9.151。本切片修改完成后执行的五条指定命令均退出 0。工作区发生并行变动后的架构复验结果也记录在本节。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### `cargo fmt -p kiana-ext-api -- --check`

退出码 0。

标准输出和标准错误均为空。

### `cargo check -p kiana-ext-api --all-targets`

退出码 0。

```text
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.59s
```

### `cargo clippy -p kiana-ext-api --lib --bins --no-deps -- -D warnings`

退出码 0。

```text
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.46s
```

### `cargo nextest run -p kiana-ext-api --test-threads 4`

退出码 0。

<details>
<summary>展开 Nextest 原始输出</summary>

```text
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Finished `test` profile [unoptimized] target(s) in 10.54s
────────────
 Nextest run ID da64fbaf-0b76-4328-8971-88a6862e54de with nextest profile: default
    Starting 97 tests across 11 binaries
        PASS [   0.009s] ( 1/97) kiana-ext-api::ask_user_contract ask_user_wire_fields_are_camel_case
        PASS [   0.009s] ( 2/97) kiana-ext-api::ask_user_contract ask_user_default_fails_closed_on_first_poll
        PASS [   0.009s] ( 3/97) kiana-ext-api::capability_contract granted_paths_distinguish_read_write_and_path_components
        PASS [   0.010s] ( 4/97) kiana-ext-api::capability_contract granted_hosts_are_exact_and_budgets_have_positive_limits
        PASS [   0.008s] ( 5/97) kiana-ext-api::context_contract context_traits_are_fully_implementable_with_eighteen_plus_members
        PASS [   0.009s] ( 6/97) kiana-ext-api::capability_contract missing_manifest_grants_nothing
        PASS [   0.009s] ( 7/97) kiana-ext-api::capability_contract manifest_typos_fail_and_serialization_keeps_the_original_error
        PASS [   0.010s] ( 8/97) kiana-ext-api::event_guards before_agent_start_dispatches_on_message_type
        PASS [   0.009s] ( 9/97) kiana-ext-api::event_guards event_kind_all_matches_ts_on_overload_order
        PASS [   0.011s] (10/97) kiana-ext-api::event_guards before_agent_start_unknown_message_type_is_error
        PASS [   0.011s] (11/97) kiana-ext-api::event_guards custom_result_with_builtin_name_is_matched_by_string
        PASS [   0.010s] (12/97) kiana-ext-api::event_guards event_kind_all_names_are_unique_and_round_trip
        PASS [   0.011s] (13/97) kiana-ext-api::event_guards event_kind_parse_unknown_reports_exact_message
        PASS [   0.012s] (14/97) kiana-ext-api::event_guards extension_event_kind_matches_serialized_type
        PASS [   0.011s] (15/97) kiana-ext-api::event_guards tool_call_dispatch_selects_variant
        PASS [   0.018s] (16/97) kiana-ext-api::event_guards result_guards_match_exactly_their_own_tool
        PASS [   0.012s] (17/97) kiana-ext-api::event_guards tool_call_event_type_compares_tool_name_string
        PASS [   0.012s] (18/97) kiana-ext-api::event_result_patches agent_start_patch_preserves_legacy_section_deletions
        PASS [   0.015s] (19/97) kiana-ext-api::event_guards tool_result_dispatch_selects_variant
        PASS [   0.010s] (20/97) kiana-ext-api::event_result_patches tool_call_patch_preserves_the_legacy_result_and_wire_shape
        PASS [   0.012s] (21/97) kiana-ext-api::js_number_contracts context_usage_writes_null_percent
        PASS [   0.015s] (22/97) kiana-ext-api::js_number_contracts cache_warming_costs_use_js_number_text
        PASS [   0.013s] (23/97) kiana-ext-api::js_number_contracts fractional_limit_notices_use_js_number_text
        PASS [   0.014s] (24/97) kiana-ext-api::js_number_contracts js_number_specials_match_json_stringify
        PASS [   0.010s] (25/97) kiana-ext-api::js_number_contracts js_number_vectors_match_ts_json_stringify
        PASS [   0.011s] (26/97) kiana-ext-api::js_number_contracts provider_chat_type_is_literal_chat
        PASS [   0.011s] (27/97) kiana-ext-api::js_number_contracts provider_image_and_classifier_types_are_literal
        PASS [   0.010s] (28/97) kiana-ext-api::js_number_contracts provider_model_config_dispatch_by_type
        PASS [   0.011s] (29/97) kiana-ext-api::js_number_contracts tool_details_preserve_fractional_limit_reached
        PASS [   0.009s] (30/97) kiana-ext-api::public_surface extension_handlers_store_standard_and_project_trust
        PASS [   0.010s] (31/97) kiana-ext-api::public_surface extension_api_object_safe_with_all_members
        PASS [   0.013s] (32/97) kiana-ext-api::public_surface checked_api_gates_before_invoking_the_host
        PASS [   0.009s] (33/97) kiana-ext-api::public_surface traitlets_are_object_safe
        PASS [   0.010s] (34/97) kiana-ext-api::serde_contracts bash_diagnostics_serde_is_backward_compatible
        PASS [   0.009s] (35/97) kiana-ext-api::serde_contracts bash_execution_status_is_backward_compatible_and_round_trips
        PASS [   0.009s] (36/97) kiana-ext-api::serde_contracts bash_results_shapes
        PASS [   0.018s] (37/97) kiana-ext-api::serde_contracts all_extension_event_names_round_trip
        PASS [   0.010s] (38/97) kiana-ext-api::serde_contracts bash_tool_call_exact_shape
        PASS [   0.011s] (39/97) kiana-ext-api::serde_contracts bash_tool_result_exact_shape
        PASS [   0.010s] (40/97) kiana-ext-api::serde_contracts before_agent_start_user_exact_shape
        PASS [   0.014s] (41/97) kiana-ext-api::serde_contracts before_agent_start_serializes_both_message_types
        PASS [   0.010s] (42/97) kiana-ext-api::serde_contracts boundary_drafts_use_exact_tags
        PASS [   0.014s] (43/97) kiana-ext-api::serde_contracts before_compact_and_tree_omit_signal_and_deserialize_uncancelled
        PASS [   0.012s] (44/97) kiana-ext-api::serde_contracts cache_warming_event_exact_shape
        PASS [   0.010s] (45/97) kiana-ext-api::serde_contracts context_usage_writes_required_nulls
        PASS [   0.010s] (46/97) kiana-ext-api::serde_contracts custom_tool_result_details_is_an_optional_key
        PASS [   0.012s] (47/97) kiana-ext-api::serde_contracts extension_event_results_serde
        PASS [   0.010s] (48/97) kiana-ext-api::serde_contracts input_event_uses_follow_up_camel_case
        PASS [   0.012s] (49/97) kiana-ext-api::serde_contracts extension_flag_and_error_shapes
        PASS [   0.012s] (50/97) kiana-ext-api::serde_contracts extra_types_compile_and_round_trip
        PASS [   0.013s] (51/97) kiana-ext-api::serde_contracts markdown_transform_context_assistant_thinking
        PASS [   0.010s] (52/97) kiana-ext-api::serde_contracts message_render_options_shape
        PASS [   0.010s] (53/97) kiana-ext-api::serde_contracts provider_headers_keep_null_values
        PASS [   0.015s] (54/97) kiana-ext-api::serde_contracts optional_patch_distinguishes_absent_and_undefined
        PASS [   0.012s] (55/97) kiana-ext-api::serde_contracts provider_model_config_family
        PASS [   0.010s] (56/97) kiana-ext-api::serde_contracts send_message_deliver_as_next_turn
        PASS [   0.011s] (57/97) kiana-ext-api::serde_contracts required_undefined_fields_are_omitted
        PASS [   0.010s] (58/97) kiana-ext-api::serde_contracts session_event_union_round_trips_standalone
        PASS [   0.016s] (59/97) kiana-ext-api::serde_contracts send_user_message_deliver_as_spellings
        PASS [   0.010s] (60/97) kiana-ext-api::serde_contracts system_prompt_types
        PASS [   0.011s] (61/97) kiana-ext-api::serde_contracts tool_exposure_uses_kebab_case_spellings
        PASS [   0.010s] (62/97) kiana-ext-api::serde_contracts tool_input_and_details_serde
        PASS [   0.012s] (63/97) kiana-ext-api::serde_contracts truncation_result_field_order_and_null_reason
        PASS [   0.013s] (64/97) kiana-ext-api::serde_contracts tree_types_write_required_nulls
        PASS [   0.015s] (65/97) kiana-ext-api::serde_contracts ui_prompt_reason_is_ui_prompt_literal
        PASS [   0.011s] (66/97) kiana-ext-api::serde_contracts unknown_event_type_is_an_error
        PASS [   0.010s] (67/97) kiana-ext-api::serde_contracts widget_placement_spellings
        PASS [   0.011s] (68/97) kiana-ext-api::serde_contracts unknown_tool_name_deserializes_to_custom
        PASS [   0.012s] (69/97) kiana-ext-api::tool_types bash_operations_is_object_safe_and_dispatches
        PASS [   0.010s] (70/97) kiana-ext-api::tool_types bash_result_and_exec_result_shapes
        PASS [   0.009s] (71/97) kiana-ext-api::tool_types builtin_tool_name_literals_serde
        PASS [   0.011s] (72/97) kiana-ext-api::tool_types define_tool_returns_the_same_tool
        PASS [   0.009s] (73/97) kiana-ext-api::tool_types event_kind_unrelated_smoke
        PASS [   0.009s] (74/97) kiana-ext-api::tool_types exec_options_and_result_are_defined_here_with_js_number_timeout
        PASS [   0.009s] (75/97) kiana-ext-api::tool_types render_shell_and_exposure_spellings
        PASS [   0.009s] (76/97) kiana-ext-api::tool_types renderers_and_resolver
        PASS [   0.009s] (77/97) kiana-ext-api::tool_types tool_annotations_and_namespace_serde
        PASS [   0.008s] (78/97) kiana-ext-api::tool_types tool_definition_exposes_all_twenty_fields
        PASS [   0.010s] (79/97) kiana-ext-api::tool_types tool_definition_is_send_sync_clone_and_debug
        PASS [   0.010s] (80/97) kiana-ext-api::tool_types tool_input_numbers_accept_js_number_semantics
        PASS [   0.009s] (81/97) kiana-ext-api::tool_types tool_inputs_and_details_round_trip
        PASS [   0.008s] (82/97) kiana-ext-api::tool_types tool_loadout_changes_serde
        PASS [   0.009s] (83/97) kiana-ext-api::tool_types tool_render_context_has_all_fourteen_fields
        PASS [   0.009s] (84/97) kiana-ext-api::tool_types tool_render_result_options_serde
        PASS [   0.010s] (85/97) kiana-ext-api::tool_types truncation_result_field_order_and_reason
        PASS [   0.010s] (86/97) kiana-ext-api::ui_contract dangerous_permission_card_focuses_reject_before_any_allow_choice
        PASS [   0.010s] (87/97) kiana-ext-api::ui_contract default_permission_card_shows_tool_and_target_before_approval
        PASS [   0.012s] (88/97) kiana-ext-api::ui_contract extension_ui_context_is_object_safe_with_all_members
        PASS [   0.010s] (89/97) kiana-ext-api::ui_contract permission_card_cancels_at_each_dialog_stage
        PASS [   0.013s] (90/97) kiana-ext-api::ui_contract permission_card_cancelled_before_display_rejects_without_opening_dialog
        PASS [   0.011s] (91/97) kiana-ext-api::ui_contract permission_summary_uses_js_key_order_and_number_spelling
        PASS [   0.010s] (92/97) kiana-ext-api::ui_contract prompt_decorator_forwards_approval_and_question_dialogs
        PASS [   0.011s] (93/97) kiana-ext-api::ui_contract readonly_footer_data_provider_contract
        PASS [   0.023s] (94/97) kiana-ext-api::ui_contract permission_card_timeout_rejects_and_signals_the_dialog_to_close
        PASS [   0.010s] (95/97) kiana-ext-api::ui_contract replaced_session_context_api_is_object_safe_with_two_async_methods
        PASS [   0.010s] (96/97) kiana-ext-api::ui_contract set_theme_and_theme_result_shapes
        PASS [   0.010s] (97/97) kiana-ext-api::ui_contract theme_info_and_theme_or_name_debug
────────────
     Summary [   0.276s] 97 tests run: 97 passed, 0 skipped
```

</details>

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 0。

```text
[PASS] ratchet (scanned_files=1962, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1962)
Architecture checks: PASS (2/2)
```

工作区的 `kiana-ui-kit` 更新后再次执行该命令，退出码 1。全仓 ratchet 报告两处 `kiana-ui-kit` 超限。以脚本同一规则单独检查 `kiana-ext-api/src` 的 14 个源文件，ratchet 与 serde 均无报错。 [超限文件](../../../crates/kiana-ui-kit/src/diff.rs)

```text
[FAIL] ratchet (scanned_files=1962, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-ui-kit/src/diff.rs: max_fn_lines 100 exceeds limit 99
  crates/kiana-ui-kit/src/diff.rs: inline_test_lines 271 exceeds limit 252
[PASS] serde (scanned_files=1962)
Architecture checks: FAIL (1/2)
```

`kiana-ui-kit` 的行数超限消除后，最后一次全仓复验退出码 0，两项检查均通过。

```text
[PASS] ratchet (scanned_files=1962, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1962)
Architecture checks: PASS (2/2)
```

## 补充的下游编译检查

```bash
cargo check -p kiana-extensions -p kiana-tools -p kiana-interactive -p kiana-builtin-extensions --all-targets
```

首次退出码 101。编译到达 `kiana-ext-api`，随后被 `kiana-ui-kit/src/diff.rs` 的 E0061 和 E0599 阻断。第 563 行的 `diff_words` 调用传入三个参数并对结果调用 `.map()`，第 1547 行的定义接受两个参数且返回 `Vec<Change>`。 [调用点](../../../crates/kiana-ui-kit/src/diff.rs#L563)

<details>
<summary>展开下游编译原始输出</summary>

```text
    Checking hyper v1.12.0
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Checking assert-json-diff v2.0.2
    Checking hyper-util v0.1.21
    Checking hyper-rustls v0.27.10
    Checking wiremock v0.6.5
    Checking reqwest v0.13.5
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
warning: unused imports: `MAX_EDIT_DISTANCE` and `MAX_INTRA_LINE_TOKENS`
  --> crates/kiana-ui-kit/src/diff.rs:20:34
   |
20 | use diff_word::{IntraLineBudget, MAX_EDIT_DISTANCE, MAX_INTRA_LINE_BYTES, MAX_INTRA_LINE_TOKENS};
   |                                  ^^^^^^^^^^^^^^^^^                        ^^^^^^^^^^^^^^^^^^^^^
   |
   = note: `#[warn(unused_imports)]` (part of `#[warn(unused)]`) on by default

error[E0061]: this function takes 2 arguments but 3 arguments were supplied
    --> crates/kiana-ui-kit/src/diff.rs:563:59
     |
 563 | ...d_then(|theme| diff_words(old_content, new_content, budget).map(|changes| (theme, changes))) else {
     |                   ^^^^^^^^^^                           ------ unexpected argument #3 of type `&mut IntraLineBudget`
     |
note: function defined here
    --> crates/kiana-ui-kit/src/diff.rs:1547:4
     |
1547 | fn diff_words(old_text: &str, new_text: &str) -> Vec<Change> {
     |    ^^^^^^^^^^
help: remove the extra argument
     |
 563 -     let Some((theme, word_diff)) = theme.and_then(|theme| diff_words(old_content, new_content, budget).map(|changes| (theme, changes))) else {
 563 +     let Some((theme, word_diff)) = theme.and_then(|theme| diff_words(old_content, new_content).map(|changes| (theme, changes))) else {
     |

error[E0599]: no method named `map` found for struct `Vec<diff::Change>` in the current scope
   --> crates/kiana-ui-kit/src/diff.rs:563:104
    |
563 | ...ff_words(old_content, new_content, budget).map(|changes| (theme, changes))) else {
    |                                               ^^^ `Vec<diff::Change>` is not an iterator
    |
help: call `.into_iter()` first
    |
563 |     let Some((theme, word_diff)) = theme.and_then(|theme| diff_words(old_content, new_content, budget).into_iter().map(|changes| (theme, changes))) else {
    |                                                                                                        ++++++++++++

Some errors have detailed explanations: E0061, E0599.
For more information about an error, try `rustc --explain E0061`.
warning: `kiana-ui-kit` (lib) generated 1 warning
error: could not compile `kiana-ui-kit` (lib) due to 2 previous errors; 1 warning emitted
warning: build failed, waiting for other jobs to finish...
```

</details>

工作区的 `kiana-ui-kit` 调用与签名对齐后，以相同命令和环境复跑，退出码 0。四个指定下游 crate 均通过全目标编译检查。

```text
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 34s
```
