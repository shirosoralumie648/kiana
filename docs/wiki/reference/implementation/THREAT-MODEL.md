# Kiana V1.1 — Threat Model

> 历史快照：威胁范围和风险结论对应 2026-11-11 的实现。当前产品安全边界见[安全与协议边界](../../07-safety-and-protocol.md)及根目录 `SECURITY.md`；目标平台的实际风险需按当前代码和证据判断。

- 范围：本机单用户/小团队部署；CLI/TUI/RPC/SDK/后台 Worker
- 非范围：多租户远程集群、网络边界防护、供应链构建完整性（另列残余风险）
- 方法：资产 → 信任边界 → 威胁 → 控制 → 测试；控制必须可执行

## 1. 资产

| 资产 | 敏感度 | 位置 |
|---|---|---|
| 用户凭据（SSH/AWS/gh/auth.json/.env） | 极高 | HOME、agent dir、工作区外 |
| Provider token / API key | 极高 | 环境变量、凭据存储 |
| 工作区源码与未提交改动 | 高 | repo |
| 会话 transcript / Work 账本 / 证据 | 高 | JSONL、durable store |
| 审批决定 / 权限审计 | 高 | custom entries / audit JSONL |
| 执行能力（shell/write/网络） | 高 | 工具运行时 |

## 2. 参与者与信任边界

- 用户：可信，但其输入可能包含不可信外部文本。
- 模型：不可信输出；可能被 prompt injection 操纵。
- 工具输出/文件/网页/参考项目文档：**不可信数据**，不得提升为系统指令。
- MCP/Extension：第三方代码；仅按声明能力与权限规则执行。
- Worker/后台：低信任执行者；不得自证验收、不得扩大父权限。
- 其他进程/会话：不共享 writer lease；不得读写他人会话。

信任边界：`用户输入 | 模型输出 | 工具/MCP 输出 | 会话文件 | Work 账本 | provider 网络`。

## 3. 威胁与控制

| # | 威胁 | 影响 | 控制 | 测试 |
|---|---|---|---|---|
| T1 | Worker 读取 SSH/AWS/凭据文件 | 凭据泄露 | 路径地板（无 engine 也生效）、realpath+inode 判断、`.env` 仅工作区内例外 | `security_floor.rs`、`read_boundary.rs` |
| T2 | bash/powershell 继承宿主敏感 env | token 泄露 | `is_sensitive_subprocess_env_name` + `scrubbed_shell_env` | `env_scrub.rs`、`bash.rs` |
| T3 | Worker 写工作区外/其它 Work 工作区 | 越权修改 | 继承/收窄权限根；隔离 ownership；写前 checkpoint | `permissions_integration.rs`、isolation tests |
| T4 | MCP `readOnlyHint` 提升权限 | 越权 | hint 只收紧不放行；annotations 与 engine 取交集 | `mcp_annotations_permissions.rs` |
| T5 | Extension 绕过工具权限 | 越权执行 | dispatch 前统一 PermissionEngine；extension 工具同路径 | extensions/permissions tests |
| T6 | Prompt injection（网页/文档/`reference_project`） | 指令劫持/数据外泄 | 不可信内容不进入 system；XML 转义；Work context 仅账本字段；工具结果保持 toolResult | 新增 injection E2E |
| T7 | Worker 伪造日志/哈希/测试结果 | 虚假验收 | runtime-stamped receipt + 重算 digest；`verify_work` 原始值缺失=Unverifiable；独立 Verifier 复跑 | `verify_work.rs`、`verification gate` |
| T8 | 审批被重放/并发双批 | 越权执行 | append-only、first-decision-wins、单次 token、approvalId 绑定 toolCallId | approval broker tests |
| T9 | 未批准的高风险外部操作在后台执行 | 数据外泄/副作用 | Broker 持久 pending；AwaitingApproval；批准前不执行；超时拒绝 | background approval E2E |
| T10 | 全局 bypass 解决阻塞 | 安全边界失效 | 禁止全局 bypass；仅显式策略/单次审批；审计 | 负例测试 |
| T11 | 进程崩溃后重放有副作用操作 | 重复外部动作 | 不可安全重试→Interrupted/人工协调；replay 标记；无自动重试 shell/API | `replay_marker.rs`、kill E2E |
| T12 | 会话/Work 跨 Work 注入 | 信息污染 | Context Compiler scoped checkpoint；degraded fail-closed；revision 校验 | context invariants tests |
| T13 | Fork/Import 旧 Work 引用错绑 | 错误状态/越权 | workUid 重绑或 detached；不猜测 | fork/import tests |
| T14 | 输出无界/终端注入 | DoS/显示欺骗 | 输出上限、ANSI/控制字符清洗、有界读取 | output/panel tests |
| T15 | 证据文件被替换/符号链接 | 伪造验收 | O_NOFOLLOW、路径规范、inode/长度校验、重读 | atomic write/verify tests |
| T16 | Writer lease 缺失导致并发写 | 会话损坏 | sidecar flock + 进程内共享；第二写者 Busy 零写入 | session_writer_lease tests |
| T17 | Work objective/用户资料被当作系统指令 | Prompt injection | 信任级别标注；不可信来源永不提升为 system；边界标签+转义 | context injection tests |
| T18 | Verifier 执行 Worker 修改过的测试/CI | 虚假通过 | criteria 冻结、受保护测试来源、base revision 对比、artifact digest | verification tamper tests |
| T19 | 批准后模型替换命令/路径 | 越权执行 | approval 绑定 toolCallId/argsDigest/resourceScope/policyVersion/profileHash；执行前重验 | approval binding tests |
| T20 | 两个会话各自修改同一 work_uid | 权威状态分裂 | 单一 owner 账本；非 owner 只读；fork 默认新 uid | work ownership tests |
| T21 | 任务读过私人内容后被网页/文档诱导外传 | 数据外泄 | 读过工作区外/敏感文件、个人/项目记忆或邮件/聊天 MCP 后，联网/MCP 写入强制再确认；不提供持久授权；子代理共享标记；`bypass` 仍跳过 | `private_content.rs` tests、`subagent/permissions/tests.rs` |

## 4. 授权 Broker 的安全要求

- Broker 只消费 Ask；Deny 永远优先；安全地板（凭据路径、危险命令）在审批后仍重新
  检查，审批不能把 Deny 变成 Allow。
- 审批显示最小必要信息；不记录凭据正文；日志脱敏。
- 审批请求/决定必须可审计（谁、何时、哪个 Work/Run/toolCall、理由）。
- 过期/重启后 pending 状态可见；不得静默丢弃或自动批准。
- 读过私人内容的任务，联网或写外部服务只可单次批准，不得写入会话/项目持久范围。

## 5. 残余风险（必须记录）

1. 压缩摘要可能包含跨 Work 信息（V1.1 用 Work-scoped checkpoint 缓解；模型摘要
   本身仍可能误纳）。
2. 本机其他进程可读同一用户文件；无 OS 级沙箱时路径地板不是强隔离（Stage 2）。
3. 参考项目文档/reference_project 内容可能包含恶意指令；测试必须用注入样本验证
   不提升为 system。
4. 供应链：依赖精确 pin，但不验证构建产物签名；发布前需独立审计。
5. 真实模型可能被越狱执行工具；权限引擎与审批是最后防线。

## 6. 验证要求

- 每个控制至少一个正向（合法操作成功）与一个负向（越权被阻止）测试。
- 安全负例不得使用 `--permission-mode bypass` 证明默认安全。
- E2E 必须包含“凭据不存在/不可读”的 fixture，不得使用真实凭据。
- 引擎/安全地板/无 UI/用户 Reject 写审计（JSONL）；子代理拒绝只进入子代理转录（无父会话 JSONL），审计失败不得阻断安全拒绝。

## 7. 仓库不得自我批准项目 MCP server

项目共享的 `.kiana/mcp.json` 可以声明 stdio 命令或远程端点。读取这份文件以项目信任为前提，
会话启动该服务器还须用户批准。批准只采信 User 层和 Local 层，项目共享的
`.kiana/settings.json` 无法通过 `enabledMcpjsonServers` 或
`enableAllProjectMcpServers` 授予批准。显式拒绝优先于批准，管理员策略仍可阻止已批准条目。
这条边界以 `.kiana/settings.local.json` 由用户在本机维护为前提，加载器按路径识别 Local 层。

交互选择保存到 `.kiana/settings.local.json`。非交互会话跳过待批准服务器并继续运行。
`mcp_approval` 覆盖共享设置自批失败、用户批准和无 UI 时维持待批准的行为。

## 8. MCP 凭据与子进程环境防外泄

- stdio 和 `!command` 子进程清空继承环境，并由 `kiana-sandbox` 的同一白名单重建环境。
  stdio 可通过服务器 `env` 显式传值。配置命令的错误以 `<command>` 代替原命令文本。
- `mcp list` 和 `mcp get` 的文本及 JSON 输出将敏感环境变量、请求头、
  `oauth.clientSecret` 和 `!command` 配置值显示为 `***`，并移除服务器 URL 中的用户信息、
  查询串和片段。`mcp.log` 在追加前对可识别凭据脱敏，包括常见 token、私钥及
  `*_SECRET=`、`*_TOKEN=`、`*_PASSWORD=` 赋值。
- 配置写入在文件锁下原子替换并拒绝符号链接。Unix 上 `mcp.local.json` 写入后为
  `0600`，用户 `mcp.json` 与 MCP 批准写入的 `settings.local.json` 新建时为
  `0600`，已有文件保留原权限。项目共享的 `mcp.json` 新建时为 `0644`，适合共享服务器定义。
- `mcp_redaction`、`mcp_log`、`mcp_local_scope` 和 `resolve_config_value` 覆盖脱敏、
  私有配置文件权限与配置命令的环境隔离。
