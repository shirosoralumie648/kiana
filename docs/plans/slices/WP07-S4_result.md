# WP07-S4 结果报告

## 1. 目标达成

- **AC15**。首次创建 headless 运行时，项目含需要信任的资源且最终未受信时，向 stderr 写入一行固定英文警告。E2E 断言子进程退出码为 0、stderr 中完整文案恰好出现一次并以换行结束、stdout 无 `Warning:`、模型请求体无项目指令标记。
- **AC16**。E2E 给同样的项目传入 `--approve`，断言子进程退出码为 0、模型请求体含项目指令标记、stderr 无未受信警告。
- **AC17**。E2E 通过生产 `ProjectTrustStore::set` 写入 `Some(true)`，先用 `get` 校验读回值，再运行两个子进程。带 `--no-approve` 时断言退出码为 0、请求体无标记且 stderr 有警告。去掉该参数后，断言退出码为 0、第二个请求体含标记且 stderr 无警告。
- **AC18**。E2E 在未受信且含 `AGENTS.md` 的项目中分别执行 `--help` 和 `--list-models`，断言两次退出码均为 0，stdout 分别含 `Usage:` 和 `e2e-model`，stderr 均无未受信警告。

逐字文案如下。`.kiana` 由 `CONFIG_DIR_NAME` 插值。构建器返回的字符串无换行、ANSI 转义或首尾空白，`Output` 在写入时追加一个换行。

```text
Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.
```

纯决策函数的九组输入按单测顺序列出。

| 序号 | `is_initial_runtime` | `mode` | `help` | `list_models` | `has_resources` | `project_trusted` | 期望 |
| ---: | --- | --- | --- | --- | --- | --- | --- |
| 0 | `true` | `Print` | `false` | `false` | `true` | `false` | `true` |
| 1 | `true` | `Json` | `false` | `false` | `true` | `false` | `true` |
| 2 | `true` | `Rpc` | `false` | `false` | `true` | `false` | `true` |
| 3 | `true` | `Print` | `true` | `false` | `true` | `false` | `false` |
| 4 | `true` | `Print` | `false` | `true` | `true` | `false` | `false` |
| 5 | `true` | `Interactive` | `false` | `false` | `true` | `false` | `false` |
| 6 | `false` | `Print` | `false` | `false` | `true` | `false` | `false` |
| 7 | `true` | `Print` | `false` | `false` | `false` | `false` | `false` |
| 8 | `true` | `Print` | `false` | `false` | `true` | `true` | `false` |

`create_runtime_factory` 以 `session_start_event.is_none()` 识别首次创建。`has_resources` 复用加载前的 `has_trust_requiring_project_resources(&cwd)`，该检查涵盖当前目录的 `.kiana` 资源、祖先链上的项目 `.agents/skills` 和候选指令文件。唯一调用点在 `project_trust_error` 检查、`services` 成功返回并取得 `settings_manager` 之后。启用信任解析回调时，资源加载器在第 3 步以 `set_project_trusted(trusted)` 将解析结果写入该管理器。调用点读取的是 `settings_manager.is_project_trusted()` 的最终值。

## 2. 改动清单

| 文件 | 位置 | 新增 / 删除 | 内容 |
| --- | --- | ---: | --- |
| `crates/kiana-coding-agent/src/cli/project_trust.rs` | `CONFIG_DIR_NAME` 导入、三个公开函数、`mod tests` 末尾 | 85 / 0 | 构建逐字文案、执行纯决策、通过 `Output` 写 stderr，并添加三个单测。 |
| `crates/kiana-coding-agent/src/app.rs` | 导入列表、`create_runtime_factory` 的 `settings_manager` 初始化之后 | 11 / 1 | 传入运行时与最终信任状态，按决策输出一次警告。删除的一行是导入列表的旧写法。 |
| `crates/kiana-coding-agent/tests/product_e2e.rs` | 文件末尾，自第 1120 行起 | 151 / 0 | 复用现有临时工作区和本地 mock，追加四个真实二进制测试。 |
| `docs/plans/slices/WP07-S4_result.md` | 本报告 | 203 / 0 | 记录实现、验证和风险。 |

警告函数与调用点的代码如下。

```rust
pub fn format_untrusted_project_warning() -> String {
    format!(
        "Warning: This project is not trusted. Project resources (including {CONFIG_DIR_NAME} \
         settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to \
         trust it for this run, or /trust in interactive mode to save a decision."
    )
}

pub fn should_warn_untrusted_project(
    is_initial_runtime: bool,
    mode: AppMode,
    help: bool,
    list_models: bool,
    has_resources: bool,
    project_trusted: bool,
) -> bool {
    is_initial_runtime
        && mode != AppMode::Interactive
        && !help
        && !list_models
        && has_resources
        && !project_trusted
}

pub fn warn_untrusted_project(output: &Output) {
    output.write_line_stderr(&format_untrusted_project_warning());
}
```

```rust
let settings_manager = services.settings_manager.clone();
if should_warn_untrusted_project(
    is_initial_runtime,
    captures.app_mode,
    captures.parsed.help,
    captures.parsed.list_models.is_some(),
    has_trust_requiring_resources,
    settings_manager.is_project_trusted(),
) {
    warn_untrusted_project(&captures.output);
}
```

新增测试及主要断言如下。

| 测试 | 断言 |
| --- | --- |
| `formats_untrusted_project_warning_verbatim` | 完整字符串逐字相等，且不含 `\n` 或 `\u{1b}`。 |
| `should_warn_untrusted_project_follows_the_decision_table` | 按序检查全部九个决策用例，失败信息带用例序号。 |
| `warn_untrusted_project_writes_one_line_to_stderr` | 捕获的 stderr 等于文案加一个换行，stdout 为空。 |
| `untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode` | 默认 Print 退出成功，警告只出现一次且以换行结束，stdout 无 `Warning:`，请求体无项目标记。 |
| `approve_flag_loads_project_instructions_without_warning` | `--approve` 退出成功，请求体含项目标记，stderr 无警告。 |
| `no_approve_overrides_stored_trust_true` | 读回持久化的 `Some(true)`，两次启动均成功，分别核对显式拒绝和存储信任时的警告及请求标记。 |
| `help_and_list_models_never_print_the_untrusted_warning` | 两个元数据命令均成功，stdout 保留帮助和模型列表内容，stderr 无警告。 |

## 3. 验证输出

构建环境使用空的 `RUSTC_WRAPPER` 和 `CARGO_TARGET_DIR=/data/cargo-target`。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-coding-agent` | 0 | `Finished dev profile`，耗时 3.47s。 |
| `cargo nextest run -p kiana-coding-agent -E 'test(/formats_untrusted_project_warning_verbatim\|should_warn_untrusted_project_follows_the_decision_table\|warn_untrusted_project_writes_one_line_to_stderr/)'` | 0 | `Summary [   0.016s] 3 tests run: 3 passed, 584 skipped`。 |
| `cargo nextest run -p kiana-coding-agent -E 'test(/project_trust/)'` | 0 | `Summary [   0.574s] 15 tests run: 15 passed, 572 skipped`。覆盖该模块的五个既有单测、三个新增单测和七个包命令用例。 |
| `cargo nextest run -p kiana-coding-agent -E 'test(/untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode\|approve_flag_loads_project_instructions_without_warning\|no_approve_overrides_stored_trust_true\|help_and_list_models_never_print_the_untrusted_warning/)'` | 100 | `Summary [   0.016s] 4 tests run: 0 passed, 4 failed, 583 skipped`。 |
| `cargo nextest run -p kiana-coding-agent --test product_e2e` | 100 | `Summary [   0.013s] 10 tests run: 0 passed, 10 failed, 0 skipped`。 |
| `cargo nextest run -p kiana-coding-agent` | 100 | `Summary [  28.895s] 582 tests run: 532 passed, 50 failed, 5 skipped`。 |
| `cargo clippy -p kiana-coding-agent` | 开工 0，改后 0 | 两轮本 crate 均为 2 条警告，含依赖均为 78 条。按警告标题和文件对照，诊断相同。 |
| `cargo fmt --check -p kiana-coding-agent` | 开工 0，首次改后 1，最终 0 | 开工和最终输出为空，均为 0 个文件、0 处格式差异。首次改后仅报告新增决策表的元组折行，已手动修改并复查。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 无输出。补查 `git diff --stat -- ':(glob)**/Cargo.toml'` 退出 0，无输出。 |
| `git diff --stat` | 0 | 共 13 个受跟踪文件，其中开工已有 10 个计划文档。本切片增量仅上表三个 Rust 文件，共新增 247 行、删除 1 行。结果报告为未跟踪文件。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain` | 0 | 开工 48 条，收尾 52 条。新增三个 Rust 文件的修改项及本报告条目，移除项为零，未出现 `*.snap.new`。 |

以下列出全量运行的 50 个失败用例。每组的错误文本和判定适用于该组所有用例。四个新增 E2E 的定向运行和十个 `product_e2e` 用例的单独运行均得到相同的 socket 错误。新 E2E 在 `Workspace::new()` 中失败，尚未启动真实二进制或执行 AC15–AC18 断言。判定为环境限制，待审查方在本机复跑。本轮失败日志均为 `EPERM`，无时序不稳定用例需要复跑。

**`product_e2e`，10 个。** `tests/product_e2e.rs:33` 的 `MockProvider::start()` 报 `bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。判定为沙箱本地 TCP socket 限制。

```text
untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode
approve_flag_loads_project_instructions_without_warning
no_approve_overrides_stored_trust_true
help_and_list_models_never_print_the_untrusted_warning
e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
e2e_b_work_scope_isolates_a_from_b_across_a_b_a
e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
e2e_d_verify_never_accepts_without_evidence_and_records_user_override
e2e_default_permissions_allow_inside_and_deny_escape_paths
e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
```

**`config_cli`、`config_headless`、`package_command_paths`，34 个。** `wiremock-0.6.5/src/mock_server/builder.rs:107` 报 `Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。判定为沙箱本地 TCP socket 限制。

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

**`config_crash`、`config_env_e2e`，5 个。** `tests/config_crash.rs:135` 和 `tests/config_env_e2e.rs:32` 报 `bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }`。判定为沙箱本地 TCP socket 限制。

```text
config_crash::kill_minus_nine_leaves_valid_session
config_env_e2e::project_env_cannot_override_path
config_env_e2e::project_env_does_not_set_provider_key
config_env_e2e::settings_env_reaches_bash_child
config_env_e2e::user_env_sets_provider_key
```

**`cli_smoke`，1 个。** `serve_mode_serves_health_and_events_then_shuts_down_on_sigint` 在 `tests/cli_smoke.rs:507` 报 `daemon exited before listening: ExitStatus(unix_wait_status(256))`，子进程 stderr 为 `Error: failed to start daemon on 127.0.0.1:0: Operation not permitted (os error 1)`。判定为沙箱本地 TCP socket 限制。

## 4. 与任务书的偏差

- 实现无偏差。
- 开工时 HEAD 为 `469c1ec9a4fa1c082bdedd9589c934e6c8008901`，全局 `git diff --stat` 已含 10 个计划文档的工作区改动。文件范围按基线增量核对，现有文档差异保留。
- 本环境的 socket 限制使真实二进制验收和 crate 全量测试未达全绿。按任务书记录实际退出码，保留原有测试夹具和断言。

## 5. 未做/偏离

- S5 覆盖坏信任库、零字节信任库、锁占用、过期锁接管、交互保存失败及 CLI 覆盖负例，对应 AC19–AC22、AC26、AC27。
- S6 补齐七步判定和持久化回归，覆盖 agents-only、项目指令、`trust.json` 字节格式和祖先目录继承，对应 AC10–AC14、AC23。
- S7 处理 app 死分支、自动信任候选抽取和交互 banner 去重，对应 AC24、AC25。
- S8 更新指南，执行 AC09 回归和七个 crate 的全量验收。可在该轮同时复核 JSON/RPC 调用方如何处理 stderr。

## 6. 风险

- 警告以首次创建运行时为边界。会话替换或会话中途改变信任状态时，这个调用点不会再次提示。
- `--help` 和 `--list-models` 目前也会先创建运行时。这两个命令的静默行为取决于工厂收到正确的解析标志，需要随 CLI 解析或调度变更回归验证。
- JSON 和 RPC 的协议数据继续走 stdout，固定文本走 stderr。合并两个流或要求 stderr 为空的调用方会收到额外一行文本。新增真实二进制测试覆盖 Print 和元数据命令，JSON/RPC 模式在纯决策单测中覆盖。
