## WP03-S4a-fix

已修复 `kiana config validate` 对空设置文件的误报。新增的两个回归用例和原有 14 个 S4a CLI 用例全部通过。修复保留在工作区，未提交。

### 1. 变更文件

- `parse_file_text` 对所有 `FileLoadPurpose` 统一先剥除开头的 BOM，再用 `trim()` 判断空文本。空文本构造为 `{}`，随后走现有的聚合流程。原有宽松模式诊断条件和聚合算法保持原样。 [layers.rs](/home/ctyun/code/kiana/crates/kiana-config/src/settings/layers.rs:472)
- 新增 CLI 回归 `validate_accepts_empty_user_settings`。 [config_settings_cli.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/config_settings_cli.rs:766)
- 新增库级回归 `validation_fingerprint_includes_empty_settings_but_excludes_invalid_json`，使用现有的 `sha2` 依赖独立计算预期指纹。 [config_validation.rs](/home/ctyun/code/kiana/crates/kiana-config/tests/config_validation.rs:797)

### 2. 修复前后行为

使用隔离的用户设置目录，实测 `kiana config validate --scope global --json`。表中的 `diagnostics` 列显示诊断码。

| 输入 | 修复前 `ok` / exit / `diagnostics` / 指纹 | 修复后 `ok` / exit / `diagnostics` / 指纹 |
|---|---|---|
| 空文件 | `false` / `1` / `parse-error` / `sha256:e3b0c442…` | `true` / `0` / `[]` / `sha256:af0230c2…` |
| 纯空白 | `false` / `1` / `parse-error` / `sha256:e3b0c442…` | `true` / `0` / `[]` / `sha256:af0230c2…` |
| BOM-only | `false` / `1` / `parse-error` / `sha256:e3b0c442…` | `true` / `0` / `[]` / `sha256:af0230c2…` |
| 语法错误 | `false` / `1` / `parse-error` / `sha256:e3b0c442…` | `false` / `1` / `parse-error` / `sha256:e3b0c442…` |

### 3. 回归判据与快照

- `validate_accepts_empty_user_settings` 验证三种空文件均退出 `0`、`ok:true`、`diagnostics:[]`，三者的指纹相同，符合 `sha256:<64 位小写十六进制>`，且区别于空聚合。同一文件的 JSON 和纯文本 `get theme` 均退出 `0` 并返回 `null`。
- `validation_fingerprint_includes_empty_settings_but_excludes_invalid_json` 验证空文件加载为单个无诊断的 `{}` 层，并用来源名、NUL 和 `{}` 的 32 字节 SHA-256 摘要计算预期聚合。随后在同一文件写入非法 JSON，验证返回 `LayerLoadError::Parse` 和空聚合指纹。
- `config_settings_cli` 共 **15 项通过**。原有 validate 快照断言通过，指纹仍为 `sha256:3678c9f3e979a0b03eddde0a6e3077678d444bb6fcff903522fb2d288c5ea501`。`config_cli__validate_json.snap` 与 `config_cli__set_theme.golden` 均与修复前逐字节一致。

### 4. 自检结果

| 命令 | 退出码 | 关键输出 |
|---|---:|---|
| `RUSTC_WRAPPER= cargo check -p kiana-config -p kiana-coding-agent --all-targets` | 0 | 编译检查通过 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-config --no-fail-fast` | 100 | 851 通过，21 失败，1 跳过 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --no-fail-fast` | 100 | 515 通过，46 失败，5 跳过 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test config_settings_cli` | 0 | 15 通过，0 跳过 |
| `RUSTC_WRAPPER= cargo clippy -p kiana-config -p kiana-coding-agent --all-targets` | 0 | 告警来自现有代码 |
| `RUSTC_WRAPPER= cargo fmt --check -p kiana-config` | 0 | 无输出 |
| `RUSTC_WRAPPER= cargo fmt --check -p kiana-coding-agent` | 0 | 无输出 |
| `git diff --check` | 0 | 无输出 |
| `git diff --stat -- Cargo.lock` | 0 | 无输出 |
| `find crates -name '*.snap.new'` | 0 | 无输出 |

**沙箱预期失败用例**

两组全量测试的 67 个失败均已核实为本地 TCP 监听被沙箱拒绝。

`kiana-config`

```text
model_catalog_protocol::negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
radius::does_not_fetch_or_make_radius_models_available_without_configured_auth
radius::does_not_refresh_catalogs_over_the_network_by_default
radius::fetches_and_stores_the_catalog_for_configured_radius_auth
radius::supports_custom_radius_gateways_from_models_json
remote_catalog_provider::applies_catalog_with_utc_and_colon_offset_last_modified
remote_catalog_provider::applies_catalog_with_us_slash_date_last_modified
remote_catalog_provider::applies_catalog_with_zoneless_last_modified_as_local_time
remote_catalog_provider::drops_a_stale_etag_when_the_overlay_becomes_unavailable
remote_catalog_provider::empty_etag_is_not_forwarded
remote_catalog_provider::keeps_partial_catalog_entries_in_the_overlay_and_store
remote_catalog_provider::keeps_the_etag_and_overlay_after_a_transient_failure
remote_catalog_provider::keeps_the_saved_list_and_saves_nothing_when_personalization_fails
remote_catalog_provider::newer_request_bypasses_a_stalled_older_request_without_stale_publication
remote_catalog_provider::overlays_image_and_classifier_models_and_drops_unknown_types
remote_catalog_provider::parses_date_only_and_zoneless_last_modified
remote_catalog_provider::parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
remote_catalog_provider::prefers_the_newer_of_generated_and_remote_catalogs
remote_catalog_provider::restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
remote_catalog_provider::revalidates_with_etag_and_keeps_the_overlay_on_304
remote_catalog_provider::treats_unimplemented_routes_as_an_unavailable_overlay
```

`kiana-coding-agent`

```text
cli_smoke::serve_mode_serves_health_and_events_then_shuts_down_on_sigint
config_cli::extends_cycle_exits_one
config_cli::inline_settings_set_model
config_cli::later_settings_wins
config_cli::legacy_session_still_resumes
config_cli::no_config_ignores_user_settings
config_cli::no_config_skips_bootstrap_proxy
config_cli::no_config_still_applies_cli
config_cli::profile_sets_model
config_cli::removing_flags_restores_baseline_fingerprint
config_cli::settings_file_sets_model
config_cli::source_order_is_argv_order
config_cli::stdin_settings_set_model
config_cli::unknown_env_profile
config_cli::unknown_profile_exits_one
config_crash::kill_minus_nine_leaves_valid_session
config_env_e2e::project_env_cannot_override_path
config_env_e2e::project_env_does_not_set_provider_key
config_env_e2e::settings_env_reaches_bash_child
config_env_e2e::user_env_sets_provider_key
config_headless::headless_denies_bash_with_reason
config_headless::headless_output_has_no_ansi
package_command_paths::accepts_a_managed_install_marker_with_a_utf8_bom
package_command_paths::allows_explicit_self_update_checks_when_automatic_checks_are_disabled
package_command_paths::fails_self_update_when_renamed_npm_package_installation_fails
package_command_paths::installs_the_active_package_name_from_the_update_check_during_self_update
package_command_paths::keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
package_command_paths::keeps_the_managed_release_active_when_its_update_fails
package_command_paths::prints_a_pnpm_metadata_hint_when_self_update_fails
package_command_paths::rejects_a_concurrent_managed_update
package_command_paths::rejects_forced_managed_reinstalls
package_command_paths::removes_older_managed_releases_after_an_update
package_command_paths::reports_invalid_managed_install_markers
package_command_paths::reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
package_command_paths::reports_self_update_check_failures
package_command_paths::reports_self_update_unavailable_with_the_executable_location
package_command_paths::reports_stale_lock_removal_failures_with_the_rmdir_syscall
package_command_paths::retries_a_transient_self_update_version_check
package_command_paths::updates_installer_managed_kiana_through_a_staged_immutable_release
package_command_paths::uses_the_current_package_name_when_the_update_check_omits_package_name
product_e2e::e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
product_e2e::e2e_b_work_scope_isolates_a_from_b_across_a_b_a
product_e2e::e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
product_e2e::e2e_d_verify_never_accepts_without_evidence_and_records_user_override
product_e2e::e2e_default_permissions_allow_inside_and_deny_escape_paths
product_e2e::e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
```

### 5. Cargo.lock

字节比对一致。`git diff --stat -- Cargo.lock` 退出 `0`，标准输出为空。

```text
```

### 6. 偏离与风险

- BOM-only 文件现在按空设置处理。隔离 global 作用域下，存在的空文件以 `{}` 参与聚合，得到 `sha256:af0230c28d9402cb3501c82ad0f5c114912347759bf096c956089ab7e452b58d`。文件缺失也校验成功，指纹为空聚合的 `sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`。
