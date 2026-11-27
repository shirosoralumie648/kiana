# MCP

> 审计对象：`/home/ctyun/code/kiana`（只读）。证据路径均相对仓库根目录。
> 证据前缀：`CORE` = `crates/kiana-core/src/`，`MCP` = `crates/kiana-mcp/src/`，`BE` = `crates/kiana-builtin-extensions/src/mcp/`，`CFG` = `crates/kiana-config/src/`，`PERM` = `crates/kiana-permissions/src/`，`RES` = `crates/kiana-resources/src/`，`SESS` = `crates/kiana-session/src/`，`CA` = `crates/kiana-coding-agent/src/`，`EXT` = `crates/kiana-ext-api/src/`，`DOC` = `docs/guide/mcp.md`。
> 对照列：Claude Code 依据 `https://docs.claude.com/en/docs/claude-code/`，Codex 依据 `https://developers.openai.com/codex/` 与 `https://github.com/openai/codex/tree/main/docs`；官方文档未写明之处标“待确认”，不做推断。
> 状态定义：✅完整 = 有用户入口且调用链已通；🟡部分 = 主链可用但关键子能力缺失；⚪stub = 只有类型/TODO/测试替身/未消费的导出；❌缺失 = 无实现。
> 优先级：P0 没有就不算可用的编码 agent；P1 达到 Claude Code / Codex 水平；P2 差异化或锦上添花。已完整的行记 `—`。

## 现状

Kiana 的 MCP 是 **client-only**（`kiana-mcp` 负责协议/传输，`kiana-builtin-extensions::mcp` 负责配置、运行时、OAuth、工具、资源与 `/mcp` UI），并且已经在会话和 CLI 两侧打通：stdio（行分隔 JSON-RPC、`StdioEnvPolicy` 环境白名单、按会话 `ExecutionPolicy` 的沙箱）与 Streamable HTTP（POST+SSE、GET 通知长流、指数退避重连、session 与协议版本头）都可用；`initialize` 支持 2025-11-25 / 2025-06-18 / 2025-03-26 / 2024-11-05 四个版本，tools/prompts 的 `list_changed`、progress/取消、ping、roots、三类资源工具、prompt 斜杠命令均已接线；OAuth 2.1（PKCE S256、DCR/CIMD、RFC 8707 `resource`、RFC 9207 `iss`、30 秒刷新余量与跨进程锁）是这套实现里最完整的部分。工具侧默认 `exposure=codemode`，另有 `deferred`/`tool_search`、`direct`/`hidden`、逐工具 `toolExposure`、`enabledTools`/`disabledTools` 过滤，MCP annotations 会编译进权限策略，`/mcp` 面板与 `kiana mcp add/remove/list/login/logout` 都可用。把子能力拆到 61 项后：41 项完整、4 项 stub、2 项部分、14 项缺失，核心 MCP 已可用，**没有 P0 级硬缺口**；真正的风险集中在“配置与治理”——企业 `allowedMcpServers`/`deniedMcpServers` 和项目级 `enabledMcpjsonServers`/`disabledMcpjsonServers` 已被 settings 解析却没有任何运行期消费者，私有 local scope 不存在，`mcp.json` 写入非原子无锁，敏感变量展开无脱敏，server `description`/`instructions` 未进系统提示（docs 却宣称生效），agent frontmatter 的 `mcpServers` 解析后静默无效。协议层剩余缺口主要是 elicitation、tasks、resources subscribe/`list_changed`、sampling、completion/logging、旧版 SSE、MCP server 模式与 MCP Apps。

## 功能清单

### 传输与协议

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| stdio 传输（子进程 + 行分隔 JSON-RPC） | 支持（`claude mcp add <name> -- <cmd>`，`-e` 传环境变量） | 支持（`[mcp_servers.<id>] command/args/env`） | ✅完整 | `MCP/transports/stdio.rs:412` `StdioTransportOptions`；`CORE/mcp_servers.rs:519-537` `McpStdioServerConfig`、`:1317` `validate_mcp_server_config` | — | — | 保持；纳入跨平台回归（当前只验证 Linux x86_64，见 `DOC:419`） |
| stdio 环境白名单（敏感名剥离） | 支持（继承范围待确认） | 支持（显式 `env`；继承待确认） | ✅完整 | `MCP/transports/stdio.rs:234-252` `StdioEnvPolicy`；`DOC:343-359` | — | — | 保持；把 `!command` 的子进程也改为同一白名单环境（见“敏感变量脱敏”行） |
| stdio 子进程沙箱（按会话权限） | 文档未列 | 受 Codex 自身 sandbox 约束（MCP 子进程细节待确认） | ✅完整 | `BE/runtime.rs:684-697` `install_default_mcp_sandbox`/`resolve_default_mcp_sandbox`、`:716-731` `create_default_transport(_with_sandbox)`；`DOC:320-341` | — | — | 保持；可选 P2：让 `kiana mcp list/login/logout` 也安装默认沙箱，而不是只认 `KIANA_SANDBOX_POLICY` |
| Streamable HTTP（POST + SSE 响应） | 支持（`--transport http`） | 支持（`url`） | ✅完整 | `MCP/transports/streamable_http.rs:293` 选项；`:1359` `Mcp-Session-Id`、`:1371-1381` 版本/会话头；`CORE/mcp_servers.rs:596-640` `McpHttpServerConfig` | — | — | 保持 |
| GET SSE 通知长流与重连 | 支持（细节待确认） | 待确认 | ✅完整 | `MCP/transports/streamable_http.rs:275-282` 重连默认值、`:549` `consume_sse_stream`、`:1781` `reconnect_delay` | — | — | 保持；可选 P2：把 1s 起始/30s 上限/5 次重试暴露为配置 |
| 旧版 HTTP+SSE 传输（`type:"sse"`） | 支持（标注旧版） | 未列（待确认） | ❌缺失 | `CORE/mcp_servers.rs:1373-1378` 显式拒绝：`legacy SSE transport is not supported; use the streamable HTTP URL`；`:71` 类型枚举 | P2 | S | 默认保持显式拒绝并在错误里给迁移指引（现状已给）；仅当出现真实旧服务器时再加 `SseTransport`，加弃用警告 |
| WebSocket 传输 | 无 | 无 | ❌缺失（非差距） | `MCP/transports.rs:1-9` 只列 `stdio`/`in_memory`/`streamable_http`；`MCP/transports/` 仅三个文件 | P2 | L | 不实现：MCP 规范与两个参照实现都没有 WebSocket，做了也没有生态 |
| 单条消息大小限制 | 未列明 | 待确认 | ✅完整 | `MCP/transports/stdio.rs:412` `max_message_bytes`（8 MiB）；`MCP/transports/streamable_http.rs:293` | — | — | 保持；错误里带上实际字节数便于排查 |
| initialize 协议版本协商 | 支持（版本集合未列） | 待确认 | ✅完整 | `MCP/protocol_types.rs:104` `LATEST_PROTOCOL_VERSION`、`:110-115` `SUPPORTED_PROTOCOL_VERSIONS`（四版本）；`MCP/client.rs:1676` `connect` | — | — | 保持；版本升级只改常量并补协商测试 |
| 连接重试、会话恢复与 needs-auth 转换 | 支持（`/mcp` 重连；自动重试细节待确认） | 支持（启动失败提示；自动重试待确认） | ✅完整 | `BE/runtime.rs:7`、`:45-53` 重试范围、`:1447` `mark_needs_auth`、`:1510-1516`；`BE/index.rs:3164` `run_action`（`needs-auth` 前尝试 silent refresh） | — | — | 保持；可选 P2：重试次数/退避可配，默认不变 |
| ping 存活检查 | 使用（细节待确认） | 待确认 | ✅完整 | `MCP/client.rs:1969` `ping`、`:1567-1590` 预装 ping handler | — | — | 保持 |

### OAuth 与认证

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| OAuth 2.1 授权码 + PKCE S256 | 支持（`/mcp` 认证流程） | 支持（`codex mcp login`） | ✅完整 | `BE/oauth.rs:7`、`:1790` `sign_in_mcp_server`、`:1453-1461` 401/`insufficient_scope`、`:1649` 回调路径限制、`:1758-1808` scope 增量；`CORE/mcp_servers.rs:216-238` `McpOAuthConfig` | — | — | 保持；CLI 补 `--oauth-scope`/`--oauth-callback-url`/`--oauth-auth-server-metadata-url`，避免只能手改 JSON（P2 S） |
| 授权服务器发现、CIMD、RFC 8707 `resource`、RFC 9207 `iss` | 支持 OAuth 发现（细节待确认） | 待确认 | ✅完整 | `BE/oauth.rs:1061-1091` CIMD、`:1590` `iss` 校验、`:1758` `resource`、`:339` issuer 键；`CORE/mcp_servers.rs:216-238` `clientRegistration`/`authServerMetadataUrl` | — | — | 保持 |
| 凭据存储（按 server/URL/issuer 分层） | 系统凭据存储（格式待确认） | 待确认 | ✅完整 | `BE/oauth.rs:9-10`、`:321-340`、`:769` `auth_path`；落盘 `<agentDir>/mcp-auth.json`，键 `mcp__<namespace>\|<normalized URL>\|<issuer>` | — | — | 保持；P2 可接系统 keychain/secret service（当前明文 JSON，见 `DOC:422`） |
| token 刷新与跨进程锁 | 自动刷新（细节待确认） | 待确认 | ✅完整 | `BE/oauth.rs:122` `REFRESH_SKEW_MS=30_000`、`:45` 锁命名、`:583-601` `with_refresh_lock` | — | — | 保持 |
| `mcp login` / `logout` | `/mcp` 面板认证；CLI `login` 子命令待确认 | `codex mcp login` | ✅完整 | `BE/cli.rs:66` 默认 300s、`:110-156` 帮助；`BE/index.rs:3915` `handle_command` | — | — | 保持；补 CI 用非交互登录（device/手动回调）文档 |
| 用 Kiana provider token 代替 OAuth（`auth: {provider}`） | 无此概念 | 无此概念 | ✅完整 | `CORE/mcp_servers.rs:250-260` `McpAuthConfig`；`BE/runtime.rs:336` `uses_oauth`、`:254`、`:968` `needs_sign_in` | — | — | 保持；这是与参照实现的差异化能力，补一条端到端测试 |
| headers/env 的 `${NAME}` 与 `!command` 展开 | 支持 `${VAR}`（`!command` 待确认） | `env_http_headers`（值来自环境变量） | ✅完整 | `BE/runtime.rs:616` `resolve_headers_value`；`CFG/resolve_config_value.rs` 模板解析；`BE/cli.rs:895-897` `--bearer-token-env-var` 糖 | — | — | 保持；与下一行一起补“来源标记 + 脱敏” |
| 敏感变量展开结果脱敏 | 文档提到保护（范围待确认） | `env_http_headers` 避免明文（确认） | ❌缺失 | `BE/runtime.rs:616` 原样返回展开值；`grep -rn "redact\|mask\|sensitive" CFG/resolve_config_value.rs BE/` 无命中；`!command` 子进程继承完整父环境 | P1 | M | 解析时记录“值来自哪个变量/命令”，对命中 `*_KEY`/`*_TOKEN`/`*_SECRET`/`*_PASSWORD`/`*_CREDENTIAL*` 的值统一脱敏：`/mcp`、`mcp list --json`、错误文本、日志只显示 `***`；`!command` 复用 stdio 白名单环境；不提供默认放开的开关 |

### 配置、作用域与 CLI

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 全局 `mcp.json`（`mcpServers` + `autoEnableCodemode`） | `~/.claude.json`（全局/用户级） | `~/.codex/config.toml` 的 `[mcp_servers.<id>]` | ✅完整 | `BE/config.rs:393-500` `read_config_file`、`:556-600` `load_mcp_config`；`CORE/mcp_servers.rs:462-481` `McpServerConfigBase`（默认 `exposure=codemode`、`enabled=true`、`timeout=60`）；`DOC:164-252` | — | — | 保持；可选 P2：提供 JSON Schema 与 `kiana mcp validate`，让编辑器可补全 |
| 项目配置 `<cwd>/.kiana/mcp.json`（完整条目或最小覆盖） | `.mcp.json`（项目共享） | 无项目级（待确认） | ✅完整 | `BE/config.rs:92` `OVERRIDE_KEYS=["enabled","exposure","toolExposure"]`、`:267-269` `is_override`；`:556-600` 仅在 `project_trusted` 时加载；`DOC:41-54` | — | — | 保持；与项目逐项批准、local scope 一起设计 |
| 私有 local scope（个人、不入库） | 支持（`-s local`，写入 `~/.claude.json` 项目段） | 待确认 | ❌缺失 | `BE/cli.rs:973-980`：`-l` 实际写 `<cwd>/.kiana/mcp.json` 并打印 `project`；`BE/config.rs:99-106` `McpServerScope` 只有 `Global/Project/Extension` | P1 | M | 新增 `<agentDir>/mcp.local.json`，用规范化项目绝对路径作键（与 `trust.json` 的 path-keyed 风格一致）；合并顺序 global → project → local，local 支持完整条目与三键覆盖；CLI 改为 `-s/--scope global\|project\|local`，`--local` 保留兼容期但语义指向新私有 scope |
| 项目 server 初次使用逐项批准 | 支持（`enableAllProjectMcpServers`、`enabledMcpjsonServers`、`disabledMcpjsonServers`） | 待确认 | ❌缺失 | `BE/config.rs:556-600` 只有整项目 `project_trusted`；`CFG/settings/layers.rs:220-223` 与 `CFG/settings/strict.rs:260-267` 接受 `permissions.enabledMcpjsonServers`/`disabledMcpjsonServers`，但全仓无运行期消费者；`enableAllProjectMcpServers` 全仓无命中 | P1 | M | 在 `load_mcp_config` 前按 settings 逐 server 判定：新增 `permissions.enableAllProjectMcpServers` → 已有 `enabledMcpjsonServers`/`disabledMcpjsonServers` → 未决定时交互询问并把结果写回用户 settings；`/mcp` 显示 pending/allowed/denied |
| 配置错误收集（坏条目不影响其它 server） | 细节待确认 | 待确认 | ✅完整 | `BE/config.rs:398-430` 错误累积；`:556-600`；`BE/cli.rs:1141` `list` 输出 `errors` | — | — | 保持 |
| 配置写入原子性与并发锁 | 写入原子性待确认 | 待确认 | 🟡部分 | `BE/config.rs:66-74` 模块文档自述“没有临时文件 + rename”；`:796` `fs::write` 直接覆盖；无文件锁 | P1 | S | 临时文件 + `fsync` + `rename` 原子替换；读-改-写复用现有 `<file>.lock` 目录锁（`trust.json` 同款）串行化；失败保留旧文件并给出可恢复错误 |
| `mcp add` / `mcp remove` | 支持 | `mcp add` 支持；`remove` 待确认 | ✅完整 | `BE/cli.rs:813` `add`、`:830` 选项表、`:973-980` 目标文件；`:634-701` 分派 | — | — | 保持；补 `--scope`，并让 `add -l` 在写前完成信任检查（现状先写后查，见 `DOC:38`） |
| `mcp list`（真实连接、JSON 输出、失败退出码） | 支持 | 支持（`codex mcp list`） | ✅完整 | `BE/cli.rs:1141` `list`；`DOC:122-148` | — | — | 保持；JSON 增加 `source`/`scope`/`local` 后用于治理排障 |
| `mcp get <name>` | 支持（`claude mcp get`） | 待确认 | ❌缺失 | `BE/cli.rs:118-124` 子命令仅 `add/remove/list/login/logout` | P2 | S | `kiana mcp get <name> [--json] [--connect]`：输出 scope/source/生效配置（脱敏）/enabled/exposure/toolExposure/timeout/连接状态与工具；默认不连接 |
| `mcp add-json <name> '<json>'` | 支持 | 无（待确认） | ❌缺失 | 全仓 `grep "add-json\|add_json"` 无命中；`BE/cli.rs:118-124` | P2 | S | 复用 `validate_mcp_server_config` 与 `edit_mcp_servers`；支持 stdin `-`，失败不落盘 |
| 启动级总开关 `--no-mcp` | `--mcp-config`/`--strict-mcp-config`（全禁用旗标待确认） | `enabled=false` | ✅完整 | `CA/cli/args.rs:206-207`、`:584-585`、`:786`；`CA/app.rs:2215-2229` 关闭内置 `mcp` 扩展 | — | — | 保持；可选 P2 补 `--mcp-config <file>`/`--strict-mcp-config` 供 CI 与一次性配置 |
| 扩展/SDK 注册 MCP server | 插件 `.mcp.json` | 无插件机制（待确认） | ✅完整 | `EXT/types.rs:749-755` `register_mcp_server`/`unregister`/`get_mcp_servers`；`CORE/mcp_servers.rs:1493` `RegisteredMcpServer`、`:1537` `McpServerRegistry`；`CA/sdk_exports.rs:430-437` `createMcpExtension` | — | — | 保持；在 `mcp get/list` 中显示 `scope=extension` 与注册者 |
| agent frontmatter 的 `mcpServers` | subagent 用 `tools` 白名单选 `mcp__...`；独立 `mcpServers` 字段待确认 | 待确认 | ⚪stub | `SESS/agent_definition/mod.rs:163`/`:280` 字段、`:832` 解析键、`:1195-1223` `parse_mcp_servers`；唯一消费者是 `SESS/subagent/work.rs:1250` 的 debug 打印；工具可见性实际由 `SESS/subagent/canonical_tool.rs` 的 `mcp:server:*` 控制 | P1 | M | 二选一：实现为“子代理私有 server 集合”（引用全局/项目 + 内联配置，注册时限定作用域，按集合裁剪工具），或在解析期直接报错“尚未支持”；推荐实现，因为类型与解析已就绪，静默无效最伤用户 |
| server instructions / 系统提示 `mcp_servers` 段 | instructions 交给模型（注入方式待确认） | 待确认 | ⚪stub | `MCP/client.rs:1648` 读取 `instructions`、`:1825` 保存；`BE/index.rs:133` `MCP_SERVERS_SECTION`、`:138` 4096 字符预算、`:204` `McpServerConnectionInfo`、`:556-564` `server_summary`、`:609` `render_servers_section`；`:4121-4131` 注释自述 `BeforeAgentStart` 无写回通道；`BE/../lib.rs:13/138-139` 仅 re-export；`DOC:80`、`:222` 却宣称 description/instructions 出现在系统提示 | P1 | M | 给 `ExtensionEventResult::BeforeAgentStart` 增加 system prompt section 写回（或新增专用事件/上下文 API），把 `render_servers_section` 的结果写入 `mcp_servers`，并把 server `instructions` 纳入（description 第一行优先，instructions 截断在 4096 预算内）；同步修文档 |

### 工具、资源与提示

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 工具发现与命名（`mcp__server__tool`） | 支持 | 支持（自动发现） | ✅完整 | `BE/runtime.rs:1838` `refresh_tools`；`BE/tools.rs:121` `MAX_TOOL_NAME_LENGTH`、`:324` `create_mcp_tool_name`；`BE/config.rs` 命名空间冲突检查；`DOC:367-371` | — | — | 保持 |
| 结果转换（content/structuredContent/isError） | `isError` 作为工具错误（细节待确认） | 待确认 | ✅完整 | `BE/tools.rs:567` `create_mcp_result_schema`、`:1017` `convert_mcp_result`、`:1002-1054` truthy `isError` 语义；`:424-438` `$ref` 重基到 `structuredContent` | — | — | 保持 |
| 大输出截断与全文落盘 | 支持（10k 警告 / 25k 上限 / `MAX_MCP_OUTPUT_TOKENS`） | token 限制（名称待确认） | ✅完整 | `BE/tools.rs:127` `MCP_OUTPUT_MAX_BYTES=20*1024`、`:629` `limit_mcp_content`；`DOC:392-394` | — | — | 保持；可选 P2：加 `maxOutputBytes`（per-server）或 `KIANA_MCP_OUTPUT_MAX_BYTES`，全文落盘不变 |
| 资源三工具（list/templates/read） | 支持 | 文档未列（待确认） | ✅完整 | `BE/resources.rs:8-9`、`:343-354`；`BE/index.rs:1522` `sync_resource_tools`；`CORE/mcp_servers.rs:117-127` 工具名 | — | — | 保持 |
| `@` 引用 MCP 资源 | 支持（`@server:resource`） | 待确认 | ❌缺失 | `grep -rn "mention\|@mcp\|@server" SESS/ BE/resources.rs` 无 MCP 资源命中 | P2 | M | 在输入 mention provider 中并列 MCP 资源/模板（来自已连接服务器的 `resources/list`），选择后插入 `@<server>:<uri>`，提交时解析为 `read_mcp_resource` 结果；无资源时不显示 |
| resources `subscribe` / `list_changed` | 细节待确认 | 待确认 | ❌缺失 | `MCP/protocol_types.rs:226` 仅声明 `ResourcesCapability`；`BE/runtime.rs:1669`/`:1694` 只处理 tools/prompts；全仓 `grep "resources/subscribe\|resources/list_changed"` 无命中 | P2 | M | 处理 `notifications/resources/list_changed` 与 `updated`（刷新缓存与 `/mcp`）；对声明 `subscribe` 的 server 在首次读取某资源时按需订阅，会话结束 `unsubscribe`；不做全局订阅 |
| MCP prompts 注册为斜杠命令 | 支持（`/mcp__server__prompt`） | 未列（待确认） | ✅完整 | `BE/runtime.rs:1860` `refresh_prompts`；`BE/index.rs:1201-1425`、`:1230` `parse_prompt_arguments`、`:1383` `register_prompts`；`DOC:373-375` | — | — | 保持 |
| `tools/list_changed` 通知 | 细节待确认 | 待确认 | ✅完整 | `BE/runtime.rs:1669` | — | — | 保持 |
| `prompts/list_changed` 通知 | 细节待确认 | 待确认 | ✅完整 | `BE/runtime.rs:1694` | — | — | 保持 |
| elicitation（服务器向用户索取输入） | 支持 + elicitation hook | 待确认 | ❌缺失 | `MCP/protocol_types.rs:238-249` 只有类型字段；`MCP/client.rs` 无 elicitation handler，client capabilities 不声明 | P1 | M | 声明 `capabilities.elicitation`；处理 `elicitation/create`：交互模式走审批/表单 UI，非交互返回 `decline`；per-server `elicitation: "ask"\|"deny"`（默认 `ask`）；与权限审批同一套展示，避免钓鱼式索取 |
| sampling（服务器反向调用模型） | 未列（待确认） | 待确认 | ❌缺失 | 同上：`MCP/protocol_types.rs:238-249` 有类型，无 handler、不声明能力 | P2 | M | 暂不实现；若做，默认关闭，要求显式 `sampling: true`，并限制模型/最大 token，因为服务器可借此消耗配额或读取上下文 |
| completion / logging 协议方法 | 未列（待确认） | 待确认 | ⚪stub | `MCP/protocol_types.rs:258-270` `ServerCapabilities` 的 `completions`/`logging`、`:1899-1919` 解析；`MCP/client.rs:1287-1297` 只记录能力存在；无 `completion/complete` 与 `logging/setLevel` 方法 | P2 | S | 低优先；`logging/setLevel` 连接后按配置发送；`completion/complete` 用于 prompt 参数补全；先补协议方法与测试，再暴露 UI |
| MCP tasks（长任务） | 文档有 MCP tasks（字段待确认） | 待确认 | ❌缺失 | 全仓 `grep "tasks/\|taskId"` 在 `MCP/`、`BE/` 无命中 | P2 | L | 跟随 2025-11-25 的 tasks：后台任务 + `tasks/get`/`tasks/result`/`tasks/cancel`、`notifications/tasks/*`；工具调用超时可返回 task id，`/mcp` 展示运行任务；先核对规范与参照细节，避免自造协议 |
| 每服务器 `mcp.log` 与轮转 | `/mcp` 可查看（落盘细节待确认） | 待确认 | ✅完整 | `BE/index.rs:173` `log_path`、`:859-864`；`BE/runtime.rs:1587` logging 通知写文件；5 MiB 轮转见 `DOC:263` | — | — | 保持 |
| progress 通知与取消 | 细节待确认 | 待确认 | ✅完整 | `MCP/client.rs:28-29`、`:115-121`、`:327-426` | — | — | 保持 |
| roots（客户端工作区根） | 声明 roots（细节待确认） | 待确认 | ✅完整 | `MCP/client.rs:1567-1590` 预装 roots/ping handler；`BE/runtime.rs:1566-1580` 提供根列表 | — | — | 保持 |

### 暴露、权限与治理

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| deferred 暴露与 `tool_search` | 工具搜索/延迟加载（MCP 行为待确认） | 无（待确认） | ✅完整 | `BE/index.rs:1571`、`:1576-1630` `ensure_discovery_active`；`BE/../tool_search/index.rs:160-174` | — | — | 保持 |
| codemode 暴露 | code execution（形态待确认） | 待确认 | ✅完整 | `CORE/mcp_servers.rs:140` `McpExposure`、`:462-481`；`BE/index.rs:261-262`、`:305`、`:513`、`:1576`；`BE/../codemode/index.rs:188-209` | — | — | 保持；首轮提示“工具经 codemode 触达”，降低“工具没注册”的误判 |
| 逐工具 `toolExposure` 覆盖 | 无此概念（待确认） | 仅全局开关 | ✅完整 | `CORE/mcp_servers.rs:462-481`、`:889` `get_mcp_tool_exposure`；`BE/config.rs:92` | — | — | 保持；这是差异化能力 |
| `enabledTools`/`disabledTools` 过滤 | permission allowedTools/disallowedTools | `enabled_tools`/`disabled_tools` | ✅完整 | `BE/filter.rs:9-14`、`:27-29`、`:136-145` `McpToolDisabledError`；`BE/index.rs:1034-1040`、`:1110` 注册后与调用时二次检查 | — | — | 保持 |
| MCP annotations 影响权限 | 影响权限（细节待确认） | 待确认 | ✅完整 | `RES/mcp_annotations.rs:38` `apply_mcp_annotations`、`:91` `allows_persistent_approval`；`SESS/agent_session/tool_policy.rs:572`、`:645`；`approval.rs:465`；`SESS/subagent/permissions.rs:239` | — | — | 保持；注意只能收紧，已有测试覆盖 |
| MCP 权限规则（`ActionKind::Mcp` + 前后缀 `*`） | 支持 | `approval_policy` + `enabled_tools`（无逐工具名规则，待确认） | ✅完整 | `PERM/policy.rs:40`、`:1970` `tool_matches`；`PERM/request.rs:13`、`:355`、`:385` `classify` | — | — | 保持 |
| 企业策略 `allowedMcpServers`/`deniedMcpServers` | 支持 | 待确认 | ⚪stub | `CFG/settings/layers.rs:34`、`:826` `McpServerRule`、`:936` `McpServerDecision`、`:956-971` `ManagedPolicy`、`:1059-1091` `mcp_server_decision`（deny-first、空 allowlist 全拒、冲突拒）；`CFG/settings/strict.rs:260-275`；全仓除定义与测试无调用 | P1 | S | 把 `ManagedPolicy::mcp_server_decision` 接到 MCP 加载与调用两处：加载时过滤/标记 denied（`/mcp` 显示 `blocked by policy`），调用时二次拒绝；`kiana mcp list/login/logout` 同样执行；fail-closed 语义已实现，主要是传播与展示 |
| 会话内 `/mcp` 管理面板 | 支持 | TUI `/mcp` 待确认 | ✅完整 | `BE/index.rs:3915` `handle_command`、`:3164` `run_action`、`:556-564` `server_summary`；`DOC:312-318` | — | — | 保持；补 pending/denied/policy-blocked 状态以配合治理改造 |

### 运行时限制与其他

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| MCP server 模式（把 Kiana 暴露为 MCP server） | `claude mcp serve` | `codex mcp-server`（待确认） | ❌缺失 | `MCP/lib.rs` 顶部文档：client-only；`BE/cli.rs:118-124` 无 `serve` 子命令 | P2 | M | `kiana mcp serve` 用 stdio 暴露白名单工具/资源；复用 `kiana-mcp` 协议类型，但需要新增 server 端 transport 与 RPC 分发；作为集成入口，不阻塞核心 |
| 请求/工具超时（per-server） | `MCP_TIMEOUT` / `MCP_TOOL_TIMEOUT` | `tool_timeout_sec`（名称待确认） | ✅完整 | `MCP/client.rs:155` `DEFAULT_REQUEST_TIMEOUT_MS=30_000`、`:267` `McpClientOptions`；`BE/runtime.rs:1272` `timeout_ms`；`CORE/mcp_servers.rs:462-481` `timeout`（默认 60s） | — | — | 保持；可选 P2 加 `KIANA_MCP_TOOL_TIMEOUT` 环境变量，但 mcp.json 的 per-server `timeout` 保持最高优先级 |
| 启动等待/首提示超时可配置 | `MCP_TIMEOUT` 控制启动 | 待确认 | 🟡部分 | `BE/index.rs:139-140` `DEFAULT_STARTUP_WAIT_MS=10_000`、`:4116` `options.startup_wait_ms.unwrap_or(10_000)`、`:3622-3648` `wait_for_direct_servers`；`startup_wait_ms` 只能由 SDK 注入，mcp.json/CLI 无字段 | P1 | S | 增加 per-server `startupTimeout`（秒，默认 10）与顶层默认值，CLI 加 `--startup-timeout`；超时只影响首提示可见性并给 warning，不杀服务器；`mcp list` 复用同一值或 `--timeout` |
| MCP Apps（UI 资源渲染） | 未列（待确认） | 待确认 | ❌缺失 | `BE/resources.rs:8-9`、`:139-203` `is_mcp_app_resource`：过滤 `ui://` 与 `profile=mcp-app`；`:343-354` | P2 | L | 暂不支持；若做需要 UI 宿主与安全边界；先改为“资源可见但不渲染”的提示，而不是静默过滤 |

**缺口汇总**：P0 共 0 项；P1 共 9 项（敏感变量脱敏、私有 local scope、项目逐项批准、原子写入、agent `mcpServers`、系统提示注入、企业策略执行、启动超时、elicitation）；P2 共 11 项（旧版 SSE、WebSocket、`mcp get`、`mcp add-json`、`@` 资源引用、resources subscribe、sampling、completion/logging、tasks、MCP server 模式、MCP Apps）。已完成 41 项中多数只需回归测试与少量配置化增强。

## 用户现在怎么配置

### 1. 全局配置：`<agentDir>/mcp.json`

`<agentDir>` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖（`CORE/config.rs:178` 定义变量、默认目录见 `:1633`）。文件顶层是 `mcpServers` 对象，键名只允许 `^[A-Za-z0-9_-]+$`；另有一个文件级 `autoEnableCodemode`（布尔，默认 `true`）。格式是 Kiana 自己的 JSON（由 `kiana-json` 写出，字段名 camelCase）。

```json
{
  "autoEnableCodemode": true,
  "mcpServers": {
    "files": {
      "type": "stdio",
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp/docs"],
      "env": { "LOG_LEVEL": "info" },
      "cwd": ".",
      "exposure": "codemode",
      "description": "Read files under /tmp/docs",
      "enabled": true,
      "timeout": 60,
      "enabledTools": ["read_*"],
      "disabledTools": ["write_*"],
      "toolExposure": { "search": "direct" }
    },
    "api": {
      "type": "http",
      "url": "https://example.com/mcp",
      "headers": { "X-API-Key": "${API_KEY}" },
      "oauth": {
        "clientId": "预注册的 client id",
        "clientSecret": "${MCP_CLIENT_SECRET}",
        "callbackPort": 43210,
        "scope": "read write",
        "clientName": "kiana",
        "clientRegistration": "dcr",
        "authServerMetadataUrl": "https://auth.example.com/.well-known/oauth-authorization-server"
      },
      "exposure": "deferred"
    }
  }
}
```

字段清单（`CORE/mcp_servers.rs:216-260`、`:462-481`、`:519-640`）：

- stdio：`type`（可省；`stdio`）、`command`（必填，`~` 展开）、`args`、`env`、`cwd`。
- HTTP：`url`（必填，http/https）、`headers`、`oauth{clientId, clientSecret, callbackPort, callbackUrl, scope, clientName, clientRegistration, authServerMetadataUrl}`；或 `auth: { "provider": "<name>" }`（只允许全局文件）。
- 公共：`exposure`（`codemode`/`deferred`/`direct`/`hidden`，默认 `codemode`）、`toolExposure`（精确名优先，其次按插入顺序匹配 `*`）、`enabled`、`description`、`timeout`（秒，默认 60）、`enabledTools`/`enabled_tools`、`disabledTools`/`disabled_tools`（exclude 优先）。
- 校验：`validate_mcp_server_config`（`CORE/mcp_servers.rs:1317`）；`type:"sse"` 被拒绝（`:1373-1378`）。

### 2. 项目配置：`<cwd>/.kiana/mcp.json`

只有项目受信任时才读取（`BE/config.rs:556-600`）。可以写完整服务器，也可以只写覆盖条目：

```json
{
  "mcpServers": {
    "internal-tools": { "enabled": false },
    "files": { "exposure": "direct", "toolExposure": { "write_file": "hidden" } }
  }
}
```

覆盖条目不能含 `command`/`url`/`type`，只能设置 `enabled`、`exposure`、`toolExposure`（`BE/config.rs:92`、`:267-269`）；项目文件禁止 `auth`；同名条目替换全局条目；服务器名经 `-`/`_` 归一后不能冲突。

信任：`<agentDir>/trust.json` 是“项目绝对路径 → true/false/null”的扁平映射；启动参数 `--approve`/`-a`、`--no-approve`/`-na`，会话内 `/trust` 保存决定。`kiana mcp add -l` 会先写文件再查信任（`DOC:38`），且 `-l/--local` 实际写的是项目共享文件、打印 `project`（`BE/cli.rs:973-980`）。

### 3. CLI：`kiana mcp …`

```
kiana mcp add <name> [--url <url> | -- <command> [args...]]
  [-l|--local] [--env KEY=VALUE] [--cwd DIR] [--header KEY=VALUE]
  [--bearer-token-env-var NAME]
  [--oauth-client-id ID] [--oauth-client-secret SECRET]
  [--oauth-callback-port PORT] [--oauth-client-name NAME]
  [--exposure codemode|deferred|direct|hidden]
  [--description TEXT]
kiana mcp remove <name> [-l]
kiana mcp list [--json]
kiana mcp login <name> [--timeout <seconds>]
kiana mcp logout <name>
```

说明（`BE/cli.rs:110-156`、`:567-591`、`:634-701`、`:813-980`、`:1141`）：

- `--url` 与 `--` 后命令必须二选一；HTTP 专属选项不能用于 stdio，反之亦然。
- `--env`/`--header` 都是 `KEY=VALUE`（不是 `KEY: VALUE`），可重复、后写覆盖。
- `--bearer-token-env-var NAME` 会追加 `Authorization: Bearer ${NAME}`，并因此关闭该服务器的 OAuth。
- `--help`/`-h` 出现在**任意位置**都会打印帮助并返回 0，甚至 `--` 之后也拦截（`add x -- cmd --help` 不会写文件）。
- `add`/`remove` 直接改文件；`list`/`login` 会真实连接。`list` 对任一启用服务器未连上就退出 1，但仍打印完整报告。
- `login` 默认 300 秒；只适用于“有 `url`、无 `auth`、无 `Authorization` 头”的 HTTP 服务器。

会话内还有 `/mcp`、`/mcp login [server]`、`/mcp logout [server]`、`/mcp reconnect [server]`（`BE/index.rs:3915`、`:3164`）；MCP prompt 自动注册为 `/mcp__<server>__<prompt>`（`BE/index.rs:1383`）。

### 4. 权限与治理配置

- 工具权限规则：settings 的 `permissions.allow` / `deny` / `ask` 里写 `mcp__<server>__<tool>`，支持前后缀 `*`（如 `mcp__*`、`*__read`），例如 `"mcp__github__get_issue"`（`PERM/policy.rs:40`、`:1970`）。
- 已识别但**当前不生效**：`permissions.enabledMcpjsonServers`、`permissions.disabledMcpjsonServers`（settings schema 与 merge 已接受，`CFG/settings/layers.rs:220-223`、`CFG/settings/strict.rs:260-267`，但没有运行期消费者）；`enableAllProjectMcpServers` 全仓不存在。
- 已解析但**当前不生效**：企业 `permissions.allowedMcpServers` / `deniedMcpServers`（`McpServerRule` 支持 `serverName`/`serverCommand`/`serverUrl`，`ManagedPolicy::mcp_server_decision` 是 deny-first，但只有定义与测试）。
- 启动开关：`--no-mcp` 关闭整个 MCP 扩展（`CA/cli/args.rs:206-207`、`CA/app.rs:2215-2229`）；另有 `--tools`/`--exclude-tools`/`--no-tools`/`--no-extensions` 影响 MCP 工具可见性（`DOC:377-388`）。

### 5. 环境变量与落盘文件

| 入口 | 作用 |
| --- | --- |
| `KIANA_CODING_AGENT_DIR` | 改 `<agentDir>`，连带 `mcp.json`、`trust.json`、`mcp-auth.json`、`mcp.log` |
| `KIANA_SANDBOX_POLICY` | 显式沙箱策略；优先于按权限模式的默认 manager（`BE/runtime.rs:697-731`、`DOC:336`） |
| `KIANA_API_BASE_URL` | CIMD 的基地址 `…/oauth`；未设置时 CIMD 失败（`BE/oauth.rs:91-108`、`:1104`） |
| `<agentDir>/mcp-auth.json` | OAuth 凭据，明文 JSON；键 `mcp__<namespace>\|<normalized URL>\|<issuer>` |
| `<agentDir>/mcp.log` | 服务器 logging 通知；5 MiB 轮转到 `mcp.log.1` |
| `<agentDir>/trust.json` | 项目路径 → 信任布尔值 |

### 6. 扩展与 SDK

- 扩展：`registerMcpServer(name, config)` / `unregister` / `getMcpServers`（`EXT/types.rs:749-755`），注册项 `scope=extension`，不写回文件。
- SDK：`createMcpExtension(options)` 可注入 `loadConfig`、`createTransport`、`credentials`、`logPath`、`openUrl`、`updateConfig`、`startupWaitMs`、`sandbox`（`BE/index.rs:166-181`、`CA/sdk_exports.rs:430-437`）。这也是目前唯一能配置启动等待时长的入口。
- agent 定义：frontmatter `mcpServers` 会被解析（`SESS/agent_definition/mod.rs:1195-1223`），但没有任何运行期效果，只在 `SESS/subagent/work.rs:1250` 打印。

### 现存问题

1. **作用域不全且命名误导**：没有私有 local scope；`-l/--local` 实际写项目共享文件并按 `project` 报告（`BE/cli.rs:973-980`），用户很容易以为这是“仅自己可见”。
2. **治理键“看起来生效”**：项目级 `enabledMcpjsonServers`/`disabledMcpjsonServers` 与企业 `allowedMcpServers`/`deniedMcpServers` 都能通过校验甚至参与 merge，但运行期完全不消费；`enableAllProjectMcpServers` 不存在。这是安全预期差，不是普通功能缺失。
3. **写入不安全**：`fs::write` 直接覆盖，无临时文件 + rename、无锁（`BE/config.rs:66-74`、`:796`）；并发 `mcp add` 或写入中断可能留下半截配置。
4. **敏感值会回显**：`${NAME}` 与 `!command` 展开后原样进入 headers/clientSecret，`/mcp`、`mcp list --json`、错误与日志没有脱敏；`!command` 子进程还继承完整父环境。stdio 的 `env` 白名单只保护“没有显式配置”的场景。
5. **CLI 面窄且边界反直觉**：无 `get`/`add-json`/`--scope`/`--startup-timeout`/`--mcp-config`；任意位置 `--help` 拦截；`add -l` 先写后查信任；`--oauth-scope` 等只能手改 JSON。
6. **关键数值硬编码**：启动等待 10s（`BE/index.rs:139-140`）、工具输出 20 KiB（`BE/tools.rs:127`）、SSE 重连 1s/30s/5 次（`MCP/transports/streamable_http.rs:275-282`）都不可配。
7. **文档与代码不符**：`DOC:80`、`:222` 宣称 `description` 与 server `instructions` 出现在系统提示 MCP 段，但 `BeforeAgentStart` 没有写回通道（`BE/index.rs:4121-4131`），实际不会出现。
8. **命名与别名碎片化**：`enabledTools`/`enabled_tools` 双写、`type` 接受 `http`/`streamable-http`、`exposure` 接受旧别名 `codemode-deferred`，但没有 JSON Schema 或“配置诊断”入口统一解释这些差异。
9. **agent 级 MCP 配置静默无效**：frontmatter `mcpServers` 解析后丢弃，用户无法从输出判断是“没配”还是“没支持”。

## 建议的配置形态

总体原则：**沿用现有 `mcp.json` 格式与字段名，只做加法**；不引入 TOML、不换目录（项目固定 `.kiana/`）、不重命名已有键。新增能力优先落在“作用域 + 少量字段 + 几个 CLI 子命令”，避免再增加一套并行配置。

### 1. 三个作用域，合并顺序明确

| 作用域 | 路径 | 内容 | 是否入库 |
| --- | --- | --- | --- |
| global | `<agentDir>/mcp.json` | 完整服务器、`autoEnableCodemode`、默认值 | 是（用户主目录） |
| project | `<cwd>/.kiana/mcp.json` | 完整服务器或三键覆盖；禁止 `auth` | 是 |
| local | `<agentDir>/mcp.local.json` | 按规范化项目绝对路径分组的完整服务器或三键覆盖 | 否（永不入库） |

`mcp.local.json` 建议形状（与 `trust.json` 的 path-keyed 风格一致，便于实现与排障）：

```json
{
  "/home/me/work/api": {
    "mcpServers": {
      "internal": {
        "command": "/home/me/bin/internal-mcp",
        "args": ["--db", "dev"],
        "env": { "INTERNAL_TOKEN": "${INTERNAL_TOKEN}" }
      },
      "shared-db": { "enabled": false }
    }
  }
}
```

合并：global → project（受信任时）→ local；每层同名替换；local 条目遵守与项目相同的“三键覆盖”规则，但允许完整条目（包括 `auth`，因为文件在用户目录）。项目路径用 `canonicalize` 后的绝对路径，匹配失败即忽略并给一条 warning。这样既拿到 Claude Code `local` 的隐私性，又不把敏感配置写进工作区。

### 2. `mcp.json` 的增量字段

```json
{
  "autoEnableCodemode": true,
  "startupTimeout": 15,
  "mcpServers": {
    "files": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp/docs"],
      "startupTimeout": 30,
      "maxOutputBytes": 65536,
      "elicitation": "ask",
      "enabled": true,
      "exposure": "codemode",
      "description": "Read files under /tmp/docs"
    },
    "legacy-api": {
      "url": "https://legacy.example.com/mcp",
      "reconnect": { "initialDelayMs": 1000, "maxDelayMs": 30000, "maxRetries": 5 }
    }
  }
}
```

- `startupTimeout`（秒）：顶层默认 + per-server 覆盖；替代固定 10s。CLI 对应 `--startup-timeout`。
- `maxOutputBytes`：per-server 覆盖 20 KiB 默认值；全文仍落临时文件。
- `elicitation`：`"ask"`（默认）/`"deny"`；非交互环境一律 `decline`。
- `reconnect`：可选，保留现有默认值，只在需要兼容慢服务器时调整。
- 不新增 `enabled` 的同义键；`enabledTools`/`disabledTools` 保持 camelCase 为主，snake_case 作为兼容别名继续接受。
- 提供 `schemas/mcp.schema.json` 与 `kiana mcp validate`（或在 `kiana doctor` 中）统一解释字段、别名与校验错误；这比再加文档更有效。

### 3. 项目逐项批准：复用已有 settings 键

```json
{
  "permissions": {
    "enableAllProjectMcpServers": false,
    "enabledMcpjsonServers": ["github"],
    "disabledMcpjsonServers": ["untrusted-db"]
  }
}
```

行为：

1. 项目受信任后，逐个 server 按 `disabledMcpjsonServers` > `enabledMcpjsonServers` > `enableAllProjectMcpServers` 判定；都没命中则视为 pending。
2. 交互会话首次遇到 pending 时询问“允许/拒绝/永远允许/永远拒绝”，结果写回用户 settings 的 `enabledMcpjsonServers` / `disabledMcpjsonServers`。
3. 非交互/CI 遇到 pending 默认拒绝（fail-closed），并在启动日志与 `/mcp` 标明原因。
4. `kiana mcp list --json` 增加 `approval: "allowed" | "denied" | "pending" | "all"` 字段。
5. 若一次性信任所有项目 server，写 `enableAllProjectMcpServers: true`；它不覆盖显式 deny。

### 4. 企业策略：把已有判定接上，不再新增格式

```json
{
  "permissions": {
    "allowedMcpServers": [
      { "serverName": "github" },
      { "serverUrl": "https://mcp.corp.example/*" }
    ],
    "deniedMcpServers": [
      { "serverCommand": "*/untrusted-*" }
    ]
  }
}
```

行为（沿用 `ManagedPolicy::mcp_server_decision` 的既有语义）：

- deny-first：任何一条 deny 命中即拒绝，即使同时命中 allow。
- 配了 `allowedMcpServers` 但为空数组 → 全部拒绝；未配置 allowlist → 不额外限制。
- 无法判定（规则冲突、URL/命令解析失败）→ 拒绝。
- 加载、`mcp list`、`login`、工具调用四处统一执行；`/mcp` 显示 `blocked by policy: <rule>`。
- 企业配置来自 managed settings 层，用户设置不能覆盖；`--no-mcp` 仍可整体关闭，但不能绕过 deny 去连接。

### 5. CLI 目标形态

```
kiana mcp add <name> [--scope global|project|local] [--url <url> | -- <cmd> [args...]]
kiana mcp add-json <name> '<json>' [--scope global|project|local]
kiana mcp get <name> [--json] [--connect]
kiana mcp list [--json] [--scope global|project|local]
kiana mcp remove <name> [--scope global|project|local]
kiana mcp login <name> [--timeout <seconds>]
kiana mcp logout <name>
kiana mcp serve [--stdio]
```

- `--scope` 取代 `-l/--local`。兼容期：`-l/--local` 仍按旧的“项目共享文件”执行并打印弃用警告；下一个大版本把它改为 `--scope local` 的别名。文档同时明确 `--project`（新别名）与 `--scope local` 的区别，避免再次误导。
- `--transport stdio|http` 作为 `--url` 的显式替代；不改变现有 `--url`/`--` 二选一规则。
- `add-json` 走同一校验与原子写入；支持 `-` 从 stdin 读 JSON。
- `get` 默认不连接，只展示合并后的生效配置（敏感值 `***`）；`--connect` 才探测状态与工具。
- `--help` 只在子命令解析前、且不在 `--` 之后拦截；至少保证 `add x -- cmd --help` 能透传。

### 6. 行为型默认值（无需新配置）

- **敏感值脱敏**：解析层给每个值记录来源（literal/env/command）；命中敏感名或来源是 `!command` 的值，在 `/mcp`、`mcp list --json`、`mcp get`、错误、日志中统一替换为 `***`；`!command` 子进程使用 stdio 白名单环境而非完整父环境。不提供“显示明文”开关。
- **系统提示注入**：扩展事件增加 `systemPromptSections` 写回，`render_servers_section` 注入 `mcp_servers`；description 第一行优先，未配置时用 server `instructions`；总量 4096 字符，超出按服务器截断并标 `…`。
- **原子写**：所有 `mcp.json`/`mcp.local.json`/`trust.json` 写入走 temp + `fsync` + `rename`，并用 `<file>.lock` 串行化读-改-写。
- **通知补全**：`resources/list_changed`、`resources/updated` 至少使缓存失效并刷新 `/mcp`；`tools/list_changed`/`prompts/list_changed` 保持现状。

### 7. 迁移与兼容

- 旧 `mcp.json`、`.kiana/mcp.json`、`trust.json`、`mcp-auth.json` 无需迁移；新字段全部可选。
- `mcp.local.json` 首次写入时创建，权限 `0600`；不存在时静默跳过。
- `-l` 语义切换必须走弃用期 + 明确警告，不能静默改变“写到哪个文件”。
- 新增 settings 键（`enableAllProjectMcpServers`）必须先于运行期消费落地，避免再出现“schema 接受但没人用”。

## Kiana 独有能力

以下能力在 Claude Code / Codex 的公开文档中没有等价物，或组合方式不同；实现均在 Kiana 自有 crate 中，可作为产品差异点。

1. **默认 codemode 暴露 + 可关闭的自动激活**：MCP 工具默认不直接进模型工具表，而是从 codemode 脚本调用；`autoEnableCodemode` 只控制 codemode 这一条激活路径，`deferred` 自动激活 `tool_search` 则没有开关（有意的不对称）。证据：`CORE/mcp_servers.rs:462-481`、`BE/index.rs:261-262`、`:4116`；`DOC:284-288`。
2. **逐工具 `toolExposure`**：精确工具名优先，其次按插入顺序匹配含 `*` 的模式，可为单个工具选择 codemode/deferred/direct/hidden。证据：`CORE/mcp_servers.rs:462-481`、`:889`。
3. **项目最小覆盖条目**：项目文件可以用 `{ "enabled": false }` 这类三键覆盖改写全局服务器，而不复制整份配置。证据：`BE/config.rs:92`、`:267-269`；`DOC:44-51`。
4. **stdio 子进程“权限模式 → 沙箱策略”映射 + 环境白名单 + 敏感名剥离**：`read-only`→`read-only`、`workspace`→`workspace-write`、`bypass`→`danger-full-access`，后端不可用时 fail-closed；环境只继承白名单并剥离 `*_KEY|*_TOKEN|*_SECRET|*_PASSWORD|*_CREDENTIAL*`。证据：`BE/runtime.rs:684-731`、`MCP/transports/stdio.rs:234-252`、`DOC:320-359`。
5. **每服务器 `mcp.log` 与 5 MiB 轮转**：服务器 logging 通知独立落盘，stderr 尾部还会附在连接失败错误里。证据：`BE/index.rs:173`、`:859-864`；`BE/runtime.rs:1587`。
6. **MCP annotations 编译进权限策略**：`readOnlyHint`/`destructiveHint`/`openWorldHint` 只能收紧不能放宽；`destructive`/`openWorld` 强制询问，显式 deny 优先。证据：`RES/mcp_annotations.rs:38`、`:91`；`SESS/agent_session/tool_policy.rs:572`、`:645`。
7. **OAuth 凭据分层键 + 跨进程刷新锁 + CIMD**：键包含 namespace、规范化 URL 与 issuer，issuer 变化不会误用旧 token；刷新用 `<agentDir>/mcp-auth-refresh-<sha256 16>.lock` 互斥，过期锁可接管。证据：`BE/oauth.rs:9-10`、`:45-47`、`:583-601`。
8. **`enabledTools`/`disabledTools` 调用时二次校验**：注册前过滤一次，每次调用再检查一次，运行中改配置也不会让已注册工具绕过。证据：`BE/filter.rs:136-145`；`BE/index.rs:1034-1040`、`:1110`。
9. **`auth: { provider }` 用 Kiana provider token 代替 OAuth**：适合内部 HTTP MCP 直接复用已有的 Kiana 登录态，而不是再走一遍 OAuth。证据：`CORE/mcp_servers.rs:250-260`；`BE/runtime.rs:336`、`:968`。
10. **MCP 作为可复用 crate + 扩展注册接口**：`kiana-mcp` 与产品解耦，扩展可用 `registerMcpServer` 动态注入服务器（`scope=extension`，不写回文件），SDK 还能注入 transport/credentials/sandbox。证据：`MCP/lib.rs` 顶部文档、`EXT/types.rs:749-755`、`BE/index.rs:166-181`、`CA/sdk_exports.rs:430-437`。

> 说明：以上“独有”是相对当前公开文档的判断；Claude Code 的 code execution、tool search、plugin `.mcp.json` 有相近能力，但默认值、逐工具覆盖、项目三键覆盖、沙箱映射与凭据分层这几组组合未见于其文档。若后续官方补齐，应按“差异化”而非“独占”维护。
