## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线：
   `kiana-session` 54 处/18 文件（既有 `file_read_cache` 导入等问题；
   `builtin_tools.rs`/`core_init.rs`/`mod.rs` 不在其中，必须零新增）；
   `kiana-core` 3 处（`file_lock.rs`、`lib.rs`，均为既有）；`kiana-tools` 零输出。
   `kiana-permissions` 以你改动前实测为准；本切片新增的 3 个测试文件必须 rustfmt-clean。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
5. 测试不得在 `ENV_LOCK`（或 `search_shell_test_support::ENV_LOCK`）之外修改进程环境
   变量。
6. 不新增落盘 JSON；本次没有新的磁盘/协议序列化格式（details 仍走现有
   `BashToolDetails`）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S4a_result.md`。
10. 新增注释/文档全部中文；错误消息与用户可见工具文案保持英文。
11. 测试必须真实执行 shell（不要 mock `BashOperations` 声称验证 `pwd -P`），唯一例外是
    `persist_cwd_disabled_has_no_footer` 用 `RecordingOps` 记录命令串（仍委托真实执行）。
12. `cargo check --tests` 中的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件
    后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions --tests

# 新增验收（三组）
cargo nextest run -p kiana-tools --test shell_persist_cwd
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-permissions --test cwd_roots

# 回归
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-tools --test bash --test bash_executor --test powershell \
  --test bash_sandbox --test sandbox_outcomes --test execution_policy_gate \
  --test shell_timeout --test shell_login --test shell_snapshot --test output_budget
cargo nextest run -p kiana-core --lib
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools

# 格式（只校验）
cargo fmt --check -p kiana-core > /tmp/WP05-S4a-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S4a-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4a-fmt-session.txt 2>&1; echo $?
cargo fmt --check -p kiana-permissions > /tmp/WP05-S4a-fmt-permissions.txt 2>&1; echo $?

# clippy
cargo clippy -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions \
  --all-targets > /tmp/WP05-S4a-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机 bubblewrap 在 `--unshare-net` 时可能拒绝创建 `NETLINK_ROUTE`
socket，导致沙箱相关用例失败；若失败，先确认改动前基线也复现（同一命令在本切片改动前
的二进制上失败），并在报告中注明，不得修改用例绕过。

## 完成定义

- [ ] `crates/kiana-tools/tests/shell_persist_cwd.rs` 12 个用例全部通过，名称逐字为：
      `cwd_captured_and_reused_as_spawn_cwd`、`failed_command_still_captures_cwd`、
      `stdin_transport_captures_cwd`、`relative_paths_follow_persisted_cwd`、
      `outside_cwd_resets_with_message`、`inside_cwd_does_not_reset`、
      `deleted_cwd_resets_without_error`、`persist_cwd_disabled_has_no_footer`、
      `exit_code_preserved_with_capture`、`stdout_stderr_order_preserved`、
      `capture_failure_is_nonfatal`、`output_cap_does_not_change_exit_code`。
- [ ] `crates/kiana-session/tests/shell_cwd_state.rs` 的 `session_cwd_follows_shell` 通过。
- [ ] `crates/kiana-permissions/tests/cwd_roots.rs` 的 `cwd_does_not_widen_roots` 通过。
- [ ] `BashToolOptions` 三处（结构/Default/Debug）与 `ShellExecute`、定义字面量、
      `powershell.rs` 完整字面量均已同步，工作区可编译。
- [ ] 回归命令全部通过（既有沙箱环境失败需给出改动前基线同因复现证据）。
- [ ] `Cargo.lock`、各 `Cargo.toml` 零差异；`cargo fmt --check` 与基线一致；
      clippy `--all-targets` 退出码 0 或只有既存警告（逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S4a_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 三组新增验收的原始命令与结果（用例名逐条列出）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；至少覆盖：`pwd` 收尾用 `command pwd -P`、
         失败退出码不做采集后越界判定、`session_cwd()` 无 state 回落不可达、
         `stdout_stderr_order_preserved` 若改用 `exec 2>&1` 的原因）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
