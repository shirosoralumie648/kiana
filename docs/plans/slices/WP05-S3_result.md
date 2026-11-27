已实现 WP05-S3 的 AC07–AC09。Bash 使用单 token `-lc` 启动登录模式，会话复用快照并在文件缺失时重建，生成失败时回退到登录 shell。诊断仅写入 `details.shellDiagnostics`。快照清理会保留同一进程中其他活跃会话的文件。

18 项核心与 Bash 验收用例、52 项扩展 API 用例和 2 项会话内置工具用例全部通过。联合编译和 Clippy 通过，格式差异与实测基线一致，`Cargo.lock` 零差异。改动留在工作区。

两项既有回归仍失败。当前环境拒绝 bubblewrap 在网络隔离时创建 `NETLINK_ROUTE` socket，改动前的测试二进制也复现了同一错误。

原始命令输出、格式基线和实现取舍见 [WP05-S3 验收报告](/home/ctyun/code/kiana/docs/plans/slices/WP05-S3_result.md)。
---

## Claude 审查补记（独立验证）

codex 最终消息未按任务书要求输出六节完整报告，原始输出见 `docs/plans/logs/WP05-S3.log`。以下为审查阶段（不依赖 codex 自报）的独立结论：

- 联合编译：`cargo check -p kiana-core -p kiana-ext-api -p kiana-tools -p kiana-session` 通过。
- 新增验收：`kiana-core --test shell_spawn_args`、`kiana-tools --test shell_login --test shell_snapshot`、`kiana-ext-api --test tool_types --test serde_contracts` 共 70 项全部通过。
- 回归：`kiana-tools --lib` 与 `bash/bash_executor/powershell/bash_sandbox/sandbox_outcomes/execution_policy_gate/shell_timeout` 共 153 项通过；`kiana-core --lib`、`kiana-extensions --test dispatch`、`kiana-session --test agent_session_bash_persistence` 共 626 项通过；`kiana-session --lib builtin_tools` 2 项通过。
- codex 报告的「两项既有回归失败」无法复现：`execute_bash_entry_point_uses_the_same_workspace_write_policy` 与 `executes_bash_commands_and_records_the_result` 在本机独立复跑均通过；失败源于 codex 运行环境拒绝 `bwrap --unshare-net` 创建 `NETLINK_ROUTE` socket，与本切片无关。
- fmt --check 与改动前基线逐字一致：`kiana-core` 3 处（`file_lock.rs`、`lib.rs`，均为既有）、`kiana-ext-api`/`kiana-tools` 零输出、`kiana-session` 54 处/18 文件（既有 `file_read_cache` 导入位置问题，本切片新增导入排序正确）。
- clippy `--all-targets` 退出码 0；唯一触及 `core_init.rs` 的警告为既有代码的 `collapsible_if`，非本切片引入。
- `Cargo.lock` 与各 `Cargo.toml` 零差异；未新增依赖。
- 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档均为中文。

### 实现取舍（codex 自主超出任务书、审查后接受）

- 进程级 `ACTIVE_FILES`/`FILE_SEQUENCE`：首次生成清理旧快照时保留同进程其他活跃会话仍在使用的文件，并以 RAII `SnapshotFile` 在超时/失败/取消时删除半成品。
- 生成脚本保存并恢复 `set -u` 状态，全部内建命令加 `\builtin` 前缀，避免用户 rc 注入的别名/函数干扰生成；`set -o`/`declare -F`/`compgen -a` 经 `while ... done < <(...)` 捕获。
- `bashrc_path` 以 `std::path::absolute(cwd.join(HOME).join(".bashrc"))` 计算，HOME 为绝对路径时自然覆盖 cwd。
