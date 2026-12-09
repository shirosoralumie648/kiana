# W8-S2 实施与验收结果

实施日期为 2026-12-02。生产改动集中在 `crates/kiana-evals`。

## 数字格式化与依赖检查

`report.rs` 移除了重复的 `ryu` 分解和指数格式化。`format_json_number` 将有限数交给 `kiana_json::js_num::format_js_number`，将 `NaN`、正无穷和负无穷写成 `null`。Docker 与评测 harness 的原有调用已同步迁移。数字格式黄金断言保留原期望值。

任务书与磁盘上的依赖契约存在一处差异。当前 `kiana_json::js_num::format_js_number` 会将所有非有限数写成 `null`。为保留 JavaScript `String(number)` 的字符串拼写，`format_js_string` 将有限数直接交给该函数，将非有限数交给同一模块的 `to_radix_string(value, 10)`。两条路径都复用 `kiana-json`，符合本切片的 crate 范围。

## PM v2 消融档位

| JSON 配置值 | 会话开关 | 档位契约 |
| --- | --- | --- |
| `baseline_legacy` | `Off` | 旧版编排观测使用此档，无滞回和两区 CLM |
| `m0_cache_hysteresis_thinking` | `M0Only` | Anthropic 最多四个前缀缓存断点、子代理继承思考档位，以及 120K/40K 滞回批量清理 |
| `m1_workbench_clm` | `M1WorkbenchClm` | 在 M0 上增加 `MasterPm`、`Scout`、`Builder`、`Verifier`，两区 `workbench.md`，以及有界的 `peek_source` 和 `peek_artifact` |

`PmV2RunMetrics` 记录每次运行的档位、提示与缓存命中 token、输出 token、验收结果、耗时及 Zone A 稳定性。比较函数复用 D2 的命中率与相对收益计算。缓存命中率为总命中 token 除以总提示 token，通过率为通过试次数除以组内试次数。两个增量均为候选减基线。token 节省比例为基线与候选的每次运行平均总 token 差值除以基线均值，其中总 token 为提示和输出之和。报告同时给出运行数和平均耗时。M1 的 Zone A 稳定性取组内所有运行的合取。

空组或混入多个档位的组没有档位汇总。零提示 token 或无效缓存计数使缓存率不可用。零基线均值使节省比例不可用。缺失值在 JSON 中写作 `null`。整数加总采用 `u128`，比率和均值使用 `f64`。报告通过既有 `kiana-evals` 序列化入口调用 `kiana_json::js_object::stringify`，集成测试逐字比对 JSON，并验证反转组内输入顺序后的结果一致。

当前会话执行路径直接应用 M0 硬化。`Off` 是评测档位对照标记，旧版真实试次需要由评测驱动提供旧运行环境。本次验证使用本地夹具。晋升比较提供指标，实际晋升仍需同预算的配对评测证据。

使用架构检查脚本的计算方式，新生产模块共 137 行，最长函数 38 行，内联测试 0 行。新增档位测试单独存放在 `tests/pm_v2_ablation.rs`。生产代码禁用序列化调用检查为零违规。

## 指定验收

使用任务书指定的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-evals -- --check` | 0 | 无输出，格式通过 |
| `cargo check -p kiana-evals --all-targets` | 0 | `Finished dev profile`，耗时 3.55 秒 |
| `cargo clippy -p kiana-evals --lib --test pm_v2_ablation -- -D warnings` | 101 | `kiana-ai`、`kiana-sandbox` 和 `kiana-tui` 的既有诊断阻塞 |
| `cargo nextest run -p kiana-evals --test pm_v2_ablation --lib --test-threads 4` | 0 | 84 项通过，包含 5 项新增集成测试，0 项跳过 |
| `python3 scripts/check_architecture.py` | 0 | 全仓 5/5 通过 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个 crate 全部通过，依赖阻塞为 0 |
| `python3 scripts/check_architecture.py --check-dag` | 0 | `[PASS] dag`，全仓 0 项违规 |

严格 Clippy 的失败来自 `kiana-ai/build.rs` 的三处禁用序列化调用、`kiana-sandbox/src/spawn.rs` 的一处可折叠条件，以及 `kiana-tui` 的三处定长分块与三处复杂类型诊断。修正这些位置超出本切片的 crate 范围。全量架构检查的首次执行报告 harness 超过生产行数上限一行，同一调用点的注释收紧后，最终执行通过。

### 指定命令的实际输出

`cargo fmt -p kiana-evals -- --check` 无标准输出或标准错误。

<details>
<summary><code>cargo check -p kiana-evals --all-targets</code></summary>

```text
    Checking kiana-evals v0.1.0 (/home/ctyun/code/kiana/crates/kiana-evals)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.55s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-evals --lib --test pm_v2_ablation -- -D warnings</code></summary>

```text
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
    |
279 |         serde_json::to_string(&Value::Object(document)).expect("catalog document is serializable");
    |         ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
    |
344 |     serde_json::to_string(&value).expect("structure is serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
    |
568 |     serde_json::to_string(value).expect("strings are serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: could not compile `kiana-ai` (build script) due to 3 previous errors
warning: build failed, waiting for other jobs to finish...
error: this `if` statement can be collapsed
   --> crates/kiana-sandbox/src/spawn.rs:146:21
    |
146 | /                     if let Some(fd) = status_fd {
147 | |                         if libc::dup2(fd, 3) == -1 || libc::fcntl(3, libc::F_SETFD, 0) == -1 {
148 | |                             return Err(std::io::Error::last_os_error());
149 | |                         }
150 | |                     }
    | |_____________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `-D clippy::collapsible-if` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::collapsible_if)]`
help: collapse nested if block
    |
146 ~                     if let Some(fd) = status_fd
147 ~                         && (libc::dup2(fd, 3) == -1 || libc::fcntl(3, libc::F_SETFD, 0) == -1) {
148 |                             return Err(std::io::Error::last_os_error());
149 ~                         }
    |

error: could not compile `kiana-sandbox` (lib) due to 1 previous error
error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    = note: you can access the chunks using `blocks.0.iter()`, and the remainder using `blocks.1`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks
    = note: `-D clippy::chunks-exact-to-as-chunks` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::chunks_exact_to_as_chunks)]`

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<4>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/terminal.rs:741:15
    |
741 |     stdin_rx: Option<std::rc::Rc<std::sync::mpsc::Receiver<(Instant, Vec<u8>)>>>,
    |               ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `-D clippy::type-complexity` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::type_complexity)]`

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:967:36
    |
967 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: very complex type used. Consider factoring parts into `type` definitions
    --> crates/kiana-tui/src/tui.rs:1052:14
     |
1052 |     pending: RefCell<std::collections::VecDeque<Box<dyn FnOnce(&mut dyn Tui)>>>,
     |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: could not compile `kiana-tui` (lib) due to 6 previous errors
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-evals --test pm_v2_ablation --lib --test-threads 4</code></summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.57s
────────────
 Nextest run ID efd86bd8-08ae-461c-bc27-4aaddd92d9ba with nextest profile: default
    Starting 84 tests across 2 binaries
        PASS [   0.009s] ( 1/84) kiana-evals cli::tests::cli_model_selection_requires_both_options
        PASS [   0.010s] ( 2/84) kiana-evals cli::tests::container_path_normalizes_relative_and_absolute_paths
        PASS [   0.010s] ( 3/84) kiana-evals cli::tests::compare_discovery_ignores_order_but_not_identity
        PASS [   0.010s] ( 4/84) kiana-evals cli::tests::artifact_run_id_has_the_timestamp_and_uuid_shape
        PASS [   0.010s] ( 5/84) kiana-evals cli::tests::default_eval_files_include_every_docs_eval_asset
        PASS [   0.010s] ( 6/84) kiana-evals cli::tests::container_path_rejects_paths_outside_the_package
        PASS [   0.010s] ( 7/84) kiana-evals cli::tests::default_eval_files_skip_unreadable_directories
        PASS [   0.011s] ( 8/84) kiana-evals cli::tests::default_eval_files_do_not_follow_symlinked_directories
        PASS [   0.010s] ( 9/84) kiana-evals cli::tests::environment_model_selection_requires_both_variables
        PASS [   0.010s] (10/84) kiana-evals cli::tests::filter_options_require_a_truthy_value
        PASS [   0.009s] (11/84) kiana-evals cli::tests::js_number_matches_ecmascript_to_number
        PASS [   0.011s] (12/84) kiana-evals cli::tests::docs_eval_suffix_wins_over_every_other_rule
        PASS [   0.010s] (13/84) kiana-evals cli::tests::normalize_discovered_file_strips_the_container_prefix
        PASS [   0.010s] (14/84) kiana-evals cli::tests::runner_options_accept_separate_and_equals_forms
        PASS [   0.011s] (15/84) kiana-evals cli::tests::runs_per_variant_uses_js_number_conversion
        PASS [   0.012s] (16/84) kiana-evals cli::tests::read_file_node_reports_node_system_errors
        PASS [   0.010s] (17/84) kiana-evals cli::tests::unknown_arguments_are_rejected_verbatim
        PASS [   0.011s] (18/84) kiana-evals cli::tests::test_name_pattern_prefix_requires_a_value
        PASS [   0.009s] (19/84) kiana-evals docker::tests::create_dir_all_mode_creates_nested_directories
        PASS [   0.010s] (20/84) kiana-evals cli::tests::write_file_node_reports_node_system_errors
        PASS [   0.010s] (21/84) kiana-evals docker::tests::create_dir_all_mode_reports_a_dangling_symlink_ancestor_as_enotdir
        PASS [   0.009s] (22/84) kiana-evals docker::tests::create_dir_all_mode_reports_the_failing_component
        PASS [   0.008s] (23/84) kiana-evals docker::tests::create_dir_all_mode_sync_reports_the_original_path_for_deep_failures
        PASS [   0.010s] (24/84) kiana-evals docker::tests::create_dir_all_mode_sync_reports_the_original_path_for_a_dangling_symlink_ancestor
        PASS [   0.008s] (25/84) kiana-evals docker::tests::eval_auth_path_matches_node_join_and_homedir_semantics
        PASS [   0.009s] (26/84) kiana-evals docker::tests::docker_args_match_the_spec_vector
        PASS [   0.008s] (27/84) kiana-evals docker::tests::exact_test_name_escapes_the_js_regex_metacharacters
        PASS [   0.010s] (28/84) kiana-evals docker::tests::docker_args_creates_the_output_directory_with_mode_0700
        PASS [   0.009s] (29/84) kiana-evals docker::tests::js_resolve_and_relative_match_node_path
        PASS [   0.010s] (30/84) kiana-evals docker::tests::lexical_normalize_matches_node_path_rules
        PASS [   0.011s] (31/84) kiana-evals docker::tests::execute_formats_spawn_failures_like_spawn_sync
        PASS [   0.011s] (32/84) kiana-evals docker::tests::execute_falls_back_to_the_shell_for_enoexec
        PASS [   0.010s] (33/84) kiana-evals docker::tests::node_system_error_formats_like_a_node_system_error
        PASS [   0.009s] (34/84) kiana-evals docker::tests::require_eval_auth_file_accepts_an_object_with_the_provider_key
        PASS [   0.009s] (35/84) kiana-evals docker::tests::require_eval_auth_file_reads_kiana_coding_agent_dir_from_the_environment
        PASS [   0.012s] (36/84) kiana-evals docker::tests::require_eval_auth_file_rejects_non_objects_and_missing_keys
        PASS [   0.008s] (37/84) kiana-evals docker::tests::require_eval_auth_file_reports_a_missing_file
        PASS [   0.009s] (38/84) kiana-evals docker::tests::require_eval_auth_file_reports_a_directory_at_the_auth_path
        PASS [   0.008s] (39/84) kiana-evals docker::tests::require_eval_auth_file_reports_invalid_json
        PASS [   0.008s] (40/84) kiana-evals docker::tests::require_eval_auth_file_reports_unreadable_files_as_invalid
        PASS [   0.009s] (41/84) kiana-evals docker::tests::task_directory_name_matches_the_ts_golden_hash
        PASS [   0.009s] (42/84) kiana-evals docker::tests::require_eval_auth_file_uses_json_parse_semantics
        PASS [   0.009s] (43/84) kiana-evals docker::tests::task_directory_name_distinguishes_each_identity_field
        PASS [   0.008s] (44/84) kiana-evals docker::tests::windows_home_directory_prefers_userprofile_over_the_profile_api
        PASS [   0.009s] (45/84) kiana-evals harness::tests::aborted_token_scope_uses_the_node_abort_error_message
        PASS [   0.010s] (46/84) kiana-evals harness::sandbox_regressions::sandbox_identity_excludes_sentinel_and_out_of_range_values
        PASS [   0.011s] (47/84) kiana-evals harness::sandbox_regressions::symlinks_do_not_redirect_chown_or_cache_permissions
        PASS [   0.009s] (48/84) kiana-evals harness::tests::complete_harness_run_merges_artifacts_recorded_during_the_run
        PASS [   0.009s] (49/84) kiana-evals harness::tests::explicit_abort_reasons_are_preserved
        PASS [   0.010s] (50/84) kiana-evals harness::tests::early_failures_attach_a_synthetic_failed_run
        PASS [   0.009s] (51/84) kiana-evals harness::tests::incomplete_documentation_sections_are_rejected
        PASS [   0.009s] (52/84) kiana-evals harness::tests::invalid_documentation_variant_is_a_type_error
        PASS [   0.009s] (53/84) kiana-evals harness::tests::js_number_values_use_javascript_number_formatting
        PASS [   0.009s] (54/84) kiana-evals harness::tests::mkdtemp_errors_include_the_generated_suffix
        PASS [   0.009s] (55/84) kiana-evals harness::tests::node_fs_error_text_matches_node_libuv
        PASS [   0.010s] (56/84) kiana-evals harness::tests::node_read_file_labels_read_phase_errors_like_node
        PASS [   0.009s] (57/84) kiana-evals harness::tests::system_error_serialization_matches_vitest_evals
        PASS [   0.011s] (58/84) kiana-evals harness::tests::node_rm_recursive_matches_force_recursive_remove
        PASS [   0.009s] (59/84) kiana-evals harness::tests::usage_metadata_numbers_serialize_like_javascript
        PASS [   0.009s] (60/84) kiana-evals harness::tests::usage_metadata_numbers_use_ecmascript_formatting
        PASS [   0.012s] (61/84) kiana-evals harness::tests::workspace_fixture_conflicts_use_node_fs_error_text
        PASS [   0.012s] (62/84) kiana-evals harness::tests::workspace_fixture_path_errors_are_type_errors
        PASS [   0.013s] (63/84) kiana-evals native::bounded_pipe_tests::read_pipe_bounded_caps_memory_and_marks_truncated
        PASS [   0.011s] (64/84) kiana-evals plan::tests::keeps_untrimmed_parts_and_rejects_unsafe_run_counts
        PASS [   0.009s] (65/84) kiana-evals plan::tests::rejects_non_arrays_and_invalid_records
        PASS [   0.009s] (66/84) kiana-evals plan::tests::rejects_names_with_the_wrong_shape
        PASS [   0.009s] (67/84) kiana-evals report::tests::color_support_matches_node_should_colorize
        PASS [   0.010s] (68/84) kiana-evals report::tests::difference_matches_node_to_precision_15
        PASS [   0.009s] (69/84) kiana-evals report::tests::formats_numbers_like_json_stringify
        PASS [   0.009s] (70/84) kiana-evals report::tests::formats_numbers_like_number_to_string
        PASS [   0.012s] (71/84) kiana-evals report::tests::locale_comparison_matches_icu_for_control_characters
        PASS [   0.014s] (72/84) kiana-evals report::tests::locale_comparison_matches_icu_on_random_ascii_pairs
        PASS [   0.010s] (73/84) kiana-evals report::tests::optional_helpers_follow_typescript
        PASS [   0.009s] (74/84) kiana-evals report::tests::rewrites_v8_only_numbers_and_lone_surrogates
        PASS [   0.011s] (75/84) kiana-evals report::tests::serializes_number_fields_through_raw_value
        PASS [   0.011s] (76/84) kiana-evals report::tests::style_bold_wraps_only_when_colorized
        PASS [   0.094s] (77/84) kiana-evals native::bounded_pipe_tests::collect_bounded_pipe_enforces_deadline_and_keeps_prefix
        PASS [   0.010s] (78/84) kiana-evals::pm_v2_ablation comparison_handles_unavailable_and_unequal_samples
        PASS [   0.011s] (79/84) kiana-evals serialization_tests::persisted_numbers_and_numeric_keys_follow_javascript
        PASS [   0.010s] (80/84) kiana-evals::pm_v2_ablation configuration_selects_the_session_feature_gate_and_roles
        PASS [   0.011s] (81/84) kiana-evals::pm_v2_ablation comparison_uses_weighted_cache_hits_and_emits_order_independent_json
        PASS [   0.011s] (82/84) kiana-evals::pm_v2_ablation m1_coordinator_uses_bounded_source_and_artifact_peeks
        PASS [   0.012s] (83/84) kiana-evals::pm_v2_ablation m1_keeps_zone_a_bytes_and_hash_stable_during_zone_b_updates
        PASS [   2.511s] (84/84) kiana-evals native::bounded_pipe_tests::deadline_includes_descendant_holding_noisy_pipe
────────────
     Summary [   2.658s] 84 tests run: 84 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py</code></summary>

```text
[PASS] ratchet (scanned_files=1721, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] dag
[PASS] serde (scanned_files=1721)
[PASS] docs
[PASS] hygiene (scanned_files=1721)
Architecture checks: PASS (5/5)
```

</details>

<details>
<summary><code>python3 scripts/check_wasm_portability.py --strict-all</code></summary>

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

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-dag</code></summary>

```text
[PASS] dag
Architecture checks: PASS (1/1)
```

</details>

## 补充验收与范围核对

- `cargo nextest run -p kiana-evals --test report --test work_d2_ablation --test-threads 4` 退出 0。报告集成回归和 D2 消融回归全部通过。运行 ID 为 `b37f9259-b03e-4ca7-988e-1c5b72cc8ef8`，原始摘要为 `Summary [   1.547s] 53 tests run: 53 passed, 0 skipped`。
- `cargo clippy -p kiana-evals --lib --test pm_v2_ablation --no-deps -- -D warnings` 退出 101。它定位出 5 处本轮未触及的诊断。`docker.rs:29–30` 和 `harness.rs:635` 为 `doc_lazy_continuation`，`native.rs:540` 为 `double_must_use`，`work_d2_ablation.rs:1526` 为 `arc_with_non_send_sync`。
- `cargo clippy -p kiana-evals --lib --test pm_v2_ablation --no-deps` 退出 0，输出 ``warning: `kiana-evals` (lib) generated 5 warnings``，耗时 40.00 秒。新增模块与新增测试均无诊断。
- `git diff --check -- crates/kiana-evals docs/plans/slices/W8-S2_result.md` 退出 0。Git 仅用于只读检查。

改动限于 `kiana-evals` 的报告与调用点、PM v2 模块及测试、D2 两个统计方法的 crate 内可见性，以及本结果报告。根清单、锁文件和本 crate 清单的修改前后 SHA-256 一致。

```text
0736654a9eecebf53b91f849f8f185d98ee23fa7db5f1793d0930d5c39f65d63  Cargo.toml
823de8e46dd4f5709c0932c936f72a78a644432e396019def96236b6ca609305  Cargo.lock
89b37fbacfd8eebb2193d373801de054a30b08057d1ba1414a3f3dc11a94833b  crates/kiana-evals/Cargo.toml
```
