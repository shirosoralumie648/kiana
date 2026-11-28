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

缺省 matcher 匹配该事件的所有输入。具体匹配字段见下表，多个模式可用 `|` 分隔。命令处理器读取 stdin 上的 JSON，HTTP 处理器接收 JSON POST 请求。各来源按 local、project、user、managed 顺序执行。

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
- 退出码 `2` 按事件解释，阻止或反馈时使用 stderr 作为理由。其他非零退出码、超时和无效响应产生诊断或警告，通常沿原流程继续。
- `PreToolUse` 和 `PermissionRequest` 可以拒绝、允许或替换工具参数。Kiana 的权限拒绝规则与沙箱限制仍适用。
- `if` 在事件 matcher 之后过滤。用工具名匹配任意工具。内容匹配支持 `Bash`、`PowerShell` 的子命令前缀，以及 `Edit`、`Write`、`Read`、`ApplyPatch` 的规范化路径 glob。
- `once: true` 在 hook 成功执行或成功启动后台执行后消耗本次注册。对应的信任哈希仍保存在用户设置，下次会话可以沿用批准。
- `asyncRewake: true` 把命令放到后台。退出码 `2` 可通过 system reminder 唤醒会话。待处理队列最多 100 项，并按事件、`tool_use_id` 和 hook 身份去重。普通 `async` 命令在后台运行，完成后写入审计。
- `statusMessage` 在运行期间显示于 TUI 状态区，由完成事件清理。
- `type: "prompt"` 接受 `prompt` 模板、`model` 和 `timeout`。执行时用输入 JSON 替换 `$ARGUMENTS`，无占位符时把 JSON 附在模板末尾。模型默认沿用会话模型，返回 `{"ok": true}` 表示通过，返回 `{"ok": false, "reason": "..."}` 表示拒绝。格式错误或超时按警告处理。

## 来源、开关与审批

- project 和 local hook 依赖项目来源信任。用户全局配置来自 user settings，System、Managed、Enterprise 三个管理员层统一映射为 managed。Managed hook 免内容审批。
- 普通设置中的 `disableAllHooks: true` 禁用 user、project、local hook。普通层按 user、project、local 递增优先级解析。任一策略层设置 `disableAllHooks: true` 时，managed hook 也禁用，TUI 开关由策略锁定。
- 策略启用 `allowManagedHooksOnly` 后，只运行 managed hook。交互面板显示 managed-only 提示与可见的 managed 项。
- `hooksRequireApproval: true` 为来自受信来源的普通 hook 启用逐条内容审批。默认值为 `false`。未批准的 hook 记为 `pendingApproval` 并跳过，headless 会话可继续。
- `hookTrust` 存在 user settings 顶层，是小写十六进制 SHA-256 哈希数组。v1 的哈希输入是用 Kiana JSON 序列化的对象，按顺序包含 `v`（整数 `1`）、`event`、`matcher`、`type`、`if`、`payload`。缺省 matcher 和条件用 `null`，缺省类型用 `command`。payload 使用原始命令、URL 或 prompt 文本。变更这些字段会生成新的哈希。旧设置缺省为空信任集合。
- 交互式 `/hooks` 可以查看处理器、批准待审哈希和修改 user settings 的全局开关。批准与开关均原子写入 user settings，JSON 末尾没有换行。写入成功后，当前会话随即使用新的 hook 配置。

## 子代理与进程生命周期

子代理继承会话的 hook 配置。其工具事件带有子代理身份和对应的 `tool_use_id`。`SubagentStart` 可以为首轮请求提供附加上下文。`SubagentStop` 的阻塞反馈可以请求重新运行，最多重跑三次，重跑期间设置 `stop_hook_active` 防止重入。

取消或正常关闭时，命令运行器会尝试清理进程组。Kiana 自身被 `SIGKILL` 强制退出时无法执行清理，hook 派生的孤儿子进程可能继续运行。
