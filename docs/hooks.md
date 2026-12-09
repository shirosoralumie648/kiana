# Hooks

Hook 是在会话事件发生时由 Kiana 调用的处理器。把配置写入 settings 的 `hooks` 对象，以事件名为键。每个事件包含一组可选的 `matcher` 和一个处理器数组。

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          {
            "type": "command",
            "command": "cat > /dev/null",
            "statusMessage": "Checking changes"
          }
        ]
      }
    ]
  }
}
```

此 Unix 示例会在 `edit` 或 `write` 调用前执行。命令处理器从 stdin 读取事件 JSON，HTTP 处理器通过 POST 接收同样的 JSON。各来源按 local、project、user、managed 顺序执行。

## matcher

- 缺省、空串、`*` 和 `.*` 匹配该事件的所有输入。没有 matcher 字段的事件始终匹配。
- 工具事件的精确名称和正则均默认不区分大小写，`Edit|Write` 与 `edit|write` 等效。工具别名也可用于精确名称和正则，例如 `Glob` 对应 `find`、`ApplyPatch` 对应 `apply_patch`、`WebFetch` 对应 `web_fetch`、`MultiEdit` 对应 `multi_edit`、`NotebookEdit` 对应 `notebook_edit`。
- 用 `|` 分隔多个精确名称。包含正则语法的表达式（如 `^(Edit|Write)$`、`^mcp__.*`）按 Rust 正则匹配。对 `source`、`reason` 或 `agent_type` 等非工具字段，默认区分大小写。
- 无效正则会跳过该 matcher 组。未知事件、字段和处理器类型会生成带配置位置的诊断，其他有效配置仍可加载。

## 事件矩阵

| 事件 | matcher 字段 | 退出码 2 | 额外上下文 |
|---|---|---|---|
| `PreToolUse` | `tool_name` | 阻止工具调用 | JSON `additionalContext` |
| `PostToolUse` | `tool_name` | 向模型反馈 stderr | JSON 或纯文本 stdout |
| `PostToolUseFailure` | `tool_name` | 向模型反馈 stderr | JSON 或纯文本 stdout |
| `PermissionDenied` | `tool_name` | 向模型反馈 stderr | — |
| `UserPromptSubmit` | — | 阻止提交 | JSON 或纯文本 stdout |
| `SessionStart` | `source` | 记录警告 | JSON 或纯文本 stdout |
| `SessionEnd` | `reason` | 记录警告 | — |
| `Stop` | — | 请求模型继续当前回合 | — |
| `PreCompact` | `trigger` | 阻止压缩 | JSON 或纯文本 stdout |
| `PostCompact` | `trigger` | 记录警告 | JSON 或纯文本 stdout |
| `ConfigChange` | `source` | 在可阻止的配置层拒绝外部变更 | — |
| `SubagentStart` | `agent_type` | 记录警告 | JSON 或纯文本 stdout |
| `SubagentStop` | `agent_type` | 带反馈重新运行子代理 | — |
| `PermissionRequest` | `tool_name` | 否决审批 | — |
| `Notification` | `notification_type` | 记录警告 | — |

`Notification` 的类型包括 `permission_prompt`、`idle_prompt` 和 `background_task_completed`。在 headless 会话中，通知结果只用于审计和诊断，回合或审批结果继续按原流程处理。

## HookInput

每次调用都有 `session_id`、`cwd` 和 `hook_event_name`。其余字段在值可用且适用于事件时出现。

| 字段 | 类型 | 用途 |
|---|---|---|
| `session_id` | 字符串 | 会话 ID |
| `transcript_path` | 字符串 | 会话记录路径 |
| `cwd` | 字符串 | 项目工作目录 |
| `hook_event_name` | 字符串 | 上表中的事件名 |
| `permission_mode` | 字符串 | 当前权限模式 |
| `agent_id`、`agent_type` | 字符串 | 子代理标识与类型 |
| `tool_name` | 字符串 | 工具名称 |
| `tool_use_id` | 字符串 | 模型发出的工具调用 ID，用于关联同一次调用的工具事件 |
| `tool_input` | JSON | 当前工具输入，可由前面的 hook 改写 |
| `tool_response` | JSON | 成功工具调用的结果 |
| `error` | 字符串 | 失败工具调用的错误 |
| `prompt` | 字符串 | 用户提交的原始输入 |
| `source` | 字符串 | 会话启动原因或配置变更来源 |
| `reason` | 字符串 | 会话结束或权限拒绝原因 |
| `trigger` | 字符串 | 压缩由 `manual` 或 `auto` 触发 |
| `custom_instructions` | 字符串 | 压缩的自定义指令 |
| `file_path` | 字符串 | 热加载检测到的配置文件 |
| `stop_hook_active` | 布尔值 | 当前停止流程是否已被 hook 拦过 |
| `last_assistant_message` | 字符串 | 停止前最后一条助手消息 |
| `agent_transcript_path` | 字符串 | 子代理记录路径 |
| `message`、`title` | 字符串 | 通知正文与标题 |
| `notification_type` | 字符串 | 通知类型 |
| `permission_suggestions` | JSON | 权限层提供的审批建议 |

## 返回值与处理器字段

- 退出码 `0` 表示成功。命令可输出结构化 JSON，例如 `hookSpecificOutput.additionalContext`。上表标为支持纯文本的事件也接受 stdout 文本作为附加上下文。HTTP 处理器从成功响应正文读取同类输出。
- 退出码 `2` 按事件解释，阻止或反馈时使用 stderr 作为理由。其他非零退出码、超时和无效响应默认记为警告。可配置 `"enforcement": "enforcing"` 或 `"on_failure": "block"`，在执行或响应出错时拒绝当前操作。
- `PreToolUse` 和 `PermissionRequest` 可以拒绝、允许或替换工具参数。Kiana 的权限拒绝规则与沙箱限制仍适用。
- 命令、HTTP 和 prompt 处理器均支持 `if`、`once` 和 `statusMessage`。在 `PreToolUse`、`PostToolUse`、`PostToolUseFailure` 和 `PermissionRequest` 上，`if` 在事件 matcher 之后过滤。用 `ToolName` 检查工具名，或用 `ToolName(content)` 检查内容。`Bash` 和 `PowerShell` 支持子命令前缀，`Edit`、`Write`、`Read` 和 `ApplyPatch` 支持规范化路径 glob。
- `once: true` 让处理器在首次成功完成后停止运行。已批准的信任哈希仍保存在用户设置，下次会话可以沿用批准。
- `statusMessage` 可在运行期间显示于 TUI 状态区。
- HTTP 处理器同步执行。有 `if` 时，仅在条件满足后发送请求。HTTP 的 `if` 和 `statusMessage` 必须是字符串，`once` 必须是布尔值。省略这些字段即可使用默认行为，填写 `null` 会报错并跳过该处理器。HTTP 处理器中出现 `async` 或 `asyncRewake` 时也会报错并跳过处理器，即使值是 `false` 或 `null`。
- 命令处理器可用 `async: true` 在后台执行，完成后写入审计。`asyncRewake: true` 可在后台命令以退出码 `2` 结束时唤醒会话。待唤醒提醒最多保留 100 项，并按事件、`tool_use_id` 和 hook 身份去重。要求失败时拒绝的命令同步执行。
- `type: "prompt"` 接受 `prompt` 模板、`model` 和 `timeout`。执行时用输入 JSON 替换 `$ARGUMENTS`，无占位符时把 JSON 附在模板末尾。模型默认沿用会话模型。返回 `{"ok": true}` 表示通过，返回 `{"ok": false, "reason": "..."}` 时，当前事件决定是阻止操作、向模型反馈还是记录警告。格式错误或超时按照处理器的失败策略处理。

## 来源、开关与审批

- project 和 local hook 依赖项目来源信任。用户全局配置来自 user settings，System、Managed、Enterprise 三个管理员层统一映射为 managed。Managed hook 免内容审批。
- 普通设置中的 `disableAllHooks: true` 禁用 user、project、local hook。普通层按 user、project、local 递增优先级解析。策略层的 `disableAllHooks: true` 生效时，managed hook 也禁用。
- 策略启用 `allowManagedHooksOnly` 后，只运行 managed hook。
- `hooksRequireApproval: true` 为来自受信来源的普通 hook 启用逐条内容审批。默认值为 `false`。未批准的 hook 记为 `pendingApproval` 并跳过，headless 会话可继续。
- `hookTrust` 位于 user settings 顶层，是小写十六进制 SHA-256 哈希数组。当前哈希格式为 v2，覆盖事件、matcher、处理器类型、`if`、命令/URL/prompt 原文以及影响执行的选项（如超时、失败策略、HTTP 请求头与环境变量白名单）。修改这些配置或沿用 v1 的批准时，需要重新批准该 hook。
- 交互式 `/hooks` 提供已配置处理器的只读列表。全局开关与批准哈希由 settings 控制。

## 子代理与进程生命周期

子代理继承会话的 hook 配置。其工具事件带有子代理身份和对应的 `tool_use_id`。`SubagentStart` 可以为首轮请求提供附加上下文。`SubagentStop` 的阻塞反馈可以请求重新运行，最多重跑三次，重跑期间设置 `stop_hook_active` 防止重入。

取消或正常关闭时，命令运行器会尝试清理进程组。Kiana 自身被 `SIGKILL` 强制退出时无法执行清理，hook 派生的孤儿子进程可能继续运行。
