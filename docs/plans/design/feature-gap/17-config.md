# 配置系统本身

## 现状

Kiana 的配置系统有一个完整度较高的文件基底，但由两条互不汇合的管线组成。其一是 `SettingsManager`：只认识 Global（`~/.kiana/agent/settings.json`）与 Project（`<cwd>/.kiana/settings.json`）两个作用域，用 `deep_merge_settings` 合并后供 59 个类型化键的全部 getter 使用（`crates/kiana-config/src/settings/mod.rs`）。其二是九层 `ConfigLayers` 解析（Builtin/System/Managed/Enterprise/User/Project/Local/CliFlag/Session），带逐键来源（origins）与 SHA256 指纹，但合并结果只被权限引擎、hooks、工作区根目录与 `config_fingerprint`/`config_origins` 消费（`crates/kiana-session/src/agent_session/setup.rs` 的 `load_session_config_layers`、`crates/kiana-session/src/agent_session/core_init.rs`）。后果是：`settings.local.json` 的 `permissions`/`hooks` 会生效而 `theme`/`defaultModel` 不会；三档管理员文件（`/etc/kiana/settings.json`、`managed-settings.json`、`enterprise-settings.json`）同理；`CliFlag`/`Session` 层枚举存在却从未作为配置层被 push（`crates/kiana-session/src/agent_session/mod.rs:3971` 只把它当作 `--add-dir` 的来源标签），`Builtin` 层从不预填。其余配套能力（trust.json、写锁与原子写、`!command` 模板、models.json JSONC、mcp.json、11 项 doctor 体检、日志轮转）已落地并被用户文档 `docs/guide/settings.md`（482 行）如实记录。总体成熟度：文件格式与写路径接近完整，分层解析只接通了权限/钩子这一条窄链路，这是最大的结构性缺口。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 全局用户设置 | `~/.claude/settings.json`，含 env/permissions/hooks/model 等 | `~/.codex/config.toml`（TOML，`CODEX_HOME` 可改目录） | ✅ 完整：`<agentDir>/settings.json`，59 个类型化顶层键 + 若干原始键；严格 JSON、加载时迁移 | `crates/kiana-config/src/settings/storage.rs:98`（`FileSettingsStorage::new`）、`crates/kiana-config/src/settings/schema.rs` | P1 | S | 保持；随 schema 发布补写入诊断 |
| 项目共享设置 | `.claude/settings.json`，随仓库分发、受信后生效 | 以用户级为主，项目级配置参照细节待确认 | ✅ 完整：`<cwd>/.kiana/settings.json`，未受信时忽略且拒绝写入 | `storage.rs:110`（`project_settings_path`）、`docs/guide/settings.md` | P1 | S | 保持 |
| 项目本地/个人设置（全部键） | `.claude/settings.local.json` 承载完整设置键，可覆盖项目值 | 无独立本地文件，常用 `-c`/profile 变通 | 🟡 部分：`<cwd>/.kiana/settings.local.json` 只作为 Local 层参与 permissions/hooks，类型化键不读 | `crates/kiana-session/src/agent_session/setup.rs:48-93`（Local 仅在分层管线被 push）、`docs/guide/settings.md`「项目本地只参与分层配置」 | P1 | M | 让类型化 getter 也从统一 resolve 读 Local 层 |
| 管理员/企业策略层 | managed-settings.json 多平台路径，支持 MDM/服务端下发 | 托管 requirements（参照细节待确认） | 🟡 部分：System/Managed/Enterprise 三档固定路径，严格诊断 + 合并后 ManagedPolicy 强制；但只影响 permissions/hooks，无 `.d` 目录、无 MDM/远程下发 | `crates/kiana-config/src/settings/layers.rs:145-195`（`is_strict_by_default`/`standard_path`）、`crates/kiana-config/src/settings/strict.rs`、`setup.rs:55-70` | P1 | M | 策略键覆盖全部安全相关类型化键；增加目录式与远程下发 |
| 统一分层合并（所有键） | 企业 > CLI > Local > Project > User，深合并、全键生效 | config.toml + `-c` 覆盖 + profile 叠加 | 🟡 部分：两套并行管线；`SettingsManager` 仅 Global+Project，`ConfigLayers` 九层只喂权限/钩子/指纹 | `settings/mod.rs`（`deep_merge_settings` ~662、`with_settings` ~1348）、`layers.rs` 模块文档明言不替代 SettingsManager、`core_init.rs` 消费点 | P0 | L | 以 `ConfigLayers::resolve()` 为唯一真源，`SettingsManager` getter 改读 `MergedConfig`；写回仍按作用域落盘 |
| 命令行一次性配置覆盖 | `--settings <file\|json>` 等 CLI 参数优先于所有文件 | `-c key=value` 任意点路径覆盖、`--profile` | 🟡 部分：无 `--settings`/`--config`；`CliFlag`/`Session` 枚举存在但从不 push；现有 `--permission-mode/--allow/--deny/--add-dir/--model/--provider/--thinking/--session-dir/--use-theme` 走旁路 `apply_overrides`，不入 fingerprint | `crates/kiana-coding-agent/src/cli/args.rs`（无 `--settings`；`-c` 是 `--continue`，line 374）、`settings/mod.rs:1421`（`apply_overrides`）、`crates/kiana-coding-agent/src/app.rs:2405`（`apply_cli_permission_overrides`） | P0 | M | 新增 `--settings` 与 `--config key=value`，push 为 CliFlag 层 |
| 命名 profile | 无独立 profile（用 `--settings` 变通） | `[profiles.name]` + `--profile`，成熟 | ❌ 缺失 | `cli/args.rs` 无 profile 解析（仅帮助文本出现 `AWS_PROFILE`） | P2 | M | settings 增加 `profiles` 对象与 `--profile`，resolve 前叠加 |
| 设置文件热加载 | 会话内多数设置需重启/新会话读取（热加载细节参照细节待确认） | 启动时读取，无热加载 | 🟡 部分：settings/keybindings/models 均无 watcher；`/reload` 全量重建；notify 基础设施已在别处使用 | `crates/kiana-interactive/src/interactive_mode/reload.rs:92`、`crates/kiana-core/src/fs_watch.rs`、`settings/mod.rs:1373`（`reload`） | P1 | M | 复用 fs_watch 监听三个文件，debounce 后 reload + 重建会话配置 |
| 配置变更事件钩子 | 较新版本有 ConfigChange 类钩子（参照细节待确认） | 无对应 | ❌ 缺失：HookEvent 固定 10 个 | `crates/kiana-hooks/src/event.rs` | P2 | S | 增加 ConfigChange 事件，携带来源层与键路径 |
| 设置 JSON Schema（发布 + 运行期校验） | 官方 JSON Schema 供编辑器补全；`/doctor` 校验设置 | 配置文档与报错（schema 参照细节待确认） | ⚪ stub：schema.rs 仅声明用于生成 `schemas/settings.schema.json`，仓库无该产物，运行期零校验；只有 policy 源严格检查未知字段 | `schema.rs` 文件头注释、`schema.rs:1029`（`settings_schema_accepts` 仅测试用）、`strict.rs` | P1 | M | 生成并提交 schema；用户/项目层增加 warning 级类型与未知键诊断 |
| 诊断呈现与修复 | 启动/`/doctor` 给出可操作错误，可交互修复 | 配置错误通常直接报错退出 | 🟡 部分：SettingsError 统一转 Warning，按 type+message 去重；无「修复/退出/继续」交互；类型不符静默留在 extra | `crates/kiana-config/src/settings/diagnostics.rs`、`schema.rs`（getter 回退） | P1 | M | 启动聚合诊断带文件:行:列与建议修复，交互三选一 |
| 未知键保留与选择性写回 | 未知键处理参照细节待确认 | 未知键处理参照细节待确认 | ✅ 完整：未知键进 `extra`，写回只覆盖本会话修改过的字段 | `docs/guide/settings.md`「未知键保留」、`settings/mod.rs`（`persist_scoped_settings`） | P2 | S | 保持；schema 化后仍保留未知键 |
| 设置迁移（版本化 + 回滚） | 版本化迁移（细节参照细节待确认） | 配置迁移（参照细节待确认） | 🟡 部分：固定顺序 4 条迁移（queueMode→steeringMode、websockets→transport、skills→数组、retry.maxDelayMs→provider.maxRetryDelayMs），无版本字段、无回滚；另有幂等的目录迁移 | `crates/kiana-config/src/settings/migrations.rs`、`crates/kiana-coding-agent/src/migrations.rs` | P1 | M | 增加 settingsVersion 与迁移前备份，失败可回滚 |
| settings.env 注入 | `env` 键把环境变量注入每个会话 | `shell_environment_policy` 控制透传 | ❌ 缺失：无 env 类型化键，也无原始键消费 | `schema.rs` 59 键无 env、`docs/guide/settings.md`「schema 之外」列表亦无 env | P1 | M | 增加 `env` 键，值走既有 `resolve_config_value` 模板 |
| 环境变量体系 | `CLAUDE_*` 一组 | `CODEX_HOME` 等 | 🟡 部分：KIANA_* 分散（AGENT_DIR/SESSION_DIR/OFFLINE/TELEMETRY/EXPERIMENTAL/API_BASE_URL/SANDBOX_POLICY/PERMISSIONS/PERMISSION_MODE/CONTINUITY/LOG 等），无单一清单与 doctor 展示 | `crates/kiana-core/src/config.rs:178-190`、`crates/kiana-config/src/defaults.rs`、`setup.rs:147`（`ExecutionPolicy::from_env`） | P1 | S | 统一 ENV 常量表 + 文档索引 + doctor 显示来源 |
| 模型配置 | 模型选择在 settings/env | config.toml provider/模型 | ✅ 完整：`models.json` JSONC + 内嵌 schema，最多报 8 错，整文件拒绝 | `crates/kiana-config/src/models/config_file.rs` | P1 | S | 保持 |
| 凭据存储 | 系统钥匙串/凭据助手（apiKeyHelper 等） | `auth.json`，`cli_auth_credentials_store` 可选 keyring | 🟡 部分：auth.json 0700/0600、watch 共享重载；无 OS keychain 后端 | `crates/kiana-config/src/auth/storage.rs:871-932` | P1 | M | 增加 keychain/secret-service 后端，auth.json 作文件回退 |
| MCP 配置 | `.mcp.json` + settings 开关 | `config.toml [mcp_servers]` | ✅ 完整：全局 `<agentDir>/mcp.json` + 受信项目 `<cwd>/.kiana/mcp.json` | `crates/kiana-builtin-extensions/src/mcp/config.rs` | P1 | S | 保持 |
| 配置值模板（$VAR/!command） | 部分字段支持 env 展开 | 无通用模板 | ✅ 完整：`$NAME`/`${NAME}`/`$$`/`$!`/`!command`，10s 超时、1MiB、命令级缓存 | `crates/kiana-config/src/resolve_config_value.rs`（文档 1-100） | P2 | S | 推广到 env 与更多设置字段 |
| `/settings` 面板 | `/config` 面板，作用域与键更全 | TUI 设置 | 🟡 部分：仅 global 作用域、无 key=value、无 Project/Local | `crates/kiana-interactive/src/interactive_mode/commands/settings.rs:355` | P1 | M | 增加作用域切换与键值编辑 |
| `/permissions` 面板 | `/permissions` 多作用域 | 审批策略在 config | ✅ 完整：Project/Local/User 作用域 + 信任门禁 + 符号链接防护 + mode 持久化 | `crates/kiana-interactive/src/components/permissions_dialog.rs`、`crates/kiana-config/src/settings/permissions.rs:91` | P1 | S | 保持 |
| CLI 配置子命令 | `claude config get/set -g`（新版以 `/config` 为主，参照细节待确认） | `-c` 已覆盖脚本场景 | 🟡 部分：`kiana config` 是资源启用/禁用 TUI；`-l` 编辑项目覆盖、`-a/-na` 信任决定；无 get/set/list | `crates/kiana-coding-agent/src/package_manager_cli.rs` | P2 | M | 增加 `kiana config get/set/list --scope` 供脚本使用 |
| doctor 配置体检 | `/doctor` | 无等价 | 🟡 部分：11 项检查含 settings.global/settings.project/models/auth/session-dir/disk/sandbox/crashes/logging；只查 global+project，不查 local/policy/origins | `crates/kiana-coding-agent/src/doctor.rs:1210`（`collect_checks`） | P1 | S | 增加层清单、来源、指纹与未知键报告 |
| 配置来源与指纹 | 无 | 无 | ✅ 完整（独有）：逐键 origins + SHA256 fingerprint 进入会话状态 | `layers.rs:588/618`、`core_init.rs` | P2 | S | 在审计/日志/UI 暴露 |
| 项目信任 | 项目信任对话框 | 信任/审批（参照细节待确认） | ✅ 完整：trust.json（CLI 覆盖 > 缓存 > defaultProjectTrust），目录锁、字节稳定 | `crates/kiana-config/src/trust/manager.rs:477` | P1 | S | 保持 |
| 写盘原子性与锁 | n/a | n/a | ✅ 完整（有保留）：`with_lock_atomic` 临时文件+rename+权限保留；普通 `with_lock` 写仍为截断写 | `storage.rs:188-227/314-326` | P2 | S | 统一走原子路径 |
| Builtin 默认层 | 内置默认值 | 内置默认值 | ⚪ stub：枚举存在，从不预填 | `layers.rs:154`（`standard_path` 对 Builtin 返回 None）、全仓仅测试 push Builtin | P2 | S | 用内置默认值填充，使指纹稳定、可审计 |
| 合并语义（数组/defaultTools） | 深合并，数组多为替换 | TOML 表深合并 | ✅ 完整：`array_merge_mode` 表驱动（权限数组 ConcatDedup 等），`defaultTools` 支持 `+/-` 修饰 | `layers.rs:212`、`settings/mod.rs`（`merge_default_tools_raw`） | P2 | S | 保持；文档化 |
| 用户状态文件（keybindings/models-store） | keybindings.json | n/a | ✅ 完整：keybindings.json 带迁移，models-store.json | `crates/kiana-coding-agent/src/migrations.rs` | P2 | S | 保持 |
| 配置文档 | 官方文档 + schema | 官方文档 | 🟡 部分：`docs/guide/settings.md` 482 行详尽（三文件、合并规则、59 键、限制排查），但无 schema 与版本迁移章节 | `docs/guide/settings.md` | P2 | S | 生成 schema 后引用；补迁移与 profile 文档 |

## 用户现在怎么配置

### 1. 文件

| 文件 | 路径 | 作用 | 生效条件 |
| --- | --- | --- | --- |
| 全局设置 | `~/.kiana/agent/settings.json` | 59 个类型化键 + permissions/hooks/cron/continuity/loopGuard/budget 等原始键 | 总是读取；`KIANA_CODING_AGENT_DIR` 可改目录 |
| 项目设置 | `<cwd>/.kiana/settings.json` | 项目共享配置，通常提交仓库 | 项目受信才读；未受信拒绝写入 |
| 项目本地设置 | `<cwd>/.kiana/settings.local.json` | 个人本机配置，通常 gitignore | 项目受信才读；仅 permissions/hooks 分层生效，类型化键不生效 |
| 系统层 | `/etc/kiana/settings.json` | 主机级策略 | 只参与权限/hooks 分层；严格诊断 |
| 托管层 | `/etc/kiana/managed-settings.json` | 管理员下发 | 同上；ManagedPolicy 合并后强制 |
| 企业层 | `/etc/kiana/enterprise-settings.json` | 企业策略 | 同上 |
| 模型定义 | `~/.kiana/agent/models.json` | provider/模型、apiKey/headers 覆盖 | JSONC + 内嵌 schema，最多报 8 错 |
| 凭据 | `~/.kiana/agent/auth.json` | API key / OAuth | 目录 0700、文件 0600 |
| MCP | `~/.kiana/agent/mcp.json`、`<cwd>/.kiana/mcp.json` | MCP 服务器 | 项目文件受信才读 |
| 信任 | `~/.kiana/agent/trust.json` | 目录 → true/false/null | 逐目录继承最近父目录 |
| 键位 | `~/.kiana/agent/keybindings.json` | 快捷键 | 带迁移 |
| 日志 | `~/.kiana/agent/logs/kiana.log` | 运行日志 | 8 MiB × 5 轮转，级别 `KIANA_LOG` |

Windows 上管理员三档位于 `%ProgramData%\kiana\`。全局设置路径可被全局符号链接托管（写入时解析目标并拒绝非普通文件）。

### 2. 格式与字段

- settings.json 是**严格 JSON**（无注释、无尾逗号），走 `kiana_json::js_parse::parse`：等价 `JSON.parse` 语义、去 BOM；顶层应为对象。写入用 `kiana_json` 的 `JSON.stringify(value, null, 2)` 形态，保证字节稳定（CLAUDE.md 硬约束 #3）。
- 类型化顶层键共 59 个：`defaultProvider`、`defaultModel`、`defaultThinkingLevel`、`modelThinkingLevels`、`transport`、`sessionShareDestination`、`steeringMode`、`followUpMode`、`theme`、`compaction`、`branchSummary`、`retry`、`hideThinkingBlock`、`showCacheMissNotices`、`externalEditor`、`shellPath`、`quietStartup`、`defaultProjectTrust`、`shellCommandPrefix`、`npmCommand`、`collapseChangelog`、`enableInstallTelemetry`、`enableAnalytics`、`trackingId`、`packages`、`extensions`、`deviceId`、`skills`、`prompts`、`themes`、`enableSkillCommands`、`terminal`、`images`、`ui`、`notifications`、`enabledModels`、`defaultTools`、`doubleEscapeAction`、`treeFilterMode`、`thinkingBudgets`、`editorPaddingX`、`outputPad`、`autocompleteMaxVisible`、`showHardwareCursor`、`markdown`、`warnings`、`codemode`、`sessionDir`、`httpProxy`、`httpIdleTimeoutMs`、`cacheWarming`、`websocketConnectTimeoutMs`、`tuiMode`、`fullscreenExitOutput`、`fullscreenScrollbar`、`fullscreenCopyOnSelect`、`fullscreenWheelScrollLines`（另有 `$schema` 被接受但不读取）。
- **不在**类型化键、但运行期按原始 JSON 读取：`permissions`（`mode`/`defaultMode`、`rules`/`allow`/`deny`/`ask`、`addDirs`/`workspaceRoots`/`additionalDirectories`、`enabledMcpjsonServers`/`disabledMcpjsonServers`、`allowedMcpServers`/`deniedMcpServers`、`disableBypassPermissionsMode`、`allowManagedPermissionRulesOnly`、`allowManagedHooksOnly`）、`hooks`（10 个事件名开放）、`cron`、`continuity`、`loopGuard`、`budget`、`tools.applyPatch.models`/`tools.apply_patch.models`、`output_language`、`skillActivationTtlSeconds`/`skillActivationTtl`、`language`、`allowedHttpHookUrls`/`httpHookAllowedEnvVars`。
- 未知键：用户/项目层宽松加载，未知键保存在内存 `extra`，写回时保留；类型不符或 `null` 也保留原值，getter 按 JS 语义回退（`null` 不是删除键的可靠方式）。
- 合并：用户 → 项目深合并，标量/数组高层替换（`defaultTools` 的纯 `+name`/`-name` 例外）；跨层 `permissions` 数组合并去重、`mode` 以 local 为准（`permissions.rs:162` `merge_permission_settings`）；分层路径由 `layers.rs:212` 的 `array_merge_mode` 表驱动。
- 写回：只覆盖本会话修改过的字段，读-改-写走 `.lock` 目录锁（10×20 ms 重试）；`settings.local.json` 与项目文件写入前拒绝符号链接（含父目录），防止把项目规则注入全局。

### 3. 环境变量

`KIANA_CODING_AGENT_DIR`（配置目录）、`KIANA_CODING_AGENT_SESSION_DIR`、`KIANA_OFFLINE`、`KIANA_SKIP_VERSION_CHECK`、`KIANA_TELEMETRY`、`KIANA_EXPERIMENTAL`、`KIANA_API_BASE_URL`、`KIANA_INSTALLER_API_BASE`、`KIANA_RADIUS_GATEWAY`、`KIANA_SHARE_VIEWER_URL`、`KIANA_PACKAGE_DIR`、`KIANA_CACHE_RETENTION`、`KIANA_PERMISSIONS`、`KIANA_PERMISSION_MODE`、`KIANA_SANDBOX_POLICY`、`KIANA_CONTINUITY`/`KIANA_CONTINUITY_DIR`、`KIANA_LOG`、`KIANA_CLEAR_ON_SHRINK`、`KIANA_HARDWARE_CURSOR`、`KIANA_OUTPUT_LANGUAGE`，以及 `VISUAL`/`EDITOR`（外部编辑器回退）。

### 4. 命令行参数

`--permission-mode`、`--allow`/`--deny`、`--add-dir`、`--model`、`--provider`、`--thinking`、`--session-dir`、`--use-theme`/`--tui-mode`、`--approve`/`-a`、`--no-approve`/`-na`、`--offline`、`--no-mcp`、`-c`/`--continue`。**没有** `--settings`、`--config`、`--profile`；未知长选项只记入 `unknown_flags`，不报错。这些 flag 都只影响本次进程（`apply_overrides`/`apply_cli_permission_overrides`），不写回设置文件，也不进入配置指纹。

### 5. 命令

`/settings`（global 作用域的开关面板，可模糊搜索标签）、`/permissions`（Project/Local/User 作用域规则编辑）、`/reload`（重建键位/主题/设置/补全/资源/信任；流式回复或压缩期间拒绝）、`/trust`、`/doctor` 与 `kiana doctor`（11 项只读体检，FAIL 退出码 1）、`kiana config`（**资源启用/禁用 TUI**，不是设置读写）。

### 6. 当前问题

1. **两套管线**：默认模型、主题等写在 `settings.local.json` 或管理员文件里不生效；`--permission-mode` 与 `permissions.mode` 是两套入口，前者不进指纹。
2. **无一次性覆盖**：CI/脚本只能改文件或依赖环境变量，没有 `--settings`、没有 `-c key=value`。
3. **无运行期校验**：schema 是 stub，未知键、拼错的键、类型错误都静默（类型不符进 `extra`，拼错名字永不生效且无提示）；诊断只有 Warning 列表。
4. **无热加载**：改文件后要 `/reload` 或重启；`permissions`/`hooks` 要新建会话。
5. **命名与直觉冲突**：`-c` 是 `--continue` 不是 config；`kiana config` 是资源开关不是配置编辑；`--use-theme` 与 `theme` 键、`--permission-mode` 与 `permissions.mode` 双入口。
6. **无 env 注入**；**无 profile**；**无版本字段/回滚**。
7. **文档与实现脱节风险**：文档已如实记录限制，但用户必须先知道"哪个键在哪个文件生效"，与 Claude Code/Codex 的直觉不一致。

## 建议的配置形态

### 原则

1. **保留 JSON `settings.json` 作为唯一用户格式**（不引入 TOML/YAML）：59 个键、迁移与文档都已存在，问题在管线不在格式。
2. **单一真源**：`ConfigLayers::resolve()` 产出 `MergedConfig`，所有类型化 getter（`SettingsManager::get_settings`/`Settings`）从它派生；Global/Project/Local 的写回仍按作用域落盘；Local 写回继续限制在安全键（permissions/hooks）。
3. **层序固定且可解释**：Builtin < System < Managed < Enterprise < User < Project < Local < CliFlag < Session，即"企业策略 > 命令行 > 本地 > 项目 > 用户 > 内置默认"。
4. **新增 CLI 入口**：`--settings <path|json>`（追加为 CliFlag 层）、`--config key=value`（点路径，如 `--config permissions.mode=accept-edits`）。`-c` 保持 `--continue`（对齐 Claude Code），不抢短选项。
5. **schema 发布 + 运行期 warning 诊断**：生成 `schemas/settings.schema.json` 并检查进仓库；启动时对用户/项目层做未知键、类型、枚举值检查，输出 `文件:行:列 + key path`。
6. **watcher + ConfigChange 钩子**：三文件变更 → debounce → `SettingsManager::reload` + 按需重建会话配置；事件可供 hooks/扩展消费。
7. **profiles 是普通键**，不引入新文件：`profiles.<name>` 在 resolve 前叠加，`--profile` 选择。
8. **doctor 层视图**：`kiana doctor --config` 打印每一层的路径、是否加载、origins、fingerprint 与未知键。

### 示例

全局 `~/.kiana/agent/settings.json`：

```json
{
  "$schema": "https://kiana.dev/schemas/settings.schema.json",
  "defaultProvider": "anthropic",
  "defaultModel": "claude-sonnet-4-5",
  "theme": "system",
  "env": {
    "GIT_AUTHOR_NAME": "kiana-agent",
    "NPM_TOKEN": "$!op read op://dev/npm-token"
  },
  "permissions": {
    "mode": "default",
    "rules": [
      { "tool": "read", "decision": "allow" },
      { "command": ["git", "status"], "decision": "allow" }
    ]
  },
  "profiles": {
    "ci": {
      "permissions": { "mode": "accept-edits" },
      "quietStartup": true
    }
  }
}
```

项目本地 `.kiana/settings.local.json`（目标态下类型化键同样生效）：

```json
{
  "theme": "dark",
  "permissions": {
    "rules": [{ "command": ["cargo", "nextest", "run"], "decision": "allow" }]
  }
}
```

一次性与 profile：

```bash
kiana --settings ./ci/settings.json "修复失败的测试"
kiana --config defaultModel=gpt-5.1-codex --config permissions.mode=accept-edits "解释这个崩溃"
kiana --profile ci "跑一遍 CI 前的自检"
```

目标态的层序表（同一套用于读写与审计）：

| 层 | 来源 | 典型用途 |
| --- | --- | --- |
| Builtin | 代码内默认值 | 稳定指纹、文档默认 |
| System / Managed / Enterprise | `/etc/kiana/*.json`（Windows `%ProgramData%\kiana\`） | 主机/管理员/企业策略，严格校验、不可放宽 |
| User | `~/.kiana/agent/settings.json` | 个人偏好 |
| Project | `<cwd>/.kiana/settings.json` | 团队共享，受信后生效 |
| Local | `<cwd>/.kiana/settings.local.json` | 本机覆盖，受信后生效 |
| CliFlag | `--settings` / `--config` / 现有 flag | 一次性、可复现 |
| Session | SDK/RPC 会话参数 | 嵌入式调用 |

## Kiana 独有能力

- **逐键来源 + SHA256 指纹**：`MergedConfig::origins()`（`layers.rs:588`）与 `fingerprint()`（`layers.rs:618`）把"这个值来自哪一层"和整份有效配置的指纹写入会话状态（`core_init.rs` 的 `config_origins`/`config_fingerprint`）。企业审计与问题复现所需的信息，Claude Code/Codex 都没有等价物。
- **三档管理员策略 + 合并后强制**：System/Managed/Enterprise 固定路径、policy 源默认严格诊断（`layers.rs:145`），`allowManagedPermissionRulesOnly`、`allowManagedHooksOnly`（fail-closed，直接停用全部 hook 并写诊断）、`disableBypassPermissionsMode`、`allowedMcpServers`/`deniedMcpServers` 在合并后由管理员层强制，下层无法放宽。
- **`!command` 动态配置模板**：`resolve_config_value.rs` 支持 `$NAME`、`${NAME}`、`$$`、`$!`、`!command`（10s 超时、1MiB 上限、命令级缓存、环境变量值不缓存），无需插件即可从 secret manager 取值，已用于 models 的 apiKey/headers、MCP 运行时与 auth 存储。
- **`defaultTools` 的 `+name`/`-name` 修饰符与表驱动数组合并**：`array_merge_mode` 对 permissions 数组、MCP 名单、extensions/prompts/themes/packages/skills/enabledModels/defaultTools、hooks 分别定义 ConcatDedup 或 Replace，避免"高层数组整体覆盖"的常见坑。
- **trust.json 的字节稳定格式**：JS UTF-16 键排序、2 空格缩进、结尾换行、目录锁 10×20 ms 重试，最近父目录继承；权限写入拒绝符号链接（含父目录），防止项目把本机授权升级成全局规则。
- **doctor 11 项只读体检**：version/terminal/settings.global/settings.project/models/auth/session-dir/disk/sandbox/crashes/logging，含对凭据的掩码显示；FAIL 时退出码 1，可作为部署门禁。
- **字节稳定的配置输出**：全部写盘与快照走 `kiana-json`，使 fingerprint 与 insta 快照可复现（依赖 CLAUDE.md 硬约束 #3）。
