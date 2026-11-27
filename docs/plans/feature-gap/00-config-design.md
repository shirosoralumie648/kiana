# Kiana 统一配置设计

> 审计对象：`/home/ctyun/code/kiana`，分支 `integration-hardening`，基线 2026-11-25。
> 方法：只读静态阅读，未构建、未测试；以代码为准，`docs/` 与 `17-config.md` 只作线索。
> 本文分三部分：先给**现状完整清单**（§1）与**问题**（§2），再给**目标设计**（§3–§4），最后给**用户入口与迁移**（§5–§6）。
> 示例从 Kiana 现有 `settings.json` 格式演进：保留严格 JSON 与现有目录根，只增加命名空间、别名与版本字段；改变现有格式的地方都在 §3.2/§3.4/§6 说明理由。

## 1. 现状：配置入口完整清单

### 1.1 配置文件与路径

仓库根 = `/home/ctyun/code/kiana`；`<agentDir>` 默认 `~/.kiana/agent`，可由 `KIANA_CODING_AGENT_DIR` 整体改目录（`crates/kiana-core/src/config.rs:1638-1666` 的 `get_agent_dir`，`get_settings_path`/`get_models_path`/`get_auth_path` 都由它派生）。

| # | 入口 | 路径 | 格式 | 作用 | 当前优先级/生效范围 | 代码位置 |
|---|---|---|---|---|---|---|
| 1 | 全局 settings | `<agentDir>/settings.json` | 严格 JSON；`kiana_json::js_parse::parse` 读，`JSON.stringify(value,null,2)` 字节稳定写 | 运行期 59 个类型化键；文件输入 `SettingsInput` 为 61 项（另含迁移前 `queueMode`/`websockets`）+ 原始键（permissions/hooks/cron/continuity/loopGuard/budget 等） | SettingsManager Global（两源中较低）；ConfigLayers User(40)；总是读 | `crates/kiana-config/src/settings/storage.rs:115` `global_settings_path`；`settings/mod.rs:674` `deep_merge_settings`、`:1343` `with_settings` |
| 2 | 项目 settings | `<cwd>/.kiana/settings.json` | 严格 JSON | 项目共享设置 | SettingsManager Project（更高）；ConfigLayers Project(50)；仅项目受信时读 | `settings/storage.rs:120` `project_settings_path`；`agent_session/setup.rs:40-100` |
| 3 | 项目本地 | `<cwd>/.kiana/settings.local.json` | 严格 JSON | 个人覆盖 | **只有** ConfigLayers Local(60)（permissions/hooks/workspace roots/fingerprint）；类型化 getter 不读；仅受信时读 | `settings/layers.rs:154` `standard_path`；`setup.rs:40-100`（注释明确 SettingsManager 不读） |
| 4 | System | `/etc/kiana/settings.json`（Windows `%ProgramData%\kiana\settings.json`） | 严格 JSON，严格 schema | 主机默认/策略 | 仅 policy 管线；ConfigLayers System(10)；strict | `layers.rs:144-195`；`settings/strict.rs` |
| 5 | Managed | `/etc/kiana/managed-settings.json` | 同上 | 管理员下发 | ConfigLayers Managed(20)；仅 permissions 有合并后策略重放（`layers.rs:1320`） | 同上 |
| 6 | Enterprise | `/etc/kiana/enterprise-settings.json` | 同上 | 企业策略 | ConfigLayers Enterprise(30) | 同上 |
| 7 | 模型目录 | `<agentDir>/models.json` | JSONC（仅 `//` 行注释与尾逗号）；一次校验最多 8 条错误 | provider/model 目录、密钥、baseUrl、模型能力 | 单文件，无分层；启动读 + 校验，解析错误不阻断启动；无文件监听、无回写（动态状态在 `models-store.json`） | `crates/kiana-config/src/models/config_file.rs:821`（`MAX_ERRORS=8`）、`:1148-1277`（load/get）；`crates/kiana-core/src/config.rs` `get_models_path` |
| 8 | 凭据 | `<agentDir>/auth.json` | JSON；目录 0700、文件 0600 | API key/OAuth 凭据 | 文件锁（目录锁，非进程内 mutex）+ 单次共享重载（tokio watch 通道，不是文件监听）；与 env 凭据按来源优先级 | `crates/kiana-config/src/auth/storage.rs:815`（`FileAuthStorageBackend`，权限位 `:855/896/920-932`）、`crates/kiana-config/src/auth/lock.rs`；来源优先级 `crates/kiana-ai/src/auth/resolve.rs` |
| 9 | MCP 全局 | `<agentDir>/mcp.json` | JSON，`mcpServers` 对象 | MCP server 定义 | 全局；项目同名只能覆盖 `enabled`/`exposure` 等有限键 | `crates/kiana-builtin-extensions/src/mcp/config.rs:6-10/566-574` |
| 10 | MCP 项目 | `<cwd>/.kiana/mcp.json` | 同上 | 项目 server | 仅受信时读；不能覆盖全局的 command/url；`auth` 只允许全局 | `mcp/config.rs:158/532-536/556-580` |
| 11 | 信任 | `<agentDir>/trust.json` | 严格 JSON，字节稳定；目录→true/false/null | 项目信任缓存 | CLI 覆盖 > 缓存 > `defaultProjectTrust`；逐目录继承父目录 | `crates/kiana-config/src/trust/manager.rs:187/227`（`find_nearest_trust_entry`/`get_project_trust_options`） |
| 12 | 快捷键 | `<agentDir>/keybindings.json` | JSON；扁平 id→string 或 [string]；跳过 `$schema` | 键位覆盖 | 只读 agentDir；带迁移；解析失败静默当作无用户键位，非法值静默丢弃 | `crates/kiana-config/src/keybindings/mod.rs:62-70` |
| 13 | 模型状态 | `<agentDir>/models-store.json` | JSON | 模型目录缓存/启用状态 | 单文件 | `crates/kiana-coding-agent/src/migrations.rs` |
| 14 | 会话状态 | `<sessionDir>/...`（默认 agentDir/sessions） | 自有会话格式 + JSONL | 会话/树/队列持久化 | 运行期只读配置、状态另存 | `crates/kiana-session/src/persistence/` |
| 15 | 日志 | `<agentDir>/logs/kiana.log` | 文本 | 运行日志 | `KIANA_LOG`；8 MiB/文件、共 5 个文件（含活跃文件） | `crates/kiana-config/src/logging.rs:59/62`（`DEFAULT_MAX_LOG_BYTES`/`DEFAULT_MAX_LOG_FILES`）；初始化 `app.rs:263` |
| 16 | 资源目录 | `<agentDir>/{agents,skills,prompts,themes,tools,bin,extensions}`、`<cwd>/.kiana/{agents,skills,prompts}`、`/etc/kiana/agents` | 文件/目录 | agent、skill、prompt、theme、扩展 | 多根合并；项目根**不检查信任** | `agent_definition/mod.rs:469-483` |

补充：`<agentDir>` 与项目 `.kiana` 还存放计划、memory、worktree、continuity、audit 等状态（本文 §3.1 统一列出，但它们是状态不是配置）。

### 1.2 `settings.json` 的类型化键（`SettingsInput` 61 项 / 运行期 59 项）

由 `settings_object!` 宏声明（`crates/kiana-config/src/settings/schema.rs:839-900`）。下面是 `SettingsInput`（文件输入）的 61 项；迁移后运行期 `Settings` 去掉 `queueMode`/`websockets`，为 59 项。未列出的键进入 `extra` 且原样写回：

```
$schema, lastChangelogVersion, defaultProvider, defaultModel, defaultThinkingLevel,
modelThinkingLevels, transport, sessionShareDestination, steeringMode, followUpMode,
theme, compaction, branchSummary, retry, hideThinkingBlock, showCacheMissNotices,
externalEditor, shellPath, quietStartup, defaultProjectTrust, shellCommandPrefix,
npmCommand, collapseChangelog, enableInstallTelemetry, enableAnalytics, trackingId,
packages, extensions, deviceId, skills, prompts, themes, enableSkillCommands,
terminal, images, ui, notifications, enabledModels, defaultTools, doubleEscapeAction,
treeFilterMode, thinkingBudgets, editorPaddingX, outputPad, autocompleteMaxVisible,
showHardwareCursor, markdown, warnings, codemode, sessionDir, httpProxy,
httpIdleTimeoutMs, cacheWarming, websocketConnectTimeoutMs, tuiMode,
fullscreenExitOutput, fullscreenScrollbar, fullscreenCopyOnSelect,
fullscreenWheelScrollLines, queueMode, websockets
```

对象型键的子字段见同文件：`CompactionSettings`（`enabled/reserveTokens/keepRecentTokens/modelOverrides`）、`BranchSummarySettings`（`enabled/reserveTokens/skipPrompt`）、`RetrySettings`（`enabled/maxRetries/baseDelayMs/maxAgentDelayMs/maxRetryDelayMs/provider{timeoutMs,maxRetries,maxRetryDelayMs}`）、`TerminalSettings`、`ImageSettings`、`UiSettings{locale}`、`NotificationsSettings{enabled}`、`ThinkingBudgetsSettings`、`MarkdownSettings{codeBlockIndent,mermaid}`、`WarningSettings{anthropicExtraUsage}`、`CodemodeSettings{mode,inlineBudget}`、`SkillsSettings`（`skills` 既可是数组也可是对象：`enableSkillCommands/customDirectories`）。

**不在类型化表里、但被运行期直接读取的原始键**（`extra`）：`permissions`、`hooks`、`cron`、`continuity`、`loopGuard`、`budget`、`tools.applyPatch.models`、`allowedHttpHookUrls`、`httpHookAllowedEnvVars`、`output_language`、`language`，以及各分节提案里尚未落地的命名空间。它们是「今天能写、但只有部分代码读」的主要来源。

### 1.3 其他配置文件格式

| 文件 | 根形状 | 关键字段 | 备注 |
|---|---|---|---|
| `models.json` | `{"providers": {...}}` | provider: `name/baseUrl/apiKey/api/models[]`；model: `id/name/reasoning/input/cost/contextWindow/maxTokens` | JSONC；程序只做受控写回；支持 `envHttpHeaders` 等扩展提案 |
| `auth.json` | provider→凭据对象 | `type/apiKey/access/refresh/expires` 等 | 机器管理，不手改；0700/0600 |
| `mcp.json` | `{"mcpServers": {name: {...}}}` | stdio: `command/args/env`；HTTP: `url/headers/type`；通用: `enabled/exposure/auth` | 与 Claude Code/Codex 的 `mcpServers` 形状兼容 |
| `trust.json` | `{"/abs/path": true|false|null}` | 逐目录、父目录继承 | 字节稳定写入 |
| `keybindings.json` | `{"$schema": "...", "app.clear": "ctrl+l", ...}` | 动作 id → 键位字符串或数组 | 动作 id 如 `app.interrupt`、`app.session.new` |

### 1.4 用户可见的环境变量

测试专用变量（`KIANA_E2E_*`、`KIANA_FAKE_*`、`KIANA_TEST_*`、`KIANA_*_CHILD` 等）不在下表。

| 分组 | 变量 | 作用 | 当前语义问题 |
|---|---|---|---|
| 目录 | `KIANA_CODING_AGENT_DIR`、`KIANA_CODING_AGENT_SESSION_DIR`、`KIANA_MODEL_DATA_DIR`、`KIANA_MANAGED_INSTALL_ROOT`、`KIANA_BIN` | 重定位用户目录/模型数据/安装根 | 只影响用户作用域，不影响项目 `.kiana`；无诊断输出 |
| 模型 | `KIANA_PROVIDER`、`KIANA_MODEL`、`KIANA_API_BASE_URL`、`KIANA_REASONING_LEVEL` | 临时选择 provider/model/端点/思考级别 | 与 settings 的优先级没有统一文档；部分路径直接覆盖 |
| 权限/沙箱 | `KIANA_PERMISSION_MODE`、`KIANA_PERMISSIONS`、`KIANA_SANDBOX`、`KIANA_SANDBOX_POLICY`、`KIANA_BWRAP` | 权限模式/规则、沙箱开关/策略/后端 | `KIANA_SANDBOX_POLICY` 今天近似绝对覆盖；与 settings 冲突时行为未定义 |
| 功能开关 | `KIANA_MEMORY`、`KIANA_MEMORY_AUTO_EXTRACT`、`KIANA_CRON`、`KIANA_CONTINUITY`、`KIANA_CONTINUITY_{EXECUTION,CHECKPOINTS,BACKGROUND,WORK,ACCEPTANCE,DIR}`、`KIANA_BACKGROUND_CONCURRENCY`、`KIANA_EXPERIMENTAL` | 启用记忆/自动提取/cron/continuity/后台/实验特性 | 有的是默认值、有的是硬开关；无统一分类 |
| 运维 | `KIANA_LOG`、`KIANA_OFFLINE`、`KIANA_TELEMETRY`、`KIANA_SKIP_VERSION_CHECK`、`KIANA_TUI_DEBUG`、`KIANA_TUI_DEBUG_REDRAW`、`KIANA_FIRST_RUN`、`KIANA_ATTRIBUTION` | 日志、离线、遥测、版本检查、TUI 诊断 | 同上 |
| 界面/集成 | `KIANA_LANG`、`KIANA_OUTPUT_LANGUAGE`、`KIANA_IDE`、`KIANA_IDE_DIR`、`KIANA_OAUTH_CALLBACK_HOST`、`KIANA_RADIUS_GATEWAY`、`KIANA_SHARE_VIEWER_URL` | locale/输出语言、IDE 握手、OAuth/分享端点 | 语言有两个变量，语义重叠 |
| 网络代理 | `HTTP_PROXY`、`HTTPS_PROXY`、`NO_PROXY`、`ALL_PROXY` | 标准代理变量 | 与 settings `httpProxy` 的优先级只散落在代码里 |
| 厂商凭据 | `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN`/`ANTHROPIC_OAUTH_TOKEN`、`OPENAI_API_KEY`、`GEMINI_API_KEY`、`AZURE_OPENAI_API_KEY`、`AWS_*`、`OPENROUTER_API_KEY`、`GROQ_API_KEY`、`MISTRAL_API_KEY`、`DEEPSEEK_API_KEY`、`XAI_API_KEY`、`GOOGLE_CLOUD_*` | provider 认证 | 与 `auth.json` 的来源优先级分散在 `kiana-ai` 各 provider |
| OpenTelemetry | `OTEL_EXPORTER_OTLP_ENDPOINT`、`OTEL_EXPORTER_OTLP_{TRACES_,}HEADERS`、`OTEL_EXPORTER_OTLP_PROTOCOL`、`OTEL_SERVICE_NAME`、`OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | OTel 导出 | 最高优先级；与 settings `telemetry` 提案尚未统一 |

### 1.5 CLI 参数（与配置相关）

全部在 `crates/kiana-coding-agent/src/cli/args.rs` 手工解析（clap `Parser`，无子命令）：

```
模型：--model/-m, --provider, --thinking, --models, --api-key
工具：--tools/-t, --exclude-tools, --no-tools, --no-builtin-tools,
      --no-mcp, --no-extensions, --no-skills, --no-themes,
      --no-prompt-templates, --no-context-files
权限：--permission-mode, --allow, --deny, --add-dir, --yes/-y,
      --approve, --no-approve
会话：--continue/-c, --resume/-r, --session, --session-id, --session-dir,
      --fork, --name, --no-session, --export
运行：--mode, --plan（仅扩展示例，非内建）, --serve, --serve-addr, --serve-token,
      --max-turns, --max-tokens, --max-cost-usd, --max-wall-clock-ms,
      --no-loop-guard, --loop-guard-stop, --offline, --verbose
提示：--system-prompt, --append-system-prompt, --extension, --skill, --prompt-template
界面：--theme, --use-theme, --tui-mode
杂项：--help/-h, --version, --list-models, --flag/--long/--foo（扩展自定义参数示例）
```

### 1.6 应用内配置表面

| 入口 | 能做什么 | 缺口 |
|---|---|---|
| `/settings` | 打开设置菜单（25 个内建命令之一，`crates/kiana-core/src/slash_commands.rs:114`） | 只覆盖部分键；不显示来源；不写 `settings.local.json` |
| `/permissions` | 查看权限策略快照与模式；可改 mode/add-dir（面板命令，不在 25 项内建表内：`kiana-interactive/src/interactive_mode/commands/panels.rs:30`、`commands/permissions.rs:1`） | 快照来自引擎，不能编辑规则对象；无 origin |
| `/trust` | 项目信任 | 与 `.kiana/agents` 加载不一致（后者不查信任） |
| `/reload` | 重载资源 | 不重载 settings |
| `kiana config` | **包/资源管理 TUI**（`package_manager_cli.rs:2078-2086`） | 与「配置」语义冲突 |
| `kiana doctor` | 11 项环境检查（`doctor.rs`） | 不检查配置层/版本/未知键/策略锁 |
| RPC/daemon | 会话与事件 | 无 config get/set/explain |

### 1.7 合并与写入的现状

- 合并：`SettingsManager` 只做 Global→Project 两层深合并（`settings/mod.rs:674/757/1421`）；`ConfigLayers` 做九层合并（`layers.rs:17/108-116`），但只被 permissions/hooks/workspace roots/fingerprint 消费。
- 数组：默认替换；表驱动特例 `layers.rs:212` `array_merge_mode` 把集合型键设为 ConcatDedup：`permissions.rules/allow/deny/ask/addDirs/additionalDirectories/workspaceRoots`、MCP allow/deny、`extensions/prompts/themes/packages/skills/enabledModels/defaultTools`、所有 `hooks.*`；`defaultTools` 另支持 `+name`/`-name` 修饰符。
- 策略：只有 `permissions.rules` 在合并后重放 managed 规则（`layers.rs:1320` `merge_policy_subtree`）；其它安全键没有等价机制。
- 写入：`storage.rs` 同时存在普通 `with_lock`（截断写，`:133/:255`）与 `with_lock_atomic`（temp+rename，`:83/:188/:329`）；调用点不一致。

## 2. 现有问题

| # | 问题 | 证据 | 影响 |
|---|---|---|---|
| P1 | **两条配置管线**：SettingsManager（Global+Project）与 ConfigLayers（九层）互不相通 | `settings/mod.rs:674/1343`；`setup.rs:40-100`；`layers.rs:17` | 同一个键在两个地方有不同值；新功能不知道该读哪边 |
| P2 | `settings.local.json` 与管理层类型化键**写了不生效** | `setup.rs:40-100`（Local 只进 ConfigLayers）；`layers.rs:154` | 用户/管理员最常见的覆盖手段失效，且无告警 |
| P3 | 管理层优先级在合并序里低于 User/Project/Local | `layers.rs:108-116`（Managed 20 < User 40） | 安全策略可被普通用户覆盖；目前只有 permissions 靠 `merge_policy_subtree` 补救 |
| P4 | 无 CLI 配置覆盖；`-c` 被 `--continue` 占用 | `args.rs:144-145/374-375/761`；`permissions_api.rs:68-77`（CliFlag 只是来源标签） | 无法在 CI/脚本里临时改键；只能改文件 |
| P5 | 没有运行期 schema/未知键诊断 | 手写校验器已存在（`settings/schema.rs:1046` `validate_settings_schema`），但只有测试调用（`crates/kiana-config/tests/settings_migrations.rs:422`、`tests/config_schemas.rs:24`），生产加载/重载路径从不校验；校验器本身放行未知键 | 拼错键名静默无效；编辑器无补全 |
| P6 | 无文件监听/热重载 | 全仓无文件 watcher（无 `notify`/`RecommendedWatcher`）；`models/config_file.rs` 无 reload；auth 的 `tokio::sync::watch` 只是共享重载结果的通道（`crates/kiana-config/src/auth/storage.rs:14/57`） | 改配置要重启；桌面/GUI 无法实时反映 |
| P7 | 命名冲突：`kiana config` 是包管理；`-c` 是 continue；`--use-theme` vs `theme`；`--permission-mode` vs `permissions.mode`；`statusline` vs `statusLine` | `package_manager_cli.rs:2078-2086`；`args.rs:144`；20-ops 分节 | 文档/脚本/用户预期互相打架 |
| P8 | 无 `env` 键、无 profiles、无版本字段 | 运行期 schema 59 键无这些；`migrations.rs` 是一次性迁移函数集合（auth/sessions/commands/keybindings/tools/extensions），没有文件版本号 | 环境注入只能靠 shell；切换场景靠手改文件；无法判断文件版本 |
| P9 | 别名/旧键散落：`shellPath`、`shellCommandPrefix`、`httpProxy`、`cacheWarming`、`skills` 数组/对象、`queueMode`、`websockets` | `crates/kiana-config/src/settings/schema.rs:852-900`；17 分节 | 同一语义多入口；迁移靠一次性代码 |
| P10 | 状态与配置混放；`auth.json` 兼具凭据存储与运行时凭证状态 | §1.1 表；`crates/kiana-config/src/auth/storage.rs`、`crates/kiana-ai/src/auth/credential_store.rs`（运行时协调） | 备份/同步/权限边界难做；GUI 容易误编辑 |
| P11 | 部分写入非原子、无冲突检测 | `storage.rs:133/:255` vs `:83/:188` | 崩溃可能留下半截文件；两个进程同时改会互相覆盖 |
| P12 | `null` 不表示删除；类型错误的值留在 `extra` 且仍写回 | `schema.rs:210` 注释；`deep_merge_settings` | 用户以为删掉了键，实际只是隐藏；坏值长期潜伏 |
| P13 | 文档漂移 | `layers.rs:79` 与 `setup.rs:45` 注释写 `~/.kiana/settings.json`，实际是 `~/.kiana/agent/settings.json`（`core/config.rs:1638-1666`） | 用户把文件放到错的位置，且没有诊断 |
| P14 | 项目资源目录不查信任 | `agent_definition/mod.rs:469-483` `with_default_roots` 无条件加入 `Project` 根；对比 MCP 的受信检查 `mcp/config.rs:158/556-580` | 未受信仓库可注入 agent/skill，属于策略绕过 |
| P15 | 无配置变更审计 | 无 `config` 审计文件 | 企业无法回答「谁在何时改了哪个键」 |

## 3. 目标设计

### 3.1 目录布局

四个作用域 + 两个策略文件族；`<agentDir>` 可被 `KIANA_CODING_AGENT_DIR` 重定位，项目作用域始终相对 `<cwd>`。

```
<agentDir> = ~/.kiana/agent                 # 全局（用户）
  settings.json                             # 用户设置（可手写；$schema + settingsVersion）
  models.json                               # JSONC，用户模型目录
  auth.json                                 # 机器管理，0600
  mcp.json                                  # 全局 MCP
  mcp.local.json                            # 新增：按项目规范路径索引的本地 MCP（跨项目保留）
  trust.json                                # 信任缓存
  keybindings.json
  AGENTS.md                                 # 用户全局项目指令（新增约定）
  agents/  skills/  prompts/  themes/  tools/  bin/
  plans/                                    # planning.plansDirectory 默认
  memory/                                   # 用户记忆根（MEMORY.md + topics/）
  logs/  sessions/  audit/  ide/  continuity/  worktrees/

<project>/.kiana                            # 项目共享（提交到仓库）
  settings.json                             # 只写项目相关的覆盖项
  mcp.json
  AGENTS.md                                 # 项目指令（也可用仓库根 AGENTS.md）
  agents/  skills/  prompts/  hooks/hooks.json
  plans/  memory/                           # 仅受信且 memory.projectDir 开启时使用

<project>/.kiana                            # 项目本地（个人，加入 .gitignore）
  settings.local.json
  mcp.local.json?                           # 可选；默认集中在全局 mcp.local.json

/etc/kiana                                  # 主机/企业（策略）
  settings.json                             # System
  managed-settings.json                     # Managed
  enterprise-settings.json                  # Enterprise
  managed-settings.d/*.json                 # 新增：按文件名排序合并，冲突报诊断
  agents/                                   # 策略 agent
  managed-instructions.md                   # 新增：不可移除的策略指令
```

规则：
- 全局/项目/本地三者的**文件名不变**；新增的只有 `mcp.local.json`、`managed-settings.d/`、`managed-instructions.md` 与约定文件 `AGENTS.md`。
- 项目作用域的读写都要求项目受信；未受信时读也只读「无副作用」的键（theme 等），安全键按默认值处理并给诊断。
- `auth.json`、`trust.json`、`models-store.json` 是状态/凭据，不是可同步的偏好配置；GUI 与 `/config` 只提供受控操作，不直接暴露原文。

### 3.2 文件格式：保留严格 JSON，理由与代价

**决定**：`settings.json` / `settings.local.json` / 管理文件继续用**严格 JSON**（无注释、无尾逗号），`models.json` 继续 JSONC，其余保持 JSON。不引入 TOML/YAML。

理由（按权重）：
1. **项目硬约束**：凡是落盘/进模型/进协议的 JSON 必须走 `kiana-json`，依赖字节稳定（数字格式、键序、转义）；现有写入是读-改-写并保留未知键。换格式等于重写全部写入与迁移，收益只是「好写一点」。
2. **程序回写**：Kiana 会程序化修改 settings（`append_permission_rule`、GUI、`/config`）。JSONC 注释在一次 `JSON.stringify` 回写后会全部丢失；除非引入无损 CST 解析器，否则注释是谎言。JSON 没有这个问题。
3. **可读性有替代**：`$schema` + 发布的 `schemas/settings.schema.json` 给编辑器补全/校验；`/config`、`kiana config set` 给不想手写的人。这比注释更可靠。
4. **迁移成本**：59 个运行期类型化键（文件输入 61）、`migrations.rs` 中一组一次性迁移、所有文档/示例/用户文件都是 JSON；换格式需要一次性迁移所有文件，且没有能力增量。

代价与缓解：
- 不能写注释 → 用 `$schema`、`kiana config explain`、生成的键参考文档；示例文件由 `--init` 生成并带 `$schema`。
- 大文件手改易错 → `/config` 提供表单视图；保存前跑 schema 校验；未知键/拼写错误给建议。
- 数字精度 → 继续走 `format_js_number`，禁止 `serde_json::to_string` 直写（约束 #3）。

`models.json` 保持 JSONC 的理由不同：它是**人类手写、程序只受控回写**的目录文件；注释对 provider 说明有价值，且它的写回路径是整文件重建、不承诺保留注释，用户需知道「注释可能在迁移时丢失」。这一点在文档中明说，避免 settings 也效仿。

**唯一格式相关的新增**：每个可写配置文件增加顶层 `settingsVersion`（settings 类）或 `version`（其它文件），见 §6。

### 3.3 分层与优先级

#### 3.3.1 合并层序（偏好）

保持不变，补上 Builtin 的实际值：

| 层 | 优先级 | 来源 | 说明 |
|---|---|---|---|
| Builtin | 0 | 代码内默认 | 今天 `standard_path` 返回 None 且从不 push；目标：由 schema 默认值填充，使指纹稳定、`explain` 有据 |
| System | 10 | `/etc/kiana/settings.json` | 主机默认 |
| Managed | 20 | `managed-settings.json` + `.d/*.json` | 管理员 |
| Enterprise | 30 | `enterprise-settings.json` | 企业 |
| User | 40 | `<agentDir>/settings.json` | 用户 |
| Project | 50 | `<cwd>/.kiana/settings.json` | 项目共享 |
| Local | 60 | `<cwd>/.kiana/settings.local.json` | 个人项目覆盖 |
| CliFlag | 70 | `--settings` / `--config` / 现有 flag | 进程级 |
| Session | 80 | SDK/RPC/会话内设置 | 最高 |

`--profile` 覆盖层插在 Local 与 CliFlag 之间（逻辑优先级 65），不改变上表编号。

#### 3.3.2 策略覆盖（安全）

只靠合并序无法同时满足「管理员给软默认」与「安全键不可放宽」。目标在**合并之后**按 schema 声明的策略类别再处理一次：

| 类别 | 语义 | 适用于 |
|---|---|---|
| `lock` | 取 policy 源（System/Managed/Enterprise）中的最高值，其它层对该键无效；`/config` 显示「由 managed 锁定」 | `permissions.disableBypassPermissionsMode`、`allowedMcpServers`/`deniedMcpServers`、`updates.channel`、`telemetry.enabled`（当策略显式设为 false）、`disableAllHooks=true` |
| `tighten-only` | 结果不得比 policy 值更宽松；按域偏序比较，更严格的值允许，更宽松的忽略并诊断 | `permissions.mode`、`sandbox.mode`、`sandbox.network`、`sandbox.filesystem`、`permissions.rules`（策略规则并入且不可删） |
| `default` | policy 值只是默认，任何更高偏好层可覆盖 | 其余全部（模型、主题、压缩、UI…） |

安全域的「严格」偏序必须显式定义，不能靠字符串比较：
- 权限模式：`bypass` < `accept-edits` < `default` < `workspace` < `read-only`（越右越严）。
- 规则决策：`allow` < `ask` < `deny`；同名规则取最严。
- 沙箱模式：`danger-full-access` < `workspace-write` < `read-only`。
- 网络：`allow-all` < `allowlist` < `deny-all`。
- hooks/遥测：`enabled` < `disabled`（若策略要求开启则用 `lock`，不用偏序）。

这样解决 P3，同时不把 Managed 整体抬到 User 之上（否则管理员无法提供「可覆盖的默认」）。`permissions.mode` 的 Local 胜出行为保留：它仍是普通标量，只是不能突破策略下限。

#### 3.3.3 合并规则

| 类型 | 规则 | 例 |
|---|---|---|
| 对象 | 递归深合并；同键在高层为对象、低层为标量时，高层整体替换并诊断类型冲突 | `ui`、`http`、`compaction` |
| 标量 | 最高层胜出；类型不匹配 → 忽略该值 + 诊断（不静默） | `theme`、`defaultModel` |
| `null` | 在**该层**删除该键的贡献，露出低层值；写入时 `null` 即删除（目标语义，迁移时修正 P12） | `"http": {"proxy": null}` |
| 数组（默认） | 替换 | `npmCommand`、`fallbackModels`、`agents.enabled`、`agents.disabled`、`sandbox.excludedCommands` |
| 数组（concat-dedup） | 按值去重后拼接，低层在前 | `permissions.rules/allow/deny/ask/addDirs/additionalDirectories/workspaceRoots`、`permissions.{enabled,disabled}McpjsonServers`、`permissions.{allowed,denied}McpServers`、`extensions/prompts/themes/packages`、`skills.paths`、`enabledModels`、`defaultTools`、`hooks.*`、`agents.paths`、`disabledCommands`、`sandbox.filesystem.writableRoots`、`planning.readOnlyShell.allow/deny`、`allowedHttpHookUrls` |
| 数组（modifier） | `+name` 添加、`-name` 移除；按层序应用 | `defaultTools` |
| 元数据 | 不参与合并，只按文件读取 | `$schema`、`settingsVersion`、`profiles` |

`permissions.rules` 用 concat 而非替换：安全数组只能增不能减；`deny` 在任何层都优先，所以项目追加 `allow` 也不能抵消用户/管理员的 `deny`。`defaultTools` 保留现有修饰符，因为它是「工具池」而不是安全边界。

### 3.4 profiles

- 形状：`"profiles": {"<name>": { ...普通 settings 键... , "extends": "<name>" | ["<name>", ...]}}`。
- 选择：`--profile <name>` > `KIANA_PROFILE` > 无。没有「默认 profile」键，避免和 `profiles.default` 命名冲突。
- 顺序：base（Builtin→Local）合并完成后，叠加 `extends` 链（深度优先、环检测、最多 8 层），再叠 CLI/Session；策略覆盖最后执行，profile 也不能放宽 `lock`/`tighten-only`。
- 禁止：profile 内出现 `profiles`、`$schema`、`settingsVersion`；出现即诊断并忽略。
- 可追溯：选中的 profile 名与解析后的键来源写入会话/Run 元数据与配置指纹；`kiana config explain` 显示 `profile:ci`。
- 用途：CI（预算低、遥测关）、演示（只读、固定模型）、企业（固定 provider）三类别，不需要发明第四种文件。

### 3.5 CLI 覆盖

| 参数 | 语义 |
|---|---|
| `--settings <path|-|inline-json>` | 加载一个完整 settings 文件作为 CliFlag 层；`-` 读 stdin；inline 必须以 `{` 开头。重复出现时后者覆盖前者（同层深合并）。 |
| `--config key.path=value` | 可重复；点路径 + 数组下标；值按 JSON 字面量解析（`true`/`false`/`null`/数字/`{...}`/`[...]`），否则当字符串；`--config key:="raw"` 强制字符串。 |
| `--config-json '<json>'` | 一次注入一个对象，适合脚本；与 `--config` 同层合并。 |
| `--profile <name>` | 见 §3.4。 |
| `--no-config` | 只读 Builtin+System/Managed/Enterprise，忽略 User/Project/Local（用于复现与安全排查）。 |

**`-c` 保持 `--continue`**：Claude Code 用户与现有脚本依赖该短选项；Codex 的 `-c` 不能直接照搬。配置覆盖只用长选项 `--config`，避免歧义。所有 CLI 层进入指纹，`origin=cli`，`explain` 可见。

### 3.6 环境变量

两类，必须写进文档与 `kiana doctor --env`：

- **A 类：默认值**（仅当没有任何 settings 层设置该键时生效）：`KIANA_PROVIDER`、`KIANA_MODEL`、`KIANA_API_BASE_URL`、`KIANA_PERMISSION_MODE`、`KIANA_SANDBOX_POLICY`、`KIANA_BWRAP`、`KIANA_MEMORY`、`KIANA_MEMORY_AUTO_EXTRACT`、`KIANA_CRON`、`KIANA_CONTINUITY*`、`KIANA_BACKGROUND_CONCURRENCY`、`KIANA_LANG`/`KIANA_OUTPUT_LANGUAGE`、`KIANA_IDE`/`KIANA_IDE_DIR`。显式 settings 值优先于 A 类，且给一次 deprecation/来源诊断。
- **B 类：进程级硬开关**（总是生效，且不可被普通层放宽，但可被策略 `lock` 固定）：`KIANA_OFFLINE`、`KIANA_LOG`、`KIANA_TUI_DEBUG*`、`KIANA_SKIP_VERSION_CHECK`、`KIANA_TELEMETRY=off`、`KIANA_DISABLE_HOOKS`（新名，兼容旧开关）、`KIANA_EXPERIMENTAL`。
- **凭据类**：厂商 env 凭据参与「来源优先级」，但永不出现在 `explain`/日志；`auth.json` 与 env 同时存在时，按现有 provider 规则（通常 env 优先于存储，OAuth 例外）并在 `/status` 显示来源。
- **代理**：标准 `HTTP(S)_PROXY`/`NO_PROXY` 仍是 A 类默认；settings `http.proxy` 显式设置时覆盖；策略 `lock` 时可强制企业代理。
- **命名**：新变量统一 `KIANA_<AREA>_<NAME>`（如 `KIANA_SHELL_TIMEOUT_MS`、`KIANA_SANDBOX_BACKEND`、`KIANA_MEMORY_AUTO_EXTRACT`）。旧名保留别名至少一个 minor 版本，`doctor` 报弃用。
- 原则：**环境变量不新增配置面**，只作为「默认值/紧急开关」；所有持久配置以 settings 为准。

### 3.7 写入、并发与热加载

- 所有写入走 `with_lock_atomic`（temp + fsync + rename），保留未知键、保留 0600、拒绝符号链接（项目/本地）；管理文件只读。
- 写入前比较 `expectedFingerprint`（或文件 sha256），不一致返回 `config_conflict`，由 UI 提示合并；不做最后写入者覆盖。
- 迁移前自动备份（§6）。
- 监听 User/Project/Local 与 `mcp.json`/`models.json`/`auth.json`，250ms 防抖；发出 `ConfigChange{file, keys, fingerprint}`。普通键立即生效；安全键在下一个工具调用生效；运行中的 Run 保留启动时的配置快照用于复现，`/doctor` 显示「会话快照 vs 磁盘」差异。
- 配置审计：`<agentDir>/audit/config.jsonl` 记录 scope、路径、旧/新哈希、actor（cli/tui/gui/hook）、时间；值中的密钥一律脱敏。

## 4. 完整示例

> 说明：下面 `settings.json` 是**目标态**完整示例，覆盖模型/认证、审批/沙箱、权限规则、hooks、skills/agents/commands/plugins、记忆/指令、压缩、UI/键位、遥测。Kiana 术语对应：插件 = `packages`（可分发的包）+ `extensions`（本地扩展目录），子代理 = `agents`（定义）+ `subagents`（展示）；命令 = `prompts`（模板命令）+ 内建/扩展命令。其中 `shell`、`sandbox`、`planning`、`memory`、`instructions`、`telemetry`、`web`、`budget`、`sessionRetention`、`statusLine` 等命名空间今天尚未被类型化读取（见 §1.2），落地时按 §3 的优先级接入；今天已存在的键保持同名或走别名（§6.2）。JSON 无注释是刻意的。

### 4.1 `~/.kiana/agent/settings.json`（完整示例）

```json
{
  "$schema": "https://kiana.dev/schemas/settings.schema.json",
  "settingsVersion": 1,

  "defaultProvider": "anthropic",
  "defaultModel": "claude-sonnet-4-5",
  "defaultThinkingLevel": "medium",
  "modelThinkingLevels": {
    "claude-opus-4-5": "high",
    "gpt-5.2": "medium"
  },
  "enabledModels": [
    "anthropic/*",
    "openai/*",
    "ollama/*"
  ],
  "thinkingBudgets": {
    "minimal": 1024,
    "low": 4096,
    "medium": 8192,
    "high": 16384
  },
  "fallbackModels": [
    "openai/gpt-5.2",
    "anthropic/claude-haiku-4-5"
  ],
  "fastMode": false,
  "alwaysThinkingEnabled": false,

  "credentials": {
    "store": "auto"
  },
  "http": {
    "proxy": "http://127.0.0.1:7890",
    "noProxy": ["localhost", "127.0.0.1", ".internal"],
    "caFile": "/etc/ssl/certs/corp-root.pem",
    "clientCert": null,
    "clientKey": null,
    "clientKeyPassphrase": null,
    "idleTimeoutMs": 60000
  },
  "retry": {
    "enabled": true,
    "maxRetries": 3,
    "baseDelayMs": 500,
    "maxAgentDelayMs": 30000,
    "provider": {
      "timeoutMs": 120000,
      "maxRetries": 2,
      "maxRetryDelayMs": 30000
    }
  },
  "budget": {
    "enabled": true,
    "maxTurns": 60,
    "maxTokens": 2000000,
    "maxCostUsd": 5,
    "maxWallClockMs": 1800000,
    "warnAt": [0.5, 0.8]
  },
  "loopGuard": {
    "enabled": true,
    "stopOnDetection": true
  },

  "env": {
    "GIT_AUTHOR_NAME": "kiana-agent",
    "GIT_COMMITTER_NAME": "kiana-agent",
    "NPM_CONFIG_REGISTRY": "https://registry.npmmirror.com"
  },

  "transport": "websocket",
  "sessionDir": "~/.kiana/agent/sessions",
  "sessionRetention": {
    "cleanupPeriodDays": 30,
    "maxSessionsPerProject": 500,
    "keepNamed": true,
    "trashFirst": true
  },
  "continuity": {
    "enabled": true,
    "execution": true,
    "checkpoints": true,
    "background": true,
    "work": true,
    "acceptance": true,
    "dir": "~/.kiana/agent/continuity"
  },
  "compaction": {
    "enabled": true,
    "thresholdPercent": 0.85,
    "reserveTokens": 20000,
    "keepRecentTokens": 12000,
    "customInstructionsFile": "~/.kiana/agent/compaction.md",
    "modelOverrides": {
      "claude-opus-4-5": {
        "reserveTokens": 24000,
        "keepRecentTokens": 16000
      }
    }
  },
  "branchSummary": {
    "enabled": true,
    "reserveTokens": 8000,
    "skipPrompt": false
  },
  "cache": {
    "warming": "streaming",
    "retention": "24h"
  },

  "planning": {
    "planMode": "approval",
    "tracking": "update_plan",
    "plansDirectory": "~/.kiana/agent/plans",
    "maxInProgress": 1,
    "requireReconcile": true,
    "context": {
      "inject": true,
      "maxSteps": 20
    },
    "approval": {
      "ttlSeconds": 600,
      "clearContextOnAccept": true,
      "defaultChoice": "deny"
    },
    "readOnlyShell": {
      "allow": ["git status", "git diff", "git log", "ls", "rg"],
      "deny": ["rm", "git push", "git reset --hard"]
    }
  },

  "tools": {
    "read": {
      "lineNumbers": true,
      "maxFileBytes": 262144,
      "maxOutputLines": 2000,
      "rejectBinary": true,
      "encoding": "auto",
      "pdf": { "enabled": true, "maxPages": 20 },
      "notebook": { "enabled": true }
    },
    "write": { "requireRead": true },
    "edit": {
      "requireRead": true,
      "fuzzyMatch": "auto",
      "replaceAll": false
    },
    "applyPatch": {
      "models": ["openai/gpt-5.2"],
      "freeform": "auto",
      "requireRead": true
    },
    "grep": {
      "outputMode": "files_with_matches",
      "maxMatches": 200,
      "maxLineChars": 2000,
      "multiline": false
    },
    "find": { "sort": "mtime", "maxResults": 200 },
    "ls": { "maxEntries": 500 },
    "lsp": {
      "enabled": true,
      "diagnosticsOnEdit": true,
      "maxFileBytes": 1048576
    }
  },

  "shell": {
    "path": "/bin/bash",
    "commandPrefix": "",
    "login": false,
    "persistCwd": true,
    "defaultTimeoutMs": 120000,
    "maxTimeoutMs": 600000,
    "maxOutputChars": 30000,
    "env": {
      "mode": "inherit",
      "allow": ["PATH", "HOME", "LANG", "TERM", "GIT_*", "NODE_*"],
      "deny": ["AWS_*", "OPENAI_API_KEY", "ANTHROPIC_*", "*_TOKEN"],
      "scrubChild": true
    },
    "snapshot": {
      "enabled": true,
      "file": "~/.kiana/agent/shell-env.json"
    }
  },
  "sandbox": {
    "mode": "workspace-write",
    "backend": "auto",
    "bwrapPath": "/usr/bin/bwrap",
    "onFailure": "fail",
    "filesystem": {
      "writableRoots": ["."],
      "readOnlySubpaths": [".git", ".kiana"],
      "denyRead": ["~/.ssh", "~/.aws", "~/.config/gh"],
      "allowRead": [],
      "tmp": "private"
    },
    "credentials": {
      "files": [{ "path": "~/.ssh", "mode": "deny" }],
      "envVars": [
        { "name": "GITHUB_TOKEN", "mode": "deny" },
        { "name": "OPENAI_API_KEY", "mode": "deny" }
      ]
    },
    "network": {
      "enabled": false,
      "allowedDomains": [],
      "deniedDomains": [],
      "allowLocalBinding": false
    },
    "excludedCommands": [],
    "autoAllowBashIfSandboxed": true
  },
  "background": {
    "enabled": true,
    "maxConcurrency": 8,
    "maxRuntimeMs": 3600000,
    "idleTimeoutMs": 600000,
    "maxOutputBytes": 10485760,
    "retentionMs": 604800000,
    "notify": true
  },

  "permissions": {
    "mode": "default",
    "approvalPolicy": "on-request",
    "rules": [
      "Read(src/**)",
      "Read(tests/**)",
      "Bash(git status:*)",
      "Bash(git diff:*)",
      "Bash(git log:*)",
      "Bash(cargo check:*)",
      "Bash(cargo test:*)",
      "WebFetch(domain:docs.rs)",
      "WebFetch(domain:docs.claude.com)",
      "Read(//etc/ssl/certs/**)",
      "Read(//home/*/.ssh/**)",
      "Bash(rm -rf:*)",
      { "tool": "bash", "argv": ["git", "push"], "decision": "ask" },
      { "tool": "bash", "argv": ["curl"], "decision": "ask" },
      { "tool": "mcp__github__get_issue", "decision": "allow" }
    ],
    "addDirs": ["../shared-libs"],
    "enableAllProjectMcpServers": false,
    "enabledMcpjsonServers": ["github", "sentry"],
    "disabledMcpjsonServers": ["internal-db"],
    "allowedMcpServers": [
      { "serverName": "github" },
      { "serverCommand": ["/usr/local/bin/mcp-github"] }
    ],
    "deniedMcpServers": [
      { "serverCommand": ["*/untrusted-*"] }
    ],
    "disableBypassPermissionsMode": false,
    "allowManagedPermissionRulesOnly": false,
    "denyInsteadOfPrompting": false,
    "blockReadsOutsideWorkingDirectories": false,
    "blockWritesOutsideWorkingDirectories": false,
    "askUserQuestionTimeout": "5m",
    "audit": {
      "enabled": true,
      "path": "~/.kiana/agent/audit/permissions.jsonl"
    }
  },

  "hooks": {
    "PreToolUse": [
      {
        "matcher": "bash",
        "hooks": [
          {
            "type": "command",
            "command": "~/.kiana/agent/hooks/guard.sh",
            "if": "Bash(git push:*)",
            "timeout": 10,
            "statusMessage": "checking push policy",
            "once": false
          }
        ]
      },
      {
        "matcher": "*",
        "hooks": [
          {
            "type": "http",
            "url": "https://hooks.example.com/pre-tool",
            "headers": { "Authorization": "Bearer $HOOK_TOKEN" },
            "allowedEnvVars": ["HOOK_TOKEN"],
            "timeout": 5
          }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "edit|write|apply_patch",
        "hooks": [
          {
            "type": "command",
            "command": "cargo fmt --check",
            "statusMessage": "format check"
          }
        ]
      }
    ],
    "PermissionRequest": [
      {
        "matcher": "*",
        "hooks": [
          {
            "type": "command",
            "command": "~/.kiana/agent/hooks/notify.sh",
            "asyncRewake": true
          }
        ]
      }
    ],
    "SubagentStart": [
      {
        "matcher": "*",
        "hooks": [
          {
            "type": "command",
            "command": "echo subagent-start >> ~/.kiana/agent/logs/subagents.log"
          }
        ]
      }
    ],
    "SessionEnd": [
      {
        "matcher": "*",
        "hooks": [
          { "type": "command", "command": "~/.kiana/agent/hooks/cleanup.sh" }
        ]
      }
    ]
  },
  "hookTrust": {
    "~/.kiana/agent/hooks/guard.sh": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
  },
  "disableAllHooks": false,
  "allowedHttpHookUrls": ["https://hooks.example.com/*"],
  "httpHookAllowedEnvVars": ["HOOK_TOKEN"],

  "skills": {
    "paths": ["~/.kiana/agent/skills", ".kiana/skills"],
    "enableCommands": true,
    "activationTtlSeconds": 300
  },
  "agents": {
    "paths": ["~/.kiana/agent/agents", ".kiana/agents"],
    "enabled": ["reviewer", "explorer", "verifier"],
    "disabled": [],
    "maxConcurrent": 4
  },
  "prompts": ["~/.kiana/agent/prompts", ".kiana/prompts"],
  "enablePromptCommands": true,
  "disabledCommands": [],
  "commandConflictPolicy": "warn",
  "packages": [
    "npm:@kiana/plugin-github",
    { "source": "git:https://github.com/example/kiana-plugin", "autoload": true }
  ],
  "extensions": ["~/.kiana/agent/extensions/demo"],

  "instructions": {
    "enabled": true,
    "files": ["AGENTS.md", "CLAUDE.md"],
    "projectFiles": [".kiana/AGENTS.md"],
    "managedFile": "/etc/kiana/managed-instructions.md",
    "maxBytes": 32768,
    "imports": true,
    "maxImportDepth": 5,
    "includeSubdirectories": true,
    "escape": "xml"
  },
  "memory": {
    "enabled": true,
    "userDir": "~/.kiana/agent/memory",
    "projectDir": ".kiana/memory",
    "allowProjectMemory": true,
    "autoExtract": true,
    "extractionModel": "anthropic/claude-haiku-4-5",
    "approval": "trusted-gate",
    "maxIndexTokens": 4000,
    "maxTopicBytes": 65536,
    "retentionDays": 365
  },

  "web": {
    "fetch": {
      "enabled": true,
      "maxBytes": 5242880,
      "timeoutMs": 30000,
      "userAgent": "kiana/1.0",
      "allowedDomains": [],
      "blockedDomains": [],
      "cache": { "enabled": true, "ttlMs": 900000 }
    },
    "search": {
      "enabled": true,
      "provider": "auto",
      "maxResults": 10
    }
  },

  "theme": "dark",
  "verbose": false,
  "viewMode": "conversation",
  "hideThinkingBlock": false,
  "ui": {
    "locale": "zh-CN",
    "spinnerVerbs": { "mode": "append", "verbs": ["Pondering", "Noodling"] },
    "spinnerTipsEnabled": true,
    "hideAgentReasoning": false,
    "showRawAgentReasoning": false
  },
  "editor": {
    "external": "code",
    "paddingX": 0,
    "showHardwareCursor": false
  },
  "input": {
    "steeringMode": "one-at-a-time",
    "followUpMode": "one-at-a-time",
    "doubleEscapeAction": "rewind",
    "pasteBurst": "on",
    "autocompleteMaxVisible": 5
  },
  "completion": {
    "enabled": true,
    "maxVisible": 5
  },
  "accessibility": {
    "screenReader": false,
    "reduceMotion": false,
    "highContrast": false
  },
  "terminal": {
    "images": "auto",
    "hyperlinks": "auto",
    "trueColor": "auto",
    "showImages": true,
    "imageWidthCells": 80,
    "clearOnShrink": false,
    "showTerminalProgress": true
  },
  "images": {
    "autoResize": true,
    "blockImages": false
  },
  "notifications": {
    "enabled": true,
    "desktop": true,
    "onApproval": true,
    "onTaskComplete": true
  },
  "statusLine": {
    "enabled": true,
    "command": "~/.kiana/agent/statusline.sh",
    "refreshMs": 1000
  },
  "terminalTitle": {
    "enabled": true,
    "template": "kiana · {session} · {cwd}"
  },
  "diff": {
    "tool": "auto",
    "contextLines": 3,
    "wordLevel": true
  },
  "todo": {
    "maxVisible": 5
  },
  "subagents": {
    "liveTranscript": true,
    "showProgress": true
  },
  "markdown": {
    "codeBlockIndent": "  ",
    "mermaid": "final"
  },

  "telemetry": {
    "enabled": true,
    "serviceName": "kiana",
    "contentCapture": "none",
    "traces": {
      "enabled": true,
      "endpoint": "http://127.0.0.1:4318/v1/traces",
      "protocol": "otlp-http"
    },
    "metrics": {
      "enabled": true,
      "endpoint": "http://127.0.0.1:4318/v1/metrics",
      "protocol": "otlp-http"
    },
    "logs": {
      "enabled": false,
      "endpoint": "http://127.0.0.1:4318/v1/logs",
      "protocol": "otlp-http"
    },
    "resourceAttributes": {
      "deployment.environment": "dev"
    },
    "installTelemetry": false,
    "analytics": false
  },
  "updates": {
    "channel": "stable",
    "checkOnStartup": true,
    "autoInstall": false,
    "skipVersionCheck": false
  },
  "diagnostics": {
    "logLevel": "info",
    "logFile": "~/.kiana/agent/logs/kiana.log",
    "maxSizeBytes": 8388608,
    "maxFiles": 5,
    "strictConfig": false
  },

  "ide": {
    "enabled": true,
    "fileOpener": "vscode",
    "lockfileDir": "~/.kiana/agent/ide"
  },
  "git": {
    "commit": { "signoff": false, "messageModel": null },
    "pr": { "provider": "auto", "draft": false }
  },
  "review": {
    "model": "anthropic/claude-opus-4-5",
    "maxFindings": 20,
    "securityReview": true
  },
  "integrations": {
    "terminalSetup": true,
    "shellCompletion": true
  },

  "profiles": {
    "ci": {
      "budget": {
        "enabled": true,
        "maxTurns": 20,
        "maxCostUsd": 1
      },
      "telemetry": { "enabled": false },
      "ui": { "spinnerTipsEnabled": false },
      "permissions": { "mode": "default", "approvalPolicy": "never" }
    },
    "readonly-demo": {
      "extends": "ci",
      "permissions": { "mode": "read-only" },
      "sandbox": { "mode": "read-only" }
    }
  }
}
```

### 4.2 项目共享覆盖：`<cwd>/.kiana/settings.json`

只写与项目有关、可提交的差异；不复制整份文件。

```json
{
  "$schema": "https://kiana.dev/schemas/settings.schema.json",
  "settingsVersion": 1,
  "defaultModel": "openai/gpt-5.2",
  "permissions": {
    "rules": [
      "Bash(cargo nextest:*)",
      "Bash(cargo clippy:*)",
      "Read(spec/**)",
      "WebFetch(domain:docs.rs)"
    ],
    "addDirs": ["../kiana-shared"]
  },
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "edit|write|apply_patch",
        "hooks": [
          { "type": "command", "command": "cargo fmt --check" }
        ]
      }
    ]
  },
  "agents": {
    "enabled": ["reviewer", "explorer"]
  },
  "memory": {
    "projectDir": ".kiana/memory",
    "allowProjectMemory": true
  },
  "profiles": {
    "release": {
      "compaction": { "enabled": true, "thresholdPercent": 0.8 }
    }
  }
}
```

### 4.3 项目本地覆盖：`<cwd>/.kiana/settings.local.json`

```json
{
  "$schema": "https://kiana.dev/schemas/settings.schema.json",
  "settingsVersion": 1,
  "defaultModel": "anthropic/claude-haiku-4-5",
  "theme": "dark",
  "permissions": {
    "mode": "accept-edits"
  },
  "env": {
    "RUST_LOG": "kiana=debug"
  }
}
```

### 4.4 `~/.kiana/agent/models.json`（JSONC）

provider 形状沿用现有模型目录；新增字段（`envHttpHeaders`、重试、目录 URL）属于 16 分节提案。

```jsonc
{
  "$schema": "https://kiana.dev/schemas/models.schema.json",
  "version": 1,
  "providers": {
    "anthropic": {
      "name": "Anthropic",
      "baseUrl": "https://api.anthropic.com",
      "api": "anthropic-messages",
      "apiKey": "$!op read op://dev/anthropic-key",
      "envHttpHeaders": {
        "anthropic-beta": "fine-grained-tool-streaming-2025-05-14"
      },
      "requestMaxRetries": 2,
      "streamMaxRetries": 3,
      "streamIdleTimeoutMs": 60000,
      "models": [
        {
          "id": "claude-sonnet-4-5",
          "name": "Claude Sonnet 4.5",
          "reasoning": true,
          "input": ["text", "image"],
          "contextWindow": 200000,
          "maxTokens": 64000,
          "cost": { "input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75 }
        },
        {
          "id": "claude-opus-4-5",
          "name": "Claude Opus 4.5",
          "reasoning": true,
          "input": ["text", "image"],
          "contextWindow": 200000,
          "maxTokens": 64000
        }
      ]
    },
    "ollama": {
      "name": "Ollama (local)",
      "baseUrl": "http://127.0.0.1:11434/v1",
      "api": "openai-completions",
      "apiKey": "ollama",
      "models": [
        {
          "id": "qwen3-coder:30b",
          "name": "Qwen3 Coder 30B",
          "reasoning": false,
          "input": ["text"],
          "contextWindow": 262144,
          "maxTokens": 32768
        }
      ]
    }
  },
  "modelCatalogUrl": "https://catalog.kiana.dev"
}
```

### 4.5 `~/.kiana/agent/mcp.json`

```json
{
  "$schema": "https://kiana.dev/schemas/mcp.schema.json",
  "version": 1,
  "mcpServers": {
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {
        "GITHUB_PERSONAL_ACCESS_TOKEN": "$!gh auth token"
      },
      "enabled": true,
      "exposure": "tools",
      "startupTimeoutMs": 15000,
      "maxOutputBytes": 1048576
    },
    "sentry": {
      "url": "https://mcp.sentry.dev/mcp",
      "headers": {
        "Authorization": "Bearer $SENTRY_TOKEN"
      },
      "enabled": true
    }
  }
}
```

`<cwd>/.kiana/mcp.json` 只允许项目级 server 或对全局同名 server 的有限覆盖；`auth` 字段只允许出现在全局文件（现有约束，保留）。

### 4.6 `~/.kiana/agent/keybindings.json`

```json
{
  "$schema": "https://kiana.dev/schemas/keybindings.schema.json",
  "version": 1,
  "app.interrupt": "esc",
  "app.session.new": ["ctrl+n", "ctrl+shift+n"],
  "app.model.cycleForward": "ctrl+m",
  "app.tools.expand": "ctrl+o",
  "app.message.followUp": "alt+enter"
}
```

### 4.7 项目指令文件布局

```
<repo>/
  AGENTS.md                     # 项目共享指令（提交；主入口）
  AGENTS.override.md            # 个人覆盖（gitignore；存在时替换同目录 AGENTS.md）
  CLAUDE.md                     # 兼容旧名；仅当没有 AGENTS.md 时读取
  .kiana/
    AGENTS.md                   # 项目级补充指令（提交）
    instructions/
      rust.md                   # 通过 @.kiana/instructions/rust.md 导入
      testing.md
    memory/                     # 项目记忆（仅受信且允许时）
  crates/kiana-session/AGENTS.md  # 子目录指令，进入该目录时按需加载
```

加载规则（目标）：
1. 策略指令 `/etc/kiana/managed-instructions.md` 永远在最前，不可被覆盖/删除。
2. 用户全局 `<agentDir>/AGENTS.md`。
3. 项目链：仓库根 → 当前 cwd 的每一级；同目录 `AGENTS.override.md` 替换 `AGENTS.md`；`CLAUDE.md` 只作兼容回退。
4. 有子目录指令时按文件所在目录就近加载（`includeSubdirectories` 控制是否预扫描）。
5. `@path` 导入：相对当前文件解析，最多 5 层，检测环；默认禁止逃出工作区，受信项目可放宽；导入内容同样计入 `maxBytes`。
6. 超限：截断并给一次可见诊断，绝不静默丢弃；`escape` 控制内容注入的系统提示边界（xml 标记）。

### 4.8 记忆目录布局

```
<agentDir>/memory/
  MEMORY.md                     # 机器生成的索引（name/description/链接），不要手改
  topics/
    2026-11-25-rust-workspace.md
    2026-11-20-release-process.md
  proposals/
    01J...json                  # 待批准的自动提取提案
  tombstones/
    2026-11-18-old-topic.json   # 删除/合并墓碑，供审计
  audit.jsonl                   # 写入/合并/删除事实

<project>/.kiana/memory/        # 可选，仅 allowProjectMemory && 受信
  MEMORY.md
  topics/
```

`MEMORY.md` 的索引格式沿用 `crates/kiana-memory/src/index.rs`（`INDEX_FORMAT_HEADER`/`render_index`/解析）的机器格式，文件名常量见 `crates/kiana-memory/src/store.rs:38`；自动提取的提案先落 `proposals/`，批准后原子更新 topic 与索引，再写 audit；`/memory` 提供列/删/审/合并。配置示例见 §4.1 的 `memory` 块。

### 4.9 企业策略目录

```
/etc/kiana/
  managed-settings.json         # 单一策略文件（现有）
  managed-settings.d/
    10-network.json             # 文件名排序后依次深合并
    20-mcp-allowlist.json
    30-telemetry.json
  agents/
  managed-instructions.md
```

`.d` 文件的合并规则与主文件相同；同键冲突（两个策略文件给出不同标量）→ 报 `policy_conflict` 诊断并取文件名序靠后者，同时 `doctor` FAIL；不做静默覆盖。所有策略文件严格 schema、禁止未知键、禁止自动迁移。

## 5. 用户入口：`/config`、`/doctor`、校验与 schema

### 5.1 `/config`（TUI 设置页）

定位：**视图，不是第二份存储**。读写都通过 SettingsManager + ConfigLayers，文件仍是唯一真源。

- 入口：`/config`，`/settings` 保留为别名；`kiana config` 子命令组。
- 布局：左侧域（模型与认证、权限与沙箱、MCP、扩展/技能/代理、记忆与指令、界面与键位、压缩与上下文、高级/原始文件），右侧表单；顶部 scope 选择（User / Project / Local / Session），默认 User。
- 每个键显示：有效值、来源徽章（Builtin/System/Managed/Enterprise/User/Project/Local/CLI/Profile/Session）、是否被策略锁定；锁定的键只读并显示原因。
- 编辑：只允许写 User/Project/Local（Local 需项目受信）；保存前 schema 校验 + 跨字段校验；显示 diff 预览；写入用原子写 + 指纹冲突检测。
- 密钥：`apiKey`、`env` 中 `$!` 命令、MCP headers 一律掩码；不提供「查看原文」，只提供「替换」。
- 操作：搜索键名/描述、打开原始文件（`$EDITOR`）、重载、运行 doctor、导出有效配置（脱敏）。
- 无 TUI 时：`kiana config list|get|set|unset|explain|validate|migrate|rollback|edit --json`。
- 命名冲突处理：`kiana config` 从「包/资源 TUI」改为「配置」；包管理迁到 `kiana packages`（`kiana extensions` 为别名），旧行为在一个 minor 版本内通过 `kiana config --resources` 转发并打印弃用提示。理由：`config` 是用户与文档的第一预期，继续占用会让「配置命令」永远无处安放。

### 5.2 `/doctor` 与 `kiana doctor --json`

在现有 11 项检查上增加配置检查；输出人类可读摘要 + 机器 JSON；任何 FAIL 退出码 1。

检查项：
1. 每个层的文件：存在、可读、可解析、版本（`settingsVersion`/`version`）、是否严格源、是否符号链接。
2. 策略：策略文件冲突、策略键锁定清单、`allowManagedPermissionRulesOnly` 是否生效。
3. 有效配置：逐键来源、被更高层遮蔽的键、`null` 删除、类型冲突。
4. 未知键：路径 + 最近似键建议；弃用键：替代键 + 计划移除版本。
5. 跨字段：`shell.defaultTimeoutMs <= maxTimeoutMs`、压缩阈值与保留量、`sandbox.network.allowedDomains` 需要 `enabled`、profile `extends` 环、规则语法、writableRoots 存在性。
6. 环境：A/B 类 env 覆盖清单、与 settings 的冲突、弃用 env。
7. 凭据：`auth.json` 权限位、provider 凭据来源（不显示值）、过期时间。
8. 模型/MCP/keybindings：schema 校验、非法条目（不再静默丢弃）。
9. 沙箱：后端可用性、平台支持矩阵、`sandbox.onFailure` 与降级事件结果。
10. 指纹与会话快照差异；迁移待办与备份可用性。

`--json` 形状：`{"ok": bool, "checks": [{"id","status","severity","summary","details","paths"}], "config": {"fingerprint","layers":[...]}}`。

### 5.3 schema、校验与未知键

- **单一 schema 源**：从 `settings_object!` 生成 `schemas/settings.schema.json`（以及 models/mcp/keybindings 三份），CI 校验「提交的 schema == 生成结果」；`$schema` 指向发布 URL，编辑器获得补全与悬浮文档。
- **运行期校验**：把现有的手写校验器 `settings/schema.rs:1046` `validate_settings_schema` 接到生产加载/重载路径（今天只有测试调用），并补上未知键/弃用键/类型错误的诊断；另从键表生成 JSON Schema 供编辑器使用。两者共用同一份键元数据，避免漂移。
- **严格度**：管理/策略文件严格（未知键 = error，拒绝应用并 doctor FAIL）；User/Project/Local 宽松（未知键 = warning，保留并写回）；`--strict-config` / `diagnostics.strictConfig` 可把用户文件也升为 error。
- **未知键**：诊断含 `keyPath`、行列、同父节点的最近似键（编辑距离）、文档链接；写入时保留在 `extra`，不丢用户数据。
- **弃用键**：内置别名表（§6.2），warning 每文件每会话一次；`kiana config migrate` 改写为规范键。
- **类型错误**：忽略该值并使用低层值/默认值，error 级诊断；不再把坏值当有效值用。
- **`null`**：定义并实现为「该层删除」，写入 `null` 即删除键；与「显式 null 值」不再混淆。
- **校验输出 JSON**：`{"file","scope","line","column","keyPath","severity","code","message","suggestion"}`，供 IDE/CI/GUI 共用。

## 6. 迁移、版本化与回滚

### 6.1 版本模型

- `settings.json`/`settings.local.json`/管理文件：顶层 `settingsVersion`（整数）。
- `models.json`/`mcp.json`/`keybindings.json`/`trust.json`/`auth.json`：顶层 `version`。
- 状态目录：`<agentDir>/stateVersion`（纯文本整数），沿用 `crates/kiana-coding-agent/src/migrations.rs` 的目录迁移框架。
- 当前所有已落盘文件视为 **v0**（无版本字段）。目标 **v1** 是本设计落地后的基线；之后每次破坏性变更 +1。
- 版本只增不减；二进制遇到**更高版本**：读取尽力而为、**拒绝写入**、启动警告、`/doctor` FAIL；管理策略文件更高版本则**拒绝启动**（忽略策略会放宽安全），除非显式 `--ignore-managed-version`（记录审计）。

### 6.2 v0 → v1 迁移（纯函数、可重放）

v1 只做「元数据 + 别名规范化 + 语义修正」，不改变用户意图：

| 旧键/形状 | v1 规范键 | 处理 |
|---|---|---|
| 无 `settingsVersion` | `settingsVersion: 1` | 添加 |
| `shellPath` | `shell.path` | 复制并保留旧键一个 minor 版本（读取时旧键作为别名，写入只写新键） |
| `shellCommandPrefix` | `shell.commandPrefix` | 同上 |
| `httpProxy` | `http.proxy` | 同上 |
| `httpIdleTimeoutMs` | `http.idleTimeoutMs` | 同上 |
| `cacheWarming` | `cache.warming` | 同上 |
| `skills: ["a"]` | `skills.paths: ["a"]` | 数组→对象；对象形式 `customDirectories` 并入 `paths` |
| 对象形式 `skills: {enableSkillCommands, customDirectories}` | `skills.paths` + 顶层 `enableSkillCommands` | 保持语义 |
| `queueMode` | `steeringMode` + `followUpMode` | 已有迁移逻辑（`SettingsInput` 注释）并入版本化流程 |
| `websockets` | `transport` | 已有迁移逻辑并入 |
| `shell.commandPrefix` 等旧键的字符串含未转义 | 保持原值 | 只改键名，不改值 |
| 显式 `null` | 删除该键 | 逐文件执行；写回前备份 |
| 未知键 | 原样保留 | 不迁移、不删除 |
| `editorPaddingX` / `outputPad` / `showHardwareCursor` | `editor.paddingX` / `editor.outputPad` / `editor.showHardwareCursor` | 别名；目标 `editor` 命名空间吸收这三个顶层键 |
| `autocompleteMaxVisible` / `steeringMode` / `followUpMode` / `doubleEscapeAction` | `input.autocompleteMaxVisible` / `input.steeringMode` / `input.followUpMode` / `input.doubleEscapeAction` | 别名 |
| `enableInstallTelemetry` / `enableAnalytics` | `telemetry.installTelemetry` / `telemetry.analytics` | 别名 |
| `terminal` / `images` / `notifications` / `markdown` / `ui` | 同名对象 | 保留，仅追加子键 |

规则：**一个语义只允许一个规范键**。别名只用于读取（规范键存在时别名忽略）与迁移，写入一律写规范键；别名在 `explain` 中显示 `alias of <规范键>`。目标态新增的子键（如 `compaction.thresholdPercent`、`shell.defaultTimeoutMs`、`memory.*`）今天会被 `extra` 保留但不读取，落地时按 §7 的步骤逐命名空间接通；在接通前它们不会改变行为，也不会报未知键错误。

注意：**不**把 `skills` 数组无条件改成对象后删除旧形状，直到一个 minor 版本结束；读取端同时接受两种形状，避免旧二进制/旧配置互操作断裂。

### 6.3 迁移流程（每个可写文件）

1. 获取文件锁（`with_lock`）。
2. 读原始字节，严格解析；解析失败 → 不迁移，保留原文件，doctor 报错。
3. 读版本：缺失 = v0；`> CURRENT` → 只读模式 + 警告。
4. 备份：`<file>.bak.v<old>.<UTC 时间戳>`，同目录、0600，保留最近 3 份；记录 `sha256` 到审计。
5. 在内存按 v0→v1→… 顺序执行纯函数；每步有单元测试与 golden 文件。
6. 用目标 schema 校验；失败 → 中止，原文件未动。
7. `with_lock_atomic`：临时文件 + fsync + rename；保留权限位。
8. 追加 `audit/config.jsonl`：文件、旧/新版本、备份路径、哈希、actor。
9. 再次运行是 no-op（版本相等直接返回）。

### 6.4 回滚

- `kiana config rollback --scope user|project|local [--to <version>] [--force]`：
  - 默认回到最近一次迁移前（即最新备份）；文件内容按备份**原字节**恢复（不跑反向迁移，避免二次错误）。
  - 若文件在迁移后被修改（哈希不同）且未 `--force`，拒绝并显示差异摘要。
  - 恢复同样走原子写 + 审计；恢复后 doctor 重新校验。
- `kiana config backups list|prune`：查看/清理备份；默认保留 3 份、90 天。
- `auth.json` 不回滚明文：`rollback` 拒绝 auth，改用 `kiana auth login/logout`（避免备份扩散密钥）；`auth.json` 迁移只做原子写 + 一份 0600 的短保留备份，且 `doctor` 提示。
- 状态目录迁移：复制而非移动，保留 `migration-manifest.json`，可回滚到迁移前目录（sessions 追加写，回滚不丢新会话：新会话留在新目录，旧目录只读保留）。

### 6.5 与硬约束的对应

| 约束 | 落点 |
|---|---|
| 已持久化数据必须迁移 | §6.2 纯函数迁移；解析失败不破坏原文件；未知键保留 |
| 版本化 | 每个文件 `settingsVersion`/`version`；状态目录 `stateVersion`；schema 版本与文件版本分离 |
| 可回滚 | 迁移前备份 + `config rollback` + 原子写 + 审计；auth 例外有明确理由 |
| JSON 必须走 `kiana-json` | 所有 settings/mcp/keybindings/trust 的读写走 `stringify`/`format_js_number`/`sort_js_keys`；迁移的 golden 测试断言字节 |
| 单线程 LocalSet | 配置加载/监听在会话线程外完成解析，向 LocalSet 投递不可变快照；不在 watcher 线程持有 `!Send` 状态 |
| 取消 | 热重载/迁移的长操作接收 `CancellationToken`，不靠超时 |

## 7. 落地顺序（与总览第 1 步对齐）

1. **读路径收口**：`ConfigLayers::resolve()` 产出单一 `MergedConfig`；Builtin 预填；所有类型化 getter 改为读它；Local/管理层生效；`explain` 暴露 origin。验收：表驱动测试覆盖 59 个运行期键 + 61 个输入键 + 原始键；`settings.local.json` 改 `theme` 立即生效。
2. **写路径与版本**：统一 `with_lock_atomic`；`settingsVersion`；备份/回滚；v0→v1 迁移与 golden。
3. **CLI 层**：`--settings`/`--config`/`--profile`/`--no-config`；指纹与 explain。
4. **schema 与诊断**：生成并发布四份 schema；运行期校验；未知/弃用键；`kiana config validate`；`/doctor` 扩展。
5. **入口**：`/config` 与 `kiana config` 子命令；`kiana config` 命名迁移到 `kiana packages`。
6. **热重载与审计**：watcher、`ConfigChange`、`audit/config.jsonl`。
7. **后续命名空间**：按总览第 2–8 步逐个加入 `shell`/`sandbox`/`planning`/`memory`/`instructions`/`telemetry`…；每加入一个，先在 schema 里声明策略类别与数组合并模式，再接读取。
