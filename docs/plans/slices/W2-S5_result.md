# W2-S5 结果报告

将原 1,355 行的 `runner.rs` 拆为 `runner/` 下的 6 个模块，最长的 `audit_merge.rs` 为 472 行。任务书指定的 6 条验收命令已全部执行，其中 5 条通过。Nextest 执行 72 项，67 项通过，5 项失败，0 项跳过。

## 拆分内容

- `mod.rs` 保留公开类型与常量、执行器构造与配置接口。
- `registry.rs` 实现配置注册、信任过滤、条件匹配和稳定排序。
- `execute.rs` 负责事件校验、顺序执行、取消、单次执行和输入改写。
- `prompt.rs` 负责宿主模型调用、状态、取消和超时。
- `async_hooks.rs` 负责后台命令排队、运行和完成回调。
- `audit_merge.rs` 负责命令及 HTTP 输出合并、决策和审计记录。

公开声明仍位于 `runner`，`lib.rs` 中的模块声明和 crate 根重导出保持原样。按拆分前的顺序重组实现，去掉新增的实现块边界、内部可见性并还原一处因可见性加长而换行的签名后，原导入区之后的 1,322 行与当前工作树快照逐字节一致。比对覆盖了 `http::build_client(false)`、同步命令的取消参数及提前退出，以及同步 HTTP 的优先取消分支。对本 crate 其余文件和根 `Cargo.lock` 的前后 SHA-256 校验通过。

按纯结构移动约束，原有函数体全部保留。附加的定向架构检查按新文件路径套用 120 行上限，标记了 `execute.rs` 和 `audit_merge.rs`。其中 `run_event_with_async_completion`（186 行）、`apply_command_run`（156 行）和 `apply_json_output`（148 行）均为迁移前已有函数。本切片没有新增函数，也没有改动棘轮配置。

## 验收命令与原始输出

以下命令在同一组增量编译环境变量下按任务书顺序执行。含本地 HTTP socket 用例的 `hooks_integration.rs` 留待任务书安排的 Gate 2 本机全量验收。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 模块行数

```bash
wc -l crates/kiana-hooks/src/runner/*.rs
```

退出码 `0`。

```text
  168 crates/kiana-hooks/src/runner/async_hooks.rs
  472 crates/kiana-hooks/src/runner/audit_merge.rs
  259 crates/kiana-hooks/src/runner/execute.rs
  339 crates/kiana-hooks/src/runner/mod.rs
  117 crates/kiana-hooks/src/runner/prompt.rs
   81 crates/kiana-hooks/src/runner/registry.rs
 1436 总计
```

### 2. 格式检查

```bash
cargo fmt --check -p kiana-hooks
```

退出码 `0`。原始输出为空。

```text
```

### 3. 全目标编译

```bash
cargo check -p kiana-hooks --all-targets
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 48.74s
```

### 4. 严格 Clippy

```bash
cargo clippy -p kiana-hooks --no-deps -- -D warnings
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking tokio-util v0.7.20
    Checking tower v0.5.3
    Checking async-compression v0.4.51
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking raw-cpuid v11.6.0
    Checking tokio-tungstenite v0.30.0
    Checking h2 v0.4.20
    Checking tower-http v0.6.11
    Checking inotify v0.11.5
    Checking png v0.18.1
    Checking notify-types v2.1.0
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking pulp v0.22.3
    Checking notify v8.2.1
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking hyper v1.12.0
    Checking hyper-util v0.1.21
    Checking hyper-rustls v0.27.10
    Checking exr v1.74.2
    Checking reqwest v0.13.5
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking image v0.25.10
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 09s
```

### 5. 指定测试

```bash
cargo nextest run -p kiana-hooks --lib --test hooks_if --test hooks_once --test hooks_config_v2 --test hooks_event_matrix --test-threads 4
```

退出码 `100`。

```text
    Blocking waiting for file lock on build directory
   Compiling h2 v0.4.20
   Compiling serde_json v1.0.154
   Compiling url v2.5.8
   Compiling tower-http v0.6.11
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling pulp v0.22.3
   Compiling photon-rs v0.3.3
   Compiling hyper v1.12.0
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling hyper-util v0.1.21
   Compiling exr v1.74.2
   Compiling semver v1.0.27
   Compiling deadpool v0.12.3
   Compiling hyper-rustls v0.27.10
   Compiling assert-json-diff v2.0.2
   Compiling reqwest v0.13.5
   Compiling tempfile v3.27.0
   Compiling wiremock v0.6.5
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling image v0.25.10
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `test` profile [unoptimized] target(s) in 2m 31s
────────────
 Nextest run ID 80c0ce05-1a76-49d3-bea0-ebffea71e3c4 with nextest profile: default
    Starting 72 tests across 5 binaries
        PASS [   0.009s] ( 1/72) kiana-hooks command::process_group_targets_exclude_reserved_and_overflowing_pids
        PASS [   0.009s] ( 2/72) kiana-hooks command::tests::environment_is_filtered_to_the_allowlist_and_overrides_win
        PASS [   0.010s] ( 3/72) kiana-hooks command::tests::capped_reader_does_not_truncate_short_output
        PASS [   0.010s] ( 4/72) kiana-hooks command::tests::capped_reader_keeps_limit_and_counts_all_bytes
        PASS [   0.009s] ( 5/72) kiana-hooks config::tests::bad_entries_are_skipped_with_diagnostics
        PASS [   0.009s] ( 6/72) kiana-hooks config::tests::defaults_type_to_command_and_timeout_to_30s
        PASS [   0.009s] ( 7/72) kiana-hooks config::tests::http_url_is_validated_at_load_time
        PASS [   0.010s] ( 8/72) kiana-hooks config::tests::from_settings_reads_hooks_key
        PASS [   0.008s] ( 9/72) kiana-hooks event::tests::config_change_event_contract
        PASS [   0.009s] (10/72) kiana-hooks config::tests::parses_command_and_http_handlers
        PASS [   0.012s] (11/72) kiana-hooks config::tests::timeout_must_be_positive_and_bounded
        PASS [   0.012s] (12/72) kiana-hooks http::tests::env_interpolation_only_uses_allowed_variables
        PASS [   0.013s] (13/72) kiana-hooks http::tests::header_values_are_sanitized_against_crlf_injection
        PASS [   0.012s] (14/72) kiana-hooks http::tests::url_host_wildcard_stops_at_the_path
        PASS [   0.019s] (15/72) kiana-hooks http::tests::url_patterns_are_escaped_globs_not_raw_regex
        PASS [   0.008s] (16/72) kiana-hooks if_condition::tests::condition_delimiters_respect_escape_parity
        PASS [   0.015s] (17/72) kiana-hooks http::tests::url_patterns_use_star_as_wildcard
        PASS [   0.037s] (18/72) kiana-hooks http::tests::remote_redirect_to_loopback_requires_url_allowlist
        PASS [   0.018s] (19/72) kiana-hooks if_condition::tests::path_conditions_fail_closed_without_roots
        PASS [   0.017s] (20/72) kiana-hooks if_condition::tests::powershell_conditions_require_a_matching_command
        PASS [   0.012s] (21/72) kiana-hooks if_condition::tests::shell_prefix_rule_matches_subcommands_at_whitespace_boundaries
        PASS [   0.010s] (22/72) kiana-hooks if_condition::tests::wildcard_segments_match_in_order_without_overlapping
        PASS [   0.009s] (23/72) kiana-hooks input::tests::serializes_expected_fields_and_omits_none
        PASS [   0.009s] (24/72) kiana-hooks input::tests::matcher_subject_reports_event_field
        PASS [   0.009s] (25/72) kiana-hooks input::tests::serializes_config_change_fields
        PASS [   0.008s] (26/72) kiana-hooks matcher::tests::exact_and_pipe_list_do_not_treat_dot_as_wildcard
        PASS [   0.008s] (27/72) kiana-hooks matcher::tests::invalid_regex_is_a_typed_error
        PASS [   0.011s] (28/72) kiana-hooks matcher::tests::empty_and_star_match_everything
        PASS [   0.010s] (29/72) kiana-hooks matcher::tests::missing_subject_matches_all
        PASS [   0.010s] (30/72) kiana-hooks output::tests::escapes_xml_in_the_right_order
        PASS [   0.010s] (31/72) kiana-hooks output::tests::parses_full_json_contract
        PASS [   0.012s] (32/72) kiana-hooks output::tests::invalid_json_and_wrong_types_are_reported
        PASS [   0.016s] (33/72) kiana-hooks matcher::tests::regex_patterns_compile_and_match
        PASS [   0.010s] (34/72) kiana-hooks output::tests::parses_plain_and_empty
        PASS [   0.011s] (35/72) kiana-hooks ssrf::tests::metadata_ip_detection_covers_mapped_forms
        PASS [   0.012s] (36/72) kiana-hooks ssrf::tests::loopback_is_allowed_but_private_and_link_local_are_not
        PASS [   0.009s] (37/72) kiana-hooks ssrf::tests::redirect_dns_answers_cannot_alias_loopback
        PASS [   0.008s] (38/72) kiana-hooks ssrf::tests::url_validation_allows_loopback_and_public_hosts
        PASS [   0.009s] (39/72) kiana-hooks ssrf::tests::url_validation_rejects_file_and_private_targets
        PASS [   0.011s] (40/72) kiana-hooks trust::tests::hash_is_stable_and_normalized
        PASS [   0.011s] (41/72) kiana-hooks trust::tests::hash_preserves_prompt_http_and_matcher_text
        PASS [   0.010s] (42/72) kiana-hooks trust::tests::hash_version_change_invalidates_entries
        PASS [   0.009s] (43/72) kiana-hooks trust::tests::invalid_entries_do_not_bypass_approval_at_a_shared_event_path
        PASS [   0.009s] (44/72) kiana-hooks::hooks_config_v2 http_if_is_ignored
        PASS [   0.010s] (45/72) kiana-hooks::hooks_config_v2 if_on_unsupported_event_is_diagnostic
        PASS [   0.011s] (46/72) kiana-hooks::hooks_config_v2 if_condition_parsing_table
        PASS [   0.009s] (47/72) kiana-hooks::hooks_config_v2 invalid_if_is_disabled_with_diagnostic
        PASS [   0.012s] (48/72) kiana-hooks::hooks_config_v2 once_status_message_async_rewake_parse
        PASS [   0.009s] (49/72) kiana-hooks::hooks_config_v2 prompt_handler_model_optional
        PASS [   0.013s] (50/72) kiana-hooks::hooks_config_v2 prompt_handler_requires_prompt
        PASS [   0.010s] (51/72) kiana-hooks::hooks_config_v2 prompt_handler_timeout_bounds
        PASS [   0.011s] (52/72) kiana-hooks::hooks_config_v2 unsupported_if_content_reports_diagnostic_at_the_field
        PASS [   0.014s] (53/72) kiana-hooks::hooks_config_v2 strict_and_lenient_agree_on_valid_config
        PASS [   0.018s] (54/72) kiana-hooks::hooks_config_v2 valid_if_compiles
        PASS [   0.017s] (55/72) kiana-hooks::hooks_config_v2 wrong_types_are_typed_errors_with_field_path
        PASS [   0.010s] (56/72) kiana-hooks::hooks_event_matrix all_events_roundtrip_names
        PASS [   0.008s] (57/72) kiana-hooks::hooks_event_matrix new_event_metadata_matches_spec
        PASS [   0.102s] (58/72) kiana-hooks::hooks_if if_and_matcher_are_anded
        PASS [   0.184s] (59/72) kiana-hooks::hooks_event_matrix event_metadata_matrix_matches_snapshot
        PASS [  90.119s] (60/72) kiana-hooks::hooks_if if_absent_matches_all
        SLOW [>120.000s] (─────) kiana-hooks::hooks_if apply_patch_matches_each_file_header
        SLOW [>120.000s] (─────) kiana-hooks::hooks_if if_bash_git_commit_matches_only_commit
        PASS [ 120.122s] (61/72) kiana-hooks::hooks_if apply_patch_matches_each_file_header
        PASS [  30.035s] (62/72) kiana-hooks::hooks_if if_tool_name_only
        SLOW [>120.000s] (─────) kiana-hooks::hooks_if if_edit_path_glob
        FAIL [  30.037s] (63/72) kiana-hooks::hooks_if if_uses_input_rewritten_by_the_previous_hook
  stdout ───

    running 1 test
    test if_uses_input_rewritten_by_the_previous_hook ... FAILED

    failures:

    failures:
        if_uses_input_rewritten_by_the_previous_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 8 filtered out; finished in 30.03s

  stderr ───

    thread 'if_uses_input_rewritten_by_the_previous_hook' (3520) panicked at crates/kiana-hooks/tests/hooks_if.rs:90:9:
    assertion `left == right` failed
      left: None
     right: Some(Object {"command": String("git commit -m ok")})
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  30.039s] (64/72) kiana-hooks::hooks_if path_glob_matches_normalized_symlink_target
        PASS [ 150.054s] (65/72) kiana-hooks::hooks_if if_edit_path_glob
        PASS [ 180.046s] (66/72) kiana-hooks::hooks_if if_bash_git_commit_matches_only_commit
        FAIL [  30.038s] (67/72) kiana-hooks::hooks_once once_failure_keeps_hook
  stdout ───

    running 1 test
    test once_failure_keeps_hook ... FAILED

    failures:

    failures:
        once_failure_keeps_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.03s

  stderr ───

    thread 'once_failure_keeps_hook' (3532) panicked at crates/kiana-hooks/tests/hooks_once.rs:81:9:
    assertion `left == right` failed
      left: Timeout
     right: Blocked
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.037s] (68/72) kiana-hooks::hooks_once once_is_not_persisted
  stdout ───

    running 1 test
    test once_is_not_persisted ... FAILED

    failures:

    failures:
        once_is_not_persisted

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.03s

  stderr ───

    thread 'once_is_not_persisted' (3535) panicked at crates/kiana-hooks/tests/hooks_once.rs:129:5:
    assertion failed: first.run_event(&input).await.unwrap().runs.is_empty()
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.052s] (69/72) kiana-hooks::hooks_once once_json_deny_with_exit_zero_keeps_hook
  stdout ───

    running 1 test
    test once_json_deny_with_exit_zero_keeps_hook ... FAILED

    failures:

    failures:
        once_json_deny_with_exit_zero_keeps_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.04s

  stderr ───

    thread 'once_json_deny_with_exit_zero_keeps_hook' (3538) panicked at crates/kiana-hooks/tests/hooks_once.rs:104:13:
    assertion `left == right` failed
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  60.052s] (70/72) kiana-hooks::hooks_if read_matches_path_glob
        FAIL [  30.049s] (71/72) kiana-hooks::hooks_once once_success_removes_hook
  stdout ───

    running 1 test
    test once_success_removes_hook ... FAILED

    failures:

    failures:
        once_success_removes_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.04s

  stderr ───

    thread 'once_success_removes_hook' (3542) panicked at crates/kiana-hooks/tests/hooks_once.rs:62:5:
    assertion `left == right` failed
      left: Timeout
     right: Success
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  60.067s] (72/72) kiana-hooks::hooks_once status_message_reaches_run_and_audit_records
────────────
     Summary [ 240.501s] 72 tests run: 67 passed (3 slow), 5 failed, 0 skipped
        FAIL [  30.037s] (63/72) kiana-hooks::hooks_if if_uses_input_rewritten_by_the_previous_hook
        FAIL [  30.038s] (67/72) kiana-hooks::hooks_once once_failure_keeps_hook
        FAIL [  30.037s] (68/72) kiana-hooks::hooks_once once_is_not_persisted
        FAIL [  30.052s] (69/72) kiana-hooks::hooks_once once_json_deny_with_exit_zero_keeps_hook
        FAIL [  30.049s] (71/72) kiana-hooks::hooks_once once_success_removes_hook
error: test run failed
```

### 6. 源目录 Git 状态

```bash
git status --short -- crates/kiana-hooks/src/
```

退出码 `0`。

```text
 M crates/kiana-hooks/src/command.rs
 M crates/kiana-hooks/src/http.rs
 D crates/kiana-hooks/src/runner.rs
 M crates/kiana-hooks/src/ssrf.rs
?? crates/kiana-hooks/src/runner/
```

Git 状态中的 `command.rs`、`http.rs` 和 `ssrf.rs` 是拆分前已有的工作树改动，前后文件校验一致。

## Nextest 失败复核

使用拆分前的 `runner.rs` 快照和校验一致的本 crate 源码，在临时目录中用同一套依赖重新构建测试二进制。拆分前复跑得到与本次 Nextest 相同的 5 个失败用例。其中 `once_success_removes_hook` 在拆分前后单独运行均在约 30 秒后返回 `Timeout`，断言期望 `Success`，两次退出码均为 `101`。

- `if_uses_input_rewritten_by_the_previous_hook`
- `once_failure_keeps_hook`
- `once_is_not_persisted`
- `once_json_deny_with_exit_zero_keeps_hook`
- `once_success_removes_hook`

## 拆分前的未提交差异

```bash
git diff -- crates/kiana-hooks/src/runner.rs
```

```diff
diff --git a/crates/kiana-hooks/src/runner.rs b/crates/kiana-hooks/src/runner.rs
index a35584c..a1a7401 100644
--- a/crates/kiana-hooks/src/runner.rs
+++ b/crates/kiana-hooks/src/runner.rs
@@ -385,7 +385,7 @@ impl HookRunner {
     /// [`HookError::Config`]。
     pub fn new(registry: HookRegistry, config: HookRunnerConfig) -> Result<Self, HookError> {
         let policy = http::compile_policy(&config.http_policy)?;
-        let client = http::build_client()?;
+        let client = http::build_client(false)?;
         Ok(Self {
             registry,
             config,
@@ -549,9 +549,12 @@ impl HookRunner {
                         command.timeout,
                         &input_json,
                         &context,
-                        pending(),
+                        cancelled(),
                     )
                     .await;
+                    if run.cancelled {
+                        break;
+                    }
                     self.apply_command_run(
                         &mut outcome,
                         state,
@@ -563,8 +566,11 @@ impl HookRunner {
                     )
                 }
                 HookHandlerConfig::Http(http_config) => {
-                    let run =
-                        http::run_http(&self.client, http_config, &self.policy, &input_json).await;
+                    let run = tokio::select! {
+                        biased;
+                        () = cancelled() => break,
+                        run = http::run_http(&self.client, http_config, &self.policy, &input_json) => run,
+                    };
                     self.apply_http_run(
                         &mut outcome,
                         state,
```
