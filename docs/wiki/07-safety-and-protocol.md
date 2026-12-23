# 安全与协议边界

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 项目信任、工具权限、审批、进程沙箱、本机 UI 桥接和外部接口边界 |
| 负责维护者 | `kiana-config/src/trust`、`kiana-policy`、`kiana-sandbox`、`kiana-session` 与 `kiana-protocol` 模块维护者 |
| 最后核对 | 2026-12-23（源码核对） |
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

首次打开含待信任资源的项目时，交互终端会按默认信任设置展示确认。可以查看涉及的项目设置、
扩展及 MCP 等资源，然后选择信任范围。非交互启动没有已保存的决定且需要询问时，按不信任处理。
在 Agent 标签运行 `/trust` 可以核对或更改决定，并按新范围重载资源。命令行的
`--trust-project`、`--no-trust-project` 只覆盖本次启动。详见[项目信任](user/permissions.md#项目信任)。
从 Work 首次切到 Agent 时，未获信任的项目资源保持关闭，可在 Agent 中用 `/trust` 核对。

涉及环境变量、MCP servers、Hooks、扩展、项目指令或 provider URL 的改动要检查其来源、信任层级、合并顺序和运行时环境传递。

## 用户审批

权限引擎默认启用，标准会话使用 `workspace`。五种模式决定规则未给出结论时如何处理工具请求。

| 模式 | 默认行为 |
| --- | --- |
| `workspace` | 放行工作区内可确认的读写与命令。越界、无法充分分析的命令、网络和 MCP 按规则询问 |
| `accept-edits` | 自动放行工作区内的普通编辑。命令、网络和区外写入先询问 |
| `read-only` | 放行工作区读取、通过只读分类的内建 Bash、内建网页查询和计划工具。普通写入及 MCP 被拒绝 |
| `default` | 一般读取直接放行。写入、命令、网络和 MCP 先询问 |
| `bypass` | 大部分工具调用不再询问。显式拒绝和有效沙箱策略仍适用 |

- 需要批准的操作应有可读请求并绑定唯一调用身份。
- 批准后才可执行对应的具体操作；不能扩大到同一轮未授权的其他参数。
- 拒绝、超时、取消和审批存储错误都应保持未执行状态。
- Work 中的批准需要与 Work UID、Run、执行者和工具请求关联。
- 审批记录中的 approved 计数只证明用户允许，不证明工具已成功执行。

原生终端展示待决请求并收集用户选择。批准决定由 Kiana 后端验证与记录。可安全复用的调用可在卡片上
授予本会话许可。命令按核准的前缀或当前目录中的完整命令匹配，文件操作按工具和目标匹配。
`/permissions` 可查看或撤销会话许可，切换权限档位或结束会话会清除记录。详见
[终端审批](user/permissions.md#在终端批准和重跑)与[会话规则](../../crates/kiana-policy/src/policy/session_rules.rs)。

## Sandbox 选择和降级

沙箱可使用 `read-only`、`workspace-write` 或 `danger-full-access`。自动模式按会话解析，
标准工作区模式使用 `workspace-write`，只读权限把执行策略限制为 `read-only`。权限允许的
操作还要通过有效的路径和网络约束。受保护凭据路径以及不同后端的读取范围见[沙箱指南](user/sandbox.md)。

Linux 自动选择优先使用 bubblewrap，其次是 Landlock。Linux 后端使用 seccomp 限制相关系统调用，
禁网策略限制网络套接字创建。macOS 使用 Seatbelt 和会话私有临时目录。Windows 原生 relay
使用 Job Object 管理子进程生命周期和退出状态。原生 Windows 需要 OS 沙箱时会拒绝执行，
可在 WSL2 使用 Linux 后端，WSL1 的隔离请求会被拒绝。

受管网络代理由支持隔离网络的 Linux bubblewrap 后端提供。宿主配置代理规则时，子进程限于经代理
核准的网络请求。后端不支持时拒绝该启动。普通沙箱的网络开关用来选择禁网或允许网络，受管代理另由宿主接入。
参见 [ADR-W09](decisions/ADR-W09.md)。

原生 Agent 中可识别的沙箱拦截会显示重跑审批。卡片上的「在沙箱外重跑这一次」只对原命令放宽
标出的联网或写入限制，其余约束继续有效。用户明确批准后，后端复核请求和当前策略再执行。
如果此前的操作可能已经生效，先核对结果再决定是否重跑。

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
| [Host 控制协议 v3](reference/control-protocol-v3.md) | `kiana-host`、`kiana-server::v3_control`、`kiana-session-core::work_protocol` | 客户端先协商版本及 `read`、`control`、`administer` 能力，再按方法和资源授权。审批绑定请求和状态版本，事件以序号和水位恢复 |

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
