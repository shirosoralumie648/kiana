# Shell 运行时

## 1. 概述

Shell 运行时启动命令、准备 Bash 初始化快照、维护会话工作目录，并为工具调用应用超时和输出上限。后台任务使用 `background` 设置控制并发与输出保留期。会话工作目录的所有权与传播规则见架构说明 §4.11。[《架构说明》](ARCHITECTURE.md#411-shell-cwd-状态)

## 2. 配置键

表中的范围包含端点，时间单位为毫秒。非法设置产生警告，运行时使用回退值。`shell.defaultTimeoutMs` 的回退值还受生效的 `shell.maxTimeoutMs` 约束。

| 配置键 | 默认值 | 合法值及含义 | 校验文案 |
| --- | --- | --- | --- |
| `shell.path` | 未设置 | 字符串，支持 `~` 展开。未设置或为空串时自动探测 shell。 | `shell.path must be a string` |
| `shell.commandPrefix` | 未设置 | 字符串，拼接到每条命令之前。 | `shell.commandPrefix must be a string` |
| `shell.login` | `false` | 布尔值，控制 Bash 工具是否以登录模式启动。 | `shell.login must be a boolean` |
| `shell.persistCwd` | `true` | 布尔值，控制 Bash 工具是否在会话内跨命令保留工作目录。 | `shell.persistCwd must be a boolean` |
| `shell.defaultTimeoutMs` | `120000` | 整数，`1` 至生效的 `shell.maxTimeoutMs`。 | `shell.defaultTimeoutMs must be a non-negative integer`<br>`shell.defaultTimeoutMs must be > 0`<br>`shell.defaultTimeoutMs must be <= shell.maxTimeoutMs` |
| `shell.maxTimeoutMs` | `600000` | 整数，`1` 至 `2147483647`。 | `shell.maxTimeoutMs must be a non-negative integer`<br>`shell.maxTimeoutMs must be > 0`<br>`shell.maxTimeoutMs must be <= 2147483647` |
| `shell.maxOutputChars` | `30000` | 整数，`1000` 至 `150000`。用于 `bash`、`powershell` 和 `shell` 工具的模型内联输出。 | `shell.maxOutputChars must be a non-negative integer`<br>`shell.maxOutputChars must be >= 1000`<br>`shell.maxOutputChars must be <= 150000` |
| `shell.snapshot.enabled` | `true` | 布尔值，控制是否准备和加载 Bash 快照。 | `shell.snapshot.enabled must be a boolean` |
| `shell.snapshot.dir` | `<agent_dir>/shell-snapshots` | 非空路径字符串，支持 `~` 展开。 | `shell.snapshot.dir must be a string`<br>`shell.snapshot.dir must be a non-empty path` |
| `shell.snapshot.timeoutMs` | `10000` | 整数，`100` 至 `60000`。 | `shell.snapshot.timeoutMs must be a non-negative integer`<br>`shell.snapshot.timeoutMs must be >= 100`<br>`shell.snapshot.timeoutMs must be <= 60000` |
| `background.maxConcurrency` | `8` | 整数，`1` 至 `4294967295`。限制进程中同时运行的后台任务数。 | `background.maxConcurrency must be an integer between 1 and 4294967295` |
| `background.model` | `auto` | `auto`、`off` 或模型 ID。后台杂事（自动起标题、记忆抽取与整理、离开后回来小结）使用的小模型。`auto` 按当前服务商在同一厂商家族里选最便宜够用的小模型，没有合适模型就跳过，不拿主模型顶替；`off` 关闭全部后台模型请求。 | `background.model must be a string`<br>`background.model must be "auto", "off", or a model id` |
| `background.retentionMs` | `604800000`（7 天） | 可用 `u64` 表示的非负整数。启动恢复先执行 sweep，再按保留期删除已通知、未关联 Work 的过期终态任务输出。设为 `0` 时跳过清理。 | `background.retentionMs must be a non-negative integer` |

`shell`、`shell.snapshot`、`background` 都要求 JSON 对象。类型错误分别产生 `shell must be an object`、`shell.snapshot must be an object`、`background must be an object`。对象内的未知键产生 `<完整键名> is not a recognized setting`。[Shell 校验代码](../../../crates/kiana-config/src/settings/shell.rs) [后台设置校验代码](../../../crates/kiana-config/src/settings/background.rs)

## 3. 超时与输出上限（Q1）

模型调用 `bash` 工具省略 `timeout` 时，使用 `shell.defaultTimeoutMs`，默认 120 秒。显式 `timeout` 的单位仍是秒，上限由 `shell.maxTimeoutMs` 控制，默认 600 秒，协议上限是 `2147483647` 毫秒。显式传入超过生效上限的值时，按上限执行，并在结果文本末尾说明 `Requested timeout X seconds exceeds maximum Y seconds; using Y seconds instead.`（`X` 为请求值，`Y` 为生效上限）。默认值设为 `0` 或大于最大值都会产生配置警告。`!` 前缀命令和 RPC 的 `execute_bash` 调用不套用这个默认超时。

旧 transcript 中的 `timeout: 30` 继续执行为 30 秒。对默认策略，`resolve_timeout_ms_with_policy(Some(30.0), default_policy)` 解析得到 `30_000.0` 毫秒。

`shell.maxOutputChars` 对早期截断之后的内联文本施加字符上限，只能进一步压低该层收到的输出量。Bash 先按 2000 行或 50 KiB 截断，以先达到的限制为准。提高字符上限仍受这两个更早的限制约束。

## 4. 快照文件与目录（Q2）

启用快照时，Bash 工具在会话首次需要时生成一份可 `source` 的 `.sh` 文件，后续命令复用它。默认目录为 `<agent_dir>/shell-snapshots`，可通过 `shell.snapshot.dir` 指定。每会话使用独立文件名，可以在同一进程内并发使用目录。首次生成时会清理该目录中本进程未登记为活跃的旧快照，生成中断留下的半成品会随生成状态释放而清除。

Q2 否决了由 `shell.snapshot.file` 指定单个共享 JSON 文件的方案。单文件会让并发会话覆盖彼此的初始化状态，并将写入和清理集中到同一个共享文件。独立脚本能够直接重放 Bash 初始化，清理也可按快照文件进行。

## 5. 工作目录捕获与退出码（Q4）

启用 `shell.persistCwd` 时，Bash 命令包装在用户命令结束后把 `$?` 保存到 `kiana_shell_exit`。只要执行到收尾脚本，无论状态是否为零，都尝试用 `command pwd -P` 将物理路径写入临时文件，再以 `exit $kiana_shell_exit` 返回原退出码。命令显式 `exit` 时会直接结束 shell，跳过收尾脚本。

Claude Code 的 `cmd && pwd` 仅在 `cmd` 成功时执行 `pwd`。如果命令已切换目录后以非零状态结束，`&&` 会跳过 cwd 捕获，使该目录变化对后续命令不可见。Kiana 的收尾脚本可同时保留有效的新目录与原命令的失败退出码。恢复会话时从会话记录的启动目录重新建立 cwd 状态。

`bash` 和 `powershell` 接受一次性的 `workdir` 参数，相对项目根或绝对路径解析，只作用于本次命令，不写回持久 cwd，也不采集命令结束后的目录；需要切换目录时优先用 `workdir` 而不是 `cd`。`bash` 命令使持久 cwd 发生变化时，结果末尾追加 `Shell cwd is now <路径>`；目录超出允许根或已失效时重置为会话启动目录，结果末尾保留 `Shell cwd was reset to <路径>`。`shell.persistCwd=false`、本次带 `workdir` 或 `powershell`（始终在项目根运行，不保持持久目录）时不追加目录提示。

`read`、`write`、`edit`、`notebook_edit`、`apply_patch`、`grep`、`find`、`ls` 始终相对项目根解析相对路径，不随 `cd` 改变。`write`、`edit` 的成功文案和 `apply_patch` 结果写明相对项目根的实际路径；`grep`、`find` 没有结果时写明搜索目录；`ls` 列出空目录时写明该目录。权限检查与文件工具使用同一项目根，`bash` 权限按本次 `workdir` 解析。扩展和 SDK 的 `ctx.cwd()` 仍跟随会话 shell cwd，不随之改变。

## 6. 快照中的环境变量（Q5）

快照只固化用于重放 shell 初始化的选项、函数和别名，也可包含加载 `~/.bashrc` 的语句。生成器不转储通过 `export` 导出的环境变量。命令进程在启动时获得环境，初始化脚本可以在当次运行中设置环境。

## 7. 快照生成超时（Q8）

`shell.snapshot.timeoutMs` 默认 `10000` 毫秒。快照生成超时后，Bash 工具回退到登录 shell，并记录 `shell snapshot creation timed out after 10000ms` 警告。如果改动了超时设置，文案中的数字使用生效值。

## 8. 旧键迁移

`shellPath` 对应 `shell.path`，`shellCommandPrefix` 对应 `shell.commandPrefix`。读取旧配置时，缺少的新键可以由对应的旧键提供值。新键已经存在时优先采用新键。`get_shell_path()` 和 `get_shell_command_prefix()` 继续返回各自的生效值。

当 `shell` 缺省或为对象时，含有旧键的设置文件首次写回会触发迁移。写入前在同一目录保留原始字节为 `settings.json.pre-shell-migration.bak`，再写入规范键并移除旧键。只读取配置时文件保持原样。迁移幂等，后续迁移也会保留首次生成的备份。

## 9. 回滚演练

1. 停止使用目标设置文件的 Kiana 进程，等待设置写入结束。
2. 在目标 `settings.json` 所在目录将备份拷回。全局设置使用 `<agent_dir>`，项目设置使用项目的 `.kiana` 目录。

   ```sh
   cp settings.json.pre-shell-migration.bak settings.json
   cmp settings.json.pre-shell-migration.bak settings.json
   ```

3. 重启 Kiana，或用相同项目目录和 agent 目录重新调用 `SettingsManager::create`。在触发新的设置写入前，调用 `get_shell_path()` 和 `get_shell_command_prefix()`，确认返回值与备份中的有效设置一致。例如旧文件含 `/opt/bash` 和 `set -x` 时，两个 getter 分别返回 `Some("/opt/bash")` 和 `Some("set -x")`。
4. 演练下一次迁移时，保存任意设置使迁移重新落盘，确认规范键仍返回同样的值，并核对 `settings.json.pre-shell-migration.bak` 的字节保持不变。

## 10. 两个诊断通道

设置侧通过 `SettingsManager::shell_settings_diagnostics()` 返回警告列表。旧 path 和 prefix 同时生效时，path 的废弃警告排在 prefix 之前。下面用 `shellSettingsDiagnostics` 展示列表内容。Rust 的 `SettingsDiagnostic` 使用 `kind` 与 `message` 字段，目前没有 JSON 序列化接口。

```json
{
  "shellSettingsDiagnostics": [
    {"type": "warning", "message": "shellPath is deprecated; use shell.path"},
    {"type": "warning", "message": "shellCommandPrefix is deprecated; use shell.commandPrefix"}
  ]
}
```

Bash 工具把快照回退等运行时警告写入 `details.shellDiagnostics`。每项有 `type` 和 `message`，命令文本输出仍在 `content` 中，诊断文案留在 `details` 中。快照回退后成功执行的命令仍报告 `isError: false`。

```json
{
  "content": [{"type": "text", "text": "ok"}],
  "details": {
    "shellDiagnostics": [
      {"type": "warning", "message": "shell snapshot unavailable; falling back to login shell"}
    ]
  },
  "isError": false
}
```

## 11. 给模型的输出清理

写入模型历史前，`bash` 工具与 `bash_executor` 对命令输出做一次清理，清理逻辑在 `crates/kiana-tools/src/output_clean.rs`。终端界面与存档保留清理前的内容：

- 去掉 ANSI 颜色码和除换行、制表符以外的控制字符；中文、表情和普通换行保持原样。
- 进度条用回车符覆盖同一行时只保留最后一次状态。
- 连续重复三次及以上的非空行合并成一行，并注明重复次数。
- 二进制输出（含 NUL 或控制字符/替换字符占比过高）换成一句说明，写明大小和存成文件查看的方法；`bash_executor` 会保留原始输出到 `<agentDir>/outputs/kiana-bash-<随机>.log` 并给出路径。
- 命令执行完成且运行超过 1 秒时在结果末尾写明用时；超时保留原有 `Command timed out after N seconds`，并提示可以加长 `timeout` 或使用 `background=true`。
- 完整输出文件（单文件上限 64 MiB，超过时保留头尾并写 `[... N bytes omitted ...]`；运行期间持锁，由启动清理和 `sessions purge --apply` 按保留期回收）和 `structuredContent.output` 保持原文，供存档和用户查看；界面仍由主题给输出上色。
