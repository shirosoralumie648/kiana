# W3-S8 完成报告

## 交付与验收结果

- Gate 2 新增两条回归测试。602 行的嵌套 `src/parser/tests.rs` 通过零生产行基线，普通 `src/foo.rs` 的内联测试在 150 行时通过，151 行时触发 `inline_test_lines` 超限。原有 24 项测试全部保留。
- WASM 静态守卫复用架构守卫的 Cargo 清单解析器，按实际包名识别直接声明、重命名声明和工作区继承依赖。默认仅对 `kiana-json` 和 `kiana-telemetry` 执行硬门禁，对另外五个 crate 报告迁移阻断项。`--strict-all` 将硬门禁扩展到全部七个 crate，`--json` 输出逐 crate 状态、清单路径和阻断项。
- Python 3.10.12 下，架构守卫 26 项、WASM 守卫 6 项、脚本全量 72 项均通过。本切片的改动限于任务指定的四个交付文件。守卫已设置可执行权限，Cargo 调用数为 0。

## 七个核心 crate 的 WASM 清单实测

审计范围是七份 `Cargo.toml` 中无目标限定的普通 `[dependencies]`。`cfg(not(target_arch = "wasm32"))`、`cfg(unix)`、`cfg(windows)` 等目标专用表，以及开发和构建依赖表不计入。守卫检查十个原生依赖包 `crossterm`、`keyring`、`libc`、`nix`、`notify`、`ratatui`、`rquickjs`、`rusqlite`、`signal-hook`、`wasmtime`。

| 核心 crate | 普通依赖数 | 未门控原生依赖 | 默认模式 | 严格模式 |
| --- | ---: | --- | --- | --- |
| `kiana-json` | 7 | 0 | 硬门禁通过 | 通过 |
| `kiana-telemetry` | 11 | 0 | 硬门禁通过 | 通过 |
| `kiana-ai` | 34 | `libc` | 告警 | 失败 |
| `kiana-agent-core` | 15 | 0 | 通过 | 通过 |
| `kiana-compaction` | 10 | 0 | 通过 | 通过 |
| `kiana-session-core` | 11 | 0 | 通过 | 通过 |
| `kiana-sdk` | 8 | 0 | 通过 | 通过 |

`kiana-ai` 在普通依赖表中继承了工作区的 `libc`，是本次守卫发现的唯一阻断项。`kiana-sdk` 的 `libc` 位于 `cfg(unix)` 依赖表，门控有效。真实工作区在默认模式退出 0，在严格模式退出 1。[kiana-ai 清单](../../../crates/kiana-ai/Cargo.toml#L14) · [kiana-sdk 清单](../../../crates/kiana-sdk/Cargo.toml#L20)

表中通过表示直接依赖静态门禁通过。实际 `wasm32-unknown-unknown` 编译仍待验证。清单还显示六个 crate 继承了启用 `fs`、`net`、`process` 等特性的 Tokio，且 `kiana-compaction` 与 `kiana-session-core` 经由 `kiana-core` 引入了原生依赖。这些特性和传递依赖超出本次守卫的扫描范围。[工作区依赖](../../../Cargo.toml) · [kiana-core 清单](../../../crates/kiana-core/Cargo.toml)

## 验证命令原始输出

前六项按任务书顺序执行。测试进程继承 `PYTHONDONTWRITEBYTECODE=1`，Git 以 `GIT_OPTIONAL_LOCKS=0` 运行。第 6 项保留了执行前已存在的脚本变更和未跟踪文件。

### 1. `python3 -m unittest scripts/test_check_architecture.py -v`

退出码 `0`。

```text
test_dag_allows_anyhow_in_dev_dependencies_and_binary_packages (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_dag_allows_only_reserved_format_js_number_definition (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_dag_detects_cycle_through_workspace_dependency_alias (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_dag_rejects_new_anyhow_in_a_library (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_dag_rejects_transitive_dependency_leaks (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_marker_after_five_lines_does_not_exempt_production (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_marker_exempts_production_count (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_still_checks_function_limit (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_default_runs_every_check (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_docs_accepts_current_totals_and_historical_snapshots (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_docs_rejects_stale_crate_and_executable_counts (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_function_span_ignores_return_type_macro_and_raw_string_braces (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_hygiene_allows_real_source_and_regular_files (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_hygiene_rejects_nested_dirty_directories_and_empty_skeletons (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_inline_tests_in_ordinary_module_still_have_150_line_limit (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_inline_tests_over_limit (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_nested_test_attribute_does_not_end_production_region (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_new_file_at_every_limit_passes (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_new_file_over_production_limit (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_new_function_over_limit (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_ratchet_init_sorts_paths_and_records_separate_counts (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_ratchet_update_tightens_rejects_regrowth_and_removes_shrunken_entry (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_serde_allows_test_code_comments_literals_and_display_exemption (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_serde_detects_generic_calls_without_flagging_function_references (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_serde_reports_both_production_serializers (scripts.test_check_architecture.CheckArchitectureTests) ... ok
test_standalone_test_submodule_has_zero_production_lines (scripts.test_check_architecture.CheckArchitectureTests) ... ok

----------------------------------------------------------------------
Ran 26 tests in 3.036s

OK
```

### 2. `python3 -m unittest scripts/test_check_wasm_portability.py -v`

退出码 `0`。

```text
test_all_migration_crates_warn_by_default_and_fail_in_strict_mode (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_dev_and_build_dependencies_are_excluded (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_json_reports_aliased_packages_and_manifest_paths (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_native_target_dependencies_are_excluded (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_portable_workspace_passes_in_strict_mode (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_unguarded_libc_and_rusqlite_fail_the_default_gate (scripts.test_check_wasm_portability.CheckWasmPortabilityTests) ... ok

----------------------------------------------------------------------
Ran 6 tests in 0.660s

OK
```

### 3. `python3 -m unittest discover -s scripts -p 'test_*.py' -v`

退出码 `0`。

```text
test_dag_allows_anyhow_in_dev_dependencies_and_binary_packages (test_check_architecture.CheckArchitectureTests) ... ok
test_dag_allows_only_reserved_format_js_number_definition (test_check_architecture.CheckArchitectureTests) ... ok
test_dag_detects_cycle_through_workspace_dependency_alias (test_check_architecture.CheckArchitectureTests) ... ok
test_dag_rejects_new_anyhow_in_a_library (test_check_architecture.CheckArchitectureTests) ... ok
test_dag_rejects_transitive_dependency_leaks (test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_marker_after_five_lines_does_not_exempt_production (test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_marker_exempts_production_count (test_check_architecture.CheckArchitectureTests) ... ok
test_data_table_still_checks_function_limit (test_check_architecture.CheckArchitectureTests) ... ok
test_default_runs_every_check (test_check_architecture.CheckArchitectureTests) ... ok
test_docs_accepts_current_totals_and_historical_snapshots (test_check_architecture.CheckArchitectureTests) ... ok
test_docs_rejects_stale_crate_and_executable_counts (test_check_architecture.CheckArchitectureTests) ... ok
test_function_span_ignores_return_type_macro_and_raw_string_braces (test_check_architecture.CheckArchitectureTests) ... ok
test_hygiene_allows_real_source_and_regular_files (test_check_architecture.CheckArchitectureTests) ... ok
test_hygiene_rejects_nested_dirty_directories_and_empty_skeletons (test_check_architecture.CheckArchitectureTests) ... ok
test_inline_tests_in_ordinary_module_still_have_150_line_limit (test_check_architecture.CheckArchitectureTests) ... ok
test_inline_tests_over_limit (test_check_architecture.CheckArchitectureTests) ... ok
test_nested_test_attribute_does_not_end_production_region (test_check_architecture.CheckArchitectureTests) ... ok
test_new_file_at_every_limit_passes (test_check_architecture.CheckArchitectureTests) ... ok
test_new_file_over_production_limit (test_check_architecture.CheckArchitectureTests) ... ok
test_new_function_over_limit (test_check_architecture.CheckArchitectureTests) ... ok
test_ratchet_init_sorts_paths_and_records_separate_counts (test_check_architecture.CheckArchitectureTests) ... ok
test_ratchet_update_tightens_rejects_regrowth_and_removes_shrunken_entry (test_check_architecture.CheckArchitectureTests) ... ok
test_serde_allows_test_code_comments_literals_and_display_exemption (test_check_architecture.CheckArchitectureTests) ... ok
test_serde_detects_generic_calls_without_flagging_function_references (test_check_architecture.CheckArchitectureTests) ... ok
test_serde_reports_both_production_serializers (test_check_architecture.CheckArchitectureTests) ... ok
test_standalone_test_submodule_has_zero_production_lines (test_check_architecture.CheckArchitectureTests) ... ok
test_fail_on_stale_accepts_current_and_local_records (test_check_gate_records.GateRecordTests) ... ok
test_fail_on_stale_checks_even_blocked_gates (test_check_gate_records.GateRecordTests) ... ok
test_latest_record_falls_back_to_filename (test_check_gate_records.GateRecordTests) ... ok
test_latest_record_uses_utc_time_across_formats (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_accepts_current_ci_pass (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_checks_every_requested_gate (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_rejects_bad_evidence_and_missing_ci_fields (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_rejects_blocked_g0_with_a_fixture_dependency (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_rejects_downgraded_pass (test_check_gate_records.GateRecordTests) ... ok
test_require_certified_rejects_unverified_and_fail (test_check_gate_records.GateRecordTests) ... ok
test_v2_downgrades_pass_for_local_targeted_expired_and_invalidated (test_check_gate_records.GateRecordTests) ... ok
test_v2_graph_dependencies_block_and_expired_status_is_visible (test_check_gate_records.GateRecordTests) ... ok
test_v2_rejects_tampered_evidence_and_same_context_reviewer (test_check_gate_records.GateRecordTests) ... ok
test_v2_requires_expected_identity (test_check_gate_records.GateRecordTests) ... ok
test_v2_stale_when_commit_tree_identity_or_cleanliness_disagrees (test_check_gate_records.GateRecordTests) ... ok
test_v2_writer_and_standalone_checker (test_check_gate_records.GateRecordTests) ... ok
test_writer_produces_certifiable_record_in_ci (test_check_gate_records.GateRecordTests) ... ok
test_writer_rejects_invalid_ci_environment (test_check_gate_records.GateRecordTests) ... ok
test_writer_rejects_invalid_pass_reviewer (test_check_gate_records.GateRecordTests) ... ok
test_all_migration_crates_warn_by_default_and_fail_in_strict_mode (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_dev_and_build_dependencies_are_excluded (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_json_reports_aliased_packages_and_manifest_paths (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_native_target_dependencies_are_excluded (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_portable_workspace_passes_in_strict_mode (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_unguarded_libc_and_rusqlite_fail_the_default_gate (test_check_wasm_portability.CheckWasmPortabilityTests) ... ok
test_canonical_digest_recurses_with_lexical_keys_and_unicode (test_wave_d1_scripts.AuditTests) ... ok
test_rejects_tamper_version_missing_nonobject_and_duplicate_key (test_wave_d1_scripts.AuditTests) ... ok
test_secret_patterns_in_values_and_keys_are_never_echoed (test_wave_d1_scripts.AuditTests) ... ok
test_append_rejects_old_alias_and_renders_deterministically (test_wave_d1_scripts.LedgerTests) ... ok
test_gate_certified_only_after_accepted_verified_ci_record (test_wave_d1_scripts.LedgerTests) ... ok
test_render_and_multi_entry_append_succeed_after_head_advances (test_wave_d1_scripts.LedgerTests) ... ok
test_status_transitions_entry_history_expiry_and_identity (test_wave_d1_scripts.LedgerTests) ... ok
test_archive_requires_both_executables (test_wave_d1_scripts.ReleaseTests) ... ok
test_approval_scanner_covers_shell_and_desktop (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_desktop_catalog_key_and_placeholder_parity (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_desktop_isolation_checks_root_manifest_lock_exclusion_and_sources (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_desktop_metadata_checks_transitive_crates (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_error_contract_detects_manifest_and_rust_drift (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_tui_catalog_placeholders_duplicates_and_empty_values (test_wave_d1_scripts.RepositoryVerifierTests) ... ok
test_invalid_sus_and_nonfinite_timing_fail_cleanly (test_wave_d1_scripts.UsabilityTests) ... ok
test_json_and_csv_produce_same_deterministic_summary (test_wave_d1_scripts.UsabilityTests) ... ok
test_workflow_gate_routes_every_cli_exit_code (test_wave_d1_scripts.WorkflowTests) ... ok
test_workflow_yaml_subset_and_release_contract (test_wave_d1_scripts.WorkflowTests) ... ok
test_yaml_subset_rejects_bad_indentation_and_flow_sequence (test_wave_d1_scripts.WorkflowTests) ... ok
test_current_crate_counts_match_workspace_members (test_wave_d1_scripts.WorkspaceCoverageTests) ... ok
test_product_crates_in_clippy_and_nextest_and_certification_record (test_wave_d1_scripts.WorkspaceCoverageTests) ... ok

----------------------------------------------------------------------
Ran 72 tests in 4.033s

OK
```

### 4. `python3 scripts/check_wasm_portability.py`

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

### 5. `python3 scripts/check_wasm_portability.py --json`

退出码 `0`。

```json
{
  "ok": true,
  "strict_all": false,
  "crates": [
    {
      "name": "kiana-json",
      "manifest": "crates/kiana-json/Cargo.toml",
      "enforced": true,
      "status": "pass",
      "blockers": []
    },
    {
      "name": "kiana-telemetry",
      "manifest": "crates/kiana-telemetry/Cargo.toml",
      "enforced": true,
      "status": "pass",
      "blockers": []
    },
    {
      "name": "kiana-ai",
      "manifest": "crates/kiana-ai/Cargo.toml",
      "enforced": false,
      "status": "warning",
      "blockers": [
        {
          "dependency": "libc",
          "alias": "libc"
        }
      ]
    },
    {
      "name": "kiana-agent-core",
      "manifest": "crates/kiana-agent-core/Cargo.toml",
      "enforced": false,
      "status": "pass",
      "blockers": []
    },
    {
      "name": "kiana-compaction",
      "manifest": "crates/kiana-compaction/Cargo.toml",
      "enforced": false,
      "status": "pass",
      "blockers": []
    },
    {
      "name": "kiana-session-core",
      "manifest": "crates/kiana-session-core/Cargo.toml",
      "enforced": false,
      "status": "pass",
      "blockers": []
    },
    {
      "name": "kiana-sdk",
      "manifest": "crates/kiana-sdk/Cargo.toml",
      "enforced": false,
      "status": "pass",
      "blockers": []
    }
  ],
  "errors": []
}
```

### 6. `git status --short -- scripts/`

退出码 `0`。

```text
 M scripts/check_release_artifacts.py
 M scripts/install.ps1
 M scripts/test_wave_d1_scripts.py
?? scripts/check_architecture.py
?? scripts/check_wasm_portability.py
?? scripts/test_check_architecture.py
?? scripts/test_check_wasm_portability.py
```

## 补充验证

### 7. `./scripts/check_wasm_portability.py --strict-all`

退出码 `1`。

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[FAIL] kiana-ai (enforced, blockers=1)
  crates/kiana-ai/Cargo.toml [dependencies]: libc
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: FAIL (strict-all)
```

### 8. `stat -c '%a %n' scripts/check_wasm_portability.py`

退出码 `0`。

```text
770 scripts/check_wasm_portability.py
```

### 9. `python3 --version`

退出码 `0`。

```text
Python 3.10.12
```
