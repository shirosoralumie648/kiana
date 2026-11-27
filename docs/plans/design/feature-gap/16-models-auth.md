# 模型、Provider 与认证

> 参照列依据 Claude Code 官方文档（code.claude.com/docs）与 Codex 官方文档（learn.chatgpt.com/docs，原 developers.openai.com/codex 重定向）。标注「待确认」的细节未在公开文档中确认，不作为结论使用。Kiana 列的证据全部来自仓库源码，路径相对仓库根。

## 现状

模型层是本仓库完成度最高的子系统之一，主链路（发现凭证 → 选 provider/model → 解析 thinking → 发请求 → 计费 → 预算停止）全部闭合：42 个内置 provider 按固定顺序注册、10 个内置 API 协议实现、`models.json`（JSONC）+ `models-store.json`（远程目录缓存，4 小时 TTL、ETag）双层目录、9 个 OAuth 登录 flow、`auth.json` 带跨进程锁与 0600/0700 权限、7 级 thinking level 与模型能力过滤、按请求分层的成本计算与四维预算。证据入口：`crates/kiana-ai/src/providers/all.rs` `builtin_providers()`、`crates/kiana-ai/src/compat.rs:396-445` `builtin_apis()`、`crates/kiana-config/src/models/config_file.rs` `ModelsConfig`、`crates/kiana-config/src/auth/storage.rs:815` `FileAuthStorageBackend`、`crates/kiana-ai/src/auth/oauth/load.rs` `builtin_oauth_flow_loaders()`、`crates/kiana-ai/src/models/thinking.rs`、`crates/kiana-ai/src/models/cost.rs`、`crates/kiana-agent-core/src/budget.rs`。49 项已验证为完整，5 项部分、1 项 stub、5 项缺失（其中 3 个缺口项已按源码核减：API 是 10 个而非 8 个；`--offline` 虽被标注 dead field 但 `app.rs` 直接读原始 argv，功能可用；本地模型不是「缺失」，而是内置 llama.cpp 扩展）。最关键的缺口是：没有 OS keyring、没有自定义 CA/mTLS、没有用户可配的跨模型 failover 链、没有订阅额度查询、fast mode 只有内部 `serviceTier` 没有用户入口，以及子代理 frontmatter 的 `effort` 解析后从未生效。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 内置 Provider 目录（42 个，固定顺序） | 仅 Anthropic API、Bedrock、Vertex、Foundry 与自建网关，无多供应商目录 | 内置 openai、ollama、lmstudio、amazon-bedrock、gcp，另可自定义 `model_providers` | ✅完整 | `crates/kiana-ai/src/providers/all.rs` `builtin_providers()`（42 项）；`providers/mod.rs` 模块表 | P1 | M | 保持 provider 与协议解耦，补每个 provider 的最小请求冒烟测试矩阵，避免目录扩张时回归 |
| 内置 API 协议实现（10 个） | 1 套 Anthropic Messages（Bedrock/Vertex/Foundry 变体） | `wire_api` 文档明示只支持 `responses` | ✅完整（anthropic-messages、openai-completions、openai-responses、openai-codex-responses、azure-openai-responses、google-generative-ai、google-vertex、mistral-conversations、bedrock-converse-stream、kiana-messages） | `crates/kiana-ai/src/compat.rs:396-445` `builtin_apis()` | P1 | L | 协议实现是核心资产，补协议级快照与错误映射测试；`kiana-messages` 单独版本化 |
| 内置模型目录（能力/价格/上下文） | 模型别名与能力内置（opus/sonnet/haiku/fable），可用环境变量覆盖 | 内置模型 + `model_catalog_json` 本地目录 | ✅完整（约 80 个单模型查询、129 个模型列表） | `crates/kiana-ai/src/providers/all.rs` `get_builtin_model`/`get_builtin_models` | P1 | M | 模型元数据与定价改为版本化数据文件，尽量由远程目录生成，减少手写漂移 |
| 远程模型目录刷新（4h TTL、ETag/Last-Modified） | 无远程目录，模型列表随版本发布 | `model_providers.<id>.model_catalog_url` | ✅完整（304/404/501 处理） | `crates/kiana-config/src/models/remote_catalog.rs:103` `REMOTE_CATALOG_REFRESH_INTERVAL_MS`；`:552` `with_remote_catalog` | P2 | M | 保留；补目录来源、刷新时间、回退版本的可见性（`/status` 可展示） |
| 模型目录持久化 models-store.json | 无对应文件 | 本地 `model_catalog_json` 文件 | ✅完整（`<agentDir>/models-store.json`，字节稳定，保留 `extra`/`raw_models`） | `crates/kiana-config/src/auth/models_store.rs` `FileModelsStore` | P2 | S | 纳入 `kiana doctor` 校验；文件格式加版本号与迁移测试 |
| OpenRouter 个性化目录 | 无 | 无 | ✅完整（按 key 拉取个性化模型） | `crates/kiana-config/src/models/runtime.rs:797-817` `personalize_open_router_catalog` | P2 | S | 保留并补离线回退与鉴权失败降级测试 |
| models.json 自定义 Provider | settings `env` + `ANTHROPIC_BASE_URL`，无声明式 provider 文件 | `model_providers.<id>`（base_url/env_key/http_headers/query_params/auth 等） | ✅完整（name/baseUrl/apiKey/api/oauth/headers/compat/authHeader/models/modelOverrides） | `crates/kiana-config/src/models/config_file.rs` `ModelsJsonProvider`；`crates/kiana-config/src/models/composer.rs:1229` `apply_models_json` | P0 | M | 这是可扩展性的根；发布 JSON Schema 供编辑器补全，并把 provider 组合规则写进文档 |
| models.json JSONC 解析与严格 schema 错误 | settings 为 strict JSON（有 `$schema`），无 models.json | TOML 严格解析 | ✅完整（JSONC；最多 8 条错误；整文件拒绝，无坏条目跳过） | `crates/kiana-config/src/models/config_file.rs` 加载流程（`ModelConfig::load`） | P1 | S | 增加 `kiana config validate` 输出全部错误与行号（当前截断到 8 条），并给出可复制的修复建议 |
| modelOverrides（模型级覆盖） | settings 的 `modelOverrides`/`modelSettings` | 通过 per-provider 配置与 `-c` 覆盖（具体键待确认） | ✅完整（名称/推理/thinkingLevelMap/价格/限制/采样/headers/compat 逐字段合并） | `crates/kiana-config/src/models/config_file.rs` `ModelsJsonModelOverride`；`ModelsConfig.providers` | P1 | S | 明确 modelOverrides 与 models[] 同 id 的合并优先级并加快照测试 |
| Provider 自定义 headers 与 authHeader | `ANTHROPIC_CUSTOM_HEADERS`、`ANTHROPIC_AUTH_TOKEN` | `http_headers`/`env_http_headers`/`experimental_bearer_token` | ✅完整（authHeader 未解析到 key 时报 `authHeader requires a resolved API key`） | `crates/kiana-config/src/models/composer.rs` `with_configured_auth`；`config_file.rs` `headers`/`auth_header` | P1 | S | 补 `envHttpHeaders`（值运行时从环境读），避免把密钥写进配置 |
| compat 兼容开关 | 无用户级 compat，靠网关/环境变量 | `wire_api` 等 provider 能力声明 | ✅完整（含 Anthropic 服务端 `allowedFallbackModels` schema，最多 3 项） | `crates/kiana-ai/src/providers/compat_schema.rs:125-131` `anthropic_allowed_fallback_model_schema` | P2 | S | compat 项做成注册表并自动生成文档，避免散落在各 API 实现里 |
| 扩展注册 Native Provider | 无（闭源平台） | 无（仅可配置 provider） | ✅完整（扩展可注册 `ProviderRegistration::Native`） | `crates/kiana-builtin-extensions/src/llama/index.rs:644` | P2 | S | 把注册 API 定为稳定扩展契约，补第三方示例与版本兼容检查 |
| 离线模式与目录联网门控 | 无显式离线开关（依赖云凭证/网关） | 无公开离线开关（待确认） | ✅完整（`KIANA_OFFLINE` 关闭远程目录；`KIANA_API_BASE_URL` 控制目录端点；`--offline` 读原始 argv 生效） | `crates/kiana-config/src/models/runtime.rs:830`；`crates/kiana-core/src/config.rs:1580` `get_api_base_url`；`crates/kiana-coding-agent/src/app.rs:245-252` | P2 | S | 把离线语义写进 `--help` 与 settings，明确被禁用的网络路径与错误文案 |
| apiKey 三种形式（字面量/`$NAME`/`!command`） | env、settings `env`、`apiKeyHelper`（TTL、失败重试）；值不做 shell 展开 | `env_key`、`auth.command/args/cwd/refresh_interval_ms/timeout_ms` | ✅完整 | `crates/kiana-config/src/models/config_file.rs` `api_key` 字段文档；`composer.rs` `configured_api_key`/`composeApiKeyAuth:1590` | P0 | S | 保留三形式；给 `!command` 加超时、并发去重与可选缓存 TTL（对齐 apiKeyHelper） |
| 环境变量凭证发现（provider→env 表） | `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN` + 云厂商变量 | 每个 provider 由 `env_key` 指定 | ✅完整（30+ provider 的 env 映射，含 Copilot/HF/Kimi/Cloudflare/Xiaomi 等） | `crates/kiana-ai/src/env_api_keys.rs` | P0 | S | 映射表自动生成进文档；多 key 并存时在 `/status` 或 `auth check` 显示实际生效来源 |
| Anthropic 多凭证优先级 | 明确 7 级：云凭证 > AUTH_TOKEN > API_KEY > apiKeyHelper > OAUTH_TOKEN > profile > 订阅 | 无 Anthropic 支持 | ✅完整（AUTH_TOKEN/OAUTH_TOKEN/API_KEY + 5 个 `ANTHROPIC_FEDERATION_*` 变量） | `crates/kiana-ai/src/env_api_keys.rs`；`crates/kiana-ai/src/auth/resolve.rs:190` `resolve_provider_auth` | P0 | S | 把优先级写成可展示的表，并有 `kiana auth check` 输出「当前生效来源」 |
| Vertex ADC 凭证 | GCP 凭证链 + `ANTHROPIC_VERTEX_PROJECT_ID` | 内置 gcp provider（`credential_file`/`project_id`/`location`） | ✅完整（ADC 探测 credentials+project+location，返回 `<authenticated>` 哨兵） | `crates/kiana-ai/src/env_api_keys.rs` `has_vertex_adc_credentials` | P1 | S | 哨兵值改为显式枚举类型，便于诊断、测试与日志脱敏 |
| Bedrock 环境凭证链 | AWS 默认链 + `AWS_BEARER_TOKEN_BEDROCK` | 内置 amazon-bedrock（`aws.profile`/`aws.region`） | ✅完整（环境凭证链探测，无 profile/region 显式配置） | `crates/kiana-ai/src/env_api_keys.rs` Bedrock ambient chain | P1 | S | 增加 profile/region 显式配置与凭证链解析超时（对齐 Claude Code 的 60s 可配超时） |
| OAuth 凭证自动刷新（含最小有效期预检） | 自动刷新 + 登录到期预警 + `claude auth status --text` | 自动刷新（auth.json/keyring） | ✅完整（`resolve_stored_oauth` 刷新；`min_oauth_validity_ms` 后置校验） | `crates/kiana-ai/src/auth/resolve.rs:355` | P0 | S | 增加到期前提示与 `auth check --json` 的过期时间字段 |
| 订阅/套餐识别 | `/status`、`/usage` 展示套餐与限额 | ChatGPT 账号登录，`codex login status` | ✅完整（`is_using_subscription`；footer 显示 `(sub)`；kimi-coding 特殊标记） | `crates/kiana-config/src/models/runtime.rs` `is_using_subscription`；`crates/kiana-interactive/src/components/footer.rs:680-735` | P1 | S | 与远程额度接口结合，显示剩余额度而非仅标记订阅 |
| auth.json 存储（0700/0600 + 跨进程锁 + 字节稳定） | `~/.claude/.credentials.json` 0600；macOS Keychain（不可写时回退文件） | `CODEX_HOME/auth.json`；可选 keyring | ✅完整（目录 0700/文件 0600；目录锁错误码 ELOCKED/ERELEASED/ENOTACQUIRED/ECOMPROMISED；kiana-json 字节稳定并保留未知字段） | `crates/kiana-config/src/auth/storage.rs:683/815`；`crates/kiana-config/src/auth/models_store.rs` | P0 | S | 目前是本子系统最扎实的存储层；补多进程并发 login/refresh 压力测试与格式版本号 |
| 9 个 OAuth flow 注册表 | claude.ai OAuth、Console OAuth、gateway SSO | ChatGPT OAuth + 设备码（beta） | ✅完整（anthropic/openai_chatgpt/openai_codex/github_copilot/kimi_coding/openrouter/xai/radius/meta） | `crates/kiana-ai/src/auth/oauth/load.rs` `builtin_oauth_flow_loaders()` | P1 | M | flow 元数据（显示名、是否要求 baseUrl、回调方式、是否支持设备码）表驱动，供 UI 与测试共用 |
| PKCE + 回环回调服务器 | 浏览器登录 + 回调 | 回调端口 1455（可转发） | ✅完整 | `crates/kiana-ai/src/auth/oauth/pkce.rs`；`callback_server.rs` | P0 | S | 补回调端口被占用时的降级路径与超时提示 |
| RFC 8628 device code | 未见公开设备码登录（待确认） | `codex login --device-auth`（beta） | ✅完整（Kimi Coding） | `crates/kiana-ai/src/auth/oauth/device_code.rs`；`kimi_coding.rs` | P1 | S | 泛化为 flow 能力位，让更多 provider 复用设备码，不必逐个实现 |
| 手工粘贴授权码回退 | 支持（浏览器未跳转时粘贴 code） | 无（SSH 用端口转发或拷贝 auth.json） | ✅完整（登录对话框手工复制回退） | `crates/kiana-interactive/src/components/login_dialog.rs` | P1 | S | 统一为 OAuth flow 的 `manual_code` 能力位并补交互测试 |
| /login 交互入口 | `/login` 与 `claude auth login` | `codex login`（浏览器/API key/设备码/企业 token） | ✅完整（OAuth/API key/ambient 三路，含 provider 选择器） | `crates/kiana-interactive/src/interactive_mode/commands/auth.rs:419` `handle_login_command`；`:490` 认证类型选择器 | P0 | S | 登录完成页展示生效来源与可用模型，避免「登录成功但仍无模型可用」 |
| /logout 交互入口 | `/logout` 与 `claude auth logout` | `codex logout` | ✅完整（OAuth 选择器、15s 超时、CredentialSync 特殊错误） | `crates/kiana-interactive/src/interactive_mode/commands/auth.rs` `logout_provider`；`commands/mod.rs:1074` | P0 | S | 支持按 provider 批量注销；注销后提示是否回退到环境变量凭证 |
| 首启引导（认证/模型步骤） | 首次启动引导登录方式或第三方平台 | 首次运行引导 `codex login` | ✅完整（含「稍后配置」） | `crates/kiana-interactive/src/components/first_time_setup.rs` | P1 | S | 记录「已跳过」状态，避免每次启动重复引导 |
| `kiana auth` 子命令（check/print-api-key/print-bearer-token） | `claude auth status/login/logout`、`claude setup-token` | `codex login status/logout`、`--with-api-key`/`--with-access-token` | ✅完整（`check --json/--credentials/--no-refresh`；`print-bearer-token --min-expiry`） | `crates/kiana-coding-agent/src/cli/auth_command.rs:106-127` usage | P1 | S | 增加非交互 `kiana auth login/logout` 与 token 导出（对齐 setup-token 的 CI 场景） |
| OS Keyring 凭证存储 | macOS Keychain；Linux/Windows 回退 0600 文件 | `cli_auth_credentials_store = file/keyring/auto/ephemeral` | ❌缺失（仅文件后端与测试用 InMemory） | `crates/kiana-config/src/auth/storage.rs:815` `FileAuthStorageBackend`、`:1079` `InMemoryAuthStorageBackend` | P1 | M | 增加 macOS Keychain、Linux Secret Service、Windows Credential Manager 三后端；settings 增 `credentials.store`，默认 auto |
| provider/id 前缀解析 | 模型别名 + `ANTHROPIC_BASE_URL`（无 provider/id） | `model_provider` + `model` 两键 | ✅完整 | `crates/kiana-config/src/models/resolver.rs:697` `resolve_model_reference` | P0 | S | 解析结果返回结构化诊断（命中方式、被哪层配置覆盖） |
| `:thinking` 后缀 Strict 模式 | 无 | 无 | ✅完整 | `crates/kiana-config/src/models/resolver.rs`（`:thinking` 后缀、Strict 模式） | P2 | S | 文档化；允许 alias 定义携带默认 thinking level |
| alias 偏好（-latest/无日期） | 固定别名 opus/sonnet/haiku/fable | 无 alias 概念 | ✅完整 | `crates/kiana-config/src/models/resolver.rs:1086` `is_alias` | P2 | S | alias 规则配置化，并在解析时提示命中的真实模型 |
| 模糊匹配与 Ambiguous | 未知模型直接报错 | 未知模型报错（待确认） | ✅完整（Ambiguous 结果交 UI 选择） | `crates/kiana-config/src/models/resolver.rs:1072` `best_fuzzy_match` | P2 | S | 交互式选择歧义候选，非交互模式保持报错并列出候选 |
| CLI --provider/--model/--api-key | `--model`、`--effort`、`--settings`、`--max-turns`、`--max-budget-usd` | `--model`、`-c`、`--oss/--local-provider` | ✅完整（另含 `--thinking`、`--list-models`、`--offline`；`--provider` 必须配 `--model`） | `crates/kiana-coding-agent/src/cli/args.rs:133-143`；`crates/kiana-coding-agent/src/app.rs:1829+` | P0 | S | `--api-key` 增加从 stdin/env/文件读取的选项，避免出现在进程列表与 shell 历史 |
| 模型列表（`--list-models`） | 无独立命令（/model picker） | 模型列表在 TUI/配置（无独立命令，待确认） | ✅完整（六列 UTF-16 对齐表格、localeCompare 排序、15s abort、stderr 警告） | `crates/kiana-coding-agent/src/cli/list_models.rs` | P2 | S | 增加 `--json` 输出与按可用性/认证状态过滤 |
| /model 与 /scoped-models + enabledModels | `/model` picker（s 仅本次）、`availableModels`/`deniedModels`、`modelPicker` | 配置 `model` + TUI `/model` | ✅完整（/model 精确命中不持久化，选择器持久化；/scoped-models 写 `enabledModels`） | `crates/kiana-interactive/src/interactive_mode/commands/model.rs`；`crates/kiana-config/src/settings/schema.rs:877` | P0 | S | 增加「仅本项目生效」的作用域选项（写 project settings） |
| 跨模型自动 failover（fallbackModel） | settings `fallbackModel` 有序链 + 自动模型回退 | 无显式跨模型回退（以重试为主） | ❌缺失（仅 Anthropic 服务端 `allowedFallbackModels` 拒答回退） | `crates/kiana-ai/src/api/anthropic_messages.rs:432`、`:3827-3840`；`resolver.rs:1116` `build_fallback_model`（构造模型，不是 failover）；args.rs 无 `--fallback-model` | P1 | M | settings 增 `fallbackModels` 有序链，按错误分类（限流/过载/拒答/模型下线）触发，UI 显示切换原因；与服务端 fallback 去重 |
| 7 级 thinking levels | `/effort` 支持 low..xhigh、max、auto | `model_reasoning_effort` minimal/low/medium/high | ✅完整（off/minimal/low/medium/high/xhigh/max） | `crates/kiana-ai/src/models/thinking.rs` `EXTENDED_THINKING_LEVELS` | P0 | S | 保留；把 auto（由模型决策）明确为独立策略并与具体 level 区分 |
| 模型能力过滤 + thinkingLevelMap | 每模型能力声明（环境变量可定制） | 每模型 reasoning 能力 + `model_reasoning_summary` | ✅完整 | `crates/kiana-ai/src/models/thinking.rs` `get_supported_thinking_levels`；`config_file.rs` `thinking_level_map` | P1 | S | 目录能力位与运行时校验统一，配置了不支持的级别时在加载期报错而非静默 clamp |
| clamp 策略（prefer upgrade、xhigh/max→high） | 内部实现（未公开） | 内部实现（未公开） | ✅完整（另有 thinking budget 与答案空间裁剪） | `crates/kiana-ai/src/api/simple_options.rs:250-300` `clamp_reasoning`/`clamp_thinking_budget_to_answer_room` | P1 | S | 把 clamp 决策写入 debug 日志与会话元数据，便于解释「为何不是我要的级别」 |
| thinkingBudgets 4 档 | `MAX_THINKING_TOKENS`（单一上限） | 无预算档位 | ✅完整（minimal/low/medium/high） | `crates/kiana-config/src/settings/schema.rs:742-748`；`simple_options.rs` `thinking_budget_for_level` | P1 | S | 增加按模型默认预算，并在预算被答案空间压缩时提示 |
| /thinking 与默认 thinking 设置 | `/effort` + `effortLevel`/`modelSettings`/`maxEffortLevel` | `model_reasoning_effort`/`plan_mode_reasoning_effort` | ✅完整（`/thinking [level]`；`defaultThinkingLevel`、`modelThinkingLevels`） | `crates/kiana-interactive/src/interactive_mode/commands/thinking.rs`；`schema.rs:843-845` | P1 | S | 支持 per-agent/per-skill 覆盖（技能 frontmatter 已有 effort 字段可承接） |
| 子代理 frontmatter effort 实际生效 | agent 定义支持 model/effort | `agents.default_subagent_model`/`default_subagent_reasoning_effort` | ⚪stub（effort 解析后只进 `compute_profile_hash`；runner 固定 `thinking_level: None`） | `crates/kiana-session/src/agent_definition/mod.rs:100/822`；`crates/kiana-session/src/subagent/work.rs:1240`；`crates/kiana-session/src/subagent/runner.rs:210` | P1 | S | 把 effort 映射为 thinking level 注入 `AgentInitialState.thinking_level`，并在选择器/日志显示 |
| 成本计算（分层、1h 缓存写 2x） | `/usage` 会话成本（模型价格内置） | token 用量（成本展示待确认） | ✅完整（request-level 输入分层、1h cache write 2x、`total_from_provider=false`） | `crates/kiana-ai/src/models/cost.rs` `calculate_cost` | P0 | M | 定价随远程目录更新并标注价格来源/版本，价格缺失时显式提示而非按 0 计 |
| Footer 用量与成本显示 | 状态行可配置；`/usage` 查看 | TUI 显示 token/速率限制（待确认） | ✅完整（↑/↓/R/W/CH%/cost/(sub)） | `crates/kiana-interactive/src/components/footer.rs:680-735` | P1 | S | 增加上下文剩余百分比与预算剩余额度 |
| /session 成本与缓存浪费 | `/usage` 计划用量拆解、`/stats` | `/status`（会话信息，待确认） | ✅完整（token 拆解、cache warming、`missed_tokens`/`missed_cost`） | `crates/kiana-interactive/src/interactive_mode/commands/session.rs:109-320` | P2 | M | 抽出成本视图复用为 `/cost`，避免只藏在 `/session` |
| 四维预算 BudgetConfig | `--max-turns`、`--max-budget-usd` | 无对应预算（待确认） | ✅完整（turns/tokens/cost/wallclock + warnRatios + 专属 stop reason） | `crates/kiana-agent-core/src/budget.rs`；`crates/kiana-coding-agent/src/app.rs:1940-1946` | P1 | M | 把预算应用到子代理/Work 级并汇总，避免只有主会话受控 |
| 预算/loopGuard 持久化配置 | CLI 为主 | 无 | 🟡部分（仅 CLI flag；args.rs 注释声称覆盖 `settings.budget`/`settings.loopGuard`，但 schema 无此键） | `crates/kiana-coding-agent/src/cli/args.rs:174-180` 注释；`crates/kiana-config/src/settings/schema.rs` 无 budget/loopGuard；`app.rs:1940-1946` | P2 | S | settings 增 `budget`/`loopGuard` 键并做迁移，或删除注释中的错误声明，二者择一 |
| 订阅额度查询（/usage） | `/usage` 会话成本 + 计划限额 + 活动统计；`/stats`、`/rate-limit-options` | 速率限制/用量显示（待确认） | ❌缺失（无 /usage，无额度接口） | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs` dispatch 表无 /usage；`footer.rs` 仅本地用量 | P1 | M | 增加 provider 额度适配器（Anthropic/OpenAI/OpenRouter），`/usage` 展示剩余额度、重置时间与本地成本 |
| /cost 与 /status 命令 | `/cost`（=/usage）、`/status`（版本/模型/账号/连通性/设置来源） | `codex login status` 仅认证；TUI `/status`（待确认） | ❌缺失（成本只在 /session；无 /status） | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs` dispatch 表；`commands/session.rs` | P1 | S | 复用 /session 成本视图做 `/cost`；`/status` 汇总模型、provider、认证来源、目录版本、设置层 |
| Provider 重试策略 | 内部重试（未公开） | `request_max_retries`/`stream_max_retries`/`stream_idle_timeout_ms` | ✅完整（x-should-retry、retry-after 校验、425/529、jitter [0.75,1.0)） | `crates/kiana-ai/src/utils/provider_retry.rs:100-195` | P0 | S | 把失败分类暴露到 `/status`，让用户判断该重试还是该换模型 |
| HTTP 代理与超时 | 代理环境变量、settings `env`、网络配置文档 | 环境代理 + provider stream 超时 | ✅完整（`settings.httpProxy` 仅在环境未设置时写 HTTP(S)_PROXY、no_proxy、connect 10s、httpIdleTimeoutMs） | `crates/kiana-core/src/http_dispatcher.rs:217/389`；`schema.rs:890-891` | P1 | S | settings 内支持 noProxy 与 CA/mTLS，减少对进程环境变量的依赖 |
| 每 provider 重试参数 | 无公开配置 | `model_providers.<id>.request_max_retries`/`stream_max_retries`/`stream_idle_timeout_ms` | 🟡部分（只有全局 `retry.provider` 一组值，不能按 provider 区分） | `crates/kiana-config/src/settings/schema.rs:659-668` `ProviderRetrySettings`；models.json 无重试字段 | P2 | S | models.json provider 增加 `requestMaxRetries`/`streamMaxRetries`/`streamIdleTimeoutMs`，并允许覆盖全局 `retry.provider` |
| 服务端模型回退（Anthropic） | 自动模型回退 + `fallbackModel` | 无 | 🟡部分（compat `allowedFallbackModels` → 请求 `fallbacks`，最多 3；仅拒答回退，非用户可配链） | `crates/kiana-ai/src/api/anthropic_messages.rs:432`、`:3827-3840`；`compat_schema.rs:125-131` | P2 | S | 在 models.json 暴露并校验 `compat.allowedFallbackModels`，文档化「仅拒答」语义，与本地 fallbackModels 合并策略写清 |
| fast mode 用户入口 | `/fast [on\|off]` 切换 fast mode | service tier 配置（待确认） | 🟡部分（openai-codex `service_tier`：flex 0.5x、priority 2.0x，gpt-5.5 2.5x；无用户入口） | `crates/kiana-ai/src/api/openai_codex_responses.rs:171`、`:1908` `get_service_tier_cost_multiplier` | P1 | S | 增加 `/fast [on\|off]` 与 `settings.fastMode`，映射到 serviceTier，并在 footer/成本里体现倍率 |
| 本地模型支持（llama.cpp / ollama / lmstudio） | 无内置本地模型（可经 `ANTHROPIC_BASE_URL` 网关，待确认） | 内置 ollama、lmstudio provider，`--oss --local-provider` | 🟡部分（内置 llama.cpp 扩展：`/llama`、GET /models、/props、`LLAMA_BASE_URL`、默认 127.0.0.1:8080；无 ollama/lmstudio） | `crates/kiana-builtin-extensions/src/llama/provider.rs:86-93`；`llama/index.rs:644/652`；`providers/mod.rs` 无 ollama/lmstudio | P1 | M | 把 llama.cpp 扩展抽成 openai-compatible 本地 provider 模板，内置 ollama/lmstudio 预设（baseUrl 分别 11434/1234） |
| 自定义 CA / mTLS | `NODE_EXTRA_CA_CERTS`、`CLAUDE_CODE_CERT_STORE`、`CLAUDE_CODE_CLIENT_CERT/KEY/PASSPHRASE` | 使用系统证书，未见显式配置（待确认） | ❌缺失（`build_client` 无 CA/mTLS 参数，reqwest+rustls 只用内置根证书） | `crates/kiana-core/src/http_dispatcher.rs:389` `build_client`；`crates/kiana-ai/src/http/reqwest_client.rs` | P1 | M | settings 增 `http.caFile`/`caStore`/`clientCert`/`clientKey`/`clientKeyPassphrase`，rustls 加载并支持证书轮换 |

## 用户现在怎么配置

### 配置文件与目录

| 路径 | 层级 | 格式 | 作用 |
|---|---|---|---|
| `<agentDir>/settings.json`（默认 `~/.kiana/agent/settings.json`） | User | JSON | 默认 provider/model/thinking、enabledModels、thinkingBudgets、代理、重试 |
| `<cwd>/.kiana/settings.json` | Project | JSON | 项目级覆盖，可提交 |
| `<cwd>/.kiana/settings.local.json` | ProjectLocal | JSON | 个人本地覆盖 |
| `/etc/kiana/settings.json` | System | JSON | 主机级默认 |
| `/etc/kiana/managed-settings.json` | Managed | JSON | 管理员托管策略 |
| `/etc/kiana/enterprise-settings.json` | Enterprise | JSON | 企业策略包 |
| `<agentDir>/models.json` | User | JSONC | provider/model 声明与覆盖（`$schema` + `providers`） |
| `<agentDir>/auth.json` | User（工具管理） | JSON，0600 | `/login`、`kiana auth` 写入的凭证库 |
| `<agentDir>/models-store.json` | User（工具管理） | JSON，0600 | 远程模型目录缓存 |
| `<agentDir>/agents/*.md`、`<cwd>/.kiana/agents/*.md`、`/etc/kiana/agents/*.md` | User/Project/Policy | Markdown + frontmatter | 子代理定义（`model`、`effort`） |
| `--agents <json>` | CliFlag | JSON | 内联子代理定义 |

`<agentDir>` 由 `KIANA_CODING_AGENT_DIR` 覆盖（`crates/kiana-core/src/config.rs:1638` `get_agent_dir`）。配置层优先级从低到高为 Builtin < System < Managed < Enterprise < User < Project < Local < CliFlag < Session（`crates/kiana-config/src/settings/layers.rs` `ConfigLayerSource::ALL`）。注意：`layers.rs:55-110` 的注释写 User 层是 `~/.kiana/settings.json`，而 `:140-185` 与实现用的是 `<agentDir>/settings.json`，同一文件内自相矛盾。

### settings.json 字段

`crates/kiana-config/src/settings/schema.rs`（`SettingsInput`，约 835-900 行）当前支持且与本子系统相关的键：

- `defaultProvider`、`defaultModel`、`defaultThinkingLevel`
- `modelThinkingLevels`（模型 id → 默认 level）
- `enabledModels`（模型可用性白名单，`/scoped-models` 写入）
- `thinkingBudgets`：`minimal`/`low`/`medium`/`high`（`:742-748`）
- `httpProxy`、`httpIdleTimeoutMs`、`cacheWarming`、`websocketConnectTimeoutMs`
- `retry`：`enabled`、`maxRetries`、`baseDelayMs`、`maxAgentDelayMs`、`provider.{timeoutMs,maxRetries,maxRetryDelayMs}`（`:659-694`）

示例：

```json
{
  "$schema": "https://example.invalid/kiana-settings.schema.json",
  "defaultProvider": "anthropic",
  "defaultModel": "claude-sonnet-4-5",
  "defaultThinkingLevel": "medium",
  "modelThinkingLevels": { "claude-opus-4-5": "high" },
  "enabledModels": ["anthropic/*", "openai/*"],
  "thinkingBudgets": { "minimal": 1024, "low": 4096, "medium": 8192, "high": 16384 },
  "httpProxy": "http://127.0.0.1:7890",
  "retry": { "enabled": true, "maxRetries": 3, "provider": { "timeoutMs": 120000, "maxRetries": 2, "maxRetryDelayMs": 30000 } }
}
```

注意：预算与 loop guard 不在 settings 中，只能通过 CLI flag 设置（见下）。

### models.json 字段与示例

顶层为 `{ "$schema": ..., "providers": { "<id>": ... } }`（`config_file.rs:491` `ModelsConfig`）。provider 字段（camelCase）：`name`、`baseUrl`、`apiKey`、`api`、`oauth`（仅 `"radius"`，且要求 `baseUrl`）、`headers`、`compat`、`authHeader`、`models`（数组，按 `id` upsert）、`modelOverrides`（模型 id → 覆盖）。`apiKey` 支持三种形式：字面量、`$NAME` 环境插值、`!command` 命令输出；`headers` 的值同样支持后两种。模型字段：`id`（唯一必填）、`name`、`reasoning`、`thinkingLevelMap`、`input`、`inputLimits`、`cost`、`promptCache`、`contextWindow`、`maxTokens`、`samplingParams`、`samplingParamsByThinkingLevel`、`headers`、`compat`。

```jsonc
{
  "$schema": "https://example.invalid/models.schema.json",
  "providers": {
    "corp-gateway": {
      "name": "Corp Gateway",
      "baseUrl": "https://llm.corp.example",
      "api": "anthropic-messages",
      "apiKey": "!vault read -field=key secret/llm",
      "authHeader": "Authorization",
      "headers": { "X-Team": "$KIANA_TEAM" },
      "models": [
        { "id": "claude-sonnet-4-5", "contextWindow": 200000, "maxTokens": 64000,
          "thinkingLevelMap": { "high": "high" } }
      ],
      "modelOverrides": { "claude-sonnet-4-5": { "maxTokens": 32000 } }
    }
  }
}
```

失败语义：文件不存在 = 空配置不报错；任何语法/schema/反序列化错误都会让 `providers` 整体为空并记录错误（没有坏条目跳过），错误最多记录 8 条（`config_file.rs` 模块注释）。

### auth.json 与凭证

`auth.json` 由 `/login`、`/logout`、`kiana auth` 维护，不建议手改：文件与目录权限分别为 0600/0700，读写走跨进程目录锁，序列化走 kiana-json 以保持字节稳定并保留未知字段（`crates/kiana-config/src/auth/storage.rs`）。查看与导出凭证：

```bash
kiana auth check --provider anthropic --json --credentials
kiana auth check --provider anthropic --no-refresh
kiana auth print-api-key --provider anthropic [--model <model>]
kiana auth print-bearer-token --provider anthropic [--min-expiry 30m]
```

### 环境变量

| 变量 | 作用 |
|---|---|
| `KIANA_CODING_AGENT_DIR` | 覆盖 agent 目录（settings/models/auth/models-store 的真实位置） |
| `ANTHROPIC_API_KEY` / `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_OAUTH_TOKEN` | Anthropic 凭证；后两者走 Authorization |
| `ANTHROPIC_FEDERATION_*`（5 个） | Anthropic Workload Identity Federation |
| `OPENAI_API_KEY`、`AZURE_OPENAI_API_KEY`、`GEMINI_API_KEY`、`GOOGLE_CLOUD_API_KEY`、`DEEPSEEK_API_KEY`、`GROQ_API_KEY`、`CEREBRAS_API_KEY`、`XAI_API_KEY`、`NVIDIA_API_KEY`、`OPENROUTER_API_KEY`、`TOGETHER_API_KEY`、`FIREWORKS_API_KEY`、`BASETEN_API_KEY`、`MISTRAL_API_KEY`、`MINIMAX_API_KEY`、`MOONSHOT_API_KEY`、`ZAI_API_KEY`、`HF_TOKEN`、`KIMI_API_KEY`、`COPILOT_GITHUB_TOKEN`、`CLOUDFLARE_API_KEY` 等 | provider 凭证发现表，完整清单见 `crates/kiana-ai/src/env_api_keys.rs` |
| Vertex ADC 相关（`GOOGLE_APPLICATION_CREDENTIALS` 等）+ project/location | 满足后返回 `<authenticated>` 哨兵，走 ADC |
| AWS 默认凭证链 | Bedrock 环境凭证 |
| `KIANA_OFFLINE` | 关闭远程模型目录联网 |
| `KIANA_API_BASE_URL` | 远程目录/API 端点基址 |
| `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY` | 代理；`settings.httpProxy` 仅在未设置时写入 |
| `LLAMA_BASE_URL` | llama.cpp 扩展的服务地址（默认 `http://127.0.0.1:8080`） |

### CLI 参数与子命令

- `--provider <id>`（必须与 `--model` 同时使用）、`--model <ref>`、`--api-key <key>`、`--thinking <level>`、`--list-models [搜索词]`、`--offline`
- 预算：`--max-turns`、`--max-tokens`、`--max-cost-usd`、`--max-wall-clock-ms`；loop guard：`--no-loop-guard`、`--loop-guard-stop`（`crates/kiana-coding-agent/src/cli/args.rs:174-180`，`app.rs:1940-1946`）
- `kiana auth check` / `kiana auth print-api-key` / `kiana auth print-bearer-token`
- `--agents <json>` 内联子代理

### 斜杠命令

`/login`、`/logout`、`/model`、`/scoped-models`、`/thinking`、`/settings`、`/session`（含成本）、`/reload`（`crates/kiana-interactive/src/interactive_mode/commands/mod.rs` dispatch 表，约 1001-1074 行）。

### 子代理定义

frontmatter `model` 支持 `inherit` 或具名模型，`effort` 支持 `low`/`medium`/`high`/`xhigh`/`max`/`tokens`（`crates/kiana-session/src/agent_definition/mod.rs:79-137/815/822`）。当前 `model` 生效（`crates/kiana-session/src/agent_session/subagent.rs:128` `resolve_subagent_model`），`effort` 不生效（见功能清单 ⚪ 行）。

### 当前问题

1. 入口分散：4 类配置文件 + 30 余个环境变量 + 20 余个 CLI flag + 11 个斜杠命令，同一概念多处命名：`defaultProvider` / `--provider` / models.json 的 provider key；`defaultThinkingLevel` / `--thinking` / `modelThinkingLevels`；`enabledModels` / `/scoped-models`。
2. 策略层优先级倒置：Managed/Enterprise 低于 User/Project/Local（`layers.rs` `ConfigLayerSource::ALL`），项目配置可以覆盖管理员托管策略，与 Claude Code（managed 最高）和 Codex（管理员可强制 `cli_auth_credentials_store`）相反。
3. 文档与实现漂移：`args.rs:174-180` 声称 `--max-turns` 覆盖 `settings.budget.maxTurns`、`--no-loop-guard` 覆盖 `settings.loopGuard`，但 settings schema 中不存在 `budget`/`loopGuard` 键；预算与 loop guard 实际只能 CLI 设置。
4. 密钥以明文落盘：`auth.json` 0600 明文、`models.json` 的 `apiKey` 字面量明文，没有 OS keyring；`napi`/keyring 相关依赖完全不存在。
5. 无配置校验入口：models.json 错误最多 8 条且整文件拒绝，但没有 `kiana config validate`/`kiana doctor`；`settings.json` 的 `$schema` 只是一个字符串字段，不做自校验。
6. 缺少用户级模型韧性：无跨模型 failover、无 per-provider 重试、无 fast mode、无额度查询、无 `/cost`/`/status`。
7. 企业能力缺口：无自定义 CA、无 mTLS；HTTPS 只信内置根证书，私有网关场景不可用。
8. 同一文件内注释互相矛盾（User 层路径），容易误导二次开发。

## 建议的配置形态

原则：沿用现有 `settings.json` + `models.json` + `auth.json` 三文件结构，只做增量键，不发明新格式；所有新增键进 `$schema` 并做迁移；把「策略层优先级」修正为 Managed/Enterprise 高于 User/Project/Local（与 Claude Code 对齐），否则托管认证策略没有意义。

### settings.json（建议形态）

```json
{
  "$schema": "https://example.invalid/kiana-settings.schema.json",
  "defaultProvider": "anthropic",
  "defaultModel": "claude-sonnet-4-5",
  "defaultThinkingLevel": "medium",
  "modelThinkingLevels": { "claude-opus-4-5": "high" },
  "enabledModels": ["anthropic/*", "openai/*"],
  "thinkingBudgets": { "minimal": 1024, "low": 4096, "medium": 8192, "high": 16384 },
  "credentials": { "store": "auto" },
  "http": {
    "proxy": "http://127.0.0.1:7890",
    "noProxy": ["localhost", "127.0.0.1"],
    "caFile": "/etc/ssl/certs/corp-root.pem",
    "clientCert": "/etc/kiana/client.pem",
    "clientKey": "/etc/kiana/client.key",
    "clientKeyPassphrase": "$KIANA_CLIENT_KEY_PASSPHRASE"
  },
  "budget": {
    "maxTurns": 60,
    "maxTokens": 2000000,
    "maxCostUsd": 5,
    "maxWallClockMs": 1800000,
    "warnRatios": [0.5, 0.8]
  },
  "loopGuard": { "enabled": true, "stopOnHit": false },
  "fallbackModels": ["openai/gpt-5.2", "anthropic/claude-haiku-4-5"],
  "fastMode": false,
  "retry": {
    "enabled": true,
    "maxRetries": 3,
    "provider": { "timeoutMs": 120000, "maxRetries": 2, "maxRetryDelayMs": 30000 }
  }
}
```

新增键说明：`credentials.store`（`file`/`keyring`/`auto`/`ephemeral`，对齐 Codex）；`http.*`（对齐 Claude Code 的 `CLAUDE_CODE_CERT_STORE`/`CLAUDE_CODE_CLIENT_CERT` 能力）；`budget`/`loopGuard`（把 CLI-only 能力固化，修正 args.rs 的现有承诺）；`fallbackModels`（有序链，对齐 Claude Code `fallbackModel`）；`fastMode`（对齐 `/fast`）。

### models.json（建议形态）

```jsonc
{
  "$schema": "https://example.invalid/models.schema.json",
  "providers": {
    "corp-gateway": {
      "name": "Corp Gateway",
      "baseUrl": "https://llm.corp.example",
      "api": "anthropic-messages",
      "apiKey": "!vault read -field=key secret/llm",
      "authHeader": "Authorization",
      "headers": { "X-Team": "platform" },
      "envHttpHeaders": { "X-Request-Id": "KIANA_REQUEST_ID" },
      "requestMaxRetries": 2,
      "streamMaxRetries": 1,
      "streamIdleTimeoutMs": 60000,
      "modelCatalogUrl": "https://llm.corp.example/models.json",
      "models": [
        { "id": "claude-sonnet-4-5", "contextWindow": 200000, "maxTokens": 64000 }
      ],
      "modelOverrides": { "claude-sonnet-4-5": { "maxTokens": 32000 } }
    },
    "ollama": {
      "name": "Ollama",
      "baseUrl": "http://127.0.0.1:11434/v1",
      "api": "openai-completions",
      "apiKey": "ollama",
      "models": [{ "id": "qwen3-coder:30b", "contextWindow": 131072, "maxTokens": 16384 }]
    }
  }
}
```

`envHttpHeaders`、`requestMaxRetries`/`streamMaxRetries`/`streamIdleTimeoutMs`、`modelCatalogUrl` 为建议新增（对齐 Codex `model_providers` 的 `env_http_headers`/`request_max_retries`/`stream_max_retries`/`stream_idle_timeout_ms`/`model_catalog_url`）；`headers` 已有 `$NAME`/`!command` 解析逻辑，可直接复用给 `envHttpHeaders` 的语义。

### 命令与界面（建议）

- `kiana config validate --json`：校验 settings/models/models-store，输出全部错误、行号与修复建议；`kiana doctor` 汇总认证来源、目录版本、证书/代理生效情况。
- `kiana auth status --json`（或扩展 `auth check`）：当前生效来源、是否订阅、过期时间、keyring 后端；`kiana auth login/logout` 非交互入口。
- `/cost`（复用 `/session` 成本视图）、`/usage`（provider 额度 + 本地成本 + 重置时间）、`/status`（模型/provider/认证来源/目录版本/设置来源）、`/fast [on|off]`、`/effort` 作为 `/thinking` 的别名以对齐 Claude Code 用户习惯。
- 交互式登录完成页显示「生效凭证来源 + 可用模型数」，替代当前只提示登录成功。

## Kiana 独有能力

- **供应商与协议覆盖**：42 个内置 provider、10 个 API 协议（`providers/all.rs`、`compat.rs:396-445`），显著超过 Claude Code（4 类平台）与 Codex（openai/ollama/lmstudio/bedrock/gcp）。
- **OAuth 广度**：9 个登录 flow，含 Kimi Coding 的 RFC 8628 设备码、Radius、GitHub Copilot、OpenRouter、xAI、Meta（`auth/oauth/load.rs`），Claude Code/Codex 均只有自家 1-2 个。
- **远程目录体系**：4h TTL + ETag/Last-Modified + models-store 字节稳定缓存 + OpenRouter 按 key 个性化目录（`remote_catalog.rs`、`models_store.rs`、`runtime.rs:797-817`），两者均无同等机制。
- **认证存储工程性**：跨进程目录锁 + 0700/0600 + kiana-json 字节稳定且保留未知字段（`auth/storage.rs`、`models_store.rs`），公开文档层面两者都未提供同等保证。
- **模型引用语法**：`:thinking` 后缀 Strict 模式、alias 偏好、模糊匹配与 Ambiguous 交互选择（`resolver.rs`），两者均无。
- **thinking 精细控制**：7 级 level + 每模型 `thinkingLevelMap` + 能力过滤 + clamp + 4 档 token 预算（`models/thinking.rs`、`simple_options.rs:250-300`），比 Codex 的 4 档 effort 与 Claude Code 的单一 token 上限更细。
- **成本与预算**：请求级输入分层计价、1h 缓存写 2x、缓存浪费（missed_cost/missed_tokens）分析、四维预算与专属停止原因（`cost.rs`、`budget.rs`、`session.rs:109-320`）。
- **服务端拒答回退**：Anthropic `allowedFallbackModels` → 请求 `fallbacks`（最多 3），两者均未提供同等的协议级回退能力（但缺用户可配链）。
- **扩展可注册 Provider**：`ProviderRegistration::Native` 让扩展新增 provider（llama.cpp），架构上比两家的封闭 provider 集合更开放。
- **离线模式**：`KIANA_OFFLINE` + 远程目录门控，Claude Code/Codex 均无显式离线语义。
