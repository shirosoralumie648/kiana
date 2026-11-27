# WP03-S4b 验收报告

`config schema` 和 `packages` 已实现。新增用例、帮助 golden 和两个 TUI 入口的冒烟测试均通过。两组完整测试共有 33 项因沙箱拒绝本地监听而失败。变更留在工作区，未提交。[WP03-S4b_result.md](/home/ctyun/code/kiana/docs/plans/WP03-S4b_result.md)

## 1. 变更文件

- 接入 schema 命令、参数解析和原子导出。[settings_command.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/src/cli/settings_command.rs)
- 加入资源配置路由、弃用提示和共用帮助渲染。[package_manager_cli.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/src/package_manager_cli.rs)
- 更新启动流程和资源配置入口注释。[app.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/src/app.rs)
- 同步顶层帮助中的 `packages` 和 `config` 条目。[args.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/src/cli/args.rs)
- 覆盖 schema 内容、输出字节、用法错误和文件导出。[config_settings_cli.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/config_settings_cli.rs)
- 逐字校验 `packages --help` 和空 stderr。[package_command_paths.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/package_command_paths.rs)
- 对两个二进制入口执行相同的退出码、TUI 帧和终端恢复断言，分别精确校验 stderr。[cli_smoke.rs](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/cli_smoke.rs)
- 从旧命令帮助复制并替换用法行的命令名。[packages.txt](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/golden/package_help/packages.txt)
- 复制已发布的设置 schema 作为导出基准。[config_schema.json](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/golden/config_schema.json)
- 同步普通顶层帮助的 Commands 段。[help.txt](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/golden/help.txt)
- 同步带扩展的顶层帮助的 Commands 段。[help_with_extensions.txt](/home/ctyun/code/kiana/crates/kiana-coding-agent/tests/golden/help_with_extensions.txt)

## 2. 实现要点

- `config schema` 在启动设置与信任记录加载前处理。默认对 `generate_settings_schema()` 的结果执行 `sort_js_keys` 和 `kiana_json::stringify`，输出一行并追加一个换行。`--pretty` 直接调用 `settings_schema_json()`，输出两空格缩进和一个末尾换行。`--json` 保持成功输出的字节一致。
- `--out` 在目标同目录以带进程 ID 的文件名和 `create_new(true)` 独占创建临时文件，依次写入、同步、关闭并重命名。写入、同步或重命名失败时清理临时文件，以中文报告 `io` 错误并退出 1。成功导出时 stdout 为空。重复或缺值的 `--out` 以及位置参数退出 2。

| `classify_config_invocation` 输入 | 分类 |
| --- | --- |
| 空参数或首参数为其他命令 | `NotHandled` |
| `config` 或 `packages` 后任意位置有 `-h` 或 `--help` | `Help`，`deprecated` 分别为 `true` 和 `false` |
| 其余 `config` 或 `packages` 调用 | `Packages`，`deprecated` 分别为 `true` 和 `false`。`-l` 或 `--local` 设置本地范围，信任值以后出现的开关为准，其余参数交由 handler 校验 |

- 旧入口在参数校验通过后、创建命令的设置管理器及打开 TUI 前，向 stderr 写入无颜色的 `"kiana config" is deprecated; use "kiana packages"`。帮助优先返回且 stderr 为空。两个帮助共用正文，由调用名选择用法行。未知开关退出 1，位置参数退出 2，两种错误都显示对应入口的用法。

## 3. 测试与 golden

- `schema_json_is_deterministic_and_complete` 验证默认和重复 `--json` 的字节一致性、元数据键集合、权限与传输枚举、格式化 golden、重复导出和失败清理。测试同时放置损坏的设置文件与目录形式的信任记录路径，验证命令能独立运行。`usage_errors_exit_two` 增补 schema 参数错误和单行帮助断言。
- `legacy_config_routes_to_packages_with_deprecation` 覆盖两个调用名、信任开关覆盖、帮助优先与命令未命中。`usage_strings_are_verbatim` 锁定两个用法。`help_text_matches_typescript_goldens` 和 `shows_packages_help_verbatim` 校验帮助字节。原 `config.txt` 逐字保留，新增 `packages.txt` 只替换用法行，两份文件均保留末尾两个换行。原 `shows_config_subcommand_help_verbatim` 通过。
- `config_with_closed_stdin_exits_zero_with_tui_on_stdout` 验证两个入口遇到 EOF 后均退出 0，在 stdout 渲染并恢复终端，且只有旧入口输出精确的弃用行。两份顶层帮助 golden 只更新指定的 Commands 行。
- `config_schema.json` 是发布文件的 29,436 字节副本，与 `settings_schema_json()` 和 `config schema --pretty` 逐字节相等。[发布 schema](/home/ctyun/code/kiana/schemas/settings.schema.json)

## 4. 自检结果

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `RUSTC_WRAPPER= cargo check -p kiana-coding-agent --all-targets` | 0 | `Finished dev profile` |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test config_settings_cli` | 0 | 16 通过，0 跳过 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test package_command_paths` | 100 | 26 通过，18 失败，1 项既有忽略。两份子命令帮助通过 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test args --test cli_smoke --test config_cli` | 100 | 142 通过，15 失败。顶层帮助 golden 和两入口 EOF 冒烟用例通过 |
| `RUSTC_WRAPPER= cargo clippy -p kiana-coding-agent --all-targets` | 0 | 本切片无新增告警。目标 crate 的两条告警来自既有 `doctor.rs` 同类型转换 |
| `RUSTC_WRAPPER= cargo fmt --check -p kiana-coding-agent` | 0 | 无输出 |
| `git diff --stat -- Cargo.lock` | 0 | 空 |
| `find crates -name '*.snap.new'` | 0 | 空 |
| `git status --porcelain` | 0 | 11 个源码、测试与 golden 路径，另有报告和工作区已有或外部产生的变更，见末行 |

补充运行的三项资源配置库内单测全过，退出 0。`git diff --check` 退出 0。同一目标的并发 schema 导出只观察到完整文件，目录内无临时文件。两个调用名的未知开关与位置参数错误也通过二进制实测。

**沙箱拒绝本地监听**。以下用例均因本地端口绑定报 `Operation not permitted` 而失败。

`package_command_paths`（18 项）

```text
accepts_a_managed_install_marker_with_a_utf8_bom
allows_explicit_self_update_checks_when_automatic_checks_are_disabled
fails_self_update_when_renamed_npm_package_installation_fails
installs_the_active_package_name_from_the_update_check_during_self_update
keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
keeps_the_managed_release_active_when_its_update_fails
prints_a_pnpm_metadata_hint_when_self_update_fails
rejects_a_concurrent_managed_update
rejects_forced_managed_reinstalls
removes_older_managed_releases_after_an_update
reports_invalid_managed_install_markers
reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
reports_self_update_check_failures
reports_self_update_unavailable_with_the_executable_location
reports_stale_lock_removal_failures_with_the_rmdir_syscall
retries_a_transient_self_update_version_check
updates_installer_managed_kiana_through_a_staged_immutable_release
uses_the_current_package_name_when_the_update_check_omits_package_name
```

`config_cli`（14 项）

```text
extends_cycle_exits_one
inline_settings_set_model
later_settings_wins
legacy_session_still_resumes
no_config_ignores_user_settings
no_config_skips_bootstrap_proxy
no_config_still_applies_cli
profile_sets_model
removing_flags_restores_baseline_fingerprint
settings_file_sets_model
source_order_is_argv_order
stdin_settings_set_model
unknown_env_profile
unknown_profile_exits_one
```

`cli_smoke`（1 项）

```text
serve_mode_serves_health_and_events_then_shuts_down_on_sigint
```

## 5. Cargo.lock

`git diff --stat -- Cargo.lock` 输出为空。根目录及各 crate 的 `Cargo.toml` 也无差异。

## 6. 偏离与风险

- 根 `additionalProperties` 继续采用 WP01-S8 发布口径的 `true`，覆盖 AC27 的 `false` 口径。
- `permissions.mode` 和 `defaultMode` 使用发布 schema 的 canonical 五值 `enum`，未添加 `x-kiana-allowed`。`transport` 保留四值 `enum`。
- `$schema` 采用发布版本 draft 2020-12。AC27 的 draft-07 子集属于旧版口径。
- 顶层键数以当前元数据表的 80 为准，AC27 的「59+14」为旧口径。schema 验收用例落在现有 `config_settings_cli.rs`。
- 允许列表外调整了 `cli_smoke.rs`。旧用例对裸 `config` 的空 stderr 断言与本切片的弃用提示冲突。原退出码、TUI 帧和终端恢复断言现同时验证两个入口，stderr 分别做精确比较。
- 本次覆盖了 TUI 启动与 EOF 恢复。交互按键、跨平台文件系统故障，以及这 33 项 TCP 用例的沙箱外复跑未验证。
- 报告写入本次任务已预置的 `WP03-S4b_result.md`。末行中的 `.gitignore` 和其余任务材料来自既有或外部工作区变更。

`git status --porcelain` 实际输出（`|` 分隔各行） ` M .gitignore |  M crates/kiana-coding-agent/src/app.rs |  M crates/kiana-coding-agent/src/cli/args.rs |  M crates/kiana-coding-agent/src/cli/settings_command.rs |  M crates/kiana-coding-agent/src/package_manager_cli.rs |  M crates/kiana-coding-agent/tests/cli_smoke.rs |  M crates/kiana-coding-agent/tests/config_settings_cli.rs |  M crates/kiana-coding-agent/tests/golden/help.txt |  M crates/kiana-coding-agent/tests/golden/help_with_extensions.txt |  M crates/kiana-coding-agent/tests/package_command_paths.rs | ?? "Kiana_Work_\345\257\271\350\257\235\350\256\260\345\275\225.md" | ?? "Kiana_Work_\350\256\276\350\256\241\346\203\263\346\263\225\346\200\273\350\247\210.md" | ?? crates/kiana-coding-agent/tests/golden/config_schema.json | ?? crates/kiana-coding-agent/tests/golden/package_help/packages.txt | ?? docs/plans/WP03-S4b_base.txt | ?? docs/plans/WP03-S4b_head.md | ?? docs/plans/WP03-S4b_result.md | ?? docs/plans/WP03-S4b_tail.md | ?? docs/plans/WP03-S4b_task.md`