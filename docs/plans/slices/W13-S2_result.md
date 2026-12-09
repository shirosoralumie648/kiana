# W13-S2 实施与验收结果

任务书指定的六条验收命令均退出 `0`。严格 Clippy 零告警，Nextest 共通过 144 项（含 12 项 PM v2 消融集成测试），架构检查 5/5 通过，严格 WASM 可移植性检查 7/7 通过。

## 实施

实施前核对了 W11-S1、W11-S2 与 W13-S1 的交付记录，以及当前工作树中的会话层功能门。

PM v2 消融覆盖旧版基线与 M0 → M1 → M2a → M2b → M2c → M3。评测档位映射到会话层的累积功能门，旧版基线由评测驱动提供运行环境。[pm_v2_ablation.rs](../../../crates/kiana-evals/src/pm_v2_ablation.rs)

| 评测档位 | 会话功能门 | 本级增量 |
| --- | --- | --- |
| `BaselineLegacy` | `Off` | 旧版基线 |
| `M0CacheHysteresisThinking` | `M0Only` | 缓存断点、思考档位继承、滞回清理 |
| `M1WorkbenchClm` | `M1WorkbenchClm` | 两区工作台和受限 PM 角色 |
| `M2aMemoAgent` | `M2aMemo` | Memo 混合召回 |
| `M2bConformalDecisionGate` | `M2bConformalGate` | 共形路由决策与弃权 |
| `M2cSubPmContract` | `M2cSubPm` | Sub-PM 派工与并行契约 |
| `M3AlwaysOnSkillCard` | `M3AlwaysOnSkillCard` | Always-On 事件过滤与 SkillCard 演进 |

- 误切率和弃权率分别使用各自的累计次数除以累计路由决策数。两个比率在决策数为零或任一试次的误切与弃权合计超出决策数时为 `null`。路由及投毒计数以 `u128` 汇总，并在规范 JSON 中按十进制字符串输出，以保留宽整数精度。
- `passes_promotion_gate` 要求按相邻档位比较，两个档位使用相同任务 ID 集合，每个任务在每组提交一条独立验收结果。候选需在至少两个不同任务上由失败转为通过，且改善数大于退化数。M2b 及后续档位要求有效的候选路由观测，提前提供路由计数的候选同样受限。门禁通过整数比较执行 `≤ 1%`，恰好 `1%` 可通过，超限即拦截。报告分别累计 SkillCard 投毒拦截和漏拦次数，出现漏拦即拦截候选晋升。
- 旧试次 JSON 通过字段默认值继续用于描述性比较，具备完整任务配对的报告才可用于晋升。集成测试覆盖所有相邻档位、配置序列化、运行顺序独立性、无效路由计数、浮点舍入边界、投毒计数及配对拒绝场景。[评测集成测试](../../../crates/kiana-evals/tests/pm_v2_ablation.rs)
- Clippy 的五处诊断已处理。`docker.rs` 和 `harness.rs` 补齐文档列表边界，`native.rs` 为异步返回值补充明确的 `must_use` 提示，`work_d2_ablation.rs` 在单线程会话接口要求的 `Arc` 构造处使用带理由的局部 `expect`。首轮架构检查发现这些改动超出既有行数上限，收拢相邻文档和表达式后重跑了整套验收。
- `pm_v2_ablation.rs` 共 297 行，最长函数 63 行。本次源代码修改仅位于 `kiana-evals`，新增序列化沿用仓库的规范 JSON 路径。工作区及 `kiana-evals` 的 `Cargo.toml` 和工作区 `Cargo.lock` 前后 SHA-256 一致。Git 操作限于只读检查。

同预算、独立验收和留出任务由评测驱动提供。此次验收验证评测逻辑，范围为本地测试夹具和仓库检查。

## 验收命令与真实输出

六条命令在同一个 Bash 环境中依次执行。以下输出合并记录了标准输出和标准错误。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `cargo fmt -p kiana-evals -- --check`

退出码 `0`。

标准输出和标准错误均为空。

### 2. `cargo check -p kiana-evals --all-targets`

退出码 `0`。

```text
    Checking kiana-evals v0.1.0 (/home/ctyun/code/kiana/crates/kiana-evals)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.94s
```

### 3. `cargo clippy -p kiana-evals --lib --bins --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-evals v0.1.0 (/home/ctyun/code/kiana/crates/kiana-evals)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.44s
```

### 4. `cargo nextest run -p kiana-evals --test pm_v2_ablation --test report --test work_d2_ablation --lib --test-threads 4`

退出码 `0`。

<details>
<summary>完整 Nextest 输出</summary>

```text
   Compiling kiana-evals v0.1.0 (/home/ctyun/code/kiana/crates/kiana-evals)
    Finished `test` profile [unoptimized] target(s) in 10.63s
────────────
 Nextest run ID 730ac13d-7ff3-451f-8276-9b57db59cb4a with nextest profile: default
    Starting 144 tests across 4 binaries
        PASS [   0.009s] (  1/144) kiana-evals cli::tests::container_path_normalizes_relative_and_absolute_paths
        PASS [   0.009s] (  2/144) kiana-evals cli::tests::artifact_run_id_has_the_timestamp_and_uuid_shape
        PASS [   0.010s] (  3/144) kiana-evals cli::tests::compare_discovery_ignores_order_but_not_identity
        PASS [   0.013s] (  4/144) kiana-evals cli::tests::cli_model_selection_requires_both_options
        PASS [   0.010s] (  5/144) kiana-evals cli::tests::default_eval_files_include_every_docs_eval_asset
        PASS [   0.011s] (  6/144) kiana-evals cli::tests::container_path_rejects_paths_outside_the_package
        PASS [   0.013s] (  7/144) kiana-evals cli::tests::default_eval_files_do_not_follow_symlinked_directories
        PASS [   0.013s] (  8/144) kiana-evals cli::tests::default_eval_files_skip_unreadable_directories
        PASS [   0.010s] (  9/144) kiana-evals cli::tests::environment_model_selection_requires_both_variables
        PASS [   0.010s] ( 10/144) kiana-evals cli::tests::docs_eval_suffix_wins_over_every_other_rule
        PASS [   0.009s] ( 11/144) kiana-evals cli::tests::filter_options_require_a_truthy_value
        PASS [   0.009s] ( 12/144) kiana-evals cli::tests::js_number_matches_ecmascript_to_number
        PASS [   0.010s] ( 13/144) kiana-evals cli::tests::normalize_discovered_file_strips_the_container_prefix
        PASS [   0.011s] ( 14/144) kiana-evals cli::tests::read_file_node_reports_node_system_errors
        PASS [   0.010s] ( 15/144) kiana-evals cli::tests::runner_options_accept_separate_and_equals_forms
        PASS [   0.010s] ( 16/144) kiana-evals cli::tests::runs_per_variant_uses_js_number_conversion
        PASS [   0.009s] ( 17/144) kiana-evals cli::tests::test_name_pattern_prefix_requires_a_value
        PASS [   0.008s] ( 18/144) kiana-evals cli::tests::unknown_arguments_are_rejected_verbatim
        PASS [   0.010s] ( 19/144) kiana-evals cli::tests::write_file_node_reports_node_system_errors
        PASS [   0.012s] ( 20/144) kiana-evals docker::tests::create_dir_all_mode_creates_nested_directories
        PASS [   0.010s] ( 21/144) kiana-evals docker::tests::create_dir_all_mode_reports_a_dangling_symlink_ancestor_as_enotdir
        PASS [   0.010s] ( 22/144) kiana-evals docker::tests::create_dir_all_mode_reports_the_failing_component
        PASS [   0.010s] ( 23/144) kiana-evals docker::tests::create_dir_all_mode_sync_reports_the_original_path_for_a_dangling_symlink_ancestor
        PASS [   0.013s] ( 24/144) kiana-evals docker::tests::create_dir_all_mode_sync_reports_the_original_path_for_deep_failures
        PASS [   0.012s] ( 25/144) kiana-evals docker::tests::docker_args_creates_the_output_directory_with_mode_0700
        PASS [   0.011s] ( 26/144) kiana-evals docker::tests::eval_auth_path_matches_node_join_and_homedir_semantics
        PASS [   0.015s] ( 27/144) kiana-evals docker::tests::docker_args_match_the_spec_vector
        PASS [   0.011s] ( 28/144) kiana-evals docker::tests::execute_formats_spawn_failures_like_spawn_sync
        PASS [   0.013s] ( 29/144) kiana-evals docker::tests::exact_test_name_escapes_the_js_regex_metacharacters
        PASS [   0.014s] ( 30/144) kiana-evals docker::tests::execute_falls_back_to_the_shell_for_enoexec
        PASS [   0.011s] ( 31/144) kiana-evals docker::tests::js_resolve_and_relative_match_node_path
        PASS [   0.011s] ( 32/144) kiana-evals docker::tests::node_system_error_formats_like_a_node_system_error
        PASS [   0.011s] ( 33/144) kiana-evals docker::tests::lexical_normalize_matches_node_path_rules
        PASS [   0.011s] ( 34/144) kiana-evals docker::tests::require_eval_auth_file_accepts_an_object_with_the_provider_key
        PASS [   0.012s] ( 35/144) kiana-evals docker::tests::require_eval_auth_file_reads_kiana_coding_agent_dir_from_the_environment
        PASS [   0.012s] ( 36/144) kiana-evals docker::tests::require_eval_auth_file_reports_a_directory_at_the_auth_path
        PASS [   0.011s] ( 37/144) kiana-evals docker::tests::require_eval_auth_file_reports_invalid_json
        PASS [   0.013s] ( 38/144) kiana-evals docker::tests::require_eval_auth_file_rejects_non_objects_and_missing_keys
        PASS [   0.013s] ( 39/144) kiana-evals docker::tests::require_eval_auth_file_reports_a_missing_file
        PASS [   0.009s] ( 40/144) kiana-evals docker::tests::require_eval_auth_file_reports_unreadable_files_as_invalid
        PASS [   0.009s] ( 41/144) kiana-evals docker::tests::task_directory_name_distinguishes_each_identity_field
        PASS [   0.009s] ( 42/144) kiana-evals docker::tests::task_directory_name_matches_the_ts_golden_hash
        PASS [   0.012s] ( 43/144) kiana-evals docker::tests::require_eval_auth_file_uses_json_parse_semantics
        PASS [   0.010s] ( 44/144) kiana-evals harness::sandbox_regressions::sandbox_identity_excludes_sentinel_and_out_of_range_values
        PASS [   0.011s] ( 45/144) kiana-evals docker::tests::windows_home_directory_prefers_userprofile_over_the_profile_api
        PASS [   0.012s] ( 46/144) kiana-evals harness::sandbox_regressions::symlinks_do_not_redirect_chown_or_cache_permissions
        PASS [   0.013s] ( 47/144) kiana-evals harness::tests::aborted_token_scope_uses_the_node_abort_error_message
        PASS [   0.011s] ( 48/144) kiana-evals harness::tests::complete_harness_run_merges_artifacts_recorded_during_the_run
        PASS [   0.011s] ( 49/144) kiana-evals harness::tests::early_failures_attach_a_synthetic_failed_run
        PASS [   0.011s] ( 50/144) kiana-evals harness::tests::explicit_abort_reasons_are_preserved
        PASS [   0.010s] ( 51/144) kiana-evals harness::tests::incomplete_documentation_sections_are_rejected
        PASS [   0.010s] ( 52/144) kiana-evals harness::tests::invalid_documentation_variant_is_a_type_error
        PASS [   0.010s] ( 53/144) kiana-evals harness::tests::js_number_values_use_javascript_number_formatting
        PASS [   0.010s] ( 54/144) kiana-evals harness::tests::mkdtemp_errors_include_the_generated_suffix
        PASS [   0.009s] ( 55/144) kiana-evals harness::tests::node_fs_error_text_matches_node_libuv
        PASS [   0.010s] ( 56/144) kiana-evals harness::tests::node_read_file_labels_read_phase_errors_like_node
        PASS [   0.013s] ( 57/144) kiana-evals harness::tests::node_rm_recursive_matches_force_recursive_remove
        PASS [   0.012s] ( 58/144) kiana-evals harness::tests::system_error_serialization_matches_vitest_evals
        PASS [   0.011s] ( 59/144) kiana-evals harness::tests::usage_metadata_numbers_serialize_like_javascript
        PASS [   0.011s] ( 60/144) kiana-evals harness::tests::usage_metadata_numbers_use_ecmascript_formatting
        PASS [   0.011s] ( 61/144) kiana-evals harness::tests::workspace_fixture_path_errors_are_type_errors
        PASS [   0.013s] ( 62/144) kiana-evals harness::tests::workspace_fixture_conflicts_use_node_fs_error_text
        PASS [   0.009s] ( 63/144) kiana-evals native::bounded_pipe_tests::read_pipe_bounded_caps_memory_and_marks_truncated
        PASS [   0.009s] ( 64/144) kiana-evals plan::tests::keeps_untrimmed_parts_and_rejects_unsafe_run_counts
        PASS [   0.010s] ( 65/144) kiana-evals plan::tests::rejects_names_with_the_wrong_shape
        PASS [   0.011s] ( 66/144) kiana-evals plan::tests::rejects_non_arrays_and_invalid_records
        PASS [   0.010s] ( 67/144) kiana-evals report::tests::color_support_matches_node_should_colorize
        PASS [   0.010s] ( 68/144) kiana-evals report::tests::difference_matches_node_to_precision_15
        PASS [   0.010s] ( 69/144) kiana-evals report::tests::formats_numbers_like_json_stringify
        PASS [   0.008s] ( 70/144) kiana-evals report::tests::formats_numbers_like_number_to_string
        PASS [   0.009s] ( 71/144) kiana-evals report::tests::locale_comparison_matches_icu_for_control_characters
        PASS [   0.012s] ( 72/144) kiana-evals report::tests::locale_comparison_matches_icu_on_random_ascii_pairs
        PASS [   0.009s] ( 73/144) kiana-evals report::tests::optional_helpers_follow_typescript
        PASS [   0.008s] ( 74/144) kiana-evals report::tests::rewrites_v8_only_numbers_and_lone_surrogates
        PASS [   0.010s] ( 75/144) kiana-evals report::tests::serializes_number_fields_through_raw_value
        PASS [   0.008s] ( 76/144) kiana-evals report::tests::style_bold_wraps_only_when_colorized
        PASS [   0.008s] ( 77/144) kiana-evals serialization_tests::persisted_numbers_and_numeric_keys_follow_javascript
        PASS [   0.008s] ( 78/144) kiana-evals::pm_v2_ablation comparison_handles_unavailable_and_unequal_samples
        PASS [   0.094s] ( 79/144) kiana-evals native::bounded_pipe_tests::collect_bounded_pipe_enforces_deadline_and_keeps_prefix
        PASS [   0.008s] ( 80/144) kiana-evals::pm_v2_ablation comparison_uses_weighted_cache_hits_and_emits_order_independent_json
        PASS [   0.008s] ( 81/144) kiana-evals::pm_v2_ablation configuration_selects_the_session_feature_gate_and_roles
        PASS [   0.008s] ( 82/144) kiana-evals::pm_v2_ablation m1_keeps_zone_a_bytes_and_hash_stable_during_zone_b_updates
        PASS [   0.010s] ( 83/144) kiana-evals::pm_v2_ablation each_adjacent_stage_can_be_promoted_with_paired_multi_task_net_benefit
        PASS [   0.010s] ( 84/144) kiana-evals::pm_v2_ablation m1_coordinator_uses_bounded_source_and_artifact_peeks
        PASS [   0.008s] ( 85/144) kiana-evals::pm_v2_ablation old_run_json_still_loads_for_descriptive_comparison
        PASS [   0.008s] ( 86/144) kiana-evals::pm_v2_ablation promotion_rejects_single_task_ties_and_nonadjacent_stages
        PASS [   0.008s] ( 87/144) kiana-evals::pm_v2_ablation promotion_rejects_duplicate_unmatched_and_missing_task_ids
        PASS [   0.008s] ( 88/144) kiana-evals::pm_v2_ablation routing_gate_uses_weighted_rates_and_rejects_any_value_above_one_percent
        PASS [   0.010s] ( 89/144) kiana-evals::pm_v2_ablation routing_gate_rejects_missing_or_inconsistent_decisions
        PASS [   0.010s] ( 90/144) kiana-evals::pm_v2_ablation skill_card_reports_blocked_poisoning_and_rejects_admitted_poisoning
        PASS [   0.008s] ( 91/144) kiana-evals::report errored_observation_is_identity_only
        PASS [   0.012s] ( 92/144) kiana-evals::report accepts_lone_surrogate_escapes
        PASS [   0.013s] ( 93/144) kiana-evals::report duplicate_typed_fields_take_the_last_value
        PASS [   0.011s] ( 94/144) kiana-evals::report harness_only_failed_case_is_errored
        PASS [   0.011s] ( 95/144) kiana-evals::report ignores_a_non_string_session_artifact
        PASS [   0.012s] ( 96/144) kiana-evals::report ignores_overflowing_file_timestamps
        PASS [   0.012s] ( 97/144) kiana-evals::report ignores_overflowing_numbers_in_unknown_passthrough_fields
        PASS [   0.010s] ( 98/144) kiana-evals::report last_duplicate_key_wins_like_json_parse
        PASS [   0.008s] ( 99/144) kiana-evals::report maps_failed_infrastructure_to_errored
        PASS [   0.008s] (100/144) kiana-evals::report maps_statuses_to_skipped
        PASS [   0.008s] (101/144) kiana-evals::report maps_pending_and_passed_statuses
        PASS [   0.009s] (102/144) kiana-evals::report missing_or_malformed_reports_are_errored_observations
        PASS [   0.008s] (103/144) kiana-evals::report observations_round_trip_through_json
        PASS [   0.010s] (104/144) kiana-evals::report persist_session_errors_use_node_system_error_text
        PASS [   0.011s] (105/144) kiana-evals::report persists_the_session_before_rejecting_an_invalid_score
        PASS [   0.010s] (106/144) kiana-evals::report persists_the_session_before_rejecting_invalid_metrics
        PASS [   0.010s] (107/144) kiana-evals::report persists_the_session_with_owner_only_permissions
        PASS [   0.009s] (108/144) kiana-evals::report preserves_a_pending_outcome_when_no_harness_run_exists
        PASS [   0.010s] (109/144) kiana-evals::report preserves_a_skipped_outcome_when_no_harness_run_exists
        PASS [   0.010s] (110/144) kiana-evals::report preserves_metrics_from_a_failed_eval_with_a_partial_harness_run
        PASS [   0.010s] (111/144) kiana-evals::report reads_a_scored_harness_run_and_persists_the_session_artifact
        PASS [   0.012s] (112/144) kiana-evals::report records_an_errored_outcome_when_a_completed_harness_run_contains_errors
        PASS [   0.013s] (113/144) kiana-evals::report records_an_errored_outcome_when_a_passed_eval_has_no_harness_run
        PASS [   0.011s] (114/144) kiana-evals::report records_an_errored_outcome_when_the_reported_model_does_not_match_the_task
        PASS [   0.009s] (115/144) kiana-evals::report rejects_a_mismatched_assertion_name
        PASS [   0.012s] (116/144) kiana-evals::report records_an_unscored_outcome_when_a_completed_eval_has_no_score
        PASS [   0.012s] (117/144) kiana-evals::report rejects_an_overflowing_assertion_duration
        PASS [   0.011s] (118/144) kiana-evals::report rejects_an_overflowing_usage_metric
        PASS [   0.012s] (119/144) kiana-evals::report rejects_incomplete_harness_runs
        PASS [   0.010s] (120/144) kiana-evals::report rejects_non_numeric_metadata_metrics
        PASS [   0.011s] (121/144) kiana-evals::report rejects_null_eval_meta
        PASS [   0.011s] (122/144) kiana-evals::report rejects_null_optional_fields
        PASS [   0.010s] (123/144) kiana-evals::report rejects_null_transcript_duration
        PASS [   0.011s] (124/144) kiana-evals::report rejects_unknown_harness_run_fields
        PASS [   0.012s] (125/144) kiana-evals::report rejects_overflowing_numbers_inside_the_harness_meta
        PASS [   0.017s] (126/144) kiana-evals::report rejects_unknown_eval_meta_fields
        PASS [   0.011s] (127/144) kiana-evals::report rejects_unknown_transcript_event_fields
        PASS [   0.012s] (128/144) kiana-evals::report rejects_unknown_tool_call_fields
        PASS [   0.013s] (129/144) kiana-evals::report requires_exactly_one_assertion
        PASS [   0.013s] (130/144) kiana-evals::report skipped_outcome_returns_before_persisting_sessions
        PASS [   0.015s] (131/144) kiana-evals::report session_directory_name_matches_node_sha256
        PASS [   0.013s] (132/144) kiana-evals::report still_scores_a_completed_eval_when_the_session_artifact_is_missing
        PASS [   0.010s] (133/144) kiana-evals::report transcript_events_serialize_with_typescript_key_order
        PASS [   0.013s] (134/144) kiana-evals::report synthesizes_a_passing_score_when_only_harness_meta_exists
        PASS [   0.011s] (135/144) kiana-evals::report treats_an_empty_provider_or_model_as_errored
        PASS [   0.011s] (136/144) kiana-evals::report treats_an_overflowing_avg_score_as_unscored
        PASS [   0.017s] (137/144) kiana-evals::report treats_a_zero_score_as_scored_data
        PASS [   0.012s] (138/144) kiana-evals::report treats_an_overflowing_score_item_as_null
        PASS [   0.011s] (139/144) kiana-evals::report unscored_observation_json_omits_score
        PASS [   0.024s] (140/144) kiana-evals::work_d2_ablation work_d2_metrics_compute_pass_pow_k_false_completion_false_accept_and_unknown_cache
        PASS [   0.359s] (141/144) kiana-evals::work_d2_ablation work_d2_report_canonical_json_is_byte_stable_and_recomputable
        PASS [   0.673s] (142/144) kiana-evals::work_d2_ablation work_d2_promotion_gate_blocks_on_missing_evidence_unmeasured_endpoint_or_risk_breach
        PASS [   1.303s] (143/144) kiana-evals::work_d2_ablation work_d2_four_arms_run_through_real_session_path_with_complete_pairing
        PASS [   2.512s] (144/144) kiana-evals native::bounded_pipe_tests::deadline_includes_descendant_holding_noisy_pipe
────────────
     Summary [   2.683s] 144 tests run: 144 passed, 0 skipped
```

</details>

### 5. `python3 scripts/check_architecture.py`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1830, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] dag
[PASS] serde (scanned_files=1830)
[PASS] docs
[PASS] hygiene (scanned_files=1830)
Architecture checks: PASS (5/5)
```

### 6. `python3 scripts/check_wasm_portability.py --strict-all`

退出码 `0`。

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
