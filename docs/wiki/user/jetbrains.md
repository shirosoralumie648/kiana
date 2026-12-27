# JetBrains IDE 接入（ACP）

本页讲什么：在 PyCharm、IntelliJ IDEA、WebStorm 等 JetBrains IDE 里，用 Agent Client Protocol（ACP）把 Kiana 接成 AI Chat 的代理，以及这条接入当前支持什么、还差什么。

## 前置条件

- 已安装 `kiana`，终端里能运行 `kiana --version` 和 `kiana --acp`（见[快速开始](getting-started.md)）。
- JetBrains IDE 的当前版本支持 ACP：打开 AI Chat，进入 **Configure ACP Agents**（配置 ACP 代理）。
- 配置里的 `command` 必须是 Kiana 可执行文件的绝对路径；JetBrains 用它在项目目录里启动 `kiana --acp`。

## 一条命令接入

```bash
kiana ide install jetbrains
```

命令读取 `~/.jetbrains/acp.json`（Windows 为 `%USERPROFILE%\.jetbrains\acp.json`），打印配置文件路径、状态（新增 / 更新 / 已配置）和将要写入的 `Kiana` 条目，确认后才写入。

| 参数 | 说明 |
| --- | --- |
| `--config <path>` | 改用指定配置文件，默认 `~/.jetbrains/acp.json` |
| `--command <path>` | 指定写进条目的 Kiana 可执行文件路径，默认当前可执行文件（`std::env::current_exe()`） |
| `--dry-run` | 只打印将要做的修改，不写文件 |
| `--yes` | 不询问确认，直接写入 |

- 交互终端会问 `确认写入？[y/N]`，回答 `y`、`yes` 或 `是` 才写；非交互（stdin 不是终端）且没给 `--yes` 时报错并以非零退出。
- 已有内容相同的 `Kiana` 条目时报告「已配置」并成功退出（幂等）。
- 文件不存在时从 `{}` 开始并创建 `.jetbrains` 目录。写入用同目录临时文件加 rename 原子替换，JSON 用 2 空格缩进、末尾换行。
- 保留 `default_mcp_settings`、其他 `agent_servers` 和其他未知顶层键。
- 文件不是合法 JSON，或 `agent_servers` 存在但不是对象时，报出文件路径和原因并拒绝写入，原文件不动。

装好后在 AI Chat 的 **Configure ACP Agents** 里应能看到 Kiana；没看到就重开一下 IDE。

### 写出的 `~/.jetbrains/acp.json`

```json
{
  "agent_servers": {
    "Kiana": {
      "command": "/home/me/.kiana/bin/kiana",
      "args": ["--acp"],
      "env": {}
    }
  }
}
```

`command` 换成你机器上 `kiana` 的绝对路径（Windows 上反斜杠要转义）。也可以把同样的 JSON 手动粘进 `~/.jetbrains/acp.json`，已有的其他 Agent 和 `default_mcp_settings` 留在原处即可。

### 撤销

```bash
kiana ide uninstall jetbrains
```

`uninstall` 只删除 `agent_servers["Kiana"]`，其他 Agent、`default_mcp_settings` 和未知键原样保留。删掉 Kiana 后如果只剩空的 `agent_servers`，文件保留为 `{"agent_servers": {}}`，不删除。文件不存在或没有 `Kiana` 条目时报告「无变化」并成功退出。同样支持 `--config <path>`、`--dry-run`、`--yes` 和确认提示；非法 JSON 同样拒绝。

## 当前能力

- 对话与流式文本；图片输入。
- 嵌入文本文件：`Resource` 文本块按 `[file: <uri>]` 前缀并入提示词。
- 工具 `edit` / `write` 的差异（diff）和文件位置（绝对路径，`line: 1`）；`apply_patch` 在解析出路径后给出位置，执行完按实际文件内容给出每个文件的差异。
- 思考摘要：`agent_thought_chunk`。
- 计划：`update_plan` 的 `plan` 与 `TodoWrite` 的 `todos` 映射为 `plan` 更新（`blocked` 按 `pending` 显示）。
- 审批弹窗带差异和文件位置，选项为「允许一次」和「拒绝」两项，含义同 Kiana 的审批。

## 限制与待办

- 会话只在当前进程：ACP 仍用内存会话，跨终端/跨进程恢复与交接还没支持。
- 斜杠命令和权限模式切换还没支持（ACP 侧没有对应入口）。
- 持久审批还没支持：只能「允许一次」或「拒绝」，没有「始终允许 / 本会话允许」。
- JetBrains 自带的 MCP 服务还没接入。
- 提交 ACP 官方 Agent 列表、JetBrains 插件评估还没做。
- 还没在真实 PyCharm、IntelliJ IDEA、WebStorm 上实机验证；发版前需要在三个产品的当前版本上各重跑一遍。在此之前 `docs/wiki/decisions/ADR-W11.md` 的 `ACP-01` 产品门禁保持 `UNVERIFIED`。

## 实机验证记录

由协调者实机验证后填写。

| IDE | 版本 | 系统 | 日期 | 结果 |
| --- | --- | --- | --- | --- |
| PyCharm | | | | |
| IntelliJ IDEA | | | | |
| WebStorm | | | | |

## 相关页面

- [VS Code 扩展与外部 IDE 集成](ide.md)
- [无头模式与三语言 SDK](headless.md#agent-client-protocolacp)
- [CLI 参考](cli.md)
- [权限与审批](permissions.md)
