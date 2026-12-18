# 独立 Agent 能做什么，怎样与参考工具对照

2026-12-14 核对。先用 `kiana --app agent` 做好一个项目，再让不同的 Worker 复用这套执行能力。Personal PM 在自己的目录维护委托、记忆和决定。不能因为开发工具能写文件，就让所有管理会话继承写权限。

下面每行对应一个用户能观察到的结果。外部链接指向两款产品各自的说明。Kiana 一栏区分实际运行、代码检查和未测部分。本轮没有在相同任务条件下给三个产品排名，也没有要求参数名、协议字段或提示词互相兼容。

## 从用户动作到运行证据

| 用户要完成的事 | 参考资料 | Kiana 的入口 | 本轮证据与边界 |
| --- | --- | --- | --- |
| 在脚本里收取最终答案或逐条事件 | [Codex 非交互模式](https://learn.chatgpt.com/docs/non-interactive-mode) · [Claude Code CLI](https://code.claude.com/docs/en/cli-reference) | [无头输出](../user/headless.md)使用 `-p` 和 `--output-format json` 或 `stream-json` | 用真实 CLI 分别解析单个 result 和流尾 result。两种都取到预期答复。任务执行成功仍应另查退出码和检查结果 |
| 从同一段讨论试两种方案 | [Codex resume 和 fork](https://learn.chatgpt.com/docs/developer-commands?surface=cli) · [Claude Code 的 --fork-session](https://code.claude.com/docs/en/cli-reference) | [选择会话](../user/sessions.md)可用 `--session-id` 和 `--fork` | 分支收到原问题。再次打开原会话看不到分支问题。全新会话与个人管家都没有收到这两段文字。文件改动需要用工作区另外隔离 |
| 每个仓库使用自己的规则 | [AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md) · [CLAUDE.md](https://code.claude.com/docs/en/memory) | [项目指令](../user/project-instructions.md)和 `--trust-project` | 已查实际请求中的用户、父目录、项目覆盖和导入顺序。Kiana 默认可读到受信项目 Git 根以上的指令。换工具时要复核这一层 |
| 需要时才读一份操作手册 | [Codex Skills](https://learn.chatgpt.com/docs/build-skills) · [Claude Code Skills](https://code.claude.com/docs/en/skills) | 项目目录下的 [SKILL.md](../user/skills-and-extensions.md)，由 `skill` 工具按需加载 | 未信任或关闭自动发现时没有样本索引。信任项目后先发描述，审批通过且实际调用后才发正文。当前 Codex TUI 菜单不提供 Kiana 的点名技能命令 |
| 调用本机已有的服务 | [Codex MCP](https://learn.chatgpt.com/docs/extend/mcp) · [Claude Code MCP](https://code.claude.com/docs/en/mcp) | [MCP 设置](../user/mcp.md)与 `kiana mcp` | 通过 stdio 子进程调用显式配置的单个工具，下一次请求收到原工具结果。加 `--no-mcp` 或切到个人管家后，工具不在发给模型的清单中。未用生产 OAuth 账号 |
| 文件读取前应用本地规则 | [Codex Hooks](https://learn.chatgpt.com/docs/hooks) · [Claude Code Hooks](https://code.claude.com/docs/en/hooks) | [PreToolUse](../user/hooks.md) 中匹配 `read` 的命令钩子 | 同一个文件，启用前模型收到文件内容。启用后返回阻断原因，未发送文件内容。此项只测了命令钩子，未测试两个参考工具的钩子能否原样迁入 |
| 确认读写边界 | [Codex 审批与沙箱](https://learn.chatgpt.com/docs/agent-approvals-security) · [Claude Code 权限](https://code.claude.com/docs/en/permissions) | [权限模式](../user/permissions.md)与[读取工具](../user/tools.md#read) | 向已有文件直接写入收到 ReadBeforeEdit。完整读取后，工作区模式写入成功，只读模式原文不变。另有读取后变更、部分读取和作用域的 Rust 测试。本项未验证各平台 OS 沙箱 |
| 把一部分任务交给专门角色 | [Codex 子代理](https://learn.chatgpt.com/docs/agent-configuration/subagents) · [Claude Code 子代理](https://code.claude.com/docs/en/sub-agents) | [子代理](../user/subagents.md)、`--agents`、`task` 与[工作台派工](../user/agent-and-work.md) | 角色工具选择、现场规划、Worker 执行、答复和对账均有定向测试。独立 Agent 的并发工具、直接派工与现场 PM 的责任不同。尚无按任务难度统计的长期收益 |
| 换一个渠道，检查实际请求 | [Codex 配置](https://learn.chatgpt.com/docs/config-file/config-basic) · [Claude Code 模型选择](https://code.claude.com/docs/en/model-config) | [设置优先级](../user/settings.md#设置文件与优先级)、`--model` 与 `:runtime` | 以回环服务核对 Chat Completions、Responses 和 Messages 的工具与兼容选项。切换身份时重查目录。尚有内置快照与渠道默认映射，实际模型质量还需用具体任务评估 |
| 弄清哪些信息会发出去 | [Codex 配置参考](https://developers.openai.com/codex/config-reference/) · [Claude Code 监控](https://code.claude.com/docs/en/monitoring-usage) | [遥测和离线模式](../user/telemetry-and-offline.md)与 `kiana doctor` | 测试分别核对安装上报、模型请求归因头、OTLP 配置和诊断输出。离线模式允许显式模型请求，不能用作断网证明 |

## 三个容易误判的结果

另做了[一次本地模型修复代码的实测](desk-model-probe.md#同一缺陷交给本地模型)。三份初始代码相同。独立 Agent、直接派工和现场 PM 分别完成了读取、修改和运行测试，三次交付都通过额外边界检查。三者使用的是同一个 Kiana 执行引擎。不同产品间的实测仍需用同一任务、模型、权限和预算另外进行。

1. **有工具名，仍可能无法调用。** 这次技能试验关闭了交互界面。模型能发现技能，但首次调用收到“没有可用的审批界面”。在新的临时档案会话中只给 `tool:skill` 这一个工具授权后，才拿到正文。这个规则按工具名生效，会影响该次会话可见的其他技能。不要把它理解为某一份文件的单独授权。
2. **模型回答成功，磁盘可能没变。** 在读写试验里，回环模型即使拿到工具失败也会回答 DONE。判据必须同时检查工具消息和真实文件。运行 `--fork` 后做同样的检查，不能把历史分支当成独立代码分支。
3. **检查通过，执行仍可能失败。** [本地模型试验](desk-model-probe.md)中，一次项目委托已写出目标 JSON，随后的工具调用需要审批。三项文件检查通过，现场仍然拒收。复核时要同时查看 Run 终态、停机原因和验收结果。

## 从代码复查

[参考快照及其版本](research-agent-work.md#先从产品行为追到代码)中，Codex 路径相对 `reference_project/codex/codex-rs/`，Claude Code 路径相对 `reference_project/ClaudeCode/src/`。后者为非官方恢复材料，只用于发现核对点。对参考产品行为的描述以上面的官方文档为准。

| 先核对哪一步 | Codex 快照 | Claude Code 快照 | Kiana 对应处 |
| --- | --- | --- | --- |
| 会话重用与输出协议 | `exec/src/cli.rs`、`exec/src/exec_events.rs` | `cli/print.ts`、`utils/sessionRestore.ts` | [选择会话](../../../crates/kiana-coding-agent/src/app/session_selection.rs)、[最终结果](../../../crates/kiana-server/src/print_mode/result.rs) |
| 项目规则与技能装配 | `core/src/agents_md.rs`、`skills/src/selection.rs` | `utils/claudemd.ts`、`skills/loadSkillsDir.ts` | [指令加载](../../../crates/kiana-resources/src/loader/instructions.rs)、[技能索引](../../../crates/kiana-session/src/agent_session/tool_loadout.rs)、[读取正文](../../../crates/kiana-resources/src/skills/tool.rs) |
| 工具真正执行前 | `hooks/src/registry.rs`、`rmcp-client/src/stdio_handshake.rs` | `utils/hooks.ts`、`services/mcp/client.ts` | [钩子匹配](../../../crates/kiana-policy/src/hooks/matcher.rs)、[MCP 请求](../../../crates/kiana-mcp/src/client/requests.rs)、[写入前核对](../../../crates/kiana-tools/src/write.rs) |
| 新角色获得什么 | `agent-roles/src/loader.rs` | `tools/AgentTool/runAgent.ts` | [继承与启动](../../../crates/kiana-session/src/agent_session/subagent.rs)、[管理角色工具](../../../crates/kiana-session/src/agent_session/tool_policy/pm.rs) |

## 复测与下一轮比较

使用[独立 Agent 回归](../../../scripts/test_agent_baseline.mjs)和[适配器回归](../../../scripts/test_personal_desk_adapter.mjs)。按[本地复核步骤](../12-validation.md#在本地复核)准备 `KIANA_TEST_BIN`，两组脚本各自创建临时项目和回环模型，无需真实凭据。

```bash
node --test scripts/test_agent_baseline.mjs
node --test scripts/test_personal_desk_adapter.mjs
```

下一轮跨产品比较应冻结同一提交、指令、可用工具、授权、模型和上限。每个工具从一份独立副本开始，记录实际请求、完成时间、检查通过与未通过的原因、模型消耗和人工操作。某一方缺少等价接口时单列说明。除独立 Agent 外，另给 Kiana 设直接派工和现场 PM 两组，统计多出来的规划成本、阻止的错误交付和解决的依赖冲突。
