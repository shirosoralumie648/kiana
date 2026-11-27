# 权限与审批

## 现状

Kiana 的权限子系统已经是可用的原生实现，不是移植占位。`kiana-permissions` 提供 5 种模式（read-only / workspace / default / accept-edits / bypass，含 Claude Code 与 Codex 拼写别名）、`Rule` 规则模型、9 层配置合并的 `PermissionPolicy`、确定性的 `evaluate` 顺序（灾难命令地板 → Deny → 受保护路径 → 已批准 → 会话批准 → Ask → Allow → 模式默认），以及敏感文件地板与审批建议生成（`crates/kiana-permissions/src/{mode,policy,sensitive,approval,request}.rs`）。会话侧在每个工具调用前统一过权限（`crates/kiana-session/src/agent_session/tool_policy.rs`），审批卡与持久化写回（`crates/kiana-session/src/agent_session/approval.rs`）、模式到命令沙箱的映射与后端不可用 fail-closed（`crates/kiana-session/src/agent_session/setup.rs`、`core_init.rs` 默认安装 Workspace 引擎）、hook 参与（`crates/kiana-session/src/agent_session/hooks.rs`）、子 agent 收窄（`crates/kiana-session/src/subagent/permissions.rs`）、审批 broker（`crates/kiana-session/src/approval_broker.rs`）都已接通；交互侧有 `/permissions` 四 tab 面板与审批卡（`crates/kiana-interactive/src/components/permissions_dialog.rs`、`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs`）。成熟度：核心决策与审批闭环已可用于日常，最大缺口集中在 Claude Code 配置兼容（括号/glob 规则会静默失效，deny 也随之失效）、plan 模式只有只读别名没有计划审批、Codex 的 approval_policy 与 execpolicy 缺位，以及可观测性（审计只记 deny、MCP server 白黑名单未在运行时生效）。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 权限模式集合与别名 | default / acceptEdits / plan / bypassPermissions（新版本另有 auto、dontAsk 等，参照细节待确认） | sandbox_mode × approval_policy 两轴 | ✅完整 | `crates/kiana-permissions/src/mode.rs:8-77`（含 `plan`、`workspace-write`、`danger-full-access` 别名） | — | — | 保持；文档补与 CC 的模式差异 |
| 会话内切换模式 | /permissions、Shift+Tab | 启动参数/配置，无会话面板 | ✅完整 | `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:490`；`permissions_dialog.rs:1395` 模式选择与写入 scope | — | — | — |
| 模式到命令沙箱的映射 | 沙箱与权限模式相对独立（参照细节待确认） | sandbox_mode 直接驱动 | ✅完整 | `crates/kiana-session/src/agent_session/setup.rs:147-235`；`crates/kiana-sandbox/src/policy.rs:46-77`（只读/workspace 默认禁网） | — | — | 补 `sandbox.workspaceWrite.networkAccess` 显式键 |
| 默认安全基线 | default（逐次询问） | 只读沙箱 + 按需审批（参照细节待确认） | ✅完整 | `crates/kiana-session/src/agent_session/core_init.rs:184-213`（无配置时安装 Workspace 引擎） | — | — | 提供一键切到 CC default 行为的预设 |
| 显式关闭权限层 | 无同名概念 | `approval_policy=never` + 沙箱放宽 | ✅完整 | `policy.rs:912-1005`（`mode: off/disabled/none/false/0`）；`policy.rs:1048-1080` 环境变量 | — | — | 改为 `permissions.enabled: false`，避免 mode 拼写错误误关 |
| plan 模式只读探索 | plan 模式 | 只读沙箱近似 | 🟡部分 | `crates/kiana-permissions/src/mode.rs:37`（`plan` 只是 ReadOnly 别名） | P1 | S | 保留别名，另立会话 plan 状态 |
| plan 计划稿审批闭环 | ExitPlanMode 工具 + 计划批准 | 无直接对应 | ⚪stub | `crates/kiana-session/src/agent_session/plan_artifacts.rs:262-299`；`types.rs:644-666` 的 `approved` 无权限消费方 | P1 | M | 新增 ExitPlanMode 工具与审批卡，批准后退出 plan 模式 |
| 规则模型 | allow / ask / deny 字符串规则 | execpolicy prefix_rule | ✅完整 | `crates/kiana-permissions/src/policy.rs:38-134`（`Rule` 枚举） | — | — | — |
| 决策优先级 | deny > ask > allow | forbidden > prompt > allow | ✅完整 | `policy.rs:1186-1355`（`evaluate`；Approved 先于 Ask 规则） | — | — | — |
| 规则分层与优先级 | 用户/项目/本地/managed settings | config.toml + profile | ✅完整 | `crates/kiana-config/src/settings/layers.rs:70-160`（9 层）；`setup.rs:48-95` | — | — | — |
| 工具级 allow / ask / deny | `Tool`、`Tool(*)` | 无工具级，只有命令级 | ✅完整 | `policy.rs:1970-1981`（`tool_matches`）；`policy.rs:1811-1931` | — | — | — |
| Bash 精确命令 / 前缀 / 通配 | `Bash(cmd)`、`Bash(cmd:*)` | prefix_rule | ✅完整 | `policy.rs` 的 `ExactCommand` / `CommandPrefix` / `CommandWildcard`；`parse_cli_rule:1696-1771` | — | — | — |
| 精确 argv 匹配 | 无 | prefix_rule 多段 argv | ✅完整 | `policy.rs` 的 `Rule::ExactArgv`；`rule_from_settings_value` | — | — | — |
| Claude 括号语法（settings / CLI） | 原生 | 不适用 | 🟡部分 | 仅 skills 支持：`crates/kiana-resources/src/skills/activation.rs:49-130`；`policy.rs:1696-1771` 无括号分支，`Bash(npm run test:*)` 被拆成前缀 token | P0 | M | 统一成一个 parser，settings / CLI / skills 共用 |
| 路径目录前缀 + 读/写动作 | `Read(./src)`、`Edit` | 无路径规则（靠沙箱） | ✅完整 | `policy.rs:455-500`（`PathPrefix`）；`crates/kiana-permissions/src/approval.rs:123-193` | — | — | — |
| 路径 glob / 取反 / 精确文件 | gitignore 风格模式 | 无 | ❌缺失 | `policy.rs:455-500` 只做 `path_is_inside` 前缀判断 | P0 | M | 新增 `PathPattern`（`**`/`*`/`?` 与 `!` 否定），deny 规则解析失败时 fail-closed |
| 路径规则按会话 cwd 归一 | 相对路径按项目根 | 无 | 🟡部分 | `policy.rs:1696-1720` 与 `1811-1931` 直接 `PathBuf::from`，匹配时才 canonicalize，依赖进程 cwd | P1 | S | 解析规则时传入会话 cwd 展开 `~`、`./` |
| WebFetch 域名规则 | `WebFetch(domain:example.com)` | 无（网络由沙箱开关） | ❌缺失 | `crates/kiana-permissions/src/request.rs:383-402` 只有 `ActionKind::Network`，无域名匹配字段 | P1 | M | 新增 `Rule::Domain`，同时匹配虚拟 WebFetch |
| MCP 工具名规则与通配 | `mcp__srv__tool` | 无直接对应 | ✅完整 | `request.rs:383-402`；`policy.rs:1970-1981` | — | — | — |
| 工具参数级规则 `Tool(param:value)` | 部分工具支持（如 `Agent(model:opus)`） | 无 | ❌缺失 | `policy.rs:1811-1931` 只认 argv / tool / command / path / pattern，无 param 解析 | P2 | M | 通用参数匹配器，先覆盖 model、domain、permission-mode |
| 无效规则的用户可见诊断 | 启动/doctor 报错（参照细节待确认） | 解析失败报错 | 🟡部分 | `policy.rs:912-1005` 对无效值全部静默跳过，无 warning 通道 | P1 | S | 收集诊断，`/permissions` 与 doctor 展示；策略层直接报错 |
| 受保护子路径强制 Ask 且不可持久化 | 由用户/托管 deny 规则实现 | 沙箱内可写性另论（参照细节待确认） | ✅完整 | `policy.rs:1937-1953`；`policy.rs:1387-1406`（`approval_can_persist`） | — | — | — |
| 灾难命令地板 | 无硬编码地板，依赖 ask | execpolicy 可配 forbidden | ✅完整 | `policy.rs:1186-1355` 首步；`crates/kiana-session/src/agent_session/tool_policy.rs:505-526` | — | — | — |
| 敏感文件地板 | 有保护建议与 deny 规则（参照细节待确认） | 无 | ✅完整 | `crates/kiana-permissions/src/sensitive.rs:1-223`（HOME 前缀、.env、凭据、auth.json） | — | — | — |
| 网络访问控制 | 沙箱/权限组合（参照细节待确认） | `sandbox_workspace_write.network_access` | ✅完整 | `policy.rs` 的 `base_decision`（网络 Ask）；`setup.rs:147-235`；`kiana-sandbox/src/policy.rs:92-123` | — | — | 暴露显式配置键，避免只能靠模式推断 |
| shell 虚拟操作纳入路径/网络规则 | 无对应（工具级） | 无 | ✅完整 | `request.rs:105-197`（cat/重定向/curl 映射为 ReadFile/WriteFile/WebFetch） | — | — | — |
| 审批三选 | 允许一次 / 始终允许 / 拒绝 | prompt 选项 | ✅完整 | `crates/kiana-session/src/agent_session/approval.rs`；`approval_broker.rs` | — | — | — |
| 审批持久化 scope | 写入用户/项目 settings | 无持久化（参照细节待确认） | ✅完整 | `agent_session/approval.rs:456-554`（Session / Local / Project） | — | — | — |
| 审批建议规则生成 | 生成命令前缀规则 | 无 | ✅完整 | `crates/kiana-permissions/src/approval.rs:123-193`（Bash→前缀/精确，Write→PathPrefix，MCP→Tool） | — | — | — |
| 审批状态机 / TTL / 参数摘要 | 进程内，无持久状态 | 无 | ✅完整 | `crates/kiana-session/src/approval_broker.rs`（APPROVAL_POLICY_VERSION 1、TTL 600s、args_digest、first-wins） | — | — | — |
| 远程/RPC 审批 | 无 | 无 | ✅完整 | `approval_broker.rs`（`session.approveWork` / `denyWork`）；`kiana-coding-agent/src/app.rs` | — | — | — |
| 无 UI 时 Ask 的 fail-closed | `-p` 默认拒绝 | exec 非交互默认不询问 | ✅完整 | `tool_policy.rs`（no-interactive-ui 审计）；`app.rs:2403-2435`（`--yes` 仅 Print/Json） | — | — | — |
| 审批审计可读性 | 无专门权限审计（参照细节待确认） | 无 | 🟡部分 | `crates/kiana-session/src/permission_audit.rs`；`tool_policy.rs:527-546` 只记 deny，且无读取命令 | P2 | M | 记录 allow/ask/deny，提供 `/permissions audit` 读入口 |
| 子 agent 权限收窄与审批隔离 | 子 agent 独立权限（参照细节待确认） | 无等价子 agent 权限模型（参照细节待确认） | ✅完整 | `crates/kiana-session/src/subagent/permissions.rs`；`subagent/runtime.rs:1029-1130` | — | — | — |
| PreToolUse hook 参与 | hook 可 allow/deny | 无 | ✅完整 | `agent_session/hooks.rs:108-174`（allow 只跳 Ask，Deny 不被覆盖，失败 fail-closed） | — | — | — |
| PermissionDenied hook 反馈 | 有 | 无 | ✅完整 | `hooks.rs:228-239`（只作模型提示，不改 deny 结论） | — | — | — |
| Skills allowed-tools | skill frontmatter | 无 | ✅完整 | `crates/kiana-resources/src/skills/activation.rs:292-308`（只把 Ask 升级为 Allow） | — | — | — |
| MCP annotations 收紧 | 使用 annotations（参照细节待确认） | 无 | ✅完整 | `crates/kiana-resources/src/mcp_annotations.rs` | — | — | — |
| 记忆写入门 | 无对应 | 无 | ✅完整 | `crates/kiana-session/src/memory_wiring.rs`（合成 PermissionRequest，NeedsApproval→Deny） | — | — | — |
| 托管策略：禁 bypass / 仅托管规则 / 仅托管 hook | managed-settings.json | 托管配置（参照细节待确认） | 🟡部分 | `layers.rs:1109-1250`；`setup.rs:271-319`（`allowManagedHooksOnly` 目前禁用全部 hook 并诊断，无 Managed hook 源） | P1 | M | kiana-hooks 增加 Managed 来源，真正只加载托管 hook |
| MCP server 白/黑名单运行时生效 | allowedMcpServers / deniedMcpServers | 无 | 🟡部分 | `layers.rs:956-1087`（`mcp_server_decision`）与 `1109-1250`；未找到会话/MCP 注册表的运行时消费点 | P1 | M | 在 MCP 连接与 tools/list 处执行，被拒服务器给诊断 |
| 项目信任门控 Project/Local 层 | trust 对话框 | 无 | ✅完整 | `crates/kiana-config/src/trust/manager.rs`（`trust.json`）；`setup.rs:48-95` | — | — | — |
| `/permissions` 面板 | /permissions | 无面板 | ✅完整 | `permissions_dialog.rs`；`interactive_mode/commands/permissions.rs:61` | — | — | — |
| `/add-dir` 命令 | 有 | 无 | ❌缺失 | `crates/kiana-interactive/src/interactive_mode/commands/panels.rs:30` 只注册 `/permissions` | P2 | S | 增加 `/add-dir`，复用面板的 AddDirectory 回调 |
| Codex approval_policy 独立配置 | 无独立轴 | untrusted / on-failure / on-request / never | ❌缺失 | 全仓库无 `approval_policy` / `approvalPolicy` 键 | P1 | M | 新增 `permissions.approvalPolicy`，与 mode 正交 |
| Codex execpolicy `.rules` | 无 | Starlark `prefix_rule`，forbidden/prompt/allow | ❌缺失 | 无 `.rules` 加载与 Starlark 解析 | P2 | L | 先在 doctor 说明不兼容；有真实用户需求再评估 |
| `--full-auto` / `--yolo` / `--dangerously-skip-permissions` | `--dangerously-skip-permissions` | `--full-auto`、`--yolo` | 🟡部分 | 只有 `--permission-mode`（`crates/kiana-coding-agent/src/cli/args.rs:465-545`） | P2 | S | 增加别名 flag 映射到现有模式 |
| 规则变更后清除会话批准 | 无对应 | 无 | ✅完整 | `policy.rs:1040-1043`（`set_rules` → `clear_session_allow`） | — | — | — |

## 用户现在怎么配置

### 1. 配置文件与层级

按 `crates/kiana-config/src/settings/layers.rs:70-160` 的 9 层，从低到高：

| 层 | 位置 | 说明 |
|---|---|---|
| Builtin | 程序默认值 | 无文件 |
| System | `/etc/kiana/settings.json`（Windows `%ProgramData%\kiana\settings.json`） | 主机级 |
| Managed | `/etc/kiana/managed-settings.json` | 管理员策略，只从策略层读取 |
| Enterprise | `/etc/kiana/enterprise-settings.json` | 企业策略包 |
| User | `<agentDir>/settings.json`，默认 `~/.kiana/agent/settings.json`，可用 `KIANA_CODING_AGENT_DIR` 覆盖 | 用户全局 |
| Project | `<cwd>/.kiana/settings.json` | 仅项目受信时加载 |
| Local | `<cwd>/.kiana/settings.local.json` | 仅项目受信时加载；SettingsManager 本身不读 |
| CliFlag | `--permission-mode`、`--allow`、`--deny`、`--add-dir` | 覆盖文件层 |
| Session | `/permissions` 面板、审批“总是允许” | 仅当前会话 |

项目信任记录在 `<agentDir>/trust.json`（`crates/kiana-config/src/trust/manager.rs`），未受信项目跳过 Project 与 Local，防止项目用 `mode: "bypass"` 给自己授权。

### 2. JSON 字段（当前可用形态）

```json
{
  "permissions": {
    "mode": "workspace",
    "allow": ["command:git status", "tool:web_fetch", "path:/home/me/project/src"],
    "ask": ["command:npm publish"],
    "deny": ["path:/home/me/.ssh"],
    "addDirs": ["../shared-lib"],
    "rules": [
      { "decision": "deny", "argv": ["git", "push", "--force"] },
      { "decision": "ask", "path": "/home/me/project/secrets", "actions": ["read", "write"] }
    ],
    "disableBypassPermissionsMode": "disable"
  }
}
```

字段与解析入口（`crates/kiana-permissions/src/policy.rs:912-1005`）：

- `mode` / `defaultMode`：两者都接受，`mode` 优先；字符串值先按 `PermissionMode::parse` 解析，未知值落 `default`，`off`/`disabled`/`none`/`false`/`0` 显式关闭权限层。
- `allow` / `ask` / `deny`：只接受字符串数组，逐条走 `parse_cli_rule`；对象条目会被静默丢弃。
- `rules`：对象数组，必须有 `decision`（`allow` / `ask` / `deny`），然后按顺序选一种形态：`argv`（精确 argv）、`tool`（工具名）、`command`（默认前缀；`exact: true` 精确；`wildcard: true` 通配）、`path` + 可选 `actions`（`read` / `write` / `execute` 等）、`pattern`（工具名）。可选 `reason`。审批写回的规则额外带 `approved: true` 与 `origin`（`builtin` / `custom`）。
- `addDirs` / `workspaceRoots` / `additionalDirectories`：三个键都会进入可写根（`policy.rs:930-948`、`setup.rs:97-109`）。
- `disableBypassPermissionsMode` / `disable_bypass_permissions_mode`：布尔 `true` 或字符串 `"disable"` / `"true"`（`policy.rs:1412-1433`）。
- 托管键：`allowManagedPermissionRulesOnly`、`allowManagedHooksOnly`、`allowedMcpServers` / `deniedMcpServers`、`enabledMcpjsonServers` / `disabledMcpjsonServers`（`crates/kiana-config/src/settings/strict.rs:269-310`）。

### 3. 规则字符串语法（settings 的 allow/ask/deny 与 CLI 共用）

`crates/kiana-permissions/src/policy.rs:1696-1771`：

- `path:<prefix>` / `path=<prefix>` / 绝对路径形态 → `PathPrefix`，作用于 Read/Write/Execute 提取出的路径；不带 `path:` 的相对路径会被当成工具名。
- `command:<words>` / `command=` → `CommandPrefix`，只对简单命令生效；结尾带 `*` → `CommandWildcard`。
- `tool:<pattern>` / `tool=` / 裸名字 → `Tool`，支持开头 `*`、结尾 `*` 与单独 `*`。
- 含空白且不像路径 → 命令前缀；否则工具名。

当前**不支持**：`Bash(git status:*)`、`Read(src/**)`、`WebFetch(domain:example.com)`、`Agent(model:opus)`。括号只在 skills 的 `allowed-tools` 里被解析（`crates/kiana-resources/src/skills/activation.rs:49-130`）。

### 4. 环境变量

- `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE`：前者优先，空值按未设置；`off`/`disabled`/`none`/`false`/`0` 关闭权限层；未知值按 `default` 处理（`policy.rs:1048-1080`）。
- `KIANA_SANDBOX` / `KIANA_SANDBOX_POLICY`：命令沙箱后端与策略，与权限模式共同决定执行上下文（`crates/kiana-sandbox/src/lib.rs`、`setup.rs:147-235`）。

### 5. CLI 参数

`crates/kiana-coding-agent/src/cli/args.rs:465-545` 与帮助文本 `778-782`：

- `--permission-mode <read-only|workspace|default|accept-edits|bypass>`
- `--allow <rule>` / `--deny <rule>`（可重复；没有 `--ask`）
- `--add-dir <dir>`（可重复）
- `--yes/-y`：只在 `-p` / `--mode json` 下把 Ask 自动批准为 Allow once；Deny 与规则仍生效，不等同 bypass
- `--approve/-a` / `--no-approve/-na`：本次运行信任或忽略项目本地文件（`args.rs:802-803`）

### 6. 交互入口

- `/permissions`（`interactive_mode/commands/permissions.rs:61`）：Allow / Ask / Deny / Workspace 四个 tab；`m` 切模式并选择写入 User / Project / Local；可增删规则与工作区目录；Managed 与 CLI 来源只读不可删；项目未受信时 Project / Local 选项禁用（`permissions_dialog.rs`）。
- 审批卡：Allow once / Always allow（Session / Project / Local）/ Reject（可填原因）；受保护目录不提供 Always allow（`agent_session/approval.rs`、`policy.rs:1387-1406`）。
- 无 UI 时：`--yes` 给 AllowOnce，否则 Deny 并写审计 `no-interactive-ui`。
- 远程/RPC：`session.approveWork` / `denyWork`，请求 TTL 10 分钟，按 args digest 绑定（`approval_broker.rs`）。

### 7. 当前问题

1. **Claude 括号规则静默失效（最严重）**：`deny: ["Read(./.env)"]` 没有 `path:` 前缀，会被解析成工具名 `Read(./.env)`；带空格的 `Bash(npm run test:*)` 会变成前缀 token `["Bash(npm","run","test:*)"]`。规则不报错、也不匹配，用户以为 deny 生效。`policy.rs:1696-1771` 无括号分支，只有 skills 的 `activation.rs:49-130` 支持。
2. **路径 glob / 取反不支持**：`Read(src/**)`、`!` 排除写法在普通规则里无效；`PathPrefix` 只按目录前缀比较（`policy.rs:455-500`）。写成 `"path": "src/**"` 会变成一个不存在的字面前缀。
3. **相对路径规则依赖进程 cwd**：`parse_cli_rule` / `rule_from_settings_value` 直接 `PathBuf::from`，匹配时才 canonicalize；会话 cwd 与进程 cwd 不同的场景（SDK、子 agent、`--add-dir` 外的相对路径）会静默不命中。
4. **非法规则无诊断**：`permissions.rules` 缺 `decision`、`allow` 数组里放对象、语法写错都被 `filter_map` 丢弃；`/permissions` 与 doctor 都不显示。
5. **WebFetch 域名规则缺失**：`request.rs:383-402` 只给 `ActionKind::Network`，没有域名匹配；只能整工具放行。
6. **plan 模式只是只读别名**：`mode.rs:37` 把 `plan` 映射成 ReadOnly；没有 ExitPlanMode、没有计划稿审批；`SessionPlanState.approved` 只被压缩/裁剪使用（`plan_artifacts.rs:262-299`）。
7. **审计只记 deny**：`tool_policy.rs:527-546` 固定写 `decision: "deny"`，文件是 `<session>.audit.jsonl`（`permission_audit.rs`），没有读取命令，allow/ask 不可追溯。
8. **`allowManagedHooksOnly` 语义降级**：`setup.rs:271-319` 在没有 Managed hook 来源时直接禁用全部 hook 并给诊断，不是“只允许托管 hook”。
9. **MCP server 白黑名单未在运行时生效**：`layers.rs:956-1087` 有 `mcp_server_decision`，但非测试代码里找不到会话/MCP 注册表的消费点。
10. **没有 approval_policy**：审批严格程度只能由 mode 间接决定；`--full-auto`、`--yolo` 需要用 `--permission-mode` 手写。
11. **没有 `/add-dir`**：只能进 `/permissions` 面板的 Workspace tab 添加目录。
12. **默认 Workspace 比 Claude Code 默认更严格**：从 CC 迁移过来的用户会发现写文件、执行命令默认被沙箱允许/拒绝的边界不同；且 `mode: "off"` 是唯一关闭入口，容易连带关掉 managed deny。
13. **mode 的两种拼写和目录的三种拼写并存**：`mode`/`defaultMode`、`addDirs`/`workspaceRoots`/`additionalDirectories`，文档与示例不统一时容易写错。

## 建议的配置形态

原则：继续用现有 `permissions` 命名空间和 9 层合并，不新建平行系统；新增字段都是现有字段的超集，旧配置保持有效。

### 1. 统一规则语法（P0）

一个 parser 同时服务 settings 的 `allow` / `ask` / `deny`、`permissions.rules` 字符串、CLI `--allow` / `--deny` 与 skills `allowed-tools`。括号语法与现有 `path:` / `command:` / `tool:` 前缀并存：

```jsonc
{
  "permissions": {
    "allow": [
      "Bash(git status:*)",                 // 命令前缀（简单命令）
      "Read(src/**)",                       // glob 路径
      "WebFetch(domain:docs.example.com)",  // 域名
      "mcp__github__get_issue"              // MCP 工具
    ],
    "ask": ["Bash(npm publish:*)"],
    "deny": [
      "Read(~/.ssh/**)",
      "Read(.env*)",
      "Bash(rm -rf:*)"
    ],
    "rules": [
      { "decision": "deny", "argv": ["git", "push", "--force"] },
      { "decision": "ask", "path": "secrets/**", "actions": ["read", "write"] }
    ]
  }
}
```

语义映射：

- `Bash(cmd:*)` → `CommandPrefix`；`Bash(cmd *)` → `CommandWildcard`；`Bash(cmd)` → `ExactCommand`。
- `Read(...)` / `Edit(...)` / `Write(...)` / `Glob(...)` → 路径模式；`**` 跨目录、`*` 单段、`?` 单字符，支持 `!` 取反与 `//abs` / `~/` / `./` 前缀。
- `WebFetch(...)` → `Rule::Domain`，同时匹配网络工具与 shell 虚拟 WebFetch。
- `Tool(param:value)` → 通用参数匹配器，先覆盖 `Agent(model:*)`、`Bash` 的 `permission-mode` 等。
- 无法识别的括号内容不再退回工具名：策略层报错，用户/项目层记 warning 并在 `/permissions`、doctor 展示。

### 2. 新增 `permissions.approvalPolicy`（P1，与 mode 正交）

```jsonc
{
  "permissions": {
    "mode": "workspace",            // 管沙箱与默认决策
    "approvalPolicy": "on-request"  // 管何时弹审批
  }
}
```

| 值 | Codex 语义 | Kiana 目标行为 | 备注 |
|---|---|---|---|
| `untrusted` | 只自动允许只读 | 读放行，写/执行一律 Ask | 可用现有 mode default 近似 |
| `on-failure` | 沙箱内自动跑，失败后询问是否放宽重试 | 需要新的“失败→请求审批→重跑”链路 | 工作量 L，参照细节待确认 |
| `on-request` | 模型可主动请求升级 | 新增 `request_approval` 工具，默认交互模式 | 需要模型侧协议 |
| `never` | 不询问 | Ask→Deny，等价当前无 UI 行为 | 可直接映射 |

`--full-auto` 映射到 `--permission-mode workspace --approval-policy on-request`，`--yolo` 与 `--dangerously-skip-permissions` 映射到 `--permission-mode bypass`（与 Codex 不完全等价，参照细节待确认）。`--full-auto` 的精确语义待官方文档确认。

### 3. plan 模式做成真正的计划-审批闭环（P1）

```jsonc
{
  "plan": {
    "directory": ".kiana/plans",
    "requireApproval": true
  }
}
```

- 会话进入 plan 时权限为只读，但允许写 `plan.directory` 下的计划文件。
- 新增 `ExitPlanMode` 工具：把计划稿与“批准后退出 plan”的审批卡交给用户；批准时写现有 `plan-mode` 自定义条目的 `approved: true`（复用 `plan_artifacts.rs:274-299`），并恢复到进入前的 mode。
- 未批准前保持在 plan 模式；`SessionPlanState` 的 `approved` 接到权限层，而不是只给压缩用。

### 4. 审计与诊断（P1/P2）

```jsonc
{
  "permissions": {
    "strictRules": true,   // 策略层默认 true；用户/项目默认 false 但记 warning
    "audit": {
      "enabled": true,
      "dir": ".kiana/audit",
      "decisions": ["allow", "ask", "deny"],
      "retentionDays": 30
    }
  }
}
```

- 审计记录 all 决策：`{ts, session, tool, action, decision, source, mode, rule, args_digest}`，继续用 append-only JSONL 与 `kiana-json` 稳定字节（`permission_audit.rs` 已有文件锁与 `sync_data`）。
- 新增只读入口：`/permissions audit`（面板第五个 tab）或 `kiana audit --session <id>`；按 decision/tool 过滤。
- `strictRules` 让 `permissions.rules` 缺 `decision`、`allow` 里放对象、glob 非法等成为可见错误，而不是静默丢弃。

### 5. 托管策略与 MCP 名单真正生效（P1）

- `kiana-hooks` 增加 `Managed` 来源（`/etc/kiana/hooks.json` 或 managed-settings 的 `hooks`），`build_hook_runner` 在 `allowManagedHooksOnly` 下加载托管 hook，而不是禁用全部。
- 在 MCP 注册/连接与 `tools/list` 处调用 `ManagedPolicy::mcp_server_decision`；deny 服务器不连接并给出诊断，allowlist 外的服务器同样拒绝。
- `permissions.enabled: false` 取代 `mode: "off"` 作为唯一关闭入口；`mode: "off"` 保留兼容但启动时 warning，防止 managed deny 被一并关闭。

### 6. 小入口补齐（P2）

- `/add-dir`：复用 `PermissionsDialog` 的 `AddDirectoryInput` / `AddDirectoryScope` 回调，默认写 Session scope。
- `--dangerously-skip-permissions`、`--yolo`、`--full-auto` 别名。
- 规则目录三种拼写保留但文档只推荐 `additionalDirectories`（与 CC 同名），`addDirs`/`workspaceRoots` 标为别名。

## Kiana 独有能力

- **按动作生成审批建议**：Bash 的“总是允许”生成前缀或精确命令规则，Write 生成逐路径 `PathPrefix` 并带 `actions`，MCP 才生成工具级规则；全部包成 `Approved{builtin}`，自定义工具的批准不能用来批准内建工具（`crates/kiana-permissions/src/approval.rs:123-193`，含对应测试）。
- **审批 broker 的持久状态机**：append-only 自定义会话条目、10 分钟 TTL、args digest、first-wins、`ApprovedPendingExecution` 二段式执行、`session.approveWork` / `denyWork` 远程审批（`crates/kiana-session/src/approval_broker.rs`）。Claude Code 与 Codex 的审批看起来是进程内交互，没有等价的跨进程审批记录（参照细节待确认）。
- **三重安全地板先于一切规则**：灾难命令地板、敏感文件地板（`~/.ssh`、`~/.aws`、`.env`、`.netrc`、`auth.json` 等）、`.git`/`.kiana` 受保护子路径强制 Ask 且不能“总是允许”（`policy.rs:1186-1355`、`sensitive.rs`、`policy.rs:1387-1406`）。用户自定义 allow 不能覆盖。
- **`analysis_incomplete` fail-closed**：shell 有变量展开、间接执行或复杂嵌套时，所有 Allow 规则（含审批记忆）失效，只能 Deny/Ask（`request.rs:105-197`、`policy.rs` 的 `allow_rule_blocked`）。
- **子 agent 权限收窄**：`min(parent, requested)` 模式、不继承父审批、headless Ask→Deny、工具分发时重新检查 allow/deny 与 broker 绑定（`subagent/permissions.rs`、`subagent/runtime.rs:1029-1130`）。
- **MCP annotations 与模式联动**：`readOnlyHint` / `destructiveHint` / `openWorldHint` 在 Workspace/Default/AcceptEdits 下强制 Ask，destructive/openWorld 不提供持久批准（`crates/kiana-resources/src/mcp_annotations.rs`）。
- **记忆写入门**：把记忆写入合成成一条 `PermissionRequest`，`NeedsApproval` 转 `PermissionDenied`，失败关闭（`crates/kiana-session/src/memory_wiring.rs`）。
- **shell 虚拟操作纳入规则**：`cat`、`>`、`curl`/`wget`、`ls` 分别映射成 ReadFile/WriteFile/WebFetch/ListDirectory，使路径与网络规则能约束 shell 等价操作（`request.rs:105-197`）。
- **9 层配置 + 项目信任门控**：未受信项目不能加载 Project/Local，也不能给自己写 `bypass`；managed deny 跨层累加（`layers.rs`、`setup.rs:48-95`）。
- **稳定字节的 deny 审计**：`<session>.audit.jsonl` 使用 `kiana-json` 稳定序列化、独占文件锁与 `sync_data`，适合外部取证（`crates/kiana-session/src/permission_audit.rs`）。
