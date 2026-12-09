# W10-S3 验收结果

W10-S3 已完成。任务书指定的六条验收命令均以退出码 0 完成。Clippy 在 `-D warnings` 下零告警，nextest 共 280 个测试通过。

## 实施内容

- `command.rs` 以修改前磁盘上的 4,115 行文件为基线，迁入 `crates/kiana-permissions/src/command/`。`mod.rs` 保留原来的 23 个 `pub(crate)` 函数入口及签名，其中含 1 个仅在测试构建启用的入口。crate 根导出继续由 `src/lib.rs` 提供。
- 将原内联模块中的 85 个测试迁到 `command/tests.rs`。从超长函数中分别提取 Git 写入路径分支、灾难命令逐段直接判定和 `systemd-run` 选项分支，以满足单函数上限。
- 修复任务书列出的七处告警。`command` 内的两处 PowerShell 解析条件、`request.rs` 的两处分隔符脱敏条件和 `shell.rs` 的一处转义条件改用 let 链。`shell.rs` 的布尔断言直接取反。`mode.rs` 的序列化往返测试改用 `kiana_json::stringify`。全目标检查还涉及 `tests/security_baseline.rs`，其同类序列化调用一并迁移，保留原有断言和反序列化覆盖。
- 对拆分后的源码反向内联三个辅助函数，并归一化两处 PowerShell let 链和文档、格式差异后，使用 Rust AST 与原始快照逐项比对，173 项全部匹配，其中生产项 87 项，测试项 86 项（85 个测试加 1 个辅助函数）。既有 heredoc 展开、命令开头的环境变量赋值检查和嵌套 `case` 分析仍走原有逻辑。`request.rs` 中已存在的脱敏序列化及 `shell.rs` 中已存在的括号扫描和 heredoc 检查也已核对。
- crate 内扫描未发现任务书禁用的 `serde_json` 调用。仓库根 `Cargo.toml`、`Cargo.lock` 和权限 crate 的 `Cargo.toml` 前后 SHA-256 一致。Git 查询均为只读。

## 模块规模

文件行数为格式化后的物理行数，函数行数由仓库架构检查器测量。测试文件单列。

| 文件 | 职责 | 文件行数 | 最长生产函数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块入口和原命令 API 导出 | 46 | 3 |
| `destructive.rs` | 灾难命令和管道判定 | 388 | 104 |
| `destructive_paths.rs` | 文件系统根、主目录、块设备路径判定 | 261 | 117 |
| `fragments.rs` | POSIX 与 PowerShell 内层命令片段 | 297 | 98 |
| `heredoc.rs` | heredoc 边界、脚本和展开处理 | 320 | 91 |
| `lexing.rs` | 分词、分段、注释和重定向记号 | 494 | 93 |
| `matching.rs` | 前缀、通配规则和命令来源匹配 | 230 | 25 |
| `network.rs` | 命令的网络访问推断 | 58 | 55 |
| `paths.rs` | 读写路径提取和写入路径完整性 | 484 | 109 |
| `script_arguments.rs` | 解释器和内联脚本参数识别 | 247 | 49 |
| `wrappers.rs` | 包装器、选项和 shell 语法前缀剥离 | 458 | 114 |
| `tests.rs` | 原内联测试 | 943 | — |

生产文件最大 494 行（上限 600），生产函数最长 117 行（上限 120）。

## 验收记录

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-permissions -- --check` | 0 | 无输出，格式检查通过 |
| `cargo check -p kiana-permissions --all-targets` | 0 | 全部目标编译检查通过 |
| `cargo clippy -p kiana-permissions --all-targets --no-deps -- -D warnings` | 0 | 全部目标零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps` | 0 | 文档构建通过，零告警 |
| `cargo nextest run -p kiana-permissions --test-threads 4` | 0 | 280 通过、0 失败、0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `Architecture checks: PASS (2/2)` |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps --document-private-items` | 0 | 补充检查覆盖私有子模块文档，零告警 |

## 命令原始输出

<details>
<summary><code>cargo fmt -p kiana-permissions -- --check</code></summary>

该命令没有标准输出或错误输出。

</details>

<details>
<summary><code>cargo check -p kiana-permissions --all-targets</code></summary>

```text
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 29.08s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-permissions --all-targets --no-deps -- -D warnings</code></summary>

```text
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 29.93s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps</code></summary>

```text
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
 Documenting kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.58s
   Generated /data/cargo-target/doc/kiana_permissions/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-permissions --test-threads 4</code></summary>

```text
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `test` profile [unoptimized] target(s) in 47.69s
────────────
 Nextest run ID ffc85b22-7176-44ae-aba3-38fd5bed615b with nextest profile: default
    Starting 280 tests across 16 binaries
        PASS [   0.009s] (  1/280) kiana-permissions approval::tests::allow_once_and_reject_generate_no_rules
        PASS [   0.009s] (  2/280) kiana-permissions approval::tests::compound_commands_are_remembered_in_full
        PASS [   0.009s] (  3/280) kiana-permissions approval::tests::env_assignments_are_skipped_in_remembered_rules
        PASS [   0.009s] (  4/280) kiana-permissions approval::tests::custom_tool_approvals_cannot_grant_builtin_tool_permissions
        PASS [   0.008s] (  5/280) kiana-permissions approval::tests::write_approvals_are_path_scoped
        PASS [   0.008s] (  6/280) kiana-permissions approval::tests::simple_commands_are_remembered_by_two_words
        PASS [   0.009s] (  7/280) kiana-permissions approval::tests::unusable_targets_do_not_become_tool_wide_allow_rules
        PASS [   0.008s] (  8/280) kiana-permissions command::tests::abbreviated_long_options_and_device_paths_are_detected
        PASS [   0.008s] (  9/280) kiana-permissions command::tests::apostrophes_inside_double_quotes_do_not_hide_substitutions
        PASS [   0.008s] ( 10/280) kiana-permissions command::tests::ansi_c_quotes_do_not_desync_comment_and_substitution_scanners
        PASS [   0.008s] ( 11/280) kiana-permissions command::tests::ansi_c_escaped_quotes_keep_the_scan_intact
        PASS [   0.009s] ( 12/280) kiana-permissions command::tests::ansi_c_quoting_does_not_hide_the_command
        PASS [   0.008s] ( 13/280) kiana-permissions command::tests::braced_home_reads_are_extracted
        PASS [   0.009s] ( 14/280) kiana-permissions command::tests::attached_target_directory_is_recognized
        PASS [   0.009s] ( 15/280) kiana-permissions command::tests::arithmetic_shift_is_not_a_heredoc
        PASS [   0.010s] ( 16/280) kiana-permissions command::tests::applet_wrappers_are_stripped
        PASS [   0.009s] ( 17/280) kiana-permissions command::tests::case_pattern_lists_and_glued_commands_are_inspected
        PASS [   0.009s] ( 18/280) kiana-permissions command::tests::catastrophic_checks_see_through_wrappers_and_shell_c
        PASS [   0.008s] ( 19/280) kiana-permissions command::tests::catastrophic_powershell_commands_are_detected
        PASS [   0.010s] ( 20/280) kiana-permissions command::tests::catastrophic_checks_see_command_substitutions
        PASS [   0.009s] ( 21/280) kiana-permissions command::tests::combined_shell_flags_expose_the_script
        PASS [   0.009s] ( 22/280) kiana-permissions command::tests::command_string_wrappers_are_unwrapped
        PASS [   0.010s] ( 23/280) kiana-permissions command::tests::catastrophic_rm_is_case_insensitive_and_covers_root_spellings
        PASS [   0.011s] ( 24/280) kiana-permissions command::tests::catastrophic_rm_covers_normalized_root_spellings
        PASS [   0.011s] ( 25/280) kiana-permissions command::tests::comments_do_not_start_heredocs
        PASS [   0.012s] ( 26/280) kiana-permissions command::tests::comment_like_heredoc_delimiter_terminates_the_body
        PASS [   0.012s] ( 27/280) kiana-permissions command::tests::comments_and_heredoc_bodies_do_not_trigger_substitution_analysis
        PASS [   0.012s] ( 28/280) kiana-permissions command::tests::common_unprivileged_wrappers_are_stripped
        PASS [   0.010s] ( 29/280) kiana-permissions command::tests::dd_output_is_a_write_path
        PASS [   0.011s] ( 30/280) kiana-permissions command::tests::detects_catastrophic_commands
        PASS [   0.012s] ( 31/280) kiana-permissions command::tests::dd_only_flags_block_devices
        PASS [   0.009s] ( 32/280) kiana-permissions command::tests::detects_compound_commands
        PASS [   0.021s] ( 33/280) kiana-permissions command::tests::deep_nesting_marks_write_paths_incomplete
        PASS [   0.012s] ( 34/280) kiana-permissions command::tests::env_assignment_does_not_hide_wrapper_rules
        PASS [   0.012s] ( 35/280) kiana-permissions command::tests::detects_network_commands
        PASS [   0.009s] ( 36/280) kiana-permissions command::tests::env_split_string_exposes_the_command
        PASS [   0.009s] ( 37/280) kiana-permissions command::tests::escaped_quotes_do_not_hide_operators
        PASS [   0.011s] ( 38/280) kiana-permissions command::tests::eval_and_process_substitution_are_analyzed
        PASS [   0.012s] ( 39/280) kiana-permissions command::tests::excessive_nesting_is_not_treated_as_safe
        PASS [   0.009s] ( 40/280) kiana-permissions command::tests::fd_prefixed_heredoc_bodies_are_inspected
        PASS [   0.011s] ( 41/280) kiana-permissions command::tests::extracts_redirection_and_write_targets
        PASS [   0.009s] ( 42/280) kiana-permissions command::tests::fork_bomb_check_ignores_comments_and_heredoc_bodies
        PASS [   0.010s] ( 43/280) kiana-permissions command::tests::glob_and_brace_roots_are_detected
        PASS [   0.009s] ( 44/280) kiana-permissions command::tests::glued_redirections_are_write_paths
        PASS [   0.009s] ( 45/280) kiana-permissions command::tests::grouped_home_targets_are_still_root_like
        PASS [   0.009s] ( 46/280) kiana-permissions command::tests::here_strings_are_analyzed_as_scripts
        PASS [   0.011s] ( 47/280) kiana-permissions command::tests::heredoc_after_a_separator_is_still_inspected
        PASS [   0.008s] ( 48/280) kiana-permissions command::tests::heredoc_bodies_are_not_commands
        PASS [   0.010s] ( 49/280) kiana-permissions command::tests::heredoc_delimiters_handle_quotes_and_shell_options
        PASS [   0.009s] ( 50/280) kiana-permissions command::tests::heredoc_piped_into_a_shell_is_still_inspected
        PASS [   0.010s] ( 51/280) kiana-permissions command::tests::heredoc_with_output_redirection_still_executes_body
        PASS [   0.011s] ( 52/280) kiana-permissions command::tests::heredocs_do_not_hide_commands_from_rule_matching
        PASS [   0.011s] ( 53/280) kiana-permissions command::tests::heredocs_inside_multiline_quotes_are_not_heredocs
        PASS [   0.011s] ( 54/280) kiana-permissions command::tests::home_expansion_spellings_are_root_like
        PASS [   0.011s] ( 55/280) kiana-permissions command::tests::home_root_variants_are_detected
        PASS [   0.012s] ( 56/280) kiana-permissions command::tests::home_glob_targets_count_as_root
        PASS [   0.010s] ( 57/280) kiana-permissions command::tests::indirect_shells_and_plus_options_execute_heredoc_bodies
        PASS [   0.017s] ( 58/280) kiana-permissions command::tests::ifs_and_command_substitution_do_not_hide_rm
        PASS [   0.011s] ( 59/280) kiana-permissions command::tests::indirect_writers_mark_analysis_incomplete
        PASS [   0.012s] ( 60/280) kiana-permissions command::tests::joins_backslash_newline_continuations
        PASS [   0.010s] ( 61/280) kiana-permissions command::tests::leading_env_assignments_are_skipped
        PASS [   0.009s] ( 62/280) kiana-permissions command::tests::leading_redirections_do_not_hide_the_command
        PASS [   0.010s] ( 63/280) kiana-permissions command::tests::multiple_redirect_targets_in_one_word_are_all_extracted
        PASS [   0.011s] ( 64/280) kiana-permissions command::tests::nested_wrappers_still_expose_command_strings
        PASS [   0.010s] ( 65/280) kiana-permissions command::tests::noclobber_redirection_is_not_a_pipe
        PASS [   0.011s] ( 66/280) kiana-permissions command::tests::only_real_pipelines_count_as_curl_pipe_shell
        PASS [   0.009s] ( 67/280) kiana-permissions command::tests::option_terminators_after_c_and_eval_do_not_hide_the_script
        PASS [   0.010s] ( 68/280) kiana-permissions command::tests::posix_home_modifiers_are_root_like
        PASS [   0.010s] ( 69/280) kiana-permissions command::tests::pipe_into_shell_covers_equivalent_spellings
        PASS [   0.010s] ( 70/280) kiana-permissions command::tests::powershell_directory_changes_mark_analysis_incomplete
        PASS [   0.009s] ( 71/280) kiana-permissions command::tests::powershell_flags_use_prefix_matching
        PASS [   0.009s] ( 72/280) kiana-permissions command::tests::powershell_rm_aliases_are_detected
        PASS [   0.009s] ( 73/280) kiana-permissions command::tests::quoted_glob_and_tilde_slash_are_not_expansions
        PASS [   0.009s] ( 74/280) kiana-permissions command::tests::quoted_parentheses_do_not_truncate_substitutions
        PASS [   0.010s] ( 75/280) kiana-permissions command::tests::quoted_home_expansions_are_root_like
        PASS [   0.008s] ( 76/280) kiana-permissions command::tests::read_targets_are_extracted_from_commands
        PASS [   0.008s] ( 77/280) kiana-permissions command::tests::quoted_redirection_characters_are_not_writes
        PASS [   0.009s] ( 78/280) kiana-permissions command::tests::relative_writes_after_directory_changes_are_incomplete
        PASS [   0.009s] ( 79/280) kiana-permissions command::tests::reads_nested_commands_under_shell_quoting
        PASS [   0.009s] ( 80/280) kiana-permissions command::tests::shell_c_heredoc_body_is_data_not_script
        PASS [   0.010s] ( 81/280) kiana-permissions command::tests::shell_syntax_and_functions_do_not_hide_commands
        PASS [   0.008s] ( 82/280) kiana-permissions command::tests::splits_segments
        PASS [   0.010s] ( 83/280) kiana-permissions command::tests::splits_quotes_and_escapes
        PASS [   0.011s] ( 84/280) kiana-permissions command::tests::spaced_heredoc_delimiter_still_executes_the_body
        PASS [   0.008s] ( 85/280) kiana-permissions command::tests::stdin_scripts_and_shell_constructs_are_inspected
        PASS [   0.008s] ( 86/280) kiana-permissions command::tests::two_stream_redirect_targets_are_write_paths
        PASS [   0.009s] ( 87/280) kiana-permissions command::tests::trailing_group_closers_do_not_corrupt_arguments
        PASS [   0.009s] ( 88/280) kiana-permissions command::tests::value_options_after_c_do_not_hide_the_script
        PASS [   0.008s] ( 89/280) kiana-permissions command::tests::valueless_wrapper_flags_do_not_swallow_the_command
        PASS [   0.009s] ( 90/280) kiana-permissions command::tests::whitespace_fd_redirects_are_write_paths
        PASS [   0.009s] ( 91/280) kiana-permissions command::tests::wrapper_chdir_marks_analysis_incomplete
        PASS [   0.008s] ( 92/280) kiana-permissions domain::tests::normalizes_domain_hosts_and_ip_literals
        PASS [   0.009s] ( 93/280) kiana-permissions command::tests::wrapper_option_gaps_do_not_hide_the_command
        PASS [   0.010s] ( 94/280) kiana-permissions domain::tests::rejects_invalid_domain_hosts
        PASS [   0.011s] ( 95/280) kiana-permissions mode::tests::serde_spelling_matches_as_str
        PASS [   0.011s] ( 96/280) kiana-permissions policy::tests::accept_edits_protected_subpath_via_symlink
        PASS [   0.011s] ( 97/280) kiana-permissions policy::tests::accept_edits_asks_before_writing_protected_subpaths
        PASS [   0.010s] ( 98/280) kiana-permissions policy::tests::allow_path_rule_ignores_read_only_paths
        PASS [   0.009s] ( 99/280) kiana-permissions policy::tests::allow_prefix_rule_does_not_match_privileged_variants
        PASS [   0.012s] (100/280) kiana-permissions policy::tests::allow_path_rule_requires_every_path_inside
        PASS [   0.011s] (101/280) kiana-permissions policy::tests::always_allow_rules_never_override_deny
        PASS [   0.009s] (102/280) kiana-permissions policy::tests::approval_path_rule_is_scoped_to_the_approved_action
        PASS [   0.012s] (103/280) kiana-permissions policy::tests::allow_prefix_rule_requires_exact_relative_command_paths
        PASS [   0.027s] (104/280) kiana-permissions policy::tests::allow_path_rule_rejects_incomplete_analysis
        PASS [   0.010s] (105/280) kiana-permissions policy::tests::ask_prefix_rule_applies_to_compound_commands
        PASS [   0.010s] (106/280) kiana-permissions policy::tests::bypass_disable_accepts_snake_case_and_string_form
        PASS [   0.012s] (107/280) kiana-permissions policy::tests::ask_prefix_rule_sees_shell_c_and_substitutions
        PASS [   0.011s] (108/280) kiana-permissions policy::tests::bypass_disable_flag_alone_still_enables_the_engine
        PASS [   0.010s] (109/280) kiana-permissions policy::tests::cli_path_rules_with_spaces_stay_paths
        PASS [   0.009s] (110/280) kiana-permissions policy::tests::cli_rule_syntax_is_parsed
        PASS [   0.009s] (111/280) kiana-permissions policy::tests::command_name_match_is_case_sensitive_on_unix
        PASS [   0.008s] (112/280) kiana-permissions policy::tests::command_prefix_requires_simple_command
        PASS [   0.010s] (113/280) kiana-permissions policy::tests::command_prefix_sees_through_wrappers_and_absolute_paths
        PASS [   0.009s] (114/280) kiana-permissions policy::tests::configuration_disables_only_recognizes_explicit_off
        PASS [   0.008s] (115/280) kiana-permissions policy::tests::deny_flag_wins_over_allow_setting
        PASS [   0.009s] (116/280) kiana-permissions policy::tests::deny_path_rule_resolves_symlink_targets
        PASS [   0.008s] (117/280) kiana-permissions policy::tests::empty_path_prefix_is_rejected_and_never_matches_everything
        PASS [   0.009s] (118/280) kiana-permissions policy::tests::deny_path_rule_sees_read_and_incomplete_analysis
        PASS [   0.010s] (119/280) kiana-permissions policy::tests::deny_prefix_rule_matches_the_wrapper_itself
        PASS [   0.009s] (120/280) kiana-permissions policy::tests::exact_command_rules_match_only_the_same_command
        PASS [   0.008s] (121/280) kiana-permissions policy::tests::malformed_permissions_object_does_not_disable_the_engine
        PASS [   0.008s] (122/280) kiana-permissions policy::tests::malformed_rule_actions_do_not_widen_the_rule
        PASS [   0.009s] (123/280) kiana-permissions policy::tests::managed_bypass_disable_prevents_off_from_disabling_the_engine
        PASS [   0.014s] (124/280) kiana-permissions policy::tests::leading_assignments_require_explicit_permission
        PASS [   0.009s] (125/280) kiana-permissions policy::tests::managed_policy_disables_bypass_mode
        PASS [   0.009s] (126/280) kiana-permissions policy::tests::persisted_approvals_override_ask_rules_for_every_scope
        PASS [   0.009s] (127/280) kiana-permissions policy::tests::powershell_has_no_read_only_shell_classifier
        PASS [   0.010s] (128/280) kiana-permissions policy::tests::protected_path_writes_always_ask_for_every_scope
        PASS [   0.008s] (129/280) kiana-permissions policy::tests::rules_round_trip_through_settings_json
        PASS [   0.009s] (130/280) kiana-permissions policy::tests::runtime_mode_and_rule_updates_take_effect
        PASS [   0.010s] (131/280) kiana-permissions policy::tests::settings_ask_default_mode_and_additional_directories_are_enforced
        PASS [   0.009s] (132/280) kiana-permissions policy::tests::settings_mode_controls_base_decision
        PASS [   0.009s] (133/280) kiana-permissions policy::tests::settings_off_disables_the_engine_unless_a_flag_sets_a_mode
        PASS [   0.009s] (134/280) kiana-permissions policy::tests::settings_rules_and_add_dirs_are_parsed
        PASS [   0.010s] (135/280) kiana-permissions policy::tests::tilde_path_rules_are_expanded_against_the_workspace_root
        PASS [   0.012s] (136/280) kiana-permissions policy::tests::settings_without_mode_keep_workspace_baseline
        PASS [   0.010s] (137/280) kiana-permissions policy::tests::write_allow_rules_cannot_bypass_the_protected_subdirectory_guard
        PASS [   0.012s] (138/280) kiana-permissions policy::tests::tool_patterns_match_end_wildcards
        PASS [   0.009s] (139/280) kiana-permissions request::tests::apply_patch_is_a_write_with_preparsed_paths
        PASS [   0.010s] (140/280) kiana-permissions request::tests::apply_patch_without_paths_has_an_unusable_approval_target
        PASS [   0.008s] (141/280) kiana-permissions request::tests::approval_key_uses_full_command_for_compound_commands
        PASS [   0.010s] (142/280) kiana-permissions request::tests::approval_key_matches_only_the_identical_command
        PASS [   0.010s] (143/280) kiana-permissions request::tests::audit_summary_redacts_common_secrets
        PASS [   0.011s] (144/280) kiana-permissions request::tests::bash_request_extracts_command_and_paths
        PASS [   0.010s] (145/280) kiana-permissions request::tests::classifies_builtin_tools
        PASS [   0.010s] (146/280) kiana-permissions request::tests::custom_tools_cannot_spoof_builtin_names
        PASS [   0.012s] (147/280) kiana-permissions request::tests::dangerous_commands_are_flagged_for_approval_cards
        PASS [   0.009s] (148/280) kiana-permissions request::tests::dangling_symlink_escape_is_outside
        PASS [   0.010s] (149/280) kiana-permissions request::tests::destructive_commands_are_remembered_in_full
        PASS [   0.012s] (150/280) kiana-permissions request::tests::long_command_shows_head_and_tail
        PASS [   0.008s] (151/280) kiana-permissions request::tests::lsp_classifies_as_read_and_resolves_the_file_path
        PASS [   0.008s] (152/280) kiana-permissions request::tests::mcp_approval_key_includes_arguments
        PASS [   0.008s] (153/280) kiana-permissions request::tests::mcp_nested_array_paths_are_extracted
        PASS [   0.007s] (154/280) kiana-permissions request::tests::mcp_paths_are_exposed_to_path_rules
        PASS [   0.008s] (155/280) kiana-permissions request::tests::notebook_edit_classifies_as_write_and_resolves_the_notebook_path
        PASS [   0.008s] (156/280) kiana-permissions request::tests::parent_components_still_expand_tilde
        PASS [   0.009s] (157/280) kiana-permissions request::tests::path_resolution_matches_tool_semantics
        PASS [   0.007s] (158/280) kiana-permissions request::tests::redacted_argument_summary_orders_index_keys_like_javascript
        PASS [   0.009s] (159/280) kiana-permissions request::tests::symlink_loop_is_outside
        PASS [   0.009s] (160/280) kiana-permissions request::tests::symlinked_parent_escape_is_outside
        PASS [   0.008s] (161/280) kiana-permissions request::tests::target_summary_uses_command_prefix_or_path
        PASS [   0.009s] (162/280) kiana-permissions request::tests::target_summary_redacts_secret_assignments
        PASS [   0.008s] (163/280) kiana-permissions request::tests::tool_origin_is_recorded_and_separates_approval_keys
        PASS [   0.008s] (164/280) kiana-permissions request::tests::write_path_is_resolved_and_normalized
        PASS [   0.008s] (165/280) kiana-permissions sensitive::tests::dotenv_is_allowed_inside_the_workspace_and_denied_outside
        PASS [   0.009s] (166/280) kiana-permissions sensitive::tests::home_credential_directories_are_rejected
        PASS [   0.008s] (167/280) kiana-permissions sensitive::tests::kiana_auth_json_is_rejected
        PASS [   0.008s] (168/280) kiana-permissions sensitive::tests::symlinks_are_resolved_before_matching
        PASS [   0.009s] (169/280) kiana-permissions shell::tests::compound_commands_split_and_are_not_simple
        PASS [   0.013s] (170/280) kiana-permissions sensitive::tests::request_denial_covers_write_and_read_paths_and_bypass
        PASS [   0.008s] (171/280) kiana-permissions shell::tests::env_assignments_and_wrappers_find_the_real_program
        PASS [   0.008s] (172/280) kiana-permissions shell::tests::heredoc_bodies_do_not_poison_the_scan
        PASS [   0.009s] (173/280) kiana-permissions shell::tests::null_device_redirects_are_not_file_writes
        PASS [   0.009s] (174/280) kiana-permissions shell::tests::redirections_and_heredocs_are_detected
        PASS [   0.009s] (175/280) kiana-permissions shell::tests::simple_command_is_trustworthy_and_simple
        PASS [   0.011s] (176/280) kiana-permissions shell::tests::rule_suggestions_use_exact_or_program_subcommand_only
        PASS [   0.009s] (177/280) kiana-permissions shell::tests::subcommand_split_is_capped_at_fifty
        PASS [   0.008s] (178/280) kiana-permissions shell::tests::unclosed_quotes_and_substitutions_are_unknown
        PASS [   0.008s] (179/280) kiana-permissions shell::tests::virtual_operations_map_shell_equivalents
        PASS [   0.008s] (180/280) kiana-permissions shell::tests::wildcard_patterns_never_match_across_word_boundaries
        PASS [   0.011s] (181/280) kiana-permissions::boundaries block_reads_outside_workspace_is_deny
        PASS [   0.012s] (182/280) kiana-permissions::boundaries block_writes_outside_workspace_is_deny
        PASS [   0.012s] (183/280) kiana-permissions::boundaries boundary_keys_parsing
        PASS [   0.012s] (184/280) kiana-permissions::boundaries deny_instead_of_prompting_wraps_ask
        PASS [   0.011s] (185/280) kiana-permissions::boundaries incomplete_analysis_denies_when_boundary_enabled
        PASS [   0.010s] (186/280) kiana-permissions::cwd_roots cwd_does_not_widen_roots
        PASS [   0.011s] (187/280) kiana-permissions::domain_rule domain_rule_content_supplies_a_host_without_url_arguments
        PASS [   0.012s] (188/280) kiana-permissions::domain_rule domain_rule_cli_and_settings_share_the_domain_variant
        PASS [   0.012s] (189/280) kiana-permissions::domain_rule domain_rule_structured_decisions_and_priority
        PASS [   0.011s] (190/280) kiana-permissions::domain_rule domain_rule_wildcard_requires_complete_subdomain_labels
        PASS [   0.012s] (191/280) kiana-permissions::domain_rules domain_rule_parse_match_and_shell
        PASS [   0.023s] (192/280) kiana-permissions::domain_rule domain_rule_invalid_patterns_are_diagnosed_and_denied
        PASS [   0.009s] (193/280) kiana-permissions::dynamic_shell_access interpreter_module_and_preload_flags_are_dynamic
        PASS [   0.009s] (194/280) kiana-permissions::dynamic_shell_access interpreter_names_in_argument_position_are_not_dynamic
        PASS [   0.008s] (195/280) kiana-permissions::dynamic_shell_access interpreter_scripts_and_inline_code_are_still_dynamic
        PASS [   0.009s] (196/280) kiana-permissions::dynamic_shell_access single_quoted_substitution_markers_are_literal
        PASS [   0.009s] (197/280) kiana-permissions::dynamic_shell_access wrapped_interpreters_are_still_dynamic
        PASS [   0.010s] (198/280) kiana-permissions::exact_argv_rule approved_exact_argv_rule_keeps_the_same_override_boundaries
        PASS [   0.014s] (199/280) kiana-permissions::dynamic_shell_access workspace_asks_for_substitutions_and_wrapped_interpreters
        PASS [   0.010s] (200/280) kiana-permissions::exact_argv_rule exact_argv_allows_only_the_same_argument_sequence
        PASS [   0.011s] (201/280) kiana-permissions::exact_argv_rule exact_argv_deny_and_ask_rules_narrow_without_allowing
        PASS [   0.009s] (202/280) kiana-permissions::exact_argv_rule exact_argv_rule_does_not_override_dynamic_expansion
        PASS [   0.011s] (203/280) kiana-permissions::exact_argv_rule exact_argv_rule_derived_from_request
        PASS [   0.009s] (204/280) kiana-permissions::exact_argv_rule exact_argv_rule_may_override_inline_interpreter_script_blocking
        PASS [   0.009s] (205/280) kiana-permissions::exact_argv_rule exact_argv_rule_never_overrides_untrusted_shell_analysis
        PASS [   0.009s] (206/280) kiana-permissions::exact_argv_rule exact_argv_rule_never_overrides_network_commands
        PASS [   0.010s] (207/280) kiana-permissions::exact_argv_rule exact_argv_rule_never_overrides_dangerous_commands
        PASS [   0.008s] (208/280) kiana-permissions::exact_argv_rule exact_argv_rules_round_trip_and_do_not_look_like_old_formats
        PASS [   0.008s] (209/280) kiana-permissions::exact_argv_rule old_rule_formats_are_still_parsed_and_serialized_identically
        PASS [   0.009s] (210/280) kiana-permissions::exact_argv_rule old_exact_command_semantics_are_unchanged
        PASS [   0.009s] (211/280) kiana-permissions::exact_argv_rule malformed_argv_rules_are_dropped_instead_of_widening
        PASS [   0.008s] (212/280) kiana-permissions::extension_authz builtin_non_filesystem_tools_keep_the_workspace_allow
        PASS [   0.009s] (213/280) kiana-permissions::extension_authz web_tools_are_classified_as_network_and_ask
        PASS [   0.010s] (214/280) kiana-permissions::extension_authz extension_tools_ask_in_workspace_mode
        PASS [   0.010s] (215/280) kiana-permissions::extension_authz explicit_deny_still_wins_for_extension_tools
        PASS [   0.015s] (216/280) kiana-permissions::path_glob execute_requests_use_read_and_write_paths
        PASS [   0.010s] (217/280) kiana-permissions::path_glob glob_roots_resolution
        PASS [   0.016s] (218/280) kiana-permissions::path_glob glob_matching_semantics
        PASS [   0.018s] (219/280) kiana-permissions::path_glob invalid_glob_patterns_are_rejected
        PASS [   0.012s] (220/280) kiana-permissions::path_glob path_glob_is_bounded_and_never_panics
        PASS [   0.012s] (221/280) kiana-permissions::path_glob path_glob_resolves_symlinked_rule_roots_and_fixed_prefixes
        PASS [   0.009s] (222/280) kiana-permissions::plan_mode_read_only built_in_plan_session_tools_are_allowed_in_each_supported_mode
        PASS [   0.014s] (223/280) kiana-permissions::path_glob path_glob_restrictions_match_both_lexical_and_resolved_paths
        PASS [   0.013s] (224/280) kiana-permissions::path_glob rule_paths_do_not_follow_process_cwd
        PASS [   0.009s] (225/280) kiana-permissions::plan_mode_read_only read_only_mode_allows_web_queries_subject_to_permission_rules
        PASS [   0.008s] (226/280) kiana-permissions::read_boundary explicit_bypass_skips_the_floor
        PASS [   0.010s] (227/280) kiana-permissions::read_boundary dotenv_inside_the_workspace_is_a_normal_project_file
        PASS [   0.009s] (228/280) kiana-permissions::read_boundary dotenv_outside_the_workspace_is_denied_for_write_and_shell_reads
        PASS [   0.014s] (229/280) kiana-permissions::plan_mode_read_only read_only_mode_enforces_the_gate_before_allow_rules
        PASS [   0.008s] (230/280) kiana-permissions::read_only_shell read_only_shell_honors_explicit_argv_prefixes
        PASS [   0.009s] (231/280) kiana-permissions::read_only_shell read_only_shell_checks_arguments_and_every_segment
        PASS [   0.008s] (232/280) kiana-permissions::rule_diagnostics diagnostics_have_key_path_code_and_disposition
        PASS [   0.010s] (233/280) kiana-permissions::rule_diagnostics entry_type_and_decision_errors
        PASS [   0.012s] (234/280) kiana-permissions::rule_diagnostics invalid_allow_is_dropped_and_never_grants
        PASS [   0.016s] (235/280) kiana-permissions::rule_diagnostics every_invalid_rule_produces_a_diagnostic
        PASS [   0.009s] (236/280) kiana-permissions::rule_diagnostics invalid_deny_ask_downgrade_to_action_tool_wide
        PASS [   0.008s] (237/280) kiana-permissions::rule_diagnostics object_shape_errors_without_tool_are_dropped
        PASS [   0.008s] (238/280) kiana-permissions::rule_diagnostics path_glob_without_read_or_write_actions_reports_a_warning
        PASS [   0.008s] (239/280) kiana-permissions::rule_diagnostics raw_is_truncated
        PASS [   0.007s] (240/280) kiana-permissions::rule_parse bracket_syntax_and_escaping
        PASS [   0.008s] (241/280) kiana-permissions::rule_parse display_text_roundtrip
        PASS [   0.017s] (242/280) kiana-permissions::rule_parse bash_prefix_exact_wildcard_dispatch
        PASS [   0.009s] (243/280) kiana-permissions::rule_parse display_text_with_reason_and_actions
        PASS [   0.010s] (244/280) kiana-permissions::rule_parse exact_restrictions_match_network_dangerous_and_dynamic_commands
        PASS [   0.011s] (245/280) kiana-permissions::rule_parse legacy_prefixes_and_tool_aliases
        PASS [   0.009s] (246/280) kiana-permissions::security_baseline credential_paths_stay_denied_by_the_safety_floor
        PASS [   0.009s] (247/280) kiana-permissions::security_baseline explicit_default_mode_keeps_its_existing_read_semantics
        PASS [   0.013s] (248/280) kiana-permissions::security_baseline injected_permission_paths_cannot_hide_the_real_target
        PASS [   0.009s] (249/280) kiana-permissions::security_baseline non_filesystem_tools_keep_their_allow_semantics
        PASS [   0.014s] (250/280) kiana-permissions::security_baseline new_rule_variants_keep_deny_first_order
        PASS [   0.009s] (251/280) kiana-permissions::security_baseline reads_and_writes_inside_the_workspace_are_allowed
        PASS [   0.009s] (252/280) kiana-permissions::security_baseline read_only_mode_denies_reads_outside_the_workspace
        PASS [   0.012s] (253/280) kiana-permissions::security_baseline plain_commands_inside_the_workspace_are_allowed
        PASS [   0.011s] (254/280) kiana-permissions::security_baseline search_tools_outside_the_workspace_ask_in_workspace_mode
        PASS [   0.011s] (255/280) kiana-permissions::security_baseline reads_and_writes_outside_the_workspace_are_asked
        PASS [   0.011s] (256/280) kiana-permissions::security_baseline shell_commands_touching_outside_paths_or_the_network_are_asked
        PASS [   0.009s] (257/280) kiana-permissions::security_baseline workspace_mode_never_defaults_to_allow_for_unknown_actions
        PASS [   0.010s] (258/280) kiana-permissions::security_baseline workspace_mode_is_the_parsed_default_security_mode
        PASS [   0.011s] (259/280) kiana-permissions::shell_analysis analyzer_caps_subcommands_and_marks_unknown
        PASS [   0.008s] (260/280) kiana-permissions::shell_analysis analyzer_reports_redirections_heredoc_and_substitutions
        PASS [   0.010s] (261/280) kiana-permissions::shell_analysis builtin_tool_names_also_constrain_virtual_operations
        PASS [   0.009s] (262/280) kiana-permissions::shell_analysis catastrophic_compound_command_is_denied_even_with_tool_wide_allow
        PASS [   0.008s] (263/280) kiana-permissions::shell_analysis network_heuristic_marks_curl_even_with_virtual_operations
        PASS [   0.013s] (264/280) kiana-permissions::shell_analysis compound_commands_never_match_prefix_allow
        PASS [   0.011s] (265/280) kiana-permissions::shell_analysis exact_prefix_and_wildcard_rules_have_distinct_semantics
        PASS [   0.008s] (266/280) kiana-permissions::shell_analysis powershell_backtick_escapes_and_backslash_is_literal
        PASS [   0.012s] (267/280) kiana-permissions::shell_analysis powershell_backslash_semicolon_cannot_hide_a_second_statement
        PASS [   0.015s] (268/280) kiana-permissions::shell_analysis partial_analysis_asks_even_with_tool_wide_allow
        PASS [   0.008s] (269/280) kiana-permissions::shell_analysis powershell_cr_and_pipeline_are_statement_separators
        PASS [   0.008s] (270/280) kiana-permissions::shell_analysis rule_suggestions_never_generate_program_star
        PASS [   0.011s] (271/280) kiana-permissions::shell_analysis redirection_substitution_and_unclosed_quotes_are_not_allowed_by_prefix
        PASS [   0.008s] (272/280) kiana-permissions::shell_analysis unclosed_quote_asks_even_with_tool_wide_allow
        PASS [   0.009s] (273/280) kiana-permissions::shell_analysis virtual_operations_expose_shell_equivalents
        PASS [   0.009s] (274/280) kiana-permissions::shell_analysis virtual_read_operations_are_constrained_by_path_deny_rules
        PASS [   0.009s] (275/280) kiana-permissions::shell_analysis virtual_tool_deny_rules_constrain_shell_operations
        PASS [   0.010s] (276/280) kiana-permissions::shell_analysis virtual_write_operations_are_constrained_by_path_deny_rules
        PASS [   0.010s] (277/280) kiana-permissions::shell_analysis wildcard_deny_scans_each_subcommand
        PASS [   0.012s] (278/280) kiana-permissions::shell_analysis wildcard_rule_roundtrips_through_settings
        PASS [   0.010s] (279/280) kiana-permissions::shell_analysis writing_git_config_is_not_auto_allowed_in_accept_edits
        PASS [   0.431s] (280/280) kiana-permissions::read_only_shell read_only_shell_acceptance_matrix
────────────
     Summary [   1.011s] 280 tests run: 280 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code></summary>

```text
[PASS] ratchet (scanned_files=1817, baseline_entries=510, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1817)
Architecture checks: PASS (2/2)
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps --document-private-items</code></summary>

```text
 Documenting kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.49s
   Generated /data/cargo-target/doc/kiana_permissions/index.html
```

</details>
