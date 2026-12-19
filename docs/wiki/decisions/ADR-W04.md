# ADR-W04 默认安全态与历史 TS 保真迁移

> 当前模块归属。权限模式及策略归 `kiana-policy`，MCP 内建配置和运行时归 `kiana-extensions::builtins`，无头入口归 `kiana-server`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。Workspace Trust、应用层路径防护、OS 沙箱及 MCP 启动器已有实现。`proceed-in-sandbox`、`sandbox.filesystem.denyRead` 的完整产品配置契约及按 Server 注入 `KIANA_MCP_*` 是目标语义。

## 背景与约束

长期保留 TS 移植时冻结的协议形状、事件顺序、JSON 键序及无头 stdout 帧边界。工作区中的指令文件、Hook、扩展与 MCP 配置可能引入可执行行为，项目内容的信任判定和操作权限必须各自成立。需要跨平台探测 OS 后端，并在降级时准确呈现剩余能力。依据 原 Master PRD v2.2 对应章节，仅供历史追溯 和 [架构 §4.8](../reference/ARCHITECTURE.md)。

## 架构决策

1. 产品宿主缺省采用 `proceed-in-sandbox`。用户明确配置的更严模式继续生效。工作区内的普通读写和可分析构建测试只有在应用规则允许且相关 OS 隔离实际可用时自动通过。目录越界、联网、不可分析与中高风险动作按动作送审。批准一次绑定本调用及归一化目标，持久允许需展示拟写规则并反测命中。无交互 UI 且无授权回调时结构化拒绝、保持 stdout 协议纯净。企业规则、强制 Hook、硬拒路径和凭据保护优先于 Allow、Auto 与 Bypass，`--no-sandbox` 只影响 OS 包装层。
2. 在合并项目层及激活项目指令、Hook、扩展或 MCP 前解析 Workspace Trust，未知保持未信任。信任按规范化根及当前作用域绑定，需展示将激活的真实命令、参数或 URL。拒绝和撤销丢弃尚未应用的项目授权。已有 CLI `--approve` / `--no-approve` 作为本次覆盖，PRD 的 `--trust-project` 作为产品入口目标。禁止项目配置自授权，禁止为根目录、家目录和通用临时目录授予永久信任。设置层只接收已判定的信任，企业层只可收紧。
3. `denyRead` 合并固定基线和经校验的额外路径规则，保护 `.ssh`、`.aws`、`.gnupg`、`.kube`、`.env`、私钥与宿主 Docker Socket，仍保护 `.git`、`.kiana` 的写入边界。文件工具核验规范路径、现存父目录及实际打开目标。Linux 使用 bwrap 挂载遮罩并实测 glob 动态覆盖能力，macOS 使用 Seatbelt 读限制。要求的安全属性在 Landlock 降级或 Windows 原生后端缺失时不可证明，则关闭相关自动放行，发出可诊断事件并保留应用层硬拒。
4. stdio MCP 使用与 Bash 同源的 `SandboxManager`，缺省要求 `sandbox.mcpSandboxing: true` 的能力，启动配置失败直接禁用该 Server。启动从清空环境加白名单开始。MCP 凭据根据可信 Server 身份和经批准的逐项映射，由宿主直接加入该 Server 的进程环境，禁止添加到全局环境、普通 Bash、其他 Server、日志和导出。普通工具环境在最终 spawn 合并后统一剥离凭据型 `KIANA_MCP_*`，Windows 按不区分大小写处理，显式工具参数和不沙箱启动同样经过过滤。已有两个非凭据变量 `KIANA_MCP_MAX_DIRECT_TOOLS_PER_SERVER`、`KIANA_MCP_MAX_DIRECT_SCHEMA_TOKENS` 仍由宿主读取。绑定前后核对 Server 身份和配置摘要，修改指令后重新取得信任。网络边界见 [ADR-W09](ADR-W09.md)，审计见 [ADR-W14](ADR-W14.md)。

## 备选方案与权衡

- 继续以 TS 默认 Ask 或继承环境作为行为基线，迁移成本较低，但无法同时获得日常自动执行和凭据隔离。
- 全部逐次审批增强可见性，但大量常规动作会压低审批信号质量。OS 约束与应用规则结合可缩短可信工作区的关键路径，代价是后端能力探测、跨端一致性测试以及可解释的降级状态。

## 代码落位与不变量

| 责任层 | 当前源码锚点与实施不变量 |
| --- | --- |
| 模式与权限 | `kiana-policy::PermissionMode` 当前有 `Workspace` 与 `Default` 等，`#[default]` 是 `Default`。将新缺省施加在宿主配置解析，保留历史显式模式及序列化。`PermissionEngine` 统一判断命令来源、风险、规范化路径与审批。经 `kiana-session::AgentSession::permission_evaluator` 和工具桥使用同一判定，Hook 改写后重验。 [模式](../../../crates/kiana-policy/src/mode.rs) · [权限引擎](../../../crates/kiana-policy/src/policy/mod.rs) · [会话权限门面](../../../crates/kiana-session/src/agent_session/permissions_api.rs) |
| 信任 | `kiana-config::trust` 的 `ProjectTrustStore`、`resolve_project_trusted` 与 `SettingsManager::set_project_trusted` 为准。CLI `create_project_trust_context_views` 和 `kiana-host` 的工作区加载均消费信任结果，`kiana-extensions::builtins` 的 `LoadMcpConfigOptions::project_trusted` 门控项目 Server。 [信任存储](../../../crates/kiana-config/src/trust/manager.rs) · [信任解析](../../../crates/kiana-config/src/trust/project_trust.rs) · [CLI](../../../crates/kiana-coding-agent/src/cli/project_trust.rs) · [Host](../../../crates/kiana-host/src/runtime.rs) · [MCP 配置](../../../crates/kiana-extensions/src/builtins/mcp/config.rs) |
| 物理隔离 | `kiana-sandbox::ExecutionPolicy` 负责宿主文件工具路径，`SandboxPolicy::{unreadable_paths, with_unreadable_paths}` 汇集不可读路径，`SandboxManager` 构造子进程包装。现有 `env_policy::sanitized_env` 过滤继承环境，但保留显式 `env`，因此 Server 专属凭据收口需在最终 spawn 边界补齐。MCP 从 `create_default_transport_with_sandbox` 进入 `kiana-mcp` 的 `StdioTransport`。 [路径策略](../../../crates/kiana-sandbox/src/execution_policy.rs) · [沙箱策略](../../../crates/kiana-sandbox/src/policy.rs) · [环境](../../../crates/kiana-sandbox/src/env_policy.rs) · [MCP 启动](../../../crates/kiana-extensions/src/builtins/mcp/runtime.rs) |

## 兼容性与回滚

| 受影响的 TS Parity 家族 | 迁移方式 |
| --- | --- |
| Print、JSONL、RPC 分发和事件（`print_mode_parity`、`jsonl_parity`、`rpc_dispatch_parity`、`json_event_parity`） | 保留冻结帧和序列化金样。输入夹具显式声明旧模式来验证旧语义，再用无配置启动测新默认。审批拒绝检查结构化原因，避免用全量快照掩盖安全变化。 [RPC/Print 测试](../../../crates/kiana-server/tests) |
| CLI 帮助、默认设置和信任（`cli_smoke`、`startup_project_trust`、`config_settings_cli`、`doctor_sandbox_parity`） | 明确区分 CLI 缺省、显式兼容模式和预置信任夹具。对同一仓库分别覆盖未信任、显式信任、撤销以及无头审批。更新 help/config 金样中的默认描述，同时保留 CLI 参数别名及错误类别。 [CLI 测试](../../../crates/kiana-coding-agent/tests) |
| TUI 按键、权限和无头裁决（`parity`、`permissions_integration`、`headless_permission`） | 保留按键与重复审批行为基线，显式覆盖 `Shift+Tab` 后模式可达、普通编辑无弹窗、越界触发、硬拒与无人可批准时退出。 [交互测试](../../../crates/kiana-coding-agent/tests) · [会话测试](../../../crates/kiana-session/tests/permissions_integration.rs) |
| Bash、文件读写与沙箱命令行金样（`bash`、`bash_sandbox`、`env_policy`、`platform_support`） | 继承环境/可读范围的用例改用夹具根和哑凭据，分别断言应用拒绝及真实 OS 子进程拒绝。可用后端和降级后端使用不同期望，子进程不得拿到宿主私钥或 Socket。 [工具测试](../../../crates/kiana-tools/tests) · [沙箱测试](../../../crates/kiana-sandbox/tests) |
| MCP 配置、治理、项目覆盖与协议（`mcp_governance_e2e`、`mcp_policy`、`mcp_local_scope`） | 夹具只显式授权需要的 Server，Server A、B 与 Bash 同时检查环境，确保各见各的哑凭据。授权变更的结构化拒绝另立断言，既有 stdio 帧与 JSON 格式继续逐字节对照。 [扩展测试](../../../crates/kiana-extensions/tests) |

先以干跑记录模式来源、拒绝原因和所用后端，再按宿主开启默认切换。回滚自动放行时恢复显式更严的交互策略或保留旧测试夹具模式，持续执行信任门禁、敏感路径拒绝、MCP 环境过滤和审计。降级无法证明隔离时停止受影响动作。

## 可执行验证门禁

当前回归入口，从仓库根执行。

```bash
cargo test --locked -p kiana-coding-agent --test startup_project_trust --test doctor_sandbox_parity --test headless_permission --test mcp_governance_e2e
cargo test --locked -p kiana-sandbox --test env_policy --test platform_support
cargo test --locked -p kiana-tools --test bash_sandbox
cargo test --locked -p kiana-server --test print_mode_parity --test jsonl_parity --test rpc_dispatch_parity --test json_event_parity
```

发布 G0 `SEC-01` 必须在上述现有入口新增并执行“Server A/B + Bash”“硬拒不可覆盖”“默认无配置模式”“平台降级”矩阵。使用哑凭据，验证被拦截动作零副作用且诊断可读。Linux 与 macOS 需跑真实后端，Windows 需跑支持能力与保守降级断言。
