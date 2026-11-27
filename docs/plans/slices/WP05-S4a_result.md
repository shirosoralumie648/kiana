# WP05-S4a 验收报告

## 一、改动文件与行为

`crates/kiana-session/src/agent_session/tool_policy.rs` 和 `crates/kiana-session/src/agent_session/bash_api.rs` 需要同步调整。相对路径原来按会话启动目录做权限检查。内建 Bash 和 SDK 入口开始使用持久 cwd 后，原检查会把相对路径解析到另一个目录。两处接线使 Bash 请求按有效的执行目录检查，权限根仍来自原会话配置。SDK 调用在权限检查和启动时共用同一份 cwd 快照，继续由内建 Bash 工具负责采集 cwd。

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-core/src/shell.rs` | 增加 `ShellCwdState`，原样保留初始路径，以 `Mutex<PathBuf>` 存储当前路径。使用物理路径与组件边界校验根目录。提供原子检查与读取、检查与写回，以及供权限层使用的只读快照。 |
| `crates/kiana-tools/src/bash.rs` | 将持久 cwd 选项传给 `ShellExecute`，校验启动 cwd，在 spawn hook 完成后追加采集脚本，复用诊断和截断输出。正常退出时按退出状态写回，重置消息追加到工具文本末尾。 |
| `crates/kiana-tools/src/powershell.rs` | 补齐共享的 Bash 选项字面量，PowerShell 仍使用静态 cwd。 |
| `crates/kiana-session/src/agent_session/mod.rs` | `Core` 持有会话级 `Arc<ShellCwdState>`。 |
| `crates/kiana-session/src/agent_session/core_init.rs` | 以会话配置的初始目录建立状态，`Core::session_cwd()` 读取当前值。 |
| `crates/kiana-session/src/agent_session/accessors.rs` | 公开 `AgentSession::session_cwd()`。 |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 在 `shell.persistCwd` 开启时将同一份状态注入 Bash 工具，接入子代理作用域判断，按会话根、附加可写根、权限策略根组装允许目录。 |
| `crates/kiana-session/src/agent_session/tool_policy.rs` | 内建 Bash 权限请求按有效 cwd 解析，在权限根与规则保持原值的前提下检查相对路径。 |
| `crates/kiana-session/src/agent_session/bash_api.rs` | SDK Bash 的权限检查与启动共用本次 cwd 快照。 |
| `crates/kiana-tools/tests/shell_persist_cwd.rs` | 12 个真实 shell 用例覆盖连续调用、失败退出、stdin、相对路径、目录回落、关闭选项、输出及诊断。 |
| `crates/kiana-session/tests/shell_cwd_state.rs` | 验证公开接口、会话 Bash cwd、同路径子代理隔离及权限判断。 |
| `crates/kiana-permissions/tests/cwd_roots.rs` | 验证区外 cwd 的相对写请求无法获得放行，权限根保持原值。 |
| `docs/plans/slices/WP05-S4a_result.md` | 记录实现范围、决策和验收。 |

## 二、新增验收

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo nextest run -p kiana-tools --test shell_persist_cwd
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-permissions --test cwd_roots
```

`kiana-tools::shell_persist_cwd` 退出码 0，12 项通过。

- `cwd_captured_and_reused_as_spawn_cwd` 通过。
- `failed_command_still_captures_cwd` 通过。
- `stdin_transport_captures_cwd` 通过。
- `relative_paths_follow_persisted_cwd` 通过。
- `outside_cwd_resets_with_message` 通过。
- `inside_cwd_does_not_reset` 通过。
- `deleted_cwd_resets_without_error` 通过。
- `persist_cwd_disabled_has_no_footer` 通过。
- `exit_code_preserved_with_capture` 通过。
- `stdout_stderr_order_preserved` 通过。
- `capture_failure_is_nonfatal` 通过。
- `output_cap_does_not_change_exit_code` 通过。

`kiana-session::shell_cwd_state` 退出码 0，1 项通过。

- `session_cwd_follows_shell` 通过，包含同路径子代理和相对路径拒绝规则的断言。

`kiana-permissions::cwd_roots` 退出码 0，1 项通过。

- `cwd_does_not_widen_roots` 通过。

## 三、编译、回归与自检

```bash
cargo check -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions --tests
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-tools --test bash --test bash_executor --test powershell \
  --test bash_sandbox --test sandbox_outcomes --test execution_policy_gate \
  --test shell_timeout --test shell_login --test shell_snapshot --test output_budget
cargo nextest run -p kiana-core --lib
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools
cargo nextest run -p kiana-session --test permissions_integration
```

| 检查 | 结果 |
| --- | --- |
| 联合 `cargo check --tests` | 退出码 0。 |
| `kiana-tools --lib` | 72 项通过，退出码 0。 |
| `kiana-tools` 10 组集成回归 | 96 项运行，95 项通过，1 项环境失败，退出码 100。 |
| `kiana-core --lib` | 104 项通过，退出码 0。 |
| `kiana-session --lib builtin_tools` | 2 项通过，过滤掉 365 项，退出码 0。 |
| `kiana-session` 两组集成回归 | 22 项运行，21 项通过，1 项环境失败，退出码 100。 |
| `kiana-session --test permissions_integration` | 26 项通过，退出码 0。此组额外验证权限接线。 |

本机 bubblewrap 的两项环境失败均已在写入源码前复现。基线回归使用上面相同的两组集成命令并追加 `--no-fail-fast`。工具组基线为 95 通过、1 失败。会话组基线为 21 通过、1 失败。工具组改动后追加 `--no-fail-fast` 再运行一次，结果一致。

| 用例 | 改动前后共同表现 |
| --- | --- |
| `execution_policy_gate::execute_bash_entry_point_uses_the_same_workspace_write_policy` | `execution_policy_gate.rs:494` 的 `workspace write should succeed` 断言失败。 |
| `agent_session_bash_persistence::executes_bash_commands_and_records_the_result` | `agent_session_bash_persistence.rs:250` 的 `result.output.contains("hello")` 断言失败。 |

诊断复跑通过 `PATH` 上的薄包装调用 `/usr/bin/bwrap`，只记录 `--unshare-net` 的出现及该进程的 stderr。改动前和改动后两个用例各自以退出码 101 结束，bubblewrap 均输出同一条错误。回归测试源码保留原样。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

```bash
# 改动前二进制
PATH=/tmp/WP05-S4a-bwrap-baseline:$PATH /data/cargo-target/debug/deps/execution_policy_gate-03e5b05f4eeb07ea --exact execute_bash_entry_point_uses_the_same_workspace_write_policy
PATH=/tmp/WP05-S4a-bwrap-baseline:$PATH /data/cargo-target/debug/deps/agent_session_bash_persistence-e4fb60768ac71bba --exact executes_bash_commands_and_records_the_result
# 改动后重新构建的二进制
PATH=/tmp/WP05-S4a-bwrap-after-tools:$PATH /data/cargo-target/debug/deps/execution_policy_gate-d3b01869d710eef6 --exact execute_bash_entry_point_uses_the_same_workspace_write_policy
PATH=/tmp/WP05-S4a-bwrap-after-session:$PATH /data/cargo-target/debug/deps/agent_session_bash_persistence-e4fb60768ac71bba --exact executes_bash_commands_and_records_the_result
```

基线的两条 stderr 分别在 [工具组](/tmp/WP05-S4a-bwrap-baseline/stderr.11) 和 [会话组](/tmp/WP05-S4a-bwrap-baseline/stderr.20)。改动后见 [工具组](/tmp/WP05-S4a-bwrap-after-tools/stderr.12) 和 [会话组](/tmp/WP05-S4a-bwrap-after-session/stderr.12)。

格式命令原样运行，另用 `rustfmt --check --edition 2024` 校验三个新增测试文件，退出码 0。

```bash
cargo fmt --check -p kiana-core > /tmp/WP05-S4a-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S4a-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4a-fmt-session.txt 2>&1; echo $?
cargo fmt --check -p kiana-permissions > /tmp/WP05-S4a-fmt-permissions.txt 2>&1; echo $?
cargo clippy -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions \
  --all-targets > /tmp/WP05-S4a-clippy.txt 2>&1; echo $?
git diff --check
git diff -- Cargo.lock ':(glob)**/Cargo.toml'
```

| crate | 改动前退出码／差异数 | 改动后退出码／差异数 |
| --- | --- | --- |
| `kiana-core` | 1／3 | 1／3 |
| `kiana-tools` | 0／0 | 0／0 |
| `kiana-session` | 1／54 | 1／54 |
| `kiana-permissions` | 0／0 | 0／0 |

忽略 diff 中因新增代码产生的行号平移，四个 crate 的格式增删行与基线一致。实测基线中 `core_init.rs` 和 `mod.rs` 各有两处既有差异，`builtin_tools.rs` 无差异。`git diff --check` 通过，`Cargo.lock` 和全部 `Cargo.toml` 的 diff 为空。

## 四、与任务书的实现差异

1. `command pwd -P` 绕开 `pwd` 别名和函数。先把 stderr 指向 `/dev/null`，再打开输出文件，避免重定向失败时向工具结果写入临时路径。用 `0700` 私有目录预留 Unix 采集路径，文件 `cwd` 仍由普通 `>` 写入，文件和目录都由 RAII 清理。
2. 用户命令非零退出且采集到路径时，仍记录 cwd。采集后立即校验只用于零退出码，非零退出的越界或失效路径在下一次内建 Bash 启动时重置。并发调用在同一把锁内完成启动 cwd 的校验和快照读取。
3. `Core` 构造时总会初始化 state，因此 `session_cwd()` 直接读取 state。初始值使用 `AgentSessionConfig.cwd` 原文。在 SDK 同时显式传入一个不同目录的 `SessionManager` 时，该 getter 依然以配置为准。
4. `stdout_stderr_order_preserved` 保留 `echo out; echo err >&2; exit 7` 原命令，验收与三次单独复跑均通过。断言 stdout、stderr、退出码 7 及临时路径隔离。
5. 共享工作区的子代理可以把父会话启动目录作为覆盖 cwd。`BashToolOptions` 增加可选的 `shell_cwd_is_scoped` 函数指针，由会话读取现有的作用域标记。即使路径相同，作用域内的 Bash 也使用覆盖 cwd 并跳过采集。普通调用仍使用 D3 的路径判断。
6. `tool_policy.rs` 和 `bash_api.rs` 的额外改动理由见第一节。扩展直调权限回调共用于注册工具和独立构造工具，回调保留启动目录解析出的读写路径，也检查注册工具的有效 cwd。内建工具仍在启动前校验 cwd，SDK 在检查前取得只读快照。
7. 重置提示放在退出状态行之后，保证 `Shell cwd was reset to <path>` 是内建 Bash 工具的最后一行。采集诊断仍仅写入既有的 `details.shellDiagnostics`。

## 五、范围与已知限制

- `RunnerCore` 与 `read`、`ls` 等跨工具 cwd 跟随属 S4b。状态栏、S5 输出上限配置、后台并发与保留期、PowerShell 持久 cwd 均在本切片之外。
- Bash 中显式 `exit N`、用户脚本提前结束及 rc 的 `set -e` 都可能跳过收尾。采集文件缺失或为空时沿用当前 cwd。超时、取消、执行错误、无退出码和可识别的直接信号终止均跳过采集读回。
- stdin 传输使用任务指定的尾部文本。若命令把脚本自身的 stdin 当数据读到 EOF，可能消费追加的收尾，导致 cwd 无法采集。`cat` 这类回显输入的命令还可能把收尾及采集路径写到输出。验收覆盖普通 stdin 命令。
- 沙箱映射的 `/tmp` 可能遮住宿主采集目录。宿主准备采集目录失败时生成一次 `shell cwd capture unavailable` 诊断。若宿主准备成功、沙箱内采集文件不可见，则按 D5 静默处理缺失文件，cwd 沿用原值。该情形与显式 `exit` 都表现为同一个缺失文件，无法满足 D9 对沙箱逐次诊断的描述。沙箱与采集目录组合留给 WP08／WP20。
- SDK Bash 使用已校验的会话 cwd 执行，cwd 采集和重置提示由内建 Bash 工具负责。Windows Git Bash 和真实旧版 WSL 的路径表示未在本机验证，stdin 传输验收使用本机 Bash。
- 内建 Bash 的权限预检和实际执行分别取得当前目录快照。若另一个调用恰在两者之间更新 cwd，两次快照可能不同。每次启动仍独立校验工作区根。本切片验证顺序调用，后台并发留待后续切片。

## 六、工作区

所有切片改动留在工作区，HEAD 为 `4b477b9`。已有和运行期间出现的其他未跟踪文件按原样保留。

---

## Claude 审查补记（独立验证）

codex 的最终消息经 `codex exec -o` 覆盖了报告文件（本会话已知问题）；上面六节正文由
`docs/plans/logs/WP05-S4a.log` 中最后一次 148 行报告原文恢复。以下为审查阶段（不依赖
codex 自报）的独立结论：

- 联合编译：`cargo check -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions --tests` 退出码 0。
- 新增验收：三组 14 项全部通过（`shell_persist_cwd` 12、`shell_cwd_state` 1、`cwd_roots` 1），用例名与任务书逐字一致。
- 回归：`kiana-tools --lib` 72 项、10 组集成 96 项（含 `execution_policy_gate`）、`kiana-core --lib` 104 项、`kiana-session --lib builtin_tools` 2 项、`agent_session_bash_persistence`/`agent_session_dynamic_tools`/`permissions_integration`/`skill_paths_plan_wiring` 共 51 项，全部通过。
- codex 自报的两项 bubblewrap 环境失败在本机独立复跑均通过；其失败源于 codex 运行环境拒绝 `bwrap --unshare-net` 创建 `NETLINK_ROUTE` socket，与本切片无关。
- fmt --check 与基线逐字一致：`kiana-core` 3 处（3 文件）、`kiana-session` 54 处（18 文件，其中 `core_init.rs`/`mod.rs` 各 2 处经 `git show HEAD` 原文校验为既有）、`kiana-tools`/`kiana-permissions` 零输出；三个新增测试文件 `rustfmt --check` 退出码 0。
- clippy `--all-targets` 退出码 0；88 条警告均为既存（触及改动文件的唯一一条为 `core_init.rs:852` 的 `collapsible_if`，位于本切片 diff 之外）。
- `Cargo.lock` 与各 `Cargo.toml` 零差异；未新增依赖；`git diff --check` 通过。
- 未删除用例、未新增 `#[ignore]`、未放宽既有断言；新增注释/文档均为中文；测试未在 `ENV_LOCK` 外改进程环境变量。

### codex 自主超出任务书、审查后接受的取舍

- `BashToolOptions` 增加 `shell_cwd_is_scoped: Option<fn() -> bool>`：由会话注入
  `current_cwd_override().is_some()`。任务书的路径比较无法识别「子代理覆盖目录恰好等于会话
  目录」的情况；该回调复用子代理现有 task-local 标记（`tool_bridge`/`background`/扩展
  loader 均会在派生子任务处重新安装），语义更严格且不引入跨 crate 依赖。接受。
- `ShellCwdState` 增加 `set_or_reset`/`current_or_reset`/`current_or_initial` 与模块级
  `physical_cwd`/`cwd_is_valid`：把「校验 + 写回」「校验 + 读取」收进同一把锁，与 D5 的
  「先 set 再 reset_if_outside」等价且避免竞态；`reset_if_outside` 按任务书保留为公开
  API（当前无直接调用方）。接受。
- `bash_api.rs`/`tool_policy.rs` 的权限接线：内建 bash 的相对路径按有效执行目录解析；
  扩展直调回调在 cwd 与启动目录不同时合并两套 paths；roots 复用 `bash_cwd_roots()`。
  这是 AC10「跨工具权限一致」的必要条件，`permissions_integration` 26 项复跑通过。
  `record_touched_paths` 从 `before_tool_call` 移入 `permission_before_tool_call`：扩展
  `block=true` 的调用不再计入 `paths` 可见性——被阻止的调用没有实际触达，符合该记录
  「实际触达路径」的语义，`skill_paths_plan_wiring` 通过。接受。
- 采集文件加固：每次调用在临时目录下创建 0700 私有子目录（`std::path::absolute`），
  `pwd -P` 输出由普通 `>` 写入，RAII 同时删除文件与目录；`CwdCapture::read` 要求尾部
  换行，空/缺失文件一律返回 `None`。优于任务书的裸文件设计。接受。
- 采集读回额外跳过 `BashExecutionStatus::Unsandboxed { signal: Some(_) }`：信号终止时
  收尾脚本无保证，跳过读回可避免把半截文件当作 cwd。属于 D9 已列限制的延伸。接受。
