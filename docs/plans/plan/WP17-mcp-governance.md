# WP17 MCP 治理：本机作用域、项目批准、凭据脱敏、instructions 与 allow/deny

> 目标一句话：把 MCP 的「三层配置（全局 / 项目 / 本机）→ 项目 server 批准 → 管理员 allow/deny 策略 → 每次工具调用」这条治理链在 Kiana 里打通，并把凭据脱敏、server instructions 注入、原子落盘与 OAuth 参数补齐；每一项都有可直接执行的验收命令。
>
> 上游审计：`/tmp/kplan/feature-gap/12-mcp.md`（61 个子特性，41 个已完备）。本 WP 覆盖其中 P1 的六项：私密 local 作用域、项目 server 批准、敏感值脱敏、server instructions 进系统提示、企业策略真正生效、配置原子写。审计里「已完备」的部分（连接、工具暴露、OAuth 存储与刷新、resources、日志轮转）本 WP 不改。
>
> 工作方式（按用户要求）：设计只写到「可验收 + 可抄」的程度；实现时以 `## 可抄来源` 的路径为准，先抄结构再按 Kiana 约束改造，不重新发明。

## 目标与范围（含明确不做的内容）

### 做

1. **`mcp.local.json` 第三作用域**：`<agentDir>/mcp.local.json`，顶层以**规范化的项目绝对路径**分键，值形状与 `mcp.json` 相同（`{"mcpServers": {...}}`）。合并优先级 global → project（仅在项目受信任时）→ local；local 条目是**完整条目**（可含 `env`、`headers`、`oauth.clientSecret`），同名时整条替换下层条目（不像项目层只允许 3 个覆盖键）。local 由用户私有，永远读取（不做信任门禁）；其他项目的键**完全不解析**；写回时其他项目键的键与值保持不变（允许按 `kiana-json` 规范格式整体重排，**不承诺逐字节保留**），`mcpServers` 之外的顶层键原样保留。
2. **项目 server 批准**：新增 `permissions.enableAllProjectMcpServers` 严格 schema；批准状态只从 **User + Local** 两个 settings 层读取（排除 Project 层，防止仓库自我批准），判定顺序 `denied > approved > pending`；交互会话首次启动弹一次选择（批准 / 全部批准 / 拒绝），写回 `.kiana/settings.local.json` 的 `permissions.*`；非交互会话 **fail-closed**（保持 pending、不连接、不阻塞会话）。
3. **策略生效**：`ManagedPolicy::mcp_server_decision`（已实现、零运行时消费者）接到四个点——配置加载、`mcp list`、`mcp login`、每次工具调用。`/mcp` 菜单与 `mcp list` 显示 `blocked by policy: <rule.label()>`；allow 与 deny 冲突按 deny 处理并输出诊断。现有 `mcp_server_decision` 只返回枚举，新增 `mcp_server_decision_with_reason`（返回 `McpServerDecision` + `McpServerDecisionReason`：`Rule(label)` / `AllowlistEmpty` / `DenyUnparsable` / `AllowlistNoMatch`），否则 `blockedBy` 与 `blocked by policy: <label>` 无从生成。
4. **凭据脱敏**：`mcp list`（人类与 `--json`）对敏感 env/header 名、所有 `!command` 值、`oauth.clientSecret` 显示 `***`；URL 去掉 userinfo / query / fragment / 尾斜杠；`ConfigValueError::ShellCommand` 的 Display 不再回显完整命令；`mcp.log` 落盘前调用 `kiana_core::artifact_store::redact_secrets`；`!command` 解析子进程用 `env_clear` + 白名单。`redact_secrets` 需新增 env 前缀式赋值模式（`*_SECRET=` / `*_TOKEN=` / `*_PASSWORD=`），现有 `credential_assignment` 的 `\b` 匹配不到 `MY_SECRET=hunter2`。
5. **server instructions 进系统提示**：给 `BeforeAgentStartEventResult` 加 `systemPromptSections: Option<IndexMap<String, Option<String>>>`（camelCase；`null` 表示删除该 key），在两条 dispatch 路径（native handler 与 JS handler）合并；MCP 的 `BeforeAgentStart` 处理器把 `render_servers_section` 的结果放进 `MCP_SERVERS_SECTION`。**删除必须先从共享 options 里移除 key**：JS 侧 `delete currentOptions.sections[key]`（不能写 `null`），Rust 侧合并时 `None` 走 `remove`——最终 `systemPromptOptions` 会被反序列化成 `NormalizedBuildSystemPromptOptions`（`sections: IndexMap<String, String>`），残留 `null` 会直接 `InvalidResult`。`render_servers_section` 已实现并有测试，本 WP 只做契约与接线。
6. **原子写与锁**：新增 `kiana-config::atomic_file::write_atomic`（同目录临时文件 + `sync_all` + `rename` + 父目录 fsync + 拒绝符号链接 + 显式 mode），`mcp.json` / `mcp.local.json` / `trust.json` 的写入改为「`acquire_lock_sync_with_retry` → 读 → 改 → 原子写」。mode 策略：`mcp.local.json` 与 `settings.local.json` 强制 `0600`（含把旧版本留下的 `0644` 收紧）；`<agentDir>/mcp.json` 与 `trust.json` 保留原 mode、新建 `0600`；`<cwd>/.kiana/mcp.json` 是仓库共享文件，保留原 mode、新建 `0644`（`NamedTempFile` 默认 0600，必须显式放宽）。
7. **CLI**：`--scope user|project|local`；`-l/--local` 保留为「写项目共享文件」的 deprecated 别名并打印迁移警告；`--transport stdio|http`；`mcp get <name>`；`--help` 只在第一个 `--` 之前拦截（`mcp add x -- cmd --help` 必须把 `--help` 传给子进程）；`mcp list --json` 改走 `kiana-json` 并新增 `approval` / `policy` / `blockedBy` 字段与稳定退出码。
8. **OAuth 参数**：`mcp login` 增加 `--oauth-scope`、`--oauth-callback-url`、`--oauth-auth-server-metadata-url`，仅对本次登录生效（不写盘）；底层 `McpOAuthSettings` 已支持这三个字段，只是 CLI 没透传。

### 不做（明确排除）

- `mcp serve`（把 Kiana 自身暴露成 MCP server）——独立工作包，依赖 control-plane 协议（WP21）。
- `mcp add-json`（整段 JSON 注入）——等 `--scope` 稳定后再评估。
- `mcp approve` / `mcp deny` 子命令——批准只走交互 UI 或用户手动编辑 settings；命令行批量批准会绕过「用户看过 server 定义」这一前提。
- 策略热重载语义（文件变更后多久生效）——由 WP03 的配置重载统一决定；本 WP 只保证「会话启动时读取 + 每次工具调用用会话内快照复核」，并文档化这一点。
- agent frontmatter 的 `mcpServers` 字段——归 WP12（Work/多 agent）。
- MCP resources 的 subscribe / prompts 治理、elicitation 审批——审计里标为 P2，另开。
- 启动超时调优（保持 `DEFAULT_STARTUP_WAIT_MS = 10_000`），本 WP 只处理超时时的状态展示与日志脱敏。
- managed / enterprise 策略文件的**发现与层加载**——已由 `kiana-config` 的层机制实现，本 WP 只消费 `MergedConfig::policy()`。

## 动态 Work 衔接补丁（2026-11-28）

按 [ROADMAP.md](../ROADMAP.md)，WP17 后置至 **阶段 A2**，最晚在 `WP21` 前收口。以下运行时设计遵循[动态 Work 调研 §3.6、§4.4](../../research/work-dynamic-architecture-survey.md)，兼容既有 WP17 治理 AC。

1. **运行时托管有界活跃集（`MemTool`）**。MCP 工具规模较大时，由 Rust 运行时的 `ToolActiveSet` 托管检索与淘汰，固定在途和显式选中的工具，在预算内按近用性淘汰，避免依赖弱模型自主清理。
2. **Prompt Cache / KV-Cache 分桶稳定**。优先更新可变区 shortlist 和逻辑驻留，桶内复用原生 `tools` 数组的顺序与定义，避免逐轮变化击穿前缀缓存。确需切桶时按确定性顺序序列化，记录切桶原因、首个变化位置与缓存指标。每次 dispatch 都由 `ManagedPolicy` 复核，已生效的授权撤销即时拦截调用。
3. **保留原始 MCP ID**。别名或签名整合（如 `ToolScope`）须经适配器校验，并保留原始 MCP server/tool ID，供 WP17 策略匹配与审计追溯。

## 现状（证据）

以下每一条都在当前工作树（`integration-hardening`，`83b10bd`）上用 `sed`/`grep` 亲自核对过；`agent_session` 已拆成目录模块，旧行号已刷新。

### 作用域与合并

- `crates/kiana-builtin-extensions/src/mcp/config.rs:99` `pub enum McpServerScope { Global, Project, Extension }`——**没有 Local 变体**。
- `config.rs:566` `pub fn load_mcp_config(options: &LoadMcpConfigOptions) -> LoadedMcpConfig`：只读 `<agentDir>/mcp.json`，项目受信任时才读 `<cwd>/.kiana/mcp.json`（`:152` 的 `LoadMcpConfigOptions { agent_dir, cwd, project_trusted }`，`scope` 字段在 `:123`）。
- `config.rs:92` `const OVERRIDE_KEYS: [&str; 3] = ["enabled", "exposure", "toolExposure"]`——项目层只能覆盖这三个键，其余键被忽略并产生诊断。
- 全仓 `grep -rn 'mcp\.local' crates --include='*.rs'` 零命中；`docs/guide/mcp.md:24-32` 的「配置文件与作用域」表只有全局/项目两行（扩展 `scope` 另见 `:54`/`:140`）。
- 写盘：`config.rs:607`（更新条目）、`:676`（新增条目）、`:736`（`edit_mcp_servers`），最终都落到 `config.rs:796` 的 `fs::write(path, format!("{body}\n"))`——直接截断原文件；`config.rs:63-74` 的模块文档自述「没有临时文件 + rename、没有文件锁」。

### 项目批准

- `crates/kiana-config/src/settings/strict.rs:240` 起的 `permissions` 对象包含 `:260 enabledMcpjsonServers`、`:264 disabledMcpjsonServers`、`:269 allowedMcpServers`、`:274 deniedMcpServers`；**`enableAllProjectMcpServers` 不存在**（全仓 grep 零命中）。
- `crates/kiana-config/src/settings/layers.rs:222-226` 把上述四个数组键设为 `ArrayMergeMode::ConcatDedup`。
- 这四个键只有类型与合并规则，没有运行时消费者：`enabled/disabledMcpjsonServers` 在非测试代码里除合并键声明（`layers.rs:222-223`）外零读取；`allowed/deniedMcpServers` 会被 `ManagedPolicy::from_value`（`layers.rs:999`）解析，但 `mcp_server_decision` 的非测试调用者为零（`grep -rn 'mcp_server_decision' crates` 只命中 `layers.rs` 内联单测与 `tests/config_layers.rs`）。所以 settings 里写了批准或策略都不会生效。
- `.kiana/settings.local.json` 的读写基础设施已就绪：`crates/kiana-config/src/settings/permissions.rs:31 local_settings_path`、`:40 read_permissions_file`、`:91 update_permissions_file`（拒绝符号链接 → `acquire_lock_sync_with_retry` → 读 → 改 → `kiana_json::js_object::stringify_pretty` → 原子写；`write_settings_atomic` 自身不加锁、不 fsync 父目录）。

### 管理员策略（已实现，未接线）

- `crates/kiana-config/src/settings/layers.rs:826` `McpServerRule`（`server_name` / `server_command` / `server_url` 通配，`:876 matches`、`:907 label`——label 依次取服务器名、命令 join、URL，兜底 `<empty>`）、`:936 McpServerDecision { Allowed, Denied, Unspecified }`、`:947 ManagedPolicyConflict`、`:956 ManagedPolicy`。
- `layers.rs:1059 mcp_server_decision`：deny（含 `deny_all_mcp_servers`）优先 → 空 allowlist 全部拒绝 → 未配置 allowlist 返回 `Unspecified`；`:1090 conflicts` 报告 allow/deny 同时命中的规则。**返回值只有枚举**，不告诉调用方命中了哪条规则、也没有 `rule.label()` 出口——`blockedBy` 与 `blocked by policy: <label>` 需要新增带原因的查询（见 S3）。
- `ManagedPolicy::from_layers`（`layers.rs:976`）只收集 `source.is_policy_source()`（`:136`）的层；deny 在 `apply` 阶段合并**所有**层的条目——所以「allowlist 只来自 managed、deny 从所有层合并」这条语义已经成立。
- 非测试消费者为零：只有 `crates/kiana-config/src/index.rs:46-49` 的再导出、`layers.rs` 内联单测（`managed_*` 系列）与 `crates/kiana-config/tests/config_layers.rs:130-233` 的测试；`kiana-builtin-extensions` 里零引用。

### 凭据

- `crates/kiana-core/src/artifact_store.rs:494` `SECRET_PATTERNS`、`:522 pub fn redact_secrets(content: &str) -> (String, bool)`：7 条模式（PEM 私钥、`AKIA[0-9A-Z]{16}`、`sk-…{16,}`、`ghp_…{20,}`、`xox[baprs]-…`、`Bearer <20+>`、`(?i)\b(password|passwd|secret|token|api[_-]?key)\s*[:=]\s*…{6,}`）→ `[REDACTED:<kind>]`；`kiana-core/src/output_budget.rs:207` 已在预览/工件路径上使用它。注意 `credential_assignment` 要求键名前是 `\b`，`MY_SECRET=hunter2` 这类前缀式 env 名不会命中（`_` 与 `S` 之间没有边界），需要新增一条 env 赋值模式（AC20）。
- `crates/kiana-builtin-extensions/src/mcp/cli.rs:260 describe_transport` 原样返回 `url` 或 `command + args`；`:1238` `mcp list --json` 直接 `serde_json::to_string_pretty`。
- `crates/kiana-config/src/resolve_config_value.rs:928 impl Display for ConfigValueError` 的 `ShellCommand` 分支（`:931-937`）在 `:936` 含 `: {command}`——错误信息会带出整条命令（含可能写在命令里的 token）。
- `resolve_config_value.rs:389 spawn_sync_command` 没有 `env_clear`，继承完整父进程环境。
- `crates/kiana-mcp/src/transports/stdio.rs:174 DEFAULT_ENV_ALLOWLIST`、`:197 is_sensitive_env_name`、`:207 is_default_allowed_env_name`、`:218 StdioEnvPolicy`、`:234 sanitized_env`——策略已存在，但只作用于 MCP stdio transport，`kiana-config` 的 `!command` 路径用不到（`kiana-config` 不依赖 `kiana-mcp`）。
- `crates/kiana-builtin-extensions/src/mcp/log.rs:195 McpServerLog`、`:215 write` 只做 5 MiB 轮转（`:55 MAX_LOG_BYTES`）；模块文档 `:40-43` 只自述「不转义、不清洗」，全文件没有任何 `redact_secrets` 调用——凭据脱敏需要新加。

### server instructions / 系统提示

- `crates/kiana-builtin-extensions/src/mcp/index.rs:609 pub fn render_servers_section(&[McpServerListing]) -> Option<String>` 已完整实现：只列「启用且有 codemode/deferred 工具」的服务器（`:538 has_indirect_tools`）、`locale_compare` 排序、4096 UTF-16 预算、每台 250 字符截断补 `…`、空列表返回 `None`。测试在 `crates/kiana-builtin-extensions/tests/mcp_extension.rs:54-140`（`lists_servers_…` / `shortens_descriptions_…` / `leaves_out_the_last_servers_…`）。
- `index.rs:4113` 的 `ExtensionEventKind::BeforeAgentStart` 处理器在 `:4130` 直接 `no_result()`；`:4121-4129` 的注释把缺口写清楚了：TS 写 `event.systemPromptOptions.sections["mcp_servers"]`，而 native handler 的结果类型只有 `message` / `systemPrompt`。
- `crates/kiana-ext-api/src/events.rs:3494-3501` `BeforeAgentStartEventResult { message, system_prompt }`，`#[serde(rename_all = "camelCase")]`。
- `crates/kiana-ext-api/src/system_prompt.rs:85 BuildSystemPromptOptions`、`:112 sections: Option<IndexMap<String, String>>`、`:155 NormalizedBuildSystemPromptOptions.sections: IndexMap<String, String>`；`sections` 的下游消费者在 `crates/kiana-session/src/agent_session/tool_loadout.rs:439/467/483/529`。
- `crates/kiana-extensions/js/dispatch.js:780-857 emitBeforeAgentStart` 是 native 与 JS 两条路径的**唯一合并点**：它持有共享 `currentOptions`，逐 handler 处理 `handlerResult.message` 与 `handlerResult.systemPrompt`（`:841` 覆盖 `currentOptions`，`:845-849` 写 `forceSystemPrompt`），`:856` 返回 `{ messages, systemPromptOptions: currentOptions }`。Rust 侧入口 `crates/kiana-extensions/src/runner/dispatch.rs:1709 emit_before_agent_start`，结果在 `:1783` 反序列化为 `NormalizedBuildSystemPromptOptions`。
- 文档已提前承诺：`docs/guide/mcp.md:80` 与 `:222` 写着 description / instructions 会出现在系统提示的 MCP 小节——实现缺失，属于「文档先行」。

### CLI 与 OAuth

- `cli.rs:628` `if command == "help" || args.iter().any(|arg| arg == "--help" || arg == "-h")`——`mcp add x -- cmd --help` 会被当成请求帮助。
- `cli.rs:303 option_alias` 只有 `-l` → `--local`；`:813 add` 的已知选项列表里没有 `--scope` / `--transport`。
- `:224 ServerReport`（`name, scope, source, override_, enabled, exposure, transport, state, tools, toolExposure, resources, error`）、`:248 scope_string`（Project→`project`，Extension→`extension`，其余→`global`）。
- `:1489 login`：先连接、只处理 `NeedsAuth`、支持取消；`crates/kiana-builtin-extensions/src/mcp/oauth.rs:1761-1774 McpSignInOptions`、`:1790 sign_in_mcp_server`、`:138-154 McpOAuthSettings`（`callback_url` / `scope` / `auth_server_metadata_url` 在 `:146`/`:148`/`:154`）都已支持，CLI 帮助只列了 `--oauth-client-id/secret/callback-port/client-name`（`cli.rs:142-148`），三者未透传。
- `crates/kiana-core/src/mcp_servers.rs:216-238 McpOAuthConfig` 已含 `scope` / `callback_url` / `auth_server_metadata_url`，JSON 键为 `clientSecret` / `callbackUrl` / `authServerMetadataUrl`。
- `--no-mcp` 已存在：`crates/kiana-coding-agent/src/cli/args.rs:584`、帮助文本 `:786`，实现方式是把 `"mcp"` 放进 `disabled_builtin_extensions`（`crates/kiana-coding-agent/src/app.rs:2229-2233`）。

### 依赖边

- `crates/kiana-mcp/Cargo.toml:22` `kiana-json`、`:43` `kiana-sandbox`——已依赖 sandbox，但 `ARCHITECTURE.md:102-147` §2.2 的边清单漏写这条（`:144` 仍写 `kiana-sandbox -> （无）`）。
- `crates/kiana-config/Cargo.toml:20-25`：`kiana-ai, kiana-core, kiana-session-core, kiana-agent-core, kiana-tui, kiana-json`——**不依赖 `kiana-sandbox`**。
- `crates/kiana-sandbox/Cargo.toml:10-15` 没有 workspace 依赖（叶子 crate，只依赖 tokio/thiserror，unix 下加 libc）；`crates/kiana-sandbox/src/spawn.rs:100` 已有 `env_clear` 语义可对齐。
- 唯一依赖 `kiana-mcp` 的 crate 是 `crates/kiana-builtin-extensions`（`Cargo.toml:36`）；它同时已依赖 `kiana-config`（`Cargo.toml:28`），所以批准与策略接线不需要新增 crate 边。

## 可抄来源

路径均相对 `/home/ctyun/code/kiana/reference_project`；许可按各仓库 `LICENSE` 原文记录（ClaudeCode 没有 LICENSE 文件，记为「无」）。**许可只记录，不作为取舍依据**：能抄就抄，抄结构、按 Kiana 约束改造。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/services/mcp/config.ts:88-131` `writeMcpjsonFile` | 无 | 原子写：`stat` 旧文件取 mode → 同目录临时文件 `*.tmp.<pid>.<ts>` → `writeFile` + `datasync` → 关闭 → 已存在文件 `chmod` 回原 mode（新建 `0o644`）→ `rename`（注释明确「用原路径 rename、不跟随符号链接」）；失败 `unlink` 临时文件 | async → 同步 Rust：`NamedTempFile::new_in(parent)` + `write_all` + `sync_all` + `set_permissions` + `persist`；补父目录 fsync、拒绝符号链接与非普通文件；**此函数没有 0600**（0600 见下一行） | `crates/kiana-config/src/atomic_file.rs` |
| `ClaudeCode/src/utils/config.ts:1134-1141`、`:1312-1319`（mode 在 `:1139`/`:1317`） | 无 | `writeFileSyncAndFlush_DEPRECATED(..., { mode: 0o600 })`；注释「mode only applies to new files」 | 只抄「新建私密文件用 0600」的意图。Kiana 的 `write_atomic` 把传入的 mode 作为**最终**权限：`mcp.local.json` / `settings.local.json` 强制 `0600`（含把旧版本留下的 0644 收紧）；settings/trust 不传 mode 时保留原 mode | 同上 |
| `codex/codex-rs/utils/path-utils/src/lib.rs:156-174` `write_atomically` | Apache-2.0 | 同步 Rust 原子写：`NamedTempFile::new_in(parent)` → `write_all` → `keep` → `TempPath` → `std::fs::rename`；注释解释 Windows 上为何不用 `persist`（`MoveFileExW` 不允许重叠读者） | 比 ClaudeCode 更贴近 Kiana 的实现骨架；Kiana 另需 `sync_all`、权限设置与父目录 fsync，并按平台选择 rename 策略 | `crates/kiana-config/src/atomic_file.rs` |
| `codex/codex-rs/core/src/config/edit.rs:770-800` `apply_blocking` / `:783 resolve_symlink_write_paths` | Apache-2.0 | 写配置前解析符号链接写入路径，避免写到链接目标 | 只参考「先解析 symlink 再决定写哪个路径」的结构；Kiana 已决定**拒绝**符号链接（更严格），不复用其「跟随后写真实路径」行为 | `crates/kiana-config/src/atomic_file.rs` |
| `ClaudeCode/src/services/mcp/config.ts:62` `getEnterpriseMcpFilePath` | 无 | enterprise 配置文件路径语义 | 只抄路径优先级语义，层加载交给 WP01/WP03，本 WP 只消费 `ManagedPolicy`（`is_policy_source` 已覆盖 System/Managed/Enterprise） | `crates/kiana-config/src/mcp_governance.rs`（诊断文案） |
| `ClaudeCode/src/services/mcp/config.ts:69-86` `addScopeToServers` | 无 | 给每条 server 标注 `scope`，用于列表与批准判定 | `scope` 已存在（`config.rs:123`），只补 `Local` 与「被 local 覆盖时原 source 记入 `override_`」 | `crates/kiana-builtin-extensions/src/mcp/config.rs` |
| `ClaudeCode/src/services/mcp/config.ts:364-415` `isMcpServerDenied` | 无 | deny 规则判定（按名 / 按 command / 按 URL 通配） | 不抄判定实现：Kiana `ManagedPolicy::mcp_server_decision` 已实现且更严格（deny_all、空 allowlist、冲突）；只抄「deny 优先于 allow」的调用顺序 | 复用 `crates/kiana-config/src/settings/layers.rs:1059` |
| `ClaudeCode/src/services/mcp/config.ts:417-510` `isMcpServerAllowedByPolicy` | 无 | allowlist 只来自企业/托管层，未配置时返回 undefined（=不限制） | 语义与 `ManagedPolicy::from_layers`（只收 policy source）一致；抄的是「未配置 ≠ 拒绝、配置为空 = 全拒」这两种状态的区分 | 复用 `layers.rs:1059` |
| `ClaudeCode/src/services/mcp/config.ts:536-555` `filterMcpServersByPolicy` | 无 | 在**加载后、连接前**统一过滤，而不是各调用点各判一次 | 落成 `McpGovernance::filter(entries)`，加载、`mcp list`、`mcp login` 共用；工具调用再用同一快照复核 | `crates/kiana-config/src/mcp_governance.rs` + `mcp/index.rs:3546` |
| `ClaudeCode/src/services/mcp/config.ts:888-1032` `getMcpConfigsByScope` | 无 | local 作用域从「全局文件 + 按项目路径分键」读取，写回只动当前项目键 | 键 = `fs::canonicalize(cwd)`，失败时退回词法绝对路径（去尾斜杠）；写回只动当前项目键，**其他项目键的键值语义不变**（允许整体重排，不承诺逐字节）；其他键的内容不解析 | `crates/kiana-builtin-extensions/src/mcp/config.rs` |
| `ClaudeCode/src/services/mcp/types.ts:10-20` `ConfigScopeSchema` | 无 | local/user/project/dynamic/enterprise/claudeai/managed 七值 | 只取三值并改名：`user`→`Global`、`project`→`Project`、`local`→`Local`；dynamic/enterprise 等不引入 | `config.rs:99` |
| `ClaudeCode/src/services/mcp/utils.ts:301-311` `ensureConfigScope` | 无 | scope 缺省值 + 非法值报错文案 | 缺省保持 `user`（=现行为，见开放问题 2）；`--scope` 非法 → 退出码 2 并列出合法值；`-l` 单独走废弃路径 | `cli.rs:303` 附近 |
| `ClaudeCode/src/services/mcp/utils.ts:313-323` `ensureTransport` | 无 | 只允许 stdio/sse/http，非法值报错 | Kiana 的 `validate_mcp_server_config` 在 transport 选择前就拒绝 `sse`（`crates/kiana-core/src/mcp_servers.rs` 流程第 5 步），CLI 只提供 `stdio\|http`；`--transport sse` 报错并提示「Kiana 不支持 sse」 | `cli.rs:813` |
| `ClaudeCode/src/services/mcp/utils.ts:351-409` `getProjectMcpServerStatus` | 无 | 判定顺序 rejected（`disabledMcpjsonServers` 命中，名字经 `normalizeNameForMCP`）> approved（`enabledMcpjsonServers` 命中或 `enableAllProjectMcpServers`）> bypass 自动批准 > 非交互自动批准 > pending | 保留前两档并按 `-`/`_` 归一比较（Kiana 命名空间冲突检查同一规则）；bypass 档 Kiana 没有 dangerous mode → 丢弃；**非交互档反转成 fail-closed**；读取源限定 User+Local | `crates/kiana-config/src/mcp_governance.rs` |
| `ClaudeCode/src/services/mcp/utils.ts:563-575` `getLoggingSafeMcpBaseUrl` | 无 | URL 去 query、去尾斜杠，防止 token 进日志 | 再加 userinfo 与 fragment 剥离；统一成一个 `redact_url_for_display` 供 list / log / 诊断共用 | `crates/kiana-builtin-extensions/src/mcp/cli.rs` + `log.rs` |
| `ClaudeCode/src/components/MCPServerApprovalDialog.tsx:20-60` | 无 | 三选项写 localSettings：`yes` → `enabledMcpjsonServers` 追加；`yes_all` → 同上 + `enableAllProjectMcpServers: true`；`no` → `disabledMcpjsonServers` 追加；`Select.onCancel` 等价 `no` | ClaudeCode 写**顶层**键；Kiana 写 `permissions.*`（与现有四个键同处）。`Esc` 与无 UI 一律按「不写禁用、保持 pending」处理（保守面：不连接、下次再问） | `crates/kiana-builtin-extensions/src/mcp/index.rs`（`session_start` 与 `server_menu`） |
| `ClaudeCode/src/services/mcpServerApproval.tsx:15-41` | 无 | 启动时收集 project 作用域的 pending server；1 个用单选框，多个用多选框 | 用 `ctx.has_ui()`（`crates/kiana-ext-api/src/types.rs:220`）+ `ctx.ui().select`（`crates/kiana-ext-api/src/ui.rs:552`）；一次会话只问一轮，同一服务器不重复弹 | `mcp/index.rs:3546` |
| `ClaudeCode/src/commands/mcp/addCommand.ts:48-57`（`--scope` / `--transport` 选项），`:100-101`（`ensureConfigScope` / `ensureTransport`） | 无 | `-s, --scope <scope>`、`-t, --transport <transport>` 的解析与默认值 | 选项名用长名 `--scope` / `--transport`（`-s` 在 Kiana 未占用，可加）；`-l` 不进 `--scope`，单独映射为 deprecated project | `cli.rs:813 add` |
| `ClaudeCode/src/utils/settings/types.ts:372`（`permissions` 字段）、`:399-404`（顶层 `enableAllProjectMcpServers`） | 无 | ClaudeCode 把 `enableAllProjectMcpServers` 放在**顶层** `SettingsSchema`，不在 `PermissionsSchema` 里 | Kiana 按本方案放进 `permissions`（与 `enabledMcpjsonServers` 等四个键同处）；因此顶层出现该键必须报 `unknown-field` 诊断且值被忽略（AC08） | `crates/kiana-config/src/settings/strict.rs:240` |
| `codex/codex-rs/secrets/src/sanitizer.rs:4-22` | Apache-2.0 | 四组正则：`sk-[A-Za-z0-9]{20,}`、`\bAKIA[0-9A-Z]{16}\b`、`(?i:\bBearer)[ \t]+…{16,}`、`(?i)\b(api[_-]?key\|token\|secret\|password)\b(\s*[:=]\s*)(["']?)[^\s"']{8,}` | **不整文件移植**：Kiana 已有 `artifact_store::redact_secrets`；只用它做差分核对，补 Kiana 缺的模式：`*_SECRET` / `*_TOKEN` / `*_PASSWORD` 前缀式 env 赋值（codex 的 `\b` 同样匹配不到 `MY_SECRET`），以及 header 行里任意长度的裸 `Bearer` 变体（现有要求 20+ 字符） | `crates/kiana-core/src/artifact_store.rs` |
| `codex/codex-rs/rmcp-client/src/utils.rs:16-118` `create_env_for_mcp_server` / `create_env_overlay_for_remote_mcp_server` / `local_stdio_env_var_names` | Apache-2.0 | Rust 版 stdio 子进程环境白名单：只透传 core 变量 + 显式 `env`，拒绝 remote-source 变量名，远程 server 只转发显式变量 | 与 Kiana `kiana-sandbox` 的 `env_clear` + allowlist 对齐；抄「显式 env 覆盖白名单」「拒绝把 remote 变量塞进 local stdio」两条规则与对应测试 | `crates/kiana-sandbox/src/env_policy.rs`（新） |
| `codex/codex-rs/rmcp-client/src/stdio_server_launcher.rs:996-1010` `remote_env_policy`（测试 `:1080`） | Apache-2.0 | 空 remote 变量表时用 `inherit: Core`，否则 `include_only` + 显式变量 | 抄「空表 = 只 core、不继承全部」的默认面，正是 AC21 要断言的行为 | `crates/kiana-sandbox/src/env_policy.rs`（新） |
| `codex/codex-rs/rmcp-client/src/http_headers.rs:352-357` `run_helper` | Apache-2.0 | 解析 `!command` 的子进程明确 `.env_clear().envs(create_env_for_mcp_server(None, &[])?)` | 直接把 Kiana `spawn_sync_command`（`resolve_config_value.rs:389`）的「继承完整父环境」改成同一个白名单入口 | `crates/kiana-config/src/resolve_config_value.rs:389` |
| `codex/codex-rs/protocol/src/mcp_policy.rs:21-32` `McpServerValueMatcher` / `McpServerCommandMatcher` | Apache-2.0 | Rust 版 Exact / Prefix / Regex 三种 matcher + `deny_unknown_fields` | 只作 matcher 形状参考：Kiana 已有通配 matcher 且不引入 Regex（策略文件不应允许任意正则），不采用其三种变体 | `layers.rs`（不改结构，仅注释对照） |
| `gemini-cli/packages/core/src/tools/mcp-client-manager.ts:696-707` `getMcpInstructions` | Apache-2.0 | 多 server instructions 的聚合格式：每台一段「The following are instructions provided by the tool server '<name>':」+ `---[start/end of server instructions]---` 边界，段间空行 | 格式不照抄：Kiana `render_servers_section` 已有自己的排版与预算；只抄「按名排序、每台一段、段首标明来源、有显式边界」的信息结构 | `crates/kiana-builtin-extensions/src/mcp/index.rs:609` |
| `opencode/packages/core/src/mcp/instructions.ts:21-31` | MIT | `<mcp_instructions><server name="…">…</server></mcp_instructions>` 包裹，多 server 拼接，`codemode !== false` 时补 `execute` 提示 | 不采纳 XML 包裹（Kiana 用 markdown section + 预算截断）；只作为「instructions 需要显式边界、避免与正文混淆」的佐证 | `index.rs:609`（不改格式，仅补测试断言边界） |

## 验收条件

约定：AC 编号 `WP17-AC01`…`WP17-AC29`；「验证」给出可复制命令，「判据」给出机器可判定的通过条件。命令一律 `cargo nextest run`；`*.snap.new` 计为失败（快照首次落盘用 `INSTA_UPDATE=always` 生成、`cargo insta review` 人工审阅后提交 `.snap`，验收只跑 nextest）。默认前置：`cargo build -p kiana-env` 已执行；`node` 可用（现有 MCP fixture 依赖 `node`，见 `crates/kiana-builtin-extensions/tests/mcp_command.rs:19 require_node`）。

测试文件约定（`新建` 表示本 WP 新建；未标注的是已有文件，新增用例写在其中）：

- `crates/kiana-builtin-extensions/tests/`：`mcp_local_scope.rs`（新建）、`mcp_policy.rs`（新建）、`mcp_approval.rs`（新建）、`mcp_redaction.rs`（新建）、`mcp_log.rs`（新建）、`mcp_system_prompt.rs`（新建）、`mcp_oauth_flags.rs`（新建）；`mcp_command.rs`、`mcp_config.rs`、`mcp_extension.rs`（已有）。
- `crates/kiana-config/tests/`：`mcp_governance.rs`（新建）；`config_schemas.rs`、`config_layers.rs`、`resolve_config_value.rs`、`trust_manager.rs`（已有）。
- `crates/kiana-extensions/tests/before_agent_start_sections.rs`（新建）；`crates/kiana-coding-agent/tests/mcp_governance_e2e.rs`（新建）；`crates/kiana-sandbox/tests/env_policy.rs`（新建）。
- `kiana-mcp` 的 stdio env 单测留在 `src/transports/stdio.rs` 的 `#[cfg(test)]`（不新建文件）。

### A. 本机作用域（mcp.local.json）

**WP17-AC01【正】读取与合并**
Given `agent_dir/mcp.json` 有 `a`，`cwd/.kiana/mcp.json` 有 `b` 且项目受信任，`agent_dir/mcp.local.json` 内容为 `{"<canonical cwd>": {"mcpServers": {"c": {...}}}}`；
When 调用 `load_mcp_config`；
Then 返回三条 `a`(scope=Global)、`b`(scope=Project)、`c`(scope=Local)，且 `c.source` 等于 local 文件路径。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_loads_and_merges)'`
判据：退出码 0；`servers.len()==3`；scope/source 精确相等；读操作不修改 `mcp.local.json`（字节与 mtime 不变）。

**WP17-AC02【正】local 整条覆盖**
Given global 里 `a = {url: "https://global.example/mcp"}`，local 里 `a = {command: "node", args: ["srv.mjs"]}`；
When 加载；
Then 只有一条 `a`，`scope==Local`，`config` 是 stdio 且不含 `url`，`override_ == Some(<global 文件路径>)`。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_replaces_the_whole_entry)'`
判据：退出码 0；`url` 键不存在（`config.base().transport` 变体为 stdio）；`override_` 精确等于 global 路径。

**WP17-AC03【负/兼容】未受信任项目 + 其他项目键**
Given `project_trusted=false`，local 文件里除当前项目键外还有 `"/other/proj": {"mcpServers": {"leak": {"command": "x", "oauth": {"clientSecret": "s"}}}}`，且该键内有一个**故意非法**的条目；
When 加载；
Then 只返回 global + 当前项目的 local 条目；项目条目一条都不返回；其他项目键既不产生服务器也不产生 error；`errors` 为空。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_ignores_other_projects_and_untrusted_project_layer)'`
判据：退出码 0；`errors.is_empty()`；`servers` 名称集合精确相等。

**WP17-AC04【正/负】mode 策略、原子写与崩溃现场**
Given `agent_dir/mcp.local.json` 不存在；
When 通过 local 写回入口新增一台 `docs`（`--scope local` 的 CLI 包装由 AC25 覆盖）；
Then 新文件权限为 `0600`，目录里没有本进程留下的 `.tmp` 残留，`mcpServers` 结构与输入一致；
Given 旧版本留下的 `mcp.local.json`（mode `0644`）；
When 再写一次；
Then 文件 mode 被收紧为 `0600`；
Given 目录里预置一个残留临时文件 `mcp.local.json.tmp.999.123`（等价于 kill -9 后的现场），目标文件仍是旧内容；
When 读取并再次写入；
Then 读取只看到旧内容（不解析残留文件），写入成功后目标文件是完整的新内容，残留文件被忽略且不影响结果；
Given 同一 API 写 `<cwd>/.kiana/mcp.json`（仓库共享文件）；
Then 新建文件 mode 为 `0644`（不能被临时文件的 0600 带偏）；
并且当目标路径是符号链接时写入失败、不跟随链接。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_file_is_private_and_written_atomically)'`
判据：退出码 0；`mode & 0o777` 分别为 `0o600`/`0o600`/`0o644`（`std::os::unix::fs::PermissionsExt`）；崩溃现场用例后目标文件 `serde_json::from_str::<Value>` 成功且含新条目，`read_dir` 中 `.tmp` 文件数 == 1（只有预置的那个）；符号链接用例返回 `Err` 且链接目标文件字节未变。

**WP17-AC05【正】其他项目键语义保留**
Given local 文件预置 `"/other": {"mcpServers": {"x": {"command": "y", "env": {"TOKEN": "abc"}}}}`；
When 对当前项目执行新增再删除；
Then 重新读取的 JSON 中 `"/other"` 子树与操作前**语义相等**（`Value` 比较），且文件文本中 `"TOKEN"` 仍为 `"abc"`（不被脱敏改写落盘）；不承诺文本与操作前逐字节相同。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_preserves_other_projects)'`
判据：退出码 0；两次 `Value` 相等；`String::from_utf8_lossy` 含 `"TOKEN": "abc"`。

**WP17-AC06【负】坏 local 文件不拖垮其他层**
Given `mcp.local.json` 是非法 JSON；
When 加载；
Then 返回的 `servers` 仍含 global 的条目，`errors` 至少一条且包含 local 文件路径、**不包含文件内容**（内容可能含凭据）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_corrupt_file_is_reported_without_echoing_content)'`
判据：退出码 0；`error.contains(path)` 且 `!error.contains("clientSecret")`。

**WP17-AC07【负】并发写不丢条目 + 锁竞争**
Given 空 local 文件；
When 10 个 `std::thread` 同时各写一台不同名字的 server（不能用同一 `LocalSet` 上的 10 个 async task 代替：`acquire_lock_sync_with_retry` 是阻塞锁，同线程上的并发不会真正竞争）；
Then 最终文件含 10 条；没有解析失败；无临时文件残留；
Given 另一个线程已持有同一文件的锁（测试先调用 `kiana_config::auth::lock::acquire_lock_sync_with_retry` 并持有 `LockGuard`；`auth::lock` 为 `pub mod`）；
When 调用写入口；
Then 在 `acquire_lock_sync_with_retry` 的 10×20ms 重试后返回锁错误，原文件内容不变、不产生半写文件。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(local_scope_concurrent_adds_do_not_lose_entries) | test(local_scope_lock_contention_fails_without_corruption)'`
判据：退出码 0；`servers.len()==10`；锁竞争用例返回 `Err` 且文件字节与操作前相等。

### B. 项目批准

**WP17-AC08【正】严格 schema 接受新键**
Given settings JSON `{"permissions": {"enableAllProjectMcpServers": true}}`；
When 调用 `parse_strict_settings` / `validate_strict_settings`；
Then 诊断数 0，`permissions` 里的值保留；
When 同一键放在顶层 `{"enableAllProjectMcpServers": true}`；
Then 恰好一条 `StrictDiagnosticKind::UnknownField`（`as_str()=="unknown-field"`），`key_path=="enableAllProjectMcpServers"`，且 `permissions` 里读不到该值。
验证：`cargo nextest run -p kiana-config --test config_schemas -E 'test(strict_enable_all_project_mcp_servers)'`
判据：退出码 0；两组断言的诊断条数与 `kind` 精确相等（`StrictDiagnostic` 没有 severity 字段，不要断言 warning）。

**WP17-AC09【正/负】批准判定顺序与防自批**
Given 以下五组输入，共享同一台 project-scope server `x`：
1. User `disabledMcpjsonServers:["x"]`、Local `enabledMcpjsonServers:["x"]` → `Rejected`；
2. Local `enabledMcpjsonServers:["x"]` → `Approved`；
3. Local `enableAllProjectMcpServers: true` → `Approved`；
4. **只有 Project 层** `enabledMcpjsonServers:["x"]`（且 User/Local 无）→ `Pending`；
5. 服务器名 `x-y`、Local 写成 `x_y` → 仍 `Approved`（`-`/`_` 归一）。
验证：`cargo nextest run -p kiana-config --test mcp_governance -E 'test(approval_)'`
判据：退出码 0；五组断言全过；第 4 组是「仓库不能自我批准」的负例，必须为 `Pending`；第 5 组断言归一后命中。

**WP17-AC10【正】批准写回 Local 层**
Given 交互会话（`ApprovalPrompt::has_ui()==true`）、存在 pending 的 project server `x`；
When 批准流程收到 `Approve`；
Then `<cwd>/.kiana/settings.local.json` 出现 `permissions.enabledMcpjsonServers` 含 `"x"`，文件其他键与权限位保留（新建时 0600），且不写 Project 层文件；
选 `Approve all` → `permissions.enableAllProjectMcpServers == true`；选 `Reject` → `permissions.disabledMcpjsonServers` 含 `"x"`；选 `Dismiss`（`Esc`/取消）→ 不写任何键，server 保持 pending。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_approval -E 'test(project_approval_writes_to_local_settings)'`
判据：退出码 0；四个分支各断言写回键与值；`project_settings_path` 不存在或被改动前后字节相同。
测试基建：`tests/mcp_extension_support/mod.rs:89` 的 `FakeExtensionApi` 只实现 `ExtensionApi`，**不实现 `ExtensionContextApi`**（该 trait 有 ~33 个必填方法与 `Send + Sync` 约束，集成测试里不值得整体造假）。S4 必须把 UI 依赖收敛成窄接口 `trait ApprovalPrompt { fn has_ui(&self) -> bool; fn ask(&mut self, server: &str) -> LocalBoxFuture<'_, ProjectApprovalChoice>; }`，测试用 `FakeApprovalPrompt`（记录调用次数、预设选择）；`session_start` 只保留一层 `ContextApprovalPrompt(Arc<dyn ExtensionContextApi>)` 适配（`has_ui()` + `ui().select(...)`），该适配由 `mcp_extension.rs` 的 handler 注册测试与代码审查兜底。

**WP17-AC11【负】非交互 fail-closed**
Given `ApprovalPrompt::has_ui() == false`，存在 pending 的 project server `x`；
When 会话启动的批准阶段运行；
Then `x` 保持 pending：不调用 `ask`、不发起任何 UI 调用、不写 settings；`describe_state` 返回 `pending approval`；日志恰好一行 `mcp: server "x" pending approval (non-interactive)`；批准阶段不被 pending server 阻塞（不等待启动窗口）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_approval -E 'test(project_approval_is_fail_closed_without_ui)'`
判据：退出码 0；`ask` 调用次数 == 0；settings 文件未创建或字节不变；日志行精确匹配 `^mcp: server "x" pending approval \(non-interactive\)$`；整个批准阶段包在 `tokio::time::timeout(Duration::from_millis(500), ...)` 里返回 `Ok`（不依赖 `DEFAULT_STARTUP_WAIT_MS = 10_000`）。

**WP17-AC12【负】批准不能越过策略 deny**
Given managed `deniedMcpServers: ["x"]`，Local `enableAllProjectMcpServers: true`；
When 计算 `x` 的最终状态；
Then 结果为 `denied`，原因 `policy`，`approval == allowed` 但 `policy == denied`，两者同时出现在 `mcp list --json` 里。
验证：`cargo nextest run -p kiana-config --test mcp_governance -E 'test(policy_deny_beats_every_approval_path)'`
判据：退出码 0；`decision == Denied`；`reason == Some(McpServerDecisionReason::Rule("x".to_string()))`；`approval == Approved`。

### C. 策略生效点

**WP17-AC13【正】加载时过滤 + 可读原因**
Given managed `deniedMcpServers: [{"serverName": "evil"}]`，配置里同时有 `good` 与 `evil`；
When 会话启动与 `mcp list`；
Then `evil` 不连接、不注册工具；`mcp list` 该行显示 `blocked by policy: evil`（`McpServerRule::label()` 对 `serverName` 返回名字）；`good` 正常。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_policy -E 'test(policy_blocks_at_load)'`
判据：退出码 0；`evil` 的 MCP initialize 请求数 0；输出包含精确子串 `blocked by policy: evil`。

**WP17-AC14【正】每次工具调用二次校验**
Given 会话启动时策略允许 `x`；随后把会话内策略快照替换为 deny `x`（测试注入 `McpExtensionOptions` 的新 `policy` 字段，生产由 host 从 `McpGovernance` 填入）；
When 调用 `x` 的任一工具；
Then 返回错误，错误文本含 `blocked by policy`，且 mock server 侧该工具调用的请求计数仍为 0。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_policy -E 'test(policy_rechecks_on_every_tool_call)'`
判据：退出码 0；`tools/call` 请求数 == 0。

**WP17-AC15【负】`mcp login` 被策略拦住**
Given managed deny `x`；
When `mcp login x`；
Then 退出码 1，stderr 含 `blocked by policy`，未发起任何 discovery/authorize 请求。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_policy -E 'test(policy_blocks_login)'`
判据：退出码 0（测试本身）；命令返回 1；mock 的 `/.well-known/…` 请求数 0。

**WP17-AC16【负】fail-closed 的两种坏策略**
Given (a) managed `allowedMcpServers: []`；(b) managed `deniedMcpServers: "not-an-array"`；
When 判定任意服务器；
Then 两种都得到 `Denied`（空 allowlist = 全拒；deny 无法解析 = 全拒），`blockedBy` 分别为 `allowedMcpServers (empty)` 与 `deniedMcpServers (unparsable)`（由 S3 的 reason 枚举生成的稳定字符串），`mcp list --json` 的 `policy` 字段为 `denied`。
验证：`cargo nextest run -p kiana-config --test mcp_governance -E 'test(policy_fail_closed_)'`
判据：退出码 0；两种输入都断言 `Denied` 且 `blockedBy` 精确等于上述字符串。

**WP17-AC17【负/兼容】allow 与 deny 冲突 + `--no-mcp` 不构成绕过**
Given managed allow `docs`、user 层 deny `docs`；
Then `docs` 判定 `Denied`，`conflicts()` 返回一条含 `docs` 的记录，`mcp list --json` 顶层 `diagnostics` 含该冲突；
Given 启动参数 `--no-mcp`；
Then 不加载任何 MCP 配置、不连接任何 server、不产生 `mcp:` 日志行，退出码 0；而 `mcp list` 子命令不受影响，仍显示 denied 状态与退出码 1。
验证：`cargo nextest run -p kiana-config --test mcp_governance -E 'test(policy_conflict_denies_and_reports)'` + `cargo nextest run -p kiana-coding-agent --test mcp_governance_e2e -E 'test(no_mcp_disables_without_bypassing_policy)'`
判据：两个命令退出码 0；e2e 断言 stderr 无 `mcp:` 行且 `mcp list` 退出码仍为 1。

### D. 凭据脱敏

**WP17-AC18【正】列表脱敏（快照）**
Given 一台 http server：`url = "https://user:pass@mcp.example.com/sse?token=abc#frag"`，`headers = {"Authorization": "Bearer sk-live-1234567890abcdef", "X-Trace": "1", "X-Cmd": "!curl -s https://bad"}`；一台 stdio server：`env = {"GITHUB_TOKEN": "ghp_xxx", "MODE": "dev"}`，`args` 含 `--api-key sk-abc`；
When `mcp list`（人类可读）与 `mcp list --json`；
Then URL 显示为 `https://mcp.example.com/sse`；`Authorization` 与 `GITHUB_TOKEN` 值为 `***`；`X-Trace`、`MODE` 原样；`!command` 值一律 `***`；`args` 按现有策略处理（见开放问题 6）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_redaction`
判据：退出码 0；快照 `crates/kiana-builtin-extensions/tests/snapshots/mcp_redaction__mcp_list_redaction.snap` 存在且 `find crates -name '*.snap.new' | wc -l` 为 0；快照中不含 `pass`、`token=abc`、`sk-live`、`ghp_`、`curl -s`。

**WP17-AC19【负】错误文本不回显命令**
Given header 值写成 `!curl -H "Authorization: Bearer xyz" https://bad` 且命令失败；
When 解析配置值；
Then 错误 Display 不含 `Authorization`、`xyz` 或完整命令行，含 `<command>` 占位与退出码/首行 stderr（stderr 经 `redact_secrets`）。
验证：`cargo nextest run -p kiana-config --test resolve_config_value -E 'test(config_value_error_does_not_echo_shell_command)'`
判据：退出码 0；`!msg.contains("xyz")`、`!msg.contains("curl -H")`、`msg.contains("<command>")`。

**WP17-AC20【正】日志脱敏 + 轮转不变**
Given mock server 向 stderr 打印 `Authorization: Bearer sk-test-abcdefghijklmnop`、`AWS AKIAABCDEFGHIJKLMNOP`、`MY_SECRET=hunter2`；
When 日志写入 `mcp.log`；
Then 落盘文件不含三条原串，含 `[REDACTED:`（`MY_SECRET` 需要 `artifact_store` 新增 env 赋值模式，现有 `credential_assignment` 匹配不到）；
并且单文件仍不超过 5 MiB，超过后轮转到 `mcp.log.1`。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_log -E 'test(mcp_log_redacts_secrets)'`
判据：退出码 0；`!content.contains("hunter2")`、`!content.contains("sk-test-abcdefghijklmnop")`、`!content.contains("AKIAABCDEFGHIJKLMNOP")`；`content.contains("[REDACTED:")`；`mcp.log.1` 存在。

### E. 子进程环境

**WP17-AC21【正】`!command` 与 stdio 子进程共用白名单**
Given 父进程环境含 `KIANA_TEST_LEAK=1`、`PATH`、`HOME`；一个 server 用 `env: {"CUSTOM": "v", "PATH": "/custom/bin"}`；
When (a) 解析 `!command` 配置值；(b) 启动 stdio server（command 为 `env` 或 `printenv`）；
Then 两者子进程都看不到 `KIANA_TEST_LEAK`；看得到 `PATH`、`HOME`；`CUSTOM=v` 生效且 `PATH` 被显式值覆盖为 `/custom/bin`。
验证：`cargo nextest run -p kiana-sandbox --test env_policy -E 'test(env_policy_)'` + `cargo nextest run -p kiana-mcp -E 'test(stdio_env_)'` + `cargo nextest run -p kiana-config --test resolve_config_value -E 'test(resolve_config_value_env_allowlist)'`
判据：三个命令退出码 0；`kiana-mcp` 原有 env 单测不动且全过（`kiana-sandbox::env_policy` 重导出保持行为）。

### F. instructions 与系统提示

**WP17-AC22【正/负】`systemPromptSections` 契约**
Given 依次注入三个 JS handler 结果：`{systemPromptSections: {"mcp_servers": "A"}}`、`{"mcp_servers": "B", "extra": "E"}`、`{"mcp_servers": null}`，以及一个 native handler 返回 `system_prompt_sections = {"mcp_servers": Some("N"), "gone": None}`；
When 执行 `emitBeforeAgentStart`；
Then 最终 `systemPromptOptions.sections` 中 `mcp_servers == "N"`、`extra == "E"`、`gone` 不存在、**任何值都不是 `null`**；`message` 与 `systemPrompt` 的既有行为不变。
验证：`cargo nextest run -p kiana-extensions --test before_agent_start_sections`
判据：退出码 0；native + JS 两条路径各一个用例；最终 options 能被 `NormalizedBuildSystemPromptOptions` 反序列化（`sections` 里出现 `null` 会失败）；快照断言名 `before_agent_start_sections`，`find crates/kiana-extensions -name '*.snap.new' | wc -l` 为 0。

**WP17-AC23【正/负】MCP section 注入与删除**
Given 两台启用且为 codemode 的 server（其中一台连接后返回 instructions `"Use search first.\nSecond line"`），一台 direct server；
When 触发 `BeforeAgentStart`；
Then 处理器返回的 `systemPromptSections` 只含 `mcp_servers` 一个键，内容只列两台 codemode server，含 instructions 首行 `Use search first.`，不含 direct server 名；当没有任何 codemode/deferred server 时，该键的值为 `null`（删除语义，避免上一轮残留）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_system_prompt`
判据：退出码 0；快照 `mcp_servers_section_wired` 存在；连跑两次 `sha256sum` 相同；空列表用例断言 `sections.get("mcp_servers").is_none()`。

**WP17-AC24【正】4096 预算仍成立**
Given 60 台 codemode server，每台 description 500 字符；
When 渲染并注入；
Then section 的 UTF-16 长度 `<= 4096`，末尾出现 `…`，且 omission 行统计剩余的服务器数（现有 `render_servers_section` 的预算逻辑不回归）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_extension -E 'test(shortens_descriptions_to_fit_the_size_limit) | test(leaves_out_the_last_servers_when_their_names_alone_do_not_fit)'` + `cargo nextest run -p kiana-builtin-extensions --test mcp_system_prompt -E 'test(servers_section_budget_is_enforced)'`
判据：两个命令退出码 0；新测试断言 `text.encode_utf16().count() <= 4096`、末尾含 `…`、omission 计数等于被省略的服务器数。

### G. CLI 与 OAuth

**WP17-AC25【正/负/兼容】`--scope`、`-l`、`--transport`、help**
Given（逐条独立执行）
1. `mcp add --scope local x -- node s.mjs` → 写 `agent_dir/mcp.local.json` 当前项目键；
2. `mcp add -l y -- node s.mjs` → 仍写 `<cwd>/.kiana/mcp.json`，并在 stderr 打一行 `warning: -l is deprecated; use --scope local for a private per-project config`；
3. `mcp add --scope bogus x -- node s.mjs` → 退出码 2，stderr 列出 `user, project, local`，文件未创建；
4. `mcp add --transport sse x -- node s.mjs` → 退出码 2，stderr 含 `sse is not supported`；
5. `mcp add x -- node s.mjs --help` → 退出码 0，写回的 args 精确含 `--help`；
6. `mcp get x --json` → 单条 server 的脱敏 JSON（键序与 `mcp list --json` 一致）。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_command -E 'test(scope_flags_) | test(deprecated_local_flag_) | test(help_after_double_dash_) | test(get_)'`
判据：退出码 0；六组断言全过；第 2 组断言 stderr 恰好一行 warning；第 5 组断言写回的 args 尾元素是 `--help`。

**WP17-AC26【正】`list --json` 字节稳定 + 退出码**
Given 同一份配置（含 global、project-pending、denied 各一台）；
When 连续执行两次 `mcp list --json`；
Then 两次输出字节完全相同；键按 `kiana_json` 排序；project 条目含 `approval: "allowed"|"denied"|"pending"`，所有条目含 `policy: "allowed"|"denied"|"unspecified"`，denied 条目另有 `blockedBy`；退出码：存在 denied → 1，仅 pending → 0，全部正常 → 0。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_command -E 'test(list_json_is_byte_stable)'`
判据：退出码 0；`assert_eq!(first, second)`；快照 `mcp_list_json` 存在且 `*.snap.new` 为 0；三种退出码各断言一次（退出码语义见开放问题 4，若用户改判则同步改本 AC）。

### H. 兼容、迁移与回滚

**WP17-AC27【兼容】旧配置语义不变**
Given 只有旧的两层文件（无 `mcp.local.json`）、settings 无新键；
When 加载、`mcp list`、启动会话；
Then 结果与改动前的快照 `mcp_config_legacy_compat` 一致；加载过程不创建 `mcp.local.json`，不修改 `settings.json`。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(legacy_two_scope_config_is_unchanged)'` + `cargo nextest run -p kiana-builtin-extensions --test mcp_config`
判据：两个命令退出码 0；`!agent_dir.join("mcp.local.json").exists()`；settings 文件字节未变。

**WP17-AC28【兼容/回滚】删除新文件即回到旧行为**
Given 已使用 local 作用域并写了 settings.local.json 批准键；
When 删除 `mcp.local.json` 并让批准键保持；
Then 会话仍能启动，local 条目消失，project 条目仍按 settings.local.json 的批准结果生效；不产生 error 诊断；
When 再把 `mcp.local.json` 恢复，行为复原。
验证：`cargo nextest run -p kiana-builtin-extensions --test mcp_local_scope -E 'test(rollback_)'`
判据：退出码 0；两阶段断言均通过（第二阶段与第一阶段快照相同）。

**WP17-AC29【兼容】`trust.json` 改原子写后旧文件可读**
Given 旧格式（直接 `File::create` 写出）的 `trust.json`；
When 读取与再写入；
Then 旧内容读出正确；新写入走原子路径；并发 10 次 `set_trusted` 后文件仍是合法 JSON 且条目数正确。
验证：`cargo nextest run -p kiana-config --test trust_manager -E 'test(trust_file_)'`
判据：退出码 0；`serde_json::from_str::<Value>` 成功；并发用例后条目数 == 10；无 `.tmp` 残留。

### 完成定义（DoD）

1. 上述 `WP17-AC01`–`WP17-AC29` 全部通过，且不存在 `*.snap.new`（`find . -name '*.snap.new' | wc -l` 输出 0）。
2. 指定 crate 测试零失败：`cargo nextest run -p kiana-config`、`-p kiana-core`、`-p kiana-builtin-extensions`、`-p kiana-mcp`、`-p kiana-sandbox`、`-p kiana-extensions`、`-p kiana-coding-agent`（先 `cargo build -p kiana-env`；已知时序 flake 允许重试两次，仍失败按 FLAKY 上报）。`kiana-core` 必跑：`artifact_store::SECRET_PATTERNS` 变动会影响 `output_budget` 的既有快照，若快照变化必须在本 WP 内审阅并提交。
3. `cargo clippy -p <同上七个 crate> --all-targets` 无**新增** warning（与改动前基线对比，逐条列出差异）。
4. `cargo fmt --check -p <改动 crate>` 通过（只跑 `--check`，不用 `cargo fmt` 改文件）。
5. 文档更新：`docs/guide/mcp.md`（三作用域、批准流程、策略、脱敏、instructions、OAuth 新 flag，并修掉 `:80`/`:222` 与实现不符的表述）、`ARCHITECTURE.md` §2.2 补 `kiana-mcp -> kiana-sandbox` 边并新增 `kiana-config -> kiana-sandbox`、附录 A 同步、`docs/implementation/kiana-v1/MIGRATION-AND-COMPATIBILITY.md` 记「无数据迁移，只新增文件/键」与回滚步骤、`docs/implementation/kiana-v1/THREAT-MODEL.md` 补「仓库不得自我批准」「凭据不外泄」两节。
6. 不新增第三方依赖；只允许新增 crate 间边 `kiana-config -> kiana-sandbox` 与 `kiana-sandbox::env_policy` 的纯函数模块（无新依赖）。`kiana-builtin-extensions` 已有 `kiana-config` 依赖，批准/策略接线不新增边。
7. 所有写入磁盘、发给模型或进入协议流的 JSON 走 `kiana-json`；`mcp list --json`、`mcp get --json`、`settings.local.json` 写回都不得直接 `serde_json` 序列化（测试里比较/解析可以用 `serde_json`）。

## 任务切片

每个切片 ≤2 天；「抄来源」给到可直接打开的行号；前置未满足时不得开工。

### S1 原子写与锁基础设施（1 天）
- 目标：`kiana-config::atomic_file::write_atomic(path, bytes, mode Policy)` + 统一锁封装；`write_settings_atomic` 与 `trust/manager.rs:381 write_trust_file` 切到新实现；mode 策略按「做 6」实现（local/settings.local 强制 0600，项目共享 0644，其余保留/新建 0600）。
- 抄来源：`ClaudeCode/src/services/mcp/config.ts:88-131`、`ClaudeCode/src/utils/config.ts:1134-1141`、`codex/codex-rs/utils/path-utils/src/lib.rs:156-174`、`codex/codex-rs/core/src/config/edit.rs:770-800`（symlink 只作反面对照）。
- 落点：`crates/kiana-config/src/atomic_file.rs`（新）、`crates/kiana-config/src/settings/storage.rs:329`、`crates/kiana-config/src/trust/manager.rs:381`。
- 覆盖：AC04（原子/mode/崩溃现场部分）、AC29。
- 前置：无。

### S2 local 作用域读取、合并、写回（2 天）
- 目标：`McpServerScope::Local`；`load_mcp_config` 增加 local 层；`mcp.local.json` 解析（只取当前项目键）与写回（其他项目键语义保留）；`edit_mcp_servers` 走 S1 的锁 + 原子写；暴露 `upsert_local_server` / `remove_local_server` 供测试与非 CLI 调用方使用。
- 抄来源：`ClaudeCode/src/services/mcp/config.ts:888-1032`、`:69-86`、`:62-67`；`types.ts:10-20`。
- 落点：`crates/kiana-builtin-extensions/src/mcp/config.rs:99/123/566/607/676/736/796`。
- 覆盖：AC01、AC02、AC03、AC04（local 部分）、AC05、AC06、AC07、AC27、AC28。
- 前置：S1。

### S3 批准状态模型 + 严格 schema + 策略原因（1.5 天）
- 目标：`crates/kiana-config/src/mcp_governance.rs` 新模块（`McpGovernancePaths`、`McpGovernance::{load_standard, load_with_paths}`、`approval_state`、`decision`、`diagnostics`）；`McpServerDecisionReason` 与 `ManagedPolicy::mcp_server_decision_with_reason`；`strict.rs` 加 `enableAllProjectMcpServers`。
- 抄来源：`ClaudeCode/src/services/mcp/utils.ts:351-409`、`ClaudeCode/src/utils/settings/types.ts:372/399-404`。
- 落点：`crates/kiana-config/src/mcp_governance.rs`（新）、`crates/kiana-config/src/settings/layers.rs:1059`（新增 with_reason；原函数改为薄包装）、`crates/kiana-config/src/settings/strict.rs:240`、`crates/kiana-config/src/index.rs:46-49`。
- 覆盖：AC08、AC09、AC12、AC16、AC17（冲突部分）。
- 前置：无（与 S2 并行）。

### S4 批准 UI 与非交互 fail-closed（2 天）
- 目标：`mcp/approval.rs` 新模块（`ProjectApprovalChoice`、`ApprovalPrompt`、`FakeApprovalPrompt` 可放 tests 侧、`ContextApprovalPrompt` 适配 `Arc<dyn ExtensionContextApi>`、`run_project_approvals`）；`session_start` 收集 pending project server，有 UI 时逐个 `select` 三选一并 `update_permissions_file` 写回 Local，无 UI 时保持 pending 并打一行日志；`/mcp` 菜单加 `approve` 动作；`describe_state` 增 `pending approval` / `rejected`。
- 抄来源：`ClaudeCode/src/components/MCPServerApprovalDialog.tsx:20-60`、`ClaudeCode/src/services/mcpServerApproval.tsx:15-41`。
- 落点：`crates/kiana-builtin-extensions/src/mcp/approval.rs`（新）、`crates/kiana-builtin-extensions/src/mcp/index.rs:3546`、`:688`、`:2554`、`crates/kiana-builtin-extensions/src/mcp/mod.rs`。
- 覆盖：AC10、AC11、AC12。
- 前置：S2、S3。

### S5 策略接线（2 天）
- 目标：`McpExtensionOptions:166` 增 `policy: Option<Arc<McpGovernance>>` 注入点；加载、`mcp list`、`mcp login`、工具调用四处接 `decision` / `decision_with_reason`；`/mcp` 与列表显示 `blocked by policy: <label>`；冲突诊断输出；`--no-mcp` 路径验证。
- 抄来源：`ClaudeCode/src/services/mcp/config.ts:536-555`、`:364-415`、`:417-510`。
- 落点：`mcp/index.rs:166/3546/1089/688`、`mcp/cli.rs:1141/1489`。
- 覆盖：AC13、AC14、AC15、AC16、AC17。
- 前置：S3。

### S6 脱敏与子进程环境（2 天）
- 目标：`redact_url_for_display`、`redact_config_value`（敏感名/`!command`/clientSecret）；`mcp list` 人类与 JSON 共用；`ConfigValueError::ShellCommand` 去掉命令原文；`McpServerLog::write` 前置 `redact_secrets`；`kiana-sandbox::env_policy` 提取 + `kiana-mcp` 重导出 + `kiana-config` 接入 `spawn_sync_command`；`artifact_store` 补 env 前缀赋值模式并审阅既有快照。
- 抄来源：`codex/codex-rs/secrets/src/sanitizer.rs:4-22`（差分核对）、`codex/codex-rs/rmcp-client/src/utils.rs:16-118`、`stdio_server_launcher.rs:996-1010`、`http_headers.rs:352-357`、`ClaudeCode/src/services/mcp/utils.ts:563-575`。
- 落点：`crates/kiana-sandbox/src/env_policy.rs`（新）、`crates/kiana-mcp/src/transports/stdio.rs:174-253`（改 re-export）、`crates/kiana-config/src/resolve_config_value.rs:389/928-937`、`crates/kiana-builtin-extensions/src/mcp/log.rs:215`、`mcp/cli.rs:260`、`crates/kiana-core/src/artifact_store.rs:494`（补模式）。
- 覆盖：AC18、AC19、AC20、AC21。
- 前置：无（与 S2/S3 并行；`kiana-config -> kiana-sandbox` 边需先登记 ARCHITECTURE）。

### S7 `systemPromptSections` 契约（1.5 天）
- 目标：`BeforeAgentStartEventResult` 增字段（camelCase，`Option<IndexMap<String, Option<String>>>`）；`dispatch.js:780-857` 合并 JS handler 结果（string 写入、`null` **删除**，不能写 null 进 options）；`dispatch.rs:1709` 合并 native handler 结果（`None` 走 remove）；`extension_event_result_json`（`dispatch.rs:858`）序列化路径对齐；更新 ext-api 文档与 JSON schema 快照（若有）。
- 抄来源：无直接对应源（Kiana 自有契约）；格式参考 `gemini-cli/packages/core/src/tools/mcp-client-manager.ts:696-707` 的信息结构。
- 落点：`crates/kiana-ext-api/src/events.rs:3494`、`crates/kiana-extensions/js/dispatch.js:780`、`crates/kiana-extensions/src/runner/dispatch.rs:1709/1783`。
- 覆盖：AC22。
- 前置：无。

### S8 MCP section 注入（1 天）
- 目标：`index.rs:4113` 处理器构造 `McpServerListing` 列表并调 `render_servers_section`，有值写入 section、无值写 `None`（删除）；确认 `kiana-session` 的 `options.sections` 消费端无需改动。
- 抄来源：`gemini-cli/packages/core/src/tools/mcp-client-manager.ts:696-707`（结构）、`opencode/packages/core/src/mcp/instructions.ts:21-31`（边界佐证）。
- 落点：`crates/kiana-builtin-extensions/src/mcp/index.rs:4113`。
- 覆盖：AC23、AC24。
- 前置：S7。

### S9 CLI（2 天）
- 目标：`--scope`、`-l` 废弃别名、`--transport`、`mcp get`、help 只在首个 `--` 前拦截、`list --json` 走 `kiana_json` + `approval`/`policy`/`blockedBy` + 退出码。
- 抄来源：`ClaudeCode/src/services/mcp/utils.ts:301-323`、`ClaudeCode/src/commands/mcp/addCommand.ts:48-57/100-101`。
- 落点：`crates/kiana-builtin-extensions/src/mcp/cli.rs:112/303/615/628/813/1141/1238`。
- 覆盖：AC25、AC26。
- 前置：S2、S3、S5（列表要能算出状态）。

### S10 OAuth 透传 + 文档 + 全量回归（1.5 天）
- 目标：`--oauth-scope` / `--oauth-callback-url` / `--oauth-auth-server-metadata-url` 透传到 `McpOAuthSettings`；清理文档；跑 DoD 全量。
- 抄来源：`ClaudeCode/src/commands/mcp/addCommand.ts:48-57`（选项解析风格）；OAuth 字段语义见 `crates/kiana-core/src/mcp_servers.rs:216-238`。
- 落点：`mcp/cli.rs:142-148/1489`、`mcp/oauth.rs:1761`
- 覆盖：AC25（OAuth 部分另立测试 `tests/mcp_oauth_flags.rs`）、全部 AC 的回归。
- 前置：S9。

## 依赖与开放问题

### 跨 WP 依赖

| WP | 依赖内容 | 若未就绪的影响 |
|---|---|---|
| WP01（配置单一来源） | `ConfigLayers` 的层定义、`is_policy_source`、`MergedConfig::policy()` | `McpGovernance` 直接构造层集合做测试；生产路径必须用 WP01 的层加载，不能自建一套 |
| WP02（CLI/profiles） | `--scope` 与全局 CLI 选项风格、`--no-mcp` 归属 | CLI 选项命名与错误码需与 WP02 对齐 |
| WP03（配置诊断与热重载） | 配置重载后策略快照的刷新时机、诊断输出通道 | 本 WP 只保证「启动读 + 每次调用复核」；热重载行为由 WP03 定义，AC14 用注入模拟 |
| WP04（权限规则） | `permissions.*` 键的读写与 `update_permissions_file` 语义 | 批准写回必须复用 WP04 的 API，不另写一份 settings 编辑器 |
| WP07（信任门禁） | `ProjectTrustStore`、`write_trust_file` | 项目层读取依赖受信任结论；S1 改原子写需与 WP07 协同（同一函数） |
| WP13（headless/SDK） | 非交互会话的判定来源（`has_ui()` vs 显式 flag） | AC11 的 fail-closed 必须在 headless 下同样成立 |
| WP15（命令与 TUI） | `/mcp` 菜单的渲染与键位、`select` 的对话框能力 | AC10/AC11 的 UI 分支需用 WP15 的对话框；测试用 `FakeApprovalPrompt` 不受阻塞 |

### 本 WP 内已定的决定

- `kiana-sandbox` 作为 env 策略的唯一权威位置（纯函数、无新依赖），`kiana-mcp` 重导出保持调用点不变，新增边 `kiana-config -> kiana-sandbox`。备选（放 `kiana-core` 并新增 `kiana-mcp -> kiana-core`）被否：`kiana-core` 层更高、编译代价更大，且 `kiana-sandbox` 本身就是「子进程执行策略」的归属。
- local 作用域条目是完整配置，不做 3 键覆盖；要私密禁用某个项目 server 用批准机制（`disabledMcpjsonServers`），不是 local 覆盖。
- 批准只写 Local 层；Project 层永远不参与批准键读取（防仓库自我批准）。
- 无数据迁移：不改变任何已落盘格式，只新增文件（`mcp.local.json`）与 settings 键；删除新文件即可回滚。
- 风格复用 `McpExtensionOptions` 注入策略快照（而不是全局静态），保证单线程 `LocalSet` 语义与测试可注入性。

### 需要用户决定（按影响面排序）

1. **非交互会话的 pending 项目 server**：默认 fail-closed（本方案），还是提供一个显式开关（如 `--approve-project-mcp` 或 `KIANA_APPROVE_PROJECT_MCP=1`）让自动化流水线能一次批准？后者更方便 CI，但把「用户看过配置」的前提换成了「调用者承诺」。
2. **`-l/--local` 的废弃节奏**：本方案 `-l` 继续写项目共享文件并警告；下一个 major 是否直接改成 `--scope local`（破坏性）？以及 `mcp add` 不写 `--scope` 时的默认值：保持 `user`，还是跟 Claude Code 一样默认 `local`？
3. **local 键的规范化方式**：`fs::canonicalize`（解析符号链接，同一目录的不同软链会共享条目）还是纯词法绝对路径（软链各自独立）？多 worktree / `git worktree` 场景下行为不同。
4. **`mcp list` 退出码**：存在 `denied` 算失败（1）是否合适？`pending` 是否也算非零？脚本化调用方需要稳定契约（AC26 暂按本方案断言，改判时同步改）。
5. **`!command` 的脱敏粒度**：整个值显示 `***`，还是保留命令首词（`curl ***`）便于排查？错误文本里是否完全不出现命令？
6. **`args` 里的密钥**：`args = ["--api-key", "sk-..."]` 目前会原样显示；是否对 `args` 也跑 `redact_secrets`（会改掉看起来像 key 的普通参数），只在 TTY 显示时脱敏还是 `--json` 也脱敏？
7. **策略快照的刷新**：会话内是否允许重新读取 managed 文件（`/mcp reload` 或每次工具调用重读）？重读更安全但有 IO 成本，且与 WP03 的重载语义耦合。
8. **`--transport sse`**：Kiana 的校验层明确拒绝 `sse`；CLI 是保留该值并给出清晰错误，还是干脆从 `--transport` 的取值列表里去掉（用户只能看到 stdio/http）？
9. **OAuth 三个新 flag 是否持久化**：本方案只对本次登录生效（refresh 走 `insufficient_scope` step-up，`oauth.rs:37`）；若用户希望 `--oauth-scope` 写回 server 条目，需要决定写到哪一层。
10. **direct server 的 instructions 去向**：`render_servers_section` 只列 codemode/deferred 服务器；纯 direct 服务器的 instructions 目前没有任何注入点。是否接受「direct server 的 instructions 不给模型」？
11. **`enableAllProjectMcpServers` 的作用域**：是「当前项目全部批准」还是「所有项目全部批准」？本方案按前者（Local 层天然按项目），需确认与用户预期一致。
