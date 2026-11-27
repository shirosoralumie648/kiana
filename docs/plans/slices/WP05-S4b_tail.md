## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   `kiana-extensions` 1 处（`src/index.rs`，既有）；`kiana-session` 54 处/18 文件
   （既有）；**本切片触点文件 `crates/kiana-extensions/src/runner/mod.rs`、
   `crates/kiana-session/src/agent_session/{builtin_tools,session_init,tool_policy}.rs`、
   `crates/kiana-session/tests/shell_cwd_state.rs` 不在基线内，必须零新增**。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
5. 测试不得在 `ENV_LOCK`（或 `search_shell_test_support::ENV_LOCK`）之外修改进程环境
   变量。
6. 不新增落盘 JSON；本次没有新的磁盘/协议序列化格式（`ShellCwdState` 只在内存）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S4b_result.md`。
10. 新增注释/文档全部中文；错误消息与用户可见工具文案保持英文。
11. 测试必须真实执行 shell（不要 mock `BashOperations`）；两个新用例通过
    `session.state().tools` 拿到包装后的内建工具直调，与既有
    `session_cwd_follows_shell` 同一风格。
12. `cargo check --tests` 中的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件
    后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-extensions -p kiana-session --tests

# 新增验收
cargo nextest run -p kiana-session --test shell_cwd_state

# 回归
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --lib permission
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools --test agent_session_tool_orchestration \
  --test base_tools_override_authz --test cross_crate_wiring --test subagent_nested_authz
cargo nextest run -p kiana-extensions --lib

# 格式（只校验）
cargo fmt --check -p kiana-extensions > /tmp/WP05-S4b-fmt-extensions.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4b-fmt-session.txt 2>&1; echo $?
# 统计与基线对比（extensions 应仍为 1 处且只有 src/index.rs；session 应仍为 54 处/18 文件）
grep -c '^Diff in ' /tmp/WP05-S4b-fmt-extensions.txt
sed -E 's/^Diff in (.+):[0-9]+:$/\1/' /tmp/WP05-S4b-fmt-session.txt | sort -u

# clippy
cargo clippy -p kiana-extensions -p kiana-session --all-targets \
  > /tmp/WP05-S4b-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机偶尔出现网络/沙箱环境导致的无关失败；若出现，先确认与改动无关并在
报告中注明，不得修改用例绕过。

## 完成定义

- [ ] `crates/kiana-session/tests/shell_cwd_state.rs` 三个用例全部通过，名称逐字为：
      `session_cwd_follows_shell`（既有，不得改动其断言）、
      `builtin_tools_follow_shell_cwd`、`builtin_tools_fall_back_when_shell_cwd_is_outside`。
- [ ] `RunnerCore::cwd()` 优先级为 scoped → 绑定 → 构造期 cwd；getter 不写
      `ShellCwdState`；越界/失效回落 `current_or_initial(&roots)`。
- [ ] `ExtensionRunner::set_shell_cwd` / `clear_shell_cwd` 存在且只写
      `RunnerCore.shell_cwd`；`RunnerCore::new` 签名未变。
- [ ] `Core::refresh_runner_shell_cwd()` 在 `refresh_execution_policy_and_tools()` 与
      `build_runtime` 存表后各调用一次，且先克隆 runner 出锁再取
      `bash_cwd_roots()`。
- [ ] `tool_permission_request` 的全部内建工具与 `record_tool_effects` 使用
      `bash_cwd_for_spawn()`（scoped 覆盖优先）；`tool_permission_refusal` 的启动目录
      合并条件已放宽为 `request.builtin && request.cwd != startup`；
      `checkpoint_before_mutating_tool` 保持 `self.cwd`。
- [ ] 回归命令全部通过；`kiana-extensions --lib` 通过。
- [ ] `Cargo.lock`、各 `Cargo.toml` 零差异；`cargo fmt --check` 与基线一致（触点文件
      零新增）；clippy `--all-targets` 退出码 0 或只有既存警告（逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S4b_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（三个用例逐条列出）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；**至少覆盖任务书「与 plan 的已知偏差」5 条**：
         `ShellCwdBinding` 多带 roots、`set_shell_cwd` 增加 roots 与
         `clear_shell_cwd`、统一 `refresh_runner_shell_cwd`、全内建工具权限对齐与
         扩展直调条件放宽、`record_tool_effects` 动态化 + checkpoint 保持启动目录；
         以及若第 7 步断言按允许范围调整，说明调整点）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
