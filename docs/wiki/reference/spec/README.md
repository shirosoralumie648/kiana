# TypeScript 移植规格索引

本目录保存 TypeScript 移植期形成的模块级规格、差异记录和阶段进度材料。它们用于解释来源、帮助理解历史实现和定位迁移约束。它们不构成当前发布状态或产品功能承诺。

判断当前行为时，依次查看当前的[架构与 crate 所有权](../../03-architecture.md)、对应的产品或协议主题页、源码和测试。若历史规格与当前代码、协议 schema、迁移定义或明确接受的架构决定冲突，以当前定义为准，并在改动时更新本目录页面的历史注记。

本目录保留原始移植文档的路径、命令与引用，它们描述的是当时的参考仓库和工作区快照。绝对本机路径不保证存在，历史命令也不应直接对当前工作树执行。将这些材料用于追溯时，应先定位到当前 Wiki 页面和源码入口，再确认行为。

## 按领域查找

| 领域 | 页面 |
| --- | --- |
| 原生 Agent、Codemode 与扩展 | [agent-codemode](agent-codemode.md) |
| 模型 API 与认证 | [ai-core](ai-core.md)、[AI 认证](ai-auth.md)、[Anthropic/OpenAI API](ai-api-anthropic-openai.md)、[其他模型 API](ai-api-other.md) |
| CLI、会话与资源 | [CLI](ca-cli.md)、[Session](ca-session.md)、[Resources](ca-resources.md) |
| 模型和设置 | [Config 与 models](ca-config-models.md) |
| 扩展和内建扩展 | [Extensions](ca-extensions.md)、[built-in extensions](ca-builtin-extensions.md) |
| 交互和终端组件 | [Interactive mode](ca-interactive-mode.md)、[interactive components](ca-interactive-components.md)、[TUI core](tui-core.md)、[TUI text](tui-text.md)、[TUI components](tui-components.md) |
| RPC、Print 与会话工具 | [RPC/Print](ca-rpc-print.md)、[tools and compaction](ca-tools-compaction-export.md) |
| Chord、Durable 与评测 | [Chord core](chord-core.md)、[Chord REST](chord-rest.md)、[Durable harness](durable-harness.md)、[Durable REST](durable-rest.md)、[evaluation and durable testing](env-evals-durable-testing.md) |
| 设计与差异追踪 | [Extension runtime](design-extension-runtime.md) 及其风险、RQuickJS 与 JS shim 附页、[差距审计](GAPS.md)、[进度快照](PROGRESS.md) |
| 遥测与 MCP | [telemetry-mcp](telemetry-mcp.md) |

这些页面沿用形成时的包名、文件名、任务编号和统计信息。它们可能把计划写成现在时，也可能引用未实现的入口。必须按历史材料解读，不能直接复制其状态或路径作为新功能的验收结论。
