## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   `kiana-tools` 0 处（新文件必须 rustfmt-clean）；`kiana-core` 3 处既有差异
   （`src/file_lock.rs:52`、`src/file_lock.rs:108`、`src/lib.rs:123`），
   **`src/output_budget.rs` 必须零新增**；`kiana-session` 54 处/18 文件既有差异，
   **`src/agent_session/tool_registry.rs` 不在基线内，必须零新增；新建测试文件必须
   rustfmt-clean**。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
5. 测试不得在 `ENV_LOCK`（或 `search_shell_test_support::ENV_LOCK`）之外修改进程环境
   变量。
6. 本切片没有新的磁盘/协议序列化格式；不新增落盘 JSON。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S5_result.md`。
10. 新增注释/文档全部中文；错误消息与用户可见工具文案保持英文。
11. 测试必须真实执行 shell（不要 mock `BashOperations`）；T3、T4 用真实 `seq` 命令。
12. `cargo check --tests` 中的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件
    后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-core -p kiana-tools -p kiana-session --tests

# 新增验收
cargo nextest run -p kiana-core --lib output_budget
cargo nextest run -p kiana-tools --test output_budget
cargo nextest run -p kiana-tools --test shell_max_output_chars
cargo nextest run -p kiana-session --test shell_max_output_chars

# 回归
cargo nextest run -p kiana-tools --test shell_persist_cwd
cargo nextest run -p kiana-tools --test bash
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-session --lib builtin_tools

# 格式（只校验）
cargo fmt --check -p kiana-core > /tmp/WP05-S5-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S5-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S5-fmt-session.txt 2>&1; echo $?
# 统计与基线对比（core 应仍为 3 处且不含 output_budget.rs；tools 应仍为 0 处；
# session 应仍为 54 处/18 文件且不含 tool_registry.rs）
grep '^Diff in ' /tmp/WP05-S5-fmt-core.txt
grep -c '^Diff in ' /tmp/WP05-S5-fmt-tools.txt
sed -E 's/^Diff in (.*):[0-9]+:?$/\1/' /tmp/WP05-S5-fmt-session.txt | sort -u

# clippy
cargo clippy -p kiana-core -p kiana-tools -p kiana-session --all-targets \
  > /tmp/WP05-S5-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机偶尔出现网络/沙箱环境导致的无关失败；若出现，先确认与改动无关并在
报告中注明，不得修改用例绕过。

## 完成定义

- [ ] `apply_output_budget_with_policy` 存在且签名与任务书一致；`apply_output_budget`
      改为一行委托，行为不变；`for_tool` 与所有常量零改动。
- [ ] `OutputBudgetOptions` / `BudgetedExecute` 均有 `shell_max_output_chars: Option<usize>`；
      覆盖只命中 `bash` / `powershell` / `shell`；`Debug` 包含新字段。
- [ ] `tool_registry.rs` 从 `settings_manager.get_shell_settings().max_output_chars`
      注入（`try_into().ok()`），未新增 refresh 调用点。
- [ ] `output_budget.rs` 两个新用例通过；`kiana-tools/tests/output_budget.rs` 既有 3 个
      用例 + 新增 2 个全部通过；`shell_max_output_chars.rs`（tools）3 个通过；
      `shell_max_output_chars.rs`（session）1 个通过。
- [ ] 回归命令全部通过（`shell_persist_cwd`、`bash`、`shell_cwd_state`、
      `kiana-session --lib builtin_tools`）。
- [ ] `Cargo.lock` 零差异；`cargo fmt --check` 与基线一致（触点文件与新文件零新增）；
      clippy `--all-targets` 退出码 0 或只有既存警告（逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S5_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；**至少覆盖任务书「与 plan 的已知偏差」3 条**：
         session 接线测试、AC13 行数放宽到 2000 + 2 的解释、
         `shell_persist_cwd.rs:369` 构造点同步）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
