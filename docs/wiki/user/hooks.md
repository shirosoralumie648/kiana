# Hooks（钩子）

Kiana 通过 `kiana-policy` 在会话、模型、工具、审批和子代理的生命周期中执行钩子。可运行本地命令、发起 HTTP 请求，或调用模型评估一条结构化决策。 [钩子模块](../../../crates/kiana-policy/src/hooks/mod.rs)

## 快速开始

### 最小配置

把下面的 JSON 写入用户 settings（默认 `~/.kiana/agent/settings.json`）或受信项目的 `.kiana/settings.json`。

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "bash",
        "hooks": [
          {
            "type": "command",
            "command": "$KIANA_PROJECT_DIR/.kiana/hooks/guard.sh",
            "timeout": 30
          }
        ]
      }
    ]
  }
}
```

保存后重新启动 Kiana，以便重新读取配置并构建 hook runner。

### 一个可以阻断工具的 hook

`.kiana/hooks/guard.sh`：

```sh
#!/bin/sh
input=$(cat)

# 演示用：真实项目请用 JSON 解析器读取 tool_input，不要依赖字符串匹配。
case "$input" in
  *'"command":"rm -rf /"'*)
    echo "refusing to run a destructive command" >&2
    exit 2
    ;;
esac

exit 0
```

```bash
chmod +x .kiana/hooks/guard.sh
```

行为：

- 退出码 `0`：放行，stdout 按 JSON 或纯文本解析（见“输出与退出码”）。
- 退出码 `2`：阻断本次工具调用，stderr 作为阻断原因返回给模型。
- 其它退出码：默认记警告并继续执行，但警告会显示在终端对话流和 `-p` 的 stderr 里，并在 `/hooks` 留下最近结果；设置 `onFailure: "block"` 时不执行工具并把原因交给模型。

### 一个给模型补充上下文的 hook

`UserPromptSubmit` 的纯文本 stdout 会作为 `additionalContext` 追加到用户消息：

```json
{
  "hooks": {
    "UserPromptSubmit": [
      {
        "hooks": [
          { "type": "command", "command": "$KIANA_PROJECT_DIR/.kiana/hooks/context.sh" }
        ]
      }
    ]
  }
}
```

```sh
#!/bin/sh
cat >/dev/null
printf '%s\n' 'This repository uses pnpm, not npm.'
exit 0
```

### 手动验证一个 command hook

hook 的 stdin 是一行 JSON；可以脱离 kiana 直接调用脚本：

```bash
cat <<'JSON' | sh .kiana/hooks/guard.sh
{"session_id":"s1","cwd":"/path/to/project","hook_event_name":"PreToolUse","permission_mode":"default","tool_name":"bash","tool_input":{"command":"ls"}}
JSON
echo "exit=$?"
```

`exit=0` 表示放行；构造一个命中规则的 `tool_input` 应得到 `exit=2`，stderr 就是阻断原因。

## 配置参考

### 配置位置

`hooks` 是 settings 的顶层对象。会话创建时按配置层读取：

| 层 | 文件 | 说明 |
| --- | --- | --- |
| User | `<agentDir>/settings.json`，默认 `~/.kiana/agent/settings.json` | 总是加载；`KIANA_CODING_AGENT_DIR` 可改 agent 目录 |
| Project | `<cwd>/.kiana/settings.json` | 仅项目受信时加载 |
| Local | `<cwd>/.kiana/settings.local.json` | 仅项目受信时加载；会话的 Local 配置层会读取其中的 `hooks` |
| System / Managed / Enterprise | 系统配置根下的 `settings.json`、`managed-settings.json`、`enterprise-settings.json`，Unix 为 `/etc/kiana`，Windows 为 `%ProgramData%\kiana` | 以 `Managed` 加载。 `Policy` 是保留的管理员来源名，与 `Managed` 同级 |

`allowManagedHooksOnly: true` 只保留管理员来源。普通层的 `disableAllHooks` 按 User、Project、Local 的递增优先级解析，生效时停用这三层的 hooks。策略层启用 `disableAllHooks` 时也停用管理员 hooks。项目与 Local 来源须先通过工作区信任。

`hooksRequireApproval: true` 为受信来源的普通 hook 启用逐条内容审批，默认值为 `false`。未批准的 hook 标记为 `pendingApproval`，会话跳过该 hook 后继续。管理员 hook 免内容审批。批准记录写到 User 层 settings 顶层的 `hookTrust`，其值为小写十六进制 SHA-256 哈希数组。v2 哈希覆盖事件、matcher、处理器类型、`if`、命令、URL 或 prompt，以及超时、失败策略、HTTP 请求头和环境变量白名单等执行选项。修改这些配置或沿用 v1 批准记录时需要重新批准。 [配置分层](../../../crates/kiana-config/src/settings/layers.rs) · [信任哈希](../../../crates/kiana-policy/src/hooks/trust.rs)

技能 frontmatter 里的 `hooks` 无论 `hooksRequireApproval` 是否开启都需要逐条审批。技能激活期间，这些 hooks 会出现在 `/hooks` 面板，行首标 `技能 <name>`，并显示脚本内容和 `pendingApproval`；在面板按 Enter 同意后哈希写入 User 层 `hookTrust`，之后该技能执行期间运行。未同意时不运行；技能停用、TTL 到期或会话结束后不再运行。`context: fork` 的技能不运行附带 hooks，并在执行前提示。

### 顶层结构

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          { "type": "command", "command": "sh guard.sh", "timeout": 30, "async": false }
        ]
      }
    ]
  }
}
```

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `<EventName>` | array | 是 | 事件名；大小写不敏感（先精确匹配，再忽略大小写）。未知事件会被诊断并跳过 |
| `matcher` | string | 否 | 匹配当前事件的“主题字段”；缺省、空串、`*`、`.*` 都匹配全部 |
| `hooks` | array | 是 | 一个 matcher 组内的 handler，按声明顺序执行；空数组会产生诊断并被忽略 |

解析是逐条宽松的：未知事件、非法 matcher、缺 `hooks`、坏 handler、非法 URL、非法 `timeout` 都会产生诊断并跳过该条目，同一份 settings 里的其他 hook 照常加载。

### handler

`type` 支持 `command`、`http` 和 `prompt`，缺省为 `command`。

| 通用字段 | 类型 | 说明 |
| --- | --- | --- |
| `if` | string | 在 `PreToolUse`、`PostToolUse`、`PostToolUseFailure` 和 `PermissionRequest` 的 matcher 之后进一步匹配。使用 `ToolName` 或 `ToolName(content)`，在内容中用 `\(`、`\)` 转义括号。Bash 和 PowerShell 支持 `:*` 前缀与 `*` 通配，文件工具支持规范化路径 glob |
| `once` | bool | `true` 时，当前会话首次成功运行后停止执行该 handler。已批准的信任哈希仍可供后续会话使用 |
| `statusMessage` | string | 运行时在 TUI 底部状态栏显示“正在等钩子 `<statusMessage>`”（未配置时显示事件名），钩子结束后恢复；正常结束不会留下对话提示 |
| `enforcement` | string | `advisory`（默认）或 `enforcing`。`enforcing` 在执行或解析响应出错时阻断当前操作 |
| `onFailure` / `on_failure` | string | `warn`（默认）或 `block`。`block` 在脚本不存在/无法启动、退出码非 0 非 2、超时、输出解析失败时阻断当前操作并把原因交给模型；默认 `warn` 仍执行操作但明确提示失败（`enforcement: "enforcing"` 同样按失败阻断处理）。两种拼写同时存在时值须一致 |

### 钩子失败与启动检查

- **失败不再静默**：command 钩子脚本不存在（记作退出码 127；`sh` 和 `python3` 找不到脚本时自己返回的是 2，Kiana 会认出来，不当成“阻断”）、脚本无法启动、退出码非 0 非 2（如退出码 1）、超时被杀或输出解析失败时：
  - 终端界面（TUI）：在对话流对应步骤处显示一行警告，写清哪个事件下的哪个钩子（含命令）、为什么失败，以及“命令仍继续执行”还是“已按配置拦截本次操作并告知模型”。
  - `-p`（纯文本与 `--output-format json`）：警告写到 stderr，不改 stdout 的最终文本或结果 JSON；`--output-format stream-json` 输出里带 `{"type":"hook_notification","level":"warning",...}` 事件。
  - `stream-json` 的 `hook_notification` 消息文本包含来源、命令、失败原因与是否拦截；更细的退出码与结果类别在 `AgentSession::hook_audit_records()` 里。
- **反复失败合并**：同一个钩子（同事件、同来源、同命令）连续失败时，界面把重复警告原地合并成一行并标注“连续失败 N 次”；`-p` 的 stderr 第一次写全文，同一回合后续失败最多在回合结束补一行汇总，连续失败 20 次也不刷屏。正常运行的钩子不多出任何持久提示。
- **启动脚本检查**：会话构建钩子配置和 `/reload` 重建时，会对 command 里指向工作区/绝对路径的脚本文件做只读检查：文件不存在，或 Unix 下没有可执行权限且未通过解释器（如 `sh script.sh`）调用时，提醒会进入配置诊断（`settings_config_diagnostics()`），并在会话首次执行钩子时通过 `HookNotification` 警告投递一次，确保终端界面和 `-p` 用户看到。`sh -c '...'`、`python3 -c '...'`、`node -e '...'` 这类解释器内联代码参数不当脚本路径检查。
- **`/hooks` 最近结果**：`/hooks` 面板列出每个钩子的来源、处理器类型、命令摘要、启用状态，以及最近一次运行的结果（成功 / 拦截 / 失败类别与退出码 / 超时 / 启动失败）和耗时（毫秒或秒）；还没运行过的显示“尚未运行”。

Command handler：

| 字段 | 类型 | 必填 | 默认 | 说明 |
| --- | --- | --- | --- | --- |
| `type` | string | 否 | `"command"` | 省略或写 `"command"` |
| `command` | string | 是 | — | 交给 `/bin/sh -c`（Windows 为 `cmd /C`）执行，cwd 固定为项目根 |
| `timeout` | number | 否 | `30` | 秒，可为小数；必须 `> 0` 且 `<= 3600` |
| `async` | bool | 否 | `false` | 为 `true` 时立即返回，结果只进审计，不参与本轮决策；仅 command 支持 |
| `asyncRewake` | bool | 否 | `false` | 隐含 `async: true`。支持延后通知的事件把退出码 `2` 判为阻断时安排唤醒。待唤醒提醒最多 100 项，按事件、`tool_use_id` 和 hook 身份去重 |

要求在失败时阻断的命令同步执行。

HTTP handler：

| 字段 | 类型 | 必填 | 默认 | 说明 |
| --- | --- | --- | --- | --- |
| `type` | string | 是 | — | 必须为 `"http"` |
| `url` | string | 是 | — | 只允许 `http` / `https`；加载期做 URL 与 SSRF 校验 |
| `headers` | object | 否 | `{}` | header 名和值都必须是字符串；值中的 `$VAR` / `${VAR}` 只对 `allowedEnvVars` 生效 |
| `allowedEnvVars` | string[] | 否 | `[]` | 允许在 header 值中插值的环境变量；也接受 `allowed_env_vars` |
| `timeout` | number | 否 | `30` | 秒，可为小数；必须 `> 0` 且 `<= 3600`；覆盖整条重定向链 |

HTTP handler 同步执行，有 `if` 时先检查条件。`if`、`statusMessage` 必须是字符串，`once` 必须是布尔值。可省略这些字段，显式 `null` 会导致处理器被跳过。如果配置了 `async` 或 `asyncRewake`，即使值为 `false` 或 `null`，也会产生 `hook_config_unsupported_field`（`UNSUPPORTED_FIELD`）诊断并跳过该处理器。

HTTP hook 的全局策略来自合并后的有效 settings。

| 键 | 类型 | 语义 |
| --- | --- | --- |
| `allowedHttpHookUrls` | string[] | URL 白名单；`*` 匹配任意字符、大小写不敏感、必须整串匹配。缺省不限制；`[]` 表示全部拒绝 |
| `httpHookAllowedEnvVars` | string[] | 全局变量白名单；存在时与每个 hook 的 `allowedEnvVars` 取交集；缺省不额外限制 |

也可设置 `security.allowedHttpHookUrls` 和 `security.httpHookAllowedEnvVars`。顶层和 `security` 同时提供对应列表时，按相同的列表项取交集。管理员列表继续约束有效值。URL 白名单匹配失败时跳过请求，变量白名单控制请求头插值。

Prompt handler 用模型评估本次事件。 `prompt` 是必填指令，`$ARGUMENTS` 展开为输入 JSON。未写占位符时会把输入追加到指令末尾。 `model` 缺省选用当前会话模型，可指定其他可用模型。模型须返回含布尔值 `ok` 的 JSON，可用字符串 `reason` 解释拒绝。 `timeout` 默认 30 秒，`statusMessage` 可设置运行期间的提示。配置前请确认输入数据适合发送给该模型。 [模型执行契约](../../../crates/kiana-policy/src/hooks/prompt.rs)

```json
{
  "type": "prompt",
  "prompt": "Evaluate the submission according to the repository policy. Respond with a JSON object containing a boolean ok and an optional reason. Input: $ARGUMENTS",
  "timeout": 30
}
```

## 事件类型

当前实现有 15 个事件。 [事件元数据](../../../crates/kiana-policy/src/hooks/event.rs)

| 事件 | 触发时机 | matcher 字段 | 退出码 2 的行为 | 纯文本 stdout 的去向 |
| --- | --- | --- | --- | --- |
| `PreToolUse` | 工具执行前；hook 改写先于扩展 `tool_call` 与权限判断 | `tool_name` | 阻断工具调用，stderr 作为原因 | 只进审计（决策必须走 JSON） |
| `PostToolUse` | 工具成功执行后（扩展 `tool_result` 之前） | `tool_name` | stderr 作为模型反馈追加到工具结果，不撤销副作用 | `additionalContext`，追加到工具结果 |
| `PostToolUseFailure` | 工具执行失败后 | `tool_name` | 同上 | 同上 |
| `PermissionDenied` | 权限层拒绝工具调用后 | `tool_name` | stderr 作为模型反馈追加到拒绝原因 | 忽略 |
| `UserPromptSubmit` | 用户提交 prompt 后、发送给模型前；stdin 的 `prompt` 是技能/模板展开后的文本 | 无 | 阻止本次提交 | `additionalContext`，追加到用户消息 |
| `SessionStart` | 会话启动、绑定扩展时 | `source` | 忽略（只记警告） | `additionalContext`，进入下一次请求的 hidden context |
| `SessionEnd` | 会话关闭时（best-effort） | `reason` | 忽略（只记警告） | 忽略 |
| `Stop` | 模型准备结束回合时 | 无 | 拒绝结束回合，让模型继续工作 | 忽略 |
| `PreCompact` | 上下文压缩前 | `trigger`（`manual` / `auto`） | 手动压缩取消，自动压缩跳过 | `additionalContext`，追加到压缩指令 |
| `PostCompact` | 上下文压缩成功后 | `trigger` | 忽略（只记警告） | `additionalContext`，进入下一次请求的 hidden context |
| `ConfigChange` | 外部配置热加载应用前 | `source` | 阻止应用此次变更 | 忽略 |
| `SubagentStart` | 子代理第一次模型请求前 | `agent_type` | 记录警告 | 追加到子代理上下文 |
| `SubagentStop` | 子代理即将结束 | `agent_type` | 请求子代理继续 | 忽略 |
| `PermissionRequest` | 工具审批卡弹出前 | `tool_name` | 拒绝工具请求 | 忽略 |
| `Notification` | 向用户发出审批、空闲或后台任务提醒 | `notification_type` | 记录警告 | 忽略 |

`UserPromptSubmit` 与 `Stop` 没有 matcher 字段，始终匹配。`SubagentStop` 可携带阻断反馈让子代理重跑，最多三次，重跑期间 `stop_hook_active` 防止重入。Headless 会话的 `Notification` 结果只用于审计和诊断。

### matcher 规则

匹配对象取自事件表所列的 matcher 字段。

| matcher | 语义 |
| --- | --- |
| 缺省、空串、`*`、`.*` | 匹配全部 |
| 只含字母、数字、空格、`_`、`-`、`.`、`:` 或竖线 | 精确名匹配；竖线分隔多个名字（例如 bash 和 write）；`.` 是字面量，`mcp.foo` 不会匹配 `mcpXfoo` |
| 其它形式 | Rust `regex` 正则，例如 `^mcp__.*` |
| 非法正则 | 加载期诊断，整个 matcher 组被跳过 |

工具事件的精确名和正则默认不区分大小写，也支持 `Glob`（`find`）、`ApplyPatch`（`apply_patch`）、`WebFetch`（`web_fetch`）、`MultiEdit`（`multi_edit`）和 `NotebookEdit`（`notebook_edit`）等别名。非工具字段默认区分大小写。

## hook 输入

command hook 的 stdin 是**一行 JSON**；HTTP hook 的 POST body 是同一个 JSON。`null` 字段会被省略。

```json
{
  "session_id": "…",
  "transcript_path": "/path/to/session.jsonl",
  "cwd": "/path/to/project",
  "hook_event_name": "PreToolUse",
  "permission_mode": "default",
  "tool_name": "bash",
  "tool_use_id": "call_123",
  "tool_input": { "command": "ls" }
}
```

| 字段 | 出现的事件 | 说明 |
| --- | --- | --- |
| `session_id` | 全部 | 会话 ID |
| `transcript_path` | 有会话文件时 | 会话记录路径 |
| `cwd` | 全部 | 固定为项目根（不是调用方任意给出的值） |
| `hook_event_name` | 全部 | 事件名 |
| `permission_mode` | 权限引擎存在时 | `read-only` / `workspace` / `default` / `accept-edits` / `bypass` |
| `tool_name` | 工具事件 | 工具名 |
| `tool_use_id` | 工具事件，调用 ID 可用时 | 模型发出的工具调用 ID，用于关联同一次调用的事件 |
| `tool_input` | 工具事件 | 工具参数；`updatedInput` 会沿 hook 顺序更新这个字段 |
| `tool_response` | `PostToolUse` | 形如 `{"content": …, "details": …, "isError": false}` |
| `error` | `PostToolUseFailure` | 工具错误文本 |
| `prompt` | `UserPromptSubmit` | 用户提交的 prompt（技能/模板展开后） |
| `source` | `SessionStart`、`ConfigChange` | 会话开始原因或配置来源 |
| `file_path` | `ConfigChange` | 变更的配置文件 |
| `reason` | `SessionEnd`、`PermissionDenied` | 结束或拒绝原因 |
| `trigger` | `PreCompact`、`PostCompact` | `manual` / `auto` |
| `custom_instructions` | `PreCompact`、`PostCompact` | 压缩自定义指令（若提供） |
| `agent_id`、`agent_type` | 子代理事件及子代理的工具事件 | 子代理 ID 和类型 |
| `agent_transcript_path` | `SubagentStop` | 子代理记录路径 |
| `stop_hook_active`、`last_assistant_message` | `Stop`、`SubagentStop` | 是否正因上一次钩子继续运行，以及最后的助手消息 |
| `permission_suggestions` | `PermissionRequest` | 适用的权限建议 |
| `message`、`title`、`notification_type` | `Notification` | 通知正文、标题和类型。类型包括 `permission_prompt`、`idle_prompt` 和 `background_task_completed` |

工具事件缺少非空 `tool_name` 时，hook 执行返回错误；`PreToolUse` 对该错误 fail-closed（阻断工具调用）。

## 输出与退出码

### command hook 退出码

| 退出码 | 效果 |
| --- | --- |
| `0` | 解析 stdout：空 → 无动作；`{` 开头 → 按 JSON 契约解析；其它 → 纯文本（仅部分事件作为 `additionalContext`） |
| `2` | 对事件表中的可阻断事件表示阻断；对 `PostToolUse` / `PostToolUseFailure` / `PermissionDenied` 把 stderr 作为模型反馈；其它事件只记警告 |
| 其它数字 | 警告并提示用户（默认命令仍执行；`onFailure: "block"` 时阻断并告知模型） |
| 被信号终止 | 警告（默认命令仍执行；`onFailure: "block"` 时阻断） |
| 超时 | 警告；kill 整个进程组（Unix）；默认命令仍执行，`onFailure: "block"` 时阻断 |
| 启动失败 | 警告（默认命令仍执行；`onFailure: "block"` 时阻断） |

退出码 2 时，stdout 里如果还有 JSON，其中的 `systemMessage`、`updatedInput`、`additionalContext` 等**非决策**字段仍会应用；对会产生阻断的事件，最终决策固定为 deny，避免同一个 hook 的 deny 被计数两次。

### JSON 输出

stdout（HTTP 为响应 body）trim 后以 `{` 开头才会按 JSON 解析。语法错误、字段类型错误、非成功响应和超时默认记录警告，失败策略配置为阻断时则拒绝当前操作。

```json
{
  "continue": true,
  "stopReason": "…",
  "suppressOutput": false,
  "systemMessage": "…",
  "decision": "allow",
  "reason": "…",
  "hookSpecificOutput": {
    "hookEventName": "PreToolUse",
    "permissionDecision": "allow",
    "permissionDecisionReason": "policy passed",
    "updatedInput": { "command": "ls" },
    "additionalContext": "…",
    "retry": false
  }
}
```

| 字段 | 类型 | 作用 |
| --- | --- | --- |
| `continue` | bool | `false` 表示结束当前执行流；默认 `true` |
| `stopReason` | string | `continue: false` 时展示/返回的停止原因 |
| `suppressOutput` | bool | `true` 时隐藏 `systemMessage`；警告不受影响，始终展示 |
| `systemMessage` | string | 展示给用户的状态行 |
| `decision` | string | `approve` / `allow` / `ask` / `block` / `deny`；`approve`/`allow` 只在 `PreToolUse` 生效 |
| `reason` | string | 决策原因；多个 deny 的原因用换行拼接 |
| `hookSpecificOutput.hookEventName` | string | 必须与当前事件一致，否则该 `hookSpecificOutput` 的事件专属字段被忽略并告警 |
| `hookSpecificOutput.permissionDecision` | string | `allow` / `ask` / `deny`，仅 `PreToolUse` 使用 |
| `hookSpecificOutput.permissionDecisionReason` | string | 权限决策原因 |
| `hookSpecificOutput.updatedInput` | object | 整体替换工具参数，支持 `PreToolUse` 或 `PermissionRequest` 的 `allow` 简写决策。其它类型的值会被忽略并告警 |
| `hookSpecificOutput.decision` | string 或 object | 仅 `PermissionRequest` 使用。可返回 `"allow"` 或 `"deny"` 简写，也可返回含 `behavior` 和可选 `updatedInput`、`message` 的对象 |
| `hookSpecificOutput.additionalContext` | string | 注入上下文；仅部分事件接受（见事件表） |
| `hookSpecificOutput.retry` | bool | 仅 `PermissionDenied` 使用；`true` 时在拒绝原因后追加“可以重试一次”的提示 |

### 决策合并与顺序

- 多个 hook 的决策按 `deny > ask > allow > passthrough` 合并；`deny` 原因按执行顺序用换行拼接。
- 同一事件的 hook 串行执行，顺序为 `local` → `project` → `user` → 管理员来源，同一来源保持声明顺序。
- `updatedInput` 是**整体替换**而非 merge，并顺序传给下一个 hook 的 stdin；最终参数会先经过扩展 `tool_call` 改写，再进入权限判断。最终决策为 deny 时工具不会执行，改写参数也不会被使用。
- `permissionDecision: allow` 只能跳过权限层的 `Ask`，不能覆盖 deny 规则、灾难性命令检查或只读模式。
- `PermissionRequest` 的 `allow` 可批准当前请求并附带参数替换。`deny` 可拒绝请求并附带理由。改写结果仍受权限与沙箱约束。
- 适用上限的拒绝每轮从第 9 次起降级为 `ask` 并产生警告。强制阻断和管理员拒绝按来源与执行策略保留。`Stop` 的 `ask` 不会继续回合（否则 hook 可以无限拖住回合）。
- 递归深度上限为 5：hook 子进程的 `KIANA_HOOK_DEPTH` 是当前深度 +1，超过上限返回错误；`PreToolUse` 对该错误 fail-closed。
- `continue: false` 的消费点因事件而异：`PreToolUse` 阻断并终止 run；`UserPromptSubmit` 报错不发送；`Stop` 结束回合；`PreCompact` 取消/跳过压缩；`PostCompact` 终止当前 run（压缩已提交）；`PostToolUse` 把 `stopReason` 追加到结果并终止；`SessionStart` / `SessionEnd` / `PermissionDenied` 只记录，不改变控制流。

## 执行环境与安全

### command hook

- shell：`/bin/sh -c`（Windows `cmd /C`）。
- cwd：固定的项目根；stdin 的 `cwd` 也是项目根。
- 环境变量：先 `env_clear()`，只保留白名单 `PATH`、`HOME`、`USER`、`LOGNAME`、`SHELL`、`TMPDIR`、`TEMP`、`TMP`、`LANG`、`LANGUAGE`、`LC_ALL`、`LC_CTYPE`、`TERM`、`PWD`（以及 Windows 的 `SystemRoot`、`SYSTEMROOT`、`COMSPEC`、`PATHEXT`、`WINDIR`）；provider API key 等敏感变量**不会**继承。
- 额外注入：

| 变量 | 值 |
| --- | --- |
| `KIANA_PROJECT_DIR` | 项目根 |
| `KIANA_HOOK_EVENT` | 事件名 |
| `KIANA_HOOK_SOURCE` | `local` / `project` / `user` / `managed` / `policy` |
| `KIANA_HOOK_DEPTH` | 当前深度 + 1 |

- 输出：stdout/stderr 各自最多保留 64 KiB（保留前 64 KiB 并追加截断标记）；超时先杀进程组（Unix），再兜底杀直接子进程。
- 取消或正常关闭时尝试清理进程组。Kiana 被 `SIGKILL` 强制退出时，派生的孤儿进程可能继续运行。
- hook 本身**不在沙箱内**运行；项目/本地 hook 的项目信任是唯一供应链边界，不要在没有审查的情况下批准不受信项目。

### HTTP hook

- 方法 `POST`，默认 `Content-Type: application/json`；body 与 stdin 相同。
- `url` 只允许 `http`/`https`，不允许 URL 内嵌凭据；私网、链路本地、CGNAT、保留地址和云元数据地址（含 `169.254.169.254`、`100.100.100.200` 及元数据域名）被拒绝；**loopback（`127/8`、`::1`）显式允许**，方便本地策略服务。
- DNS 在 connect 阶段校验，防止 DNS rebinding；客户端显式禁用环境代理。
- 最多跟随 5 跳重定向；每一跳重新校验 URL/SSRF/白名单；跨源重定向会清空配置 header、丢弃 body 并转成 GET。
- header 值中的 CR/LF/NUL 会被清洗；不在 `allowedEnvVars` 里的 `$VAR` 替换为空串并告警。
- 响应 body 最多保留 64 KiB；非 2xx 只告警；2xx 的纯文本 body 会被忽略并告警（HTTP hook 必须返回 JSON）。

## 调试

### 在当前终端里看什么

在 Agent 输入 `/hooks` 查看每个钩子的配置来源、处理器类型、命令摘要、启用状态，以及最近一次运行的结果和耗时（未运行过显示“尚未运行”）。策略允许时，可在面板中切换用户和项目钩子的总开关。待批准的钩子（含技能附带的 hooks）会显示脚本内容和 `pendingApproval`，按 Enter 同意当前选中的钩子。

钩子运行期间底部状态栏会显示“正在等钩子 …”，结束后恢复。脚本缺失、退出码非 0 非 2、超时或启动失败时，警告直接出现在对话流里（重复失败合并计数）；`-p` 模式写到 stderr，`stream-json` 输出里也有 `hook_notification` 事件。

### 审计记录

会话保留最近 256 条 hook 运行记录（内存环形缓冲），包含事件、来源、handler 类型、命令/URL 摘要、结果、退出码、HTTP 状态、耗时、是否 async 与警告。嵌入宿主或 SDK 可通过 `AgentSession::hook_audit_records()` 读取；TUI 的 `/hooks` 面板直接用这些记录展示最近一次结果和耗时。

### 配置诊断

hook 配置的宽松解析诊断（未知事件、非法 matcher、坏 handler、非法 timeout、被拒绝的 URL、未受信来源被丢弃等）保存在会话的配置诊断里，可通过 `AgentSession::settings_config_diagnostics()` 读取。终端的 `/hooks` 面板也会显示已加载钩子的配置来源和禁用原因。

### 常见问题排查

| 现象 | 可能原因 | 处理 |
| --- | --- | --- |
| hook 完全不执行 | 事件名拼错、matcher 不匹配、项目未受信、策略只允许管理员来源，或设置文件变化未被会话 watcher 应用 | 修正事件名/matcher；`--approve` 或信任项目；检查设置诊断，必要时重启会话 |
| 决策没有生效 | stdout 不是以 `{` 开头的合法 JSON；字段类型不对；`hookEventName` 与当前事件不一致；在非 `PreToolUse` 事件上设置 `permissionDecision` / `updatedInput` | 用上面的“手动验证”命令检查 stdout；对照 JSON 契约 |
| 工具被意外阻断 | 某个 matcher 组以退出码 2 结束；stderr 就是原因 | 检查所有匹配的 hook；临时把 matcher 收窄 |
| 出现 `timed out` 警告 | `timeout` 太小或脚本卡住 | 调大 `timeout`（最大 3600 秒）；确认脚本不等待交互输入 |
| hook 脚本报错、路径写错或超时，但命令照样执行 | `onFailure` 默认为 `warn`（只警告不阻断） | 现在会在终端对话和 `-p` stderr 直接看到失败原因；若希望失败即不执行，给该 handler 配 `"onFailure": "block"` |
| 上下文没有注入 | 该事件不接受 `additionalContext`；纯文本 stdout 在该事件只进审计 | 改用接受上下文的事件，或使用 `hookSpecificOutput.additionalContext` |
| 修改 hooks 后不生效 | 会话的 watcher 还未应用该设置文件变化 | 等 Agent 空闲后执行 `/reload`，再用 `/hooks` 检查来源和状态 |

## 限制与排查

- **Hook 配置刷新**：会话配置 watcher 接受并应用受支持的 settings 文件变化后，会重建 hook runner。Agent 空闲时执行 `/reload` 会在原会话中重载设置、项目指令、技能、MCP 等扩展资源，并更新命令列表。重载后输入 `/hooks` 核对生效的来源。嵌入宿主可调用 `AgentSession::reload()`。
- **异步 command hook**：配置 `{"async": true}` 后，本轮不等待 hook 结果。每个 hook runner 最多同时执行 8 项并排队 32 项。队列满时，新任务不会运行，审计会记录警告。正常关闭时取消未完成的后台任务。需要延后唤醒时使用上文的 `asyncRewake`。要启用异步处理，请在配置中声明。
- **HTTP 代理**：为保证 SSRF 校验可靠，HTTP hook 显式禁用环境代理，企业代理环境下不可用。
- **Windows**：命令 shell 是 `cmd /C`，但超时杀进程组只在 Unix 实现；Windows 依赖 `kill_on_drop` 杀直接子进程，没有 job object。
- **SessionEnd 是 best-effort**：只在正常 shutdown 路径触发（reason 为 `shutdown`）；进程被强杀时不保证执行。
- **递归与 deny 上限是固定默认值**：深度 5、每轮 deny 8 次，当前没有 settings 键可调整。
- **非交互模式的 `ask`**：hook 返回 `ask` 时复用权限审批 UI；没有 UI（如 `--print`）时按拒绝处理（fail-closed）。
- **hook 不受沙箱保护**：command hook 以当前用户身份运行；请只信任你审查过的项目配置。
- 当前验证范围是 Linux x86_64；其它平台未实测。

## 相关页面

- [权限与审批](permissions.md)：`PreToolUse` 的 `allow`/`ask` 与权限引擎的交互、项目信任。
- [Skills 与扩展](skills-and-extensions.md)：技能、prompt 模板、主题与扩展/包管理。
- [CLI 参考](cli.md#kiana-import)：`kiana import` 可把其他工具的 hooks 暂存到待审核列表，不会自动启用。
