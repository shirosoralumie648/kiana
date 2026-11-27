# Shell 执行与后台任务

> 审计范围：模型侧 `bash`/`powershell` 工具、用户 `!`/`!!` 执行、沙箱与权限、后台任务、`/tasks`、shell 相关配置。以下路径均相对仓库根 `/home/ctyun/code/kiana`；结论以代码为准，外部参照来自 Claude Code 官方文档与 Codex 官方配置参考。

## 现状

Kiana 的 shell 主干已经可用且相对完整：模型侧 `bash` 工具（Windows 另有 `powershell`）统一走 `ShellExecute`，每次执行都经过权限引擎、灾难命令检测和可选沙箱，具备 `CancellationToken` 取消、进程树清理、stdout/stderr 合流、尾部 2000 行/50 KiB 截断，以及工具结果 30k 字符预算和 45k 溢出 artifact（`crates/kiana-tools/src/bash.rs`、`crates/kiana-session/src/agent_session/builtin_tools.rs`、`crates/kiana-core/src/output_budget.rs`、`crates/kiana-tools/src/definition.rs`）。后台任务由 `BackgroundTaskManager` + `DurableTaskJournal` 提供，输出落文件、终态通知按 at-least-once 投递，`/tasks` 可列出和取消（`crates/kiana-session/src/background/`、`crates/kiana-interactive/src/interactive_mode/commands/tasks.rs`）；但整套后台能力挂在 continuity 之后且默认关闭（`crates/kiana-session/src/continuity.rs`、`crates/kiana-session/src/agent_session/core_init.rs`）。与 Claude Code / Codex 相比，最关键的缺口是：没有默认超时与最大超时护栏（命令可无限挂起）、没有每次调用的 `workdir` 与 cwd 跨调用保持、模型侧没有 `TaskStop` 等价的停止/等待入口、后台没有运行时长与保留策略，以及 shell 快照/登录 shell、可配置环境变量策略、PTY、Monitor、远程执行尚未产品化。

## 功能清单

状态口径：✅完整 = 有用户入口且调用链打通；🟡部分 = 调用链通了但缺关键子能力，或实现完整但用户不可达；⚪stub = 只有类型/占位；❌缺失。优先级：P0 = 没有就不算可用的编码 agent；P1 = 达到 Claude Code / Codex 水平；P2 = 差异化或锦上添花。工作量：S/M/L。

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 1. 前台命令执行（模型工具） | Bash 工具，命令单独进程，需权限 | `exec_command`（`cmd` 必填） | ✅完整 | `crates/kiana-tools/src/bash.rs` `create_shell_tool_definition`(~1686)、`ShellExecute::execute`(~1414)；`crates/kiana-session/src/agent_session/builtin_tools.rs:47-95` | P0 | S | 保持；补齐下面的 description/workdir |
| 2. 命令描述参数 `description` | Bash 参数含 `description` | 无（`cmd`/`workdir`/`tty`/`yield_time_ms`/`max_output_tokens`） | ❌缺失 | `bash_parameters_schema` 只有 `command`/`timeout`（`bash.rs:438-448`）；后台标签取命令首行（`crates/kiana-session/src/background/tool.rs:120-130`） | P2 | S | 新增可选 `description`，用于 `/tasks` 标签、审批与通知回显，不参与执行 |
| 3. 每次调用工作目录 `workdir` | Bash 无 `workdir` 参数，cwd 继承会话并跨调用保持 | `workdir` 参数，缺省为回合 cwd | ❌缺失 | `effective_cwd` 只取 `ctx.cwd`/fallback（`crates/kiana-tools/src/read.rs:1466-1476`）；参数 schema 无 cwd；`ShellExecute` 的 cwd 构造时固定 | P1 | M | 新增 `cwd` 参数；校验目录存在且位于可写根/附加目录内，否则拒绝 |
| 4. cwd 跨调用保持与越界重置 | 主会话保持；落到项目/附加目录外则重置并提示；子 agent 不保持；环境变量不保持 | 每调用显式 `workdir` | ❌缺失 | 仓库无 `last_cwd`/`persist_last_cwd` 状态；`effective_cwd` 每次取同一 fallback；无 "Shell cwd was reset" 逻辑 | P1 | M | 会话记录 `bash_cwd`，成功后按实际 `pwd` 更新；越界回退会话根并注入提示行；由 `shell.persistCwd` 控制 |
| 5. 超时参数与校验 | `timeout` 参数（秒） | `yield_time_ms`（毫秒，默认 10000，范围 250-30000） | ✅完整 | `resolve_timeout_ms`（`bash.rs:164-191`）、schema（`bash.rs:438-448`）；非有限、<=0、超 i32 毫秒上界均报可读错误 | P0 | S | 保留；接入默认值与上限 |
| 6. 默认超时与最大超时 | 默认 120000 ms、最大 600000 ms，取二者较大值；`BASH_DEFAULT_TIMEOUT_MS`/`BASH_MAX_TIMEOUT_MS` | 前台 poll 上限 30000 ms；后台另有上限（参照细节待确认） | ❌缺失 | `resolve_timeout_ms` 对 `None` 返回 `None`；描述写 "no default timeout"（`bash.rs:1730`）；`MAX_TIMEOUT_MS` 只是 i32 毫秒上界（`bash.rs:97-102`） | P0 | S | `shell.defaultTimeoutMs=120000`、`shell.maxTimeoutMs=600000`；缺省套默认，超过上限拒绝并返回可操作错误 |
| 7. 超时后自动转后台 | 前台超时自动移入后台（以 `sleep` 开头的命令除外），返回 task 与提示 | 前台返回 session_id，后续 `write_stdin` 读取（参照细节待确认） | ❌缺失 | 超时分支直接 `kill_process_tree`（`bash.rs:~825-880`）；无转后台路径 | P1 | M | 超时先保留进程组并转 `start_background_task`（已有 `track_detached_child_pid`），返回 taskId；无法分离时再 kill |
| 8. 后台执行（模型入口） | `run_in_background: true`；`CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1` 可关 | unified exec session（`session_id` + `write_stdin`），无独立 background 参数（参照细节待确认） | 🟡部分 | `wrap_bash_background` 仅在 manager 存在时给 bash schema 加 `background`（`crates/kiana-session/src/background/tool.rs:59-118`）；manager 依赖 continuity，默认关闭（`continuity.rs`、`core_init.rs:15-60`） | P1 | S | 后台从 continuity 解耦：`background.enabled` 默认 true；continuity 只负责跨进程持久化 |
| 9. 后台输出文件 | 输出写文件，用 Read 读取；超内联上限给预览 | session 可增量读 | ✅完整 | `crates/kiana-session/src/background/output.rs` `DEFAULT_MAX_OUTPUT_BYTES=8 MiB`(30)、O_NOFOLLOW/O_APPEND；tool result 返回 `outputPath`；`tasks_dialog.rs` 32 KiB 尾部预览 | P1 | S | 保持；上限与保留期配置化 |
| 10. 后台完成通知 | 完成后通知模型 | 通过轮询读取（参照待确认） | ✅完整 | `DurableTaskJournal`（per-session JSONL、at-least-once 终态）；`crates/kiana-session/src/agent_session/tool_policy.rs take_background_notification_messages`(95-155) | P1 | M | 保持；通知补 `description` 与运行时长 |
| 11. 后台任务列表/取消（人类） | `/tasks` 查看/停止 | 无 TUI 等价（参照待确认） | ✅完整 | `crates/kiana-interactive/src/interactive_mode/commands/tasks.rs`；`panel_commands.rs format_tasks`(709-757)；`tasks_dialog.rs` | P1 | S | 保持；补运行时长/截止时间字段 |
| 12. 模型侧停止后台任务 | TaskStop（按 task ID，仍提供） | `write_stdin` 发送中断/输入（参照细节待确认） | ❌缺失 | 只有 `AgentSession::cancel_background_task`（`crates/kiana-session/src/agent_session/mod.rs:~3370`）与 manager；无模型工具；`subagent/task_tool.rs:191-220` 无 cancel | P1 | M | 新增 background 管理工具（`status`/`wait`/`stop`），复用 manager.cancel 与权限 |
| 13. 模型侧等待/读取后台输出 | TaskOutput 已在 v2.1.277 移除，改用 Read 输出文件 | `write_stdin` 带 yield 等待 | 🟡部分 | 模型可用 `read` 读 tool result 给的 `outputPath`，但没有 wait/阻塞语义；无专用工具 | P2 | S | 增加 `wait` 动作（带超时）或文档化 Read 轮询；不要伪造 TaskOutput |
| 14. 后台运行时长/空闲/保留 | 无人值守默认 30 分钟、最长 2 小时，可由超时环境变量放宽 | `background_terminal_max_timeout`（默认语义参照细节待确认） | ❌缺失 | `BackgroundTaskOptions` 只有 `output_dir`/`max_output_bytes`/`max_resume_attempts`/`journal`/`notifier`/`resumer`（`crates/kiana-session/src/background/mod.rs:94-110`）；无 runtime/idle/retention | P1 | M | `background.maxRuntimeMs`/`idleTimeoutMs`/`retentionMs`；到期 SIGTERM → kill tree → 写终态 |
| 15. 后台并发上限 | 无公开配置（参照细节待确认） | 无公开配置（参照细节待确认） | 🟡部分 | `KIANA_BACKGROUND_CONCURRENCY`，默认 8，非法值/0 静默回退（`background/mod.rs:60-89`）；仅 env | P2 | S | `background.maxConcurrency` + env 覆盖；非法值给配置诊断 |
| 16. 前台命令取消 | Esc 中断 | Ctrl-C / `write_stdin` | ✅完整 | Esc → `abort_bash`（`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:717-718`）；`bash_abort` token；`kill_process_tree`（`crates/kiana-core/src/shell.rs:708-760`） | P0 | S | 保持；考虑前台命令运行时 Ctrl-C 也 abort（当前 `input.rs:237-253` 只清编辑器/退出） |
| 17. 会话关闭清理运行中命令 | 关闭清理（参照待确认） | 参照待确认 | ✅完整 | 会话 close 取消全部 bash token（`agent_session/mod.rs:~1613`）；`kill_tracked_detached_children`（`shell.rs:~623`） | P0 | S | 保持 |
| 18. 取消/超时后的"可能已执行"提示 | 有未确认提示（参照细节待确认） | 参照待确认 | ✅完整 | `UNCONFIRMED_COMMAND_NOTE`（`bash.rs:~108`）；`ExecutionStatus::Unconfirmed`（`crates/kiana-sandbox/src/execution_policy.rs:124-240`） | P1 | S | 保持，并纳入工具结果 details |
| 19. 输出截断（行/字节） | 内联约 30000 字符，超出写文件 + 最多 2000 字符预览；失败约 10000 字符头尾 | `max_output_tokens` 默认 10000 | ✅完整 | `crates/kiana-tools/src/truncate.rs` `DEFAULT_MAX_LINES=2000`(46)、`DEFAULT_MAX_BYTES=50 KiB`(48)，尾部截断；bash 描述声明 2000 行/50 KB | P1 | S | 保持 |
| 20. 工具结果预算/artifact | 文件 + 预览 | token 预算 | ✅完整 | `crates/kiana-core/src/output_budget.rs` 常量(37-47)；`crates/kiana-tools/src/definition.rs` `BudgetedExecute`(220-285)；`details.artifact{id,uri,path,bytes,redacted}` | P1 | M | 保持；预算可配置 |
| 21. 输出上限可配置 | `BASH_MAX_OUTPUT_LENGTH` 默认 30000、最大 150000；`bashOutputMaxChars` 最高 128000 | `max_output_tokens` 每调用 | ❌缺失 | 常量硬编码（`output_budget.rs:37-47`；`truncate.rs:46-48`） | P2 | S | `shell.maxOutputChars` + 调用参数覆盖 |
| 22. 前台输出总量/磁盘上限 | 命令输出 >5 GB 杀进程；输出文件超 64 MiB 截断 | 参照细节待确认 | 🟡部分 | 内存有界（`crates/kiana-tools/src/output_accumulator.rs` 滚动缓冲），但完整输出临时文件无上限；`read_full_output` 只读首尾 | P2 | M | 临时文件设上限并终止进程；按块统计超限 kill |
| 23. 危险命令检测 | 权限规则 + 危险命令提示 | `approval_policy` | ✅完整 | `crates/kiana-permissions/src/command.rs` `catastrophic_reason`(1324-1492)：递归分析命令替换、`bash -c`/eval、rm/mkfs/dd、fork bomb、`curl|sh`、PowerShell 等价物 | P0 | M | 保持 |
| 24. 权限模式与规则 | 权限模式 + allow/deny/ask | `approval_policy` | ✅完整 | `crates/kiana-permissions/src/mode.rs`、`policy.rs`（`settings_engine` 895-945）、`approval.rs`；CLI `--permission-mode/--allow/--deny` | P0 | M | 保持 |
| 25. 沙箱后端与降级诊断 | 有沙箱（具体配置参照细节待确认） | `sandbox_mode` + 沙箱实现 | ✅完整 | `crates/kiana-sandbox/src/lib.rs`（bwrap 主 / Landlock 备；显式后端不静默回退，107-150）；`ExecutionStatus` 五态 | P1 | L | 保持；补 macOS Seatbelt（当前非 Linux fail-closed `Unavailable`） |
| 26. 沙箱策略配置 | sandbox 设置（参照细节待确认） | `sandbox_mode` 配置 | ❌缺失 | 仅 `KIANA_SANDBOX_POLICY`/`KIANA_SANDBOX` env；权限模式隐式映射（`crates/kiana-session/src/agent_session/setup.rs:140-204`）；settings 无 `sandbox` 键 | P1 | M | 类型化 `sandbox.{backend,policy}`；env 覆盖；会话启动即解析并诊断 |
| 27. 网络访问细粒度控制 | 网络限制设置（参照细节待确认） | 沙箱网络策略（参照细节待确认） | ❌缺失 | `SandboxPolicy` 只有 bool `network_access`（`crates/kiana-sandbox/src/policy.rs`）；bwrap `--unshare-net` 全有全无（`bwrap.rs:168-169`）；Landlock ABI>=4 仅 TCP（`landlock.rs`） | P2 | L | `sandbox.network.{access,allowDomains,allowPorts}`；bwrap 用代理/域名白名单，Landlock 标注 best-effort |
| 28. 额外可写目录 | `additionalDirectories`/`--add-dir` | `writable_roots` | ✅完整 | `permissions.addDirs/additionalDirectories/workspaceRoots` 跨层 concat（`crates/kiana-config/src/settings/layers.rs:214-225`）；`--add-dir`（`crates/kiana-coding-agent/src/cli/args.rs:200/533-545`）；`additional_writable_roots`（`builtin_tools.rs:18-24`） | P1 | S | 保持 |
| 29. 受保护路径写入 | 类似 `.git` 保护（参照待确认） | 参照待确认 | ✅完整 | `DEFAULT_PROTECTED_SUBDIR_NAMES=[".git",".kiana"]`（`crates/kiana-sandbox/src/policy.rs`），写入永远 Ask | P1 | S | 保持 |
| 30. shell 路径配置 | `CLAUDE_CODE_GIT_BASH_PATH`（Windows） | shell 配置项（参照细节待确认） | ✅完整 | `shellPath`（`crates/kiana-config/src/settings/schema.rs:857/931`）；`shell_config_with`（`crates/kiana-core/src/shell.rs:370-432`）；`builtin_tools.rs:43` | P1 | S | 保持 |
| 31. 命令前缀 | `CLAUDE_CODE_SHELL_PREFIX`（env） | 无（login shell 承担） | ✅完整 | `shellCommandPrefix`（`schema.rs:860/934`）；工具拼接（`bash.rs:1428`）；`!` 路径与实际执行文本一致（`agent_session/mod.rs:4219-4226`） | P1 | S | 保持；文档强调前缀同样参与权限检查 |
| 32. shell 快照/rc 加载 | 非交互 shell 会 source `~/.zshrc`/`~/.bashrc` 并应用 alias/function/shell options（shell snapshot） | 默认 login shell（`allow_login_shell` 默认 true，`login` 可关；参照细节待确认） | ❌缺失 | `bash_shell_config` 固定 `-c`（`crates/kiana-core/src/shell.rs:246-266`）；无 rc/snapshot 逻辑；只能靠 `shellCommandPrefix` 手工 source | P1 | L | 会话启动生成一次 snapshot（`bash -lic 'alias -p; declare -f; shopt -p'`）并在每条命令前 source；失败不阻塞 |
| 33. 登录 shell | 非 login（source rc） | `login` 参数/`allow_login_shell` | ❌缺失 | 固定 `-c`（`shell.rs:246-266`）；`crates/kiana-env/src/pty.rs:589-616` 有 arg0 `-shell` 登录逻辑但未接入主产品 | P2 | S | `shell.login`/`shell.allowLoginShell` |
| 34. 环境变量策略 | 继承策略可配置性参照细节待确认 | `shell_environment_policy.inherit=all/core/none`、`include_only`/`exclude`、`ignore_default_excludes`、`set`（默认语义参照细节待确认） | ❌缺失 | 硬编码 `is_sensitive_subprocess_env_name`/`scrub_sensitive_env`（`bash.rs:232-261`）：只排除 `_KEY/_TOKEN/_SECRET/_PASSWORD/_CREDENTIAL` 与连接串；不可增删；`expose_session_environment` 是构造选项 | P1 | M | `shell.env.{inherit,includeOnly,exclude,ignoreDefaultExcludes,set}`；默认保留现有 secret 排除 |
| 35. 会话环境变量注入 | 注入 `CLAUDE_*`（参照待确认） | 无 | ✅完整 | `resolve_spawn_context`（`bash.rs:1054-1098`）移除后按 `expose_session_environment` 注入 `KIANA_SESSION_ID/FILE/PROVIDER/MODEL/REASONING_LEVEL`；默认开（`builtin_tools.rs`） | P2 | S | 配置化 `shell.env.exposeSession` |
| 36. PTY / tty / stdin | Bash 不支持 tty（交互式需 tmux；参照细节待确认） | `tty: true` 分配 PTY | ❌缺失 | 仅 legacy WSL 使用 `CommandTransport::Stdin`（`bash.rs:693-792`）；`kiana-env/src/pty.rs` 有 exec/ptyWrite/ptyResize/ptyForeground 完整实现，但 `kiana-env-client` 无产品 crate 依赖 | P1 | L | 复用 kiana-env PTY：新增 `tty` 参数与 resize，输出仍走 accumulator |
| 37. 用户交互式 bash（`!`/`!!`） | `!` bash 模式 | TUI shell 命令（参照待确认） | ✅完整 | `crates/kiana-interactive/src/interactive_mode/commands/bash_compact.rs` `handle_bash_command`(79-267)；`bash_permission_refusal`；`!!` 不进上下文；扩展派发失败 fail-closed | P1 | S | 保持 |
| 38. Monitor 工具 | Monitor：后台命令逐行回流，可开 WebSocket | 无公开等价（参照细节待确认） | ⚪stub | `crates/kiana-interactive/src/components/tasks_dialog.rs` 模块注释(27-38)明确只有 bash producer；`TaskKind::Monitor` 仅 UI 预留（165-200）；无工具定义 | P2 | L | 新增 `monitor` 工具：启动后台任务并把每行作为事件推入会话；复用 background manager |
| 39. 远程执行（daemon/SSH） | 无内置远程 shell（SSH 需自行执行；参照待确认） | 本地沙箱 | 🟡部分 | `kiana-env`/`kiana-env-client` 有 connection/remote_env/ssh/terminal/watch/list_files 完整实现；但无产品 crate 依赖 `kiana-env-client`（仅其自身 Cargo.toml 与 `kiana-durable` 注释），用户不可达 | P2 | L | 通过 `BashOperations` 接入；新增 `shell.remote.{kind,host,...}`；先 opt-in |
| 40. PowerShell | Windows 有 PowerShell 工具（参照待确认） | Windows 支持（参照待确认） | 🟡部分 | `crates/kiana-tools/src/powershell.rs` 复用 `ShellExecute` 且支持沙箱；非 Windows 返回错误；`crates/kiana-tools/src/index.rs` 注释说明 coding/read-only 工具集不含 powershell（known inconsistency） | P2 | S | Windows 默认工具集加入 powershell；非 Windows 隐藏 |
| 41. 结构化结果 | 有 exit code/耗时/截断/文件路径 | 有 | ✅完整 | `BashToolOutput`（`bash.rs:~402`）`output/truncated/full_output_path/exit_code/wall_time_seconds`；kiana-json 数字格式；非零退出 `is_error` 但保留输出（`bash.rs:1636-1647`） | P1 | S | 保持 |
| 42. Trace context 注入 | 无公开等价 | 无 | ✅完整 | `TraceContextProvider`（`bash.rs:~279`）、`builtin_tools.rs:60-66` 注入 `TRACEPARENT`/`TRACESTATE` | P2 | S | 保持（Kiana 独有） |
| 43. 后台持久化/恢复 | 后台任务不跨进程恢复（参照待确认） | 无 | ✅完整 | `DurableTaskJournal`；`sweep`（`background/mod.rs:~977`）；`DEFAULT_MAX_RESUME_ATTEMPTS=3`(58)；at-least-once 终态 | P1 | L | 保持（Kiana 独有） |
| 44. 后台默认可用性 | 默认可用 | 默认可用 | 🟡部分 | `wrap_bash_background` 需 manager；continuity 默认 OFF；`/tasks` 显示 "Background tasks are not enabled for this session."（`panel_commands.rs:709-757`） | P1 | S | 见第 8 行：后台默认开启，continuity 只管持久化 |
| 45. 任务标签/描述 | `description` 字段 | 无 | 🟡部分 | 后台取命令首行（`background/tool.rs:120-130`）；`tasks_dialog.rs description()`(278-290) 优先 `record.description` | P2 | S | 配合第 2 行，用模型 `description` |
| 46. 沙箱不可用 fail-closed | 参照待确认 | 参照待确认 | ✅完整 | `ExecutionPolicy::resolve`（`crates/kiana-sandbox/src/execution_policy.rs:340`）；显式后端不静默回退（`lib.rs:107-150`）；`BackendUnavailable` 有明确用户/工具文案 | P1 | S | 保持（Kiana 独有） |
| 47. 内存/资源上限 | `CLAUDE_CODE_TOOL_MEMORY_LIMIT`：Linux/WSL memory cgroup，K/M/G/T，0/off/false/no/none 关闭；会话级共享；`CLAUDE_CODE_TOOL_MEMORY_CGROUP_EXCLUDE` 豁免进程 | 无公开等价（参照待确认） | ❌缺失 | `bash.rs` 无 `setrlimit`/cgroup 配置；`BackgroundTaskOptions` 也无内存项 | P2 | M | Linux 用 cgroup v2 `memory.max`（或 preexec `setrlimit(RLIMIT_AS)`）；macOS 仅诊断 |

## 用户现在怎么配置

### 配置文件与优先级

- 全局：`<agent-dir>/settings.json`；agent 目录默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖（`crates/kiana-core/src/config.rs:1638-1646`；`crates/kiana-config/src/settings/mod.rs:1197-1211`）。
- 项目：`<cwd>/.kiana/settings.json`（`crates/kiana-config/src/settings/permissions.rs:25-30`；`settings/mod.rs:168-170`）。
- 本地：`<cwd>/.kiana/settings.local.json`（`permissions.rs:31-35`）。
- 合并：local 覆盖 project 覆盖 global；权限规则/目录等数组型键跨层 `ConcatDedup`（`crates/kiana-config/src/settings/layers.rs:214-225`）。

### 设置键（settings.json）

| 键 | 类型/取值 | 作用 | 证据 |
|---|---|---|---|
| `shellPath` | string | bash 可执行文件路径；非空且存在才采用，否则 `CustomShellPathNotFound` | `schema.rs:857/931`；`shell.rs:370-432`；`builtin_tools.rs:43` |
| `shellCommandPrefix` | string | 每条 bash 命令前追加；模型工具与 `!` 路径都拼接后再过权限 | `schema.rs:860/934`；`bash.rs:1428`；`agent_session/mod.rs:4219-4226` |
| `defaultTools` | string[]，支持 `+name`/`-name` | 控制内建工具暴露；默认 7 个（read/bash/edit/write/grep/find/ls），powershell 不在默认集 | `schema.rs:878/952`；`crates/kiana-config/src/settings/tools.rs:32` |
| `permissions.mode` / `permissions.defaultMode` | `read-only`/`default`/`accept-edits`/`bypass`/`off` | 权限模式；未知值按 `default`（fail-closed），两者同时出现 `mode` 优先 | `crates/kiana-permissions/src/policy.rs:895-945` |
| `permissions.rules` / `allow` / `deny` / `ask` | 规则数组（tool/command/path/decision/reason 或简写） | 规则审批；deny 优先 | `policy.rs:895-945`；`crates/kiana-permissions/src/lib.rs:28-70` |
| `permissions.addDirs` / `additionalDirectories` / `workspaceRoots` | string[] | 额外可写根；同时进入沙箱 writable_roots | `layers.rs:214-225`；`policy.rs`；`setup.rs` |
| `permissions.disableBypassPermissionsMode` | bool | 禁止 bypass，降级为 default | `policy.rs:1418` |
| `continuity` | bool 或对象 `{enabled,dir,execution,checkpoints,background,work,acceptance}` | 总开关 + 五特性 + 状态目录；键不存在或全关则 None（默认关闭） | `crates/kiana-session/src/continuity.rs:201-244`；`crates/kiana-config/src/settings/strict.rs:292` |

注意：`continuity` 在 strict schema 中只校验“任意类型”（`strict.rs:292`），其子键没有类型化校验；`sandbox` 与 `background` 完全没有 settings 键，只能走环境变量。

### 环境变量

| 变量 | 取值 | 作用 | 证据 |
|---|---|---|---|
| `KIANA_CODING_AGENT_DIR` | 路径 | 覆盖 agent 目录（全局 settings、continuity 默认目录都随之变化） | `config.rs:1638-1646` |
| `KIANA_SANDBOX` | `auto`/`bwrap`/`landlock`/`none` | 沙箱后端；只有 `auto` 允许降级，显式后端不可用即失败 | `crates/kiana-sandbox/src/lib.rs:1-55,107-150,295-340` |
| `KIANA_SANDBOX_POLICY` | `read-only`/`workspace-write`/`danger-full-access` | 沙箱策略；在第一次 exec 时解析 | `lib.rs`；`execution_policy.rs:264-320` |
| `KIANA_BWRAP` | 路径 | 自定义 bwrap 可执行文件 | `lib.rs` |
| `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE` | 权限模式 | 环境变量级权限模式；空值视为未设置，未知值按 `default` | `crates/kiana-permissions/src/policy.rs:1044-1060` |
| `KIANA_CONTINUITY` | `1`/`0` 等 | continuity 总开关 | `continuity.rs:100-150` |
| `KIANA_CONTINUITY_DIR` | 路径 | continuity 状态目录，默认 `<agent-dir>/continuity` | `continuity.rs` |
| `KIANA_CONTINUITY_EXECUTION` / `_CHECKPOINTS` / `_BACKGROUND` / `_WORK` / `_ACCEPTANCE` | 开关值 | 五个特性独立开关 | `continuity.rs:100-150,171-200` |
| `KIANA_BACKGROUND_CONCURRENCY` | 正整数 | 进程级后台并发，默认 8；非法值/0 静默回退 | `crates/kiana-session/src/background/mod.rs:60-89` |

另：`KIANA_SESSION_ID/FILE/PROVIDER/MODEL/REASONING_LEVEL` 会被注入子进程（除 `shell.env.exposeSession` 关闭外），这不是用户输入项；`KIANA_BASH_*` 是测试专用，不是配置入口（`crates/kiana-tools/tests/bash.rs:990-1059`）。

### CLI 参数

| 参数 | 作用 | 证据 |
|---|---|---|
| `--permission-mode <mode>` | 覆盖权限模式 | `crates/kiana-coding-agent/src/cli/args.rs:189/465/475` |
| `--allow <rule>` / `--deny <rule>` | 追加允许/拒绝规则 | `args.rs:191/501-531` |
| `--add-dir <dir>` | 追加可写根；在权限规则之前修改沙箱 writable roots | `args.rs:200/533-545`；`app.rs:2439-2491` |
| `--tools/-t` / `--exclude-tools/-xt` | 控制工具暴露 | `args.rs:169` |
| `--yes/-y` | 自动批准（跳过询问） | `args.rs` |
| `--no-tools` / `--no-builtin-tools` | 关闭工具 | `args.rs` |

没有 CLI 参数用于 shell 超时、sandbox、continuity、后台开关或并发；这些只能靠 settings/env。

### 交互命令

| 入口 | 作用 | 证据 |
|---|---|---|
| `/tasks` | 列出/刷新/取消后台任务；continuity 关闭时显示 disabled | `crates/kiana-interactive/src/interactive_mode/commands/tasks.rs`；`panel_commands.rs:709-757` |
| `!cmd` / `!!cmd` | 用户直接执行 shell；`!!` 结果不进模型上下文；执行前过权限与灾难命令检测 | `bash_compact.rs:79-267` |
| Esc | 取消正在运行的 bash（只中止 bash，不退出 bash 模式） | `commands/mod.rs:700-730` |
| Ctrl+C | 不取消 bash：500 ms 内第二次退出进程，否则清空编辑器 | `crates/kiana-interactive/src/interactive_mode/input.rs:225-253` |

### 当前问题

1. **入口分散**：shell 行为由 settings 键、环境变量、CLI 参数和编译期常量（`BashToolOptions` 默认值、`output_budget.rs` 常量）共同决定，没有一个统一的 `shell`/`sandbox`/`background` 配置对象。
2. **命名不一致**：settings 用 camelCase（`shellPath`、`shellCommandPrefix`），env 用 SCREAMING_SNAKE（`KIANA_SANDBOX_POLICY`）；权限模式同时接受 `mode`/`defaultMode`，continuity 同时接受 bool/object，语义不统一。
3. **默认值不可见且危险**：`timeout` 无默认值（`bash.rs:1730`），命令可无限挂起；输出预算、截断行数、8 MiB 后台输出上限都是常量；后台任务默认关闭，`/tasks` 因此常常不可用；后台并发默认 8 且只存在于 env。
4. **校验与诊断不足**：`KIANA_BACKGROUND_CONCURRENCY` 非法值静默回退；`KIANA_SANDBOX_POLICY` 在第一次 exec 才解析，配错要到命令执行时才暴露；`continuity` 子键无类型化 schema，写错不报错。
5. **能力耦合**：后台任务可用性依赖 continuity（`wrap_bash_background` 需要 manager），导致“后台执行”和“跨进程持久化”被绑成同一个开关；continuity 默认关闭，所以默认没有后台任务。
6. **优先级语义不直观**：settings 显式 `continuity: false` 会压过 env 重新开启；`with_env_overrides` 又是 kill-switch；用户很难推导最终值。`shellCommandPrefix` 同时承担“shell 初始化”和“权限检查对象”两种角色，也未文档化。
7. **文档缺失**：没有一份 shell/sandbox/background 配置参考；`KIANA_CONTINUITY_BACKGROUND`、`KIANA_BACKGROUND_CONCURRENCY`、`shellPath` 的查找顺序等都没有面向用户的说明。

## 建议的配置形态

原则：继续使用现有 `settings.json` 三层文件与 `SettingsManager`，不引入新配置系统；把当前散落在 env/常量里的行为收敛成三个类型化对象 `shell`、`sandbox`、`background`，旧键保留为别名并给出弃用诊断；env 继续作为覆盖与应急 kill-switch；CLI 只补少量高价值开关。

### 目标示例（全局 `~/.kiana/agent/settings.json`）

```json
{
  "shell": {
    "path": "/bin/bash",
    "commandPrefix": "source ~/.bashrc >/dev/null 2>&1 || true",
    "login": false,
    "persistCwd": true,
    "defaultTimeoutMs": 120000,
    "maxTimeoutMs": 600000,
    "maxOutputChars": 30000,
    "env": {
      "inherit": "all",
      "includeOnly": [],
      "exclude": ["*_KEY", "*_TOKEN", "*_SECRET", "*_PASSWORD", "*_CREDENTIAL"],
      "ignoreDefaultExcludes": false,
      "set": { "PAGER": "cat" },
      "exposeSession": true
    },
    "snapshot": {
      "enabled": true,
      "path": "~/.kiana/agent/shell-snapshot.bash",
      "timeoutMs": 2000
    }
  },
  "sandbox": {
    "backend": "auto",
    "policy": "workspace-write",
    "network": {
      "access": false,
      "allowDomains": [],
      "allowPorts": []
    },
    "writableRoots": ["."],
    "protectedSubpaths": [".git", ".kiana"]
  },
  "background": {
    "enabled": true,
    "maxConcurrency": 8,
    "maxRuntimeMs": 7200000,
    "idleTimeoutMs": 1800000,
    "maxOutputBytes": 8388608,
    "retentionMs": 604800000,
    "notify": "turn"
  },
  "permissions": {
    "mode": "default",
    "rules": [
      { "tool": "bash", "decision": "allow" },
      { "command": ["git status"], "decision": "allow" },
      { "command": ["rm -rf"], "decision": "deny", "reason": "destructive command" }
    ],
    "addDirs": ["../shared"]
  },
  "continuity": {
    "enabled": true,
    "background": true
  }
}
```

### 项目级覆盖（`<cwd>/.kiana/settings.json`）

```json
{
  "shell": {
    "defaultTimeoutMs": 300000,
    "env": { "set": { "NODE_ENV": "development" } }
  },
  "sandbox": {
    "policy": "workspace-write",
    "network": { "access": true, "allowDomains": ["registry.npmjs.org"] }
  },
  "background": { "maxConcurrency": 4 }
}
```

### 旧键与别名（迁移期同时接受）

| 旧入口 | 新键 | 处理 |
|---|---|---|
| `shellPath` | `shell.path` | 读取旧键并生成弃用诊断；新写入只写新键 |
| `shellCommandPrefix` | `shell.commandPrefix` | 同上 |
| `KIANA_SANDBOX` | `sandbox.backend` | env 覆盖 settings；显式后端仍不静默回退 |
| `KIANA_SANDBOX_POLICY` | `sandbox.policy` | 同上 |
| `KIANA_BACKGROUND_CONCURRENCY` | `background.maxConcurrency` | env 覆盖 settings；非法值报诊断而非静默回退 |
| `continuity.background` / `KIANA_CONTINUITY_BACKGROUND` | `background.enabled` | 旧键映射为 `background.enabled`；continuity 仅保留“持久化/恢复”语义 |
| `permissions.additionalDirectories` / `workspaceRoots` | `permissions.addDirs`（别名保留） | 继续跨层 concat，并镜像进 `sandbox.writableRoots` |
| `permissions.defaultMode` | `permissions.mode` | 保留兼容拼写，`mode` 优先 |

### 优先级与校验

- 优先级：CLI > 环境变量 > `settings.local.json` > `settings.json`（project）> `settings.json`（global）> 内建默认值；数组型键（权限规则、可写根）按现有 `ConcatDedup` 合并。
- 显式 disable 永远优先：任一层写 `enabled: false` 或对应 env kill-switch 为假，都不能被更低优先级重新开启；这与现有 continuity 语义一致，建议推广到 sandbox/background。
- 校验（写入 `kiana-config` typed schema，并在会话启动时执行）：
  - `defaultTimeoutMs <= maxTimeoutMs`，两者都 > 0；`maxTimeoutMs` 不超过 i32 毫秒上界（现有 `MAX_TIMEOUT_MS`）。
  - `maxOutputChars >= 1000`；`background.maxOutputBytes > 0`；`maxRuntimeMs/idleTimeoutMs/retentionMs > 0`。
  - `sandbox.backend`/`policy` 枚举校验；`network.allowDomains` 只在 `access: true` 时允许非空（或明确文档说明）；`writableRoots` 必须存在。
  - `shell.env.ignoreDefaultExcludes` 默认 `false`，保留现有 secret 排除；设为 true 需要显式确认（与 Codex 的默认语义存在差异，文档要写清）。
  - 所有错误进入 `config_diagnostics`/`config_origin`，指出层级与键路径，避免第一次 exec 才失败。
- 会话启动即解析沙箱与后台配置，不再延迟到第一次 exec；`builtin_tools.rs` 仍把会话级 `SandboxManager` 传给 bash/powershell，保持 bypass 模式不重新读 env。
- CLI 建议只补三个：`--sandbox <backend>`、`--sandbox-policy <policy>`、`--no-background`；其余走 settings，避免参数爆炸。
- 迁移：settings 只是配置，不涉及已落盘数据；旧键至少保留一个小版本并输出弃用诊断；新写入走 kiana-json（若由程序写回）。
- 实现落点：`crates/kiana-config/src/settings/schema.rs` 增加类型化键，`strict.rs` 增加对象 schema；`crates/kiana-session/src/agent_session/builtin_tools.rs` 把 `ShellSettings` 映射到 `BashToolOptions`/`PowerShellToolOptions`；`crates/kiana-session/src/agent_session/core_init.rs` 把 `BackgroundSettings` 映射到 `BackgroundTaskOptions`；`crates/kiana-sandbox` 增加 `from_settings`。

## Kiana 独有能力

- **沙箱执行状态五态与明确降级**：`ExecutionStatus` 的 `ConfirmedExit`/`Unsandboxed`/`Unconfirmed`/`BackendUnavailable`/`Interrupted` 把“是否真的在沙箱里执行”写进结果；显式后端不可用不会静默回退（`crates/kiana-sandbox/src/lib.rs:107-150`、`execution_policy.rs:124-240`）。这比只返回 exit code 的实现更适合无人值守审计。
- **持久后台任务日志与恢复**：`DurableTaskJournal` 按会话写 JSONL，终态通知 at-least-once，`sweep` 在重启后恢复，`max_resume_attempts` 默认 3（`crates/kiana-session/src/background/`）。Claude Code 的后台任务不跨进程恢复（参照待确认），这是 Kiana 的差异化能力。
- **continuity 五特性独立开关**：execution/checkpoints/background/work/acceptance 可分别开关，且有总开关与 env kill-switch（`continuity.rs`）。适合按团队策略逐步启用。
- **受保护路径强制审批**：`.git` 与 `.kiana` 写入永远 Ask，不因 bypass/accept-edits 放行（`crates/kiana-sandbox/src/policy.rs`）。
- **规则形状与递归灾难命令分析**：`ExactArgv`/`CommandWildcard` 等规则形状，加上对命令替换、`bash -c`/eval、`rm` 操作数、`mkfs`、`dd of=/dev/...`、fork bomb、`curl|sh` 及 PowerShell 等价物的递归检测（`crates/kiana-permissions/src/command.rs:1324-1492`）。
- **工具结果 artifact 溢出引用**：预算内不改字节（保护 prompt cache），超预算时替换为预览并在 `details.artifact` 给出 `{id,uri,path,bytes,redacted}`（`crates/kiana-tools/src/definition.rs:220-285`）。
- **子进程 W3C trace 注入**：`TRACEPARENT`/`TRACESTATE` 随每次 bash 执行注入（`bash.rs:279`、`builtin_tools.rs:60-66`），便于把 shell 命令纳入分布式追踪。
- **`!!` 明确不进模型上下文**：用户临时执行与“给模型看”分离（`bash_compact.rs`）。
- **字节稳定的 JSON 输出**：工具结果中的数字/键序由 `kiana-json` 统一，快照与协议输出可复现（项目硬约束 #3）。
