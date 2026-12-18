# 维护者文档索引

本目录用于贡献者和代码维护者。产品行为以对应主题页、源码、协议和验证记录为准。本页列出每份维护手册的适用范围和维护责任。

| 页面 | 用途 | 主要维护责任 |
| --- | --- | --- |
| [新人导览](onboarding.md) | 仓库结构、主要入口、构建与贡献前检查 | 仓库维护者、架构维护者 |
| [代码阅读指南](code-reading-guide.md) | 按功能路径追踪 crate、类型与状态变更 | 对应功能模块维护者 |
| [执行路径深入说明](execution-deep-dive.md) | Agent 请求、工具执行、Work 委派与收尾 | `kiana-agent-core`、`kiana-session`、`kiana-tools` |
| [调试指南](debugging.md) | 日志、诊断、协议与常见故障定位 | `kiana-coding-agent`、`kiana-server`、`kiana-telemetry` |
| [常见陷阱](common-pitfalls.md) | 容易破坏兼容、安全、持久化或跨平台行为的实现细节 | 由相关代码所有者随修复同步维护 |
| [注释标准](comment-standards.md) | 注释的职责、事实来源、过时标记和更新要求 | 仓库维护者、代码评审者 |

代码改动影响行为或架构时，同时更新[对应主题页](../00-README.md)和验证证据。此处的阅读建议不能替代当前实现核对。
