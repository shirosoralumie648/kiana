# WP01 配置单一真源：九层合并、Builtin 预填、类型化键全从合并结果读、settingsVersion 版本化迁移与回滚、$schema 发布

> 执行者：codex（gpt-6.2-sol）。除特别注明外，路径均相对 `/home/ctyun/code/kiana`。
> 动手前必读：`CLAUDE.md` 的硬约束 #1/#3/#4/#5/#6、`docs/COMMENT_STYLE.md`、`docs/guide/settings.md`。
> 本计划只允许改代码与本文档列出的 Markdown；不得用 `cargo fmt` 改文件（只能 `--check`）。

## 目标与范围（含明确不做的内容）

### 目标（可验收的终态）

1. **唯一解析入口**：`SettingsManager` 内部持有完整的九层 `ConfigLayers`（Builtin / System / Managed / Enterprise / User / Project / Local / CliFlag / Session），`ConfigLayers::resolve()` 产出的 `MergedConfig` 是有效配置的唯一真源。
2. **类型化键全部从合并结果读**：`get_settings()` 返回由 `MergedConfig::value()` 反序列化出的 `Settings`；Local 与三档管理员文件里的 `theme`、`defaultModel` 等键与 `permissions`、`hooks` 一样生效；逐键 `origins()` 与 `fingerprint()` 覆盖全部键。
3. **Builtin 预填**：Builtin 层由 `SettingsDefaults::to_settings()`（`crates/kiana-config/src/settings/defaults.rs:263`）填充并参与合并、指纹与 origins；Builtin 从不读盘。
4. **合并语义确定**：对象深合并、数组按 `array_merge_mode` 表、`null` 在该层删除该键、`defaultTools` 的 `+name`/`-name` 修饰符在层合并阶段解析。
5. **版本化迁移与回滚**：设置文件带 `settingsVersion`；读路径只做内存迁移、绝不写盘；应用启动显式调用迁移写回，写回前备份、写 `audit/config.jsonl`、可 `kiana config rollback` 按字节还原。
6. **`$schema` 发布**：仓库内提交 `schemas/settings.schema.json`，由代码内单一元数据表生成；测试强制提交物与生成器输出逐字节相等。
7. **写盘统一**：所有设置写回走原子写（temp + rename）并带 `settingsVersion`；选择性写回继续保留未知键与键序。

### 明确不做

- 不做 `--settings` / `--config key=value` / `--profile` 的 CLI 解析与 profile 叠加（WP02）。本包只提供 CliFlag/Session 层的 push/替换 API，并把现有 `apply_overrides` 改为走 CliFlag 层。
- 不做 `env` 键注入、环境变量清单统一（另立 WP）。
- 不做配置热加载 watcher、`ConfigChange` 钩子、运行期类型/未知键的 warning 诊断（WP03）。
- 不做权限策略的 lock / tighten-only / default 三分类与沙箱策略（WP04、WP08）；现有 `ManagedPolicy` 行为保持不变。
- 不做 doctor 的层视图（WP19）；不做 `/settings` 面板作用域扩展（WP15）。
- 不做 `kiana config get/set/list`，不把 `kiana config` 改名为 `kiana packages`（WP15）；本包只在 `config` 下新增 `rollback` / `backups` 子命令。
- 不做 auth.json 的版本化与回滚（明确排除，回滚命令必须拒绝 `--scope auth`）。
- 不做设计文档 §6.2 中 `shellPath → shell.path` 一类跨命名空间别名迁移（目标命名空间尚未实现，迁移会改变语义）。见开放问题 Q2。
- 不新增第三方依赖（包括 schemars、jsonschema）。schema 由手写元数据表生成，生成器只用 `kiana-json`。

## 现状（证据）

1. **两条互不汇合的管线**。`layers.rs` 模块文档自述：`SettingsManager` 只认识 global/project，"本模块是另一条只读的解析路径"（`crates/kiana-config/src/settings/layers.rs:3-5`）；九层结果的消费者只有权限、hooks、工作区根、指纹（`crates/kiana-session/src/agent_session/setup.rs:48-104`，`crates/kiana-session/src/agent_session/core_init.rs:190-200`、`:241-247`）。
2. **类型化键只有两个作用域**。`get_settings()` 读 `state.settings`（`crates/kiana-config/src/settings/mod.rs:1348-1351`），该快照由 `snapshot_global_locked` / `snapshot_project_locked` 用 `deep_merge_settings` 重算（`mod.rs:756-772`、`:674`）；`apply_overrides` 在快照上再叠一层（`mod.rs:1421`）。全仓 9 处重算点（`mod.rs:757、926、1273、1412、1423、1638、1668、1687、1811`），没有单一入口。
3. **Builtin / CliFlag / Session 从未有值**。`standard_path()` 对这三层返回 `None`（`layers.rs:154-166`）；Builtin 从不预填，CliFlag/Session 从不由 CLI/SDK push。
4. **`null` 目前是"覆盖"而不是"删除"**。`merge_value_into` 对非对象值执行 `*base = overlay.clone()`（`layers.rs:642-702`）；`setup.rs` 只能用 `sanitize_config_layer_value` 在合并前手工剔除 `permissions` 里的 `null`（`setup.rs:23-40`），这是补丁而不是语义。
5. **`defaultTools` 修饰符只在旧管线实现**。`deep_merge_settings` 对 `defaultTools` 特判 `+name`/`-name`（`mod.rs:674`），而层合并把 `defaultTools` 当普通 `ConcatDedup` 数组（`layers.rs:235`），两套语义不一致。
6. **元数据键今天参与合并**。`$schema` 是类型化字段（`crates/kiana-config/src/settings/schema.rs:840`、`:914`），被 `settings_layer_value` 序列化进 User/Project 层（`setup.rs:14-16`），因此高层文件的 `$schema` 会覆盖低层；`settingsVersion` / `profiles` 甚至不是已知键。
7. **迁移无版本、无备份、无回滚**。`migrations.rs` 只有固定顺序的四条迁移（`:75`），没有版本字段、备份或审计；`try_load_from_storage` 迁移后只改内存、从不写回（`mod.rs:3594-3631`）。
8. **写路径不统一**。`persist_scoped_settings` 走截断式 `with_lock`（`mod.rs:975`；`storage.rs:133` 的写实现在 `:180` 调 `write_utf8`），只有私有的 `commit_permissions`（`mod.rs:872`，内部在 `:901` 调 `with_lock_atomic`）及其异步包装（`mod.rs:1482`）走原子写（`storage.rs:188`）。`with_lock` 同时被读路径使用（`mod.rs:3605` 快照读取、`mod.rs:1319` 内存后端初始化），不能整体删除。
9. **schema 是 stub**。`schema.rs` 文件头说明运行期不做 schema 校验；`settings_schema_accepts` / `validate_settings_schema` 仅测试使用（`schema.rs:1029`、`:1046`）；仓库没有 `schemas/` 目录，也没有生成器 bin；`strict.rs` 的严格 schema 只用于 policy 源，`strict_settings_schema()`（`crates/kiana-config/src/settings/strict.rs:233-322`）从 59 个类型化键起步、一律 `FieldSchema::any()`，再手工补 `permissions`/`hooks`/`continuity`/`cron` 与 10 个 policy 键。
10. **CLI 现状**：没有 `--settings` / `--config` / `--profile`，且 `-c` 已是 `--continue`（`crates/kiana-coding-agent/src/cli/args.rs:374`）；`kiana config` 是资源启用/禁用 TUI（`crates/kiana-coding-agent/src/package_manager_cli.rs:2059`、`:2083`），入口在 `crates/kiana-coding-agent/src/app.rs:331`（`:315` 是 `handle_package_command`，`:324` 只是该调用的 `.await`）。
11. **会话侧会在测试里读宿主 `/etc/kiana`**：`load_session_config_layers` 直接用 `standard_path(cwd)`，且 User 层路径来自 `kiana_core::config::get_settings_path()`（`layers.rs:171-174`）。必须提供路径注入，否则新测试无法隔离宿主。
12. **测试基线**：`crates/kiana-config/tests/` 下 46 个文件，含 `config_layers.rs`、`settings_manager.rs`（78 个用例）、`settings_migrations.rs`；`crates/kiana-session/tests/` 有可复用的 `session_support` 与 `default_tools_setting.rs` 轻量装配。

## 可抄来源（表格：来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点）

> 按用户指示：许可/禁抄状态不影响采用，能抄就抄；下表如实记录来源实际许可文本。ClaudeCode 浅克隆中**没有 LICENSE 文件**（`package.json:6` 写的是 `SEE LICENSE IN LICENSE.md`，但该文件不存在）；codex 为 Apache-2.0（NOTICE：OpenAI Codex Copyright 2025，含 Ratatui MIT 派生代码）；gemini-cli 为 Apache-2.0；goose 为 Apache-2.0。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
| --- | --- | --- | --- | --- |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:645-796`（`loadSettingsFromDisk`） | 无 LICENSE 文件 | policy → user → project → local 逐层读盘，单文件解析失败只记错误、不中断整份配置 | 层序改九层；解析改 `kiana_json::js_parse::parse`；字段级问题进诊断，IO/语法错误进 `LayerLoadError` | `layers.rs:505 resolve` |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:529-547`（`mergeArrays`、`settingsMergeCustomizer`） | 无 LICENSE 文件 | 数组 concat + 去重；`undefined` 视为删除键 | 数组策略改用 `array_merge_mode` 表；`null`/缺失统一改为"该层删除" | `layers.rs:642 merge_value_into` |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:274-415`（作用域→路径映射）+ `:416-524`（`updateSettingsForSource`，写回后重置缓存） | 无 LICENSE 文件 | 作用域→文件映射；写回后清缓存重算 | 只抄映射与"写后重算"；写入走 `with_lock_atomic` + 选择性字段合并 | `settings/mod.rs` 的 `SettingsPaths` 与 `ManagerState` 重算 |
| `reference_project/ClaudeCode/src/utils/settings/settings.ts:812-868`（`getInitialSettings`、`getSettingsWithSources`、`getSettingsWithErrors`） | 无 LICENSE 文件 | 向调用方返回生效配置 + 各来源原始 settings（`sources: [{source, settings}]`）与按来源分组的加载错误；**不是**逐键 origin | 只抄"来源与错误同源暴露"的形状；逐键来源用我们已有的 `origins()`，并补齐元数据键过滤 | `layers.rs:583-630`、`settings/mod.rs` |
| `reference_project/gemini-cli/packages/cli/src/config/settings.ts:250-291`（`getDefaultsFromSchema`、`mergeSettings`） | Apache-2.0 | 由 schema 默认值生成最低层，再按层合并 | 方向反转：Rust 的 `SETTINGS_DEFAULTS` 是默认值唯一源，schema 生成器反向输出 `default`；Builtin 层由同一份值构造 | `defaults.rs`、`settings/schema_meta.rs`（新） |
| `reference_project/gemini-cli/packages/cli/src/config/settings.ts:1640-1917`（`_doLoadSettings`；`:813-821` 的 `loadSettings` 只是缓存包装）+ `:328-453`（`LoadedSettings` 构造与 `computeMergedSettings`） | Apache-2.0 | schema 默认值作为最低层参与合并，顺序为 schemaDefaults → systemDefaults → user → workspace → system（最后 system 再覆盖一次） | 只抄"默认值作为最低层参与合并、来源可解释、合并顺序显式化"；层序用 Kiana 九层，不引入 Gemini 的 system 二次覆盖 | `layers.rs` |
| `reference_project/gemini-cli/packages/cli/src/config/settings.ts:1919-2181`（`migrateDeprecatedSettings`；下一个函数 `saveSettings` 在 `:2183`） | Apache-2.0 | 旧键→规范键的**纯内存**迁移，返回是否有变更；该函数不备份、不写盘 | 迁移函数保持纯函数；`settingsVersion` 链、备份、audit、回滚全部自写（参考实现没有这些） | `settings/versioning.rs`（新） |
| `reference_project/codex/codex-rs/config/src/config_layer_source.rs:9-130` | Apache-2.0 | 层枚举、`precedence`、`ConfigLayerMetadata { name, version }` | 已有等价枚举；补 `ConfigPaths` 注入与层 metadata 版本 | `layers.rs:70-206` |
| `reference_project/codex/codex-rs/config/src/fingerprint.rs:56-68`（`version_for_toml`） | Apache-2.0 | canonical JSON 的 sha256 作为层版本 | 已有 `canonical_json`/`layer_fingerprint`；把 Builtin 纳入，并规范化数字格式 | `layers.rs:754-810` |
| `reference_project/codex/codex-rs/config/src/merge.rs:57-140` + `key_aliases.rs` | Apache-2.0 | 深合并；别名归一化（`normalize_key_aliases`） | 别名读取表与 v1 迁移共用一张表；规范键存在时别名忽略 | `settings/versioning.rs`、`settings/schema.rs` |
| `reference_project/codex/codex-rs/config/src/overrides.rs:9-60` + `loader/mod.rs:590-620` | Apache-2.0 | 构造 CLI 覆盖层；按 precedence 插入层 | 直接对应 `set_cli_overrides` / `push_session_layer` 与 `insert_layer_by_precedence` | `layers.rs`、`settings/mod.rs` |
| `reference_project/codex/codex-rs/config/src/schema.rs:315-328`（`config_schema_json`、`write_config_schema`）+ `config-schema/src/main.rs` | Apache-2.0 | 由类型生成 JSON Schema，`--out` 写文件 | 不引入 schemars：用 `schema_meta.rs` 元数据表生成；输出经 `kiana_json::stringify` + `sort_js_keys` | `crates/kiana-config/src/bin/settings_schema.rs`（新） |
| `reference_project/codex/codex-rs/config/src/strict_config.rs:30-148`（`config_error_from_ignored_toml_fields`、`ignored_toml_value_fields`、`validate_toml_value`）+ `diagnostics.rs:303`（`text_range_from_span`，1 基行列） | Apache-2.0 | 未知字段诊断、span→行列 | 已有 `StrictDiagnostic`/`LayerLoadMode`；补元数据驱动的类型诊断 | `strict.rs`（仅接收新元数据表） |
| `reference_project/codex/codex-rs/config/src/requirements_layers/stack.rs:87-130`（`compose_requirements`）+ `:440-480`（`composition_conflict`，冲突文案在 `:69`） | Apache-2.0 | 多来源需求合并并记录冲突 | 不抄策略分类；只抄"冲突不静默、随指纹记录"这一点，`ManagedPolicy` 保持现状 | `layers.rs`（不改策略语义） |
| `reference_project/goose/crates/goose/src/config/base.rs:121-125`（`config_paths` 文档）、`:320-351`（`merge_config_values`）、`:506-553`（`load_write_config` 写路径 / `load` 读路径）、`:639`（`save_values`） | Apache-2.0 | 有序多文件层叠（后项优先、最后一项是写入目标）；读路径先合并再跑**非破坏性**迁移，写路径先做破坏性迁移再保存 | 层栈语义已被 `layers.rs` 覆盖；只抄"读路径只跑非破坏迁移、写路径才做破坏迁移"的两分法与"最后一项是写目标"的约定，分别对应 `try_load_from_storage` 与 `migrate_files` | `settings/versioning.rs`、`layers.rs` |
| `reference_project/goose/crates/goose/src/config/migrations.rs:11-23`（`run_migrations` / `run_read_migrations`） | Apache-2.0 | `run_read_migrations` 文档明确"只跑适合内存读路径的非破坏性迁移" | AC12/AC13 的直接依据：纯函数迁移只用于读，写回由显式入口触发 | `settings/versioning.rs`（新） |

## 验收条件

> 每条 AC 的"验证"命令都在仓库根执行。新测试文件一律由本包创建。所有测试必须使用临时目录 + `ConfigPaths` 注入，禁止读宿主 `/etc/kiana` 或 `~/.kiana`。

### WP01-AC01 Local 层类型化键生效（正例）

- 场景：临时 `agentDir` + 临时 cwd；User `theme=light`，Project `theme=light`、`defaultModel=project-model`，Local `theme=dark`、`defaultModel=local-model`、`permissions.mode=accept-edits`；项目受信。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(local_scope_typed_keys_are_effective)'`
- 通过判据：
  - `manager.get_settings().theme == Some("dark".into())` 且 `manager.get_settings().default_model == Some("local-model".into())`；
  - `manager.resolved().origin("theme") == Some(ConfigLayerSource::Local)`；
  - `resolved().value()["permissions"]["mode"] == "accept-edits"`；
  - `resolved().layer_fingerprints()` 中 Local 的指纹等于 `ConfigLayer::new(ConfigLayerSource::Local, <Local 文件迁移后的值>).fingerprint()`。

### WP01-AC02 未受信项目：Project/Local 不生效且拒绝写入（负例）

- 场景：同一 cwd，`project_trusted=false`；Project 写 `theme=dark`、`permissions.mode=bypassPermissions`，Local 同理；User `theme=light`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(untrusted_project_ignores_project_and_local_layers)'`
- 通过判据：
  - `get_settings().theme == Some("light")`；`resolved().value()["permissions"]["mode"] != "bypassPermissions"`；
  - `resolved().origin("theme") == Some(ConfigLayerSource::User)`，且 `origins()` 中不存在值为 `Project`/`Local` 的条目；
  - 公开的项目写 API `update_project_permissions`（内部经私有 `mutate_project_and_save`）返回 `PROJECT_NOT_TRUSTED_WRITE_MESSAGE`；本包不为 Local 引入 setter 写 API，所有 setter 只写 Global，调用后 Local 文件不得被创建或修改（迁移写回与回滚的整文件字节写回不属于 setter，见 AC13/AC15）；
  - 两个文件的 sha256 与调用前相同（字节不变）。

### WP01-AC03 三档管理员文件喂给类型化键（正例 + 优先级）

- 场景：临时 `ConfigPaths` 下 System=`defaultModel=s, theme=system`、Managed=`defaultModel=m`、Enterprise=`defaultModel=e, theme=enterprise`；User 先空、后写 `defaultModel=user`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(policy_layers_feed_typed_keys_in_precedence_order)'`
- 通过判据：
  - User 空时 `get_settings().default_model == Some("e")`、`theme == Some("enterprise")`、`origin("defaultModel") == Some(ConfigLayerSource::Enterprise)`；
  - 写入 User 后 `default_model == Some("user")`、origin 为 User；
  - `permissions.mode=bypassPermissions` + `disableBypassPermissionsMode=true` 时仍被 `ManagedPolicy` 拦截；直接复用 `crates/kiana-config/tests/config_layers.rs:131` 的 `managed_policy_cannot_be_overridden_by_project` 断言（文件与测试名固定）。

### WP01-AC04 Builtin 预填、指纹稳定、不依赖宿主

- 场景：全空临时环境（无任何层文件），分别在两个不同临时 cwd 解析两次。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(builtin_layer_is_prefilled_and_fingerprint_stable)'`
- 通过判据：
  - `layer_fingerprints()[0].source == Builtin` 且该层 `path.is_none()`；
  - `resolved().value()["compaction"]["enabled"] == true`、`origin("compaction.enabled") == Some(Builtin)`；
  - 两次 `fingerprint()` 相同，两个 cwd 的 `fingerprint()` 也相同；
  - 新增 `pub fn ConfigLayer::fingerprint(&self) -> String`；测试用 `ConfigLayer::new(ConfigLayerSource::Builtin, builtin_value()).fingerprint()` 与 `layer_fingerprints()[0].fingerprint` 相等（不写死哈希）；
  - 四个 `ConfigPaths` 路径均指向不存在的文件时，`resolved().value()` 仍等于 `SettingsDefaults::to_settings()` 经 kiana-json 归一化后的对象（Builtin 不读盘）；测试不得修改 `HOME`/`KIANA_CODING_AGENT_DIR`（进程级环境变量会污染同二进制内其他用例），路径隔离一律靠 `ConfigPaths` 注入。

### WP01-AC05 全部类型化键与输入键（今 59/61 个）来自合并结果

- 场景：以 `Settings::known_keys()` ∪ `SettingsInput::known_keys()`（今 59/61 个，不写死数量）去掉 `$schema` 后的键集为唯一真源，逐键在 Local 层构造合法值，断言读取生效且 origin 为 Local。`$schema` 单独一行（写在 User 文件，不写 Local）：断言 `get_global_settings().schema` 读到 User 值、`resolved()` 与 `origins()` 中没有 `$schema`（元数据语义见 AC06）。另加 4 条 raw 键断言（`permissions`、`hooks`、`cron`、`continuity`），不参与下面的类型化表集合比较。两个只存在于 `SettingsInput` 的 legacy 键 `queueMode`/`websockets` 在行内断言迁移后的规范字段（`steeringMode`/`transport`）拿到 Local 值且 origin 为 Local，并对原键路径断言不再单独存在。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(all_typed_keys_come_from_merged_layers)'`
- 通过判据：
  - 类型化 `(key, local value, getter)` 表键集合排序后与 `Settings::known_keys()` ∪ `SettingsInput::known_keys()` 去掉 `$schema` **完全相等**（多一个少一个都失败）；表覆盖全部类型化键，含上述两个 legacy 行的迁移断言；`$schema` 行与 4 条 raw 键断言在测试内单独列出；
  - 每个类型化行断言 `get_settings()` 对应字段为 Local 值且 `origin(key) == Local`；`$schema` 行断言作用域视图保留、有效视图与 origins 均无该键；raw 键断言 `resolved().value()` 中为 Local 值且 `origin("permissions") == Local`（其余三条同法）；
  - 无 `todo!()`、无 `#[ignore]`、无跳过分支；
  - 对"只写旧键"的输入，既有 4 条 legacy 迁移输出只以规范键出现（`steeringMode`、`transport`、`skills` 数组、`retry.provider.maxRetryDelayMs`）；旧键（`queueMode`、`websockets`、对象形态的 `skills`、`retry.maxDelayMs`）不出现在有效值/`origins()` 中。

### WP01-AC06 元数据键不参与合并、按作用域保留（负例）

- 场景：项目受信；各层写不同的 `$schema` / `settingsVersion` / `profiles`；Local 写 `"$schema": "x"`；同时 User 文件写 `"$schema": "https://example/user.json"`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(metadata_keys_never_enter_effective_config)'`
- 通过判据：
  - `resolved().value()` 与 `origins()` 中不存在 `$schema`、`settingsVersion`、`profiles` 及其任何子路径；
  - `get_global_settings().schema == Some("https://example/user.json")`（作用域视图保留）；
  - 对 User 做一次 setter 写回后，文件仍是原 `$schema`，且不含从其他层抄来的值。

### WP01-AC07 `null` 在该层删除该键

- 场景：User `{"http":{"proxy":"p"},"theme":"light","permissions":{"deny":["a"]},"defaultTools":["read"]}`；Local `{"http":{"proxy":null},"theme":null,"permissions":{"deny":null},"defaultTools":null}`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(null_deletes_key_at_layer)'`
- 通过判据：
  - 有效值 `http.proxy == "p"`、`theme == "light"`、`permissions.deny == ["a"]`、`defaultTools == ["read"]`（全部露出低层值）；
  - `origin("http.proxy") == Some(ConfigLayerSource::User)`；
  - 读路径不写盘：解析后 Local 文件字节不变（`null` 仍留在文件中）；`null` 的删除只体现在有效配置与显式迁移输出（AC12/AC13）；
  - 本切片只判定语义；`sanitize_config_layer_value` 的调用点在 S3 删除、函数本体在 S4 随 `load_session_config_layers` 删除，最终由 AC11 的 `grep` 断言兜底（原 `permissions.mode: null` 用例语义由通用删除覆盖）。

### WP01-AC08 `defaultTools` 修饰符跨层解析

- 场景：User `defaultTools=["read","bash"]`，Project `["+edit","-bash"]`，Local `["+grep"]`；另例 Local 写非法值 `[1]`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(default_tools_modifiers_apply_across_layers)'`
- 通过判据：
  - 有效值等于 `["read","edit","grep"]`（顺序按层、去重）；
  - `origin("defaultTools") == Local`；
  - 非法值整体替换低层，原值保留在 `Settings::extra`（`settings.raw("defaultTools") == Some(json!([1]))`），不 panic；
  - 合法与非法混合时沿用既有 `merge_default_tools_raw` 规则（非全字符串则整体替换）。

### WP01-AC09 CliFlag/Session 层进入合并与指纹

- 场景：`set_cli_overrides({"theme":"cli","permissions":{"mode":"plan"}})`；`push_session_layer({"theme":"session","defaultModel":"session-model"})`；随后 `clear_cli_overrides()`，再 `clear_session_layers()`。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(cli_flag_and_session_layers_override_files)'`
- 通过判据：
  - 设置后 `theme == "session"`（Session 最高）、`origin("theme") == Some(ConfigLayerSource::Session)`、`default_model == Some("session-model")`；
  - 两次状态 `fingerprint()` 不同，且 `layer_fingerprints()` 含 CliFlag/Session 条目（无文件路径）；
  - `clear_cli_overrides()` 后 theme 仍为 `"session"`（Session 未清），`permissions.mode` 回落到文件值；`clear_session_layers()` 后 theme 回到 Local/User 值，`fingerprint()` 等于设置前；
  - 现有 `apply_overrides(Settings)` 的 model/provider/theme 行为等价（新测试 + `settings_manager.rs` 原用例全绿）。

### WP01-AC10 v0 有效配置回归 golden（兼容）

- 场景：`crates/kiana-config/tests/fixtures/settings/v0_effective_baseline/` 下 8 组 fixture（空、User+Project、未知键、类型错值、数组、defaultTools 修饰符、顶层数组文件、legacy 键）。golden 由**改造前**的 `get_settings()` 输出生成，生成器只写缺失文件、绝不覆盖（`#[ignore]`，CI 不跑）。
- 验证：`cargo nextest run -p kiana-config --test config_single_source -E 'test(v0_effective_matches_baseline)'`
- 通过判据：
  - 逐路径比较解析后的 JSON；所有差异路径必须满足"baseline 缺失、actual 有值、且 `origin(path) == Builtin`"，且这些路径 ⊆ `SettingsDefaults::to_settings()` 的 32 个顶层键展开后的路径集合；
  - 任何同路径值变化、或非 Builtin 路径的新增/删除，测试失败并打印路径；
  - fixture 不包含 `null` 值与 `$schema`（分别由 AC07/AC06 覆盖），避免与有意语义变更混淆。

### WP01-AC11 会话消费同一份合并结果（单一真源）

- 场景：用 `session_support` 的轻量装配创建会话，显式传入 `SettingsManager`（`create_with_config_paths` + 临时 `ConfigPaths`），User `theme=a`、Local `theme=b`、管理员文件 `defaultModel=m`。
- 验证：`cargo nextest run -p kiana-session --test config_single_source -E 'test(session_config_is_the_manager_resolution)'`
- 通过判据：
  - `session.settings_config_fingerprint() == manager.resolved().fingerprint()`；
  - `session.settings_config_origin("theme") == Some(ConfigLayerSource::Local)`；
  - 会话 permissions 的 `mode` 与 `manager.resolved().value()["permissions"]["mode"]` 相等；
  - `crates/kiana-session/src/agent_session/setup.rs` 中不再存在第二套层组装：`load_session_config_layers`、`settings_layer_value`、`sanitize_config_layer_value` 三个符号已删除（`grep -rn` 为空），Core 只调用 `settings_manager.resolved()`。

### WP01-AC12 v0→v1 迁移 golden（版本化迁移）

- 场景：`crates/kiana-config/tests/fixtures/settings/versioning/` 下逐用例 `*.input.json` + `*.expected.json`：无版本、显式 `settingsVersion:0`、四条 legacy 键、含 `null` 值、未知键、`$schema` 存在。顶层数组/标量不属于本 golden（数组沿用既有 spread 语义、必须继续可加载，见 AC21；标量是错误输入，见 AC14）。
- 验证：`cargo nextest run -p kiana-config --test settings_versioning -E 'test(v0_to_v1_migration_matches_golden_bytes)'`
- 通过判据：
  - 每个 `.expected.json` 与迁移函数输出**逐字节相等**（`kiana_json::stringify_pretty(&output, 2)` + 结尾换行；`stringify` 不带缩进，不能用于本判据）；
  - 输出含 `"settingsVersion": 1`，位置固定为对象第一个键；
  - `null` 键被删除；未知键原样保留且相对顺序不变；legacy 迁移写规范键并**删除旧键**，逐条与 `crates/kiana-config/src/settings/migrations.rs` 今天的条件一致：`queueMode`→`steeringMode`（仅当 `steeringMode` 缺失：插入后 `shift_remove` 旧键；两键都存在时提前返回、保留 `queueMode`）、`websockets`→`transport`（仅布尔值；已存在 `transport` 时提前返回且不动旧键；否则插入后删除旧键）、`skills` 对象→数组（可能带上 `enableSkillCommands`）、`retry.maxDelayMs`→`retry.provider.maxRetryDelayMs`（仅当旧值是数字且目标缺失/为 `null` 时复制，旧键始终删除）；除上述键外其余键及其相对顺序不变（实现可用"先复制到新 Map 并按目标顺序重写"的方式满足 `settingsVersion` 首位要求）；
  - 输入已是 v1 时纯函数不再改动值（返回 `MigrationOutcome::Unchanged`）；文件层不写盘由 AC13 覆盖。

### WP01-AC13 迁移幂等、备份、审计

- 场景：临时 User 文件 v0 + 临时 agentDir。子用例 A：连续调用 `migrate_files` 3 次（第 1 次真实迁移）。子用例 B：把文件内容依次写回 4 份不同的 v0 原文，各迁移一次（4 次真实迁移）。子用例 C：headless/SDK 路径只构造 manager 并读取，不调用 `migrate_files`。
- 验证：`cargo nextest run -p kiana-config --test settings_versioning -E 'test(migration_is_idempotent_with_backups_and_audit)'`
- 通过判据：
  - A 第 1 次：在被迁移文件同目录生成 `<file>.bak.v0.<YYYYMMDDTHHMMSSmmmZ>[-n]`（毫秒时间戳 + 冲突时递增后缀，避免 4 次快速迁移落在同一秒），字节等于迁移前原文，权限 0600；
  - A 第 2/3 次：文件字节与 mtime 不变，不新增备份，不新增 audit 行；
  - B：每次真实迁移各产生 1 份备份，第 4 次后备份总数为 3（最旧被裁剪）；
  - `<agentDir>/audit/config.jsonl` 每次真实写回用 `kiana_json::stringify` 追加 1 行（测试可用 `serde_json::from_str` 解析校验，仅测试侧读取；落盘一律经 kiana-json），字段为 `{ts, action:"migrate", scope, path, fromVersion, toVersion, backup, sha256Before, sha256After}`，且不含任何设置值；
  - C：headless/SDK 路径（不调用 `migrate_files`）不产生备份、不改写文件、不写 audit；`migrate_files` 是唯一迁移写回入口，doctor 与 SDK 不调用它；
  - 迁移前后 `get_settings()` 语义不变（除 `settingsVersion`/`null` 删除）。

### WP01-AC14 解析失败与更高版本：绝不破坏文件（负例）

- 场景 A：文件为非法 JSON / 顶层标量 / `settingsVersion` 为非整数。场景 B：`settingsVersion: 2`（当前实现版本为 1）。场景 C：policy 文件版本为 2。顶层数组不在此列：它今天按 spread 语义可加载，必须继续可加载（见 AC21）。
- 验证：`cargo nextest run -p kiana-config --test settings_versioning -E 'test(bad_or_newer_files_are_never_rewritten)'`
- 通过判据：
  - A：`migrate_files` 返回 Err，文件字节与 mtime 不变，无备份、无 audit；`manager.get_settings()` 不 panic，错误可从 `drain_errors()` 读到且 `path` 指向该文件；
  - B：读取成功（有效值可用）但写路径被拒绝：所有返回 `Result` 的写 API（`update_global_permissions`、`update_project_permissions`、`commit_permissions`）返回 `SettingsValueError`，message 含 `settings_version_too_new`；void setter 不改变内存，错误可经 `drain_errors()` 读到；`migrate_files` 不写盘；
  - C：`ConfigLayers::resolve()`（签名改为 `Result<MergedConfig, ConfigLayersError>`；层栈注入临时 `ConfigPaths`）返回 `Err(ConfigLayersError::PolicyVersionTooNew { path, found, supported })`；manager 通过 `resolve_error()` 暴露该错误，文件字节不变；`create_agent_session` 的 fail-closed 断言放在 `crates/kiana-session/tests/config_single_source.rs`（kiana-config 不能调用它）。

### WP01-AC15 回滚按字节还原、冲突拒绝、auth 排除

- 场景：迁移后存在 v0 备份；分别测试未改动、迁移后手改、`--force`、`--to 0`、`--to 9`、`--scope auth`、`backups` 列表。
- 验证：`cargo nextest run -p kiana-coding-agent --test config_rollback_cli -E 'test(rollback_)'`
- 通过判据：
  - 未改动：`handle_settings_config_command` 返回 exit 0，文件 sha256 等于迁移前原文，audit 追加 `action:"rollback"`；
  - 手改后：无 `--force` 返回 exit 2，stdout/stderr 含 `changed since migration` 与两个 sha256，文件不变；
  - `--force` 返回 exit 0 并还原；
  - `--to 0` 选中版本号匹配的最新一份 v0 备份；`--to 9` 返回 exit 3 且列出可用版本；
  - `--scope auth` 返回 exit 3，`auth.json` 的 mtime/sha256 不变；`backups --scope user` 以 JSON 行列出备份（`{version, path, createdAt, sha256}`）。

### WP01-AC16 写盘统一原子、选择性保留、版本盖章、冲突中止

- 场景：在 `tests/settings_write_path.rs` 内自定义记录型 `SettingsStorage` 替身（参照 `tests/settings_manager.rs:2055` 的 `RecordingStorage`，同时 override `with_lock`/`with_lock_atomic` 分别计数）；User 文件含未知键与固定键序；新文件；写前文件被外部改动。
- 验证：`cargo nextest run -p kiana-config --test settings_write_path -E 'test(write_)'`
- 通过判据：
  - 文件后端上所有 setter/persist 路径只经 `with_lock_atomic`（调用次数 ≥1）；`with_lock` 只被读路径以 `Ok(None)` 调用，从未返回 `Some`（即没有截断写）；`commit_permissions` 行为不变；
  - 失败注入（rename 前返回 Err）：原文件字节不变，错误上抛；
  - 选择性写回后未知键仍在、相对键序不变；同步更新 `tests/fixtures/settings/persist_golden.json` 的 `expectedGlobal`/`expectedProject`，在首键前加入 `"settingsVersion": 1`（v0→v1 有意的落盘格式变更，PR 说明逐条列出），`settings_manager_bug.rs::persist_golden_fixture_matches_typescript_bytes` 与 `settings_migrations.rs::applies_migrations_when_persisting_and_keeps_key_order` 全绿；
  - 新建文件内容含 `"settingsVersion": 1` 且为第一个键；已有 v1 文件写回不重复插入；
  - 写前文件 sha256 与期望不符时返回冲突错误，原文件不变；实现不修改 `SettingsStorage` trait 签名：在 `with_lock_atomic` 回调内读取 `current` 并比对调用方传入的期望 sha256，不匹配即返回 `Err`（`commit_permissions` 保留既有 expected 对象比较）。

### WP01-AC17 崩溃与取消安全

- 场景 A：测试替身在 `with_lock_atomic` 回调返回 Err（等价于 rename 前进程失败），不依赖文件系统权限。场景 B：文件旁存在崩溃遗留的随机名临时文件（`tempfile::NamedTempFile::new_in` 生成的 `.tmpXXXXXX` 形态）。场景 C：迁移入口传入已取消的 `CancellationToken`。
- 验证：`cargo nextest run -p kiana-config --test settings_write_path -E 'test(crash_and_cancel_)'`
- 通过判据：
  - A：写失败后原文件字节不变，临时文件不存在，错误上抛；后续读仍成功；
  - B：残留临时文件被加载器忽略（有效值与无残留时相同），且不会被自动删除；
  - C：`migrate_files(&cancel)` 在取消后不写文件、不建备份、不写 audit，返回 `Err(MigrationError::Cancelled)`（新增 `MigrationError` 枚举：`Io`、`Parse`、`VersionTooNew`、`Cancelled`；`migrate_files` 返回 `Result<Vec<MigrationReport>, MigrationError>`）；
  - 超时不适用：迁移是同步本地文件操作，不设超时语义；"进程被 kill -9"不在测试中真实执行，由 A（写前失败）+ B（残留临时文件）等价覆盖：`persist` 是原子替换，只可能留下随机名临时文件；
  - 迁移/回滚的 `CancellationToken` 检查点位于：加锁前、备份后 rename 前、audit 追加前（代码审查项，测试覆盖前两个可观测点）。

### WP01-AC18 提交的 schema 与生成器输出逐字节相等

- 场景：仓库提交 `schemas/settings.schema.json`；`crates/kiana-config/Cargo.toml` 显式声明 `[[bin]] name = "kiana-settings-schema", path = "src/bin/settings_schema.rs"`；生成器 `cargo run -p kiana-config --bin kiana-settings-schema -- --out <tmp>`。
- 验证：`cargo nextest run -p kiana-config --test settings_schema_publish -E 'test(committed_schema_equals_generated)'`
- 通过判据：
  - `include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/settings.schema.json"))` 与生成器输出逐字节相等，且以单个换行结尾；
  - `$schema == "https://json-schema.org/draft/2020-12/schema"`；顶层 `type == "object"`；`additionalProperties == true`（未知键今天合法）；
  - 输出经 `kiana_json::stringify` + `sort_js_keys`，同一输入重复生成字节相同；
  - 生成器不联网、不新增依赖，且 `cargo check -p kiana-config` 默认构建即包含该 bin。

### WP01-AC19 schema 覆盖全部键、默认值与 Builtin 一致

- 场景：以 `SettingsInput::known_keys()`（61 个，含 `$schema` 与 legacy `queueMode`/`websockets`）∪ raw 白名单（`permissions`、`hooks`、`cron`、`continuity`）∪ 另两个元数据键（`settingsVersion`、`profiles`）∪ 10 个 policy 键（6 个 disable 开关拼写 + `allowedMcpServers`/`allowed_mcp_servers`/`deniedMcpServers`/`denied_mcp_servers`）为唯一真源；`Settings::known_keys()` 必须是其子集。
- 验证：`cargo nextest run -p kiana-config --test settings_schema_publish -E 'test(schema_covers_)'`
- 通过判据：
  - `properties` 键集合等于上述并集（双向相等，无孤儿、无缺失）；`Settings::known_keys()` 为子集（少的 2 个是迁移删除的 `queueMode`/`websockets`）；
  - 每个带默认值的 schema 属性，其 `default` 深等于 `SettingsDefaults::to_settings()`（`crates/kiana-config/src/settings/defaults.rs:263`）同路径值（遍历自动比对，不手写期望）；Q1 未决前 schema 只描述静态默认值，不含 A 类 env 注入；
  - 12 个代表键的 `type`/`enum` 与 `tests/fixtures/settings/schema_key_expectations.json` 一致：`theme`、`transport`、`compaction.enabled`、`compaction.reserveTokens`、`retry.maxRetries`、`terminal.showImages`、`enabledModels`、`defaultTools`、`thinkingBudgets`、`permissions.mode`、`$schema`、`settingsVersion`；
  - `settingsVersion` 为 `integer` 且 `minimum: 0`；`profiles` 为 `object` 且 `additionalProperties: {type: "object"}`。

### WP01-AC20 严格 schema 接受新元数据键且与生成器同源

- 场景：policy 文件含 `settingsVersion:1` 与 `profiles:{}`；用户文件含未知键。
- 验证：`cargo nextest run -p kiana-config --test settings_schema_publish -E 'test(strict_schema_)'`
- 通过判据：
  - `strict_settings_schema()` 的顶层字段集合 == schema `properties` 集合（同源；两边都由 `schema_meta.rs` 的同一张表生成，集合定义见 AC19）；
  - `parse_strict_settings` 接受含 `settingsVersion`/`profiles`/`$schema` 的 policy 文件，不报 unknown-field；
  - 用户层（Lenient）含任意未知键仍加载成功，未知键进 `extra` 且写回保留；
  - 既有 `config_schemas.rs` 全部用例通过。

### WP01-AC21 旧数据兼容（兼容）

- 场景：新建 `crates/kiana-config/tests/fixtures/settings/legacy_v0/`，按 `docs/guide/settings.md` 的文件形态造 4 份 v0 文件（无 `settingsVersion`；一份含四条 legacy 键；一份含未知键；一份为顶层数组）；另加现有 `tests/fixtures/settings/persist_golden.json` 中所有 `initial`/`project` 字符串（仓库里目前唯一现存的 v0 settings 夹具）。
- 验证：`cargo nextest run -p kiana-config -p kiana-session -E 'test(legacy_)'`
- 通过判据：
  - 新建的四份 v0 夹具加载不报错，且各自 `get_settings()` 与同目录提交的 `.expected_effective.json` 逐路径相等（期望值按改造前 `deep_merge_settings` + `SETTINGS_DEFAULTS` 语义生成；与旧行为相比只允许 AC10 所述的 Builtin 新增路径差异）；
  - `persist_golden.json` 的每个 `initial`/`project` 字段原样作为文件内容加载不报错；
  - 既有 `settings_migrations`、`settings_manager`、`settings_permissions`、`project_trust` 四个测试二进制全绿（其全量运行由 AC22 覆盖；若期望值因 Builtin 预填或 `settingsVersion` 变化，只允许改期望值并在 PR 说明中逐条列出，不得删除用例或放宽断言）；
  - 会话夹具（`crates/kiana-session/tests/session_support` 使用的最小配置）无 `settingsVersion` 也能创建会话。

### WP01-AC22 DoD（全部 AC 通过 + 门禁）

- 验证（依次执行）：
  - `cargo nextest run -p kiana-config --test config_single_source`
  - `cargo nextest run -p kiana-config --test settings_versioning`
  - `cargo nextest run -p kiana-config --test settings_write_path`
  - `cargo nextest run -p kiana-config --test settings_schema_publish`
  - `cargo nextest run -p kiana-session --test config_single_source`
  - `cargo nextest run -p kiana-coding-agent --test config_rollback_cli`
  - `cargo nextest run -p kiana-config -p kiana-session -p kiana-coding-agent`
  - `cargo clippy -p kiana-config -p kiana-session -p kiana-coding-agent --all-targets`
  - `cargo fmt --check -p kiana-config -p kiana-session -p kiana-coding-agent`（只校验）
  - `cargo run -p kiana-config --bin kiana-settings-schema -- --out /tmp/settings.schema.json && cmp /tmp/settings.schema.json schemas/settings.schema.json`
- 通过判据：
  - 上述命令全部 exit 0；无 `*.snap.new` 残留；clippy 相对基线无新增 warning（PR 中附基线命令输出）。
  - 文档更新：`docs/guide/settings.md` 修正“Local 层只对 permissions/hooks 生效、类型化键不读”的过时表述（现第 53、62、98、454-455、467 行；另核对第 464 行的会话时序描述），新增“层序与唯一真源”“settingsVersion 与迁移/回滚”“`$schema` 与编辑器补全”三节，并给出 `kiana config rollback` 用法。
  - `ARCHITECTURE.md`：§4.3 若无变化则不改；附录 A 无新增依赖（本包零新依赖），若实现中引入任何依赖，视为违反本计划并需先获用户批准。
  - 除本计划列出的文件外，`git status` 不得出现其他改动；不得修改 `CLAUDE.md`、`reference_project/`、`docs/implementation/`。

## 任务切片

> 每个切片 ≤2 天，按序执行；每个切片结束时仓库必须能编译、相关测试可运行。前置切片未完成不得开始后继切片（S5/S8 可与 S2-S4 并行，但同一执行者建议串行）。

### S1 层栈骨架、路径注入、Builtin 预填、v0 基线（2 天）

- 前置：无。
- 目标：
  1. 新增 `ConfigPaths { system_dir, managed_settings, enterprise_settings, user_settings }`（默认值：Unix `/etc/kiana`、`%ProgramData%\kiana`、`get_settings_path()`），`ConfigLayerSource::standard_path_with(&ConfigPaths, cwd)`；`standard_path` 保留为 host 默认的薄封装。
  2. `ConfigLayers::with_paths`；新增 `SettingsManager::create_with_config_paths(cwd, agent_dir, options, &ConfigPaths)`（`SettingsManagerCreateOptions` 保持仅 `project_trusted` 一个字段，避免改动全仓约 20 处结构体字面量）；`SettingsPaths` 增加 `local`；新构造函数用 `ConfigPaths` 填好 global/project/local 路径。
  3. `try_load_from_storage` 返回 `ScopeSnapshot { raw: Value, typed: Settings, original_bytes, version }`（raw 为迁移后的内存值；original_bytes 供备份/回滚）。`ManagerState` 保存 global/project 两份 snapshot；`get_global_settings`/`get_project_settings` 仍返回各自作用域类型化视图。
  4. `SettingsManager` 内部持有 `ConfigLayers`：Builtin（`SettingsDefaults` 经 kiana-json 归一化）、User/Project（raw snapshot）、CliFlag/Session（空）；`ManagerState.resolved: Arc<MergedConfig>` 与 `state.settings = merged.to_settings()`；所有重算点收敛到 `rebuild_effective()`。
  5. `ConfigLayers::resolve()` 改为 `Result<MergedConfig, ConfigLayersError>`（新增 `PolicyVersionTooNew { path, found, supported }`，S1 只定义 variant、S5 在 policy 加载处产生）；删除 `merge()`（全仓无调用点，`tests/config_layers.rs` 也只调 `resolve()`）；`ManagerState` 记录 `resolve_error`，提供 `pub fn resolved(&self) -> Arc<MergedConfig>` 与 `pub fn resolve_error(&self) -> Option<&ConfigLayersError>`；新增 `pub fn ConfigLayer::fingerprint(&self) -> String`（封装现有私有 `layer_fingerprint`，`layers.rs:799`）；`pub fn push_session_layer(value)` / `clear_session_layers()`；`pub fn set_cli_overrides(value)` / `clear_cli_overrides()`，`set_cli_overrides` 采用"同 source 层已存在则原地替换、否则按 `insert_layer_by_precedence` 插入"语义（Session 层同法，避免重复 push 产生重复层）。resolve 失败时 manager 保留最后一次成功的 `MergedConfig`（初始为空对象），所有返回 `Result` 的写 API 返回错误，void setter 不改变内存并经 `drain_errors()` 暴露。
  6. 构造有效视图时剥离 `$schema`/`settingsVersion`/`profiles`（顶层键，只从 `MergedConfig::value()`/`origins()` 中消失；各作用域 snapshot 与 `get_global_settings()` 保留原值），其余对象深合并；顶层数组沿用既有 `spread_object` 语义（展开为下标键对象），顶层标量仍然报错。
  7. **第一个提交**先落 v0 基线：`tests/fixtures/settings/v0_effective_baseline/` + `#[ignore]` 生成器（只写缺失文件、绝不覆盖、注释注明不得重跑），随后再改行为。
- 抄源：codex `config_layer_source.rs:9-130`、`fingerprint.rs:56-68`、`overrides.rs:9-60`、`loader/mod.rs:590-620`；ClaudeCode `settings.ts:274-415`、`:416-524`、`:812-868`；goose `base.rs:121-125`（有序层与写入目标）。
- 落点：`crates/kiana-config/src/settings/layers.rs`、`settings/mod.rs`、`settings/defaults.rs`、`crates/kiana-config/tests/config_layers.rs`（10 处 `resolve()` 调用点适配新签名）、`crates/kiana-session/src/agent_session/setup.rs`（先只改签名，S4 删旧函数）、`core_init.rs` 与 `permissions_api.rs`（resolve 调用点临时适配）。
- 覆盖 AC：AC04、AC06、AC10。
- 完成标志：`cargo check -p kiana-config -p kiana-session` 通过；AC04/AC06 新测试红→绿；AC10 基线文件已提交且测试通过。

### S2 Local/管理员层接通全部类型化键（2 天）

- 前置：S1。
- 目标：
  1. `SettingsManager` 层栈加入 Local（`settings.local.json`，仅项目受信）与 System/Managed/Enterprise（`ConfigPaths`），加载顺序与 `standard_path_with` 一致；policy 层按 `LayerLoadMode::default_for`。
  2. 删除 `deep_merge_settings` 在 manager 内的调用（函数保留给旧测试或标注 deprecated，视引用清理情况）；`get_settings()` 完全由 `merged.to_settings()` 提供。
  3. 未受信时 Project/Local 不读、不写、不产生加载错误；写 API 仍按既有行为返回 `PROJECT_NOT_TRUSTED_WRITE_MESSAGE`。
  4. AC05 的逐键覆盖表：按 `known_keys()` 并集逐键至少一例；类型错误值仍进 `extra` 并由 getter 按 JS 语义回落。
- 抄源：ClaudeCode `settings.ts:645-796`（层序与逐文件非致命解析）、gemini `settings.ts:1640-1917` + `:328-453`（默认层参与合并与合并顺序）。
- 落点：`settings/mod.rs`（层栈构造与重算）、`layers.rs`、新测试 `crates/kiana-config/tests/config_single_source.rs`。
- 覆盖 AC：AC01、AC02、AC03、AC05。
- 完成标志：`cargo nextest run -p kiana-config --test config_single_source` 全绿；`cargo nextest run -p kiana-config -p kiana-session` 除已知期望值变更外零失败。

### S3 合并语义：null 删除、defaultTools、CliFlag/Session（1.5 天）

- 前置：S2。
- 目标：
  1. `merge_value_into`：`null` 表示删除该键；对象递归；数组按 `array_merge_mode`；`defaultTools` 单独走"列表 + `+`/`-` 修饰符"的归并（按层序、去重、`-` 移除、`+` 追加）。
  2. 删除 `sanitize_config_layer_value` 的调用点（函数本体在 S4 随 `load_session_config_layers`/`settings_layer_value` 一并删除）。
  3. `apply_overrides(Settings)` 改为构造 CliFlag 层后 `rebuild_effective()`；`clear_cli_overrides` 供新会话/测试复位；Session 层 API 完成。
  4. 层指纹覆盖 Builtin/CliFlag/Session（无 path），数字经 kiana-json 归一化。
- 抄源：ClaudeCode `settings.ts:529-547`；codex `merge.rs:57-140`。
- 落点：`layers.rs:642`、`settings/mod.rs:1421`、`settings/defaults.rs`（归一化辅助）。
- 覆盖 AC：AC07、AC08、AC09。
- 完成标志：AC07/AC08/AC09 全绿；现有 `default_tools_setting` 相关测试（config 与 session 两侧）全绿。

### S4 会话单一真源（1.5 天）

- 前置：S3。
- 目标：
  1. 删除 `load_session_config_layers`、`settings_layer_value`、`sanitize_config_layer_value`；`Core` 初始化与重建（`core_init.rs:190-200`、`:241-247`、`:318`）改用 `settings_manager.resolved()`。
  2. `config_fingerprint`/`config_origins`/permissions/hooks/workspace roots 全部来自同一 `Arc<MergedConfig>`；hook runner 与 workspace 路径不再二次读盘。
  3. SDK/services 的 manager 透传路径保持：显式传入的 manager（内存后端）与文件后端行为一致，不依赖宿主 `~/.kiana`。
- 抄源：无新增可抄源；ClaudeCode `settings.ts:812-868` 的"来源与错误同源"思路；其余自写。
- 落点：`crates/kiana-session/src/agent_session/setup.rs`、`core_init.rs`、`builtin_tools.rs`、`permissions_api.rs`；新测试 `crates/kiana-session/tests/config_single_source.rs`（复用 `default_tools_setting.rs` 的装配与 `session_support`）。
- 覆盖 AC：AC11。
- 完成标志：AC11 全绿；`grep -rn "load_session_config_layers\|settings_layer_value\|sanitize_config_layer_value" crates/` 为空；kiana-session 既有测试零失败。

### S5 版本化迁移引擎 v1（2 天）

- 前置：S1（可与 S2-S4 并行）。
- 目标：
  1. 新模块 `crates/kiana-config/src/settings/versioning.rs`：`CURRENT_SETTINGS_VERSION = 1`；纯函数 `migrate_to_current(value: &mut Value) -> Result<MigrationOutcome, ...>`；迁移链按版本递增，v0→v1 只做：写 `settingsVersion:1`（对象第一个键）、删除 `null` 键、保留既有四条 legacy 迁移（迁移顺序：legacy 四条 → null 删除 → 版本写入）；顶层非对象值原样返回（数组交由加载路径 spread，标量由调用方报错）。
  2. 读路径 `try_load_from_storage` 调纯函数，不写盘；新增 `SettingsManager::migrate_files(&self, cancel: &CancellationToken) -> Result<Vec<MigrationReport>, MigrationError>` 显式写回：备份（`.bak.v<old>.<UTC 毫秒 ts>[-n]`，0600，保留 3）→ `with_lock_atomic`（Global/Project）或 `write_settings_atomic(path, bytes)`（Local，`SettingsScope` 只有 Global/Project，不新增 Local 变体）→ audit 追加。
  3. 备份放被迁移文件同目录；`<agentDir>/audit/config.jsonl`；测试经 `ConfigPaths`/agentDir 注入；audit 追加与文件写同一把锁内完成。
  4. 版本过新：非 policy 读到即用但标记只读（setter 拒绝）；policy 文件版本过新 → `ConfigLayers::resolve()` 返回 `ConfigLayersError::PolicyVersionTooNew`，manager 的 `resolve_error()` 暴露该错误，`core_init`/`create_agent_session` 遇到它直接返回 Err（fail-closed）。
  5. 应用启动接线：`kiana-coding-agent` 启动时在创建 manager 后调用 `migrate_files`（`app.rs` 早期步骤），默认只迁移 User/Local（Project 见开放问题 Q4），失败只告警不阻断启动；doctor、SDK 与 headless 路径保持只读、不触发迁移写回（AC13 C）。
- 抄源：gemini `settings.ts:1919-2181`；goose `base.rs:506-553`（读/写两条路径）、`migrations.rs:11-23`（非破坏性读迁移）；codex `fingerprint.rs:56-68`。
- 落点：`settings/versioning.rs`（新）、`settings/mod.rs:3594`、`settings/migrations.rs`（保留四条，改由 versioning 调用）、`crates/kiana-coding-agent/src/app.rs`；新测试 `crates/kiana-config/tests/settings_versioning.rs` 与夹具目录。
- 覆盖 AC：AC12、AC13、AC14。
- 完成标志：AC12/AC13/AC14 全绿；`settings_migrations.rs` 原用例全绿；无新增依赖。

### S6 回滚与备份 CLI（1.5 天）

- 前置：S5。
- 目标：
  1. 新模块 `crates/kiana-coding-agent/src/cli/config_cli.rs`：`handle_settings_config_command(args, &PackageCommandRuntimeOptions) -> ConfigCommandOutcome`，支持 `kiana config rollback --scope user|project|local [--to <version>] [--force]` 与 `kiana config backups --scope ...`。
  2. 在 `app.rs` 的 config 步骤（现 `:331`）之前调用；未匹配 `rollback|backups` 时返回 NOT_HANDLED，其余 `kiana config` 仍落到资源 TUI（`package_manager_cli.rs:2083`）。
  3. 退出码：0 成功、2 冲突、3 用法/不支持；`--scope auth` 显式拒绝；`--to` 必须命中现有备份；冲突时输出两个 sha256；`--force` 覆盖冲突（仍保留被覆盖文件的备份）。
  4. 回滚后把原字节写回（不重新序列化），audit 追加 `action:"rollback"`。
- 抄源：ClaudeCode `settings.ts:416-524`（写回后清缓存/重算）的结构；无现成回滚 CLI 可抄，其余自写。
- 落点：`crates/kiana-coding-agent/src/cli/config_cli.rs`（新）、`crates/kiana-coding-agent/src/lib.rs`、`app.rs`；新测试 `crates/kiana-coding-agent/tests/config_rollback_cli.rs`。
- 覆盖 AC：AC15。
- 完成标志：AC15 全绿；`kiana config`（无子命令）行为不变（既有 package/config 测试全绿）。

### S7 写盘统一与崩溃安全（1.5 天）

- 前置：S5、S6。
- 目标：
  1. `persist_scoped_settings` 改走 `with_lock_atomic`；`with_lock` 只保留读语义与内存后端初始化（`mod.rs:3605`、`:1319`），文件后端不再用它写盘；`write_settings_atomic` 抽出可注入失败点（测试用 trait 已足够，不改公共 API）。
  2. 选择性写回继续按 `modified_*` 集合读-改-写；新文件插入 `settingsVersion` 为第一键，已有 v1 不重复插入。
  3. 期望指纹冲突：不改 `SettingsStorage` trait 签名，在 `with_lock_atomic` 回调内自行比对调用方带进闭包的期望 sha256，不匹配返回冲突错误；`commit_permissions` 保留现有 expected 对象比较。
  4. CancellationToken 贯穿 `migrate_files`/`rollback`（取消返回 `MigrationError::Cancelled`）；`tempfile` 生成的随机名残留临时文件（`.tmpXXXXXX`）被加载器忽略、不自动删除。
- 抄源：codex `loader/mod.rs` 的层写入与 `fingerprint` 用法；无直接对应原子写实现，自写。
- 落点：`crates/kiana-config/src/settings/storage.rs:133-227`、`settings/mod.rs:975`、`crates/kiana-coding-agent/src/cli/config_cli.rs`；新测试 `crates/kiana-config/tests/settings_write_path.rs`。
- 覆盖 AC：AC16、AC17。
- 完成标志：AC16/AC17 全绿；`persist_golden.json` 相关用例全绿；无截断写路径残留。

### S8 schema 元数据、生成器与文档（2 天）

- 前置：S1、S5。
- 目标：
  1. 新模块 `crates/kiana-config/src/settings/schema_meta.rs`：`SchemaFieldMeta { key, kind, enum_values, default_path, description, raw_only, metadata }`；表覆盖 AC19 的完整集合（61 个 `SettingsInput` 键，含 legacy `queueMode`/`websockets`；raw 四键 `permissions`/`hooks`/`cron`/`continuity`；元数据键（`$schema` 已在 61 个中，另加 `settingsVersion`/`profiles`）；10 个 policy 键），嵌套对象按需展开（compaction/retry/terminal/notifications/images/markdown/warnings/codemode）；一致性断言为 `Settings::known_keys() ⊆ 表`，且 `strict_settings_schema()` 顶层集合 == 生成的 schema `properties`（双向相等）。
  2. `strict.rs::strict_settings_schema()` 改为从该表取顶层 `FieldSchema`（保留 policy 内部手工规则）。
  3. 生成器 bin：`crates/kiana-config/src/bin/settings_schema.rs` + 在 `crates/kiana-config/Cargo.toml` 显式声明 `[[bin]] name = "kiana-settings-schema"`（只加这一节、不改依赖）；输出 `schemas/settings.schema.json`，经 kiana-json 排序与稳定数值格式；CI/测试比对逐字节。
  4. 文档更新（见 AC22）与 `docs/COMMENT_STYLE.md` 合规。
- 抄源：codex `schema.rs:315-328` + `config-schema/src/main.rs`（生成器结构）；gemini `settings.ts:250-291`（默认值↔schema 关系）。
- 落点：`settings/schema_meta.rs`（新）、`settings/strict.rs`、`src/bin/settings_schema.rs`（新）、`crates/kiana-config/Cargo.toml`（`[[bin]]`）、`schemas/settings.schema.json`（新）、`docs/guide/settings.md`；新测试 `crates/kiana-config/tests/settings_schema_publish.rs` 与夹具 `tests/fixtures/settings/schema_key_expectations.json`。
- 覆盖 AC：AC18、AC19、AC20、AC21、AC22。
- 完成标志：AC18/AC19/AC20/AC21 全绿；AC22 全部门禁通过。

## 依赖与开放问题

### 与其他 WP 的依赖

- **WP01 无前置依赖**（本包是配置地基）。下列 WP 反过来依赖本包产出，接口需保持稳定：
  - WP02 CLI/profiles：依赖 `SettingsManager::set_cli_overrides` / `push_session_layer` / `resolved()`；`--settings`/`--config` 在本包 CliFlag 层之上做解析，不得另建合并路径。
  - WP03 配置诊断/热加载：依赖 `resolved()` 的 `diagnostics()` 与层访问器；watcher 只能调 `SettingsManager::reload()`，不得绕过 resolver。
  - WP04 权限规则、WP08 沙箱：依赖 `MergedConfig` 的 origins/fingerprint 与 policy 层顺序；本包不改 `ManagedPolicy` 语义，策略分类由它们实现。
  - WP05 shell、WP10 项目指令、WP11 记忆、WP16 工具与 web、WP18 模型认证：各自新增命名空间时，必须同时追加 schema 元数据与自己的迁移步（版本 +1），不得让 WP01 的 v1 预埋未实现键。
  - WP07 信任门：本包消费 `SettingsManager::is_project_trusted()`；未受信时的 Project/Local 读写语义以 WP07 为准，若 WP07 改动需同步 AC02。
  - WP13 headless/SDK：Session 层由本包提供；SDK 必须显式传入/使用同一 manager，不得自建 ConfigLayers。
  - WP15 命令与 TUI：`/settings` 面板改用 `origin()` 区分"用户显式设置"与"Builtin 默认"；`kiana config` 改名为 `kiana packages` 时保留 `config rollback|backups` 迁移说明。
  - WP19 运维/doctor：直接用 `resolved()` 打印层清单、origins、fingerprint；doctor 不触发迁移写回。
  - WP20 集成：全量验收依赖本包的 AC22 与 schema 比对命令。
- **明确不依赖**：ClaudeCode/Codex/Gemini 源码只在实现时参考，不进入构建。

### 开放问题（需用户决策，未决前按"建议"执行）

1. **Builtin 与 env A 类默认值的冲突**。设计 §3.6 要求 A 类环境变量"仅当没有任何 settings 层设置该键时生效"，而 Builtin 预填后每个默认键都算"有层设值"。建议：Builtin 层 = `SETTINGS_DEFAULTS` ⊕ A 类 env 值（env 覆盖静态默认，但仍低于任何文件层），origin 记为 Builtin，使 env 进入 fingerprint。是否接受"env 默认进入指纹"？
2. **v1 的迁移范围**。设计 §6.2 列出 `shellPath→shell.path`、`httpProxy→http.proxy` 等跨命名空间别名，但目标命名空间尚未实现，现在迁移会让值失效。建议：v1 只做 `settingsVersion` + `null` 删除 + 既有四条 legacy（本计划范围），别名随各自命名空间 WP 递增版本；别名读取表本轮只建表、不迁移。是否同意？
3. **`$schema`/`settingsVersion`/`profiles` 是否从 `get_settings()` 类型化视图剥离**。建议：`resolved()` 中剥离；`Settings.$schema` 字段保留以兼容 `get_global_settings()`，但不再参与合并；写回按层保留原值。
4. **迁移写回 Project 文件的时机**。Project 文件通常提交 git，自动写回会产生脏工作区。建议：User/Local 启动自动迁移写回；Project 仅在用户显式执行 `kiana config migrate`（后续 WP）或下次写设置时连带迁移；doctor/SDK 永不写。若要求启动即写回 Project，需要新的用户确认交互。
5. **schema 描述文本来源**。建议：`SchemaFieldMeta.description` 手写（中文或英文待定，建议英文以匹配 schema 生态），不新增 schemars。若后续要自动从 doc 注释生成，需要 proc-macro 或构建期脚本，超出本包。
6. **是否需要 `jsonschema` dev-dependency 做运行期/测试期完整校验**。建议：本包不引入；schema 一致性用元数据表 + 金标准夹具保证。若要求对任意用户配置做完整 JSON Schema 校验，需新增依赖并登记 `ARCHITECTURE.md` 附录 A。
7. **`kiana config` 命名冲突**。建议：本包在 `config` 下加 `rollback|backups` 子命令；WP15 再把资源 TUI 改为 `kiana packages`，`kiana config` 留给配置命令，需在发布说明中标注破坏性变更。
8. **Builtin 指纹的稳定性代价**。Builtin 纳入指纹后，任何默认值调整都会让所有会话 fingerprint 变化。建议：接受（可审计优先），并在 schema/Builtin 变更时于 PR 说明；若要求跨版本稳定，可改为 `builtinSchemaVersion` 参与指纹而非值参与，但会削弱"改默认值可追溯"。
9. **失败迁移的重试与用户提示**。建议：启动时迁移失败只告警并继续使用内存迁移结果；文件保持 v0，下次启动重试；不进入交互修复（留给 WP03）。
