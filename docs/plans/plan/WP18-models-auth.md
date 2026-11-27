# WP18 模型与认证

## 目标与范围（含明确不做的内容）

**目标**：把“凭证放哪、请求怎么带 TLS、模型过载怎么退、请求怎么调参、默认思考开不开、命令行怎么登录”一次性补齐。

1. **keyring 凭据后端**：新增 `credentials.store = "file" | "keyring" | "auto" | "ephemeral"`（默认 `file`，行为与现状逐字一致）。`keyring` 用系统 CLI 子进程（macOS `security`、Linux `secret-tool`），整张 `auth.json` 对象存一条记录；`auto` = 读 keyring 优先、写 keyring 成功且回读校验通过后删除明文、keyring 不可用时降级到 file 并告警；`ephemeral` = 仅进程内。读路径带 30 s TTL 缓存、stale-while-error 与 generation 失效。
2. **CA / mTLS**：settings 新增 `http: { caFile, clientCert, clientKey }`，兼容 env `NODE_EXTRA_CA_CERTS` / `CLAUDE_CODE_CLIENT_CERT` / `CLAUDE_CODE_CLIENT_KEY`；额外根证书**叠加**系统根（`tls_certs_merge`），客户端证书用 `Identity::from_pem`；settings 来源的坏文件是硬失败，env 来源是告警后忽略。
3. **fallbackModels**：settings `fallbackModels: string[]` 与 CLI `--fallback-model`。同一轮内连续 3 次 529/`overloaded_error` 后切到下一个候选：重置重试预算、丢弃本轮半成品、清洗 thinking 签名块、发一条用户可见 warning；**不**改写会话持久化的模型。
4. **fastMode**：settings `fastMode` / `fastModePerSessionOptIn`；Anthropic 请求体 `speed:"fast"` + beta `fast-mode-2026-02-01`；OpenAI Responses 映射 `service_tier:"priority"`；模型门槛用 compat `supportsFastMode`；运行期状态机 `off|on|cooldown`（429 冷却、400 not-enabled 本会话禁用、529 交给 fallback）；`/fast [on|off]`。
5. **textVerbosity**：settings `textVerbosity` + 模型 compat `supportsVerbosity`/`defaultVerbosity`；解析链 settings → 模型默认 → 不发；只对 `openai-responses` 与 `openai-codex-responses` 生效；不支持的模型告警一次并省略。补上 `openai_responses.rs` 目前缺失的 `text.verbosity`。
6. **alwaysThinking**：settings `alwaysThinkingEnabled`（默认 true）；`false` 时默认思考级别为 `Off`（模型不支持 Off 时 clamp 到最低可用级别；显式 `thinkingBudgets` 视为用户明确意图并优先）；把散落在 6 处的默认解析收敛到一个 helper。
7. **登录流程**：在既有 `kiana auth check|print-api-key|print-bearer-token` 之上新增 `auth status [--json|--text]`、`auth login [provider]`、`auth logout [provider]`；status 输出 `loggedIn/authMethod/apiProvider/credentialStore/apiKeySource/email/orgId/orgName/subscriptionType`，exit 0/1；logout 同时清 keyring、auth.json（若存在）与 auth 缓存；旧三条命令的输出字节与 usage 文本保持不变。

**明确不做**：

- 不做 Anthropic 服务端 `compat.allowedFallbackModels`（`crates/kiana-ai/src/providers/compat_schema.rs:162` 已实现，属服务端拒答回退，与客户端过载换模型无关，不改）。
- 不支持 passphrase 加密的客户端私钥（`reqwest::Identity::from_pem` 无口令参数）：识别 `http.clientKeyPassphrase` 并给出明确错误，不做解密。
- 不引入 Rust keyring crate（`keyring` / `secret-service` / `dbus` / `security-framework`）作为运行期依赖，只用系统 CLI 子进程；Windows `cmdkey` 无法回读，不做（Kiana 目标平台为 Linux/macOS）。
- 不打包 Mozilla CA 根（ClaudeCode `caCerts.ts` 的 bundled roots），只用系统根 + 额外根；不做 `--use-system-ca` / `--use-openssl-ca` 开关。
- 不做 fastMode 的组织状态/超额网络探测（ClaudeCode 的 `/api/claude_code_penguin_mode`）与超额购买引导；fast mode 运行期状态不跨会话持久化。
- 不重写 OAuth 登录本身：`auth login` 复用既有 `AuthInteraction` / `finish_authentication` / device-code 流程，只补“从 CLI 发起 + 落 keyring + 非交互输入”。
- 不改 `auth.json` 的 JSON 形状与 settings 写盘格式；不新增 `settingsVersion` 迁移（新增键全部可选，缺省即现状）。
- 不做 `MAX_THINKING_TOKENS` 环境变量兼容（Kiana 无既有语义，见 Q5）；用 `thinkingBudgets` 的显式预算表达“显式意图优先”。
- 不把 `fallbackModels` 暴露到 RPC / WP21 协议（`auth.status` 只读且不含模型策略）；不做 fallback 的 UI 选择器（`/model` 面板归 WP15）。

### 实现口径（codex 必须遵守）

| # | 决策 | 理由 |
|---|---|---|
| D1 | 新增 settings 键一次加齐，缺省值 = 现状：`credentials: {store: "file"}`、`http: {caFile, clientCert, clientKey}`、`fallbackModels: []`、`fastMode: false`、`fastModePerSessionOptIn: false`、`alwaysThinkingEnabled: true`、`textVerbosity: null`；`SettingsInput` / `Settings` / `impl_settings_merge!` / `deep_merge_settings` / accessor / defaults 六处同步 | `Settings` 是键的真源（`schema.rs:839/:913`、`mod.rs:599/:674`）；漏一处会导致热加载与分层合并丢键 |
| D2 | keyring 后端 = 子进程：macOS `security find-generic-password -a $USER -w -s <svc>`（stdout `trim()` 后按 JSON 解析）、`add-generic-password -U -X <hex>`（优先经 `security -i` stdin，超 4096-64 字节行限制回落 argv）、`delete-generic-password`；Linux `secret-tool lookup/store/clear service kiana application <key>`（secret 走 stdin）；全部 `tokio::process::Command` + 5 s 超时 + `kill_on_drop(true)`，禁止在 async 里用 `std::process::Command`。`security -i` 的行长限制按**整条命令**计（含引号），因此服务名/账号名不得含空格或括号（见 D3） | `CredentialStore` 的 future 必须 `Send`（`kiana-ai/src/auth/types.rs:1106`）；`std::process::Command` 会阻塞 LocalSet 上的唯一线程；`security -i` 是 fgets(4096) 逐行解析，超长会截断并静默不写（`macOsKeychainStorage.ts:9-17`） |
| D3 | keyring 一条记录存**整张** `auth.json` 对象；payload = `kiana_json::js_object::stringify`（单行、无结尾换行），macOS 侧 hex 编码；服务名 `Kiana-credentials`，agent dir 非默认时追加 `-<sha256(canonical agent dir)[..8]>`（例如 `Kiana-credentials-1a2b3c4d`，与 `macOsKeychainHelpers.ts:27-36` 同形；**不加空格/括号**）；账号名 = `$USER`（为空时回退到 `userInfo().username`，再回退常量） | 与 `AuthStorageData` 的整表 read-modify-write 语义一致（`storage.rs:1819`）；字节稳定依赖 kiana-json；多 agent dir 不能互相覆盖；服务名进 `security -i` 的 shell 式命令行，含空格会被切成多个参数 |
| D4 | 写路径复用 `<auth path>.lock` 的**锁原语**：keyring/auto 模式的 `modify`/`delete` 直接调用 `crate::auth::lock::lock_async(Path::new(AuthStorage::path()), &LockOptions::async_default(), token.as_ref())`（`storage.rs:1013-1015` 同款调用；无 `AuthStorage` 实例时 target 用 `default_auth_path()`），**不得**调用 `AuthStorage::with_lock` / `with_lock_async`（`:948` / `:985`）——它们先执行 `ensure_parent_dir()` + `ensure_file_exists()`（`:1006-1009`），会创建空的 `auth.json`，与 AC02「auth.json 不存在」直接冲突 | 混合模式（一个进程 file、一个 keyring）并发写时不丢更新；不新造锁协议；锁目录名由 target 派生（`<target>.lock`），file 模式与 keyring 模式因此共用同一把锁 |
| D5 | 读缓存 `{data, cached_at, generation, read_in_flight}`，TTL 30 s；刷新失败且先前有值 → 返回旧值并 warn；先前无值 → 返回 None 并缓存 None；`update`/`delete` 先 bump generation 并直接更新 cache | 逐条照 `macOsKeychainStorage.ts:28-96`；不把“失败”缓存成 None，避免瞬时故障表面化为“未登录” |
| D6 | **auto 模式写**：加锁 → 读 keyring → 与 auth.json 合并 → 写 keyring → **回读逐字节校验** → 删除 auth.json；任一步失败：保留 auth.json、把 keyring 回滚为迁移前 payload（旧值为空则 clear），返回 `keyring_verify_failed` / `keyring_unavailable`。**auto 模式读**：keyring 有值且 auth.json 不存在 → keyring；两者都不存在 → 空；**两者都存在**（迁移中途崩溃或混合模式并发写的残留）→ 按 provider 合并（file 条目覆盖同 provider 的 keyring 条目），warn 一次 `credentials diverged: merged plaintext and keyring`，并在下一次成功写时把合并结果落 keyring 后删文件。**file 模式的读**只读 auth.json；从 keyring 回切 file 时的导出条件是「auth.json 不存在」（见 AC08b），此导出不属于 auto 的读优先规则 | 防“迁移后两边都读不到”；回读校验无源可抄（codex `DirectKeyringAuthStorage` 在 `login/src/auth/storage.rs:373-410` 只 save 后删文件，不读回）；回读、失败回滚与分歧合并都是自写规则，保证混合模式下不丢任一 provider |
| D7 | CA/mTLS 落在 `build_client`：`ClientBuilder::tls_certs_merge(extra_roots)`（reqwest 0.13.5 的 rustls 后端在有额外根时走 `rustls_platform_verifier::Verifier::new_with_extra_roots`，即叠加平台根；`extra_roots` 由 `Certificate::from_pem_bundle` 解析，一个 PEM 文件可含多张证书）+ `identity(Identity::from_pem(cert_and_key))`（`Identity::from_pem` 只接受 cert+key 拼接的 PEM，无口令参数）；TLS 解析抽成纯函数 `resolve_tls_options(settings, env) -> Result<TlsOptions, TlsConfigError>`，`TlsOptions { extra_roots: Vec<Certificate>, client_identity: Option<Identity>, merges_platform_roots: bool }`：settings 源错误 → `Err`（CLI exit 1），env 源错误 → 收集为 warning。`configure_http_dispatcher` 现签名只有 `timeout_ms` 且**每次无条件重建**（`http_dispatcher.rs:256-278`），本包新增 `configure_http_dispatcher_with_tls(timeout_ms, &TlsOptions)`（保留旧函数转调、传默认 TLS 选项），并在其中以「timeout + TLS 文件内容 hash/len + 文件路径」为指纹：指纹相同则不重建（保持 `Arc` 同一性），不同则构造成功后原子替换槽位 | `tls_certs_merge` 与 ClaudeCode“运行时默认根 + 额外根”一致；纯函数让优先级与错误分级可单测，不必每次真握手；不引入指纹则无法满足“配置变化才重建” |
| D8 | fastMode / textVerbosity 的注入点是 `crates/kiana-session/src/sdk.rs::build_request_options`（`:1173-1246`，每请求调用，读最新 settings 与会话运行期状态），**不是** `Agent::create_loop_config`（每 run 快照且从不设置 `extra`）；载体 `StreamOptions.extra`：`extra["fastMode"]=true`、`extra["textVerbosity"]="low|medium|high"`；适配器在 `AnthropicOptions::from_stream_options` / `OpenAIResponsesOptions::from_stream_options` / `OpenAICodexResponsesOptions` 里解析 | 现有适配器全部从 `extra` 读 camelCase 键（`anthropic_messages.rs:215-233`、`openai_responses.rs:190-206`、`openai_codex_responses.rs:190-217`）；不扩 `AgentConfig` 结构（会牵动 `AgentOptions`/`set_*` 全家） |
| D9 | fallback 在 session 层决策：`post_run.rs` 失败分支先看“过载 + 连续计数 ≥3 + 有候选”，再走 `prepare_retry`；切换 = 改 Agent 当前模型 + 重置 `retry_attempt` + 丢弃本轮 `assistantMessages`/toolResults + `strip_signature_blocks`；**不**调用 `set_model_impl`（它会 `append_model_change` 并持久化）；durable 路径复用同一判定函数 | `set_model_impl` 写会话元数据（`core_model.rs:96-140`），fallback 是临时容错，不能污染用户的模型选择 |
| D10 | 过载判定单一函数 `is_overload_error(message) -> bool`：状态码 529（`provider_status_from_message`）或错误文本含 `overloaded_error` / `overloaded`（大小写不敏感）；503 不计入过载计数，仍按既有 retry 重试 | 与 ClaudeCode `is529Error`（`withRetry.ts:613-620`）一致；503 是普通瞬态，切换模型代价更高（见 Q2） |
| D11 | 所有新增 JSON 输出走 `kiana_json`（`js_object::stringify` 单行 + `\n`）：`auth status --json`、keyring 诊断、`--json` 错误对象；顺手把 `auth_check.rs:347-348` 的 `serde_json::to_string` 换成 kiana-json，**必须与黄金字节逐字相同** | CLAUDE.md 硬约束 #3；`credential_print.rs` / `auth_check.rs` / `tests/golden/` 是既有契约 |
| D12 | 运行期零新增依赖；测试仅新增 `kiana-core` 的 dev-dependency `tokio-rustls = "=0.26.6"`（已在 `Cargo.lock`，无需改锁）；TLS fixture 用**提交到仓库的静态 PEM/DER**（CA、服务器证书+私钥 DER、客户端证书+私钥 PEM、过期 CA、加密私钥），不在测试时生成 | 依赖纪律（CLAUDE.md）；`rcgen` / `rustls-pemfile` 都不在锁里，避免新增依赖与锁变更 |

---

## 现状（证据）

### 1. 凭据只有 file / in-memory 两种后端，没有 keyring

- `AuthStorageBackend::{File, InMemory}`（`crates/kiana-config/src/auth/storage.rs:1168`）、`create_default`（`:1376`）、`in_memory`（`:1392`）；默认路径 `default_auth_path()`（`:688`）= `<agentDir>/auth.json`。
- `AuthStorage` 的 revision 缓存只在有路径时启用（`read_latest_data` `:1553`）；`ReadOnlyAuthStorage`（`:1862`/`:1890`）供 `--no-refresh`；`CredentialStore for AuthStorage` 在 `:1819`，`ReadOnlyAuthStorage` 在 `:1995`。
- 装配点只有两个分支：`crates/kiana-coding-agent/src/app.rs:1237-1241`
  ```rust
  let credentials: Arc<dyn kiana_ai::auth::types::CredentialStore> = if command.no_refresh { Arc::new(ReadOnlyAuthStorage::with_default_path()) } else { Arc::new(AuthStorage::create_default()) };
  ```
  模型运行时注入点是 `crates/kiana-config/src/models/runtime.rs:239`（`credentials: Option<Arc<dyn CredentialStore>>`）与 `:761-762`（有 path 用 `create(path)`，否则 `create_default()`）。
- `CredentialStore` 契约（`crates/kiana-ai/src/auth/types.rs:1106`）：`read` / `list` / `modify` / `delete`，要求 `Send + Sync`；内存实现 `InMemoryCredentialStore`（`crates/kiana-ai/src/auth/credential_store.rs:190`）。
- 全仓库没有钥匙串代码：`rg "secret-tool|security find-generic|keyring" crates/` 只命中 `crates/kiana-config/src/resolve_config_value.rs:43` 的一段文档示例；`Cargo.lock` 里没有 `keyring` / `secret-service` / `dbus`，`security-framework` 只是传递依赖。
- settings 里没有 `credentials` 键（`crates/kiana-config/src/settings/schema.rs` 的 `SettingsInput:839` / `Settings:913` 键表、`validate_settings_schema:1046` 均无）。

### 2. CA / mTLS 完全缺失

- `crates/kiana-core/src/http_dispatcher.rs`：`apply_http_proxy_settings:228-253`、`configure_http_dispatcher:256-278`（签名只有 `timeout_ms: i64`，每次调用**无条件** `build_client` 后替换 `RwLock<Option<Arc<Client>>>` 槽位，没有配置指纹）、`shared_http_client:280`、`build_client:389-415` 只设置 redirect / default_headers / connect_timeout / read_timeout / 代理 / build，**没有** `add_root_certificate` / `tls_certs_merge` / `identity` / `danger_accept_invalid_certs`。
- 全仓库没有 `NODE_EXTRA_CA_CERTS` / `CLAUDE_CODE_CLIENT_CERT` / `CLAUDE_CODE_CLIENT_KEY` / `Identity::from_pem` 的引用（`rg` 为空）。
- settings 只有扁平的 `httpProxy` / `httpIdleTimeoutMs`（`schema.rs:890-891`、`:964-965`），没有 `http` 对象；代理与超时的应用点见 `crates/kiana-coding-agent/src/app.rs:306` / `:685` 与 `http_dispatcher.rs:256-278`。
- reqwest 已 pin `=0.13.5`，features 含 `rustls`（`Cargo.toml:163`）；`rustls` 0.23.46 / `tokio-rustls` 0.26.6 / `rustls-platform-verifier` 0.7.1 已在 `Cargo.lock`。

### 3. 只有服务端 fallback 与同模型重试，没有客户端过载切换

- 服务端 fallback 是 Anthropic 的 `compat.allowedFallbackModels`（`crates/kiana-ai/src/providers/compat_schema.rs:162`，最多 3 个，用于服务端拒答回退），与“客户端遇到过载换模型”无关。
- 重试链路：`RetryDefaults`（`crates/kiana-config/src/settings/defaults.rs:68-80` 定义结构、`:194-202` 是 `SETTINGS_DEFAULTS.retry` 的实际默认值：`enabled=true`、`max_retries=3`、`base_delay_ms=2000`、`provider.max_retry_delay_ms=60000`）；`prepare_retry`（`crates/kiana-session/src/agent_session/compaction.rs:983-1018`）只对**当前模型**重试；`handle_post_agent_run`（`crates/kiana-session/src/agent_session/post_run.rs:13-45`）的失败分支调用 `is_retryable_error` + `prepare_retry`，否则结束。
- 错误分类已能识别 529：`ProviderErrorClass`（`crates/kiana-ai/src/request_policy/classification.rs:37-52`）与 `RETRYABLE_STATUS_CODES`（`:113`，含 408/409/425/429/500/502/503/504/529），测试 `status_529_and_503_are_retryable:727`；但文本兜底的 `RETRYABLE_PATTERNS`（`crates/kiana-ai/src/utils/retry.rs:68-131`）**不含** 529，`is_retryable_assistant_error`（`retry.rs:433`）是最后兜底。
- 会话内能换模型，但会持久化：`set_model_impl`（`crates/kiana-session/src/agent_session/core_model.rs:96-140`）会 `check_auth`（缺凭证报 `"No API key for {provider}/{id}"`）、`append_model_change` 并保存会话。
- CLI 只有 `--model` / `--models`（`crates/kiana-coding-agent/src/cli/args.rs:135`、`:381-383`、`:417-419`），没有 `--fallback-model`。
- durable 侧有一份并行实现：`crates/kiana-durable/src/harness/generation.rs:1447-1503`（`settings.retry.clone()`、`is_retryable_assistant_error` + `retry_delay_ms_js`，import 在 `:103`）。

### 4. fastMode 不存在

- `rg "fast.mode|fast_mode|fastMode" crates/` 为空；`AnthropicOptions`（`crates/kiana-ai/src/api/anthropic_messages.rs:187-209`）与请求体构建 `build_params`（`:3585` 起）没有 `speed` 字段；beta 列表拼接头在 `:1215-1237`，请求体剥离 betas 在 `:1449-1455`。
- 没有 `/fast` 斜杠命令：`BUILTIN_SLASH_COMMANDS` 共 25 项（`crates/kiana-core/src/slash_commands.rs:114`）。
- OpenAI 侧只有 `service_tier` 透传（`crates/kiana-ai/src/api/openai_responses.rs:169`、`:196-206`、`:593-594`）与倍率函数 `get_service_tier_cost_multiplier`（`:759-780`），没有任何“快模式”状态机。

### 5. textVerbosity 只在 codex 适配器，没有设置与模型默认

- `openai_codex_responses.rs`：`text_verbosity` 字段（`:175`）、从 `extra["textVerbosity"]` 读取（`:201-203`）、写回（`:229-233`）、请求体 `text: { verbosity }`（`:1243-1247`，缺省 `"low"` 在 `:1246`）；`openai_responses.rs` 只有 `reasoningEffort` / `reasoningSummary` / `serviceTier` / `toolChoice`（`:190-206`），没有 verbosity 字段；`crates/kiana-ai/src/providers/compat_schema.rs:148` 的 OpenAI Responses compat 里也没有 `supportsVerbosity` / `defaultVerbosity`。
- settings 没有 `textVerbosity` 键。

### 6. alwaysThinking 默认散落 6 处，无设置开关

- 常量 `DEFAULT_THINKING_LEVEL = ThinkingLevel::Medium`（`crates/kiana-config/src/defaults.rs:56`）。
- 默认解析点：`crates/kiana-session/src/sdk.rs:415-485`（恢复/新建会话，`:1025-1027` 的 `default_thinking_level()`）、`core_model.rs:188-206`（切模型）、`crates/kiana-interactive/src/interactive_mode/commands/settings.rs:414-416` 与 `:680-682`、`commands/model.rs:226-228`、`commands/thinking.rs:159-161`、`crates/kiana-config/src/models/resolver.rs:4062/4077/4119/4126/4134`。
- 能力模型已存在：`EXTENDED_THINKING_LEVELS`（`crates/kiana-ai/src/models/thinking.rs:34`）、`get_supported_thinking_levels:60`、`clamp_thinking_level:101`；always-thinking 模型通过 `thinkingLevelMap` 排除 `Off` 表达（测试 `crates/kiana-ai/tests/supports_xhigh.rs:396` `excludes_off_for_always_thinking_kimi_coding_highspeed`）。
- 没有 `alwaysThinkingEnabled` 设置键；`MAX_THINKING_TOKENS` 在仓库中不存在（`rg` 为空）。

### 7. auth CLI 只有三条只读命令

- 命令表：`crates/kiana-coding-agent/src/cli/auth_command.rs` 的 `get_auth_command_usage:106` / `print_auth_command_help:166`（`:21-22` 是“逐字文案属稳定契约”的模块注释）、`AuthCommandKind:30`（check / print-api-key / print-bearer-token）、`AuthCommand:61`。
- 入口：`app.rs:1143` `run_auth_command`、`:1187` `execute_auth_command`；命令在 `:281` 处就分派，**早于** `:466` 的启动 settings 加载，因此新增 status/login/logout 必须自己构造 `SettingsManager`（或复用 WP03 的读取入口）。
- JSON 输出：`crates/kiana-coding-agent/src/cli/auth_check.rs` 的 `AuthCheckJson:318`、`from_result:336`、`to_json:347-348`（`serde_json::to_string`，是既有的硬约束 #3 违例，修正时必须保持字节）。
- 测试基线：`crates/kiana-coding-agent/tests/credential_print.rs`（16.1K，黄金 usage/输出）、`tests/auth_check.rs`（14.5K）、`tests/golden/`。
- 交互式登录已有：`crates/kiana-interactive/src/interactive_mode/commands/auth.rs` 的 `handle_login_command:419`、`finish_authentication:1039`、成功文案 `:1118-1129`（文案硬编码 `Credentials saved to <auth.json 路径>`，keyring 模式下必须改成存储后端名，否则误导用户）；CLI 侧没有 login/logout。

### 8. 每请求选项的既有注入点是 `sdk.rs::build_request_options`

- `Agent::create_loop_config`（`crates/kiana-agent-core/src/agent.rs:1715-1746`）每 run 构造 `SimpleStreamOptions { reasoning, thinking_budgets }` 与 `StreamOptions { identity, session_id, transport, max_retry_delay_ms, callbacks, ..Default::default() }`，**从不设置 `extra`**；`AgentConfig`（`:722`）无通用 extra 字段，`AgentOptions`（`:487-540`）无对应 setter。
- `crates/kiana-session/src/sdk.rs:696-742` 的 per-session stream 函数每次调用 `build_request_options`；后者（`fn build_request_options:1173-1246`，`#[cfg(test)]` 在 `:1248`）从 `settings_manager` 读 timeout / ws timeout / max_retries / max_retry_delay / identity 填进 `ModelsSimpleStreamOptions`（`base` 已存在的 `Some` 值优先，见 `request_timeout_overrides_*` 测试）。
- `StreamOptions.extra: JsonObject`（`crates/kiana-ai/src/types.rs:1692`）文档明确是 provider 专属透传；三个适配器都从 `extra` 读 camelCase 键并原样保留未知键。

### 9. 设置管线（新增键要动的地方）

- `SettingsInput`（`schema.rs:839`）与 `Settings`（`:913`）是两张键表；`validate_settings_schema:1046` 做形状校验；`impl_settings_merge!(Settings {...})`（`mod.rs:599`）与 `deep_merge_settings`（`:674`）负责分层合并；accessor 例：`get_default_thinking_level:1974`、`get_http_idle_timeout_ms:2365`、`get_enabled_models:3314`、`get_retry_enabled:2261`。
- 新增嵌套对象可参照既有的 `TerminalSettings` / `ImageSettings` / `ThinkingBudgetsSettings` 写法。
- `SettingsInput` 保留迁移前形状（`queueMode` / `websockets` / `retry.maxDelayMs` / 对象形式 `skills`）；新增键加到 `Settings` 一侧（需要 `SettingsInput` 也认的，两边都加，但不给 `SettingsInput` 写迁移逻辑）。

### 10. 可复用的测试基线

- 脚本化 provider：`kiana_ai::providers::faux`（`FauxResponseStep` / `faux_assistant_message` / `FauxAssistantMessageOptions`），见 `crates/kiana-session/tests/agent_session_retry.rs:1-60`；重试事件断言见 `agent_session_retry_events.rs`、`agent_session_retry_events_extra.rs`。
- `crates/kiana-config/tests/auth_storage.rs`（67K，锁/字节/取消）、`model_runtime_auth_options.rs`（29.6K）、`model_runtime_credential_sync.rs`（43K）。
- `crates/kiana-coding-agent/tests/auth_check.rs`、`credential_print.rs`、`tests/golden/`、`tests/args.rs`（31.8K）。
- `crates/kiana-ai/tests/` 下已有 `anthropic_auth_token.rs`、`anthropic_oauth.rs`、`api_anthropic_codex_payloads.rs`、`supports_xhigh.rs` 等适配器/能力测试；dev-deps 有 `wiremock`、`flate2`、`chrono`、`tokio(test-util)`；`kiana-core` dev-deps 有 `wiremock` / `tempfile` / `tokio(test-util)`。

---

## 可抄来源（表格）

路径均相对 `/home/ctyun/code/kiana/reference_project/`；“许可”按各项目 LICENSE 文件原文（ClaudeCode 目录内没有任何 LICENSE/COPYING 文件，记“无”；codex 为 Apache-2.0；本仓库文件为 MIT）。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/utils/secureStorage/macOsKeychainStorage.ts:24-231` | 无 | `SECURITY_STDIN_LINE_LIMIT=4096-64`；TTL 缓存读 + stale-while-error；`readAsync` 的 generation/readInFlight 去重；`update` 先 hex 再优先 `security -i` stdin、超限回落 argv；`delete`；`isMacOsKeychainLocked` exit 36 | TS→Rust：`execaSync` → `tokio::process::Command`；macOS 分支保留 hex/stdin 双路；Linux 换 `secret-tool`；`isMacOsKeychainLocked` 只在 macOS 编译并用于错误文案 | `crates/kiana-config/src/auth/keyring/macos_security.rs`（新） |
| `ClaudeCode/src/utils/secureStorage/macOsKeychainHelpers.ts:27-111` | 无 | `CREDENTIALS_SERVICE_SUFFIX`（`-credentials`）；service 名 = 固定前缀 + 非默认 configDir 的 `-<sha256[..8]>`；`getUsername`（`USER` → `userInfo().username` → 常量）；`KEYCHAIN_CACHE_TTL_MS=30_000`；cache/generation/readInFlight 结构；`clearKeychainCache`；prefetch 预热 | 前缀换 `Kiana-credentials`；**保持 `-<hash8>` 形式**（D3，不加空格/括号）；configDir → `get_agent_dir()`（与 `storage.rs:688` 同源）；缓存结构放后端无关的 `cache.rs` | `crates/kiana-config/src/auth/keyring/cache.rs`（新）、`macos_security.rs` |
| `ClaudeCode/src/utils/secureStorage/plainTextStorage.ts:1-84` | 无 | `.credentials.json` 读写；mkdir 容忍 EEXIST；写后 `chmodSync(0o600)`；警告文案 `Warning: Storing credentials in plaintext.`；delete ENOENT→true | **Kiana 现状没有“写后 chmod”**：`write_current`（`storage.rs:920-941`）的 `mode(0o600)` 只在新建文件时生效，已存在的 0644 auth.json 不会被纠正；本包必须补 `set_permissions(0o600)` 并加一条告警（首次落明文一次）。路径用 `default_auth_path()` | `crates/kiana-config/src/auth/storage.rs`（`write_current`）、`auth/keyring/mod.rs`（诊断文案） |
| `ClaudeCode/src/utils/secureStorage/fallbackStorage.ts:1-70` | 无 | 读：primary 有值用 primary，否则 secondary；写：primary 原本为空 → 删 secondary；primary 写失败 → 写 secondary 并删旧 primary（防 refresh token 被旧值遮蔽 #30337）；删：两边都删，任一成功即成功 | 换成 `auto` 模式的 keyring/file 双存储；#30337 的“旧值遮蔽”必须显式处理：本包用“按 provider 合并 + 回读校验 + 回滚”（D6），比源的“整表二选一”更强 | `crates/kiana-config/src/auth/keyring/auto.rs`（新） |
| `ClaudeCode/src/utils/secureStorage/index.ts:9-17` | 无 | 平台选择：darwin = fallback(keychain, plaintext)；linux = plaintext（TODO libsecret） | Kiana：Linux 用 `secret-tool`（有则 keyring，无则按 `credentials.store` 语义降级/报错），比 CC 多一步 | `crates/kiana-config/src/auth/keyring/mod.rs` |
| `codex/codex-rs/login/src/auth/storage.rs:189-420, 525-700` | Apache-2.0 | `AuthStorageBackend` trait（`lock_for_write`、`compare_and_save`）；`KEYRING_SERVICE` / `compute_store_key`；`DirectKeyringAuthStorage`（save: keyring 后删文件，失败 warn；delete 两边）；`AutoAuthStorage`（load: keyring 失败回落文件并 warn；save: keyring 失败写文件）；`EphemeralAuthStorage` 进程内 HashMap | 结构照抄（trait + 三个策略）；`compare_and_save` 用 Kiana 既有目录锁（D4）替代；store key 换成“整表 + agent dir 后缀”（D3）；错误分类映射到 `AuthError` | `crates/kiana-config/src/auth/keyring/{mod,auto,ephemeral}.rs`、`storage.rs:1819` 的包装 |
| `codex/codex-rs/keyring-store/src/lib.rs:71-192` | Apache-2.0 | `KeyringStore` trait（get/set/delete）；`DefaultKeyringStore`；`#[cfg] pub mod tests` 的 `MockKeyringStore` | trait 换成 `KeyringBackend`（async、错误分类、`available()`）；Mock 放 `#[cfg(any(test, feature = "test-support"))]`；集成测试用 PATH 上的假 `security`/`secret-tool` 脚本做 e2e | `crates/kiana-config/src/auth/keyring/backend.rs`（新） |
| `ClaudeCode/src/utils/mtls.ts:10-179` | 无 | `MTLSConfig{cert,key,passphrase}`；env `CLAUDE_CODE_CLIENT_CERT/CLIENT_KEY/CLIENT_KEY_PASSPHRASE` 读**文件内容**；`getMTLSAgent` 合并 CA + keepAlive；`getWebSocketTLSOptions`；`getTLSFetchOptions`；`clearMTLSCache`；`configureGlobalMTLS` | Rust：PEM 内容直接给 `Identity::from_pem`；passphrase 无对应能力 → 明确报错；WebSocket 分支本期不做（Q4）；缓存换成 `build_client` 重建 | `crates/kiana-core/src/http_dispatcher.rs`（`resolve_tls_options` + `build_client`） |
| `ClaudeCode/src/utils/caCerts.ts:28-115` | 无 | 无自定义 CA 时返回 undefined（走运行时默认根）；有则“extra 文件内容 + 可选 bundled roots”；`--use-system-ca` 分支；清缓存 | 只抄“额外根叠加、不是替换”；**不抄** bundled Mozilla 根与 CLI 开关 | `http_dispatcher.rs`（`tls_certs_merge`） |
| `ClaudeCode/src/utils/caCertsConfig.ts:34-88` | 无 | 启动早期从 user/global settings 应用 `NODE_EXTRA_CA_CERTS`，**不含** project（信任安全） | Kiana 已有项目信任门（WP07）；本期只读 user/global 层 + env，project 层的 `http.caFile` 视为不可信并 warning | `http_dispatcher.rs` 的配置来源筛选 |
| `codex/codex-rs/http-client/src/custom_ca.rs:63-320` | Apache-2.0 | Rust 原生：从 env（`CODEX_CA_CERTIFICATE` → `SSL_CERT_FILE`）选 CA 文件；`Certificate::from_pem_bundle` 解析多证书；容忍 `TRUSTED CERTIFICATE` 标签与混入 CRL 的 bundle；读取/解析/注册失败分别给 `BuildCustomCaTransportError` 的精确变体；并发原生根读取去重 | 直接对照实现 `resolve_tls_options` 的 env 分支与错误分级（settings 硬失败 / env warn）；env 名换成 `NODE_EXTRA_CA_CERTS`；**不用**它的 websocket 分支 | `crates/kiana-core/src/http_dispatcher.rs`（`resolve_tls_options`） |
| `codex/codex-rs/http-client/src/client_tls.rs:30-113` | Apache-2.0 | Rust 原生：`HttpClientTlsConfig { root_certificate: Option<TlsMaterial<reqwest::Certificate>>, client_identity: Option<TlsMaterial<reqwest::Identity>> }`；`with_root_certificate_pem` / `with_client_identity_pem`（都是 `reqwest::*::from_pem`）；Debug 只打印“是否配置”避免泄密；显式根替换共享 env 根、PEM identity 要求 HTTPS | 抄结构（`TlsOptions` 的字段与 Debug 脱敏）；本包语义改为“叠加”而非“替换”（`tls_certs_merge`）；不需要它的 Windows 代理 TLS 分支 | `crates/kiana-core/src/http_dispatcher.rs`（`TlsOptions`） |
| `goose/crates/oi-kit-providers/src/api_client.rs:59-139` + `goose/crates/goose/src/config/tls.rs:6-38` | Apache-2.0 | Rust 原生：`TlsConfig { client_identity: Option<TlsCertKeyPair{cert_path,key_path}>, ca_cert_path }`；**证书与私钥是两个文件**时读成字符串拼成一份 PEM 交给 `Identity::from_pem`；`Certificate::from_pem_bundle` 读 CA bundle；只给 cert 不给 key / 反之 → 明确 `bail!` 文案 | 直接把“cert/key 成对校验 + 拼接 PEM”搬到 `resolve_tls_options`，正好对应 `CLAUDE_CODE_CLIENT_CERT` / `CLIENT_KEY` 两个独立文件；错误文案改成 Kiana 的键名（AC11/AC12） | `crates/kiana-core/src/http_dispatcher.rs`（mTLS 解析） |
| `ClaudeCode/src/utils/fastMode.ts:38-180, 183-258, 318-336` | 无 | `isFastModeEnabled` / `isFastModeAvailable` / 不可用原因；模型门槛 `getFastModeModel` / `isFastModeSupportedByModel`（opus-4-6）；运行期 `active|cooldown` + `triggerFastModeCooldown` / `clearFastModeCooldown`；`handleFastModeRejectedByAPI`；`getFastModeState(model,userEnabled) -> 'off'|'cooldown'|'on'` | 去掉 GrowthBook/org-status/overage 分支；模型门槛换 compat `supportsFastMode`；状态机与会话绑定（`FastModeRuntime`），冷却结束由时钟判定；三态逐字保留 | `crates/kiana-ai/src/api/fast_mode.rs`（新）+ `crates/kiana-session` 的运行期句柄 |
| `ClaudeCode/src/utils/settings/types.ts:716-727` | 无 | `fastMode?: boolean`、`fastModePerSessionOptIn?: boolean` | 加到 Kiana `Settings` / `SettingsInput`（D1）；语义：perSessionOptIn=true 时会话初始为 off，需 `/fast on` | `crates/kiana-config/src/settings/schema.rs` |
| `ClaudeCode/src/constants/betas.ts:19` | 无 | `FAST_MODE_BETA_HEADER = 'fast-mode-2026-02-01'` | 常量放 `kiana-ai` 的 beta 模块；只在 fast 生效且 api=anthropic-messages 时加入 | `crates/kiana-ai/src/api/anthropic_messages.rs`（beta 拼接 `:1215-1237`） |
| `ClaudeCode/src/services/api/claude.ts:1643-1655, 1727` | 无 | `speed = 'fast'` 动态值；beta 头锁存（一次启用后本请求不撤回）；body `...(speed !== undefined && { speed })` | Rust：`AnthropicOptions.fast_mode: Option<bool>` → `build_params` 插 `speed:"fast"`；beta 只加不撤 | `crates/kiana-ai/src/api/anthropic_messages.rs` |
| `ClaudeCode/src/services/api/withRetry.ts:54-55, 84-100, 160-167, 280-312, 325-370, 597-620, 799-801` | 无 | `MAX_529_RETRIES=3`；`shouldRetry529` 前台来源；fast 分支（`retryContext.fastMode` 为真时，429 **或** 529）：`retry-after < SHORT_RETRY_THRESHOLD_MS(20s)` → 睡眠后**保持 fast** 重试同一请求，否则 `cooldown = max(retryAfter ?? 30min, MIN_COOLDOWN_MS(10min))` 并把 fast 关掉重试；400 not-enabled → 禁用 + 标准重试；`FallbackTriggeredError(originalModel, fallbackModel)`；连续 529 计数 → fallback 或重复 529 错误；`is529Error` / `isFastModeNotEnabledError` | Rust：`MAX_OVERLOADED_ATTEMPTS=3` 放 session 常量；**源里 fast 模式下的 529 走冷却而不是 fallback**，Kiana 有意偏离（529 交给 fallback，见 Q12，AC25/AC42 按 Kiana 语义写）；429 短 retry-after 分支照抄（AC42）；不抄 overage 拒绝与 React/UI 回调 | `crates/kiana-session/src/agent_session/{fast_mode,fallback_models}.rs`（新） |
| `ClaudeCode/src/query.ts:894-946` | 无 | fallback 切换：`currentModel = fallbackModel`、清 assistantMessages/toolResults、discard executor、更新 mainLoopModel、`stripSignatureBlocks`、warning（`renderModelName` 渲染后的显示名，不是原始 id）`Switched to <fb 显示名> due to high demand for <orig 显示名>`、继续本轮。注意源里 `stripSignatureBlocks` 只在 `USER_TYPE === 'ant'` 构建启用 | Rust：在 `post_run` 失败分支做同样步骤；`mainLoopModel` 对应“本轮 run 的模型”（不持久化）；**Kiana 无条件清洗签名块**（ADR-016 允许偏离，理由：签名与模型绑定，跨模型回放会 400）；warning 用 Kiana 的模型显示名渲染 | `crates/kiana-session/src/agent_session/fallback_models.rs`（新） |
| `ClaudeCode/src/utils/messages.ts:5066-5099` | 无 | `stripSignatureBlocks`：从 assistant 消息里删 `thinking` / `redacted_thinking`（及 `connector_text`）块；理由：签名绑定 API key | Rust：对发给 fallback 模型的副本过滤；不改会话历史 | `crates/kiana-session/src/agent_session/fallback_models.rs` |
| `ClaudeCode/src/utils/thinking.ts:146-162` | 无 | `shouldEnableThinkingByDefault`：`MAX_THINKING_TOKENS>0` 优先；`settings.alwaysThinkingEnabled === false` → false；否则 true | Rust 去掉 env 分支，换成“`thinkingBudgets` 显式预算优先”（Q5）；抽成唯一 helper | `crates/kiana-config/src/settings/mod.rs` 或 `settings/thinking.rs`（新 helper） |
| `ClaudeCode/src/cli/handlers/auth.ts:112-330` | 无 | `authLogin` 的 `--console` / `--claudeai` 冲突文案、forceLoginMethod/OrgUUID、refresh-token 快路径（要求 `CLAUDE_CODE_OAUTH_SCOPES`）；`authStatus` 的 JSON 形状与 `loggedIn ? 0 : 1`；`authLogout` | Rust：参数名换 Kiana 的 `--provider/--api-key-stdin/--console/--claudeai`；刷新快路径沿用 Kiana `OAuthCredential`；JSON 字段按 D11/AC35 定稿（与 WP21 `auth.status` 对齐） | `crates/kiana-coding-agent/src/cli/{auth_command,auth_status}.rs` |
| `ClaudeCode/src/commands/logout/logout.tsx:14-71` | 无 | `performLogout` 顺序：flushTelemetry → removeApiKey → secureStorage.delete() → clearAuthRelatedCaches() → saveGlobalConfig 清 oauthAccount | Rust：去掉 telemetry flush（归 WP19）；顺序保留“先删凭据、再清缓存、最后清 settings 残留”；keyring + file 两边都删 | `crates/kiana-coding-agent/src/cli/auth_command.rs` |
| `codex/codex-rs/protocol/src/config_types.rs:92-104` | Apache-2.0 | `Verbosity { Low, Medium(default), High }`，serde lowercase | 换成 Kiana 的 `TextVerbosity`（同三值、lowercase）；默认值不放枚举 Default，放解析链（D8） | `crates/kiana-config/src/settings/schema.rs` |
| `codex/codex-rs/config/src/config_toml.rs:418` | Apache-2.0 | `model_verbosity: Option<Verbosity>` 设置项 | Kiana 键名 `textVerbosity`（与 `extra` 透传键一致） | `schema.rs` |
| `codex/codex-rs/core/src/client.rs:1338-1343` | Apache-2.0 | `if support_verbosity { state.model_verbosity.or(model_info.default_verbosity) } else { warn if set; None }` | 逐字搬解析链；`warn` 改成每会话一次 | `crates/kiana-ai/src/api/text_verbosity.rs`（新） |
| `codex/codex-rs/codex-api/src/common.rs:342-352` | Apache-2.0 | `TextControls { verbosity, format }` 的 `skip_serializing_if` 与 `OpenAiVerbosity` lowercase | Kiana 的 `openai_responses.rs` 请求体写 `text: { verbosity }`（字段名以 OpenAI Responses 为准）；`openai_codex_responses.rs` 已有平面 `verbosity`，保持 | `crates/kiana-ai/src/api/openai_responses.rs` |
| `crates/kiana-config/src/auth/storage.rs:948-1040`（本仓库，MIT） | MIT | `with_lock` / `with_lock_async` 的跨进程目录锁（proper-lockfile 语义）与中止语义；**但两者都先 `ensure_parent_dir`/`ensure_file_exists`，会创建 auth.json** | 只参考 `lock::lock_async` 的调用方式（`storage.rs:1013-1015`）与预算/取消语义；keyring 后端直接调 `crate::auth::lock::lock_async(Path::new(path), &LockOptions::async_default(), token.as_ref())`，**禁止**走 `AuthStorage::with_lock*`（D4） | `crates/kiana-config/src/auth/keyring/*` |
| `crates/kiana-config/src/auth/storage.rs:1819-2050`（本仓库，MIT） | MIT | `CredentialStore for AuthStorage` / `ReadOnlyAuthStorage` 的 read/list/modify/delete 与错误映射 | 新后端实现同一 trait，装饰 file 部分而不是重写 | `crates/kiana-config/src/auth/keyring/*` |
| `crates/kiana-ai/src/auth/credential_store.rs:190-320`（本仓库，MIT） | MIT | 按 provider 的异步串行门、取消语义 | keyring 后端不必重造；`modify` 复用父存储的门 + 目录锁 | `auto.rs` |
| `crates/kiana-ai/src/api/anthropic_messages.rs:187-260`（本仓库，MIT） | MIT | `AnthropicOptions` 从 `extra` 读 camelCase、`into_stream_options` 只写回 Some 字段 | 照此加 `fast_mode: Option<bool>` ↔ `extra["fastMode"]` | `anthropic_messages.rs` |
| `crates/kiana-ai/src/api/openai_codex_responses.rs:160-240`（本仓库，MIT） | MIT | `text_verbosity` 的解析/写回/缺省 low | 作为 verbosity 解析链的既有基线，默认行为不变 | `openai_codex_responses.rs` |
| `crates/kiana-session/src/agent_session/compaction.rs:983-1018`（本仓库，MIT） | MIT | `prepare_retry`：enabled → 计数 → 超限回退 → 延迟 → `AutoRetryStart` → 可取消睡眠 | fallback 切换后复用同一函数，但先重置计数；事件新增 `FallbackModelSwitched` | `compaction.rs`、`fallback_models.rs` |
| `crates/kiana-core/src/http_dispatcher.rs:256-415`（本仓库，MIT） | MIT | `configure_http_dispatcher` / `shared_http_client` / `build_client` 的既有结构与代理注入位置 | 在 `build_client` 末尾加 TLS；在配置指纹里加 TLS 文件 hash | `http_dispatcher.rs` |

**没有可抄源、必须自写**的部分：`credentials.store` 四模式的用户可见语义与错误码表；keyring 在 Linux（`secret-tool` 缺失 / 无 D-Bus / 会话总线不可达）下的诊断文案；auto 模式在 file/keyring **同时存在**时的按 provider 合并规则（D6）与崩溃恢复；`auth status/logout` 的最终 JSON 字段集与退出码；Kiana 的 fallback 与 `retry_attempt`、durable 生成器的一致性；`/fast` 的三态渲染与 `FastModeRuntime` 的会话绑定；`textVerbosity` 在 `openai-responses` 的 `text.verbosity` 落点（codex 的 `TextControls` 是另一套 API 形状）；`configure_http_dispatcher_with_tls` 的配置指纹与原子替换。

---

## 验收条件

通用约定：所有新增 JSON 输出经 `kiana_json`（`js_object::stringify` 单行 + `\n`；`--pretty` 用 `stringify_pretty(_, 2)`），键名 camelCase；测试命令一律 `cargo nextest run -p <crate> -E 'test(...)'`；快照用 insta（`*.snap` 提交，`*.snap.new` 不入库）。新测试文件：`crates/kiana-config/tests/auth_storage_keyring.rs`、`crates/kiana-config/tests/settings_models_auth.rs`、`crates/kiana-core/tests/http_tls.rs`、`crates/kiana-session/tests/agent_session_fallback_models.rs`、`crates/kiana-ai/tests/fast_mode.rs`、`crates/kiana-ai/tests/text_verbosity.rs`、`crates/kiana-session/tests/agent_session_always_thinking.rs`、`crates/kiana-durable/tests/fallback_models.rs`、`crates/kiana-coding-agent/tests/auth_cli.rs`；辅助放各 crate 的 `tests/common/`、`tests/session_support/`。每个字母组都必含负例（非法输入、未授权、超时、崩溃恢复、旧数据迁移/回滚）与兼容例（旧 settings / 旧 auth.json / 旧 session）；headless（无 TTY / 无 UI）路径在 G 组单列。凡断言行为，必须同时给出可执行测试名与机器可判定的通过条件（字节、计数、退出码、事件序列、`*_code` 值之一），不接受“提示正确”“行为一致”这类描述。

### A. Keyring 凭据后端

**WP18-AC01 默认行为不变（`file`）**
- 场景：Given 一份不含 `credentials` 的旧 `settings.json`（或显式 `{"credentials":{"store":"file"}}`），agent dir 隔离到临时目录，When 通过 `modify` 写入一条 api_key 凭证，Then 走 `AuthStorage` 明文路径，完全不调用 keyring 子进程。第二个用例：临时目录里预置一份权限 0644 的 auth.json，再写一次。
- 验证：`cargo nextest run -p kiana-config -E 'test(default_store_remains_plaintext_file)'`；测试把 PATH 指向含假 `security` / `secret-tool` 脚本的目录（脚本记录调用并 exit 1）。
- 通过：`<agentDir>/auth.json` 存在且字节 = `kiana_json::js_object::stringify_pretty(data, 2)`；两次写后 `metadata().permissions().mode() & 0o777 == 0o600`（预置 0644 的文件被 chmod 纠正，见来源表 plainTextStorage 行）；假后端调用次数 0；`credentials.store` 解析结果为 `file`。

**WP18-AC02 keyring 模式读写 round-trip，绝不落明文**
- 场景：`credentials.store="keyring"`，用 `FakeKeyringBackend`（实现 `KeyringBackend`，内存 map）注入 `AuthStorage::with_keyring_backend(...)`；写两条 provider 凭证后读回。
- 验证：`auth_storage_keyring.rs::keyring_roundtrip_uses_kiana_json_bytes`、`::keyring_never_writes_auth_json`。
- 通过：auth.json 不存在；fake keyring 中 payload 是单行 JSON、无结尾换行、provider 顺序 = 写入顺序、未知字段原样保留；`read(provider)` 与 `list()` 的顺序/内容与 file 模式逐字段相同（同一测试内对比两种模式）。

**WP18-AC03 `auto` 模式迁移：keyring 优先、回读校验后删明文**
- 场景：旧 auth.json 有两条 provider，`credentials.store="auto"`，第一次 `modify` 写第三条。
- 验证：`auth_storage_keyring.rs::auto_mode_migrates_then_deletes_plaintext`、`::auto_mode_keeps_plaintext_when_readback_mismatch`（`FakeKeyringBackend` 在 `set` 时改写 payload 注入故障）。
- 通过：成功路径 keyring payload 含三条（顺序不变）、auth.json 已删除、再次读凭证来自 keyring（后端调用计数 +1）；故障路径返回 `AuthError{code:"keyring_verify_failed"}`、auth.json 完整保留（字节比较）、keyring 恢复为迁移前 payload、明文仍可读。

**WP18-AC04 `auto` 降级：keyring 不可用 → 一次性告警 + 明文**
- 场景：`credentials.store="auto"`，后端 `available()` 为 false（`secret-tool` 缺失 / `security` exit 36 / 超时），已有 auth.json。
- 验证：`auth_storage_keyring.rs::auto_falls_back_to_file_with_warning`、`::auto_fallback_does_not_delete_existing_plaintext`。
- 通过：读/写都成功走文件；只产生一条 warning（`keyring unavailable: <backend>: <reason>`），第二次操作不再重复；auth.json 仍在且 0600；`auth status --json` 的 `credentialStore:"file"` 与 `warnings:["..."]`（warnings 出现时字段存在）。

**WP18-AC05 `keyring` 模式后端不可用是硬错误，不是“未登录”**
- 场景：`credentials.store="keyring"` + 后端不可用（三种：命令缺失、退出码 1、5 s 超时）。
- 验证：`auth_storage_keyring.rs::keyring_mode_errors_when_backend_unavailable`、`::keyring_timeout_is_reported_not_hung`。
- 通过：`read` / `list` 返回 `Err`，`code="keyring_unavailable"`，message 含后端名与平台建议（macOS 解锁钥匙串；Linux 安装 libsecret 或改 `credentials.store=file`）；调用在 ≤5.5 s 内返回；`kiana auth status --json` exit 1、`loggedIn:false`、`error.code="keyring_unavailable"`。

**WP18-AC06 缓存 TTL、stale-while-error 与 generation 失效**
- 场景：(a) 30 s 内连续两次 `read`；(b) 前进时钟 31 s 且后端改为报错（先前有值）；(c) 前进 31 s 且后端返回“无条目”（先前有值）；(d) `modify` 后立即 `read`；(e) `delete` 后立即 `read`。
- 验证：`auth_storage_keyring.rs::keyring_read_uses_ttl_cache`、`::stale_while_error_serves_previous_value`、`::cache_invalidated_on_update_and_delete`；用 `tokio::time::pause/advance`（`test-util` 已是 dev-dep）。
- 通过：(a) 后端调用次数精确为 1；(b) 返回值 = 旧值且日志 `serving stale cache` 一次；(c) 返回 `None`（不保留旧值）；(d)(e) 读到新状态且后端调用次数不增加。

**WP18-AC07 `ephemeral` 模式进程隔离**
- 场景：`credentials.store="ephemeral"`，同进程写读；再起一个子进程 `kiana auth status --json`。
- 验证：`auth_storage_keyring.rs::ephemeral_mode_is_process_local`；`crates/kiana-coding-agent/tests/auth_cli.rs::ephemeral_login_is_not_persisted`。
- 通过：同进程读回成功；不产生 auth.json、不产生 keyring 条目；子进程 `loggedIn:false` 且 `credentialStore:"ephemeral"`。

**WP18-AC08 旧数据迁移保真与模式回滚**
- 场景：(a) 旧 auth.json 含未知 provider、未知字段、`expires` 为字符串、`{}` 与标量条目，在 `auto` 下迁移；(b) 迁移后把 `credentials.store` 改回 `file`，auth.json 不存在；(c) 同 (b) 但 auth.json 已存在（手工恢复过）——只导出不覆盖。
- 验证：`cargo nextest run -p kiana-config -E 'test(migration_preserves_unknown_entries_verbatim) or test(switching_back_to_file_restores_from_keyring)'`。
- 通过：(a) 迁移前后整表 JSON 字节逐字相等（`kiana_json::js_object::stringify` 比较），坏条目不被丢弃、不被“修复”；(b) 下次启动把 keyring payload 原字节写回 auth.json（0600）+ 一条 warn `restored credentials from keyring`，`auth status` 仍 `loggedIn:true`；(c) auth.json 存在时**不覆盖**文件、不删除 keyring 条目，warn 一条 `credentials diverged: kept plaintext file`（与 D6 的 auto 分歧合并不同：这里是显式 file 模式的单向导出）。

**WP18-AC41 auto 迁移中途崩溃的恢复（kill -9 语义）**
- 场景：`credentials.store=auto`，auth.json 存在（含 2 个 provider），keyring 为空。子进程执行迁移：在 keyring 写入成功后、删除 auth.json 之前被强制终止（`std::process::abort()`，等价不可捕获的 kill -9，不留 Drop/finally）。随后父进程（新进程）按 auto 读。
- 验证：`cargo nextest run -p kiana-config -E 'test(crash_mid_auto_migration_recovers_on_next_read) or test(crash_before_keyring_write_keeps_plaintext_usable)'`。
  - 父测试用 `std::env::current_exe()` + `--exact crash_child_mid_auto_migration` 起子进程（子测试由 `KIANA_TEST_CRASH_CHILD=1` 守卫），fake keyring 用测试支持模块的目录型后端（根目录由 `KIANA_TEST_KEYRING_DIR` 传入，父/子共用），不依赖真实 `security`/`secret-tool`。
  - 父进程断言子进程 `ExitStatus::code() == None`（信号终止）。
- 通过：(a) 崩溃后磁盘状态为“auth.json 仍在 + keyring 已有完整 payload”；(b) 新进程 auto 读：两处都存在的 provider 按 D6 规则合并（file 胜），warn 一条 `credentials diverged: merged plaintext and keyring`，`auth status` 仍 `loggedIn:true`，两 provider 均可取到 key；(c) 首次写操作后 auth.json 被删除、keyring 为合并后的完整集合（无丢失、无重复条目）；(d) 若崩溃发生在 keyring 写入**之前**，auth.json 原样可用、读路径不报错、不产生 warn（迁移可重入）；(e) 同一恢复流程重复执行 2 次结果字节一致（幂等）。

### B. CA / mTLS

**WP18-AC09 `http.caFile` 是叠加根，不是替换**
- 场景：提交的自签 CA（`tests/fixtures/tls/ca.pem`）为本地 TLS 服务签名；settings `{"http":{"caFile":".../ca.pem"}}`；请求该服务。负例用另一个 CA 签名的服务。
- 验证：`crates/kiana-core/tests/http_tls.rs::ca_file_adds_trust_anchor`、`::untrusted_ca_server_is_rejected`。
- 通过：受信服务返回 200 且响应体逐字匹配；不同 CA 的服务失败，错误文本含 `certificate`、不重试（请求计数 1）；`resolve_tls_options` 单测断言 `tls.merges_platform_roots == true` 且 `tls.extra_roots.len() == 1`（`TlsOptions` 字段见 D7）。

**WP18-AC10 env `NODE_EXTRA_CA_CERTS` 兼容与错误分级**
- 场景：(a) 只设 env（无 settings）；(b) env + settings 指向不同 CA，两个服务各自被信任；(c) env 指向不存在的文件；(d) settings 指向不存在的文件；(e) settings 指向一个 0000 权限文件（EACCES）；(f) settings 指向目录；(g) CA 文件不含任何证书块（空文件或纯 HTML 错误页）。
- 验证：`cargo nextest run -p kiana-core -E 'test(node_extra_ca_certs_env_is_honored) or test(settings_and_env_ca_files_are_both_loaded) or test(bad_env_ca_warns_and_continues) or test(bad_settings_ca_is_fatal) or test(settings_ca_permission_denied_is_fatal)'`。
- 通过：(a)(b) 两个服务都 200（b 中合并后的根证书**条目**数为 2；断言 `extra_roots.len()`，不是文件数——一个 bundle 可含多张证书）；(c) 一条 warn、请求继续、进程不失败；(d)(e)(f)(g) `resolve_tls_options` 返回 `Err`，`code` 依次为 `tls_ca_read_failed`（d/e）、`tls_ca_read_failed`（f，`EISDIR`）与 `tls_ca_parse_failed`（g），CLI 在首次请求前 exit 1，message 含键名 `http.caFile` 与文件路径；e 的用例需要 `#[cfg(unix)]`（权限位无意义于 Windows）。

**WP18-AC11 mTLS 客户端证书（settings）**
- 场景：服务端要求客户端证书（rustls `WebPkiClientVerifier`）；settings 提供 `http.clientCert` + `http.clientKey`（PEM）；负例：不提供；只给 cert 不给 key；key 与 cert 不配对。
- 验证：`http_tls.rs::mtls_client_certificate_is_presented`、`::mtls_missing_client_cert_fails_handshake`、`::client_cert_requires_key`、`::mismatched_client_key_is_rejected_at_config_time`。
- 通过：提供 → 200；不提供 → 握手失败且只发一次；只给 cert → 配置期 `Err`（message 要求成对提供）、exit 1、不发请求；不配对 → 配置期 `Err`，message 含两个键名。

**WP18-AC12 env 客户端证书兼容与密钥文件安全**
- 场景：(a) 只设 `CLAUDE_CODE_CLIENT_CERT/KEY`；(b) env + settings（settings 优先，env 指向错误文件）；(c) key 文件 0644；(d) key 是 passphrase 加密的 PEM。
- 验证：`http_tls.rs::client_cert_env_compat`、`::settings_override_env`、`::world_readable_key_warns`、`::encrypted_key_is_rejected_with_clear_error`。
- 通过：(a) 200；(b) 200（用 settings 的一对）；(c) 一条 warning `client key is world-readable`，请求仍成功；(d) 配置期 `Err`，message 含 `passphrase-encrypted client keys are not supported` 与 `http.clientKey` / `CLAUDE_CODE_CLIENT_KEY`；`http.clientKeyPassphrase` 被 schema 接受但产生 `unsupported` warning（不静默）。

**WP18-AC13 TLS 选项与代理/超时共存，且配置变化才重建 client**
- 场景：settings 同时含 `httpProxy`、`httpIdleTimeoutMs`、`http.caFile`、`http.clientCert/Key`；随后改 caFile 为另一文件（无热加载时重启）。
- 验证：`cargo nextest run -p kiana-core -E 'test(tls_options_coexist_with_proxy_and_timeouts) or test(same_tls_config_reuses_shared_client) or test(tls_file_change_rebuilds_shared_client)'`；单测直接调 `configure_http_dispatcher_with_tls`（D7）而非 `configure_http_dispatcher`。
- 通过：代理指向本地 mock，代理收到 `CONNECT` 且 TLS 握手成功；同一 `(timeout, tls 指纹)` 连续调用两次，`shared_http_client()` 返回的 `Arc::ptr_eq` 为 true 且 `build_client` 只执行一次（用 `#[cfg(test)]` 计数器）；caFile 内容发生变化（同路径改内容，或换路径）后返回新 `Arc`（ptr_eq false）；新 client 构造失败时槽位保持旧 `Arc`（与 `configure_http_dispatcher` 现有“先构造成功再替换”语义一致，`http_dispatcher.rs:268-276`）。

### C. fallbackModels

**WP18-AC14 设置解析、顺序与未知模型**
- 场景：`{"fallbackModels":["anthropic/claude-haiku-4-5","openai/gpt-5.6-mini","nope/x"]}`；缺省；`[]`；`"oops"`（非数组）；`[1]`（非字符串项）。
- 验证：`crates/kiana-config/tests/settings_models_auth.rs::fallback_models_parse_and_resolve`、`::unknown_fallback_model_is_reported_not_fatal`、`::invalid_fallback_models_shape_warns`。
- 通过：合法项按声明顺序返回 `Vec<Model>`；未知项被跳过并产生一条 warning（含 id）；缺省 / `[]` → 空且无 warning；非数组 / 非字符串项 → schema warning + 该项忽略，启动继续。

**WP18-AC15 连续 3 次 529 切到下一模型**
- 场景：faux provider 给 m1 连续 3 次 `StopReason::Error` + `error_message = "API error (529): {\"type\":\"overloaded_error\"}"`，m2 成功；`fallbackModels=[m2]`，retry `maxRetries=3, baseDelayMs=1`。
- 验证：`cargo nextest run -p kiana-session -E 'test(switches_after_three_consecutive_overloaded_responses)'`。
- 通过：请求序列 = m1,m1,m1,m2；事件流含 `AutoRetryStart`×2 → `FallbackModelSwitched{from,to,reason:"overloaded",attempts:3}`；最终 assistant `StopReason::Stop`；warning 文案 = `Switched to <m2 显示名> due to high demand for <m1 显示名>`（显示名由会话现有 render 函数给出，与 `/model` 面板一致；**不是**原始 provider/id），测试用注入的固定显示名断言整串；m2 的第一个请求无额外延迟（虚拟时钟上 ≤1 ms）。

**WP18-AC16 非过载错误不触发切换，成功会清零计数**
- 场景：(a) 3×503；(b) 3×429；(c) 2×529 后 1 次成功，新回合再 529×3；(d) 无状态码但 body 含 `"type":"overloaded_error"`；(e) 3× 网络超时 / 连接重置（`StopReason::Error` 无状态码、文本含 `timed out`）。
- 验证：`cargo nextest run -p kiana-session -E 'test(non_overload_errors_do_not_switch) or test(overload_counter_resets_on_success) or test(overload_detected_from_body_type_without_status)'`。
- 通过：(a)(b)(e) 全程同一模型，无 `FallbackModelSwitched`，错误按既有 retry 语义结束（超时/连接重置仍可重试，但不计过载）；(c) 切换发生在第 2 回合第 3 次 529 之后（计数不跨成功回合累计）；(d) 第 3 次后切换。

**WP18-AC17 切换前清洗 thinking 签名、丢弃本轮半成品**
- 场景：m1 已返回含 `thinking`、`redacted_thinking`、`connector_text` 的 assistant 消息（以及一条已执行的 tool call）后触发切换。
- 验证：`cargo nextest run -p kiana-session -E 'test(strips_thinking_blocks_before_fallback) or test(drops_partial_turn_state_on_fallback)'`。
- 通过：m2 收到的 messages 中不含上述三类块（对 faux 捕获的请求体断言）；不含本轮 m1 的 tool_call 结果；诊断一条 `dropped thinking blocks=N`；会话历史（session 文件）仍保留 m1 的原始消息（只改发给 m2 的副本）。

**WP18-AC18 无候选 / 候选无凭证 / 候选也过载**
- 场景：(a) 3×529 且 `fallbackModels=[]`；(b) 候选全部未知；(c) 候选已知但该 provider 无凭证；(d) m2 也 3×529，m3 成功；(e) CLI `--fallback-model anthropic/claude-haiku-4-5 --fallback-model openai/gpt-5.6-mini` 覆盖 settings 的 `fallbackModels`；(f) `--fallback-model` 缺值；(g) `--fallback-model ""`。
- 验证：`agent_session_fallback_models.rs::no_fallback_repeats_existing_529_error`、`::fallback_without_credentials_is_skipped_with_warning`、`::fallback_chain_is_ordered_and_deduplicated`；`cargo nextest run -p kiana-coding-agent --test args -E 'test(fallback_model_flag_is_repeatable_and_overrides_settings) or test(fallback_model_flag_requires_value)'`。
- 通过：(a)(b) 与现状一致：重试耗尽后最终 `StopReason::Error`，`error_message` 含 `overloaded` 与状态 529；(c) 跳过 m2、尝试 m3，warning 一条，最终成功（若 m3 可用）；(d) 顺序 m2→m3，m2 的 3 次也计数，切换总数 2；与当前模型相同的候选被跳过、重复项去重；(e) 生效列表 = `[haiku, gpt-5.6-mini]`（声明顺序，不按 provider 排序），完全覆盖 settings 同名键（不是追加）；(f) exit 2 + usage 一行，不启动；(g) 视同未给（warning `empty --fallback-model ignored`），不阻断启动。

**WP18-AC19 切换不污染会话持久化模型**
- 场景：会话初始 model=m1，运行中切到 m2，运行结束后读 session 文件并开始下一回合。
- 验证：`agent_session_fallback_models.rs::fallback_does_not_persist_model_change`。
- 通过：session 元数据 `model` 仍为 m1，`modelChanges` 无新增；下一回合第一个请求发往 m1；`/model` 面板显示 m1；进程重启后仍 m1。

**WP18-AC20 durable/headless 路径一致 + 取消**
- 场景：(a) `kiana-durable` 的 generation 路径同样 3×529；(b) 切换后的等待/请求中被 `CancellationToken` 取消。
- 验证：`crates/kiana-durable/tests/fallback_models.rs::generation_path_switches_on_overload`；`agent_session_fallback_models.rs::cancel_during_fallback_aborts_cleanly`。
- 通过：(a) 请求序列与事件与 session 路径一致（同一 `FallbackModelSwitched` 字段）；(b) 100 ms 内取消，未发出下一候选请求，会话可继续下一回合（无残留 fallback 标记），无 panic、无临时文件。

### D. fastMode

**WP18-AC21 设置、模型门槛与请求体**
- 场景：模型 A compat `{"supportsFastMode":true}`（api=anthropic-messages），模型 B 无该键；`fastMode=true`。
- 验证：`crates/kiana-ai/tests/fast_mode.rs::fast_mode_gate_requires_compat_flag`、`::anthropic_body_carries_speed_and_beta`。
- 通过：A 的请求体含 `"speed":"fast"`、`anthropic-beta` 头含 `fast-mode-2026-02-01`；B 不含 `speed` 与该 beta，`FastModeState::unavailable_reason = model_does_not_support_fast_mode`；`fastMode=false` 时 A 也不含；`fastModePerSessionOptIn=true` 时会话初始 `off`（不发 speed），`/fast on` 后才发。

**WP18-AC22 `/fast` 命令与三态**
- 场景：(a) `/fast on`；(b) `/fast off`；(c) `/fast`；(d) 模型不支持时 `/fast on`；(e) `/fast maybe`。
- 验证：`crates/kiana-interactive/tests/interactive_mode_fast.rs::fast_toggle_sets_runtime_state`、`::fast_without_args_reports_three_state`、`::fast_on_unsupported_model_explains`；`crates/kiana-core` 斜杠命令表测试（现有顺序断言同步更新）。
- 通过：(a)(b) 返回 `Fast mode: on|off (<model>)`，后续请求体随状态变化；(c) 输出 `off|on|cooldown` 三态，cooldown 附剩余秒数（`Fast mode: cooldown (28s remaining)`）；(d) 输出 `Fast mode is not available for <model>` 且状态不变；(e) 输出 usage 一行且状态不变；内建表新增 `fast` 共 26 项。

**WP18-AC23 429 冷却与自动恢复**
- 场景：(a) fast 请求返回 429 + `retry-after: 600`（虚拟时钟）；冷却内再发 2 个请求；前进 601 s 后再发 1 个；(b) 429 无 retry-after（走 `FAST_MODE_FALLBACK_HOLD_MS` 默认 hold）；(c) 429 + `retry-after: 5`（短于 `FAST_MODE_SHORT_RETRY_THRESHOLD_MS`，见 AC42）。
- 验证：`cargo nextest run -p kiana-ai -p kiana-session -E 'test(rate_limit_enters_cooldown_and_falls_back_to_standard) or test(cooldown_expires_and_fast_mode_resumes) or test(missing_retry_after_uses_hold)'`。
- 通过：(a) 429 后的下一请求**不带** speed（标准模式重试同一请求）；状态 `cooldown` 且 `reset_at = now + max(retry_after, FAST_MODE_COOLDOWN_FLOOR_MS)`（源语义：`max(retryAfter ?? 30min, 10min)`，Kiana 的 floor 取 `FAST_MODE_COOLDOWN_FLOOR_MS = 600_000`，见 Q8）；冷却内请求均不带 speed；越过 `reset_at` 后恢复带 speed；无 retry-after 时 `reset_at - now` 等于 `max(FAST_MODE_FALLBACK_HOLD_MS, FAST_MODE_COOLDOWN_FLOOR_MS)`；冷却不写盘（重启后从 settings 恢复）；(c) 不进入 cooldown，由 AC42 覆盖。

**WP18-AC24 400 `Fast mode is not enabled` → 本会话禁用**
- 场景：服务器返回 400，body 含 `Fast mode is not enabled`。
- 验证：`fast_mode.rs::fast_mode_not_enabled_disables_for_session`。
- 通过：立即以标准模式重试同一请求（不切模型、不进冷却）；本会话后续请求都不带 speed；`/fast on` 返回 `Fast mode is not enabled for this account`；警告只发一次；重启后恢复 `fastMode=true` 的初始状态。

**WP18-AC25 529 交给 fallback，不自行冷却；回退到不支持 fast 的模型**
- 场景：fast 请求 3×529，`fallbackModels=[m2]`，m2 的 compat `supportsFastMode=false`。
- 验证：`cargo nextest run -p kiana-session -p kiana-ai -E 'test(overload_uses_fallback_not_cooldown)'`。
- 通过：fast 状态不进 cooldown（`FastModeRuntime.state()` 仍为 `on`，直到切换模型后因不支持而降级）；触发 AC15 的切换；m2 第一个请求不带 speed 且一条 warning `Fast mode disabled: <m2> does not support it`；`/fast` 报 `off (unsupported model)`。**注意这是对源的有意偏离**：源 `withRetry.ts:283-303` 在 fast 模式下对 529 也走“长 retry-after → cooldown”，Kiana 让 529 专走 fallback（Q12），因此不得在实现里同时抄那段冷却分支。

**WP18-AC26 OpenAI Responses 映射为 priority 服务层级**
- 场景：`fastMode=true` + api=openai-responses + compat `supportsFastMode=true`；负例 compat 缺省且模型自带 `serviceTier` 默认。
- 验证：`fast_mode.rs::openai_responses_maps_fast_mode_to_priority_service_tier`。
- 通过：请求体 `service_tier:"priority"`，无 `speed`、无 anthropic beta；compat 缺省时不设置 `service_tier`（保留模型自身 compat 值，若有）；费用倍率仍由既有 `get_service_tier_cost_multiplier` 计算（单测断言 priority=2）。

**WP18-AC42 fast 模式下 429 短 retry-after：保持 fast 并重试同一模型**
- 场景：`fastMode` 生效（AC21），首个请求返回 429 + `retry-after: 5`（< 20 s）；第二个用例 `retry-after: 25`（≥ 20 s）作为反向对照；第三个用例无 `retry-after`。
- 验证：`cargo nextest run -p kiana-session -E 'test(fast_429_short_retry_after_retries_with_fast) or test(fast_429_long_retry_after_enters_cooldown) or test(fast_429_without_retry_after_uses_hold)'`；faux provider 按序返回 429/200；`tokio::time::pause()` + `advance`（复用 `agent_session_retry*.rs` 的时间控制方式）。
- 通过：(a) 重试的第二次请求**仍带** `speed:"fast"` + beta，模型不变，`FastModeRuntime.state()==on`，无 `FallbackModelSwitched` 事件，虚拟时间恰好前进 5 s（不是指数退避）；(b) 25 s 用例进入 cooldown（同 AC23），重试请求不带 speed；(c) 无 retry-after 用例按 `max(FAST_MODE_FALLBACK_HOLD_MS, FAST_MODE_COOLDOWN_FLOOR_MS)` 冷却；(d) 三个用例都不写 settings、不改持久化模型。

### E. textVerbosity

**WP18-AC27 settings 生效（openai-responses）**
- 场景：`{"textVerbosity":"high"}` + api=openai-responses + compat `{"supportsVerbosity":true}`；`low|medium|high` 三值；缺省。
- 验证：`crates/kiana-ai/tests/text_verbosity.rs::settings_verbosity_reaches_openai_responses_body`。
- 通过：请求体 `"text":{"verbosity":"high"}`（三值分别断言）；缺省时不出现 `text.verbosity`；非法值 `"verbose"` → schema warning + 视为缺省。

**WP18-AC28 模型默认值与优先级**
- 场景：compat `{"defaultVerbosity":"medium"}` + settings 未设 / settings 设 `low`；compat `supportsVerbosity=false` 但 settings 设了。
- 验证：`text_verbosity.rs::model_default_used_when_settings_absent`、`::settings_override_model_default`、`::verbosity_on_unsupported_model_warns_and_omits`。
- 通过：未设 → `medium`；设 `low` → `low`；不支持 → 字段缺失 + 一条 warn（每会话最多一次），请求成功。

**WP18-AC29 codex 适配器默认行为不回退**
- 场景：api=openai-codex-responses，settings 未设、compat 无默认；settings 设 `high`。
- 验证：`text_verbosity.rs::codex_adapter_default_stays_low_after_refactor`；`crates/kiana-ai/tests/api_anthropic_codex_payloads.rs` 既有快照零 diff。
- 通过：未设时请求体 verbosity 仍为 `"low"`；设 `high` 时覆盖为 `high`；既有 payload 快照逐字不变。

**WP18-AC30 不支持的 API 绝不发送**
- 场景：api=anthropic-messages 与 api=openai-completions，settings `textVerbosity="high"`。
- 验证：`text_verbosity.rs::verbosity_never_sent_to_anthropic`、`::verbosity_ignored_for_completions_api`。
- 通过：两个请求体都不含任何 verbosity 字段；无错误；debug 日志 `textVerbosity ignored for <api>` 最多一条/会话。

### F. alwaysThinking

**WP18-AC31 缺省仍是 Medium（字节不变）**
- 场景：settings 无 `alwaysThinkingEnabled`；新会话；模型支持 Off…Max。
- 验证：`crates/kiana-session/tests/agent_session_always_thinking.rs::default_thinking_level_is_medium`。
- 通过：初始 `thinkingLevel=Medium`；会话元数据快照与改动前逐字一致（insta 零 diff）。

**WP18-AC32 `alwaysThinkingEnabled=false` 的三条优先级**
- 场景：(a) false + 普通模型（支持 Off）；(b) false + always-thinking 模型（`thinkingLevelMap` 排除 Off）；(c) false + `thinkingBudgets` 给当前模型显式预算 > 0；(d) false + 显式 `--thinking off`。
- 验证：`agent_session_always_thinking.rs::always_thinking_disabled_defaults_to_off`、`::clamp_up_for_models_without_off`、`::explicit_budget_wins_over_always_thinking_false`。
- 通过：(a) `thinkingLevel=Off`，请求体无 thinking 字段；(b) clamp 到 `get_supported_thinking_levels(model)[0]` 并 warn 一次；(c) 保持预算对应级别（不被 false 拉回 Off），debug 日志说明“显式预算优先”；(d) 与现状一致。

**WP18-AC33 所有默认解析点收敛到同一 helper**
- 场景：同一 settings（false）+ 五个入口：新会话、恢复会话（无显式等级）、`/settings` 显示、`/model` 切换、`/thinking` 无参查询。
- 验证：`agent_session_always_thinking.rs::all_default_paths_honor_always_thinking_setting`（参数化五入口）；`crates/kiana-config/tests/settings_models_auth.rs::resolver_default_matches_session_default`。
- 通过：五处都得到 `Off`（或 clamp 值）；resolver 与 session 默认一致；热改 settings 后下一个默认解析点生效，已有会话的显式等级不被改写。

**WP18-AC34 旧会话恢复兼容（不改写文件）**
- 场景：旧版本写出的会话（`thinkingLevel=Medium`，无新字段）+ `alwaysThinkingEnabled=false`。
- 验证：`agent_session_always_thinking.rs::resumes_legacy_session_without_rewriting_thinking_level`；fixture 复用 `crates/kiana-session/tests/` 既有会话 fixture（若无，新增 `fixtures/legacy_session_thinking_medium.jsonl`）。
- 通过：恢复后显示 `Medium`（尊重会话内显式值）；会话文件除正常追加外字节不变；新开会话才是 `Off`；`--continue` 不报错。

### G. 认证 CLI

**WP18-AC35 `auth status --json` 形状与退出码**
- 场景：(a) 已登录 api_key（来自 keyring）；(b) OAuth 已登录且 refresh 有效；(c) 未登录；(d) 可选字段齐全。
- 验证：`crates/kiana-coding-agent/tests/auth_cli.rs::status_json_reports_logged_in_and_method`；insta 快照 `auth_cli__status_logged_in.snap`、`auth_cli__status_logged_out.snap`、`auth_cli__status_full.snap`；`::status_json_exit_codes`。
- 通过：stdout 单行 JSON；字段集合精确为 `{"loggedIn","authMethod","apiProvider","credentialStore","apiKeySource"?,"email"?,"orgId"?,"orgName"?,"subscriptionType"?,"warnings"?,"error"?}`（缺省字段省略，snapshot 固定）；`authMethod ∈ {api_key,oauth,none}`；exit 0（loggedIn）/ 1（未登录）；`credentialStore` 反映生效值（auto 降级时为 `file`）；输出不含 `sk-`/token/长度 ≥24 的 base64url 或 hex 串（正则扫描，与 WP21-AC15 同款）。

**WP18-AC36 `auth status --text` 与人读诊断**
- 场景：同 AC35 四例 + keyring 不可用。
- 验证：`cargo nextest run -p kiana-coding-agent --test auth_cli -E 'test(status_text_human_readable) or test(status_reports_keyring_unavailable)'`。
- 通过：三行固定前缀（`provider: …`、`auth: …`、`store: …`）；不可用时追加 `store: keyring (unavailable: …)`，`loggedIn:false`、exit 1；非 TTY 或 `NO_COLOR` 时无 ANSI 序列。

**WP18-AC37 `auth login`（API key 非交互）落 keyring**
- 场景：`printf 'sk-test\n' | kiana auth login --provider anthropic --api-key-stdin`，`credentials.store=auto`；负例：stdin 为空、key 含前导/尾随空白、未知 provider、已登录再登录、**无 TTY 且未给 `--api-key-stdin`**、`--console` 与 `--claudeai` 同时给出。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(login_api_key_persists_to_keyring_without_plaintext) or test(login_requires_nonempty_key) or test(login_unknown_provider_exits_two) or test(login_again_overwrites_previous_credential) or test(login_without_tty_and_stdin_flag_fails_fast) or test(login_conflicting_methods_exits_two)'`；无 TTY 用例用 `Command::stdin(Stdio::null())` + stdout/stderr 均为 `Stdio::piped()` 起子进程（三端都不是终端即可，不依赖额外 env），外层 `tokio::time::timeout(5s)` 包住。
- 通过：成功 exit 0、stdout 一行 `Logged in to anthropic`；auth.json 不存在、keyring payload 含该 key；新进程 `auth status --json` 为 `loggedIn:true`；空 key → exit 1 + `api key is empty`，不写；空白被 trim 后写入（规则在 snapshot 固定）；未知 provider → exit 2 + 可用 provider 列表；重复登录覆盖旧值且不改变 provider 位置；无 TTY 且无 `--api-key-stdin` → 5 s 内 exit 1，stderr 含 `no tty: pass --api-key-stdin`，**不得**挂起等待输入，也不得回落到交互式 OAuth 流程；成功后的人工文案不得声称 “Credentials saved to <auth.json 路径>”（keyring 模式下该路径不存在）；`--console` + `--claudeai` → exit 2，stderr 一行 `--console and --claudeai are mutually exclusive`，不发起任何请求。

**WP18-AC38 `auth logout [provider]` 与清理**
- 场景：(a) 无参（默认 provider）；(b) `--provider openai`；(c) 未知 provider；(d) keyring 不可用；(e) 未登录时 logout。
- 验证：`cargo nextest run -p kiana-coding-agent --test auth_cli -E 'test(logout_removes_credential_from_keyring) or test(logout_unknown_provider_exits_two) or test(logout_with_keyring_unavailable_fails_loudly) or test(logout_when_logged_out_is_noop)'`。
- 通过：(a)(b) keyring payload 删除对应条目（其余顺序不变），auth.json（若存在）同步删除该条目，auth 缓存清空（同进程下一次 `auth status` 立即 `loggedIn:false`），exit 0；(c) exit 2；(d) exit 1 + `keyring_unavailable`（不假装成功）；(e) exit 0 + `Not logged in`。

**WP18-AC39 旧命令字节契约零回归**
- 场景：`auth check --json`、`auth print-api-key`、`auth print-bearer-token` 的成功与错误分支，以及 `--help` / usage。
- 验证：`cargo nextest run -p kiana-coding-agent --test credential_print --test auth_check` 零失败（既有断言一字不改）；`cargo insta test --check -p kiana-coding-agent --test credential_print --test auth_check` 无待审快照；`tests/golden/` 的快照断言在同上两条命令中执行。
- 通过：逐字黄金输出一致（含 usage 文本 `get_auth_command_usage`（`auth_command.rs:106`）与帮助文本 `print_auth_command_help`（`:166`）；两者只允许**追加**新子命令行，既有行字节不变）；`auth_check.rs` 的 `to_json`（`:348`）改走 kiana-json 后字节不变；stdout 无新增警告行（警告走 stderr）。

**WP18-AC40 升级/回滚与错误码稳定性**
- 场景：(a) 旧 auth.json 用户升级后第一次 `auth status`（未改 settings）；(b) keyring → file 回滚后 `auth status`；(c) 触发 15 个错误码各一次（`keyring_unavailable` / `keyring_locked` / `keyring_timeout` / `keyring_verify_failed` / `keyring_backend_error` / `invalid_api_key` / `unknown_provider` / `empty_api_key` / `auth_json_invalid` / `auth_json_unreadable` / `tls_ca_read_failed` / `tls_ca_parse_failed` / `tls_client_cert_read_failed` / `tls_client_key_read_failed` / `tls_client_key_encrypted`）。
- 验证：`cargo nextest run -p kiana-coding-agent -p kiana-config -p kiana-core -E 'test(status_on_legacy_plaintext_matches_old_auth_check) or test(rollback_to_file_still_logged_in) or test(error_codes_are_stable) or test(tls_error_codes_are_stable)'`；insta 快照 `error_codes.snap`；另跑 `cargo nextest run -p kiana-coding-agent -E 'test(error_codes_documented)'` 校验每个码都出现在 `docs/guide/cli.md` 的错误码表（读文档文件做子串断言）。
- 通过：(a) `loggedIn` / `apiKeySource` 与旧 `auth check --json` 一致；(b) 仍 `loggedIn:true`（AC08 的导出逻辑）；(c) 错误码集合与快照逐字一致（集合大小 = 15，多一个少一个都失败），且全部出现在文档错误码表中。

**WP18-AC43 损坏/不可读 auth.json 的显式失败**
- 场景：(a) auth.json 内容为非法 JSON（`{"anthropic":` 截断）；(b) 顶层是数组 `[]` 或标量 `"x"`（非对象）；(c) 空文件（0 字节）；(d) `chmod 000`（EACCES，`#[cfg(unix)]`）；(e) auth.json 是目录。每组都跑 `auth status --json`、`auth logout`、以及一次普通请求启动。
- 验证：`cargo nextest run -p kiana-coding-agent -p kiana-config -E 'test(status_with_corrupt_auth_json_fails_without_panic) or test(logout_with_corrupt_auth_json_is_explicit) or test(corrupt_auth_json_is_not_autorepaired) or test(auth_json_permission_denied_is_reported)'`。
- 通过：(a)(b)(c) `auth status --json` exit 1，stdout 仍为单行合法 JSON 且 `loggedIn:false`、`error.code="auth_json_invalid"`；(d)(e) 同形状但 `error.code="auth_json_unreadable"`（消息含底层 io 错误文本，不含路径以外的不确定内容）；两者 stderr 各一行 warn，**不得 panic/abort**，也不得尝试解析后半段或“修复”文件；(f) 所有用例结束后 auth.json 字节与 chmod 前逐字一致（不自动重命名、不清空、不备份）；(g) `auth logout` 在 (a)–(e) 下 exit 1 + 同一错误码，删除 keyring 的尝试按 D4 加锁后**不**发生（无副作用）；(h) 普通请求启动在 `credentials.store=file|auto` 下以该错误码终止，`keyring` 模式下 auth.json 损坏不影响启动（只读 keyring）；(i) 退出码映射与 AC35 一致（错误统一 exit 1）。

### DoD（本工作包完成定义）

1. 上述 43 条 AC（AC01–AC43）全部通过（按组跑对应 crate 的 nextest，逐条记录命令与结果；AC41 的崩溃子进程用例在 Linux/macOS 都要跑）。
2. `cargo nextest run -p kiana-config -p kiana-ai -p kiana-core -p kiana-session -p kiana-durable -p kiana-interactive -p kiana-coding-agent` 零失败；新增/修改快照已 `cargo insta review` 后提交。
3. `cargo clippy`（同上 crate 列表）无新增 warning；`cargo fmt --check` 通过（**禁止**用 `cargo fmt` 改文件）。
4. `cargo test --doc -p kiana-config -p kiana-ai` 通过（新模块文档示例）；若本包含注释改动，`python3 scripts/comment_audit.py` 无新增问题。
5. 文档更新：`ARCHITECTURE.md` §4 新增“凭据存储 / TLS / 每请求模型参数透传（extra）/ fallback 与 fast mode”小节；附录 A 登记测试依赖 `tokio-rustls = "=0.26.6"`（若最终确实新增）；`docs/guide/configuration.md` 增加 `credentials`、`http`、`fallbackModels`、`fastMode`、`textVerbosity`、`alwaysThinkingEnabled` 六组键；`docs/guide/security.md`（或等价）写清 keyring/明文 0600/mTLS 密钥要求；`docs/guide/cli.md` 增加 `auth status|login|logout` 与 15 个错误码的表格（与 AC40 的 insta 快照同源，逐字一致）；`docs/COMMON_MISTAKES.md` 补“不要把 fallback 当作用户模型选择持久化”。
6. 兼容性回归：`credential_print.rs`、`auth_check.rs`、`tests/golden/`、`api_anthropic_codex_payloads.rs`、`agent_session_retry*.rs`、`config_schemas.rs`、`settings_migrations.rs` 全部不改断言通过（确需改的，必须在切片说明中记录原因并在 PR 描述列出）。
7. 代码卫生：`rg "DEFAULT_THINKING_LEVEL" crates/` 结果只剩常量定义与唯一 helper 的使用；`rg "serde_json::to_string" crates/kiana-coding-agent/src/cli/` 不再新增（`auth_check.rs` 那一处已迁到 kiana-json）；运行期依赖零新增。
8. 平台验证：Linux 上跑 `file`/`auto`（无 `secret-tool` 环境）与 CA/mTLS e2e；macOS 上手工验证 `security` 后端（存/取/删/锁定的 keychain），并在 `docs/` 记录结果（无 macOS CI 时的替代证据）。

---

## 任务切片

> 每片 ≤2 人日，按序执行；每片结束必须自测对应 AC 并跑所在 crate 的 nextest。行号是当前 HEAD 的位置，改动后以符号名为准。

### S1 keyring 后端抽象、缓存与 keyring 模式（2 d）

- **目标**：`KeyringBackend` trait + macOS/Linux 子进程实现 + TTL/stale 缓存；`KeyringAuthStorage` 在 `keyring` 模式下完整实现 `CredentialStore`。
- **抄**：`ClaudeCode/src/utils/secureStorage/macOsKeychainStorage.ts:24-231`、`macOsKeychainHelpers.ts:27-111`；`codex/codex-rs/login/src/auth/storage.rs:189-420`、`codex-rs/keyring-store/src/lib.rs:71-192`。
- **改**：新增 `crates/kiana-config/src/auth/keyring/{mod,backend,macos_security,linux_secret_tool,cache}.rs`；`auth/mod.rs` 导出；`storage.rs` 加 `AuthStorage::with_keyring_backend` 构造（宿主/测试注入）；错误类型加 5 个 keyring 码。
- **自写**：TTL/stale-while-error 缓存与 readInFlight 去重（源 keychain 无等价物）；hex payload 编解码；`secret-tool` 的 argv 形状（源用 keytar）；服务名/账号派生（`Kiana-credentials-<sha256(agent dir)[..8]>`，见 D3）。
- **AC**：AC02、AC05、AC06。
- **前置**：无。

### S2 `credentials.store` 四模式、auto 迁移与回滚（2 d）

- **目标**：settings `credentials.store` 四值；`auto` 的读优先/写迁移/回读校验/回滚；`ephemeral`；`file↔keyring` 切换的导入导出；装配点按模式构造。
- **抄**：`ClaudeCode/src/utils/secureStorage/fallbackStorage.ts:1-69`、`plainTextStorage.ts:1-84`、`index.ts:9-17`；`codex/codex-rs/login/src/auth/storage.rs:525-700`（Auto/Ephemeral）。
- **改**：`crates/kiana-config/src/settings/schema.rs`（`credentials` 对象）、`mod.rs`（merge/accessor `get_credentials_store`）；新增 `crates/kiana-config/src/auth/keyring/{auto,ephemeral}.rs`；新增 `crates/kiana-coding-agent/src/credential_store_factory.rs`（`build_credential_store(settings, no_refresh) -> Arc<dyn CredentialStore>`），`app.rs:1237-1241` 改调它；`crates/kiana-config/src/models/runtime.rs:759-765` 同步；`crates/kiana-config/tests/support/` 增加目录型 fake keyring 后端（`KIANA_TEST_KEYRING_DIR`）供 AC41 跨进程使用。
- **自写**：`auto` 迁移的崩溃恢复与双写分歧合并（AC41，源 fallbackStorage 只有 try/catch 回退，无合并语义）；`plainTextStorage` 的 `set_permissions(0o600)`（Kiana 的 `write_current` 只在 create 时给 mode）；`credential_store_factory` 装配。
- **AC**：AC01、AC03、AC04、AC07、AC08、AC41。
- **前置**：S1。

### S3 CA / mTLS（2 d）

- **目标**：`http` settings 对象 + env 兼容；`resolve_tls_options` 纯函数；`build_client` 合并根证书与客户端身份；错误分级（settings 硬失败 / env warn）；client 缓存指纹包含 TLS 文件。
- **抄**：`ClaudeCode/src/utils/mtls.ts:10-179`、`caCerts.ts:28-115`、`caCertsConfig.ts:34-88`。
- **改**：`crates/kiana-core/src/http_dispatcher.rs`（`TlsOptions`、`resolve_tls_options`、`build_client:389-415`；把 `configure_http_dispatcher:256-278` 扩为 `configure_http_dispatcher_with_tls(timeout_ms, &TlsOptions)` 并按“timeout + TLS 文件内容哈希/长度 + 路径”做指纹，旧函数以默认 `TlsOptions` 委托）；`crates/kiana-config/src/settings/schema.rs`（`http` 对象 + `clientKeyPassphrase` 兼容键）；`crates/kiana-core/Cargo.toml`（dev-dep `tokio-rustls = "=0.26.6"`）；提交 `crates/kiana-core/tests/fixtures/tls/*`（PEM/DER 静态文件 + `README` 说明生成方式）。
- **自写**：`resolve_tls_options` 的 settings/env 分级与错误码映射（源是 TS 的 mtls.ts 全局单例）；client 指纹与原子槽替换（AC13 的 `Arc::ptr_eq` 语义在当前 `configure_http_dispatcher` 下不存在）。
- **AC**：AC09、AC10、AC11、AC12、AC13。
- **前置**：无（与 S2 并行）。

### S4 fallbackModels 设置与单回合切换（2 d）

- **目标**：`fallbackModels` 键与解析；过载判定函数；连续计数；切换动作（重置预算、清本轮、strip thinking、warning、事件）；持久化模型不被改写。
- **抄**：`ClaudeCode/src/services/api/withRetry.ts:54-55, 160-167, 325-370, 613-620`；`src/query.ts:894-946`；`src/utils/messages.ts:5066-5099`。
- **改**：`crates/kiana-config/src/settings/schema.rs` / `mod.rs`（键 + `get_fallback_models`）；新增 `crates/kiana-session/src/agent_session/fallback_models.rs`（`is_overload_error`、`MAX_OVERLOADED_ATTEMPTS`、`strip_signature_blocks`、`apply_fallback_model`）；`post_run.rs:13-45` 接判定；`agent_events.rs` 新增 `FallbackModelSwitched`；`compaction.rs` 的 `prepare_retry` 暴露预算重置入口；`request.rs:110-117` 复用同一过载判定。
- **自写**：`fallbackModels` 设置键与 `get_fallback_models` 解析；`FallbackModelSwitched` 事件形状（源只产生 `FallbackTriggeredError`）；与 Kiana 既有 `prepare_retry` 预算的对接。
- **AC**：AC14、AC15、AC16、AC17。
- **前置**：无。

### S5 fallback 链、durable 对齐与取消（1.5 d）

- **目标**：多候选顺序/去重/跳过无凭证；无候选时保持旧行为；durable 路径一致；取消干净；`--fallback-model`。
- **抄**：`withRetry.ts` 的 fallback 链与错误文案；`crates/kiana-durable/src/harness/generation.rs:1447-1503`（既有重试相位）。
- **改**：`fallback_models.rs` 的链解析与候选跳过；`crates/kiana-durable/src/harness/generation.rs` 接入同一判定；`crates/kiana-coding-agent/src/cli/args.rs:134-135/381-383/745-796` 新增 `--fallback-model <provider/model>`（可重复，覆盖 settings；帮助文案同步）。
- **自写**：`--fallback-model` CLI 旗标（源无对应参数）；durable 路径接入；取消语义与链解析（源是回调式）。
- **AC**：AC18、AC19、AC20。
- **前置**：S4。

### S6 fastMode（2 d）

- **目标**：settings 两键；compat `supportsFastMode`；Anthropic `speed` + beta；OpenAI `service_tier:"priority"`；运行期三态与 429/400/529 分支；`/fast` 命令。
- **抄**：`ClaudeCode/src/utils/fastMode.ts:38-180, 183-258, 318-336`、`settings/types.ts:716-727`、`constants/betas.ts:19`、`services/api/claude.ts:1643-1655, 1727`、`withRetry.ts:280-312, 597-606`。
- **改**：新增 `crates/kiana-ai/src/api/fast_mode.rs`（`FastModeRuntime`、`FastModeState`、门槛）；`anthropic_messages.rs`（`fast_mode` ↔ `extra["fastMode"]`、`build_params` 插 `speed`、beta 拼接）；`openai_responses.rs`（`service_tier` 映射）；`crates/kiana-config/src/settings/schema.rs`；`crates/kiana-session/src/sdk.rs::build_request_options:1173-1246`（注入状态）；新增 `crates/kiana-session/src/agent_session/fast_mode.rs`（429/400 处理接在错误路径）；`crates/kiana-core/src/slash_commands.rs:114` 与新增 `crates/kiana-interactive/src/interactive_mode/commands/fast.rs`；`AgentSession` 持有 `FastModeRuntime`。
- **自写**：`/fast` 斜杠命令的渲染与注册（源是 React 组件）；429 短 retry-after 分支在 `agent_session` 错误路径的落点（AC42）；529 交给 fallback 的偏离（Q12）。
- **AC**：AC21–AC26、AC42。
- **前置**：S4（AC25 依赖 fallback）。

### S7 textVerbosity（1 d）

- **目标**：settings 键；compat `supportsVerbosity`/`defaultVerbosity`；解析链；`openai_responses` 补 `text.verbosity`；不支持的 API 不发送。
- **抄**：`codex/codex-rs/protocol/src/config_types.rs:92-104`、`config/src/config_toml.rs:418`、`core/src/client.rs:1338-1343`、`codex-api/src/common.rs:342-352`。
- **改**：新增 `crates/kiana-ai/src/api/text_verbosity.rs`（`TextVerbosity`、`resolve_verbosity`）；`openai_responses.rs`（字段 + 请求体）；`openai_codex_responses.rs`（改走同一解析链，默认 low 不变）；`crates/kiana-ai/src/providers/compat_schema.rs:148`（加两个 compat 字段 + 描述）；`crates/kiana-config/src/settings/schema.rs`。
- **自写**：Kiana 侧解析链的优先级（settings → compat `defaultVerbosity` → 省略）与 openai-responses 请求体拼接；不支持的 API 静默不发送。
- **AC**：AC27–AC30。
- **前置**：无（与 S6 并行；两者都动 compat schema 的不同 API 分支，注意 rebase）。

### S8 alwaysThinking（1.5 d）

- **目标**：`alwaysThinkingEnabled` 键；唯一默认解析 helper；六个默认点收敛；旧会话不改写。
- **抄**：`ClaudeCode/src/utils/thinking.ts:146-162`。
- **改**：`crates/kiana-config/src/settings/mod.rs`（键 + `get_always_thinking_enabled` + `effective_default_thinking_level(settings, model)`，或放 `settings/thinking.rs`）；`crates/kiana-session/src/sdk.rs:415-485`、`core_model.rs:188-206`；`crates/kiana-config/src/models/resolver.rs:4062-4134`；`crates/kiana-interactive/src/interactive_mode/commands/{settings.rs:414-416/680-682, model.rs:226-228, thinking.rs:159-161}`；`crates/kiana-session/src/sdk.rs:1024-1028` 的 `default_thinking_level()` 改为委托新 helper。
- **自写**：`effective_default_thinking_level(settings, model)` 的唯一 helper 与六处收敛（源是 `getDefaultThinkingSetting()` + env 覆盖，Kiana 无 env）。
- **AC**：AC31–AC34。
- **前置**：S3（helper 与 settings 改动同文件，减少冲突）。

### S9 auth status / login / logout（2 d）

- **目标**：三条新子命令；JSON/text 输出；keyring 感知；错误码表；旧命令零改动。
- **抄**：`ClaudeCode/src/cli/handlers/auth.ts:112-330`、`src/commands/logout/logout.tsx:14-71`。
- **改**：`crates/kiana-coding-agent/src/cli/auth_command.rs`（`AuthCommandKind` 加 3 项、usage 追加、参数）；新增 `crates/kiana-coding-agent/src/cli/auth_status.rs`（值对象 + 序列化）；`app.rs:1143/1187` 分派；`cli/auth_check.rs:348` 改 `kiana_json`；复用 `crates/kiana-interactive/src/interactive_mode/commands/auth.rs` 的登录核心（抽成可被 CLI 调用的函数，或直接调 `Models::login` + 无 UI 的 `AuthInteraction` 实现）。
- **自写**：`AuthStatus` 的 JSON 形状与 15 个错误码表（AC40/AC43，源无此协议）；无 UI 的 `AuthInteraction` 实现与无 TTY 快速失败；`auth status --text` 文案。
- **AC**：AC35–AC40、AC43。
- **前置**：S2（credentialStore 生效值）、S3（TLS 错误码）；WP02 的命令路由。

---

## 依赖与开放问题

### 对其它 WP 的依赖

| WP | 依赖性质 | 说明 |
|---|---|---|
| WP01 配置真源 | **硬依赖** | 新增 6 组设置键必须落在 SettingsManager 的类型化键表与分层合并里；若 WP01 改写了 `schema.rs` / `mod.rs` 的键表生成方式，本包的 D1 按新机制实现（键集合与默认值不变）。 |
| WP02 CLI / profiles / settings env | **硬依赖（S9）；需裁定优先级** | `auth status|login|logout` 挂在顶层命令路由与 `--settings` 解析之后；`--fallback-model` 与 `--model` / `--models` 共存。WP02 明确把 keyring/auth.json 归本包，并要求本包裁定“settings env 覆盖 vs 存储凭证”的优先级：本包定为**存储凭证优先，settings env 只作 ambient**（缺凭证时才查 env），与 `resolveProviderAuth` 现状一致（`crates/kiana-ai/src/auth/resolve.rs`）。 |
| WP03 配置诊断/热加载 | 软依赖 | `credentials.store`、`http.*` 改动需要重启（本包不监听）；`fastMode` / `textVerbosity` / `alwaysThinkingEnabled` / `fallbackModels` 每请求/每回合读取，WP03 落地后自动热生效。AC23/AC32 中“热改”的部分在 WP03 未落地时降级为重启验证。 |
| WP07 项目信任 | 软依赖（CA 来源） | `http.caFile` 若来自 project 层必须视为不可信（AC10 的 warning 分支）；信任门语义以 WP07 为准。 |
| WP14 会话/检查点 | 软依赖 | `FallbackModelSwitched` 事件与会话元数据（model/modelChanges）的兼容由 WP14 的迁移规则约束；AC19/AC34 的 fixture 复用其会话格式。 |
| WP15 命令与 TUI | **协调** | 内建斜杠命令表与 `command_registry` 归 WP15；`/fast` 由本包实现并注册进 WP15 的表/registry（字段顺序契约与顺序断言同步更新）。`/login` 已有，本包只补 CLI 侧。 |
| WP19 运维/遥测 | 软依赖 | `auth status` / keyring 诊断若进 doctor，作为 `auth` 检查的 detail 扩展，归 WP19 的 `Check` 形状；本包不新增 doctor 检查项。 |
| WP20 集成 | 软依赖 | 真实终端下的 `auth login` / `/fast` / mTLS 端到端由 WP20 的集成脚本覆盖；本包提供可脚本化的 CLI 与 fixture。 |
| WP21 控制面 | **协调** | WP21 的 `auth.status` 是只读协议方法，字段 `{loggedIn, provider?, account?, expiresAt?}`；本包的 `AuthStatus` 值对象是唯一来源，映射层由 WP21 实现（`provider`=`apiProvider`、`account`=`email` 或 `orgName`、`expiresAt`=`expires`）。`auth.login.*` 不在 WP21 v1。 |
| WP22 桌面端 | 软依赖 | 桌面设置页若要展示/编辑 `fastMode` 等键，随 WP22 的设置表单；本包只保证键与 JSON 形状稳定。 |

### 开放问题（需要用户拍板）

1. **keyring 的 Linux 后端取舍**：`secret-tool`（libsecret CLI）依赖用户安装 `libsecret-tools` 且 D-Bus 会话可用；无桌面环境的服务器上经常不存在。默认策略：`auto` 降级 + 明确提示，`keyring` 硬失败。是否需要在 `keyring` 模式下支持“无 D-Bus 时的文件加密（age/gpg）”？本方案不做。
2. **503 是否计入过载切换**：ClaudeCode 只对 529 计数（`MAX_529_RETRIES`）；Kiana 的 `RETRYABLE_STATUS_CODES` 同时含 503/529。默认按 CC 只认 529（与 `overloaded_error` 文本），503 仍走既有重试；若要更激进，改 `is_overload_error` 一处即可（AC16 同步调整）。
3. **多个 CA 来源的合并顺序与开关**：env `NODE_EXTRA_CA_CERTS` 与 settings `http.caFile` 同时存在时默认两者都加载（顺序不影响信任判定）。是否允许 settings 关闭 env（例如 `http.ignoreEnvCa: true`）？默认不提供。
4. **WebSocket / SSE 的 TLS 是否共用**：Kiana 的 `transport=websocket` 走 `tokio-tungstenite`（`rustls-tls-native-roots`），与 reqwest 是两套 TLS 栈。本期只把 CA/mTLS 接到 reqwest（HTTP dispatcher）；WS 是否也要带 `http.caFile` / client cert？默认不做（另开 WP），AC09–AC13 只覆盖 HTTP。
5. **`alwaysThinkingEnabled=false` 与显式预算**：ClaudeCode 用 `MAX_THINKING_TOKENS>0` 覆盖 false；Kiana 无该 env，改用 `thinkingBudgets` 的显式预算。若希望引入 `KIANA_MAX_THINKING_TOKENS` env（跨工具兼容），需要新增 env 解析与文档；默认不引入。
6. **`auth status` 的 JSON 字段是否要与 ClaudeCode 逐字一致**：本方案按 Kiana 语义定稿（含 `credentialStore` / `warnings`），只与 WP21 协议对齐，不追求与 CC 的 `authStatus` 字节一致（ADR-016）。若要兼容脚本迁移，需在文档给出字段映射表。
7. **fallback 是否跨回合保留**：本方案是“本回合内切换、回合结束回到原模型”。若产品希望“一旦降级，后续回合继续用 fallback 直到用户手动切回”，需要持久化 fallback 状态（与 AC19 冲突）；默认按无状态实现。
8. **fastMode 的冷却下限**：源常量在 `withRetry.ts:799-801`（`SHORT_RETRY_THRESHOLD_MS = 20 s`、`MIN_COOLDOWN_MS = 10 min`、`DEFAULT_FAST_MODE_FALLBACK_HOLD_MS = 30 min`），分支在 `withRetry.ts:280-312`（**不是** `fastMode.ts:244-258`，那里是 400 not-enabled 与 overage 拒绝）。本方案取 `FAST_MODE_COOLDOWN_FLOOR_MS = 600_000`、`FAST_MODE_FALLBACK_HOLD_MS = 1_800_000`、`FAST_MODE_SHORT_RETRY_THRESHOLD_MS = 20_000`，与源一致；AC23/AC42 的断言写成“等于实现的常量”并在快照里固定常量值，避免再次漂移。若要改下限，只改这三个常量与快照。
9. **`credentials.store` 是否允许 per-provider 覆盖**：默认全局一个模式。若用户希望“OAuth 进 keyring、API key 进文件”，需要 `credentials.stores: {providerId: mode}`；本方案不做。
10. **测试依赖 `tokio-rustls`**：已在 `Cargo.lock`（0.26.6），只需在 `kiana-core` 的 dev-dependencies 声明。若审查要求“开发依赖也不新增”，则 TLS e2e 改成手工清单（AC09–AC13 降级为 `resolve_tls_options` 单测 + 手工验收）。
11. **keyring 服务名是否可配置**：默认 `Kiana-credentials-<sha256(canonical agent dir) 前 8 位 hex>`（与 `macOsKeychainHelpers.ts:27-36` 的 `Claude Code-credentials-<hash>` 同形），**不含空格/括号**——因为 `security -i` 按行解析、整行（含引号）受 4096 字节限制，含空格的名字会让引号进入 service 名。账号优先 `$USER`（取不到再用 `userInfo().username`，再取不到用常量）。是否需要显式 `credentials.keyringService` 键：默认不做；多账号机器用不同 `KIANA_CONFIG_DIR`/agent dir 自然隔离。

12. **fast 模式下 529 的去向**：源 `withRetry.ts:283-303` 在 fast 生效时把 429 **和 529** 都按 retry-after 规则处理（短的重试、长的进 cooldown），只有非 fast 才走 529 计数 → fallback。Kiana 有意偏离：529 一律按 `MAX_OVERLOADED_ATTEMPTS=3` 走 fallback 链（AC16/AC25），不进 fast cooldown，理由是 Kiana 的 fallback 切换对用户更可解释、且避免“既降级又预热”的双重状态。实现时**不得**同时抄源里 fast+529 的冷却分支；若产品要回到源语义，改 `agent_session/fast_mode.rs` 一个分支并同步 AC25/AC42。
