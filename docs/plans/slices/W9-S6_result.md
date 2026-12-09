# W9-S6 实施与验收结果

## 结构拆分

原 `crates/kiana-chord/src/delta/index.rs` 共 1,721 行，已拆为 `crates/kiana-chord/src/delta/index/`。`mod.rs` 继续在原入口提供 28 个公开项和 1 个 crate 内入口 `apply_unvalidated`。`Encoder`、`Decoder` 及三个错误类型保留在 `kiana_chord::delta::index` 定义。crate 根和 `delta` 父模块的声明与导出无需调整。

| 文件 | 职责 | 生产行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | API、类型定义和操作分类 | 203 | 3 |
| `application.rs` | 批量应用、路径定位和容器变更 | 375 | 111 |
| `codec.rs` | 跨批次编码和解码、路径表及短格式 | 357 | 108 |
| `errors.rs` | 错误构造、名称、消息与显示 | 121 | 8 |
| `path.rs` | 路径转换与路径段校验 | 177 | 17 |
| `text.rs` | UTF-16 切片、长度与重叠计算 | 112 | 39 |
| `tuple.rs` | 路径内联操作的 JSON 元组互转 | 177 | 104 |
| `validation.rs` | 已解码操作和 wire 操作的校验 | 245 | 109 |

使用仓库架构检查器统计生产代码。最长文件 375 行，最长函数 111 行，分别低于 600 行和 120 行上限。

逐个比对原有 66 个函数的签名和实现。65 个函数的 Rust 词元保持一致，迁移所需的可见性另行核对。剩余的 `assert_valid_wire_op` 仅将 `m` 操作校验提取为私有函数，保留参数数量、路径引用、排列数据、边界和双射检查的顺序及错误文本。路径编码、增量 diff 和 patch 的执行逻辑沿用原实现。

原文件没有内联测试，因此没有可迁入 `tests.rs` 的测试。原 `delta_ops`、`delta_diff`、`delta_pending` 集成测试保留原位并纳入两种配置的完整测试运行。

用同一架构检查器单独复核 `kiana-chord` 的 59 个生产源码文件，`ratchet` 和 `serde` 均为零违规。补充扫描确认生产代码没有调用任务书禁止的四个 `serde_json` 序列化方法。拆分范围之外的 68 个 crate 文件以及根 `Cargo.toml`、根 `Cargo.lock` 和该 crate 的 `Cargo.toml` 均通过前后哈希比对。没有新增依赖，Git 命令仅用于读取工作区和差异。

## 指定验收命令

使用任务书指定的构建环境，按下表顺序执行全部九条命令。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-chord -- --check` | 0 | 通过，无输出 |
| `cargo check -p kiana-chord --all-targets` | 0 | 默认配置的全部目标编译检查 |
| `cargo check -p kiana-chord --features sqlite-node --all-targets` | 0 | `sqlite-node` 配置的全部目标编译检查 |
| `cargo clippy -p kiana-chord --lib --no-deps -- -D warnings` | 0 | 默认配置的库目标，零告警 |
| `cargo clippy -p kiana-chord --features sqlite-node --lib --no-deps -- -D warnings` | 0 | `sqlite-node` 配置的库目标，零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-chord --no-deps` | 0 | 文档生成，零告警 |
| `cargo nextest run -p kiana-chord --test-threads 4` | 0 | 默认配置，232 项通过，0 项跳过 |
| `cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4` | 0 | `sqlite-node` 配置，262 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 `ratchet` 与 `serde` 均通过 |

全仓门禁的首次验收曾报告范围外超限，最终复跑通过。两次输出附后。

### 指定命令的实际输出

以下保留合并后的标准输出与标准错误。

`cargo fmt -p kiana-chord -- --check` 无标准输出或标准错误。

<details>
<summary><code>cargo check -p kiana-chord --all-targets</code></summary>

```text
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.79s
```

</details>

<details>
<summary><code>cargo check -p kiana-chord --features sqlite-node --all-targets</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 43.34s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-chord --lib --no-deps -- -D warnings</code></summary>

```text
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.01s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-chord --features sqlite-node --lib --no-deps -- -D warnings</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 11.06s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-chord --no-deps</code></summary>

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 33.56s
   Generated /data/cargo-target/doc/kiana_chord/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-chord --test-threads 4</code></summary>

```text
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `test` profile [unoptimized] target(s) in 11.10s
────────────
 Nextest run ID d7b0c5bc-32b6-43bc-81db-2dee4594b090 with nextest profile: default
    Starting 232 tests across 12 binaries
        PASS [   0.010s] (  1/232) kiana-chord context::index::tests::aborted_before_waiting_rejects_with_dom_error
        PASS [   0.010s] (  2/232) kiana-chord context::index::tests::abort_signal_any_first_wins
        PASS [   0.010s] (  3/232) kiana-chord context::index::tests::anonymous_key_displays_as_anonymous
        PASS [   0.010s] (  4/232) kiana-chord context::index::tests::derives_telemetry_independently_from_values_and_cancellation
        PASS [   0.009s] (  5/232) kiana-chord context::index::tests::distinct_keys_with_the_same_description_are_not_interchangeable
        PASS [   0.009s] (  6/232) kiana-chord context::index::tests::inherits_parent_cancellation_and_isolates_child_cancellation
        PASS [   0.009s] (  7/232) kiana-chord context::index::tests::layers_typed_values_without_modifying_parents
        PASS [   0.010s] (  8/232) kiana-chord context::index::tests::isolates_concurrent_trace_in_branches_and_preserves_results
        PASS [   0.010s] (  9/232) kiana-chord context::index::tests::masks_caller_cancellation_for_mandatory_cleanup
        PASS [   0.009s] ( 10/232) kiana-chord context::index::tests::trace_in_try_maps_err_to_a_throw
        PASS [   0.010s] ( 11/232) kiana-chord context::index::tests::provides_distinct_empty_root_contexts
        PASS [   0.010s] ( 12/232) kiana-chord contract::coverage::tests::bind_reports_placement_and_adapter_messages
        PASS [   0.010s] ( 13/232) kiana-chord contract::coverage::tests::different_type_and_host
        PASS [   0.020s] ( 14/232) kiana-chord context::index::tests::stops_waiting_when_the_invocation_is_cancelled
        PASS [   0.013s] ( 15/232) kiana-chord contract::coverage::tests::additive_changes_are_covered
        PASS [   0.010s] ( 16/232) kiana-chord contract::coverage::tests::method_presence_must_match_and_void_consumer_accepts_results
        PASS [   0.010s] ( 17/232) kiana-chord contract::coverage::tests::opaque_members_compare_by_id
        PASS [   0.012s] ( 18/232) kiana-chord contract::coverage::tests::missing_variant_and_kind
        PASS [   0.012s] ( 19/232) kiana-chord contract::coverage::tests::required_additions_break_coverage_with_verbatim_reasons
        PASS [   0.010s] ( 20/232) kiana-chord contract::describe::tests::array_index_matches_js
        PASS [   0.012s] ( 21/232) kiana-chord contract::coverage::tests::takes_no_args_reads_first_method_member
        PASS [   0.015s] ( 22/232) kiana-chord contract::coverage::tests::retyped_state_breaks_coverage
        PASS [   0.015s] ( 23/232) kiana-chord contract::describe::tests::description_round_trips_and_hashes
        PASS [   0.013s] ( 24/232) kiana-chord contract::describe::tests::member_description_serializes_like_typescript
        PASS [   0.014s] ( 25/232) kiana-chord contract::describe::tests::js_object_order_puts_indices_first
        PASS [   0.012s] ( 26/232) kiana-chord contract::tests::local_allows_opaque_and_remote_does_not
        PASS [   0.021s] ( 27/232) kiana-chord contract::tests::contract_from_description_round_trips
        PASS [   0.012s] ( 28/232) kiana-chord contract::tests::placement_helpers
        PASS [   0.013s] ( 29/232) kiana-chord contract::tests::opaque_id_regex
        PASS [   0.013s] ( 30/232) kiana-chord contract::tests::placement_schema_rejects_extra_fields
        PASS [   0.009s] ( 31/232) kiana-chord contract::tests::resolve_host_family_reads_input
        PASS [   0.011s] ( 32/232) kiana-chord contract::tests::remote_rejects_bad_headers_and_members
        PASS [   0.013s] ( 33/232) kiana-chord contract::tests::remote_fingerprint_is_description_based
        PASS [   0.010s] ( 34/232) kiana-chord delta::apply_immutable_trusted::tests::applies_operations_without_copying_untouched_branches
        PASS [   0.010s] ( 35/232) kiana-chord delta::apply_immutable_trusted::tests::applies_reserved_segments_as_plain_data_without_validation
        PASS [   0.014s] ( 36/232) kiana-chord delta::apply_immutable_trusted::tests::replacement_payloads_are_protected
        PASS [   0.011s] ( 37/232) kiana-chord delta::diff::tests::combines_removals_append_and_a_survivor_edit_like_independent_json
        PASS [   0.011s] ( 38/232) kiana-chord delta::diff::tests::does_not_match_containers_from_independent_json_trees
        PASS [   0.009s] ( 39/232) kiana-chord delta::diff::tests::emits_nothing_for_deeply_equal_values
        PASS [   0.010s] ( 40/232) kiana-chord delta::diff::tests::emits_permutation_for_a_pure_reorder_of_primitives
        PASS [   0.009s] ( 41/232) kiana-chord delta::diff::tests::emits_sets_and_deletes
        PASS [   0.008s] ( 42/232) kiana-chord delta::diff::tests::emits_string_append_and_front_truncation
        PASS [   0.009s] ( 43/232) kiana-chord delta::diff::tests::encodes_removals_canonically
        PASS [   0.013s] ( 44/232) kiana-chord delta::diff::tests::keeps_a_leaf_edit_inside_a_reconstructed_array_narrow
        PASS [   0.014s] ( 45/232) kiana-chord delta::diff::tests::normalizes_reordered_distinct_deeply_equal_objects_to_a_noop
        PASS [   0.012s] ( 46/232) kiana-chord delta::diff::tests::same_value_matches_structurally_equal_containers
        PASS [   0.011s] ( 47/232) kiana-chord delta::revision_validator::tests::accepts_strict_json
        PASS [   0.013s] ( 48/232) kiana-chord delta::revision_validator::tests::deduplicates_within_one_revision
        PASS [   0.010s] ( 49/232) kiana-chord delta::revision_validator::tests::message_constants_match_the_reference
        PASS [   0.013s] ( 50/232) kiana-chord delta::revision_validator::tests::rejects_cycles_when_a_value_could_contain_one
        PASS [   0.011s] ( 51/232) kiana-chord errors::tests::codes_serialize_snake_case
        PASS [   0.014s] ( 52/232) kiana-chord errors::tests::message_matches_typescript
        PASS [   0.012s] ( 53/232) kiana-chord json::tests::all_values_are_strict_json
        PASS [   0.011s] ( 54/232) kiana-chord json::tests::copy_is_deep_and_alias_free
        PASS [   0.012s] ( 55/232) kiana-chord json::tests::options_are_inert_for_values
        PASS [   0.012s] ( 56/232) kiana-chord json::tests::preserves_null_prototype_style_keys_like_proto
        PASS [   0.012s] ( 57/232) kiana-chord output::tests::bounds_whole_lines
        PASS [   0.012s] ( 58/232) kiana-chord output::tests::buffer_flushes_incomplete_characters
        PASS [   0.012s] ( 59/232) kiana-chord output::tests::buffer_keeps_tail_window
        PASS [   0.015s] ( 60/232) kiana-chord output::tests::buffer_strips_only_the_leading_byte_order_mark
        PASS [   0.013s] ( 61/232) kiana-chord output::tests::cuts_on_character_boundaries
        PASS [   0.011s] ( 62/232) kiana-chord output::tests::head_retention_refuses_skips
        PASS [   0.010s] ( 63/232) kiana-chord output::tests::reports_utf8_byte_length
        PASS [   0.010s] ( 64/232) kiana-chord output::tests::sanitize_keeps_tabs_and_newlines
        PASS [   0.010s] ( 65/232) kiana-chord publish::tests::enqueue_runs_synchronously_when_idle
        PASS [   0.008s] ( 66/232) kiana-chord publish::tests::hold_defers_then_flushes_in_order
        PASS [   0.010s] ( 67/232) kiana-chord publish::tests::nested_hold_keeps_tasks_queued
        PASS [   0.010s] ( 68/232) kiana-chord publish::tests::reentrant_enqueue_goes_to_the_tail
        PASS [   0.011s] ( 69/232) kiana-chord registry::tests::define_registry_defaults_to_error
        PASS [   0.008s] ( 70/232) kiana-chord registry::tests::registration_id_uses_nul_separator
        PASS [   0.009s] ( 71/232) kiana-chord registry::tests::static_view_calls_back_immediately
        PASS [   0.009s] ( 72/232) kiana-chord schema::tests::additional_items_errors_use_the_additional_items_path
        PASS [   0.010s] ( 73/232) kiana-chord schema::tests::default_object_treats_arrays_as_objects
        PASS [   0.012s] ( 74/232) kiana-chord schema::tests::clean_object_keeps_prototype_names_but_not_unsafe_ones
        PASS [   0.011s] ( 75/232) kiana-chord schema::tests::fits_anyof_branches_return_immediately
        PASS [   0.160s] ( 76/232) kiana-chord delta::diff::tests::bounds_a_wide_object_with_a_root_replacement
        PASS [   0.011s] ( 77/232) kiana-chord schema::tests::json_schemas_do_not_default_or_clean
        PASS [   0.013s] ( 78/232) kiana-chord schema::tests::normalize_coalesces_null_to_empty_object
        PASS [   0.011s] ( 79/232) kiana-chord schema::tests::object_fits_uses_typeof_object_for_additional_properties
        PASS [   0.012s] ( 80/232) kiana-chord schema::tests::only_the_top_level_default_survives_json
        PASS [   0.012s] ( 81/232) kiana-chord schema::tests::strip_live_markers_removes_only_schema_markers
        PASS [   0.013s] ( 82/232) kiana-chord schema::tests::pattern_uses_javascript_unicode_regexp
        PASS [   0.010s] ( 83/232) kiana-chord schema::tests::tuple_default_pads_and_clean_slices_only_when_live
        PASS [   0.010s] ( 84/232) kiana-chord sqlite::schema::tests::accepts_identifiers
        PASS [   0.009s] ( 85/232) kiana-chord sqlite::schema::tests::rejects_reserved_prefixes_case_insensitively
        PASS [   0.009s] ( 86/232) kiana-chord sqlite::schema::tests::rejects_invalid_identifiers_with_the_reference_message
        PASS [   0.010s] ( 87/232) kiana-chord wire::tests::error_prefix_is_stripped_like_typescript
        PASS [   0.010s] ( 88/232) kiana-chord wire::tests::explicit_null_payloads_survive_a_round_trip
        PASS [   0.011s] ( 89/232) kiana-chord wire::tests::frame_deserialization_is_as_strict_as_is_frame
        PASS [   0.008s] ( 90/232) kiana-chord wire::tests::frames_use_the_t_tag
        PASS [   0.008s] ( 91/232) kiana-chord wire::tests::protocol_version_is_four
        PASS [   0.008s] ( 92/232) kiana-chord wire::tests::wire_errors_carry_full_messages
        PASS [   0.014s] ( 93/232) kiana-chord wire::tests::validation_rejects_out_of_range_ids
        PASS [   0.008s] ( 94/232) kiana-chord::boundary depends_on_no_kiana_crate_other_than_json_and_telemetry
        PASS [   0.008s] ( 95/232) kiana-chord::boundary has_no_path_dependencies_outside_the_crate_or_workspace
        PASS [   0.008s] ( 96/232) kiana-chord::boundary kiana_telemetry_depends_only_on_the_shared_json_leaf
        PASS [   0.042s] ( 97/232) kiana-chord wire::tests::frame_schema_rejects_loose_shapes
        PASS [   0.010s] ( 98/232) kiana-chord::context derives_telemetry_independently_from_values_and_cancellation
        PASS [   0.022s] ( 99/232) kiana-chord::boundary source_has_no_paths_outside_the_crate
        PASS [   0.019s] (100/232) kiana-chord::boundary source_imports_only_allowed_kiana_crates
        PASS [   0.010s] (101/232) kiana-chord::context inherits_parent_cancellation_and_isolates_child_cancellation
        PASS [   0.008s] (102/232) kiana-chord::context layers_typed_values_without_modifying_parents
        PASS [   0.010s] (103/232) kiana-chord::context isolates_concurrent_trace_in_branches_and_preserves_results_and_errors
        PASS [   0.009s] (104/232) kiana-chord::context masks_caller_cancellation_for_mandatory_cleanup
        PASS [   0.009s] (105/232) kiana-chord::context provides_distinct_empty_root_contexts
        PASS [   0.010s] (106/232) kiana-chord::context stops_waiting_when_the_invocation_is_cancelled
        PASS [   0.009s] (107/232) kiana-chord::contract compares_opaque_members_by_id_and_function_members_structurally
        PASS [   0.010s] (108/232) kiana-chord::contract binds_other_versions_only_through_accepts_adapters
        PASS [   0.013s] (109/232) kiana-chord::contract constants_and_constructor_errors_match_the_typescript_reference
        PASS [   0.008s] (110/232) kiana-chord::contract contract_input_keys_follow_javascript_own_key_order
        PASS [   0.014s] (111/232) kiana-chord::contract contract_from_description_keeps_extra_fields_in_the_fingerprint
        PASS [   0.014s] (112/232) kiana-chord::contract covers_additive_changes_and_refuses_breaking_ones
        PASS [   0.010s] (113/232) kiana-chord::contract description_json_never_contains_kind_markers
        PASS [   0.009s] (114/232) kiana-chord::contract description_member_accessors_follow_the_kind
        PASS [   0.010s] (115/232) kiana-chord::contract live_contracts_default_but_json_contracts_do_not
        PASS [   0.012s] (116/232) kiana-chord::contract fingerprints_are_stable_and_description_based
        PASS [   0.009s] (117/232) kiana-chord::contract local_members_keep_prototype_names_but_drop_proto
        PASS [   0.008s] (118/232) kiana-chord::contract mark_live_schema_is_idempotent
        PASS [   0.009s] (119/232) kiana-chord::contract methods_without_arguments_or_result_describe_without_them
        PASS [   0.009s] (120/232) kiana-chord::contract normalizes_input_and_omits_defaults_from_the_identity
        PASS [   0.008s] (121/232) kiana-chord::contract rejects_reserved_member_names_and_opaque_remote_members
        PASS [   0.010s] (122/232) kiana-chord::contract proto_member_names_follow_javascript_assignment_semantics
        PASS [   0.009s] (123/232) kiana-chord::contract remote_rejects_methods_named_after_object_prototype
        PASS [   0.008s] (124/232) kiana-chord::contract run_all_reports_one_error_or_an_aggregate
        PASS [   0.008s] (125/232) kiana-chord::delta_diff diff_revisions_does_not_mutate_its_inputs
        PASS [   0.010s] (126/232) kiana-chord::delta_ops allows_explicit_growth_and_rejects_deletion_past_the_end
        PASS [   0.010s] (127/232) kiana-chord::delta_ops applies_array_index_rules
        PASS [   0.009s] (128/232) kiana-chord::delta_ops applies_mutable_operations
        PASS [   0.011s] (129/232) kiana-chord::delta_ops applies_splices_with_indices_beyond_i64
        PASS [   0.044s] (130/232) kiana-chord::delta_diff diff_revisions_matches_the_typescript_reference
        PASS [   0.009s] (131/232) kiana-chord::delta_ops array_index_precheck_runs_before_the_verb
        PASS [   0.008s] (132/232) kiana-chord::delta_ops clamps_splice_removal_past_the_end
        PASS [   0.010s] (133/232) kiana-chord::delta_ops assert_valid_op_accepts_every_decoded_form
        PASS [   0.008s] (134/232) kiana-chord::delta_ops decoder_keys_huge_ids_as_javascript_numbers
        PASS [   0.010s] (135/232) kiana-chord::delta_ops clears_decoder_ids_on_a_base_batch
        PASS [   0.008s] (136/232) kiana-chord::delta_ops decoder_path_json_shape
        PASS [   0.009s] (137/232) kiana-chord::delta_ops deleting_an_object_property_keeps_the_remaining_key_order
        PASS [   0.008s] (138/232) kiana-chord::delta_ops does_not_collide_paths_containing_null_characters
        PASS [   0.007s] (139/232) kiana-chord::delta_ops error_names_and_messages_match_typescript
        PASS [   0.008s] (140/232) kiana-chord::delta_ops huge_numeric_path_segments_are_object_keys
        PASS [   0.007s] (141/232) kiana-chord::delta_ops immutable_application_keeps_the_base_and_payload_untouched
        PASS [   0.079s] (142/232) kiana-chord::delta_ops applies_large_splice_payloads
        PASS [   0.008s] (143/232) kiana-chord::delta_ops immutable_batches_match_sequential_and_flattened_replay
        PASS [   0.008s] (144/232) kiana-chord::delta_ops interns_on_second_use_rather_than_first
        PASS [   0.009s] (145/232) kiana-chord::delta_ops interns_paths_omits_adjacent_paths_and_round_trips
        PASS [   0.009s] (146/232) kiana-chord::delta_ops makes_batches_after_a_base_self_contained
        PASS [   0.009s] (147/232) kiana-chord::delta_ops numeric_path_segments_in_the_i64_range_use_javascript_number_keys
        PASS [   0.008s] (148/232) kiana-chord::delta_ops owned_slice_and_utf16_slicing
        PASS [   0.008s] (149/232) kiana-chord::delta_ops overlap_matches_the_reference
        PASS [   0.009s] (150/232) kiana-chord::delta_ops omits_an_adjacent_repeated_path
        PASS [   0.303s] (151/232) kiana-chord schema::tests::formats_match_typebox
        PASS [   0.009s] (152/232) kiana-chord::delta_ops rejects_unresolved_short_forms_and_unsafe_interned_paths
        PASS [   0.010s] (153/232) kiana-chord::delta_ops rejects_unknown_verbs_and_malformed_tuples
        PASS [   0.009s] (154/232) kiana-chord::delta_ops rejects_unsafe_and_malformed_paths
        PASS [   0.008s] (155/232) kiana-chord::delta_ops reserved_names_inside_values_are_plain_keys
        PASS [   0.008s] (156/232) kiana-chord::delta_ops reserved_segments_are_exported
        PASS [   0.008s] (157/232) kiana-chord::delta_ops resets_path_dictionaries_on_a_base
        PASS [   0.011s] (158/232) kiana-chord::delta_ops round_trips_deterministic_mixed_operation_streams
        PASS [   0.008s] (159/232) kiana-chord::delta_ops supports_root_replacement_root_splice_and_permutations
        PASS [   0.008s] (160/232) kiana-chord::delta_ops truncating_a_surrogate_pair_uses_the_replacement_character
        PASS [   0.009s] (161/232) kiana-chord::delta_ops truncation_counts_utf16_units
        PASS [   0.009s] (162/232) kiana-chord::delta_ops validates_decoded_and_wire_vocabularies_separately
        PASS [   0.009s] (163/232) kiana-chord::delta_ops validates_immutable_operations_before_traversing_the_target
        PASS [   0.011s] (164/232) kiana-chord::delta_pending a_leaf_set_in_an_array_element_between_splices_stays_separate
        PASS [   0.008s] (165/232) kiana-chord::delta_pending an_ancestor_primitive_set_between_leaf_ops_below_it
        PASS [   0.008s] (166/232) kiana-chord::delta_pending an_array_set_at_the_end_folds_into_a_later_set_of_that_index
        PASS [   0.010s] (167/232) kiana-chord::delta_pending an_object_set_at_a_parent_clears_leaf_sets_below_it
        PASS [   0.009s] (168/232) kiana-chord::delta_pending deletes_moves_and_splices_clear_the_leaf_index
        PASS [   0.009s] (169/232) kiana-chord::delta_pending interleaved_leaves_then_a_structural_op_then_the_same_leaves
        PASS [   0.008s] (170/232) kiana-chord::delta_pending joins_appends_and_folds_appends_into_a_string_set
        PASS [   0.078s] (171/232) kiana-chord::delta_pending counts_ops_after_folding
        PASS [   0.077s] (172/232) kiana-chord::delta_pending hands_one_batch_over_as_received_whatever_its_size
        PASS [   0.008s] (173/232) kiana-chord::delta_pending keys_of_one_parent_never_collide
        PASS [   0.010s] (174/232) kiana-chord::delta_pending never_mutates_received_batches
        PASS [   0.009s] (175/232) kiana-chord::delta_pending r_drops_everything_before_it
        PASS [   0.132s] (176/232) kiana-chord::delta_pending accumulates_nothing_once_replaced_until_taken_or_a_base_batch
        PASS [   0.010s] (177/232) kiana-chord::delta_pending t_then_a_and_appends_around_a_trim_stay_separate
        PASS [   0.009s] (178/232) kiana-chord::output character_end_walks_back_to_a_boundary
        PASS [   0.009s] (179/232) kiana-chord::output commits_the_first_change_at_once_then_waits_at_least_100ms_and_the_written_size
        PASS [   0.008s] (180/232) kiana-chord::output cuts_a_single_line_longer_than_the_byte_limit_on_a_character_boundary
        PASS [   0.010s] (181/232) kiana-chord::output cuts_at_the_byte_limit_on_whole_lines_when_possible
        PASS [   0.143s] (182/232) kiana-chord::delta_pending keeps_max_pending_ops_and_replaces_past_them
        PASS [   0.067s] (183/232) kiana-chord::delta_pending size_counts_pending_after_folding_the_replacement_and_nothing_once_taken
        PASS [   0.012s] (184/232) kiana-chord::output cuts_tails_of_surrogate_edge_cases_exactly_like_buffer
        PASS [   0.009s] (185/232) kiana-chord::output drops_a_byte_order_mark_only_at_the_start_of_the_output
        PASS [   0.010s] (186/232) kiana-chord::output dropping_progress_aborts_an_in_flight_write
        PASS [   0.009s] (187/232) kiana-chord::output flushes_an_incomplete_character_before_a_string_chunk_and_at_the_end
        PASS [   0.013s] (188/232) kiana-chord::output keeps_a_u_feff_at_the_start_of_a_kept_slice
        PASS [   0.008s] (189/232) kiana-chord::output keeps_exact_slices_of_whole_lines_trailing_newline_included
        PASS [   0.008s] (190/232) kiana-chord::output keeps_exact_totals_across_chunks_and_decodes_utf8_split_across_byte_chunks
        PASS [   0.008s] (191/232) kiana-chord::output keeps_nothing_with_a_zero_limit
        PASS [   0.007s] (192/232) kiana-chord::output keeps_output_within_the_limits_unchanged
        PASS [   0.007s] (193/232) kiana-chord::output output_chunk_text_and_bytes_agree_for_valid_utf8
        PASS [   0.014s] (194/232) kiana-chord::output matches_bounding_the_whole_stream_when_several_chunks_arrive_between_snapshots
        PASS [   0.008s] (195/232) kiana-chord::output paces_on_the_clock_it_is_given
        PASS [   0.008s] (196/232) kiana-chord::output rejects_the_waiters_of_a_failed_commit_and_reports_its_error
        PASS [   0.074s] (197/232) kiana-chord::output cuts_tails_exactly_like_buffer_across_deterministic_fuzz_cases
        PASS [   0.008s] (198/232) kiana-chord::output removes_control_characters_but_keeps_tabs_newlines_and_other_text
        PASS [   0.008s] (199/232) kiana-chord::output sanitizes_the_retained_text_but_counts_the_raw_stream
        PASS [   0.007s] (200/232) kiana-chord::output skip_defaults_match_the_wire_shape
        PASS [   0.008s] (201/232) kiana-chord::output stops_storing_head_output_once_the_window_is_full
        PASS [   0.013s] (202/232) kiana-chord::output schedules_commits_from_synchronous_code_with_an_injected_clock
        PASS [   0.008s] (203/232) kiana-chord::output stops_waits_for_the_commit_in_flight_and_hands_back_waiters_no_commit_covered_yet
        PASS [   0.009s] (204/232) kiana-chord::output system_clock_reports_wall_clock_milliseconds
        PASS [   0.009s] (205/232) kiana-chord::output waits_the_configured_minimum_interval_between_small_commits
        PASS [   0.012s] (206/232) kiana-chord::output_skip counts_skipped_bytes_lines_and_the_final_newline_exactly
        PASS [   0.147s] (207/232) kiana-chord::output_skip keeps_the_same_tail_whenever_progress_snapshots_happen
        PASS [   0.008s] (208/232) kiana-chord::output_skip refuses_skips_for_head_retention
        PASS [   0.016s] (209/232) kiana-chord::schema assert_valid_summary_matches_typescript
        PASS [   0.016s] (210/232) kiana-chord::schema canonical_json_matches_the_typescript_reference
        PASS [   0.222s] (211/232) kiana-chord::output stores_only_the_tail_window_after_each_snapshot
        PASS [   0.010s] (212/232) kiana-chord::schema clone_and_clean_reproduce_javascript_key_order_and_drop_unsafe_keys
        PASS [   0.038s] (213/232) kiana-chord::schema check_and_errors_match_typescript_for_the_whole_cross_product
        PASS [   0.010s] (214/232) kiana-chord::schema cyclic_and_ref_default_and_clean_match_typebox
        PASS [   0.015s] (215/232) kiana-chord::schema default_and_clean_match_the_typescript_pipeline
        PASS [   0.012s] (216/232) kiana-chord::schema dependencies_accept_the_string_array_form
        PASS [   0.019s] (217/232) kiana-chord::schema detailed_error_fixtures_match_typescript
        PASS [   0.019s] (218/232) kiana-chord::schema fits_matches_typescript
        PASS [   0.011s] (219/232) kiana-chord::schema if_then_emits_only_the_if_error
        PASS [   0.016s] (220/232) kiana-chord::schema hash64_matches_the_typescript_reference
        PASS [   0.013s] (221/232) kiana-chord::schema intersect_default_and_clean_match_typebox
        PASS [   0.017s] (222/232) kiana-chord::schema if_then_evaluated_keys_feed_unevaluated_properties
        PASS [   0.009s] (223/232) kiana-chord::schema object_with_pattern_properties_stays_an_object
        PASS [   0.018s] (224/232) kiana-chord::schema normalize_validates_after_defaulting
        PASS [   0.011s] (225/232) kiana-chord::schema prototype_chain_keys_count_as_present
        PASS [   0.012s] (226/232) kiana-chord::schema record_with_a_custom_pattern_cleans_every_key
        PASS [   0.012s] (227/232) kiana-chord::schema unevaluated_properties_and_items_are_checked
        PASS [   0.009s] (228/232) kiana-chord::schema unique_items_and_one_of_use_numeric_indices
        PASS [   0.011s] (229/232) kiana-chord::schema union_priority_sort_keeps_the_first_disjoint_branch
        PASS [   0.012s] (230/232) kiana-chord::types reference_types_compile_and_keep_their_shape
        PASS [   0.457s] (231/232) kiana-chord::output_skip matches_the_full_stream_for_every_legal_skip_pattern
        PASS [   0.859s] (232/232) kiana-chord::delta_pending keeps_one_op_per_leaf_path_however_many_commits_write_it
────────────
     Summary [   1.525s] 232 tests run: 232 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4</code></summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `test` profile [unoptimized] target(s) in 25.47s
────────────
 Nextest run ID 7f55f637-3d47-4b21-bd6d-32fd8270432d with nextest profile: default
    Starting 262 tests across 12 binaries
        PASS [   0.008s] (  1/262) kiana-chord context::index::tests::anonymous_key_displays_as_anonymous
        PASS [   0.009s] (  2/262) kiana-chord context::index::tests::abort_signal_any_first_wins
        PASS [   0.009s] (  3/262) kiana-chord context::index::tests::derives_telemetry_independently_from_values_and_cancellation
        PASS [   0.010s] (  4/262) kiana-chord context::index::tests::aborted_before_waiting_rejects_with_dom_error
        PASS [   0.008s] (  5/262) kiana-chord context::index::tests::distinct_keys_with_the_same_description_are_not_interchangeable
        PASS [   0.009s] (  6/262) kiana-chord context::index::tests::inherits_parent_cancellation_and_isolates_child_cancellation
        PASS [   0.008s] (  7/262) kiana-chord context::index::tests::layers_typed_values_without_modifying_parents
        PASS [   0.010s] (  8/262) kiana-chord context::index::tests::isolates_concurrent_trace_in_branches_and_preserves_results
        PASS [   0.009s] (  9/262) kiana-chord context::index::tests::provides_distinct_empty_root_contexts
        PASS [   0.010s] ( 10/262) kiana-chord context::index::tests::masks_caller_cancellation_for_mandatory_cleanup
        PASS [   0.008s] ( 11/262) kiana-chord context::index::tests::trace_in_try_maps_err_to_a_throw
        PASS [   0.019s] ( 12/262) kiana-chord context::index::tests::stops_waiting_when_the_invocation_is_cancelled
        PASS [   0.011s] ( 13/262) kiana-chord contract::coverage::tests::bind_reports_placement_and_adapter_messages
        PASS [   0.012s] ( 14/262) kiana-chord contract::coverage::tests::additive_changes_are_covered
        PASS [   0.013s] ( 15/262) kiana-chord contract::coverage::tests::different_type_and_host
        PASS [   0.010s] ( 16/262) kiana-chord contract::coverage::tests::opaque_members_compare_by_id
        PASS [   0.012s] ( 17/262) kiana-chord contract::coverage::tests::method_presence_must_match_and_void_consumer_accepts_results
        PASS [   0.012s] ( 18/262) kiana-chord contract::coverage::tests::missing_variant_and_kind
        PASS [   0.012s] ( 19/262) kiana-chord contract::coverage::tests::required_additions_break_coverage_with_verbatim_reasons
        PASS [   0.013s] ( 20/262) kiana-chord contract::coverage::tests::takes_no_args_reads_first_method_member
        PASS [   0.015s] ( 21/262) kiana-chord contract::coverage::tests::retyped_state_breaks_coverage
        PASS [   0.013s] ( 22/262) kiana-chord contract::describe::tests::array_index_matches_js
        PASS [   0.013s] ( 23/262) kiana-chord contract::describe::tests::description_round_trips_and_hashes
        PASS [   0.009s] ( 24/262) kiana-chord contract::describe::tests::member_description_serializes_like_typescript
        PASS [   0.011s] ( 25/262) kiana-chord contract::describe::tests::js_object_order_puts_indices_first
        PASS [   0.009s] ( 26/262) kiana-chord contract::tests::local_allows_opaque_and_remote_does_not
        PASS [   0.014s] ( 27/262) kiana-chord contract::tests::contract_from_description_round_trips
        PASS [   0.009s] ( 28/262) kiana-chord contract::tests::opaque_id_regex
        PASS [   0.009s] ( 29/262) kiana-chord contract::tests::placement_helpers
        PASS [   0.010s] ( 30/262) kiana-chord contract::tests::placement_schema_rejects_extra_fields
        PASS [   0.011s] ( 31/262) kiana-chord contract::tests::remote_fingerprint_is_description_based
        PASS [   0.009s] ( 32/262) kiana-chord contract::tests::resolve_host_family_reads_input
        PASS [   0.010s] ( 33/262) kiana-chord contract::tests::remote_rejects_bad_headers_and_members
        PASS [   0.010s] ( 34/262) kiana-chord delta::apply_immutable_trusted::tests::applies_operations_without_copying_untouched_branches
        PASS [   0.009s] ( 35/262) kiana-chord delta::apply_immutable_trusted::tests::replacement_payloads_are_protected
        PASS [   0.012s] ( 36/262) kiana-chord delta::apply_immutable_trusted::tests::applies_reserved_segments_as_plain_data_without_validation
        PASS [   0.010s] ( 37/262) kiana-chord delta::diff::tests::combines_removals_append_and_a_survivor_edit_like_independent_json
        PASS [   0.009s] ( 38/262) kiana-chord delta::diff::tests::does_not_match_containers_from_independent_json_trees
        PASS [   0.008s] ( 39/262) kiana-chord delta::diff::tests::emits_nothing_for_deeply_equal_values
        PASS [   0.009s] ( 40/262) kiana-chord delta::diff::tests::emits_permutation_for_a_pure_reorder_of_primitives
        PASS [   0.009s] ( 41/262) kiana-chord delta::diff::tests::emits_sets_and_deletes
        PASS [   0.009s] ( 42/262) kiana-chord delta::diff::tests::emits_string_append_and_front_truncation
        PASS [   0.009s] ( 43/262) kiana-chord delta::diff::tests::encodes_removals_canonically
        PASS [   0.009s] ( 44/262) kiana-chord delta::diff::tests::normalizes_reordered_distinct_deeply_equal_objects_to_a_noop
        PASS [   0.009s] ( 45/262) kiana-chord delta::diff::tests::keeps_a_leaf_edit_inside_a_reconstructed_array_narrow
        PASS [   0.008s] ( 46/262) kiana-chord delta::revision_validator::tests::accepts_strict_json
        PASS [   0.009s] ( 47/262) kiana-chord delta::diff::tests::same_value_matches_structurally_equal_containers
        PASS [   0.008s] ( 48/262) kiana-chord delta::revision_validator::tests::deduplicates_within_one_revision
        PASS [   0.009s] ( 49/262) kiana-chord delta::revision_validator::tests::message_constants_match_the_reference
        PASS [   0.008s] ( 50/262) kiana-chord errors::tests::codes_serialize_snake_case
        PASS [   0.009s] ( 51/262) kiana-chord delta::revision_validator::tests::rejects_cycles_when_a_value_could_contain_one
        PASS [   0.009s] ( 52/262) kiana-chord errors::tests::message_matches_typescript
        PASS [   0.010s] ( 53/262) kiana-chord json::tests::all_values_are_strict_json
        PASS [   0.009s] ( 54/262) kiana-chord json::tests::copy_is_deep_and_alias_free
        PASS [   0.009s] ( 55/262) kiana-chord json::tests::preserves_null_prototype_style_keys_like_proto
        PASS [   0.010s] ( 56/262) kiana-chord json::tests::options_are_inert_for_values
        PASS [   0.012s] ( 57/262) kiana-chord output::tests::bounds_whole_lines
        PASS [   0.009s] ( 58/262) kiana-chord output::tests::buffer_keeps_tail_window
        PASS [   0.009s] ( 59/262) kiana-chord output::tests::buffer_flushes_incomplete_characters
        PASS [   0.010s] ( 60/262) kiana-chord output::tests::buffer_strips_only_the_leading_byte_order_mark
        PASS [   0.009s] ( 61/262) kiana-chord output::tests::head_retention_refuses_skips
        PASS [   0.009s] ( 62/262) kiana-chord output::tests::cuts_on_character_boundaries
        PASS [   0.009s] ( 63/262) kiana-chord output::tests::reports_utf8_byte_length
        PASS [   0.009s] ( 64/262) kiana-chord output::tests::sanitize_keeps_tabs_and_newlines
        PASS [   0.012s] ( 65/262) kiana-chord publish::tests::enqueue_runs_synchronously_when_idle
        PASS [   0.010s] ( 66/262) kiana-chord publish::tests::hold_defers_then_flushes_in_order
        PASS [   0.009s] ( 67/262) kiana-chord publish::tests::nested_hold_keeps_tasks_queued
        PASS [   0.008s] ( 68/262) kiana-chord registry::tests::define_registry_defaults_to_error
        PASS [   0.010s] ( 69/262) kiana-chord publish::tests::reentrant_enqueue_goes_to_the_tail
        PASS [   0.008s] ( 70/262) kiana-chord registry::tests::registration_id_uses_nul_separator
        PASS [   0.008s] ( 71/262) kiana-chord registry::tests::static_view_calls_back_immediately
        PASS [   0.008s] ( 72/262) kiana-chord schema::tests::additional_items_errors_use_the_additional_items_path
        PASS [   0.009s] ( 73/262) kiana-chord schema::tests::clean_object_keeps_prototype_names_but_not_unsafe_ones
        PASS [   0.126s] ( 74/262) kiana-chord delta::diff::tests::bounds_a_wide_object_with_a_root_replacement
        PASS [   0.009s] ( 75/262) kiana-chord schema::tests::default_object_treats_arrays_as_objects
        PASS [   0.008s] ( 76/262) kiana-chord schema::tests::fits_anyof_branches_return_immediately
        PASS [   0.009s] ( 77/262) kiana-chord schema::tests::json_schemas_do_not_default_or_clean
        PASS [   0.008s] ( 78/262) kiana-chord schema::tests::object_fits_uses_typeof_object_for_additional_properties
        PASS [   0.009s] ( 79/262) kiana-chord schema::tests::normalize_coalesces_null_to_empty_object
        PASS [   0.009s] ( 80/262) kiana-chord schema::tests::only_the_top_level_default_survives_json
        PASS [   0.009s] ( 81/262) kiana-chord schema::tests::pattern_uses_javascript_unicode_regexp
        PASS [   0.009s] ( 82/262) kiana-chord schema::tests::strip_live_markers_removes_only_schema_markers
        PASS [   0.009s] ( 83/262) kiana-chord schema::tests::tuple_default_pads_and_clean_slices_only_when_live
        PASS [   0.009s] ( 84/262) kiana-chord sqlite::schema::tests::accepts_identifiers
        PASS [   0.009s] ( 85/262) kiana-chord sqlite::schema::tests::rejects_invalid_identifiers_with_the_reference_message
        PASS [   0.009s] ( 86/262) kiana-chord wire::tests::error_prefix_is_stripped_like_typescript
        PASS [   0.011s] ( 87/262) kiana-chord sqlite::schema::tests::rejects_reserved_prefixes_case_insensitively
        PASS [   0.011s] ( 88/262) kiana-chord wire::tests::explicit_null_payloads_survive_a_round_trip
        PASS [   0.010s] ( 89/262) kiana-chord wire::tests::frame_deserialization_is_as_strict_as_is_frame
        PASS [   0.009s] ( 90/262) kiana-chord wire::tests::frames_use_the_t_tag
        PASS [   0.010s] ( 91/262) kiana-chord wire::tests::protocol_version_is_four
        PASS [   0.016s] ( 92/262) kiana-chord wire::tests::validation_rejects_out_of_range_ids
        PASS [   0.009s] ( 93/262) kiana-chord wire::tests::wire_errors_carry_full_messages
        PASS [   0.011s] ( 94/262) kiana-chord::boundary depends_on_no_kiana_crate_other_than_json_and_telemetry
        PASS [   0.011s] ( 95/262) kiana-chord::boundary has_no_path_dependencies_outside_the_crate_or_workspace
        PASS [   0.011s] ( 96/262) kiana-chord::boundary kiana_telemetry_depends_only_on_the_shared_json_leaf
        PASS [   0.053s] ( 97/262) kiana-chord wire::tests::frame_schema_rejects_loose_shapes
        PASS [   0.008s] ( 98/262) kiana-chord::context derives_telemetry_independently_from_values_and_cancellation
        PASS [   0.024s] ( 99/262) kiana-chord::boundary source_has_no_paths_outside_the_crate
        PASS [   0.021s] (100/262) kiana-chord::boundary source_imports_only_allowed_kiana_crates
        PASS [   0.009s] (101/262) kiana-chord::context inherits_parent_cancellation_and_isolates_child_cancellation
        PASS [   0.009s] (102/262) kiana-chord::context isolates_concurrent_trace_in_branches_and_preserves_results_and_errors
        PASS [   0.008s] (103/262) kiana-chord::context layers_typed_values_without_modifying_parents
        PASS [   0.008s] (104/262) kiana-chord::context masks_caller_cancellation_for_mandatory_cleanup
        PASS [   0.008s] (105/262) kiana-chord::context provides_distinct_empty_root_contexts
        PASS [   0.009s] (106/262) kiana-chord::context stops_waiting_when_the_invocation_is_cancelled
        PASS [   0.012s] (107/262) kiana-chord::contract binds_other_versions_only_through_accepts_adapters
        PASS [   0.010s] (108/262) kiana-chord::contract compares_opaque_members_by_id_and_function_members_structurally
        PASS [   0.013s] (109/262) kiana-chord::contract constants_and_constructor_errors_match_the_typescript_reference
        PASS [   0.009s] (110/262) kiana-chord::contract contract_input_keys_follow_javascript_own_key_order
        PASS [   0.015s] (111/262) kiana-chord::contract contract_from_description_keeps_extra_fields_in_the_fingerprint
        PASS [   0.012s] (112/262) kiana-chord::contract description_json_never_contains_kind_markers
        PASS [   0.010s] (113/262) kiana-chord::contract description_member_accessors_follow_the_kind
        PASS [   0.015s] (114/262) kiana-chord::contract covers_additive_changes_and_refuses_breaking_ones
        PASS [   0.009s] (115/262) kiana-chord::contract local_members_keep_prototype_names_but_drop_proto
        PASS [   0.010s] (116/262) kiana-chord::contract live_contracts_default_but_json_contracts_do_not
        PASS [   0.014s] (117/262) kiana-chord::contract fingerprints_are_stable_and_description_based
        PASS [   0.011s] (118/262) kiana-chord::contract mark_live_schema_is_idempotent
        PASS [   0.013s] (119/262) kiana-chord::contract methods_without_arguments_or_result_describe_without_them
        PASS [   0.011s] (120/262) kiana-chord::contract normalizes_input_and_omits_defaults_from_the_identity
        PASS [   0.010s] (121/262) kiana-chord::contract rejects_reserved_member_names_and_opaque_remote_members
        PASS [   0.012s] (122/262) kiana-chord::contract proto_member_names_follow_javascript_assignment_semantics
        PASS [   0.010s] (123/262) kiana-chord::contract remote_rejects_methods_named_after_object_prototype
        PASS [   0.008s] (124/262) kiana-chord::contract run_all_reports_one_error_or_an_aggregate
        PASS [   0.009s] (125/262) kiana-chord::delta_diff diff_revisions_does_not_mutate_its_inputs
        PASS [   0.008s] (126/262) kiana-chord::delta_ops allows_explicit_growth_and_rejects_deletion_past_the_end
        PASS [   0.008s] (127/262) kiana-chord::delta_ops applies_array_index_rules
        PASS [   0.009s] (128/262) kiana-chord::delta_ops applies_mutable_operations
        PASS [   0.033s] (129/262) kiana-chord::delta_diff diff_revisions_matches_the_typescript_reference
        PASS [   0.012s] (130/262) kiana-chord::delta_ops applies_splices_with_indices_beyond_i64
        PASS [   0.009s] (131/262) kiana-chord::delta_ops array_index_precheck_runs_before_the_verb
        PASS [   0.013s] (132/262) kiana-chord::delta_ops assert_valid_op_accepts_every_decoded_form
        PASS [   0.009s] (133/262) kiana-chord::delta_ops clamps_splice_removal_past_the_end
        PASS [   0.009s] (134/262) kiana-chord::delta_ops clears_decoder_ids_on_a_base_batch
        PASS [   0.008s] (135/262) kiana-chord::delta_ops decoder_keys_huge_ids_as_javascript_numbers
        PASS [   0.009s] (136/262) kiana-chord::delta_ops decoder_path_json_shape
        PASS [   0.009s] (137/262) kiana-chord::delta_ops deleting_an_object_property_keeps_the_remaining_key_order
        PASS [   0.008s] (138/262) kiana-chord::delta_ops error_names_and_messages_match_typescript
        PASS [   0.010s] (139/262) kiana-chord::delta_ops does_not_collide_paths_containing_null_characters
        PASS [   0.070s] (140/262) kiana-chord::delta_ops applies_large_splice_payloads
        PASS [   0.008s] (141/262) kiana-chord::delta_ops huge_numeric_path_segments_are_object_keys
        PASS [   0.008s] (142/262) kiana-chord::delta_ops immutable_application_keeps_the_base_and_payload_untouched
        PASS [   0.008s] (143/262) kiana-chord::delta_ops interns_on_second_use_rather_than_first
        PASS [   0.009s] (144/262) kiana-chord::delta_ops immutable_batches_match_sequential_and_flattened_replay
        PASS [   0.008s] (145/262) kiana-chord::delta_ops interns_paths_omits_adjacent_paths_and_round_trips
        PASS [   0.289s] (146/262) kiana-chord schema::tests::formats_match_typebox
        PASS [   0.008s] (147/262) kiana-chord::delta_ops omits_an_adjacent_repeated_path
        PASS [   0.008s] (148/262) kiana-chord::delta_ops makes_batches_after_a_base_self_contained
        PASS [   0.008s] (149/262) kiana-chord::delta_ops numeric_path_segments_in_the_i64_range_use_javascript_number_keys
        PASS [   0.007s] (150/262) kiana-chord::delta_ops overlap_matches_the_reference
        PASS [   0.007s] (151/262) kiana-chord::delta_ops owned_slice_and_utf16_slicing
        PASS [   0.008s] (152/262) kiana-chord::delta_ops rejects_unknown_verbs_and_malformed_tuples
        PASS [   0.009s] (153/262) kiana-chord::delta_ops rejects_unresolved_short_forms_and_unsafe_interned_paths
        PASS [   0.008s] (154/262) kiana-chord::delta_ops rejects_unsafe_and_malformed_paths
        PASS [   0.009s] (155/262) kiana-chord::delta_ops reserved_names_inside_values_are_plain_keys
        PASS [   0.008s] (156/262) kiana-chord::delta_ops reserved_segments_are_exported
        PASS [   0.010s] (157/262) kiana-chord::delta_ops resets_path_dictionaries_on_a_base
        PASS [   0.010s] (158/262) kiana-chord::delta_ops round_trips_deterministic_mixed_operation_streams
        PASS [   0.008s] (159/262) kiana-chord::delta_ops supports_root_replacement_root_splice_and_permutations
        PASS [   0.009s] (160/262) kiana-chord::delta_ops truncating_a_surrogate_pair_uses_the_replacement_character
        PASS [   0.008s] (161/262) kiana-chord::delta_ops truncation_counts_utf16_units
        PASS [   0.008s] (162/262) kiana-chord::delta_ops validates_decoded_and_wire_vocabularies_separately
        PASS [   0.008s] (163/262) kiana-chord::delta_pending a_leaf_set_in_an_array_element_between_splices_stays_separate
        PASS [   0.010s] (164/262) kiana-chord::delta_ops validates_immutable_operations_before_traversing_the_target
        PASS [   0.007s] (165/262) kiana-chord::delta_pending an_ancestor_primitive_set_between_leaf_ops_below_it
        PASS [   0.009s] (166/262) kiana-chord::delta_pending an_array_set_at_the_end_folds_into_a_later_set_of_that_index
        PASS [   0.008s] (167/262) kiana-chord::delta_pending an_object_set_at_a_parent_clears_leaf_sets_below_it
        PASS [   0.009s] (168/262) kiana-chord::delta_pending deletes_moves_and_splices_clear_the_leaf_index
        PASS [   0.011s] (169/262) kiana-chord::delta_pending interleaved_leaves_then_a_structural_op_then_the_same_leaves
        PASS [   0.009s] (170/262) kiana-chord::delta_pending joins_appends_and_folds_appends_into_a_string_set
        PASS [   0.100s] (171/262) kiana-chord::delta_pending counts_ops_after_folding
        PASS [   0.106s] (172/262) kiana-chord::delta_pending hands_one_batch_over_as_received_whatever_its_size
        PASS [   0.010s] (173/262) kiana-chord::delta_pending keys_of_one_parent_never_collide
        PASS [   0.008s] (174/262) kiana-chord::delta_pending never_mutates_received_batches
        PASS [   0.011s] (175/262) kiana-chord::delta_pending r_drops_everything_before_it
        PASS [   0.154s] (176/262) kiana-chord::delta_pending accumulates_nothing_once_replaced_until_taken_or_a_base_batch
        PASS [   0.009s] (177/262) kiana-chord::delta_pending t_then_a_and_appends_around_a_trim_stay_separate
        PASS [   0.010s] (178/262) kiana-chord::output character_end_walks_back_to_a_boundary
        PASS [   0.010s] (179/262) kiana-chord::output commits_the_first_change_at_once_then_waits_at_least_100ms_and_the_written_size
        PASS [   0.146s] (180/262) kiana-chord::delta_pending keeps_max_pending_ops_and_replaces_past_them
        PASS [   0.010s] (181/262) kiana-chord::output cuts_a_single_line_longer_than_the_byte_limit_on_a_character_boundary
        PASS [   0.008s] (182/262) kiana-chord::output cuts_at_the_byte_limit_on_whole_lines_when_possible
        PASS [   0.008s] (183/262) kiana-chord::output cuts_tails_of_surrogate_edge_cases_exactly_like_buffer
        PASS [   0.009s] (184/262) kiana-chord::output dropping_progress_aborts_an_in_flight_write
        PASS [   0.068s] (185/262) kiana-chord::delta_pending size_counts_pending_after_folding_the_replacement_and_nothing_once_taken
        PASS [   0.011s] (186/262) kiana-chord::output drops_a_byte_order_mark_only_at_the_start_of_the_output
        PASS [   0.013s] (187/262) kiana-chord::output flushes_an_incomplete_character_before_a_string_chunk_and_at_the_end
        PASS [   0.009s] (188/262) kiana-chord::output keeps_a_u_feff_at_the_start_of_a_kept_slice
        PASS [   0.010s] (189/262) kiana-chord::output keeps_exact_slices_of_whole_lines_trailing_newline_included
        PASS [   0.008s] (190/262) kiana-chord::output keeps_exact_totals_across_chunks_and_decodes_utf8_split_across_byte_chunks
        PASS [   0.009s] (191/262) kiana-chord::output keeps_nothing_with_a_zero_limit
        PASS [   0.011s] (192/262) kiana-chord::output keeps_output_within_the_limits_unchanged
        PASS [   0.012s] (193/262) kiana-chord::output output_chunk_text_and_bytes_agree_for_valid_utf8
        PASS [   0.075s] (194/262) kiana-chord::output cuts_tails_exactly_like_buffer_across_deterministic_fuzz_cases
        PASS [   0.019s] (195/262) kiana-chord::output matches_bounding_the_whole_stream_when_several_chunks_arrive_between_snapshots
        PASS [   0.009s] (196/262) kiana-chord::output rejects_the_waiters_of_a_failed_commit_and_reports_its_error
        PASS [   0.009s] (197/262) kiana-chord::output removes_control_characters_but_keeps_tabs_newlines_and_other_text
        PASS [   0.012s] (198/262) kiana-chord::output paces_on_the_clock_it_is_given
        PASS [   0.009s] (199/262) kiana-chord::output sanitizes_the_retained_text_but_counts_the_raw_stream
        PASS [   0.011s] (200/262) kiana-chord::output skip_defaults_match_the_wire_shape
        PASS [   0.015s] (201/262) kiana-chord::output schedules_commits_from_synchronous_code_with_an_injected_clock
        PASS [   0.010s] (202/262) kiana-chord::output stops_storing_head_output_once_the_window_is_full
        PASS [   0.009s] (203/262) kiana-chord::output stops_waits_for_the_commit_in_flight_and_hands_back_waiters_no_commit_covered_yet
        PASS [   0.009s] (204/262) kiana-chord::output system_clock_reports_wall_clock_milliseconds
        PASS [   0.010s] (205/262) kiana-chord::output waits_the_configured_minimum_interval_between_small_commits
        PASS [   0.009s] (206/262) kiana-chord::output_skip counts_skipped_bytes_lines_and_the_final_newline_exactly
        PASS [   0.159s] (207/262) kiana-chord::output_skip keeps_the_same_tail_whenever_progress_snapshots_happen
        PASS [   0.010s] (208/262) kiana-chord::output_skip refuses_skips_for_head_retention
        PASS [   0.018s] (209/262) kiana-chord::schema assert_valid_summary_matches_typescript
        PASS [   0.018s] (210/262) kiana-chord::schema canonical_json_matches_the_typescript_reference
        PASS [   0.034s] (211/262) kiana-chord::schema check_and_errors_match_typescript_for_the_whole_cross_product
        PASS [   0.015s] (212/262) kiana-chord::schema clone_and_clean_reproduce_javascript_key_order_and_drop_unsafe_keys
        PASS [   0.010s] (213/262) kiana-chord::schema cyclic_and_ref_default_and_clean_match_typebox
        PASS [   0.016s] (214/262) kiana-chord::schema default_and_clean_match_the_typescript_pipeline
        PASS [   0.011s] (215/262) kiana-chord::schema dependencies_accept_the_string_array_form
        PASS [   0.322s] (216/262) kiana-chord::output stores_only_the_tail_window_after_each_snapshot
        PASS [   0.025s] (217/262) kiana-chord::schema detailed_error_fixtures_match_typescript
        PASS [   0.024s] (218/262) kiana-chord::schema fits_matches_typescript
        PASS [   0.020s] (219/262) kiana-chord::schema hash64_matches_the_typescript_reference
        PASS [   0.014s] (220/262) kiana-chord::schema if_then_emits_only_the_if_error
        PASS [   0.011s] (221/262) kiana-chord::schema if_then_evaluated_keys_feed_unevaluated_properties
        PASS [   0.013s] (222/262) kiana-chord::schema intersect_default_and_clean_match_typebox
        PASS [   0.009s] (223/262) kiana-chord::schema object_with_pattern_properties_stays_an_object
        PASS [   0.017s] (224/262) kiana-chord::schema normalize_validates_after_defaulting
        PASS [   0.009s] (225/262) kiana-chord::schema prototype_chain_keys_count_as_present
        PASS [   0.008s] (226/262) kiana-chord::schema record_with_a_custom_pattern_cleans_every_key
        PASS [   0.009s] (227/262) kiana-chord::schema unevaluated_properties_and_items_are_checked
        PASS [   0.010s] (228/262) kiana-chord::schema union_priority_sort_keeps_the_first_disjoint_branch
        PASS [   0.009s] (229/262) kiana-chord::schema unique_items_and_one_of_use_numeric_indices
        PASS [   0.010s] (230/262) kiana-chord::sqlite_node binds_blobs_and_text_and_reads_rows
        PASS [   0.010s] (231/262) kiana-chord::sqlite_node binds_positional_parameters_to_anonymous_parameters_only
        PASS [   0.010s] (232/262) kiana-chord::sqlite_node classifies_odd_sql_like_node_sqlite
        PASS [   0.013s] (233/262) kiana-chord::sqlite_node commits_work_done_through_the_transaction_handle_and_closes_idempotently
        PASS [   0.012s] (234/262) kiana-chord::sqlite_node configures_connection_defaults_and_accepts_explicit_settings
        PASS [   0.011s] (235/262) kiana-chord::sqlite_node does_not_preserve_the_callback_error_when_rollback_itself_fails
        PASS [   0.450s] (236/262) kiana-chord::output_skip matches_the_full_stream_for_every_legal_skip_pattern
        PASS [   0.011s] (237/262) kiana-chord::sqlite_node dropping_a_queued_transaction_releases_its_turn
        PASS [   0.010s] (238/262) kiana-chord::sqlite_node dropping_an_unpolled_queued_transaction_does_not_block_the_queue
        PASS [   0.011s] (239/262) kiana-chord::sqlite_node dropping_an_unpolled_transaction_releases_the_queue
        PASS [   0.010s] (240/262) kiana-chord::sqlite_node ignores_invalid_trailing_statements_like_node_sqlite
        PASS [   0.010s] (241/262) kiana-chord::sqlite_node prepares_only_the_first_statement_of_a_multi_statement_string
        PASS [   0.010s] (242/262) kiana-chord::sqlite_node queues_database_calls_made_synchronously_by_a_transaction_that_started_immediately
        PASS [   0.010s] (243/262) kiana-chord::sqlite_node queues_ordinary_operations_behind_an_active_transaction
        PASS [   0.011s] (244/262) kiana-chord::sqlite_node rejects_a_transaction_handle_used_after_its_transaction_settles
        PASS [   0.011s] (245/262) kiana-chord::sqlite_node rejects_integers_outside_the_javascript_safe_range
        PASS [   0.115s] (246/262) kiana-chord::sqlite_node cancelling_a_running_transaction_rolls_back_and_keeps_the_queue_usable
        PASS [   0.016s] (247/262) kiana-chord::sqlite_node rejects_double_quoted_string_literals_like_node_sqlite
        PASS [   0.012s] (248/262) kiana-chord::sqlite_node rejects_invalid_migration_versions_before_touching_the_database
        PASS [   0.010s] (249/262) kiana-chord::sqlite_node rejects_operations_after_close_with_node_messages
        PASS [   0.010s] (250/262) kiana-chord::sqlite_node rejects_sql_without_statements_like_node_sqlite
        PASS [   0.009s] (251/262) kiana-chord::sqlite_node reports_mkdir_failures_with_node_fs_text
        PASS [   0.008s] (252/262) kiana-chord::sqlite_node reports_sqlite_open_failures_with_node_text
        PASS [   0.011s] (253/262) kiana-chord::sqlite_node reports_sqlite_messages_without_rusqlite_statement_context
        PASS [   0.011s] (254/262) kiana-chord::sqlite_node rolls_initial_bootstrap_and_every_pending_migration_back_together
        PASS [   0.011s] (255/262) kiana-chord::sqlite_node run_executes_row_returning_statements_and_binds_missing_parameters_to_null
        PASS [   0.010s] (256/262) kiana-chord::sqlite_node run_rejects_extra_parameters_like_node_sqlite
        PASS [   0.010s] (257/262) kiana-chord::sqlite_node serializes_concurrent_transactions
        PASS [   0.012s] (258/262) kiana-chord::sqlite_node runs_operations_in_call_order_whether_they_start_immediately_or_wait
        PASS [   0.010s] (259/262) kiana-chord::sqlite_node tracks_independent_histories_and_skips_migrations_already_applied
        PASS [   0.009s] (260/262) kiana-chord::types reference_types_compile_and_keep_their_shape
        PASS [   0.010s] (261/262) kiana-chord::sqlite_node validates_prefixes_and_migration_table_identifiers_before_executing_sql
        PASS [   0.819s] (262/262) kiana-chord::delta_pending keeps_one_op_per_leaf_path_however_many_commits_write_it
────────────
     Summary [   1.467s] 262 tests run: 262 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code></summary>

```text
[PASS] ratchet (scanned_files=1771, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1771)
Architecture checks: PASS (2/2)
```

</details>

### 首次运行指定全仓架构命令的输出

```text
[FAIL] ratchet (scanned_files=1769, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-tui/src/tui/focus_tree.rs: prod_lines 610 exceeds limit 600
[PASS] serde (scanned_files=1769)
Architecture checks: FAIL (1/2)
```

### 拆分前的全仓架构输出

```text
[FAIL] ratchet (scanned_files=1722, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-env/src/pty/mod.rs: prod_lines 509 exceeds limit 508
  crates/kiana-env/src/watch/mod.rs: inline_test_lines 522 exceeds limit 521
  crates/kiana-env/src/watch/native.rs: prod_lines 216 exceeds limit 214
  crates/kiana-tui/src/terminal.rs: prod_lines 2074 exceeds limit 2072
[PASS] serde (scanned_files=1722)
Architecture checks: FAIL (1/2)
```
