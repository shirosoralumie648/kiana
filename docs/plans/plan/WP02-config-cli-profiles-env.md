# WP02 CLI 配置覆盖、profiles、env 注入与环境变量 A/B 类

> 读者：codex（gpt-6.2-sol）。做法：先照抄“可抄来源”里的对应实现，再按“改造要点”落成 Kiana 形态；判据只认“验收条件”。
> 前提：WP01（配置单一真源）已合入。本包不另建合并路径：`--settings`/`--config`/`--config-json` 一律汇成一个 `CliFlag` 层，profile 汇成一个 `Profile` 层，env 默认值汇成一个 `EnvDefault` 层，全部交给 `ConfigLayers::resolve()`。
> 约束：落盘/协议 JSON 只走 `kiana-json`；不新增依赖（含 regex）；不改 `[profile.test] debug = 0`；不运行 `cargo fmt` 改文件（只 `--check`）；不新增线程、不改 `!Send`/`LocalSet` 结构；不改任何已落盘 JSON 的字段语义。

## 目标与范围（含明确不做的内容）

### 做好以后用户能做什么

1. 一次性覆盖：`kiana --settings ./ci/settings.json`、`echo '{...}' | kiana --settings -`、`kiana --settings '{"defaultModel":"x"}'`；可重复，后出现者覆盖先出现者，同层深合并。
2. 点路径赋值：`kiana --config defaultModel=gpt-5.1-codex --config permissions.mode=accept-edits --config 'permissions.rules[0]={"command":["git","status"],"decision":"allow"}'`；值优先按 JSON 字面量解析（`true`/`false`/`null`/数字/对象/数组），否则按字符串；`key:="raw"` 强制字符串。
3. 整块 JSON：`kiana --config-json '{"permissions":{"mode":"default"}}'`，必须为对象。
4. 命名 profile：settings 里写 `"profiles": {"ci": {...,"extends":"base"}}`，用 `--profile ci`（或 `KIANA_PROFILE=ci`）选择；`--profile` 优先于 `KIANA_PROFILE`。
5. 禁用用户/项目配置：`kiana --no-config`（只保留 Builtin/System/Managed/Enterprise 与显式 CLI/Session；忽略 User/Project/Local，含其中定义的 profile；拒绝写盘；启动期也不应用其中任何设置，含 httpProxy）。
6. settings 的 `env` 键：把变量注入本会话的模型认证、bash 子进程、MCP stdio 子进程；不修改进程环境（无 `std::env::set_var`）；项目/本地来源受拒绝名单限制；任何展示/日志只显示名字、来源、长度，不显示值。
7. 环境变量体系：`KIANA_<AREA>_<NAME>` 命名、A/B/Selector/Credential 四类登记、别名与弃用诊断、`kiana doctor --env` 展示来源与掩码值。

### 明确不做

- 不引入 TOML/YAML 设置格式；`-c` 继续是 `--continue`，配置覆盖只用长选项 `--config`。
- 不做 `kiana config get/set/explain/validate/schema`、热加载、原子写冲突、`/doctor` 层视图（WP03）；本包只新增 `doctor --env` 一个只读视图。
- 不改权限规则语义、不实现 lock/tighten-only 策略引擎（WP04）；本包只保证 profile/CLI 走正常合并、现有 `ManagedPolicy` 仍在其后生效。
- 不改 hook 的环境边界（`env_clear` + allowlist 保留，WP06）；不把 settings env 注入 hook。
- 不改 shell 沙箱语义与 `KIANA_SANDBOX*` 判定归属（WP05/WP08）。
- 不做 MCP “会话 → transport” 的完整管线（WP17）；本包只给 `StdioTransportOptions` 加覆盖字段并在 `kiana-mcp` 内单测。
- 不把认证凭据搬到 settings env 的存储层（keyring/auth.json 归 WP18）。
- 不新增 `${VAR:-default}` 模板语法（沿用 `resolve_config_value` 现有 `$NAME`/`${NAME}`/`$$`/`$!`/`!command`）。
- 不把 profile 选择结果写进会话文件 header（会话格式归 WP14；本包只提供运行时值与会话 getter）。
- 不新增依赖（源码扫描用手写词法扫描，不用 regex）；不做 `KIANA_LANG` 的 settings 接线（交互层当前无 settings 访问），注册表标 `deferred`。
- 不改 `resolve_config_value` 的 10s 同步超时模型（可取消性归后续 WP）；`env`/`profiles` 不写入任何落盘格式（会话 header 归 WP14）。

### 关键实现决定（codex 按此实现，不再自选）

1. 层枚举新增 `ConfigLayerSource::Profile`（precedence 65，`as_str() == "profile"`，`standard_path` 返回 `None`）与 `EnvDefault`（precedence 5，`as_str() == "env-default"`，`standard_path` 返回 `None`）；`ALL` 变 11 项。serde kebab-case 自动得到 `"profile"`/`"env-default"`。origins 只在内存，无需落盘迁移。
2. `ConfigLayer` 增加 `label: Option<String>` 与 `with_label`；`LayerFingerprint` 增加 `label: Option<String>` 并加 `#[serde(default, skip_serializing_if = "Option::is_none")]`；`layer_fingerprint`/`aggregate_fingerprint` 仅在 `Some` 时把 label 计入哈希。无新层、无 label 时指纹必须与 WP01 基线逐字节相同。
3. 合并与解析只用 `kiana-json`：`--settings` 内联 JSON、`--config-json`、`--config` 的值字面量一律 `kiana_json::parse`；需要输出/落盘时用 `kiana_json::stringify`/`format_js_number`。禁止用 `serde_json` 直接序列化写盘或协议值。
4. `SettingsInput`/`Settings` 末尾**类型化**追加两个键：`env: IndexMap<String, Value> = "env"`、`profiles: IndexMap<String, Value> = "profiles"`。理由：`setup.rs:14-16 settings_layer_value` 只序列化类型化字段，未类型化的键会从层投影里丢失；`profiles` 必须逐层可读才能给出 `defined_in`。顶层类型化键计数从 61/59 变为 **63/61**（`env` 与 `profiles` 依次收尾）。
5. `SettingsLoadPolicy { skip_user_project_local: bool, read_only: bool }` + `SettingsManager::create_with_policy(cwd, agent_dir, policy)`；`SettingsManagerCreateOptions`（22 处字面量构造）不动。`read_only` 下所有写盘入口（`persist_scoped_settings`、`commit_permissions`、`flush`）返回 `Err`，错误串固定 `settings are read-only (--no-config)`。
6. Profile 目录从**逐层原始值**构建（`ConfigLayers::layers()`，绝不用 `resolve().value()`）：同名 profile 由最高优先级层整体覆盖（不跨层合并）；`extends` 按数组顺序合并，后面的覆盖前面的；DFS 深度上限 8；环 → 错误；缺失父 profile → 错误；`profiles`/`$schema`/`settingsVersion` 出现在 profile 体内 → 诊断后忽略（不递归）。
7. Profile 的信任跟随 `defined_in`：定义在 Managed/System/Enterprise/User/CliFlag/Session 的 profile 的 `env` 视为可信；定义在 Project/Local 的按不可信处理（只进子进程且走拒绝名单，不进 auth overlay）。`resolve()` 里的 `profiles` 合并结果仅供参考，选择逻辑不得读它。
8. 选择器：`--profile` > `KIANA_PROFILE`；选择结果存到 `SettingsManager` 新增 API `set_profile_selector`/`profile_selector`（会话层从 manager 读，不依赖 `Args`）。`--profile` 未知名 → Error 退出 1；`KIANA_PROFILE` 未知名 → Warning 一次并忽略。
9. 一个 `CliFlag` 层内，`--settings`/`--config-json`/`--config` 全部按 argv 出现顺序应用；后出现的同键胜。既有专用 flag（`--model`/`--permission-mode`/`--add-dir` 等）仍由 `apply_cli_permission_overrides`/现有 getter 在之后覆盖，优先级高于同名 `--config`。
10. `--settings` 三形态：trim 后以 `{` 开头且 `}` 结尾 → 内联 JSON（必须对象）；`-` → 读 stdin（必须是管道且提示词不从 stdin 读，见下）；其他 → 相对 cwd 的文件路径。错误文案固定：`Invalid JSON provided to --settings`、`Settings file not found:`、`--settings must be a JSON object`。
11. `--settings -` 与提示词共用 stdin：`-` 要求 stdin 不是终端；若 print 模式同时需要从 stdin 读提示词（无位置参数）→ 启动期 Error `--settings - cannot share stdin with the prompt`；stdin 是终端 → `cannot read --settings from a terminal`。两条都以退出码 1 结束（用已导入的 `std::io::IsTerminal`，`app.rs:59`）。
12. `--no-config` 必须在任何配置读取前生效：在 `app.rs:299-305` 建 bootstrap manager **之前**预扫描 argv（先例：`--offline` 在 `app.rs:246-258` 就是用预扫描写的进程环境）。bootstrap manager 用 `create_with_policy(skip_user_project_local: true, read_only: true)`，`app.rs:306` 的 bootstrap proxy 因此不会从 User/Project/Local 取到值。`--no-config` 只接受无值形式；`--no-config=true/false` → `Error: --no-config does not take a value` 退出 1。
13. httpProxy：`app.rs:674` 现在只读 `get_global_settings()`。改为 CliFlag 层优先、其次 global（User）；Project/Local 永不贡献。CLI 显式给出时用新的 `apply_http_proxy_settings_override` 无条件设置大写 `HTTP_PROXY`/`HTTPS_PROXY`（现 `http_dispatcher.rs:228-240` 是“未设置才写”），保持“显式 CLI 覆盖 shell 环境”；User settings 维持现有“未设置才写”语义。把决策抽成纯函数（`Option<&str>` 输入 → `Option<String>`）以便测试，测试中禁止 `std::env::set_var`。
14. env 值一律走 `resolve_config_value`；模板缺失/`!command` 失败/超时 → 丢弃该条 + Warning 诊断，不中断启动。`!command` 只允许可信来源（User 及以上）；Project/Local 的 `!command` 拒绝。整条链路不写进程环境。
15. A/B 类：`EnvDefault` 层只承载 A 类默认值（`settings_key` 存在且当前由进程环境兜底的变量）。显式 settings（任何 ≥10 的层）胜于 `EnvDefault`。B 类变量（`KIANA_OFFLINE`、`KIANA_LOG`、`KIANA_TUI_DEBUG*`、`KIANA_SKIP_VERSION_CHECK`、`KIANA_TELEMETRY`、`KIANA_EXPERIMENTAL`、未来的 `KIANA_DISABLE_HOOKS`）在进程环境里只要存在（含空串）就覆盖 settings——保持 `defaults.rs:143-146` 现状；settings 的 `env` 里出现 B 类名 → 丢弃 + Warning。类型化 `enableInstallTelemetry` 仍是“env 缺失时的文档化回退”，不得禁止。
16. `KIANA_OUTPUT_LANGUAGE` 是 A 类，且与现状语义相反：`core_init.rs:30-41` 现在是“显式 > 环境变量 > settings”，设计 `00-config-design.md` §3.6 要求 A 类“settings 胜”。本包按设计改：抽出纯函数 `output_language_from(explicit, resolved)`，显式参数仍最高，其后读已合并 settings（env-only 时值来自 `EnvDefault`）。这是**有意的行为变更**，必须在 `docs/guide/settings.md` 写明。
17. settings env 消费者：bash 在 `resolve_spawn_context` 的 scrub/保留名删除之后、会话变量注入之前插入（会话键最终胜出；重新引入的保留名被过滤）；MCP `computed_env` 顺序为 继承进程 → settings_env → `options.env`（服务器配置最终胜出）；模型认证只走 `EffectiveEnv::auth_overlay()`（仅可信来源）。
18. MCP 不依赖 `kiana-config`：`StdioTransportOptions` 新增 `settings_env: IndexMap<String, String>`（普通 map），由调用方填好。
19. `CreateModelRuntimeOptions` 增加 `auth_context: Option<Arc<dyn AuthContext>>` 并透传给 `CreateModelsOptions.auth_context`；`agent_session_services.rs` 与 `sdk.rs` 的顺序改为 manager → `EffectiveEnv` → runtime。若调用方传入预构建 `model_runtime`，无法注入 overlay：记一次 Warning（`prebuilt model runtime: settings env not applied to auth`），并写入文档。
20. env 注册表：`EnvVarSpec { name, aliases, class, settings_key, project_allowed, secret, wired, deferred }`，class ∈ A/B/Selector/Credential/Internal；支持前缀族（如 `KIANA_EVAL_`）。AC14 的源码扫描是手写词法扫描（剥 `//`、`/* */` 注释后找 `KIANA_` token），不引入 regex；测试专用名用 `KIANA_TEST_*`/`KIANA_E2E_*` 前缀白名单。
21. 值掩码：`EffectiveEnv::masked()` 输出 `NAME=*** (origin=<source>, len=<n>)`；任何日志不得出现原值。`kiana doctor --env` 只读进程环境 + 注册表默认值（doctor 在配置加载之前运行），按名字排序输出 `NAME CLASS ORIGIN VALUE`，secret 显示 `***`。
22. 测试纪律：快照用 `insta`，待审文件是 `*.snap.new`，审阅用 `cargo insta review`（禁止 `cargo insta test --accept`）；命令一律 `cargo nextest run -p <crate> --test <target> -E 'test(<name>)'` 或 `--lib`；格式化只 `cargo fmt --check`。

## 现状（证据）

### 层与合并管线

- `crates/kiana-config/src/settings/layers.rs:70` `ConfigLayerSource` 枚举（9 变体）；`:93` `ALL` 9 项；`:106` `precedence`；`:121` `as_str`；`:136` `is_policy_source`；`:154` `standard_path`（文档 `:150-153`；Builtin/CliFlag/Session → `None`）。无 `Profile`/`EnvDefault`。
- `layers.rs:290-299` `ConfigLayer { source, path, value, diagnostics }`，无 label；`:303` `new`、`:314` `with_path`、`:320` `from_value`、`:325` `is_empty`。
- `layers.rs:444` `push`、`:450` `with_layer`、`:461` `layers`、`:469` `load_standard`、`:475` `load_standard_filtered`（遍历 `ALL`，跳过 `standard_path()==None` 的源）、`:505-549` `resolve`（文档 `:500-504`）；按 `precedence()` 稳定排序后合并，同优先级按 push 顺序，因此 Profile 层放在哪里 push 都会落到 Local(60) 与 CliFlag(70) 之间。
- `layers.rs:560-566` `LayerFingerprint { source, path, fingerprint }`；`:571-636` `MergedConfig`（`value()/origins()/origin()/layer_fingerprints()` 在 `:613`/`fingerprint()/diagnostics()/policy()`）；`:799-801` `layer_fingerprint`（`sha256_hex(&canonical_json(&layer.value))`）；`:803-818` `aggregate_fingerprint`（只哈希 `source.as_str()` + 0 字节 + canonical JSON + 0 字节，无 label/名字）。指纹是 `"sha256:" + 64 hex`，共 71 字符。
- `crates/kiana-config/Cargo.toml:43` 注释说明分层指纹“与 codex `version_for_toml` 同一做法”，可作为 codex 指纹源的落地依据。

### SettingsManager 与覆盖现状

- `crates/kiana-config/src/settings/mod.rs:192-195` `SettingsManagerCreateOptions` 只有 `project_trusted`（**22** 处字面量构造）；`:1180` `create`、`:1199` `create_with_options`、`:1226` `from_storage_with_options`；`:1348/1353/1358` `get_settings/get_global_settings/get_project_settings`；`:1363` `is_project_trusted`；`:1373` `reload`；`:1421-1426` `apply_overrides`（直接 `deep_merge` 进内存 `state.settings`，不落盘、不入层、不进指纹，之后一次 `reload`/写盘即丢失）；`:1435` `update_project_permissions`、`:1456` `update_global_permissions`、`:1482` `commit_permissions`、`:1505` `flush`、`:1512` `drain_errors`；`:975` `persist_scoped_settings`；`:201-208` `SettingsError { scope, path, error }`（字段全 pub）。
- `crates/kiana-session/src/agent_session/setup.rs:14-16` `settings_layer_value`（只序列化显式配置的**类型化**字段，是层投影的唯一出口）；`:25` 起 `sanitize_config_layer_value`；`:48-94` `load_session_config_layers`：只 push policy 层、User、受信时的 Project、Local，**从不 push CliFlag/Session**（`crates/kiana-session/src/agent_session/permissions_api.rs:73` 只把 CliFlag 当 `--add-dir` 的来源标签）；`:123-134` `session_config_diagnostics`（`:129` 再调一次 load）。
- `crates/kiana-session/src/agent_session/core_init.rs:190-191` `load_session_config_layers(...)` + `resolve()`；`:241-242` `config_fingerprint`/`config_origins`；`crates/kiana-session/src/agent_session/mod.rs:535/537/539` 三者只在内存（`:840` `mod tests;`，已有 `tests.rs` 可访问 `pub(super)` 助手，经 `:770` 重导出 setup 项）；`permissions_api.rs:294` `settings_config_fingerprint()`。
- `crates/kiana-session/src/agent_session/setup.rs:363-374` `settings_language`（读原始 `output_language`，再 `ui.outputLanguage`/`ui.output_language`）；`core_init.rs:30-41` 输出语言优先级现状是“显式 > `KIANA_OUTPUT_LANGUAGE`（`:37`）> settings”。

### CLI 与启动期

- `crates/kiana-coding-agent/src/cli/args.rs:131-252` `Args` 无 `settings/config/config_json/profile/no_config` 字段；`:248-249` `unknown_flags`（未知长选项不报错、留给扩展解析）；`:251` `diagnostics`；`:335` `parse_args` 为逐字符串匹配（`:374-375` `-c`/`--continue`、`:405-411` `--session`/`--session-id`/`--fork`、`:465` `--permission-mode=`、`:533` `--add-dir=`、`:560-561` `--print`/`-p`）；`:736-941` `HELP_TEMPLATE`，当前没有任何配置覆盖选项。
- `crates/kiana-coding-agent/src/app.rs:59` 已导入 `std::io::{IsTerminal, Read}`；`:228-234` doctor 早返回；`:246-258` `--offline` 的 argv 预扫描（启动期写进程环境，`KIANA_SKIP_VERSION_CHECK` 在 `:253`）；`:299-305` bootstrap `SettingsManager::create_with_options(..., project_trusted: Some(false))`；`:306` bootstrap proxy；`:314-330` 包管理、`:331-342` 配置步骤；`:363` `parse_args`；`:362-387` 打印 `Error:`/`Warning:`，任一 Error 返回退出码 1；`:488-499` `--use-theme` 走 `apply_overrides`；`:674` 重套 httpProxy 只读 `get_global_settings()`；`:733-751` print 模式从管道 stdin 读提示词；`:2105-2111` 以信任结论建 runtime manager（`project_trusted` 已知，注释说明未受信时项目层为空）；`:2116` `install_default_mcp_sandbox_for_permissions`；`:2216-2240` 建 services；`:2389` 每次建 runtime 都调 `apply_cli_permission_overrides`（定义 `:2405-2433`）。
- `crates/kiana-core/src/http_dispatcher.rs:228-240` `apply_http_proxy_settings`：只写大写 `HTTP_PROXY`/`HTTPS_PROXY`，且“已设置则不覆盖”；None/空串 no-op。
- `crates/kiana-coding-agent/src/package_manager_cli.rs:2059` `handle_config_command`（`:2080-2085` 只认 `args[0] == "config"`），`parse_args` 不得吞掉 `kiana config ...`。
- `crates/kiana-coding-agent/tests/args.rs:931` `help_matches_ts_cli_golden`、`:947` `help_with_extensions_matches_ts_golden`、`:971-977` 字节比对；golden 在 `crates/kiana-coding-agent/tests/golden/help.txt`、`help_with_extensions.txt`。

### settings schema / profiles 缺口

- `crates/kiana-config/src/settings/schema.rs:97` `macro_rules! settings_object`（`:90-96` 文档说明“已知键类型不符 → 留 `extra`”）；`:832` 调用；`SettingsInput` 字段 `:839-901`（末尾 `queue_mode`/`websockets`）、`Settings` `:913+`（末尾 `fullscreen_wheel_scroll_lines`），两者都无 `env`/`profiles`；`:1046` `validate_settings_schema`（`未列出的键（未知键）放行`）。
- `crates/kiana-config/tests/config_schemas.rs:710` `settings_input_mirrors_the_61_top_level_properties`（期望数组 `$schema` 打头、`queueMode`/`websockets` 收尾）、`:776` `SettingsInput::known_keys().len() == 61`、`:785` 运行期过滤后断 59。
- `crates/kiana-config/src/settings/diagnostics.rs` 把 `drain_errors` 转 Warning，文案 `Invalid settings file {path}: {message}` / `Invalid {scope} settings: {message}`，按 `type\0message` 去重。

### 环境变量现状（分散、无清单）

- `crates/kiana-core/src/config.rs:178/180/184/186`：`KIANA_CODING_AGENT_DIR`、`KIANA_CODING_AGENT_SESSION_DIR`、`KIANA_API_BASE_URL`、`KIANA_INSTALLER_API_BASE`。
- `crates/kiana-config/src/defaults.rs:78` `are_experimental_features_enabled()`（只认 `"1"`，每次调用重读进程环境）；`:93` `ENV_RADIUS_GATEWAY`；`:127` `is_truthy_env_flag`；`:143-146` `is_install_telemetry_enabled`（`KIANA_TELEMETRY` 连空串都完全覆盖 settings）；`:153-166` `is_install_telemetry_enabled_with_env(settings_manager, telemetry_env: Option<&str>)`（`Some("")` → false，`None` → 回落 settings）。
- 已存在但散落：`KIANA_LOG`（`crates/kiana-config/src/logging.rs:56`）；`KIANA_OFFLINE`（`crates/kiana-resources/src/package/mod.rs:121`，且 `app.rs:246-258` 启动期写进程环境）；`KIANA_SKIP_VERSION_CHECK`（`app.rs:253`）；`KIANA_BWRAP`（`crates/kiana-sandbox/src/bwrap.rs:195`、`crates/kiana-coding-agent/src/doctor.rs:1048`）；`KIANA_MEMORY`（`crates/kiana-session/src/memory_wiring.rs:80`）；`KIANA_BACKGROUND_CONCURRENCY`（`crates/kiana-session/src/background/mod.rs:60` 文档、`:80` 读取）；`KIANA_OUTPUT_LANGUAGE`（`core_init.rs:37`）；`KIANA_SANDBOX_POLICY`（`crates/kiana-sandbox/src/execution_policy.rs:277`、`app.rs:2521/2523`）；`KIANA_TUI_DEBUG*`（`crates/kiana-tui/src/main_screen.rs:827/1321`）；`KIANA_LANG`（`crates/kiana-interactive/src/render_core/i18n.rs:871-882`）；`KIANA_PERMISSIONS`/`KIANA_PERMISSION_MODE`（`crates/kiana-permissions/src/policy.rs:879/1052` 的兜底）；`KIANA_CONTINUITY*`（`crates/kiana-session/src/continuity.rs:100-110` 文档“总开关只提供默认值”，`from_env` `:109-115`、`from_lookup` `:120+`、主开关读取 `:126`）。`KIANA_PROVIDER`/`KIANA_MODEL` 只在 bash 子进程注入与 `kiana-evals` 读取，主程序不用它们选模型。`KIANA_DISABLE_HOOKS` 目前不存在。

### env 注入消费者现状

- 模板：`crates/kiana-config/src/resolve_config_value.rs` `ConfigEnv` `:98-103`（Some map 未命中/空串时回落进程环境）；`:106` `COMMAND_TIMEOUT_MS = 10_000`；`:112` `MAX_BUFFER_BYTES = 1 MiB`；`:138` 进程级缓存（键含完整 `!command`，失败也缓存）；`:853` `resolve_config_value`、`:864` `_uncached`、`:880` `_uncached_with_shell`、`:964` `_or_throw`、`:1009` `_or_error`、`:1024` `resolve_headers`。任一变量缺失 → 整值 `None`（文档 `:293-298`）；同步阻塞、无取消参数。
- bash：`crates/kiana-tools/src/bash.rs:299-316` `BashToolOptions`（`expose_session_environment` 默认 true，无 settings env 插槽）；`:232` `is_sensitive_subprocess_env_name`（后缀 `_KEY/_TOKEN/_SECRET/_PASSWORD/_CREDENTIAL`、`DATABASE_URL` 等；**`HTTP_PROXY` 不在其中**）；`:261` `scrubbed_shell_env`；`:1054-1095` `resolve_spawn_context`：`scrubbed_shell_env()` → 删 `KIANA_SESSION_ID`/`KIANA_SESSION_FILE`/`KIANA_PROVIDER`/`KIANA_MODEL`/`KIANA_REASONING_LEVEL`（`:1062-1068`）→ 会话变量注入（`:1069-1091`）→ `spawn_hook`。`crates/kiana-tools/Cargo.toml:29` 依赖 `kiana-config`。
- hooks：`crates/kiana-hooks/src/command.rs:113` `build_hook_environment(source, allowlist, overrides)`（调用 `:164`，测试 `:382`）；`:177` `.env_clear()` 后仅 `.envs(...)`。
- MCP：`crates/kiana-mcp/src/transports/stdio.rs:412-437` `StdioTransportOptions`（`env` `:425`、`inherit_env` `:427`、`env_policy` `:433`）；`:521` `computed_env`（默认继承进程环境，合并 `options.env`，可选 `sanitized_env`）；`:549` `build_command`；`:555-566` `configure_command` 先 `env_clear`（`:565`）再 `envs(computed_env)`（`:566`）。`crates/kiana-mcp/Cargo.toml` **不依赖** `kiana-config`，只能用普通 `IndexMap<String, String>` 传覆盖；唯一构造点 `crates/kiana-builtin-extensions/src/mcp/runtime.rs:784-795`。
- 模型认证：`crates/kiana-ai/src/models/mod.rs:691-701` `CreateModelsOptions`（`auth_context` `:697`，缺省 `default_provider_auth_context()`）；`crates/kiana-ai/src/auth/resolve.rs:139-142` 私有 `OverlayEnvAuthContext { base, env }`（实现 `:145+`，`||` 语义：空值回退 base），只在 `:250-253` 由 `overrides.env` 构造；`crates/kiana-ai/src/auth/context.rs:51/89/91/112` `DefaultProviderAuthContext` 读 `std::env::var_os`；`crates/kiana-ai/src/types.rs:1535` `pub type ProviderEnv = IndexMap<String, String>`；`crates/kiana-config/src/models/composer.rs:1545-1551` `config_context_env` 用 `AuthContext::env(name)` 解析 models.json 里的 `$VAR` 模板。
- `crates/kiana-config/src/models/runtime.rs:235` `CreateModelRuntimeOptions` **没有** `auth_context`；`:756` `ModelRuntime::create`；`:896-901` `ModelRuntime::new` 构造 `create_models(CreateModelsOptions { credentials, models_store, auth_context: None, identity: None })`。全 workspace **52** 处 `CreateModelRuntimeOptions {` 字面量，其中 **50** 处带 `..Default::default()`，其余两处需补字段。
- `crates/kiana-session/src/agent_session_services.rs:155` 文档、`:159-176` `CreateAgentSessionServicesOptions`；`:350-355` **先**建 `ModelRuntime`，`:359-365` **后**取 `options.settings_manager`——本包必须改成 manager → EffectiveEnv → runtime。`crates/kiana-session/src/sdk.rs:179-215` `CreateAgentSessionOptions`；`:347-356` 建 runtime、`:358-359` 取 manager，同样要改。

### 测试与文档现状

- 层测试：`crates/kiana-config/tests/config_layers.rs`（`higher_layer_wins_for_every_source` 遍历 `ALL`、`origins_identify_the_actual_winner`、`fingerprints_are_order_insensitive_and_value_sensitive`、`array_merge_is_table_driven`、`managed_policy_cannot_be_overridden_by_project`；测试起点 `:16/35/62/96/131/181/201/235/274/291/305`）。
- CLI 冒烟：`crates/kiana-coding-agent/tests/cli_smoke.rs:54-62`（`env_clear` + `KIANA_CODING_AGENT_DIR`/`KIANA_PACKAGE_DIR`/`KIANA_SKIP_VERSION_CHECK=1`/`KIANA_OFFLINE=1`），`:75` 10s 超时。
- 真 E2E：`crates/kiana-coding-agent/tests/product_e2e.rs:25-71` 本地确定性 OpenAI-compatible mock（**只记录请求 JSON body，不记录 header**）；`:73-142` `handle_connection`/`response_for`（按最后消息角色脚本化 bash）；`:283-330` `Workspace::new`（agent/models.json 单模型 `e2e-model`、预写 v3 session header）；`:337-359` `command_for`（`:340` 总是带 `--session <file>`，`env_clear` + PATH/HOME/`KIANA_CODING_AGENT_DIR`/`KIANA_PACKAGE_DIR`/`KIANA_CONTINUITY=1`/`KIANA_CONTINUITY_DIR`/`KIANA_OFFLINE=1`/`KIANA_SKIP_VERSION_CHECK=1`/`FORCE_COLOR=0`/`TERM=dumb`）；`:361-387` `run`（stdin null、30s kill）；`:527-533` `session_text`、`:567+` `session_digest`；`:617` 用 `--print`；`:1107` 附近有 “Permission denied” 断言。集成测试的模块用法见 `crates/kiana-session/tests/session_support/mod.rs:227` 与 `crates/kiana-session/tests/regression_2753_reload_stale_resource_settings.rs`（`mod session_support;` + `SessionManager::in_memory`）。
- 规则拒绝原因：`crates/kiana-permissions/src/policy.rs:1201-1221` 规则 `{"tool":"bash","decision":"deny","reason":"..."}` 的 `reason` 原样返回。
- doctor：`crates/kiana-coding-agent/src/doctor.rs:1309-1319` `DOCTOR_HELP`、`:1322` `is_doctor_command`、`:1327` `run_doctor_command`、`:1333-1337` 对任何非空未知参数报 `unknown doctor argument`；`tests/doctor.rs` 现有 **7** 个测试（`:74/116/136/155/170/193/235`）。
- 文档：`docs/guide/settings.md:45-76`（文件表与 6 条覆盖规则；规则 4 在 `:62` 明说 Local 只给 permissions/hooks；规则 6 在 `:64` 只说“只影响当前进程，不写回设置文件”，**没有**指纹声明）；`:179` “59 个类型化顶层键”；`:270` 嵌套键。`docs/guide/cli.md:372` 诊断、`:387` 代码接受但 help 未列出、`:401` 子命令；`docs/guide/_inventory.md:633`；`docs/GLOSSARY.md`。
- `kiana-json`：`crates/kiana-json/src/js_parse.rs:133` `parse`（crate 根重导出，V8 语义：`1e400` → null、无深度上限）；`js_num.rs:83` `format_js_number`；`js_object.rs:232` `stringify`；`:118` `sort_js_keys`。目标 crate 均已依赖 `kiana-json`。

## 可抄来源

> 许可只做事实记录（用户明确：许可不构成禁抄）。所有路径相对 `/home/ctyun/code/kiana/reference_project`，每个源都已打开核对。ClaudeCode 仓库**没有** LICENSE 文件（记为“无”）；codex、gemini-cli 为 Apache-2.0。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
| --- | --- | --- | --- | --- |
| `ClaudeCode/src/main.tsx:432-470`、`:502-510`、`:858`、`:1006` | 无 | `loadSettingsFromFlag`（`:435-436` trim 后 `{` 开头且 `}` 结尾即内联 JSON；`:441` `Invalid JSON provided to --settings`；`:467` `Settings file not found:`）；`eagerLoadSettings`（`:502-510`，`:858` 是 main 里的调用点，`:1006` 是 option 定义） | TS → Rust：`parse_args` 只存原文，层构建时统一 `kiana_json::parse`；路径相对 cwd；`-` 读 stdin（本包新增，TTY/提示词冲突见决定 11） | `crates/kiana-config/src/settings/cli_overrides.rs`、`crates/kiana-coding-agent/src/cli/args.rs` |
| `ClaudeCode/src/utils/settings/settings.ts:319`、`:538`、`:645` | 无 | `getSettingsForSourceUncached` 按来源取设置；`settingsMergeCustomizer`（数组 concat 去重）；`loadSettingsFromDisk` | 结构参考：Kiana 已有 `merge_value_into` + `array_merge_mode`，**不要另写合并器**；只抄“来源 → 值”的取法与错误文案风格 | `crates/kiana-config/src/settings/cli_overrides.rs`（调用现成合并） |
| `ClaudeCode/src/utils/settings/constants.ts:7`、`:128-174` | 无 | `SETTING_SOURCES` 枚举、`parseSettingSourcesFlag`、`getEnabledSettingSources`/`isSettingSourceEnabled` | 用 `ConfigLayerSource` 替代枚举；`--no-config` 的过滤集合就是这里的 enabled-source 思路 | `crates/kiana-config/src/settings/load_policy.rs` |
| `ClaudeCode/src/utils/managedEnv.ts:85-187` | 无 | `filterSettingsEnv`（剥掉宿主注入变量）；`TRUSTED_SETTING_SOURCES`（`:105`，注释解释 project/local 可改 `ANTHROPIC_BASE_URL` 故不可信）；`applySafeConfigEnvironmentVariables`（`:124`，可信源全量、project/local 只给 `SAFE_ENV_VARS`、policy 最后）；`applyConfigEnvironmentVariables`（`:187`） | **不要抄 `process.env` 写入**：Kiana 用每会话 `EffectiveEnv`；信任模型照抄（可信源全量 / 项目源白名单→本包改成拒绝名单） | `crates/kiana-config/src/settings/env.rs` |
| `ClaudeCode/src/utils/managedEnvConstants.ts:14`、`:64-70`、`:75`、`:108` | 无 | `PROVIDER_MANAGED_ENV_VARS`、`isProviderManagedEnvVar`（`:64-70`）、`DANGEROUS_SHELL_SETTINGS`、`SAFE_ENV_VARS`（注释逐类列出危险项） | 转成 Rust 常量表：`PROVIDER_ROUTING_ENV_PREFIXES`、`SAFE_ENV_VARS`→“项目源拒绝名单”的补集；补 `KIANA_*`、`PATH`、`LD_*`、`DYLD_*`、`BASH_ENV`、`ENV`、`SHELLOPTS`、`IFS`、`NODE_*`、`OTEL_*`、代理变量 | `crates/kiana-config/src/settings/env.rs` |
| `ClaudeCode/src/utils/envValidation.ts:9` | 无 | `validateBoundedIntEnvVar`：合法/截断/非法，非法时回退默认并记日志 | `EnvVarSpec` 的数值校验（`KIANA_BACKGROUND_CONCURRENCY` 等），非法值 Warning + 默认值 | `crates/kiana-config/src/settings/env_registry.rs` |
| `ClaudeCode/src/utils/settings/types.ts:35`、`:333` | 无 | `EnvironmentVariablesSchema = z.record(z.string(), z.coerce.string())`；settings `env` 键 | zod `coerce.string()` → 用 `kiana-json` 的 `format_js_number` 复刻 JS `String()`：number/bool 转字面量；null/对象/数组 → 诊断并忽略（不照抄 `[object Object]`） | `crates/kiana-config/src/settings/schema.rs`、`env.rs` |
| `ClaudeCode/src/cli/print.ts:291`、`:3719` | 无 | print 模式把 flag settings 内联进 `setFlagSettingsInline(merged)` | 结构参考：Kiana 的 CliFlag 层一次性构建，print/交互/TUI 共用同一份，不按模式分叉 | `crates/kiana-coding-agent/src/app.rs` |
| `codex/codex-rs/utils/cli/src/config_override.rs:19`、`:49`、`:95`、`:108`、`:123`、`:141-159` | Apache-2.0 | `CliConfigOverrides` + `parse_overrides`（`splitn(2,'=')`、字面量解析、失败回退字符串、去引号）；`parse_toml_value`（`:95`）；`collect_config_overrides`/`localize_config_arg`（`:108`/`:123`）；单测 `:141-159` 含 `fails_on_unquoted_string`（`:157`） | Rust → Rust：几乎直抄；TOML 字面量换成 JSON 字面量；`key:=raw` 是新增分支；点路径+数组下标用 `build_cli_overrides_layer` 的建表逻辑 | `crates/kiana-config/src/settings/cli_overrides.rs` |
| `codex/codex-rs/config/src/overrides.rs:9` | Apache-2.0 | `build_cli_overrides_layer`：把点路径表逐段建表/替换 | 直接抄“逐段下钻、冲突即报错”的写法；返回 `Value` 再包 `ConfigLayer` | 同上 |
| `codex/codex-rs/config/src/state.rs:47-74`、`:636`、`:686` | Apache-2.0 | `LoaderOverrides { ignore_user_config, ignore_project_config, ignore_user_and_project_exec_policy_rules }`（`:47-74`，ignore 字段 `:60-63`）；`with_user_config_profile`（`:636`）；`with_session_config`（`:686`） | 抄字段命名与“忽略但仍加载 policy”的测试矩阵；`--no-config` 映射到 `SettingsLoadPolicy`；profile 的 session 覆盖对应 `Session` 层 | `crates/kiana-config/src/settings/load_policy.rs`、`settings/mod.rs` |
| `codex/codex-rs/config/src/profile_toml.rs:24`、`config_toml.rs:374/378` | Apache-2.0 | `ConfigProfile`（`deny_unknown_fields` 的强类型 profile）；`profile: Option<String>` 选择键与 `profiles: HashMap<...>` | Kiana profile 必须接受全部 settings 键（自由形态），**不能**抄 `deny_unknown_fields`；只抄“选择键 + 未知名报错文案”与 profile 名合法性校验 | `crates/kiana-config/src/settings/profiles.rs` |
| `codex/codex-rs/config/src/config_layer_source.rs:9-31`、`:80-99`、`:116-128` | Apache-2.0 | 层来源枚举、优先级、`ConfigLayerMetadata`/`ConfigLayer` 结构 | 对照 Kiana `ConfigLayerSource`/`ConfigLayer` 的命名与溯源字段；Kiana 已有实现，只用来核对 label/origins 的组织方式 | `crates/kiana-config/src/settings/layers.rs`（核对） |
| `codex/codex-rs/config/src/fingerprint.rs:9`、`:56` | Apache-2.0 | `record_origins`；`version_for_toml`（规范化 JSON 的 SHA256） | 已有同做法（`crates/kiana-config/Cargo.toml:43` 注释）；只借“把来源/名字纳入哈希”的字段选择 | `crates/kiana-config/src/settings/layers.rs`（核对） |
| `codex/codex-rs/config/src/loader/mod.rs:560-590` | Apache-2.0 | `load_user_config_layer` 与按优先级插层 | 对照“层读取后立即构建元数据”的顺序；Kiana 在 `load_session_config_layers` 做同样的事 | `crates/kiana-session/src/agent_session/setup.rs`（核对） |
| `codex/codex-rs/config/src/merge.rs:57` | Apache-2.0 | `merge_toml_values` 递归合并 | 仅对照合并语义；Kiana 用 `merge_value_into`，不另写 | 无（核对） |
| `codex/codex-rs/config/src/shell_environment_policy.rs:15-83`、`protocol/src/shell_environment.rs:19`/`:76`/`:83`/`:112`/`:185`/`:191`、`protocol/src/config_types.rs:207-262` | Apache-2.0 | `shell_environment_policy.rs` 只有 TOML 类型；真正行为在 `shell_environment.rs`：`NON_INHERITABLE_ENV_VARS`（`:19`）、`create_env`（`:76`）、`create_env_from_vars`（`:83`）、`populate_env`（`:112`）、UNIX/WINDOWS 分支（`:185`/`:191`）；`config_types.rs` 是策略类型定义 | 抄“默认不继承 + 显式集合 + 核心变量白名单”的数据结构；Kiana 语义是“继承进程环境 + settings 覆盖 + 项目源拒绝名单”，只借表与函数分层 | `crates/kiana-config/src/settings/env.rs`、`crates/kiana-tools/src/bash.rs` |
| `codex/codex-rs/exec/src/cli.rs:69-75`、`exec/src/lib.rs:289-293` | Apache-2.0 | `--ignore-user-config`、`--ignore-rules`（`:69-75`）与冲突检查（`lib.rs:289-293`） | Codex **有**对应 flag：照抄“忽略层但仍保留 policy/规则”的语义与冲突报错；Kiana 做成全局长选项 `--no-config` | `crates/kiana-config/src/settings/load_policy.rs`、`args.rs` |
| `gemini-cli/packages/cli/src/utils/deepMerge.ts:24-83` | Apache-2.0 | `mergeRecursively`、`__proto__/constructor/prototype` 守卫（`:31-33`）、`customDeepMerge`（`:83`） | Rust 无原型链，守卫不需要；只借“按路径策略选择合并方式”的组织方式（Kiana 已有 `array_merge_mode`，以 Kiana 为准） | `crates/kiana-config/src/settings/cli_overrides.rs`（合并调用点） |
| `gemini-cli/packages/cli/src/config/settings.ts:61`、`:265` | Apache-2.0 | `getMergeStrategyForPath` 逐路径合并策略、`mergeSettings` | 不新造策略表：Kiana `array_merge_mode` 已有 9 层表；只用来核对“permissions 数组 concat+dedupe”的期望 | 无（核对） |
| `gemini-cli/packages/cli/src/utils/envVarResolver.ts:24-85` | Apache-2.0 | `${VAR}`、`${VAR:-default}` 展开与对象递归 | **只抄错误/缺失处理思路**；不引入 `:-default`（Kiana 缺失即整值 `None`） | `crates/kiana-config/src/settings/env.rs` |
| `gemini-cli/packages/cli/src/config/settingsSchema.ts:1177-1178` | Apache-2.0 | 只在注释里写“model aliases 支持 extends”，无真实解析实现 | 负面证据：extends 无实现可抄；确认本包必须自写 DFS/环检测 | 无 |
| 自写 | — | `profiles.extends` 的 DFS、环检测、深度 8、禁键忽略、`defined_in` 信任、同名整体覆盖 | 行为按 `/tmp/kplan/feature-gap/00-config-design.md` §3.4；错误文案必须稳定可快照（见 AC06） | `crates/kiana-config/src/settings/profiles.rs` |
| 自写 | — | `--no-config` 的 Kiana 语义：CLI 预扫描、只读策略、bootstrap 不读 User/Project/Local；`--settings -` 的 stdin 冲突规则 | Codex 的 `--ignore-user-config`/`--ignore-rules` 只到 exec 子命令且无 stdin 交互；本包补 `SettingsLoadPolicy`、预扫描与冲突错误 | `crates/kiana-config/src/settings/load_policy.rs`、`args.rs`、`app.rs` |
| 自写 | — | 每会话 `EffectiveEnv`（不改进程环境）、逐名 origin、掩码、B 类硬开关、A/B/Selector/Credential 注册表 | Claude 直接改 `process.env`（`managedEnv.ts:124/187`），不能照抄；改为纯数据 + `EnvSnapshot` 注入，便于单测 | `crates/kiana-config/src/settings/env.rs`、`env_registry.rs` |
| 自写 | — | `--config` 值类型规则（JSON 字面量优先、`:=` 强制字符串）、数组下标越界/空洞报错、layer-local 语义 | Codex 用 TOML 解析；Kiana 必须走 `kiana-json`（`parse` + `format_js_number`）保证字节稳定 | `crates/kiana-config/src/settings/cli_overrides.rs` |
| 自写 | — | `env`/`profiles` 的类型化 schema、逐层 catalog、`kiana doctor --env` 视图 | Claude/zod 只有 `env` 的 record 形态、无 profiles，且 doctor 视图无对应实现 | `crates/kiana-config/src/settings/schema.rs`、`profiles.rs`、`crates/kiana-coding-agent/src/doctor.rs` |

## 验收条件

> 所有 AC 都必须能在干净 checkout 上重复执行。命令一律在 `/home/ctyun/code/kiana` 下运行。e2e 一律复制 `crates/kiana-coding-agent/tests/product_e2e.rs:25-71/283-400` 的 mock provider 与 `command_for/run` 骨架（`env_clear` + `KIANA_CODING_AGENT_DIR`/`KIANA_PACKAGE_DIR`/`KIANA_OFFLINE=1`/`KIANA_SKIP_VERSION_CHECK=1`/`FORCE_COLOR=0`/`TERM=dumb`，30s 上限），models.json 追加第二个模型 `e2e-model-b`。快照审阅只用 `cargo insta review`；判定快照已落盘用 `git status --porcelain | grep -c '\.snap\.new'` 等于 0 且 `*.snap` 已提交。

### 完成定义（DoD，每个切片收尾都要满足）

- 本包 **20** 条 AC 全部通过；`cargo nextest run -p kiana-config -p kiana-session -p kiana-coding-agent -p kiana-ai -p kiana-tools -p kiana-mcp` 零失败（涉及 daemon 前先 `cargo build -p kiana-env`）。
- `cargo clippy -p kiana-config -p kiana-session -p kiana-coding-agent -p kiana-ai -p kiana-tools -p kiana-mcp` 无新增 warning（与切片开始前输出逐条比对）。
- `cargo fmt --check` 通过（只校验，不修改）。
- 文档按 S6 清单更新；`schemas/settings.schema.json` 由 WP01 生成器重新生成并提交。
- 不新增依赖；不改 `[profile.test] debug = 0`；不改任何已落盘 JSON 的字段语义（`env`/`profiles` 是新增键，旧文件无需迁移；新文件被旧版本读取时未知键落 `extra` 并放行）。

### WP02-AC01 `--config` 解析与层合并（正向）

- 场景（表驱动，全部必须命中）：`theme=dark` → `{"theme":"dark"}`；`theme:="123"` → 字符串 `"123"`；`theme=123` → 数字 `123`；`quietStartup=true` → 布尔；`modelThinkingLevels.x=null` → `null`；`defaultTools=["read"]` → 数组；`permissions.rules[0]={"command":["git","status"],"decision":"allow"}` → 对象落数组下标 0；`a.b.c=1` → 三层对象；连续 `a[0]=x`、`a[1]=y` → 两元素数组；同键重复赋值后者胜；数字字节按 JS 规则：`x=1e21` 序列化为 `1e+21`、`x=-0` 为 `0`。
- 验证：新增 `crates/kiana-config/tests/cli_config.rs`：`parse_table_matches_design`（insta `cli_config__parse_table.snap`）、`assignments_merge_in_argv_order`、`array_index_creates_and_replaces`、`array_index_is_layer_local`（下层已有数组时，合并是 concat，下标只作用于本层——测试固化该语义）、`raw_string_escape_hatch`、`numbers_are_formatted_by_js_rules`。命令：`cargo nextest run -p kiana-config --test cli_config -E 'test(parse_table_matches_design) | test(assignments_merge_in_argv_order) | test(array_index_creates_and_replaces) | test(array_index_is_layer_local) | test(raw_string_escape_hatch) | test(numbers_are_formatted_by_js_rules)'`。
- 通过判据：退出码 0；`cargo insta review` 后 `git status --porcelain` 不含 `*.snap.new`；测试内 `assert_eq!` 全过；解析结果经 `ConfigLayers::push(ConfigLayer::from_value(CliFlag, v))` 后 `resolve().value()` 与期望 `kiana_json::parse` 值相等；数字用例的序列化字节逐字等于 `1e+21`/`0`。

### WP02-AC02 非法输入一律失败且无部分应用（负向）

- 场景：`--config =x`、`--config theme`（无 `=`）、`--config a[]=1`、`--config a[x]=1`、`--config a[-1]=1`、`--config a[2]=1`（无前驱、禁止空洞）、`--config a.b=1` 当 `a` 已是标量、`--config-json '[]'`、`--config-json '{bad'`、`--settings /nonexistent.json`、`--settings '{bad'`、`--settings '[]'`、`--settings -`（stdin 为空 / stdin 是 TTY）。
- 验证：`crates/kiana-config/tests/cli_config.rs` 的 `invalid_assignments_are_errors`（逐条断言 `Err` 的 `Display` 前缀）、`config_json_must_be_object`、`settings_inputs_must_be_objects`；`crates/kiana-coding-agent/tests/config_cli.rs` 的 `invalid_config_exits_one`（子进程逐条跑，含空 stdin 的 `--settings -`）；TTY 分支用纯函数 `settings_stdin_policy(is_terminal: bool, prompt_from_stdin: bool) -> Result<(), SettingsStdinError>` 单测（子进程无法伪造 TTY）：`crates/kiana-coding-agent/src/cli/args.rs` 内 `settings_stdin_policy_matrix`。命令：`cargo nextest run -p kiana-config --test cli_config -E 'test(invalid_assignments_are_errors) | test(config_json_must_be_object) | test(settings_inputs_must_be_objects)'`、`cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(invalid_config_exits_one)'` 与 `cargo nextest run -p kiana-coding-agent --lib -E 'test(settings_stdin_policy_matrix)'`。
- 通过判据：每条命令退出码 `1`；stderr 含 `Error: invalid --config` / `Error: Invalid JSON provided to --settings` / `Error: Settings file not found:` / `Error: --config-json must be a JSON object`；stdout 为空；agent 目录下 `sessions/` 不存在或为空；不向 mock provider 发请求（`provider.request_count() == 0`）。

### WP02-AC03 `--settings` 三种形态与 argv 顺序

- 场景：文件（相对 cwd）、`-`（stdin 管道、提示词走位置参数）、内联 JSON 三种形态都能生效；同一 flag 重复时后者覆盖前者；两个文件同层深合并（`permissions` 数组 concat 去重、标量后者胜）；`--settings` 与 `--config` 混排按 argv 顺序。
- 验证：`crates/kiana-coding-agent/tests/config_cli.rs`：`settings_file_sets_model`、`stdin_settings_set_model`、`inline_settings_set_model`、`later_settings_wins`；unit `crates/kiana-config/tests/cli_config.rs::settings_inputs_merge_in_order`。命令：`cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(settings_file_sets_model) | test(stdin_settings_set_model) | test(inline_settings_set_model) | test(later_settings_wins)'` 与 `cargo nextest run -p kiana-config --test cli_config -E 'test(settings_inputs_merge_in_order)'`。
- 通过判据：4 次进程退出码 0、stderr 不含 `Error:`/`Warning:`；mock 捕获的请求体 `model` 等于该用例 settings 指定的值（`e2e-model-b`）；同层深合并断言 `resolve().value()["permissions"]["rules"]` 的长度与内容；两次 `--settings` 顺序反转后 `model` 字段随之反转。

### WP02-AC04 `--config-json` 与来源顺序

- 场景：`--config-json '{"defaultModel":"e2e-model"}' --settings f.json`（f 设 `e2e-model-b`）→ 后出现者胜；反序 → 前者胜；`--config defaultModel=e2e-model-b` 放在最后 → 胜；`--config-json` 必须是对象。
- 验证：`config_cli.rs::source_order_is_argv_order`（3 次成功运行）、`cli_config.rs::config_json_must_be_object`。命令：`cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(source_order_is_argv_order)'`。
- 通过判据：3 次成功运行各退出码 0，请求体 `model` 依次为 `e2e-model-b`、`e2e-model`、`e2e-model-b`；`--config-json` 非对象时退出码 1、mock 请求数 0，stderr 含 `Error: --config-json must be a JSON object`。

### WP02-AC05 profile 选择与层位

- 场景：`profiles.ci` 定义在全局 settings；`--profile ci` 生效；`KIANA_PROFILE=ci` 在无 flag 时生效；两者同时给时 flag 胜；`--profile` 未知名 → Error 退出 1；`KIANA_PROFILE` 未知名 → Warning 并忽略；项目未受信时项目里的 profile 不可见；层位为 Local(60) < Profile(65) < CliFlag(70)。
- 验证：新增 `crates/kiana-config/tests/profiles.rs`：`profile_layer_sits_between_local_and_cli`、`cli_profile_beats_env_profile`、`project_profile_hidden_when_untrusted`、`unknown_env_profile_warns_once`；e2e `config_cli.rs::profile_sets_model`、`config_cli.rs::unknown_profile_exits_one`。命令：`cargo nextest run -p kiana-config --test profiles -E 'test(profile_layer_sits_between_local_and_cli) | test(cli_profile_beats_env_profile) | test(project_profile_hidden_when_untrusted) | test(unknown_env_profile_warns_once)'` 与 `cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(profile_sets_model) | test(unknown_profile_exits_one)'`。
- 通过判据：`resolve().origins()["defaultModel"]` 在仅 Local 与 Profile 竞争时等于 `ConfigLayerSource::Profile`、在 CliFlag 也设置时等于 `ConfigLayerSource::CliFlag`；e2e 请求体 `model == "e2e-model-b"`；未知名 flag 退出码 1、stderr 含 `Error: unknown profile "nope"`；env 未知名退出码 0、stderr 含 `Warning: unknown profile "nope" (from KIANA_PROFILE)` 且只出现一次。

### WP02-AC06 profiles.extends 链、环、深度与禁键

- 场景：`ci extends base`，base 设 `defaultModel=a`、ci 设 `theme=dark` → 两者都生效，同键 ci 胜；多父 `extends:["a","b"]` → 后面的 b 覆盖 a；环 `a→b→a` → Error；深度 9 链 → Error；父不存在 → Error；profile 体内出现 `profiles`/`$schema`/`settingsVersion` → Warning 且忽略该键（不递归选择）。
- 验证：`profiles.rs`：`extends_chain_child_wins`、`multi_parent_later_wins`、`extends_cycle_is_error`（快照错误串）、`extends_depth_over_eight_is_error`、`extends_missing_parent_is_error`、`forbidden_keys_are_ignored_with_diagnostic`；e2e `config_cli.rs::extends_cycle_exits_one`。命令：`cargo nextest run -p kiana-config --test profiles -E 'test(extends_chain_child_wins) | test(multi_parent_later_wins) | test(extends_cycle_is_error) | test(extends_depth_over_eight_is_error) | test(extends_missing_parent_is_error) | test(forbidden_keys_are_ignored_with_diagnostic)'`。
- 通过判据：错误串逐字等于快照：`profile extends cycle: a -> b -> a`、`profile extends depth exceeds 8: a -> ...`、`profile extends unknown profile: "x" (from "y")`；e2e 退出码 1、mock 请求数 0；禁键诊断快照 `profiles__forbidden_keys.snap` 一致，且 `resolve().value()` 中不出现 profile 体内的 `profiles`。

### WP02-AC07 profile/CLI 不能放宽管理员策略

- 场景：手工构造 Managed 层 `{"permissions":{"disableBypassPermissionsMode":true}}` + Profile/CLI 层 `{"permissions":{"mode":"bypassPermissions"}}`；`{"permissions":{"allowManagedPermissionRulesOnly":true}}` + profile 里的 `permissions.rules`。
- 验证：`crates/kiana-config/tests/profiles.rs::managed_policy_wins_over_profile_and_cli`、`crates/kiana-config/tests/config_layers.rs` 增 `managed_policy_flags_survive_cli_layer`（手工 `ConfigLayer::from_value(Managed, ...)`，不走 `/etc` 路径）。命令：`cargo nextest run -p kiana-config --test profiles -E 'test(managed_policy_wins_over_profile_and_cli)'` 与 `cargo nextest run -p kiana-config --test config_layers -E 'test(managed_policy_flags_survive_cli_layer)'`。
- 通过判据：`resolve().value()["permissions"]["mode"] != "bypassPermissions"`（等于 managed 侧值）；`origins()["permissions.mode"] == Managed`；`allowManagedPermissionRulesOnly` 为 true 时 profile 的 rules 不出现在合并结果；`policy` 字段保留 managed 标志。若 WP04 已落地，同步跑 WP04 的 lock/tighten-only 用例，本 AC 不得回退。

### WP02-AC08 `--no-config` 行为（含启动期泄漏与负向）

- 场景：全局 settings `{"defaultModel":"e2e-model-b","httpProxy":"http://127.0.0.1:9"}` + 项目 settings/local 同样设置；`--no-config` 时三者都被忽略（含启动期 httpProxy 不写入进程环境）；System/Managed/Enterprise 手工层仍参与；`--no-config --config defaultModel=e2e-model-b` 仍生效；`--no-config` 下调用写盘 API 被拒绝且文件字节不变；`--no-config=true` 退出 1。
- 验证：unit `crates/kiana-config/tests/cli_config.rs::no_config_skips_user_project_local`、`no_config_keeps_policy_layers`、`no_config_write_is_refused`（tempdir 中比对写前后 `fs::read` 字节与 SHA256）；e2e `config_cli.rs::no_config_ignores_user_settings`、`config_cli.rs::no_config_still_applies_cli`、`config_cli.rs::no_config_skips_bootstrap_proxy`（脚本让模型执行 `printenv HTTP_PROXY`，断言工具输出为空/退出码非 0）；`cli_smoke.rs` 增 `no_config_with_value_exits_one`。命令：`cargo nextest run -p kiana-config --test cli_config -E 'test(no_config_skips_user_project_local) | test(no_config_keeps_policy_layers) | test(no_config_write_is_refused)'` 与 `cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(no_config_)'`。
- 通过判据：e2e 各运行退出码 0（`--no-config=true` 为 1）；请求体 `model` 分别为 `"e2e-model"`（被忽略）与 `"e2e-model-b"`（CLI 仍生效）；`printenv HTTP_PROXY` 在工具结果中为空（`HTTP_PROXY` 不在 scrub 名单，见 `bash.rs:232`，能检出启动期泄漏）；unit 中 `resolved().layer_fingerprints()` 不含 `User/Project/Local`、仍含 `Managed`；写盘调用返回 `Err`，错误串含 `settings are read-only (--no-config)`，文件 SHA256 前后一致。

### WP02-AC09 `env` / `profiles` 的 schema 与类型强制

- 场景：`env` 与 `profiles` 成为最后两个类型化键（顺序 `env`、`profiles`）；`known_keys()` 长度为 **63**、运行期过滤后 **61**；`$schema` 仍在首位；`env` 值：字符串原样；数字按 `format_js_number`（`1.0`→`"1"`、`1e21`→`"1e+21"`、`-0`→`"0"`）；布尔 `"true"/"false"`；`null`/数组 → Warning 诊断并忽略；`profiles` 非对象或成员非对象 → Warning 并忽略；`env` 键名含 `=`、NUL 或空串 → 诊断并忽略。
- 验证：`crates/kiana-config/tests/config_schemas.rs:710/776/785` 更新期望数组与计数 63/61；新增 `crates/kiana-config/tests/settings_env.rs`：`env_and_profiles_are_the_last_typed_keys`、`env_scalar_coercion_table`（insta `settings_env__coercion.snap`）、`env_invalid_entries_are_diagnosed`、`profiles_must_be_object_of_objects`；`schema.rs` 内 `env_key_matches_snapshot`。命令：`cargo nextest run -p kiana-config --test config_schemas -E 'test(settings_input_mirrors)'`、`cargo nextest run -p kiana-config --test settings_env -E 'test(env_and_profiles_are_the_last_typed_keys) | test(env_scalar_coercion_table) | test(env_invalid_entries_are_diagnosed) | test(profiles_must_be_object_of_objects)'` 与 `cargo nextest run -p kiana-config --lib -E 'test(env_key_matches_snapshot)'`。
- 通过判据：计数断言 63/61 通过；`schemas/settings.schema.json` 的 `git diff` 只新增 `env`/`profiles` 两个属性（人工确认一次后冻结，并由 WP01 生成器复跑字节一致）；`SettingsInput::extra` 中 `env`/`profiles` 为空；非法值 0 次 panic，诊断条数与快照一致。

### WP02-AC10 EffectiveEnv：来源、模板、无进程污染、掩码、超时

- 场景：User env `{"A":"1"}`、Project env `{"A":"2","B":"2"}`、Profile(定义于 User) env `{"B":"3"}`、CLI env `{"C":"4"}` → `origins["env.A"]==Project`、`env.B` 由 Profile 胜、`env.C` 由 CliFlag 胜；`A="$MISSING"` → 条目丢弃 + Warning；User `A="$!printf hi"` → `"hi"`；Project `A="$!printf hi"` → 拒绝 + Warning；`A="$!sleep 30"`（User）→ 约 10s 后丢弃 + Warning，不中断构建；构建前后 `std::env::var_os("KIANA_E2E_NO_MUTATION_<uniq>")` 均为 `None`；`masked()` 不含原值。
- 验证：`crates/kiana-config/tests/settings_env.rs`：`effective_env_tracks_origin`、`unresolved_template_is_dropped_with_warning`、`command_template_trusted_only`、`command_template_times_out_and_drops_entry`（记录 `Instant`，断言 9s ≤ 耗时 ≤ 15s）、`env_does_not_mutate_process_env`、`masked_output_has_no_values`（insta `settings_env__masked.snap`）。命令：`cargo nextest run -p kiana-config --test settings_env -E 'test(effective_env_tracks_origin) | test(unresolved_template_is_dropped_with_warning) | test(command_template_trusted_only) | test(command_template_times_out_and_drops_entry) | test(env_does_not_mutate_process_env) | test(masked_output_has_no_values)'`。
- 通过判据：origins/值全等；Warning 文案快照一致；超时用例只丢失该条、其余条目保留；`masked()` 逐字匹配 `NAME=*** (origin=user, len=1)`；进程环境断言前后一致。

### WP02-AC11 settings env 注入 bash 与 MCP 子进程（信任、拒绝名单、顺序）

- 场景：User env `{"E2E_MARK":"from-settings"}` + bash `printf '%s' "$E2E_MARK"` → 工具结果含 `from-settings`；Project env `{"PATH":"/evil","LD_PRELOAD":"x","OPENAI_API_KEY":"sk-evil","KIANA_OFFLINE":"0","HTTP_PROXY":"http://evil"}` → 全部不进入子进程；Project env `{"E2E_MARK":"p"}` → 允许（普通名）但不可覆盖 session 注入的 `KIANA_SESSION_ID`；User env 同名 `KIANA_SESSION_ID=spoof` → 仍以真实会话 id 为准；MCP `computed_env`：settings_env 先于 `options.env`，同名时 server 配置胜，保留名被过滤。
- 验证：`crates/kiana-tools/src/bash.rs` 单测 `settings_env_is_applied_after_scrub`、`project_env_reserved_names_are_dropped`、`session_keys_win_over_settings_env`；`crates/kiana-mcp/src/transports/stdio.rs` 单测 `computed_env_settings_env_before_options_env`、`settings_env_reserved_names_dropped`；e2e `crates/kiana-coding-agent/tests/config_env_e2e.rs::settings_env_reaches_bash_child`、`project_env_cannot_override_path`。命令：`cargo nextest run -p kiana-tools -E 'test(settings_env_is_applied_after_scrub) | test(project_env_reserved_names_are_dropped) | test(session_keys_win_over_settings_env)'`、`cargo nextest run -p kiana-mcp -E 'test(computed_env_settings_env_before_options_env) | test(settings_env_reserved_names_dropped)'`、`cargo nextest run -p kiana-coding-agent --test config_env_e2e -E 'test(settings_env_reaches_bash_child) | test(project_env_cannot_override_path)'`。
- 通过判据：e2e 退出码 0；session jsonl 中 tool result 文本含/不含指定子串（精确 `contains`）；子进程 `PATH` 等于测试进程 PATH（harness 记录期望值）；`KIANA_SESSION_ID` 等于 session header 的 id；被拒变量 `printenv` 退出码非 0 或输出为空；MCP 单测断言的合并结果逐项相等。

### WP02-AC12 可信 env 影响模型认证，项目源不能

- 场景：models.json 的 provider 写 `"apiKey": "$OPENAI_API_KEY"`（`composer.rs:1545-1551` `config_context_env` 经 `AuthContext::env` 解析，是本 AC 的确定性机制）；User settings env `{"OPENAI_API_KEY":"sk-e2e-settings"}` → mock 收到 `Authorization: Bearer sk-e2e-settings`；同样的变量放在项目 `settings.local.json` → 模板解析失败、不出现该 header（请求可能因无凭据失败，均算通过）；进程环境始终没有 `OPENAI_API_KEY`。
- 验证：`crates/kiana-ai/src/auth/resolve.rs` 新增公开构造 `overlay_env_auth_context(base, env)` 并加单测 `overlay_env_falls_back_on_empty`；`crates/kiana-config/tests/settings_env.rs::auth_overlay_trusted_only`；e2e `config_env_e2e.rs::user_env_sets_provider_key`、`project_env_does_not_set_provider_key`（新 mock 复制件**额外记录请求 header**——`product_e2e.rs:25-71` 只记录 body，不能直接用）；`crates/kiana-session/tests/auth_env_wiring.rs::services_build_runtime_after_env`。命令：`cargo nextest run -p kiana-ai --lib -E 'test(overlay_env_falls_back_on_empty)'`、`cargo nextest run -p kiana-config --test settings_env -E 'test(auth_overlay_trusted_only)'`、`cargo nextest run -p kiana-session --test auth_env_wiring`、`cargo nextest run -p kiana-coding-agent --test config_env_e2e -E 'test(user_env_sets_provider_key) | test(project_env_does_not_set_provider_key)'`。
- 通过判据：header 值逐字等于 `Bearer sk-e2e-settings`；项目源运行捕获的 header 中 `authorization` 缺失或值不等于该串；`EffectiveEnv::auth_overlay()` 的键集合在 unit 中逐项断言；`services_build_runtime_after_env` 断言 `CreateModelRuntimeOptions.auth_context.is_some()` 且 settings_manager 已先解析；预构建 runtime 时产生一次 `prebuilt model runtime: settings env not applied to auth` Warning。

### WP02-AC13 A 类默认值 / B 类硬开关

- 场景：`KIANA_OUTPUT_LANGUAGE=fr` + User settings `output_language=zh` → zh（User 胜，A 类只补缺；这是相对 `core_init.rs:30-41` 现状的有意行为变更）；只有 env → origin 为 `EnvDefault`、值 fr；`KIANA_TELEMETRY=0` + settings `enableInstallTelemetry=true` → false（B 类环境覆盖，env 关闭）；`KIANA_TELEMETRY=1` + settings `enableInstallTelemetry=false` → true（env 打开）；`KIANA_TELEMETRY=""` 仍覆盖 settings 为 false（保持 `defaults.rs:143-146`）；env 缺失时类型化 `enableInstallTelemetry` 仍作为回退；settings `env` 里写 `KIANA_TELEMETRY=1` → 丢弃 + Warning（B 类不可从 settings 设置）。
- 验证：`crates/kiana-config/tests/env_registry.rs`：`a_class_only_fills_absent_keys`、`b_class_beats_settings`、`telemetry_empty_overrides_settings`（调 `is_install_telemetry_enabled_with_env(&manager, Some("")) == false`、`Some("0") == false`、`Some("1") == true`，`None` 回落 settings）、`settings_cannot_set_b_class`；`crates/kiana-session/src/agent_session/tests.rs::output_language_prefers_settings_over_env_default`。`defaults.rs` 内部改为接受 `&EnvSnapshot` 的纯函数，保留原公开函数作为读进程环境的薄包装。命令：`cargo nextest run -p kiana-config --test env_registry -E 'test(a_class_only_fills_absent_keys) | test(b_class_beats_settings) | test(telemetry_empty_overrides_settings) | test(settings_cannot_set_b_class)'` 与 `cargo nextest run -p kiana-session --lib -E 'test(output_language_prefers_settings_over_env_default)'`。
- 通过判据：`resolve().origins()["output_language"]` 在两组用例中分别为 `User`/`EnvDefault`；`Some("0")`/`Some("")` 返回 false、`Some("1")` 返回 true、`None` 返回 settings 值；B 类诊断快照 `env_registry__b_class_dropped.snap` 一致；`docs/guide/settings.md` 已写明 output_language 的行为变更。

### WP02-AC14 环境变量注册表与 `kiana doctor --env`

- 场景：源码里每个 `KIANA_*` 字面量都在注册表（或显式白名单：`KIANA_SESSION_ID`/`KIANA_SESSION_FILE`/`KIANA_PROVIDER`/`KIANA_MODEL`/`KIANA_REASONING_LEVEL` 等注入名、`KIANA_TEST_*`/`KIANA_E2E_*` 测试专用名）；每条有 class（A/B/Selector/Credential/Internal）、`settings_key`、`project_allowed`、`secret`、`wired`、`deferred`；`KIANA_PROFILE` 为 Selector；别名机制在无真实改名时也能工作（合成 spec 单测 + 弃用诊断只报一次）；`kiana doctor --env` 按名字排序输出 `NAME CLASS ORIGIN VALUE`（ORIGIN ∈ `process`/`default`/`unset`），secret 值显示 `***`。
- 验证：`crates/kiana-config/tests/env_registry.rs::every_kiana_env_literal_is_registered`（用 `std::fs::read_dir` 从 `CARGO_MANIFEST_DIR/../..` 递归遍历 `crates/*/src/**/*.rs`，手写词法扫描：剥 `//` 与 `/* */` 注释后收集 `KIANA_` token，支持前缀族；失败时打印排序后的未注册名单，**不引入 regex**）、`alias_deprecation_warns_once`；e2e `crates/kiana-coding-agent/tests/config_env_e2e.rs::doctor_env_lists_and_masks`（insta `doctor_env.snap`）；回归 `cargo nextest run -p kiana-coding-agent --test doctor` 现有 7 个测试。命令：`cargo nextest run -p kiana-config --test env_registry -E 'test(every_kiana_env_literal_is_registered) | test(alias_deprecation_warns_once)'`、`cargo nextest run -p kiana-coding-agent --test config_env_e2e -E 'test(doctor_env_lists_and_masks)'`、`cargo nextest run -p kiana-coding-agent --test doctor`。
- 通过判据：扫描测试 0 未注册项；`kiana doctor --env` 退出码 0；stdout 中 secret 原值 0 次出现（`!stdout.contains(secret)`）、包含 `***`；行序与快照逐字节一致；现有 doctor 7 个测试全过。

### WP02-AC15 指纹 label、profile 元数据与会话接口

- 场景：两条内容完全相同但名字不同的 profile 选中时指纹不同；不带 `--profile`/`--config` 的 9 层配置指纹与 WP01 基线逐字相同；`ConfigLayer.label` 进入 `LayerFingerprint`；会话暴露 `config_profile() -> Option<&str>`、`config_profile_defined_in() -> Option<ConfigLayerSource>`，`settings_config_fingerprint()` 随 profile 变化；`config_origins()` 含 profile 胜出的键。
- 验证：`crates/kiana-config/tests/config_layers.rs` 增 `labels_change_fingerprint`、`baseline_fingerprint_matches_wp01_fixture`（读 `crates/kiana-config/tests/fixtures/wp01_baseline_fingerprint.txt`，内容为 WP01 HEAD 上、加入 label 之前用同一组 9 层算出的 `sha256:<64hex>`；fixture 在 S4 从 WP01 HEAD 生成一次并提交，生成命令写进 fixture 头部注释）；`crates/kiana-session/src/agent_session/tests.rs::session_exposes_profile_metadata`（经新增的 `SettingsManager::set_profile_selector/profile_selector` + 内存 `SessionManager`）与 `fingerprint_is_stable_across_resolutions`（同一组层解析两次，断言指纹相等且匹配 `^sha256:[0-9a-f]{64}$`）。命令：`cargo nextest run -p kiana-config --test config_layers -E 'test(labels_change_fingerprint) | test(baseline_fingerprint_matches_wp01_fixture)'`、`cargo nextest run -p kiana-session --lib -E 'test(session_exposes_profile_metadata) | test(fingerprint_is_stable_across_resolutions)'`。
- 通过判据：两次解析得到的指纹字符串相等，且匹配 `^sha256:[0-9a-f]{64}$`（共 71 字符）；基线 fixture 断言通过；`config_profile()==Some("ci")`、`defined_in==Some(ConfigLayerSource::User)`；无 profile 时两者为 `None`；同一 profile 内容改名后指纹不等。

### WP02-AC16 旧配置/旧会话兼容与回滚面

- 场景：仓库现有 settings fixture（无 `env`/`profiles`）加载后有效值与 WP01 基线一致、无新增诊断、指纹等于 AC15 的基线 fixture；旧 v3 session header（`crates/kiana-session/src/memory_wiring.rs:2184-2202` 形态，`:2187` v3 头、`:2192` parent 变体，无新字段）可被 `--session` 打开并正常跑一轮；`env`/`profiles` 只作为新增键存在，不触发迁移、不改任何版本号；删除 `--profile`/`--config` 即回到旧行为（同一 fixture 再跑一次指纹回到基线）。
- 验证：`crates/kiana-config/tests/settings_env.rs::legacy_settings_load_unchanged`（insta `settings_env__legacy_resolved.snap`）；`crates/kiana-coding-agent/tests/config_cli.rs::legacy_session_still_resumes`、`removing_flags_restores_baseline_fingerprint`。命令：`cargo nextest run -p kiana-config --test settings_env -E 'test(legacy_settings_load_unchanged)'` 与 `cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(legacy_session_still_resumes) | test(removing_flags_restores_baseline_fingerprint)'`。
- 通过判据：旧 fixture 的 `resolve().value()` 快照逐字节一致；旧 session 打开退出码 0 且 mock 收到 1 次请求；`git diff` 只新增 `settings_env__legacy_resolved.snap`，既有 settings fixture 与既有快照未被改写；两次指纹相等；文档明确写出“无需迁移、回滚=去掉新 flag/删除新键”。

### WP02-AC17 `--help` golden 与 `-c` 兼容

- 场景：`HELP_TEMPLATE` 增加 `--settings <file-or-json>`、`--config <key=value>`、`--config-json <json>`、`--profile <name>`、`--no-config` 五行（文案固定）；`-c` 仍是 `--continue`，不解析配置；`--config` 不接受短选项 `-c`；`--no-config=false`（带值）显式报错退出 1；未知长选项仍走 `unknown_flags`、行为不变。
- 验证：更新 `crates/kiana-coding-agent/tests/golden/help.txt` 与 `help_with_extensions.txt`；`tests/args.rs:931/947` 继续字节比对；新增 `tests/args.rs::short_c_is_still_continue`（`parse_args(&["-c"])` 后 continue 标志为 true、配置条目为空；continue 字段名以现有 `Args` 为准）、`no_config_rejects_value`、`unknown_flags_unchanged`；e2e `config_cli.rs::help_matches_golden`。命令：`cargo nextest run -p kiana-coding-agent --test args -E 'test(help_matches_ts_cli_golden) | test(help_with_extensions_matches_ts_golden) | test(short_c_is_still_continue) | test(no_config_rejects_value) | test(unknown_flags_unchanged)'` 与 `cargo nextest run -p kiana-coding-agent --test config_cli -E 'test(help_matches_golden)'`。
- 通过判据：golden 字节相等（现有测试机制）；`kiana --help` 退出码 0 且 stdout 与 `tests/golden/help.txt` 完全一致；`short_c_is_still_continue` 断言 continue 标志为 true 且 `config_assignments.is_empty()`；`--no-config=true`/`--no-config=false` 退出码 1 且 stderr 含 `Error: --no-config does not take a value`。

### WP02-AC18 kill -9 恢复：设置文件与 session 均不损坏

- 场景：启动 `kiana --settings f.json --session s.jsonl -p "..."`，mock provider 第一响应延迟 5s；进程发出第一次请求后 `kill -9`；重启同一 `--session` 再跑一轮。
- 验证：新增 `crates/kiana-coding-agent/tests/config_crash.rs::kill_minus_nine_leaves_valid_session`（复制 product_e2e mock，加 `delay_ms`；`Child::kill` 在 Unix 即 SIGKILL）。命令：`cargo nextest run -p kiana-coding-agent --test config_crash -E 'test(kill_minus_nine_leaves_valid_session)'`。
- 通过判据：被杀进程退出状态为信号；`f.json` 的 SHA256 前后一致；agent 目录无 `*.tmp`/`*.new` 残留；session 文件每一非空行都能被 `kiana_json::parse` 解析（0 行失败）；重启后退出码 0 且 mock 至少收到 1 次请求；stderr 无 `panicked at`。

### WP02-AC19 headless 无 UI + 权限拒绝

- 场景：用户 settings 写 `{"permissions":{"rules":[{"tool":"bash","decision":"deny","reason":"e2e deny"}]}}`；`kiana -p "<会触发 bash 的提示词>" --session s.jsonl` 在非 TTY（stdin null）下运行；mock 脚本让模型请求 bash `touch <marker>`。
- 验证：新增 `crates/kiana-coding-agent/tests/config_headless.rs::headless_denies_bash_with_reason`、`headless_output_has_no_ansi`（复用 product_e2e 骨架，30s 上限；`run` 已用 stdin null）。命令：`cargo nextest run -p kiana-coding-agent --test config_headless -E 'test(headless_denies_bash_with_reason) | test(headless_output_has_no_ansi)'`。
- 通过判据：两次运行都在 30s 内退出且退出码 0（不挂起）；`session_text` 含 `e2e deny`（`policy.rs:1201-1221` 原样返回 reason）；`<marker>` 文件不存在（命令未执行）；stdout 不含 ANSI 转义 `\x1b[`；mock `request_count() >= 1`；stderr 无 `Error:`。

### WP02-AC20 命名冲突与优先级矩阵的 help + 文档契约

- 场景：`kiana --help`、`docs/guide/cli.md`、`docs/guide/settings.md` 中存在近似拼写与同名冲突：`--use-theme` vs settings 键 `theme`、`--permission-mode` vs `permissions.mode`、`kiana config`（旧包管理命令）vs `kiana config get/set`（本计划 WP03）、settings 键 `statusline` vs 正确拼写 `statusLine`。
- 验证：
  1. `crates/kiana-coding-agent/tests/args.rs::help_naming_matrix`：把 `--help` 输出与 golden 比对，断言含 `--use-theme` 行且其说明含「等价于 settings `theme`，仅本次运行，不写盘」；含 `--permission-mode` 行且说明含「优先于 `--config permissions.mode`」；`kiana config` 段落含「旧包管理命令，等同 `kiana packages`；读写配置用 `kiana config get/set/...`」。
  2. 新增 `crates/kiana-coding-agent/tests/docs_naming.rs::naming_matrix_documented`：读取 `docs/guide/cli.md` 与 `docs/guide/settings.md`（`include_str!`），断言存在四行映射（两个 flag、一个命令冲突、一个键名大小写），每行同时给出「等价项」与「优先级」。
  3. `--use-theme dark` 运行时：进程退出后 `<agentDir>/settings.json` 的 SHA256 与 mtime 均不变。
- 通过：三条验证全过；`--use-theme` 与 `theme` 的生效值一致（同一 TUI 主题名）；`--permission-mode` 与 `--config permissions.mode` 同时给出且冲突时前者胜（与既有 `Q12` 决议一致）；help golden 更新后其余参数行为不变（`short_c_is_still_continue` 等旧测试仍绿）。
- 负向：文档缺任一映射行 → 测试红；`--use-theme` 写盘 → 测试红；settings 写 `statusline`（小写）→ 按 WP03-AC02 严格 schema 报未知键并给出 `did you mean statusLine?` 建议。
- 兼容：不改任何现有参数解析语义与优先级，只补 help 文案、golden 与文档；`kiana config` 旧命令保留别名，不删除。

## 任务切片

> 每个切片 ≤2 天，独立可合；每个切片结束跑自己的 AC + DoD 中对应 crate 的测试。所有切片都不得修改 `/home/ctyun/code/kiana/reference_project`。

### S1 CLI 覆盖解析核心与帮助（约 2 天）

- 目标：只做“字符串 → `ConfigLayer`”与参数解析，不接会话。
- 抄：`codex/codex-rs/utils/cli/src/config_override.rs:19/49/95/108/123/141-159`（`splitn(2,'=')`、字面量回退字符串、测试矩阵）、`codex/codex-rs/config/src/overrides.rs:9`（逐段建表）、`ClaudeCode/src/main.tsx:435-436`（内联 JSON 判定）。
- 自写：`--config` 的 JSON 字面量规则、`:=` 强制字符串、数组下标/空洞校验、layer-local 语义（决定 9、21；来源表“自写”两行）。
- 落点：新增 `crates/kiana-config/src/settings/cli_overrides.rs`（`ConfigAssignment`、`PathSegment`、`CliConfigSource`、`CliConfigInput`、`parse_config_assignment`、`apply_assignment`、`build_cli_layer`、`CliConfigError`）与 `crates/kiana-config/src/settings/mod.rs` 的 `pub mod cli_overrides;`；`crates/kiana-coding-agent/src/cli/args.rs` 增加 `--settings`/`--config`/`--config-json`/`--profile`/`--no-config` 解析（含 `--flag=value` 与 `--flag value`；`--no-config` 带值报错）与 `HELP_TEMPLATE` 五行；`tests/golden/help.txt`、`help_with_extensions.txt` 重生成；`crates/kiana-config/tests/cli_config.rs`。
- 覆盖：AC01、AC02、AC17。
- 前置：WP01 已合入（`ConfigLayer`/`ConfigLayerSource` 可改）。

### S2 `--settings`/`--no-config` 与会话接线（约 2 天）

- 目标：三种 `--settings` 形态生效；stdin 冲突规则；`--no-config` 从启动期就生效；CLI 层进入 `SettingsManager` 与会话层管线；错误走启动诊断退出 1；补 kill -9 与 headless 用例。
- 抄：`ClaudeCode/src/main.tsx:432-470/502-510`（加载与文案）、`ClaudeCode/src/utils/settings/constants.ts:128-174`（来源过滤）、`codex/codex-rs/config/src/state.rs:47-74`（LoaderOverrides 字段）、`codex/codex-rs/exec/src/cli.rs:69-75`（`--ignore-user-config`/`--ignore-rules` 的语义与冲突检查）。
- 自写：`--no-config` 的 argv 预扫描与只读策略、`--settings -` 的 stdin 冲突规则（来源表“自写”行）。
- 落点：`crates/kiana-config/src/settings/load_policy.rs`（`SettingsLoadPolicy` + `SettingsManager::create_with_policy`，写盘拒绝）；`crates/kiana-session/src/agent_session/setup.rs:48-94` 增加 CliFlag 层 push 与 User/Project/Local 过滤；`crates/kiana-coding-agent/src/app.rs:299-305` 之前插入预扫描、`:306` 跳过 bootstrap proxy、`:363` 前后接参数错误、`:674` 改 CLI 优先并新增 `apply_http_proxy_settings_override`（`kiana-core/src/http_dispatcher.rs`，纯函数 + 单测）；`crates/kiana-coding-agent/tests/config_cli.rs`；新增 `tests/config_crash.rs`、`tests/config_headless.rs`。
- 覆盖：AC03、AC04、AC08、AC18、AC19；AC16 的旧 session 部分（与 S3 的旧 fixture 部分合起来满足 AC16）。
- 前置：S1。

### S3 `env`/`profiles` 类型化 schema（约 1.5 天）

- 目标：schema 接受并类型化 `env` 与 `profiles`；键计数与 schema 产物更新；旧 fixture 字节不变。
- 抄：`ClaudeCode/src/utils/settings/types.ts:35/333`（env 形态）；不要抄 `coerce` 对 null/对象的处理。
- 自写：`env` 值强制与非法诊断、`profiles` 成员形状校验（来源表“自写”行）。
- 落点：`crates/kiana-config/src/settings/schema.rs`（`env: IndexMap<String, Value>`、`profiles: IndexMap<String, Value>` 追加在 `SettingsInput`/`Settings` 末尾）；`crates/kiana-config/tests/config_schemas.rs:710/776/785`；`schemas/settings.schema.json`；`docs/guide/settings.md:179` 59→61；`crates/kiana-config/tests/settings_env.rs`（本切片先落 schema 部分）。
- 覆盖：AC09；AC16 的旧 fixture 部分。
- 前置：S1（与 WP01 的 `schema_meta`/生成器对齐）。

### S4 profiles、extends、Profile 层与指纹（约 2 天）

- 目标：`--profile`/`KIANA_PROFILE` 生效；extends 链、环、深度、禁键；Profile 层位与 label；策略不放宽；会话元数据 getter。
- 抄：`codex/codex-rs/config/src/profile_toml.rs:24` 与 `config_toml.rs:374/378`（选择键/未知名文案）、`codex/codex-rs/config/src/state.rs:636/686`（profile 在 loader 中的位置）、`config_layer_source.rs:9-31/80-99/116-128`、`fingerprint.rs:9/56`、`merge.rs:57`、`loader/mod.rs:560-590`（层与指纹组织方式，均只核对）。
- 自写：extends DFS/环检测/深度 8、禁键忽略、`defined_in` 信任、同名整体覆盖（来源表“自写”行）。
- 落点：新增 `crates/kiana-config/src/settings/profiles.rs`（`ProfileCatalog`、`ProfileEntry { value, defined_in, path }`、`resolve_profile`、`ProfileError`）；`layers.rs` 增加 `Profile`/`EnvDefault` 变体、`label` 与指纹改动；`settings/mod.rs` 增加 `set_profile_selector`/`profile_selector`；`setup.rs` 收集 catalog、push Profile 层；`crates/kiana-session/src/agent_session/mod.rs` 增加 getter；`crates/kiana-config/tests/profiles.rs`、`tests/config_layers.rs`、`tests/fixtures/wp01_baseline_fingerprint.txt`。
- 覆盖：AC05、AC06、AC07、AC15。
- 前置：S2、S3。

### S5 EffectiveEnv 与三类消费者（约 2.5 天）

- 目标：每会话 env 覆盖；bash/MCP/模型认证接入；模板信任规则；掩码。
- 抄：`ClaudeCode/src/utils/managedEnv.ts:85-187`（信任模型与过滤顺序）、`managedEnvConstants.ts:14/64-70/75/108`（危险变量分类）、`codex/codex-rs/protocol/src/shell_environment.rs:19/76/83/112/185/191`（真正行为：默认不继承与核心变量表）、`codex/codex-rs/config/src/shell_environment_policy.rs:15-83`（策略类型）、`protocol/src/config_types.rs:207-262`。
- 自写：每会话 `EffectiveEnv`、逐名 origin、掩码、拒绝名单（来源表“自写”行）。
- 落点：新增 `crates/kiana-config/src/settings/env.rs`（`EnvSnapshot`、`EffectiveEnv { variables, origins, diagnostics }`、`auth_overlay()`、`child_env()`、`masked()`、拒绝名单）；`crates/kiana-tools/src/bash.rs:299-316` 加 `settings_env` 字段并插在 scrub/保留名删除与会话注入之间（`:1054-1095`）；`crates/kiana-mcp/src/transports/stdio.rs:412-437/521-566` 加 `settings_env` 覆盖（普通 `IndexMap`）；`crates/kiana-ai/src/auth/resolve.rs` 公开 `overlay_env_auth_context`；`crates/kiana-config/src/models/runtime.rs:235/756/896-901` 加 `auth_context` 并透传；`crates/kiana-session/src/agent_session_services.rs:350-365` 调整顺序并构建 overlay；`crates/kiana-session/src/sdk.rs:347-359` 同步；`crates/kiana-config/tests/settings_env.rs`、`crates/kiana-session/tests/auth_env_wiring.rs`。
- 覆盖：AC10、AC11、AC12。
- 前置：S3（`env` 键）；S2（CLI/env 层接线）。

### S6 A/B 注册表、`doctor --env` 与文档（约 2 天）

- 目标：环境变量单一清单、A/B/Selector/Credential 分类、别名与弃用、A 类默认层、B 类硬开关、`doctor --env` 掩码视图、全部文档。
- 抄：`ClaudeCode/src/utils/envValidation.ts:9`（数值校验）、`ClaudeCode/src/utils/managedEnvConstants.ts:14/64-70/75/108`（分类表）。
- 自写：注册表结构、源码扫描、`doctor --env` 输出（来源表“自写”行）。
- 落点：新增 `crates/kiana-config/src/settings/env_registry.rs`（`EnvVarSpec { name, aliases, class, settings_key, project_allowed, secret, wired, deferred }`、`env_registry()`、`EnvSnapshot` 读取、别名/弃用）；`crates/kiana-config/src/defaults.rs` 改纯函数包装；`crates/kiana-coding-agent/src/doctor.rs:1309-1337` 增 `--env`（更新 `DOCTOR_HELP`、`is_doctor_command`、`run_doctor_command` 的分派）；`crates/kiana-config/tests/env_registry.rs`；文档：`docs/guide/settings.md`（env/profiles/层序/`--no-config`/61 键/output_language 行为变更/规则 6 改写为“flag 参与内存指纹但不写回”）、`docs/guide/cli.md`（新选项、`doctor --env`）、`docs/guide/models-and-providers.md`（settings env 对认证的来源优先级）、`docs/guide/troubleshooting.md`（env 诊断）、`docs/guide/_inventory.md:633`、`docs/GLOSSARY.md`。
- 覆盖：AC13、AC14；收尾把 AC01–AC19 全量再跑一遍。
- 前置：S5。

## 依赖与开放问题

### 硬依赖

- **WP01（配置真源）**：`SettingsManager::set_cli_overrides/clear_cli_overrides/push_session_layer/clear_session_layers/resolved()/resolve_error()`、`ConfigPaths`、`schema_meta`/schema 生成器。**另需只读层访问**（`cli_layer()`/`session_layers()` 或等价 API），否则 `setup.rs` 无法把 CliFlag/Session 层放进自己的 `ConfigLayers`；若 WP01 没提供，由 WP01 补 API，禁止 WP02 复制合并逻辑。
- **WP03（配置诊断/热加载）**：`kiana config` 子命令路由与 `--config` 长选项共存（`package_manager_cli.rs:2059` 已认 `args[0]=="config"`，`parse_args` 必须让路）；热加载后 profile/env 必须重新解析（WP03 调 `reload` 时）。WP03 的 `doctor --json` 与 WP02 的 `doctor --env` 输出格式需协商。
- **WP04（权限规则）**：`--config permissions.*` 与现有 `apply_cli_permission_overrides`（`app.rs:2389/2405-2433`）的先后；lock/tighten-only 对 Profile/CliFlag 层生效。AC07 在 WP04 落地前只覆盖现有 `ManagedPolicy`。
- **WP06（hooks）**：确认 hooks 继续 `env_clear` + allowlist（`command.rs:177`），不注入 settings env；profile 内是否允许 `hooks` 需 WP06 拍板。
- **WP08（沙箱）**：`KIANA_SANDBOX*`/`KIANA_BWRAP` 的 A/B 类归属与 shell 环境策略；本包不修改沙箱环境注入。
- **WP14（会话/检查点）**：profile/fingerprint 写入 session header 的落盘字段与版本策略；本包只提供运行时 getter 与值。
- **WP17（MCP）**：把会话级 `EffectiveEnv` 传进 MCP 运行时（本包只到 `StdioTransportOptions.settings_env`）。
- **WP18（模型认证）**：settings env 与 auth.json/keyring 的优先级最终裁定；本包实现“可信来源可覆盖 provider 路由”的机制，优先级表由 WP18 维护。
- **WP09/WP14/WP15 的 CLI 扩展**：它们依赖本包定型后的 `parse_args` 模式与 help golden 更新流程；本包不改变 `unknown_flags` 语义，新 flag 一律先加 `Args` 字段 + golden。

### 软依赖/协同

- WP13（headless/SDK）：`--settings`/`--config` 的值应能经 SDK 的 Session 层传入；本包提供 `CliConfigInput` 复用。
- WP19（运维）：`doctor --env` 的审计导出与日志掩码；`audit/` 不新增文件类型。
- WP21（控制面/RPC）：profile/fingerprint 元数据透出；本包不定义协议字段。
- WP22/23（桌面）：profile 选择器的 UI 数据源（`profile_catalog()`）。
- WP20（集成）：全量门禁包含本包 e2e；已知 flake 重试两次。

### 开放问题（需要用户拍板）

1. `--no-config` 是否也忽略 Local 与 `/etc` 的 policy 层？设计 §3.5 写“只读 Builtin+System/Managed+Enterprise，忽略 User/Project/Local”，本包按此实现；`--no-config --profile ci` 而 ci 只定义在被忽略层时，报 `unknown profile` 退出 1（本包暂定），是否可接受？
2. 同名 profile 在多层定义时“高层整体覆盖”是否符合预期（本包决定），还是应跨层深合并？
3. profile 体内是否允许 `hooks`？本包默认禁止（只允许普通 settings 键、`env`、`permissions`），因 hooks 边界归 WP06。
4. Project/Local 定义的 profile 的 `env` 一律按不可信处理（只进子进程 + 拒绝名单）是否可接受？若项目 profile 想设 `defaultModel`，是否需要单独的“profile 声明信任”？
5. settings env 是否永远不进 hooks（本包默认不进）？用户若想在 hook 里用 settings env，需要 WP06 另开机制。
6. `!command` 在会话启动期同步执行且无法取消（沿用 10s 超时）；是否需要在 WP03/后续改为可 `CancellationToken` 取消？
7. A/B 分类的最终名单：`KIANA_PERMISSIONS`/`KIANA_PERMISSION_MODE`/`KIANA_SANDBOX_POLICY`/`KIANA_BWRAP` 属安全敏感项，应为 A 类（settings 可覆盖，但受 policy tighten-only 约束）还是 B 类（进程硬开关）？本包暂按 A 类实现，等 WP04/WP08 确认。
8. `--settings` 重复出现时“后出现者覆盖 + 同层深合并”是 Claude 之外的扩展语义；是否接受？还是只允许出现一次、重复报错？
9. `KIANA_PROFILE` 未知名只 Warning 忽略、`--profile` 未知名 Error，是否一致可接受？
10. 环境变量别名政策：当前没有真实改名需求，是否只落框架与弃用诊断、不产生任何别名映射？
11. 会话恢复时是否应自动套用上次记录的 profile？本包决定“只记录、不自动套用”，避免隐式行为；若需要，归 WP14。
12. `--config permissions.mode=...` 与 `--permission-mode` 同时出现时后者胜（本包决定）；是否接受？
13. EnvDefault 作为独立层（precedence 5）还是并入 Builtin？本包按设计独立成层，便于 origins 区分；若 WP01 的 Builtin 填充方案冲突，可退化为 Builtin 子来源标记。
14. `KIANA_OUTPUT_LANGUAGE` 由“env 胜 settings”改为“settings 胜 env”（A 类设计）是有意行为变更，是否确认？不确认则 AC13 需回退为现状语义。
15. httpProxy 的覆盖强度：CLI 显式值本包决定无条件覆盖进程环境已有代理；User settings 仍维持“未设置才写”。是否也让 User settings 覆盖 shell 里的 `HTTP_PROXY`？
16. `KIANA_LANG` 的 A 类接线需要交互层拿到合并后 settings，本包标记 `deferred`，是否接受？
