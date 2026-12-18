# 安全与协议边界

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 项目信任、工具权限、审批、进程沙箱、本机 UI 桥接和外部接口边界 |
| 负责维护者 | `kiana-config/src/trust`、`kiana-policy`、`kiana-sandbox`、`kiana-session` 与 `kiana-protocol` 模块维护者 |
| 最后核对 | 2026-12-13 |
| 权威性 | 本页概述当前安全链路。具体协议字段和规则以代码中的类型、校验与版本定义为准 |

## 安全决策的责任分层

```text
项目与资源信任
  → 工具可见性与角色限制
  → PreToolUse / policy 决策
  → 用户审批（若需要）
  → 工作区边界与 provenance 复核
  → sandbox 创建子进程
  → 工具运行、回执与审计
```

这几步由不同模块拥有，不能把前端按钮、策略判定和系统沙箱当成同一安全控制。

| 责任 | 所有者 | 应观察的信息 |
| --- | --- | --- |
| 项目信任 | `kiana-config/src/trust/` | 项目路径、信任记录和被允许加载的项目资源 |
| 工具调用授权 | `kiana-policy/`、`kiana-session/agent_session/tool_policy.rs` | 工具身份、最终参数、规则结论、Hook 结果 |
| 显式批准 | `kiana-session/agent_session/approval.rs`、`approval_broker/` | 请求、所属会话/Work/Run、用户决定、过期/取消 |
| 进程隔离 | `kiana-sandbox/` 与 `kiana-tools` 执行器 | 后端、受限路径、网络权限、降级诊断和退出结果 |
| 文件来源与恢复 | `kiana-session/`、`kiana-core` 存储 | 执行前版本、变更归属、检查点和恢复结论 |

授权应针对 Hook 与扩展最终改写后的参数。策略批准仅说明操作可以执行，不表示命令成功。工具成功也不等于 Work 验收通过。

## 项目信任和资源加载

启动时从用户/工作区设置和项目目录载入资源。未信任的项目不能通过仓库里的配置替换用户授权、凭据或全局行为。项目级 Skills、提示词、命令、扩展等具体加载条件应在 `kiana-resources`、`kiana-config::trust` 和资源加载路径核对。

涉及环境变量、MCP servers、Hooks、扩展、项目指令或 provider URL 的改动要检查其来源、信任层级、合并顺序和运行时环境传递。

## 用户审批

- 需要批准的操作应有可读请求并绑定唯一调用身份。
- 批准后才可执行对应的具体操作；不能扩大到同一轮未授权的其他参数。
- 拒绝、超时、取消和审批存储错误都应保持未执行状态。
- Work 中的批准需要与 Work UID、Run、执行者和工具请求关联。
- 审批记录中的 approved 计数只证明用户允许，不证明工具已成功执行。

原生终端展示待决请求并收集用户选择。批准决定由 Kiana 后端验证与记录。查看和定位不会授权执行。

## Sandbox 选择和降级

`kiana-sandbox` 提供平台相关的进程隔离，Linux 使用可用的 bubblewrap 或 Landlock 路径，macOS 使用 Seatbelt。能力不相同时要记录执行的实际后端和限制。可用条件、降级规则和 fail-closed 状态需以目标平台具体实现为准，不能将一种平台的本地验收推为全平台安全结论。

修改 shell 工具时应同时核对命令构造、cwd、环境、输入输出限制、取消、超时、审批绑定、sandbox rules 与 provenance 记录。修改文件工具时核对路径归一化、符号链接、竞态、防止越界和部分写失败。

## 原生终端与可选客户端

默认 Agent 和 Work 会话在进程内通过 Kiana RPC 交换事件，不打开外部客户端监听端口。团队终端在本机使用 DeskClient。`/web` 由独立的本机访问控制保护。

仅在会话视图显式启用 `KIANA_TERMINAL_CLIENT=external` 时，`kiana-coding-agent/src/codex_ui/mod.rs` 为每个客户端进程生成短期认证 token，绑定 loopback WebSocket。Token 通过子进程环境变量交给 Codex 客户端，服务端在 handshake 验证。Codex 子进程使用临时 `CODEX_HOME`，Kiana session 仍由 Kiana 持有。

桥接消息不应包含长期 provider secrets。不得放宽监听范围到非回环接口，也不得将 token 写入日志、会话记录或 UI 可查询的运行账本。

## 协议边界

| 接口 | 主要类型/所有者 | 用途 |
| --- | --- | --- |
| Kiana headless `stream-json` | `kiana-protocol`、`kiana-server` | CLI 子进程、SDK 和宿主工具回调 |
| 可选外部客户端适配 | `kiana-coding-agent/src/codex_ui/` | 仅在显式启用时使用受认证的本机 WebSocket |
| MCP | `kiana-mcp` 与 `kiana-extensions` | 对外工具服务器连接、协议和认证 |
| ACP | `kiana-host`、`kiana-server` | 编辑器与 Agent 之间的 Agent Client Protocol |
| Local HTTP Host | `kiana-host` | 回环控制面接口及其 workspace/session 身份校验 |

协议变更需要列出 client/server 版本、身份验证方式、消息长度/超时、未知字段处理、状态恢复和兼容旧客户端的策略。不要把 app-server 协议和 Kiana SDK 的 `stream-json` 协议混称为一个接口。

## 安全评审清单

- [ ] 不可信项目的内容不能改变可信凭据、权限或安全设置。
- [ ] 最终工具参数经过授权复核，UI/协议字段不能伪造批准。
- [ ] 用户决定绑定正确的工具请求、会话、工作和运行。
- [ ] 取消、超时、拒绝、持久化错误不会继续执行受保护副作用。
- [ ] 子进程只获得必要的路径、环境和网络能力，降级可观察。
- [ ] loopback token 不离开本地桥接，不写入持久日志。
- [ ] 协议解析、路径、Origin、密钥、远程主机身份与版本有负向覆盖。
- [ ] 安全声明附带平台、提交和实际执行后端证据。
