# WP07-S5 结果报告

## 1. 目标达成

6 个新增用例覆盖信任判定在损坏存储、锁竞争和持久化失败时的行为。起点为 `04493c272aa9aad2339e7afd3b326261d3ca32b8`（WP07-S4）。

| AC | 测试文件与名称 | 夹具与判据 |
| --- | --- | --- |
| AC19 | `regressions_gate_fixes.rs` · `agents_only_project_reads_trust_store_and_aborts_on_corrupt_file` | 仅放置 `.kiana/agents/probe.md`，在隔离的 agent 目录写入 `{not-json`。执行 `--help`，退出码为 1，stdout 为空，stderr 以 `Error: Failed to read trust store ` 开头、含 `Expected property name`，且无 `Warning:`。 |
| AC20 | `trust_manager.rs` · `reports_lock_contention_for_reads_and_writes` | 在临时目录创建当前 mtime 的 `trust.json.lock`，调用 `get` 与 `set(Some(true))`。两者均返回 `Err`，且 `TrustError.message` 包含 `Lock file is already being held`。 |
| AC21 | `project_trust.rs` · `ui_selection_propagates_trust_store_write_failure` | 使用带 `.kiana/settings.json` 的项目，UI 回调占用锁并选择 `Trust`。判定返回含 `Lock file is already being held` 的 `Err`，清锁后 `store.get(&cwd)` 返回 `None`。 |
| AC22 | `regressions_gate_fixes.rs` · `approve_flag_skips_corrupt_trust_store` | 项目含 `AGENTS.md`，信任存储为 `{not-json`。执行 `--help --approve`，退出码为 0，stdout 含 `Usage:`，stderr 无 `Failed to read trust store`。显式批准在第 1 步返回。 |
| AC26 | `trust_manager.rs` · `takes_over_stale_lock_left_by_killed_process` | 在 Unix 上创建空的锁目录并回拨目录 mtime。`set(Some(true))` 成功，释放后锁目录消失，`get` 读回 `Some(true)`。 |
| AC27 | `regressions_gate_fixes.rs` · `zero_byte_trust_store_aborts_and_recovers_after_delete` | agents-only 项目第一次执行 `--help` 时遇到 0 字节存储，退出码为 1，stdout 为空，stderr 以 `Error: Failed to read trust store ` 开头、含 `Unexpected end of JSON input`，且无 `Warning:`。测试显式删除文件后第二次启动退出码为 0，stdout 含 `Usage:`。 |

AC21 在 `select` 回调内创建锁。此时第 4 步的存储读取已经完成，随后第 7 步保存选项才会遇到锁。如果提前创建锁，第 4 步就会返回同样的错误，测试无法定位保存失败。

AC26 用 `FileTimes` 将锁目录的 mtime 设为 `UNIX_EPOCH`，让目录年龄远超 10 秒的陈旧阈值。空目录模拟进程被 `kill -9` 终止后未能释放的锁，以固定时间戳触发接管判定。

## 2. 改动清单

| 文件 | 行号 | 新增 / 删除 | 内容 |
| --- | --- | ---: | --- |
| `crates/kiana-config/tests/trust_manager.rs` | 386–441 | 56 / 0 | 追加读写竞争与过期锁接管测试。 |
| `crates/kiana-config/tests/project_trust.rs` | 376–418 | 43 / 0 | 追加 `LockOnSelectUi` 和 UI 写入失败测试。 |
| `crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` | 586–676 | 91 / 0 | 追加真实二进制的坏存储、批准优先和删除后恢复测试。 |
| `docs/plans/slices/WP07-S5_result.md` | 1–190 | 190 / 0 | 记录验收、验证和风险。 |

| 新增测试 | 位置 | 断言要点 |
| --- | --- | --- |
| `reports_lock_contention_for_reads_and_writes` | `trust_manager.rs` 387–417 | 分别取读、写的 `Err` 并核对固定文案，结束时显式清锁。 |
| `takes_over_stale_lock_left_by_killed_process` | `trust_manager.rs` 419–441 | `set` 成功后先检查锁目录消失，再读回决定。 |
| `ui_selection_propagates_trust_store_write_failure` | `project_trust.rs` 391–418 | `expect_err` 要求错误上抛，清锁后查证决定未落盘。 |
| `agents_only_project_reads_trust_store_and_aborts_on_corrupt_file` | `regressions_gate_fixes.rs` 587–608 | 固定退出码、输出通道和 V8 解析错误，断言无警告。 |
| `approve_flag_skips_corrupt_trust_store` | `regressions_gate_fixes.rs` 610–633 | 固定成功退出和 stdout 帮助输出，检查 stderr 无读库错误。 |
| `zero_byte_trust_store_aborts_and_recovers_after_delete` | `regressions_gate_fixes.rs` 635–676 | 固定空文件解析错误与恢复结果。第一次运行后文件仍为 0 字节，显式删除并第二次运行后文件仍不存在。两次使用各自的输出文件名。 |

`LockOnSelectUi` 位于 `project_trust.rs` 377–389。

```rust
/// 在选择回调内占用锁，让第 4 步能读到信任存储，第 7 步写入时才失败。
struct LockOnSelectUi {
    lock_path: String,
    selected: Option<String>,
}

#[async_trait]
impl ProjectTrustUi for LockOnSelectUi {
    async fn select(&self, _title: &str, _options: Vec<String>) -> Option<String> {
        fs::create_dir_all(&self.lock_path).expect("create lock dir");
        self.selected.clone()
    }
}
```

## 3. 验证输出

构建使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`。两个 crate 的 6 个新增用例在各自定向运行和全量运行中均通过。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-config` | 0 | `Finished dev profile`，12.79 秒。 |
| `cargo check -p kiana-coding-agent` | 0 | `Finished dev profile`，0.56 秒。 |
| `cargo nextest run -p kiana-config -E 'test(/reports_lock_contention_for_reads_and_writes\|ui_selection_propagates_trust_store_write_failure\|takes_over_stale_lock_left_by_killed_process/)'` | 0 | `Summary [   0.378s] 3 tests run: 3 passed, 905 skipped`。 |
| `cargo nextest run -p kiana-config` | 100 | `Summary [ 164.338s] 907 tests run: 885 passed (1 slow), 22 failed, 1 skipped`。 |
| `cargo nextest run -p kiana-coding-agent -E 'test(/agents_only_project_reads_trust_store_and_aborts_on_corrupt_file\|approve_flag_skips_corrupt_trust_store\|zero_byte_trust_store_aborts_and_recovers_after_delete/)'` | 0 | `Summary [   2.389s] 3 tests run: 3 passed, 587 skipped`。 |
| `cargo nextest run -p kiana-coding-agent --test regressions_gate_fixes` | 0 | `Summary [   2.504s] 14 tests run: 14 passed, 0 skipped`。 |
| `cargo nextest run -p kiana-coding-agent` | 100 | `Summary [  29.400s] 585 tests run: 535 passed, 50 failed, 5 skipped`。 |
| `cargo clippy -p kiana-config` | 开工 0，改后 0 | 本 crate 均为 4 条，含依赖均为 33 条，诊断内容一致。 |
| `cargo clippy -p kiana-coding-agent` | 开工 0，改后 0 | 本 crate 均为 2 条，含依赖均为 78 条，诊断内容一致。 |
| `cargo fmt --check -p kiana-config` | 开工 0，改后 0 | 两轮均无输出，0 处差异。 |
| `cargo fmt --check -p kiana-coding-agent` | 开工 0，首次改后 1，复查 0 | 首次改后发现新增的 `run_cli` 调用和 `fs::metadata` 链各一处折行差异。手动调整后输出为空，与开工基线一致。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 无输出。补查 `git diff --stat -- ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` 也退出 0，无输出。 |
| `git diff --name-only` | 0 | 共 13 个受跟踪文件，含开工已有的 10 个计划文档与下列 3 个测试文件。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain` | 0 | 开工 50 条，收尾 54 条。新增 3 个测试文件的修改项和本报告的未跟踪项，无移除条目及 `*.snap.new`。 |

补充验证的退出码如下。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo clippy -p kiana-config --test trust_manager --test project_trust` | 0 | 两个测试目标均无 Clippy 告警。 |
| `cargo clippy -p kiana-coding-agent --test regressions_gate_fixes` | 0 | 该测试目标无 Clippy 告警。 |
| `cargo nextest list -p kiana-config --message-format json` | 0 | 列出该轮 907 个运行用例，用于定位尚未结束的慢用例。 |

`git diff --name-only` 相对开工状态新增的条目如下。三个文件合计新增 190 行、删除 0 行。

```text
crates/kiana-coding-agent/tests/regressions_gate_fixes.rs
crates/kiana-config/tests/project_trust.rs
crates/kiana-config/tests/trust_manager.rs
```

### `kiana-config` 全量失败

- 21 项既有用例属于已知环境限制。`model_catalog_protocol` 1 项、`radius` 4 项、`remote_catalog_provider` 16 项均在 wiremock 绑定本地端口时报告 `Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。
- `config_audit::audit_failure_does_not_fail_the_write` 在 `config_audit.rs:292` 报 ``called `Option::unwrap()` on a `None` value``。用 `RUST_BACKTRACE=1 cargo nextest run -p kiana-config -E 'test(=audit_failure_does_not_fail_the_write)'` 单独复跑，退出 0，`Summary [   0.332s] 1 test run: 1 passed, 907 skipped`。该既有用例的审计锁由线程延时释放，实际等待受调度影响。
- 既有的 `concurrent_setters_are_never_dropped_from_the_write_queue` 被标为慢用例，155.285 秒后通过。

### `kiana-coding-agent` 全量失败

已逐条核对以下 50 项的失败输出，均为已知环境限制，涉及本地 TCP socket 的 `Operation not permitted`（EPERM）。本切片的 3 个 CLI 用例在该轮均为 `PASS`。

**`product_e2e`（10 项）**。MockProvider 启动时返回 `bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。

```text
product_e2e::approve_flag_loads_project_instructions_without_warning
product_e2e::e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
product_e2e::e2e_b_work_scope_isolates_a_from_b_across_a_b_a
product_e2e::e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
product_e2e::e2e_d_verify_never_accepts_without_evidence_and_records_user_override
product_e2e::e2e_default_permissions_allow_inside_and_deny_escape_paths
product_e2e::e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
product_e2e::help_and_list_models_never_print_the_untrusted_warning
product_e2e::no_approve_overrides_stored_trust_true
product_e2e::untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode
```

**`config_cli`、`config_headless`、`package_command_paths`（34 项）**。wiremock 绑定测试端口时返回 `Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。

```text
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
```

**`config_crash`、`config_env_e2e`（5 项）**。MockProvider 启动时返回 `bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。

```text
config_crash::kill_minus_nine_leaves_valid_session
config_env_e2e::project_env_cannot_override_path
config_env_e2e::project_env_does_not_set_provider_key
config_env_e2e::settings_env_reaches_bash_child
config_env_e2e::user_env_sets_provider_key
```

**`cli_smoke`（1 项）**。守护进程在开始监听前退出，stderr 为 `Error: failed to start daemon on 127.0.0.1:0: Operation not permitted (os error 1)`。

```text
cli_smoke::serve_mode_serves_health_and_events_then_shuts_down_on_sigint
```

## 4. 与任务书的偏差

- 测试实现无偏差。
- 全局 `git diff --name-only` 的输出包含开工时已有的 10 个计划文档差异。本切片文件范围以开工基线的增量核对。
- `kiana-config` 全量未达到任务书的全绿预期。保留 21 项 socket EPERM 和 1 项既有审计用例失败的原始结果，审计用例随后单独复跑通过。

## 5. 未做/偏离

- S6 补齐七步判定与持久化回归，覆盖 agents-only、项目指令、`trust.json` 字节格式、祖先目录继承及选择器文案（AC10–AC14、AC23）。
- S7 清理 app 死分支，补自动信任候选及交互信任提示回归（AC24、AC25）。
- S8 更新使用指南，验证 AC09 并执行七个 crate 的全量门禁。建议在允许本地 TCP 监听的环境复跑两套全量测试，并关注审计用例的锁释放时序。

## 6. 风险

- 活跃锁最多尝试 10 次，两次之间等待 20 ms，单次失败约 0.2 秒。AC20 连续读写各经历一轮，AC21 的写入经历一轮。慢机器上的调度延迟会增加实际耗时，极端停顿还可能使夹具锁超过陈旧阈值。测试只断言结果和错误文案。
- AC26 依赖文件系统支持设置和读取目录 mtime。`UNIX_EPOCH` 与陈旧阈值相距足够远，通常的时间戳舍入不会改变判定。无法设置时间戳时，测试会在夹具准备阶段报错。
- AC21 依赖信任判定先读存储、再调用 UI、最后保存选项。若生产实现调整顺序，锁错误的发生阶段可能变化，需要随判定顺序复核用例。
