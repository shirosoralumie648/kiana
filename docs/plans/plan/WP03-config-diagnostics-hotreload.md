# WP03 配置诊断与热加载

## 目标与范围（含明确不做的内容）

**目标**：让配置“可读、可验、可写、可观测、可热更”。

1. **运行时 schema 校验**：用户层（User/Project/Local）出问题是 warning，不阻塞合并；策略层（System/Managed/Enterprise）出问题是 error，该层拒绝参与合并并给出 file:line:column。
2. **未知键 / 弃用键告警**：未知键给拼写建议（编辑距离 ≤2，确定性 tie-break），弃用键给规范键名与迁移入口。
3. **`kiana config` 子命令**：`get` / `set` / `unset` / `explain` / `validate` / `schema`，全部支持 `--json`；原资源 TUI 改名为 `kiana packages`，旧 `kiana config`（无子命令或旧开关）保留一个版本并打印弃用提示后转发。
4. **原子写 + 指纹冲突**：所有 settings 写盘统一走“锁内 tempfile + rename”（`with_lock_atomic`，或把 `with_lock` 的写分支委托给 `write_settings_atomic`）；`set --expected-fingerprint` 不匹配时返回 `config_conflict`，不写盘。
5. **250 ms 防抖热加载**：监听用户/项目/本地配置文件与策略层目录，内部写抑制 5 s（命中即消费）、删除宽限 1.7 s，合并后发 `ConfigChange { kind, file, scope, keys, fingerprint }` 事件，并执行 `ConfigChange` hook（可阻塞，策略层不可阻塞）。
6. **`<agentDir>/audit/config.jsonl`**：每次配置写入、冲突、被 hook 阻塞、迁移都追加一条记录（`version:1`、kiana-json 序列化、密钥脱敏、`<path>.lock` 互斥、有界重试）。
7. **`/doctor` 层级视图**：`kiana doctor --json` 增加 `config.fingerprint` 与逐层 `layers[]`（来源、路径、是否存在、键数、严格性、是否被拒、指纹）；交互式新增 `/doctor` 与 `/config` 斜杠命令。

**明确不做**：

- 不重做配置真源与分层语义（WP01）。WP03 只在 WP01 的统一管线上加“校验/写入/监听/审计”。若 WP01 未落地，WP03 的 Local/System 层部分降级为只读展示，不实现写入。
- 不做 profiles / `--settings` / `--config key=value` / `--no-config` 的解析本身（WP02），只消费 WP02 提供的“本次生效来源”信息。
- 不做 `settingsVersion` 之外的完整 v0→v1 迁移框架与回滚 UI（WP01 负责版本与迁移主流程）；WP03 只负责弃用键**告警**与 `kiana config migrate` 的调用入口。
- 不做 hook 执行器本身的扩展（超时、HTTP、matcher 语义属 WP06）；WP03 只新增 `ConfigChange` 事件变体并调用既有 `HookRunner`。
- 不做桌面端 ConfigChange 推送（WP21/WP22）；不把配置暴露成模型可调用工具（ClaudeCode `ConfigTool` 只作为语义参考）。
- 不热加载 `mcp.json` / `models.json` / `auth.json`（见 Q4，默认只监听 settings 三类 + 策略层）。
- 不允许 `kiana config set/unset` 写 System/Managed/Enterprise 层（策略层永远只读）。

### 实现口径（codex 必须遵守）

| # | 决策 | 理由 |
|---|---|---|
| D1 | **类型真源唯一，未知键策略分层**：`settings_object!` 生成每个键的 `field_schema()`；`SettingsInput`（61 键）与 `Settings`（59 键）各自生成。`strict_settings_schema()` = `Settings` 的键表 + 14 个 policy/hook 额外键 + 根部 `allow_unknown:false`。`validate_settings_schema`/`settings_schema_accepts` 复用同一字段表，但保持“未知键忽略”的既有语义（`tests/config_schemas.rs::accepts_schema_in_settings_json_and_preserves_unknown_settings` 锁定），**不加 `#[deprecated]`、不改签名**。 | 两份校验器只允许在“未知键是否报错”上不同，不允许在已知键类型上漂移；直接让布尔校验委托严格校验会破坏既有测试 |
| D2 | 新增 trait `FieldTypeSchema { fn schema() -> FieldSchema }`：`String`/`bool`/数字/`Vec<T>`/`IndexMap`/嵌套 settings 结构体各自实现；枚举额外实现 `allowed_values() -> &'static [&'static str]`。`permissions.mode` / `permissions.defaultMode` 不建成封闭枚举，而按 `kiana_permissions::mode::PermissionMode::parse` 判合法（接受 `plan`/`acceptEdits` 等历史别名），`allowed` 只列 5 个 canonical 值。 | 类型真源就是 `Option<$ty>`；别名兼容避免存量配置被新校验判死 |
| D3 | 位置信息直接用 `strict.rs` 的 `JsonSpanIndex`：它已同时记录 key 起点与 value 起点（`Span{key,value}`，`strict.rs:557-560`），类型错误已用 value 起点（`diagnostic_at(..., use_key_span=false)`，`strict.rs:522-535`）；语法错误用 `serde_json` 的 line/column。 | 无需扩展索引，AC03 的列号可直接实现 |
| D4 | 不新增依赖；watcher 用 `kiana_core::fs_watch`（notify `=8.2.1` 已 pin，根 `Cargo.toml:142`）。注意其 listener 要求 `Send + 'static`，不能捕获 `Rc`：watcher 线程只向 `std::sync::mpsc`/`tokio::sync::mpsc` 发送，LocalSet 任务负责消费；返回的 watcher 必须由持有者保存。 | CLAUDE.md 依赖约束与单线程事件循环约束 |
| D5 | 写盘格式不变：`kiana_json::js_object::stringify_pretty(value, 2)`、键序=文件键序+修改字段插入序、**无结尾换行**；保留已有 mode；Global 为符号链接时写目标（现有 `with_lock_atomic` 行为，`storage.rs:204-211`）。 | `settings/mod.rs:29-34` 的既有契约，已落盘数据依赖它 |
| D6 | 指纹字符串统一 `sha256:<64hex>`：单文件指纹 = 该文件 canonical JSON 的 SHA-256（复用 `layers.rs` 的 `layer_fingerprint` 算法，`layers.rs:798-800`）；合并指纹 = `MergedConfig::fingerprint()`（`layers.rs:618`，已是 `sha256:` 前缀）。文件不存在时指纹为 `null`。 | 与既有 fingerprint 可比，且跨进程稳定；草案写的裸 64 hex 与现有格式不符 |
| D7 | 事件分两段：watcher 产出 `ConfigChange { kind:"modify"|"remove", file:PathBuf, scope:ConfigLayerSource, keys:Vec<String>, fingerprint:String }`；session 跑完 hook 后产出 `ConfigChangeOutcome { change, applied:bool, blockReason:Option<String> }`。JSON 字段 camelCase（`kind`/`file`/`scope`/`keys`/`fingerprint`/`applied`/`blockReason`），`scope` 取 `ConfigLayerSource::as_str()`（`builtin|system|managed|enterprise|user|project|local|cli-flag|session`）。ConfigChange hook 的 `HookInput.source` 不复用 layer 字符串，而用 CC 兼容映射：System/Managed/Enterprise→`policy_settings`，User→`user_settings`，Project→`project_settings`，Local→`local_settings`；Builtin/CliFlag/Session 不触发 ConfigChange hook。 | 草案在 AC19/AC21/AC22 里给了三套不一致的事件字段；不映射则 AC22 的 `policy_settings` matcher 永远匹配不上 |
| D8 | 审计只记键名与新旧 hash，不记值（只记类型与长度）；每行 `version:1`。`actor ∈ {cli,session,hook,watcher}`；`action ∈ {write,unset,migrate,conflict,blocked,skipped,rejected,noop}`；`result` 复用 action 的终态。 | 见 Q5；新增文件格式带版本号 |
| D9 | **校验/展示用原始文本（迁移前），运行期写入/读取用迁移后的合并值**：`config validate` 与 `doctor` 的 `config.layers` 不迁移、不初始化运行时 settings（遵守 `doctor.rs:1-60` 的只读/前置契约）；`get`/`explain`/`set` 基于迁移后的运行期合并。`doctor` 的 `config.fingerprint` 是“原始层聚合指纹”，可能与会话内 `MergedConfig::fingerprint()` 不同。 | AC06（弃用键告警）要求看迁移前文本；doctor 现有契约要求在任何迁移/设置加载之前运行 |
| D10 | 审计/heartbeat 这两个新 JSON 文件也必须走 `kiana_json`（单行或 `stringify_pretty`）；它们是新文件，不做迁移；任何对既有 `settings.json` 格式的改动仍然禁止，必须走版本化迁移。 | 硬约束 #3 |

---

## 现状（证据）

### 1. 两条配置管线并存，`settings.local.json` 与策略层类型化键实际不进入 `SettingsManager`

- `SettingsManager` 只有两个作用域：`SettingsScope::{Global, Project}`（`crates/kiana-config/src/settings/mod.rs:167-172`），文件路径在 `FileSettingsStorage::new` 里固定为 `<agentDir>/settings.json` 与 `<cwd>/.kiana/settings.json`（`crates/kiana-config/src/settings/storage.rs:105-112`，两个路径在 `:109-110`；`path_for` 在 `:124-129`）。
- `settings.local.json` 的路径 helper 在 `crates/kiana-config/src/settings/permissions.rs:31`。读它的**不止** `ConfigLayers`：会话层加载在 `crates/kiana-session/src/agent_session/setup.rs:80`（仅项目受信时，见 `setup.rs:48-105`），审批在 `crates/kiana-session/src/agent_session/approval.rs:498`，交互式权限 UI 在 `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:351/404/507/613` 与 `crates/kiana-interactive/src/components/permissions_dialog.rs:469`。
- 分层侧 9 层、`precedence()` 0/10/…/80（`crates/kiana-config/src/settings/layers.rs:106-119`），`standard_path()` 覆盖 `/etc/kiana/{settings,managed-settings,enterprise-settings}.json`（`layers.rs:154-164`；`system_config_dir()` 在 `:182-194`，无环境变量覆盖），`resolve()` 排序合并并产出 `MergedConfig`（`layers.rs:505`、`:571`，`origins()` `:588`、`fingerprint()` `:618`、`diagnostics()` `:623`）。
- 但分层结果只喂权限/钩子/工作区根/指纹（`crates/kiana-session/src/agent_session/setup.rs:48-105`、`permissions_api.rs:56`）。`SettingsManager` 的类型化 getter 不读 Local/System/Managed/Enterprise。
- 证据：外部改动后只能重启——`"Workspace settings changed outside this session. Restart to load them."`（`crates/kiana-session/src/agent_session/permissions_api.rs:139`）。

### 2. 运行时没有 schema 校验；严格诊断也不拒绝层

- `validate_settings_schema`（`crates/kiana-config/src/settings/schema.rs:1046`）与 `settings_schema_accepts`（`schema.rs:1029`）是手写 TypeBox 等价物，`crates/` 内只有测试引用（`tests/settings_migrations.rs`、`tests/config_schemas.rs`）。它**接受未知根键**（`tests/config_schemas.rs::accepts_schema_in_settings_json_and_preserves_unknown_settings`），这是既有语义，不能改成拒绝。
- `strict_settings_schema()`（`crates/kiana-config/src/settings/strict.rs:233`）把 `Settings::known_keys()` 的每个根键都建成 `FieldSchema::any()`（`strict.rs:234-238`）；只有 `permissions`（`:240-287`），以及 14 个额外键（`hooks` `:289`、`continuity`/`cron` `:292-294`、6 个 policy flag、4 个 MCP 名单键）有实际约束。所以 `theme: 123` 这类类型错误不会被发现。
- 严格路径只在 `LayerLoadMode::Strict` 时跑（`strict.rs:25-31` 模块文档；`ConfigLayer::load_file` 的 Strict 分支 `layers.rs:376-385`），用户层默认 `Lenient`；类型不符的已知键被静默塞进 `extra`（`schema.rs:202-212` 的 `from_map` 三去向说明）。
- **严格诊断目前不会拒绝该层**：`ConfigLayers::resolve()` 对所有层无条件合并（`layers.rs:505-553`），`diagnostics` 只是收集（`:540-543`）。AC05 的“策略层被拒”是本包要新增的行为，不是现状。
- 已有诊断值模型：`StrictDiagnostic { file, line, column, key_path, kind, message }`（`strict.rs:69-84`），`StrictDiagnosticKind` 只有 4 种（`strict.rs:44-57`），没有 severity/code/suggestion/docLink。

### 3. 未知键/弃用键没有告警；设计文档里的别名表不完全适用

- 仓库内没有弃用键表。`migrate_settings`（`crates/kiana-config/src/settings/migrations.rs:75-89`）在每次读/写时**静默**执行 4 组迁移：`queueMode→steeringMode`（`:95`）、`websockets→transport`（`:109`）、`skills` 对象形式（`:130`）、`retry.maxDelayMs→retry.provider.maxRetryDelayMs`（`:173`）。
- `shellPath` 是**现行规范键**（`schema.rs:857`、`:931`、`:1058`；`mod.rs:617` 的 setter 表），设计文档 §6 示例里的 `shellPath→shell.path` 是 ClaudeCode 的键，Kiana 不存在 `shell.path`。**照抄该表会写错。**
- 未知键没有任何提示；`Settings` 的 `extra` 会把未知键原样写回（`schema.rs:202-212` 注释）。

### 4. 写盘非原子、调用点不统一、只有 `permissions` 的专用路径原子且有冲突保护

- 通用写路径：`persist_scoped_settings`（`settings/mod.rs:975-1047`）→ `with_lock`（`storage.rs:133-185`）→ `write_utf8`（`storage.rs:321-326`，直接 truncate 写，注释明确“不是原子写”）。
- `update_project_permissions`（`settings/mod.rs:1435`）与 `update_global_permissions`（`:1456`）**不是**原子路径：前者走 `mutate_project_and_save`（`:1619`），后者走 `mutate_global_and_save`（`:1538`），两者都进入 `WriteMessage::Persist`（`:788`）→ `persist_scoped_settings` → 非原子 `with_lock`（两者的 doc 注释都写“原子更新”，实现并非如此）。
- 唯一的原子路径是私有 `commit_permissions`（`settings/mod.rs:872-925`）：`with_lock_atomic`（`:901`）→ `write_settings_atomic`（`storage.rs:329-352`，`NamedTempFile` + 保留 mode + `sync_all` + `persist`；失败时临时文件由 `NamedTempFile` 的 Drop 清理；读只读/非普通文件直接 `PermissionDenied`）。Global 是符号链接时解析到目标再写（`storage.rs:204-211`）。它经 `WriteMessage::CommitPermissions`（声明 `mod.rs:788`、worker 分发 `:858`）调用，公开异步入口 `mod.rs:1482`，交互式 `/permissions` 面板在 `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:635` 调用。
- 冲突保护仅限 `permissions` 子树“读到的值与调用方传入的 expected 相等”（`mod.rs:913` 的 `object.get("permissions") != expected.as_ref()` → conflict），**没有**全文件指纹，也没有“读-改-写”CAS。

### 5. 没有热加载

- 全仓库没有 settings watcher；`/reload` 只重建运行时组件（键位、主题、设置快照、补全、扩展、资源、信任、模型错误），不监听文件（`crates/kiana-interactive/src/interactive_mode/reload.rs:92` 起 `handle_reload_command`，测试 `crates/kiana-interactive/tests/interactive_mode_reload.rs:505`）。
- 可复用的监听底座已经存在：`kiana_core::fs_watch::watch_with_error_handler(path, listener, on_error) -> Option<RecommendedWatcher>`（`crates/kiana-core/src/fs_watch.rs:113-170`，非递归、丢弃 `EventKind::Access`、watcher 必须持有、listener 要求 `Send + 'static`），`FS_WATCH_RETRY_DELAY_MS = 5000`（`fs_watch.rs:43`）；`notify = "=8.2.1"`（根 `Cargo.toml:142`）。

### 6. Hook 事件固定 10 个，没有 ConfigChange

- `HookEvent::ALL: [HookEvent; 10]`（`crates/kiana-hooks/src/event.rs:37`），`as_str`（`:51`）、`from_name`（`:67`）、`matcher_field`（`:78`）、`blocks_on_exit_two`（`:92`，目前不含 ConfigChange）。
- 执行器入口 `HookRunner::run_event_with_state(&HookInput, &mut HookTurnState) -> Result<HookOutcome, HookError>`（`crates/kiana-hooks/src/runner.rs:391-396`），`HookOutcome` 有 `decision`/`reason`/`warnings`/`runs`（`runner.rs:258-287`），`HookDecision::{Passthrough,Allow,Ask,Deny}`（`event.rs:216-226`）；会话内统一走 `Core::run_hook_event`（`crates/kiana-session/src/agent_session/hooks.rs:33-50`）。
- `HookInput` 是强类型 struct（`crates/kiana-hooks/src/input.rs:12-46`），已有 `source: Option<String>`（SessionStart 用），**没有** `file_path` 字段。
- hooks 配置形态为 `{ Event: [{ matcher, hooks: [...] }] }`（`crates/kiana-hooks/src/config.rs:1-5`、`:56-64`、`:182-232`），matcher 是精确名/`|` 列表/正则（`matcher.rs:41-105`）。

### 7. 没有配置审计；唯一 jsonl 审计是会话权限审计

- `crates/kiana-session/src/permission_audit.rs`（41 行，私有 `mod` 在 `crates/kiana-session/src/lib.rs:73`）：`audit_path_for_session`（`abc.jsonl → abc.audit.jsonl`）、`<path>.lock` + `kiana_core::file_lock::FileLock::try_acquire_exclusive`（`:27`）、`kiana_json::js_object::stringify(record)`（`:31`）、append + flush + `sync_data`（`:32-39`）。
- 该实现是 **best-effort**：拿不到锁就跳过该条（`:27-30`），没有重试。配置审计若要保证“每次写入都有记录”，必须自己加有界重试，并在耗尽时返回可降级的错误（AC18）。

### 8. CLI：`kiana config` 是资源 TUI，不是配置命令

- `handle_config_command` / `handle_config_command_inner`（`crates/kiana-coding-agent/src/package_manager_cli.rs:2059` / `:2076`）：只接受 `-l/--local`、`-a/--approve`、`-na/--no-approve`、`-h/--help`（循环在 `:2097-2126`），未知开关报 `Unknown option ... for "config".`（`:2109`）并失败；命令打开资源选择 TUI。
- `-c` 是 `--continue`（`crates/kiana-coding-agent/src/cli/args.rs:374`）；`args.rs:747` 是 `kiana config [-l]` 的用法行，`:751` 是通用 `<command> --help` 行（把 config 列在 install/remove/…/doctor 一组）。**不是** `app.rs:331`：那里是 `handle_config_command` 的分发调用（`crates/kiana-coding-agent/src/app.rs:322-342`）。

### 9. doctor 只读 11 项，只有 `--help`，无 JSON、无层级视图

- `CheckStatus::{Ok,Warn,Fail}`（`crates/kiana-coding-agent/src/doctor.rs:68`）、`Check {name,status,detail,hint}`（`:99`）、`evaluate_config_file`（`:297`）、`SettingsProbe`/`probe_settings`（`:426/:440`）、`collect_checks`（`:1210`，11 项：version/terminal/settings.global/settings.project/models/auth/session-dir/disk/sandbox/crashes/logging）。
- 这些类型目前只存在于二进制 crate；`kiana-interactive` 不依赖 `kiana-coding-agent`（依赖方向相反，见 `crates/kiana-coding-agent/Cargo.toml:41`），所以 `/doctor` 不能直接调用 `collect_checks`，必须把 `CheckStatus`/`Check` 上移到 `kiana-core` 并由宿主注入（见 S8）。
- `DOCTOR_HELP` 只有 `--help`（`:1309`）；`is_doctor_command` 只认 `doctor`（`:1322`）。模块契约：只读、在任何迁移/设置加载/日志初始化之前运行、绝不打印凭据（`doctor.rs:1-60`）。因此 `config.layers` 必须用原始层加载，不能复用会话的迁移后合并（见 D9）。

### 10. TUI：有 `/settings` 面板，没有 `/config`、`/doctor`

- `/settings` 面板：`crates/kiana-interactive/src/interactive_mode/commands/settings.rs:1-50`（只读 `SettingsConfig` 快照 + `SettingsCallbacks` 回写）。
- 内置斜杠命令 25 项（`crates/kiana-core/src/slash_commands.rs:103-167`，表从 `:114` 开始），无 `config`、无 `doctor`；`/settings` 特判在 `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:889`。

### 11. 可复用的测试基线（新测试不要重复造）

- `crates/kiana-config/tests/settings_diagnostics.rs`（诊断去重）、`settings_migrations.rs`（迁移黄金字节+幂等）、`config_layers.rs`、`config_schemas.rs`（61/59 键表）、`settings_manager.rs`。
- `crates/kiana-coding-agent/tests/doctor.rs`（`CARGO_BIN_EXE_kiana` 子进程 + 隔离 HOME/agent dir + 10 s 超时，现有 **7** 个 `#[test]`）。
- `crates/kiana-interactive/tests/interactive_mode_reload.rs`（交互模式级 fixture 与 `/reload` 行为；`:505` 的 `reload_applies_an_externally_edited_ui_locale` 可作 AC23 的断言样式）。
- 依赖可用性：`kiana-config` 的 dev-deps 只有 `wiremock` 与带 `test-util` 的 `tokio`，**没有 insta**；insta 只在 `kiana-coding-agent`（`Cargo.toml:55`）。因此 `kiana-config` 的测试用普通断言，快照测试放 `kiana-coding-agent/tests/`。

---

## 可抄来源

路径均相对 `/home/ctyun/code/kiana/reference_project/`；“许可”按各项目 LICENSE 文件原文（ClaudeCode 目录内没有任何 LICENSE/COPYING 文件，记“无”）。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/utils/settings/changeDetector.ts:45-63, 180-260, 268-375, 437-441` | 无 | 常量 `INTERNAL_WRITE_WINDOW_MS=5000`/`DELETION_GRACE_MS`（`:45`/`:62`）；`getWatchTargets` 按目录去重且只保留含 settings 文件的目录（`:180-260`）；`handleChange` 顺序：取消删除宽限→消费内部写→执行 ConfigChange hook→被 block 则跳过→`fanOut`（`:268-307`）；`handleAdd`（`:308`）、`handleDelete` 等 1.7 s 宽限（`:330-360`）、`settingSourceToConfigChangeSource`（`:252-267`，其中 `flagSettings`→`policy_settings`）、`getSourceForPath`（`:362-375`）；`fanOut`=重置缓存+发事件（`:437-441`） | TS→Rust：chokidar `depth:0 + awaitWriteFinish` 换成“监听目录 + 按文件名过滤 + 250 ms 防抖”；`fanOut` 对应“重载 SettingsManager → 重建 ConfigLayers → 发 ConfigChange”；Hook 必须在应用前跑，且用**变更前**已生效的 hooks | `crates/kiana-config/src/settings/watch.rs`（新） |
| `ClaudeCode/src/utils/settings/internalWrites.ts:15-37` | 无 | `markInternalWrite(path)` / `consumeInternalWrite(path, windowMs)`（命中即消费，注释明确“不应抑制下一次真实外部改动”）/ `clearInternalWrites` | 路径按 canonicalize 后比较；窗口 5 s；进程内一个 `Mutex<HashMap<PathBuf, Instant>>`；只消费一条事件，不做整窗抑制 | `watch.rs` 的 `internal_writes` 子模块 |
| `ClaudeCode/src/utils/hooks.ts:1659, 4194-4240` | 无 | `ConfigChangeSource` 类型（`user_settings/project_settings/local_settings/policy_settings/skills`，`:4194-4199`）、`executeConfigChangeHooks(source, filePath)`（`:4214-4240`）：构造 `{...base, hook_event_name:'ConfigChange', source, file_path}`，按 source 匹配 hook；`policy_settings` 结果强制 `blocked:false`（`:4234-4240`） | Rust：`HookEvent` 加 `ConfigChange` 变体 + `HookInput` 复用现有 `source` 字段并新增 `file_path`（与 CC stdin 兼容）；matcher 匹配 `source`；策略层结果强制不阻塞 | `crates/kiana-hooks/src/event.rs`、`input.rs`、`runner.rs`；调用点 `crates/kiana-session/src/agent_session/hooks.rs` |
| `ClaudeCode/src/utils/settings/validation.ts:97-173, 224-265` | 无 | `ValidationError {file,path,message,expected,invalidValue,suggestion,docLink}` 与消息归一化（`Expected X, but received Y` / `Unrecognized field(s): …` / `Invalid value. Expected one of: …`）；非法权限规则逐条剔除而不是整文件失败 | Rust：给 `StrictDiagnostic` 加 `severity`/`code`/`suggestion`/`doc_link`；消息文案对齐；权限规则逐条剔除只在运行时权限解析层做，校验层只报诊断 | `crates/kiana-config/src/settings/strict.rs` |
| `ClaudeCode/src/utils/settings/validationTips.ts:28-164` | 无 | `TIP_MATCHERS`：按 path+code 给 suggestion 与 docLink（permissions.defaultMode、env.*、hooks 形状、boolean、unrecognized_keys、enum 合法值、null 根=JSON 语法错） | 文档链接换成 Kiana 自己的 docs 路径；匹配键换成 Kiana 的键（`permissions.mode`，不是 `defaultMode`；没有 `env`/`apiKeyHelper`） | `crates/kiana-config/src/settings/validation_tips.rs`（新） |
| `ClaudeCode/src/utils/settings/schemaOutput.ts:5-8` | 无 | `generateSettingsJSONSchema()`：schema → JSON Schema 文本 | Rust：给 `FieldSchema` 加 `to_json_schema() -> Value`（draft-07 子集：type/enum/items/properties/additionalProperties），输出走 `kiana_json` | `crates/kiana-config/src/settings/strict.rs` + `kiana config schema` |
| `ClaudeCode/src/utils/settings/settings.ts:274-524` | 无 | `getSettingsFilePathForSource`（`:274`）/ `getSettingsForSource`（`:309`）/ `updateSettingsForSource`（`:416-524`）：策略层与 flag 层只读；`undefined` 删除键、数组整体替换、写前语法错误保护、`markInternalWrite`（`:498`）后 `resetSettingsCache`（`:506`） | Rust 复用 `SettingsStorage::with_lock_atomic` 回调语义；只保留“读到的当前文件内容在锁内合并”的模型（Kiana 的选择性持久化已具备）；写前用 `kiana_json` 解析校验 | `crates/kiana-config/src/settings/mod.rs`（新增 `set_value`/`unset_value`） |
| `ClaudeCode/src/utils/file.ts:362-478` | 无 | `writeFileSyncAndFlush_DEPRECATED`：解析符号链接目标、保留原 mode、`${target}.tmp.${pid}.${ts}` + write + flush + rename | Kiana `write_settings_atomic`（`storage.rs:329-352`）已覆盖 mode/symlink/tempfile；用于审查 `write_utf8` 调用点迁移后的等价性，不新增实现 | `crates/kiana-config/src/settings/storage.rs` |
| `ClaudeCode/src/utils/fsOperations.ts:138-178` | 无 | `safeResolvePath`：拒绝 UNC、FIFO/socket/字符设备/块设备，返回 resolved/isSymlink/isCanonical | Rust：写盘前对目标做同类检查（`std::fs::symlink_metadata` 的 `FileType`），防止 `settings.json` 被指向设备文件 | `storage.rs` 的路径校验 |
| `ClaudeCode/src/tools/ConfigTool/supportedSettings.ts:1-211` | 无 | 可读/可写设置表：`source: global|settings`、`type`、`options`、`getOptions`、`validateOnWrite`、`formatOnRead` | Rust：`kiana config get/set` 的可写白名单与枚举/范围校验；`source` 映射为 Kiana 的 `global|project|local` | `crates/kiana-coding-agent/src/cli/settings_command.rs`（新） |
| `ClaudeCode/src/tools/ConfigTool/ConfigTool.ts:1-434` | 无 | get 返回值、set 前校验（`validateOnWrite`，`:217`）、未知设置报错、`isReadOnly`（`:90`）、权限 allow(get)/ask(set)；整个 tool 定义到 `:434` 结束 | 本期只抄 get/set 语义与错误文案；工具化留给 WP16 | 同上 |
| `ClaudeCode/src/commands/config/config.tsx:1-6` | 无 | `/config` 是 `/settings` 的别名，打开设置界面 Config 页 | Rust：注册 `config` 别名到 `/settings` 面板并默认切到“Config”页 | `crates/kiana-interactive/src/interactive_mode/commands/mod.rs`、`crates/kiana-core/src/slash_commands.rs` |
| `ClaudeCode/src/utils/doctorDiagnostic.ts:52-76` | 无 | `DiagnosticInfo` + `warnings: [{issue, fix}]` 结构与文案风格（`:63`） | Rust：`Check` 增加 `code`/`fix` 可选字段（向后兼容），JSON 输出用它 | `crates/kiana-coding-agent/src/doctor.rs` |
| `codex/codex-rs/file-watcher/src/lib.rs:30-120, 150-300, 380-470` | Apache-2.0 | `WatchPath{path,recursive}`（`:37`）、`Receiver::recv()->Option<FileWatcherEvent{paths}>`（排序去重，`:99-134`）、订阅者引用计数（`:150-215`）、`ThrottledWatchReceiver`（`:225`）、`DebouncedWatchReceiver`（首事件后开窗，窗口内合并，`:258-300`）、`FileWatcher`/`add_subscriber`（`:381-430`）、路径不存在时回退到存在的祖先并记录 `last_exists` | Rust 照抄结构；因 kiana 单线程 LocalSet，`Receiver` 用 `tokio::sync::mpsc` 或保留 `Send` 通道由 LocalSet 任务消费；notify 版本同为 8.x；不做多订阅者，先单消费者 | `crates/kiana-config/src/settings/watch.rs` |
| `codex/codex-rs/config/src/diagnostics.rs:26-120, 157-200, 314-380` | Apache-2.0 | `TextPosition{line,column}`（`:26`）/`TextRange`（`:33`）/`ConfigError{path,range,message}`（`:39`）/`ConfigLoadError`（`:56`）、`config_error_from_typed_toml`（`:157`）、`format_config_error*`（`:314`）与 `with_source`（`:350`，带源码片段与下划线） | Rust：`StrictDiagnostic` 加 `range` 与 `source_excerpt` 渲染（终端用）；不引入 `serde_path_to_error` | `strict.rs` 的 Display/渲染层 |
| `codex/codex-rs/config/src/key_aliases.rs:1-126` | Apache-2.0 | `CONFIG_KEY_ALIASES` 表（`:12`）+ `normalize_table_key_aliases`（`:27`，只在 legacy 所在表内移动，canonical 已存在则不覆盖，删除 legacy） | Rust：TOML→JSON 值；表内容必须换成 Kiana 真实键（见现状 3，禁止照抄 `shellPath`） | `crates/kiana-config/src/settings/deprecated.rs`（新） |
| `codex/codex-rs/config/src/fingerprint.rs:1-72` | Apache-2.0 | `record_origins`（逐路径记录来源层，`:9`）+ `version_for_toml`（canonical 排序后 SHA-256，`:56`） | Kiana 已有等价物（`layers.rs:588`/`:618`/`:798-800`），只抄“写入前用同一算法算指纹、值相同则指纹相同”的约定与 `sha256:` 输出约定 | `crates/kiana-config/src/settings/mod.rs` |
| `codex/codex-rs/config-schema/src/main.rs:1-43` | Apache-2.0 | 独立二进制的薄封装：把 config crate 的 schema 写到固定文件，供 golden 比对 | Rust：`kiana config schema --out <path>` + `tests/snapshots/config_schema.snap` 黄金文件；真正 schema 由 `FieldSchema::to_json_schema` 提供 | `crates/kiana-coding-agent/src/cli/settings_command.rs` |
| `crates/kiana-session/src/permission_audit.rs:1-41`（本仓库，MIT） | MIT | jsonl 审计：`<path>.lock` 互斥（`:26-30`）、`kiana_json::js_object::stringify`（`:31`）、append+flush+`sync_data`（`:32-39`）、失败不影响主流程 | 照搬结构，路径换成 `<agentDir>/audit/config.jsonl`，记录 schema 换成配置事件；把“拿不到锁就跳过”改成有界重试（AC17/AC18） | `crates/kiana-config/src/settings/audit.rs`（新） |

**没有可抄源、必须自写**的部分：`kiana config` 子命令的中文帮助文本与退出码表；`kiana config schema` 的字段序与 golden；`kiana doctor --json` 的 `config.layers[]` 形状（含原始层不迁移语义）；Kiana `ConfigChange` 事件/`ConfigChangeOutcome` 与 session 层的接线（ClaudeCode 是单进程 TS，无 Rust 侧对应）；`PermissionMode::parse` 别名校验；watcher heartbeat；防抖与 LocalSet 的集成。

---

## 验收条件

通用约定：所有新增 JSON 输出经 `kiana_json`（`js_object::stringify` 单行 + `\n`；`--pretty` 用 `stringify_pretty(_, 2)`），键名 camelCase；指纹统一 `sha256:<64hex>` 或 `null`；所有测试用 `cargo nextest run -p <crate> -E 'test(<name>)'`；快照只放 `kiana-coding-agent`（该 crate 有 insta），`*.snap` 提交、`*.snap.new` 不入库；CLI 测试统一用 `CARGO_BIN_EXE_kiana`、隔离的 `HOME`/`KIANA_CODING_AGENT_DIR` 与临时 cwd，并在无 TTY、stdin 关闭的 headless 环境运行；项目作用域写入必须带 `--approve`（或预置信任），否则会被信任门拒绝。

退出码统一：`0` = 成功且无诊断；`1` = 有诊断/校验失败/IO 失败；`2` = 用法错误（未知子命令、缺参数、非法 `--scope`、只读 scope）；`3` = `config_conflict`。`ok` 字段 = `diagnostics.is_empty()`（`validate`）或操作成功（其余）。

### A. schema 与诊断

**WP03-AC01 单一类型真源、不漂移**
- 场景：Given `SettingsInput` 的 61 个键与 `Settings` 的 59 个键，When 取各自的 `field_schema(key)`，Then 每个键都存在；`strict_settings_schema()` 的根键集合 = `Settings::known_keys()` ∪ 14 个 policy/hook 额外键（`permissions,hooks,continuity,cron,allowManagedPermissionRulesOnly,allow_managed_permission_rules_only,allowManagedHooksOnly,allow_managed_hooks_only,disableBypassPermissionsMode,disable_bypass_permissions_mode,allowedMcpServers,allowed_mcp_servers,deniedMcpServers,denied_mcp_servers`），且 `allow_unknown=false`。
- 反向：现有布尔校验器仍忽略未知根键；同一批“已知键 + 非法值”fixture 上，`settings_schema_accepts` 与 strict 校验结论一致（都拒绝），唯一允许的差异是未知键（布尔忽略、strict 报 `unknown-field`）。
- 验证：`crates/kiana-config/tests/config_validation.rs::every_known_key_has_typed_schema`、`::strict_schema_extra_keys_are_exactly_the_14_policy_keys`、`::boolean_validator_and_strict_agree_on_known_keys`；`cargo nextest run -p kiana-config -E 'test(config_validation)'`。
- 通过：14 个额外键集合逐字相等；`Settings`/`SettingsInput` 中没有任何已知键映射到 `FieldKind::Any`（已核对 `schema.rs:835-990` 的 61/59 个字段，全部是具体类型；若将来新增任意值键，必须在本 AC 的常量里逐项列出并注明理由，初始列表为空）；`tests/config_schemas.rs` 的 61/59 键锁与其未知键接受测试保持不变并通过。

**WP03-AC02 未知键 warning + 拼写建议**
- 场景：`{"theem":"dark"}` → 一条 `code=unknown-field`、`severity=warning`、`keyPath="theem"`、`suggestion="theme"` 的诊断；`{"permissions":{"alloww":[]}}` → `keyPath="permissions.alloww"`、`suggestion="allow"`；`{"zzzzz":1}` → `suggestion=null`。
- 验证：`config_validation.rs::unknown_key_suggests_nearest_known_key`；`::unknown_key_in_closed_object_reports_nested_path`；`::unknown_key_without_close_match_has_no_suggestion`。
- 通过：建议算法 = ASCII 小写化后的 Levenshtein 距离 ≤2；同距离时按候选字符串字节序升序取第一个（确定性）；`suggestion` 是裸键名（不含路径前缀）；根键与 `permissions` 的封闭对象都适用。

**WP03-AC03 类型错误带 file:line:column 与 expected/received**
- 场景：文件内容 `{\n  "theme": 123\n}` → `code=invalid-type`、`line=2`、`column=12`（`123` 的起始列）、`expected="String"`、`received="number"`、`severity=warning`（用户层）。
- 验证：`config_validation.rs::type_error_points_to_value_span`；`::policy_type_error_uses_key_span_for_unknown_but_value_span_for_type`。
- 通过：line/column 为 1-based，且使用 `JsonSpanIndex` 的 **value** 起点（不是 key 起点）；`message` 精确为 `expected String, but received number`；`received` 取 `null|boolean|number|string|array|object`。

**WP03-AC04 枚举/别名非法值给出合法集合**
- 场景：`{"transport":"carrier-pigeon"}` → `code=invalid-value`、`suggestion` 同时含 `"auto"`、`"sse"`、`"websocket"`、`"websocket-cached"`（`TransportSetting` 的 kebab-case 4 值，声明顺序）；`{"permissions":{"mode":"yolo"}}` → `code=invalid-value`，`suggestion` 含 5 个 canonical 权限模式 `read-only,workspace,default,accept-edits,bypass`。
- 兼容反向：`{"permissions":{"mode":"plan"}}`、`{"permissions":{"mode":"acceptEdits"}}`、`{"permissions":{"defaultMode":"bypass-permissions"}}` 均**不**产生诊断（`PermissionMode::parse` 接受别名）。
- 验证：`config_validation.rs::invalid_enum_lists_allowed_values`、`::permission_mode_aliases_are_accepted`。
- 通过：`suggestion` 文本由校验器统一格式化为 `expected one of "a", "b", …`，值顺序 = 类型声明顺序（TransportSetting 按 `schema.rs:297-302`，PermissionMode 按 `crates/kiana-permissions/src/mode.rs:10-56`）；别名不进入 `allowed` 列表，但校验必须放行。

**WP03-AC05 分层严格性：策略层 error 且拒绝合并、用户层 warning 继续合并**
- 场景：同一份含 1 个未知键 + 1 个类型错误的文件，(a) 作为 `Project` 层 → 2 条 warning，合并继续，`merged.value()` 含该文件其它合法键；(b) 作为 `Managed` 层 → 同两条诊断升级为 `severity=error`，该层**不参与合并**，`diagnostics()` 保留它们，并新增一条 `code=layer-rejected`、`keyPath=""` 的诊断。
- 验证：`crates/kiana-config/tests/config_validation.rs::policy_layer_errors_reject_layer_but_user_layer_warns`；`::rejected_policy_layer_is_marked_in_layer_fingerprints`。
- 通过：warning/error 数量与 severity 精确；被拒层的键不出现在合并结果，`merged.origin("theme")` 不再指向被拒层；`layer_fingerprints()` 仍列出该层（便于诊断），但其 `applied=false`；`layer-rejected` 的 message 含层来源与诊断条数。策略层只有 `invalid-type`/`invalid-value`/`unknown-field`（`severity=Error`）触发拒绝；`deprecated-key` 与 warning 不触发；解析错误仍走 `LayerLoadError::Parse`，不进入合并。
- 说明：这是**新增**的拒绝行为（现状 `resolve()` 合并所有层，`layers.rs:505-553`）。解析错误（`LayerLoadError::Parse`）仍按现有路径收集，不进入合并。策略层被拒是否应 fail-closed 见 Q9。

**WP03-AC06 弃用键告警（且不误报迁移键与现行键）**
- 场景：Given `{"queueMode":"all","websockets":true,"retry":{"maxDelayMs":1000},"shellPath":"/bin/zsh"}`，When 校验原始文本（迁移**前**），Then 3 条 `code=deprecated-key` 指向 `queueMode`/`websockets`/`retry.maxDelayMs`，`shellPath` 与 `$schema` **没有**任何诊断。
- 验证：`config_validation.rs::deprecated_migration_keys_warn_before_migration`；`::current_keys_are_not_reported_deprecated`；`::deprecated_keys_are_not_also_unknown`。
- 通过：3 条诊断的 `suggestion` 分别是 `steeringMode`/`transport`/`retry.provider.maxRetryDelayMs`；对同一 value 在测试内调用 `migrate_settings` 并用 `kiana_json::js_object::stringify` 重新序列化后再校验，deprecated 与 unknown-field 都消失；`websockets` 的迁移目标按 `migrations.rs:109-129` 的实际映射描述（布尔 → `transport` 的 `websocket`/`sse`），`suggestion` 只给顶层 canonical 键 `transport`。

**WP03-AC07 `kiana config validate --json` 契约与退出码**
- 场景：临时 cwd + 隔离 agent dir，project 文件含 1 个类型错误（`theme: 123`）+ 1 个未知键；user 文件干净；无策略层文件（策略层由 AC05 的库级用例覆盖，CLI 测试不写 `/etc/kiana`）。stdin 关闭、stdout 非 TTY。
- 验证：`crates/kiana-coding-agent/tests/config_cli.rs::validate_json_reports_diagnostics_and_exit_code`；insta 快照 `config_cli__validate_json.snap`。
- 通过：stdout 为单行 JSON `{"ok":false,"diagnostics":[{"file","scope","line","column","keyPath","severity","code","message","suggestion","docLink"},…],"fingerprint":"sha256:<64hex>"}`；字段集合精确（多/少字段都失败）；`ok=false` 且 exit `1`（有 warning 也算 findings）；干净目录 exit `0`、`ok:true`、`diagnostics:[]`；非法参数/未知子命令 exit `2`；`fingerprint` 是**原始层**（不迁移）聚合指纹，解析失败的文件不参与聚合但仍出现在 diagnostics；空 `suggestion`/`docLink` 输出 `null`。

**WP03-AC08 存量配置兼容（不误伤）**
- 场景：Given 两个 fixture：(a) `legacy_dirty_settings.json`：UTF-8 BOM、显式 `null` 字段、未知扩展键、`$schema`、`queueMode`/`websockets`/`retry.maxDelayMs` 迁移键；(b) `legacy_array_root.json`：顶层数组。When `kiana config validate --json`，Then 没有任何 `severity=error`；未知扩展键仅 warning；迁移键仅 deprecated warning；顶层数组只产生 1 条 `invalid-type`（不 panic、不误报 unknown）。
- 验证：`config_validation.rs::legacy_settings_file_has_no_error_diagnostics`、`::array_root_yields_single_type_warning`；fixture `crates/kiana-config/tests/fixtures/legacy_dirty_settings.json`、`legacy_array_root.json`。
- 通过：`diagnostics.iter().all(|d| d.severity != Error)`；BOM 被剥离（与 `regression_8337_utf8_bom_parsing.rs` 行为一致）；退出码按 AC07 为 `1`（有 warning）+ `ok:false`；`kiana config get` 对同一目录仍能返回其它合法键（合并路径不被脏文件阻断）。

### B. 写入、冲突与 CLI

**WP03-AC09 `kiana config get` 契约**
- 场景：`kiana config get theme --json`，项目层设 `theme=dark`，用户层设 `theme=light`。
- 验证：`config_cli.rs::get_reports_value_origin_and_fingerprint`；`crates/kiana-config/tests/config_write.rs::get_uses_merged_layers`。
- 通过：JSON `{"key":"theme","value":"dark","origin":"project","scope":null,"file":"<abs>","fingerprint":"sha256:<64hex>"}`；`--scope global` 时 `value:"light","origin":"user","scope":"global"`，`fingerprint` 是 user 文件的单文件指纹；不存在的键 → `{"key":"nope","value":null,"origin":null,"scope":null,"file":null,"fingerprint":null}` 且 exit `0`；`kiana config get nope`（无 `--json`）打印 `null` 且 exit `0`；`--scope managed` **允许**（读操作可过滤只读层）：返回 `scope:"managed"`，文件不存在时 value/origin/file 为 null、exit 0；`--scope` 取值全集 = 9 个 `ConfigLayerSource` 字符串，非法值 exit 2。
- 通过（续）：`origin` 取 `ConfigLayerSource::as_str()`；`value` 是迁移后的运行期合并值；`file` 对 Builtin/CliFlag/Session 为 `null`。

**WP03-AC10 `kiana config set` 原子写 + 字节稳定 + 只读拒绝**
- 场景：(a) 空项目目录执行 `kiana config set theme dark --scope project --approve`；(b) 目标文件已存在但 chmod `0444`，再执行同命令。
- 验证：`config_cli.rs::set_writes_atomic_bytes_and_returns_fingerprint`、`::set_refuses_read_only_file`；黄金字符串 `config_cli__set_theme.golden`；库级 `config_write.rs::persist_uses_atomic_rename`。
- 通过：(a) 文件字节精确等于 `{\n  "theme": "dark"\n}`（**无结尾换行**，2 空格缩进，键序=插入序）；目录内无 `*.tmp*`/`*.bak*` 残留；`--json` 返回 `{"key":"theme","value":"dark","scope":"project","fingerprint":"sha256:<64hex>","modified":true}`，指纹等于对该文件 canonical JSON 计算的 D6 指纹；第二次同值 set 不写盘（文件 mtime 不变），`modified:false`，字节与指纹不变；文件原 mode 保留。(b) exit `1`，stderr 含 `read-only or not a regular file`（`storage.rs:329-352` 的既有错误），文件字节/mtime 不变，audit 只有 `rejected` 记录。

**WP03-AC11 set 校验拒绝，不写盘**
- 场景：`set theme 123`、`set transport carrier-pigeon`、`set permissons.allow '[]'` 三组。
- 验证：`config_cli.rs::set_rejects_invalid_values_without_writing`；`config_write.rs::set_value_validates_before_write`。
- 通过：三次均 exit `1`；stderr 含对应 `code`（`invalid-type`/`invalid-value`/`unknown-field`）与 `suggestion`（`permissons` → `permissions`）；文件字节与指纹前后完全一致（mtime 也不变）。
- **值类型规则（否则 `set theme 123` 不可实现）**：位置参数默认按“JSON 字面量优先”解析——能解析成 JSON 对象/数组/数字/布尔/`null` 的按对应类型，否则按字符串；要强制字符串用 `--string`，要显式传 JSON 用 `--json-value '<json>'`。测试必须同时覆盖 `set theme 123`（number → 拒绝）与 `set trackingId 123 --string`（string → 成功）以及 `set trackingId 123 --json-value '"123"'`（string → 成功）。

**WP03-AC12 指纹冲突 `config_conflict`**
- 场景：先 `get --json` 取指纹 F0，外部改写文件，再用 `set ... --expected-fingerprint F0`；另有一组 F0 匹配时成功。
- 验证：`config_cli.rs::set_with_stale_fingerprint_fails_with_conflict`；`crates/kiana-config/tests/config_write.rs::expected_fingerprint_mismatch_does_not_write`。
- 通过：exit `3`；stdout（`--json`）`{"ok":false,"code":"config_conflict","expected":"sha256:…","actual":"sha256:…"}`；文件未被修改；`<agentDir>/audit/config.jsonl` 最后一行 `action:"conflict"`；不带 `--expected-fingerprint` 时正常写入（由 AC10 覆盖）；目标文件不存在时指纹为 `null`，`--expected-fingerprint none` 表示“断言不存在”，否则冲突。

**WP03-AC13 并发写不丢更新**
- 场景：两个进程同时 `set` 不同键（`theme` 与 `hideThinkingBlock`），对同一 project 文件各 20 轮。
- 验证：`crates/kiana-coding-agent/tests/config_cli.rs::concurrent_sets_preserve_both_keys`（`std::process::Command` 循环，两个子进程交替启动；`with_lock` 已用带重试的阻塞锁，`storage.rs:133-185`）。
- 通过：40 次全部 exit 0；最终文件同时含两个键且键序为首次插入序；每一次写后文件都是合法 JSON；无临时文件残留；不出现 `config_conflict`（未传 expected）。

**WP03-AC14 崩溃恢复：写到一半不损坏原文件**
- 场景：(a) 在 `write_settings_atomic` 的 temp 写入成功、`persist` 之前注入失败；(b) 子进程 `kiana config set` 在写盘期间被 `SIGKILL`（20 次，随机 1–20 ms）。
- 验证：(a) `crates/kiana-config/src/settings/storage.rs` 的单元测试 `settings::storage::tests::persist_failure_keeps_original_bytes`（把 `write_settings_atomic` 拆成 `write_settings_atomic_impl(path, contents, persist_fn)`，测试传返回 `Err` 的 `persist_fn`；`#[cfg(test)]` 可见，不需要自定义 `SettingsStorage`）；(b) `config_cli.rs::sigkill_during_set_never_corrupts_file`。
- 通过：(a) 原文件字节不变、可解析；父目录条目集合前后相同（`NamedTempFile` Drop 清理）；(b) 每次 kill 后 `settings.json` 要么是旧字节要么是新字节，始终是合法 JSON；随后一次正常 `set` 成功；进程退出码为信号（非 0）但不影响断言。
- 说明：自定义 `SettingsStorage` 无法拦截自由函数 `write_settings_atomic`，所以必须用内部注入点；`tempfile::NamedTempFile` 已在依赖中，不新增依赖。

**WP03-AC15 `kiana config explain` 契约**
- 场景：`explain permissions.mode --json`，managed 设 `default`、user 未设、project 设 `accept-edits`。
- 验证：`config_cli.rs::explain_reports_schema_effective_value_and_layers`；`crates/kiana-config/tests/config_validation.rs::explain_layers_are_precedence_ascending`。
- 通过：`{"key":"permissions.mode","type":"enum","allowed":["read-only","workspace","default","accept-edits","bypass"],"value":"accept-edits","origin":"project","layers":[{"source":"builtin","hasValue":false,"path":null,"value":null},…,{"source":"managed","hasValue":true,"path":"/etc/kiana/managed-settings.json","value":"default"},…,{"source":"project","hasValue":true,"path":"<abs>","value":"accept-edits"},…],"fingerprint":"sha256:<64hex>","docLink":"<kiana docs>"}`；`layers` 恰好 9 层、顺序=precedence 升序（`builtin,system,managed,enterprise,user,project,local,cli-flag,session`）；`allowed` 是 canonical 5 值（别名不进列表）；未知键 → exit `1` + `suggestion`；`type` 取 `enum|string|boolean|number|object|array`。

**WP03-AC16 `unset`、只读 scope、信任门与用法错误**
- 场景：(a) `unset theme --scope project --approve`（存在则删除，不存在则 no-op 且 `modified:false`）；(b) `set theme dark --scope managed`；(c) `set theme`（缺值）；(d) `--scope bogus`；(e) 未受信项目 `set theme dark --scope project`。
- 验证：`config_cli.rs::unset_removes_key_and_is_idempotent`、`::read_only_scope_is_rejected`、`::usage_errors_exit_two`、`::untrusted_project_write_is_rejected`。
- 通过：(a) 键消失、其余键顺序不变、exit 0；(b) exit `2`、stderr 含 `read-only`、文件不变；(c)(d) exit `2` 并打印一行 usage（`config_command_usage()`，`package_manager_cli.rs:1094`）；(e) exit `1`、stderr 含 `PROJECT_NOT_TRUSTED_WRITE_MESSAGE`（`settings/mod.rs` 现有常量）、文件不变；五例均不写 audit 的 `write` 记录，(b)(c)(d)(e) 只记 `rejected`，(a) 的 no-op 记 `noop`。

### C. 审计

**WP03-AC17 `audit/config.jsonl` 记录、脱敏与并发**
- 场景：`set httpProxy http://user:sk-live-abc123@proxy:8080 --scope project --approve`（Kiana 确有 `httpProxy` 键，`schema.rs:890`；不使用不存在的 `env.API_KEY`）、一次冲突、一次被 hook 阻塞。
- 验证：`crates/kiana-config/tests/config_audit.rs::appends_redacted_record_for_each_config_mutation`；`::concurrent_appends_keep_lines_intact`（两个线程各 50 条；`FileLock` 语义按 open file description，同进程重开也会冲突，见 `crates/kiana-core/src/file_lock.rs:1-14`）。
- 通过：每行是合法 JSON，字段集合 `{"version","ts","actor","action","scope","file","key","oldHash","newHash","fingerprint","result"}`（`version:1`）；`oldHash`/`newHash` 为 `sha256:<64hex>` 或 `null`；整文件不含 `sk-live-abc123`（字符串搜索）；`ts` 为 RFC3339 UTC；100 行全部可解析、无交错截断；行尾 `\n`；Unix 下文件 mode `0600`；写入用有界重试（例如 50 次 × 5 ms），重试耗尽返回错误而不是静默丢记录。
- `key` 为点分 key path；多键变更（迁移/删除恢复）用 `key:null` 且 `action:"migrate"`，`keys` 详情放 `detail` 字段（可选，不影响字段集合断言时——快照只锁定必选集合）。

**WP03-AC18 审计失败不影响主操作**
- 场景：把 `<agentDir>/audit` 建成一个**普通文件**（不是目录），再执行 `set`（`create_dir_all` 返回 ENOTDIR；该手法在 root 下也有效，不依赖 chmod）。
- 验证：`config_audit.rs::audit_failure_does_not_fail_the_write`；`crates/kiana-coding-agent/tests/doctor.rs::doctor_reports_config_audit_warn`。
- 通过：`set` 仍 exit 0 且文件已写；stderr 有一条 warning（含 `audit unavailable`）；`kiana doctor --json` 的 `config.audit.status` 为 `warn`（不是 `fail`），doctor 整体 exit 仍 0；另测：另一个进程持有 `<path>.lock` 300 ms 时 append 在重试耗尽后返回错误、`set` 仍成功。

### D. 热加载

**WP03-AC19 250 ms 防抖与 ConfigChange 事件字段**
- 场景：Given 已启动 watcher，When 在 200 ms 内连续 5 次改写同一 `settings.json`，Then 只产生 1 个 `ConfigChange`。
- 验证：`crates/kiana-config/tests/config_watch.rs::debounces_burst_into_single_change`（纯 `Debouncer` + `tokio::time::pause/advance`，`test-util` 已是 dev-dependency）；`::emits_change_with_file_scope_keys_fingerprint`（真实 watcher + 10 s 超时）。
- 通过：事件计数=1；JSON `{"kind":"modify","file":"<abs>","scope":"project","keys":["theme"],"fingerprint":"sha256:<64hex>"}`；`keys` = 重载前后**合并配置**的顶层键对称差（值变化也算），无变化时为 `[]`；防抖按文件独立计时（两个文件各变 = 两个事件）；`fingerprint` 等于重载后 `MergedConfig::fingerprint()`；250 ms 窗口内不提前发，窗口结束后 ≤50 ms 内发；事件结构体与 D7 一致（不包含 `applied`/`blockReason`）。

**WP03-AC20 内部写抑制 5 s（命中即消费）**
- 场景：`kiana config set theme dark` 成功（内部写）→ 等待 watcher 观察到该内部事件并完成消费（测试通过 `InternalWrites` 的 armed 计数或 watcher 的内部事件通道确认，最多 2 s，不用固定 sleep）→ 外部改写同一文件（仍在 5 s 窗口内）→ 再等 5 s 后再次外部改写。
- 验证：`config_watch.rs::suppresses_internal_write_within_window`、`::external_change_after_suppressed_event_emits`、`::symlinked_global_settings_matches_internal_mark`。
- 通过：内部写不产生 `ConfigChange`（但产生 audit `write`）；内部事件被 watcher 消费后的外部改写**必须**产生 1 个 `ConfigChange`（`consumeInternalWrite` 命中即删除标记，见 `internalWrites.ts:21-33`，不得吞掉后续真实外部改动）；第二轮外部改写同样产生事件；抑制按 canonicalize 后的路径双向比较（Global 文件是符号链接时，watcher 路径与内部标记路径必须归一化到同一目标）。

**WP03-AC21 删除宽限 1.7 s**
- 场景：(a) 删除 `settings.local.json` 后 800 ms 内重建；(b) 删除后不再重建。
- 验证：`config_watch.rs::deletion_within_grace_is_coalesced_with_recreate`、`::deletion_after_grace_emits_removal_change`。
- 通过：(a) 只发 1 个事件，`kind:"modify"`、`keys` 含重建文件内容对应的键、无 `kind:"remove"`；(b) 1.7 s ± 100 ms 后发 1 个 `kind:"remove"` 事件，`keys` 按 AC19 同一口径 = 重载前后合并配置的顶层键对称差（删除后回落导致变化的键；若低层同值则为 `[]`），`fingerprint` 为重载后的合并指纹，值回落到低层。

**WP03-AC22 ConfigChange hook 阻塞与策略层例外**
- 场景：(a) 项目 `.kiana/settings.json` 配 `{"hooks":{"ConfigChange":[{"matcher":"project_settings","hooks":[{"type":"command","command":"exit 2"}]}]}}`，外部改 theme；(b) 同样的 hook 匹配 `policy_settings`，管理员改 `/etc/kiana/settings.json`；(c) hook 命令 `sleep 5`、`timeout:1`，外部改 theme（超时负例）。
- 验证：hook 执行层 `crates/kiana-hooks/tests/hooks_integration.rs::config_change_hook_exit_two_denies`（断言 stdin 含 `hook_event_name:"ConfigChange"`、`source:"project_settings"`、`file_path`，且 `HookOutcome.decision == Deny`）、`::config_change_hook_timeout_is_warning`；应用层 `crates/kiana-session/tests/`（或 `kiana-config/tests/config_watch.rs` 的集成用例）`::blocked_config_change_does_not_apply`、`::policy_config_change_is_never_blocked`、`::timed_out_config_change_hook_does_not_block`。
- 通过：(a) 内存 settings 保持旧值、`ConfigChangeOutcome.applied=false`、`blockReason` 为 hook 的 stderr、UI/日志一条 warning；audit `action:"blocked"`；文件仍在磁盘上（不自动回滚）。Hook 使用**变更前**已生效的 hooks（从当前合并配置读取），新文件里的 hooks 不能给自己放行。(b) 变更照常应用，`applied=true`，hook 仍执行（用于审计）但非 `Passthrough` 决策被 runner 强制降级为 `Passthrough`，只记 warning。(c) 超时按既有 runner 语义只产生 warning（`runner.rs:530-537`），`applied=true`、`blockReason:null`、warning 含 `timed out`，audit 无 `blocked` 记录。
- 实现点：`HookEvent::ConfigChange` 必须加入 `ALL`（变 11）、`as_str`/`from_name`、`matcher_field() -> Some("source")`、`matcher_field()` 在 `:78-89`、`blocks_on_exit_two()` 在 `:92-101`；`HookOutcome` 的决策按现有 `HookDecision::Deny` 处理。

**WP03-AC23 端到端生效与信任门**
- 场景：(a) 已受信项目，外部把 project `theme` 改为 `light`；(b) 未受信项目，外部改写 `.kiana/settings.json` 的 `permissions`；(c) headless（无 UI）已受信会话，外部改 project `theme`。
- 验证：`crates/kiana-interactive/tests/interactive_mode_config_reload.rs::external_settings_edit_applies_theme_within_one_second`（沿用 `interactive_mode_reload.rs:505` 的断言方式）；`crates/kiana-session/tests/`（或 config_watch 集成）`::untrusted_project_edit_never_applies`、`::headless_session_applies_config_change_without_ui`。
- 通过：(a) 1 s 内 `theme()` 返回新值、渲染颜色随之变化；(b) 不产生任何应用级变更，只发 1 个提示（`project settings changed but the project is not trusted`），audit `action:"skipped"`，且不执行项目 hook；(c) 无 UI/headless 会话仍完成配置应用（不依赖交互式渲染）。

**WP03-AC24 watcher 降级、重试与 heartbeat**
- 场景：(1) `<cwd>/.kiana` 目录不存在时启动；(2) 启动后删除该目录再重建；(3) 空闲 5 s。
- 验证：`config_watch.rs::missing_directory_is_retried_without_panic`；`::recreates_watch_after_directory_returns`；`::heartbeat_is_fresh_while_idle`；`doctor.rs::doctor_reports_config_watch_from_heartbeat`。
- 通过：启动不 panic、不刷错误（每 5 s 最多一条 debug 日志，常量 `FS_WATCH_RETRY_DELAY_MS`）；目录重建后 ≤6 s 开始收到事件；watcher 每 5 s 写 `<agentDir>/state/config-watch.json`（`{"version":1,"pid","startedAt","lastEventAt"}`，其中时间戳为 RFC3339 UTC、`pid` 为数字，kiana_json；临时状态文件，可删除、无迁移）；doctor 读取：heartbeat ≤15 s 且 pid 存活 → `ok`；过期 → `warn`；文件不存在 → `unavailable`（不是 `fail`，不影响 doctor 退出码）。

### E. 视图

**WP03-AC25 `kiana doctor --json` 层级视图（原始层，不迁移）**
- 场景：默认目录（global+project 文件都存在、policy 层都不存在）+ 一个含未知键的 project 文件。
- 验证：`crates/kiana-coding-agent/tests/doctor.rs::doctor_json_includes_config_layer_view`；insta 快照 `doctor__json_layers.snap`、`doctor__layers_human.snap`。
- 通过：顶层精确为 `{"ok":bool,"checks":[…],"config":{"fingerprint":"sha256:<64hex>","layers":[{"source","path","exists","keys","fingerprint","strict","applied","diagnostics"}],"watch":{"status","detail"},"audit":{"status","detail"}}}`；`layers` 顺序=precedence 升序且 9 层齐全；`path:null` 对 Builtin/CliFlag/Session 与不存在的层，`exists:false` 对不存在的文件；`keys` 是该层顶层键数（层值不是对象时按 0）；`fingerprint` 是该层 canonical JSON 的 `sha256:` 或 `null`；`strict` 对 System/Managed/Enterprise 为 true、其余 false；`applied=false` 仅用于被拒层；未知键诊断出现在 `layers[project].diagnostics`；`config.fingerprint` 是**原始层**聚合指纹（D9），不触发迁移；exit code 仍遵守“任一 FAIL → 1”，WARN 不影响；不带 `--json` 时人读输出包含同一层级表；输出中不含任何凭据值（复用现有隐私断言）。
- 实现口径：以 `ConfigLayerSource::ALL`（`layers.rs:93`）与 `standard_path()`（`:154`）合成 9 个条目（`Builtin/CliFlag/Session` 与不存在的文件 `path:null`、`exists:false`）；层的 `value`/`diagnostics` 取 `ConfigLayers::load_standard(cwd)`（默认模式由 `LayerLoadMode::default_for` 决定，`layers.rs:254`）的原始层，不迁移；`applied` 取 `resolve().layer_fingerprints()` 的标记。`config.audit`：目录与文件都不存在 → `ok`（detail `no audit records yet`）；存在但不可读/不可解析 → `warn`。

**WP03-AC26 `/config`、`/doctor` 与 `kiana packages` 改名**
- 场景：(a) 交互式输入 `/config`；(b) `/doctor`；(c) `kiana config`（无子命令）；(d) `kiana config -l`；(e) `kiana packages --help`。
- 验证：`crates/kiana-interactive/tests/interactive_mode_config_reload.rs::config_slash_opens_same_settings_panel`；`crates/kiana-core/src/slash_commands.rs` 的单测（命令表长度与顺序）；`crates/kiana-coding-agent/src/package_manager_cli.rs` 的单测 `legacy_config_routes_to_packages_with_deprecation`（纯函数 `classify_config_invocation(&[String]) -> ConfigRoute{Packages{local,trust},DeprecatedHelp,_}`，不启动 TUI）、golden 测试 `tests/golden/package_help/config.txt`/`packages.txt`。
- 通过：(a) 打开与 `/settings` 相同的只读设置选择器（Kiana 的 `SettingsSelectorComponent` 没有 tab 概念，不引入 tab；断言面板标题与渲染行集合与 `/settings` 完全一致）；(b) 打印 11 项检查并把 FAIL 计数显示到状态行（不 panic；斜杠命令没有进程退出码，不 assert exit code）；实现上 `CheckStatus`/`Check` 移到 `crates/kiana-core/src/doctor.rs` 的共享类型（`kiana-interactive` 不依赖 `kiana-coding-agent`，不能反向调用 `doctor::collect_checks`），由宿主在启动时把 `collect_checks()` 的 `Vec<Check>` 通过 `InteractiveModeOptions` 注入；`/doctor` 渲染该快照 + 实时 `config` 视图。测试用合成的 11 条 `Vec<Check>` 直接调用渲染函数（不启动 TUI）；(c) 分类结果为 `Packages{local:false}` 且 `deprecated=true`，stderr 一行 `"kiana config" is deprecated; use "kiana packages"`；(d) 同上且 `local:true`、trust 参数保留；(e) `kiana packages --help` 与 `kiana config --help` 除 usage 行外逐字相同（`render_config_command_help(invoked_as)` 参数化 usage 为 `kiana config …` / `kiana packages …`），golden 分别为 `config.txt` 与 `packages.txt`；`kiana config` 的真实 TUI 启动不在此包单测（由 WP20 的 pty 集成覆盖）；斜杠命令表 25 → 27 项，新增 `config`、`doctor`，其余项顺序不变。

### F. schema 输出

**WP03-AC27 `kiana config schema` 契约**
- 场景：`kiana config schema --json` 与 `kiana config schema --out <tmp>/schema.json`，连续执行两次。
- 验证：`config_cli.rs::schema_json_is_deterministic_and_complete`；黄金文件 `tests/golden/config_schema.json`（普通逐字节比较，不用 insta 也可）。
- 通过：JSON Schema（draft-07 子集）经 `kiana_json` 输出；根 `type:"object"`、`additionalProperties:false`、`properties` 含 `Settings::known_keys()` 全部 59 项 + 14 个 policy/hook 额外键；`transport` 的 `enum` 为 4 个 kebab 值，`permissions.mode`/`defaultMode` 为 `type:"string"` 且 `x-kiana-allowed` 列 canonical 5 值（避免把别名写死进 JSON Schema）；两次输出字节相同；`--out` 用 tempfile + rename，失败不留半截文件；`--out` 目标不可写 → exit 1、不产生文件；`--pretty` 与默认单行都稳定。

**WP03-AC28 配置文件路径漂移：注释修正与错位文件诊断**
- 场景：`crates/kiana-config/src/settings/layers.rs:79` 的 `ConfigLayerSource::User` 注释与 `crates/kiana-session/src/agent_session/setup.rs:45` 的模块注释仍写 `~/.kiana/settings.json`，实际读取的是 `<agentDir>/settings.json`（默认 `~/.kiana/agent/settings.json`，`core/config.rs:1638-1666`）。另有用户把设置放在 `~/.kiana/settings.json` 且文件非空。
- 验证：
  1. 源码注释修正：两处均改为 ``<agentDir>/settings.json``，不再出现字面量 `~/.kiana/settings.json`（`grep -rn '~/.kiana/settings.json' crates/kiana-config/src/settings/layers.rs crates/kiana-session/src/agent_session/setup.rs` 为空）；
  2. `crates/kiana-config/tests/config_diagnostics.rs::legacy_user_settings_path_is_diagnosed_not_loaded`：临时 `HOME` + `KIANA_CODING_AGENT_DIR`（`<agentDir>/settings.json` 写 `defaultModel:"agentdir"`；`~/.kiana/settings.json` 写 `defaultModel:"legacy"`）→ 合并结果 `defaultModel=="agentdir"`，诊断含 `config-file-misplaced` 与建议路径；
  3. `crates/kiana-coding-agent/tests/doctor.rs::doctor_reports_misplaced_user_settings`：`kiana doctor --json` 的 `checks[]` 含该诊断、`status:"warn"`，进程退出码 0。
- 通过：三组断言全过；legacy 文件存在与否都不改变任何键的胜出来源；诊断只含路径与文件大小，不含文件内容；不移动/删除/改写 legacy 文件（测试前后字节与 mtime 相等）。
- 负向：legacy 文件为空 → 不告警；`--no-config` → 不读用户层也不告警；`agentDir` 被显式设为 `~/.kiana`（此时该路径就是正确位置）→ 不告警。
- 兼容：不新增配置键、不新增依赖；无 legacy 文件时 `kiana config validate/explain` 与 `doctor --json` 的输出与 AC07/AC15/AC25 的 golden 逐字节一致。

### DoD（本工作包完成定义）

1. 上述 **28** 条 AC 全部通过。
2. `cargo nextest run -p kiana-config -p kiana-hooks -p kiana-session -p kiana-interactive -p kiana-coding-agent` 零失败；新增/修改的快照已 `cargo insta review` 后提交。
3. `cargo clippy -p kiana-config -p kiana-hooks -p kiana-session -p kiana-interactive -p kiana-coding-agent` 无新增 warning；`cargo fmt --check` 通过（**禁止** `cargo fmt` 改文件）。
4. `cargo test --doc -p kiana-config` 通过（新模块文档示例）。
5. 文档更新：`ARCHITECTURE.md` §4 共享约定新增“配置写入与指纹/ConfigChange/审计”小节；`docs/guide/configuration.md`（或等价文件）新增 `kiana config` 子命令、热加载语义、`audit/config.jsonl` 字段表（含 `version:1`）、`state/config-watch.json`；`docs/guide/troubleshooting.md` 补 doctor 层级视图。若新增依赖，同步 `ARCHITECTURE.md` 附录 A（本方案默认不新增）。
6. 兼容性：`tests/settings_migrations.rs`、`tests/config_schemas.rs`、`tests/settings_manager.rs`、`tests/doctor.rs`（原有 **7** 个用例）全部保持通过，不需要改断言（若确需改，必须在切片说明中记录原因）。**已知需要更新的例外**：`crates/kiana-core` 的斜杠命令表测试因新增 2 项从 25 → 27，需在同一 PR 更新并在 S8 说明。
7. 落盘兼容：既有 `settings.json` 字节格式不变（D5）；新增的 `audit/config.jsonl` 与 `state/config-watch.json` 是新文件，带 `version:1`，无迁移；任何对既有配置文件的格式改动都必须走 WP01 的版本化迁移，本包不做。

---

## 任务切片

> 每片 ≤2 人日，按序执行；每片结束必须自测对应 AC 并跑所在 crate 的 nextest。
> 切片内“落点”均为绝对可定位文件；行号是当前 HEAD 的位置，改动后以符号名为准。

### S1 单一类型真源与诊断模型（2 d）

- **目标**：`settings_object!` 生成每个键的 `FieldSchema`；`strict_settings_schema()` 根键有类型且封闭；`StrictDiagnostic` 具备 severity/code/suggestion/docLink/range；未知键拼写建议；策略层诊断可拒绝层。
- **抄**：`ClaudeCode/src/utils/settings/validation.ts:97-173`（消息归一化）；`validationTips.ts:28-164`（建议表）；`codex/codex-rs/config/src/diagnostics.rs:314-380`（源码片段渲染）。
- **自写**：`FieldTypeSchema` 与 `permissions.mode` 别名校验；`LayerFingerprint.applied` 与 `resolve()` 的拒绝过滤。
- **改**：
  - `crates/kiana-config/src/settings/schema.rs`：`settings_object!` 增加生成 `field_schema(key) -> Option<FieldSchema>`；为 `String/bool/f64/Vec<T>/IndexMap/嵌套结构体/枚举` 实现 `FieldTypeSchema`；`validate_settings_schema` 改为遍历同一字段表但仍忽略未知键（**不加 `#[deprecated]`**）。
  - `crates/kiana-config/src/settings/strict.rs`：`strict_settings_schema()` 用 `field_schema` 替换 `FieldSchema::any()`；`StrictDiagnostic` 扩展 `severity: Severity`、`code: DiagnosticCode`、`suggestion: Option<String>`、`doc_link: Option<String>`、`range: Option<TextRange>`；新增 `suggest_nearest_key`（Levenshtein ≤2 + 字节序 tie-break）；`permissions.mode`/`defaultMode` 用 `PermissionMode::parse` 校验。
  - `crates/kiana-config/src/settings/layers.rs`：`LayerFingerprint` 增加 `applied: bool`；`resolve()` 跳过“strict 且至少有一条字段级 error”的层，并追加 `layer-rejected` 诊断（新行为，见 AC05）。
  - 新增 `crates/kiana-config/src/settings/validation_tips.rs`。
- **AC**：AC01、AC02、AC03、AC04、AC05。
- **前置**：无（AC05 的拒绝行为需要 WP01 的层管线保持现有 API；若 WP01 改了 `resolve()` 签名，以 WP01 为准并在此记录）。

### S2 弃用键与存量兼容（1 d）

- **目标**：弃用键表 + 迁移前后告警不误报；脏文件不误伤。
- **抄**：`codex/codex-rs/config/src/key_aliases.rs:1-126`（结构，不抄表内容）。
- **改**：新增 `crates/kiana-config/src/settings/deprecated.rs`（表由 `migrations.rs` 的 4 组键 + 真实历史键推导，注释里写明“禁止照抄 ClaudeCode 的 shellPath→shell.path”）；`strict.rs` 的 `validate_value` 在 unknown 判定前先查弃用表；`normalize_root` 的顶层数组诊断沿用（AC08）。
- **AC**：AC06、AC08（`validate` 的 CLI 编排在 S4）。
- **前置**：S1。

### S3 写路径统一、指纹冲突与崩溃恢复（2 d）

- **目标**：所有 settings 写走原子写；写前校验；期望指纹冲突；故障注入下原文件完好。
- **抄**：`ClaudeCode/src/utils/file.ts:362-478`；`fsOperations.ts:138-178`；`codex/codex-rs/config/src/fingerprint.rs:1-72`（约定）。
- **改**：
  - `crates/kiana-config/src/settings/storage.rs`：`with_lock` 的写分支改为委托 `write_settings_atomic`（保留读语义与“文件不存在时不加锁”的现有行为，注意写时二次读取合并的分支）；抽出 `write_settings_atomic_impl(path, contents, persist_fn)` 供 AC14 单测；新增 `path_guard`（拒绝设备/FIFO/UNC）。
  - `crates/kiana-config/src/settings/mod.rs`：`persist_scoped_settings`（`:975-1047`）改用 `with_lock_atomic`；新增 `set_value`/`unset_value`/`fingerprint_of_file`（含 `expected_fingerprint`）；`set_value` 在锁内比较 canonical 化后的新旧值，相同则跳过写盘并返回 `modified:false`（AC10）；`commit_permissions` 保持现状（已是原子路径），只把 `with_lock_atomic` 的 symlink 逻辑抽成共享 helper。
- **AC**：AC10（库级原子/mode）、AC12（库级不写）、AC14(a)、AC09（合并读取）。
- **前置**：S1（写前校验调用 S1 的校验器）。

### S4 CLI 子命令 + packages 改名 + schema 输出（2 d）

- **目标**：`kiana config get|set|unset|explain|validate|schema`，`--json`，退出码 0/1/2/3；旧 `kiana config` 转发到 `kiana packages`。
- **抄**：`ClaudeCode/src/tools/ConfigTool/supportedSettings.ts:1-211`、`ConfigTool.ts:1-434`；`codex/codex-rs/config-schema/src/main.rs:1-43`。
- **改**：
  - 新增 `crates/kiana-coding-agent/src/cli/settings_command.rs`（参数解析、值类型规则、输出、退出码、schema 生成）。
  - `crates/kiana-coding-agent/src/package_manager_cli.rs:2059`：抽出纯函数 `classify_config_invocation`；`config` 分支先判子命令，命中则交给新模块；未命中打印弃用并转发；同文件新增 `packages` 命令入口（复用 `handle_config_command_inner`，把 `command == "config"` 放宽为 `config | packages`）；usage 文案在 `:1095`，`render_config_command_help()` 在 `:1103`。
  - `crates/kiana-coding-agent/src/app.rs:322-342` 的分发与 `crates/kiana-coding-agent/src/cli/args.rs:747`/`:751` 的帮助文案同步。
- **AC**：AC07、AC08、AC09、AC10（CLI）、AC11、AC12（CLI）、AC13、AC14(b)、AC15、AC16、AC27、AC26(c)(d)(e)。
- **前置**：S1、S2、S3；**WP02**（`--settings/--config` 与命令路由）。

### S5 配置审计（1 d）

- **目标**：`<agentDir>/audit/config.jsonl` 全事件记录、脱敏、并发安全、失败降级。
- **抄**：`crates/kiana-session/src/permission_audit.rs:1-41`（本仓库）。
- **改**：新增 `crates/kiana-config/src/settings/audit.rs`（`version:1`、有界重试、0600、kiana_json）；在 S3 的写路径、S4 的冲突/拒绝、S7 的阻塞处调用；doctor 增加 `config.audit` 检查项（`doctor.rs:1210`）。
- **AC**：AC17（写/冲突/迁移部分；`blocked` 记录在 S7 完成后补齐）、AC18。
- **前置**：S3、S4。

### S6 热加载 watcher（2 d）

- **目标**：目录级监听 + 250 ms 防抖 + 内部写抑制（命中即消费）+ 删除宽限 + 缺失目录重试 + heartbeat；产出 `ConfigChange`。
- **抄**：`codex/codex-rs/file-watcher/src/lib.rs:30-120, 150-300, 380-470`；`ClaudeCode/src/utils/settings/changeDetector.ts:45-63, 180-260, 268-372, 437-441`；`internalWrites.ts:15-37`。
- **改**：新增 `crates/kiana-config/src/settings/watch.rs`（`Debouncer` 纯状态机 + `InternalWrites` + `SettingsWatcher` 用 `kiana_core::fs_watch::watch_with_error_handler` 监听 `<agentDir>` 与 `<cwd>/.kiana` 目录、按文件名过滤 `settings.json|settings.local.json` + 策略层目录；listener 只做 `Send` 通道发送，LocalSet 任务消费；heartbeat 每 5 s 写 `state/config-watch.json`）；`Cargo.toml` 不需要新依赖（`kiana-core`/`kiana-json` 已在依赖里）。
- **AC**：AC19、AC20、AC21、AC24。
- **前置**：S3（内部写标记需在写路径埋点）。

### S7 ConfigChange hook 与端到端生效（2 d）

- **目标**：`HookEvent::ConfigChange`、`HookInput` 扩展（复用 `source` + 新增 `file_path`）、阻塞语义、策略层不可阻塞；会话/交互式订阅并应用变更。
- **抄**：`ClaudeCode/src/utils/hooks.ts:1659, 4194-4240`；`changeDetector.ts:268-307`（hook 先于 fanOut）。
- **改**：
  - `crates/kiana-hooks/src/event.rs`（`ALL` 变 11、`as_str`/`from_name`/`matcher_field` 返回 `source`、`blocks_on_exit_two` 含 ConfigChange）、`input.rs`（新增 `file_path`；`matcher_value()` 的 `match self.hook_event_name`（`:143-151`）补 ConfigChange → `self.source`）、`runner.rs`（`source == "policy_settings"` 时把非 `Passthrough` 决策降级）。**源字符串映射**：由 watcher/事件层把 `ConfigLayerSource` 映射为 CC 兼容值（System/Managed/Enterprise→`policy_settings`，User→`user_settings`，Project→`project_settings`，Local→`local_settings`），Builtin/CliFlag/Session 不发 hook；不要直接把 `as_str()` 塞进 `HookInput.source`（见 D7）。`HookEvent` 新增变体后，`event.rs` 内所有穷尽 `match`（`as_str` `:52-63`、`matcher_field` `:79-88`、`blocks_on_exit_two` `:94-101`、`feedback_on_exit_two` `:104-110`、`plain_stdout_is_context` `:113-122`、`accepts_additional_context` `:125-136`、`requires_tool_name` `:139-147`）与 `input.rs:143` 都要补分支，编译器会逐个报出；这是本包的已知改动面。
  - `crates/kiana-session/src/agent_session/hooks.rs`：新增 `run_config_change_hooks`（用**变更前**的 hooks）。
  - `crates/kiana-config/src/settings/mod.rs`：`apply_external_change(change) -> ConfigChangeOutcome`（重载 manager → 重建 layers 由 session 完成）。
  - `crates/kiana-session/src/agent_session/setup.rs` + `permissions_api.rs`：订阅 watcher，重建 `workspace_config_layers`（替换 `permissions_api.rs:139` 的“Restart”错误路径）。
  - `crates/kiana-interactive/src/interactive_mode.rs`：在 LocalSet 上消费事件，主题/设置面板刷新（复用 `reload.rs` 的重建顺序，但只重建受影响部分）。
- **AC**：AC22、AC23；补齐 AC17 的 `blocked` 记录。
- **前置**：S6；**WP06**（hook 执行约定）、**WP07**（信任门）。

### S8 doctor 层级视图与斜杠命令（2 d）

- **目标**：`kiana doctor --json` 含 `config.fingerprint|layers[]|watch|audit`；人读输出含层级表；`/config`、`/doctor` 注册。
- **抄**：`ClaudeCode/src/utils/doctorDiagnostic.ts:52-76`；`commands/config/config.tsx:1-6`。
- **改**：`crates/kiana-core/src/doctor.rs`（新模块，`lib.rs` 加 `pub mod doctor;`）新增共享的 `CheckStatus`/`Check` 类型；不复用 `diagnostics.rs`（那里是冻结序列化契约的 ResourceCollision/ResourceDiagnostic）；`crates/kiana-coding-agent/src/doctor.rs` 改为复用它们，并在 `collect_checks` 旁新增 `collect_config_layers`（用 `ConfigLayerSource::ALL` + `standard_path()` 合成 9 层视图，值/诊断取 `ConfigLayers::load_standard` 的原始层、不迁移；`DOCTOR_HELP` 加 `--json`，`is_doctor_command` 允许 `--json`）；`InteractiveModeOptions`（`crates/kiana-interactive/src/interactive_mode.rs:875`）增加 `doctor_checks: Option<Vec<Check>>` 字段并更新其所有构造点，由 `crates/kiana-coding-agent/src/app.rs` 启动交互模式时注入 `collect_checks()` 快照；`crates/kiana-interactive` 新增 `/doctor` 渲染器消费该快照与实时 `config` 视图；`crates/kiana-core/src/slash_commands.rs:114` 表新增两项；`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:889` 特判 `/config` 打开 `/settings` 同一面板（不引入 tab）。
- **AC**：AC25、AC26(a)(b)。
- **前置**：S6（`watch` heartbeat）、S7（`/doctor` 面板数据来源）。

---

## 依赖与开放问题

### 对其它 WP 的依赖

| WP | 依赖性质 | 说明 |
|---|---|---|
| WP01 配置真源 | **硬依赖** | `settings.local.json` 与 System/Managed/Enterprise 的类型化键必须先由 SettingsManager 认知，否则 `set/get --scope local|managed` 与“策略层严格校验”只能读不能写。若 WP01 未完成，S3/S4 的 local/managed 写入部分挂起，AC10/AC12 用 project 层覆盖，AC05 的策略层用例改用 `ConfigLayers::with_layer(ConfigLayer::new(ConfigLayerSource::Managed, value))`（无需写 `/etc`）。 |
| WP02 CLI / profiles | **硬依赖（S4）** | `kiana config` 子命令挂在顶层命令路由上，需与 `--settings`/`--config key=value`/`--profile`/`--no-config` 共存；`kiana packages` 改名需与 WP02 的命令表一致。 |
| WP06 hooks | 接口依赖 | `ConfigChange` 事件变体由本包新增；hook 执行/超时/HTTP/matcher 语义由 WP06 负责。若 WP06 先落地，本包只加变体与调用。 |
| WP07 信任门 | 硬依赖（AC23b） | 未受信项目的 project 变更必须不应用；本包消费其 trust 结论。 |
| WP15 命令与 TUI | 软依赖（S8） | `/config`、`/doctor` 的注册位置与面板约定以 WP15 为准，避免与命令重构冲突。 |
| WP19 运维 | **协调** | doctor 是 WP19 的产品面；本包只加 `config` 视图与 `--json` 字段，最终形状需与 WP19 对齐（见 Q7）。 |
| WP20 集成 | 软依赖 | 端到端（真实终端敲 `/config`、真实文件编辑、`kiana config` 的真实 TUI 启动）由 WP20 的 pty 集成脚本覆盖。 |
| WP21 控制面协议 | 软依赖 | 若桌面端需要配置变更推送，`ConfigChange`/`ConfigChangeOutcome` 需映射到协议事件；本期只保证 Rust 侧事件结构稳定。 |

### 开放问题（需要用户拍板）

1. **是否允许新增 `serde_path_to_error` 依赖？** 允许的话，深层结构体字段错误可以精确到嵌套键路径（codex 的做法，`config/src/diagnostics.rs:157`）；不允许则用现有 `JsonSpanIndex` 的 value 起点 + serde 语法位置（本方案默认，AC03 已按此写）。**注意：位置不是问题（索引已有 value 起点），这里问的是“错误消息里的嵌套路径”是否值得一个依赖。**
2. **ConfigChange hook 阻塞一个“已经落盘”的变更，产品上是否接受？** ClaudeCode 的语义是“文件已改、内存不生效”。备选：只允许通知型 hook（阻塞降级为 warning），或在阻塞时自动把文件回滚为旧内容（有数据丢失风险）。默认按 CC 语义实现（AC22）。
3. **`kiana config` 旧用法保留多久？** 默认保留一个版本：无子命令/旧开关打印弃用并转发 `kiana packages`。若要立即硬切，AC26(c)(d) 改为报错退出。
4. **热加载范围**：本期只监听 `settings.json` / `settings.local.json` / 策略层。`mcp.json`（需 MCP 重连）、`models.json`（需模型列表刷新）、`auth.json`（需凭据重载）是否纳入本期？默认不纳入，另立 WP。
5. **审计记录粒度**：默认只记键名 + 新旧 SHA-256 + 值类型/长度，不记明文值。若需要“回滚到某次变更”，需要额外存值（或存备份文件 `settings.json.bak.<ts>`），这会与 WP01 的迁移备份策略重叠。
6. **`settingsVersion` 的写入者**：WP01 定义版本字段与迁移主流程；WP03 的 `set` 与迁移入口都要写它，需先确认字段名与语义（避免两处各写一份）。
7. **doctor JSON 形状归属**：WP03 提议 `{"ok","checks","config":{"fingerprint","layers","watch","audit"}}`。若 WP19 已定义不同形状（例如 `checks[].code`），以 WP19 为准，本包只补 `config` 子树。
8. **`/config` 是否可编辑**：默认只读视图 + 跳转 `/settings`（ClaudeCode 的 `/config` 也只打开设置界面）。若要就地编辑，需要把 `SettingsCallbacks` 的写入路径扩展到 local/managed，等 WP01。
9. **被拒策略层是否 fail-closed？** AC05 默认“拒绝该层并继续用低层合并”。如果被拒文件里有 `permissions.deny` 或 `allowManagedHooksOnly` 这类限制，拒绝整层可能反而放宽权限。备选：策略层有 error 时让会话进入只读/拒绝启动，或只丢弃出错子树并保留其余。默认按 AC05，另在 S1 记录该风险，WP01/WP07 拍板后调整。
10. **权限模式别名的接受范围**：默认接受 `PermissionMode::parse` 的全部别名（`plan`/`acceptEdits`/`bypass-permissions`/`danger-full-access` 等），`allowed` 只展示 5 个 canonical 值。若产品要求只接受 canonical，则 AC04 的兼容反向用例改为报错。
11. **是否给策略层目录加测试/部署用的环境变量覆盖？** `system_config_dir()` 目前硬编码 `/etc/kiana`（`layers.rs:182-194`），导致 CLI 级策略层测试必须写 `/etc`。本方案用内存层绕过，不新增覆盖；若运维需要在容器里重定位策略目录，需单独立项并评估安全影响（谁能设置该变量）。
