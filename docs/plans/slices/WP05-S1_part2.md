【落点与实现要点】
1. 新建 crates/kiana-config/src/settings/shell.rs，在 settings/mod.rs 里 `mod shell;`，并 `pub use` 对外类型。
   - `pub struct ShellSettings { path: Option<String>, command_prefix: Option<String>, login: bool, persist_cwd: bool, default_timeout_ms: u64, max_timeout_ms: u64, max_output_chars: u64, snapshot: ShellSnapshotSettings }`。
   - `pub struct ShellSnapshotSettings { enabled: bool, dir: PathBuf, timeout_ms: u64 }`。
   - 字段全部 pub，derive Debug/Clone/PartialEq/Eq。
   - 常量：`DEFAULT_TIMEOUT_MS=120_000`、`MAX_TIMEOUT_MS=600_000`、`PROTOCOL_MAX_TIMEOUT_MS=2_147_483_647`、`DEFAULT_MAX_OUTPUT_CHARS=30_000`、`MIN_OUTPUT_CHARS=1000`、`MAX_OUTPUT_CHARS=150_000`、`SNAPSHOT_TIMEOUT_MS=10_000`（范围 100..=60000）。注释写明数值出自 ClaudeCode timeouts.ts / outputLimits.ts。
   - `ShellSettings::defaults(agent_dir: &Path)`：snapshot.dir 为 `agent_dir.join("shell-snapshots")`。
   - `pub fn validate_shell_settings(settings: &ShellSettings) -> Vec<SettingsDiagnostic>`：纯函数，只做 AC03 中数值与跨字段的规则（defaultTimeoutMs、maxTimeoutMs、maxOutputChars、snapshot.timeoutMs、snapshot.dir）。每个非法项产生一条 Warning。
     - message 固定用英文，含点号路径（如 `shell.defaultTimeoutMs must be > 0`）。
     - `defaultTimeoutMs > maxTimeoutMs` 只报一条，挂在 defaultTimeoutMs 上，message 含 `must be <= shell.maxTimeoutMs`。
     - `maxTimeoutMs=0` 只报 `> 0`，不再连带报 default。
   - `pub(crate) fn parse_shell_settings(raw: Option<&Value>, agent_dir: &Path) -> (ShellSettings, Vec<SettingsDiagnostic>)`：
     a. 缺省：默认值，无诊断。
     b. 非对象：默认值，加 1 条 `shell must be an object`。
     c. 对象：逐键解析。未知键报 `shell.<key>`（如 `shell.bogus is not a recognized setting`）；类型错误报 `shell.<key> must be <type>`，该键回落默认。snapshot 递归处理，路径为 `shell.snapshot.<key>`；snapshot 非对象时报 `shell.snapshot must be an object`。
     d. 数字字段要求 JSON 数字、有限、非负整数，否则按类型错误处理。
     e. 解析完成后调用 `validate_shell_settings`，非法字段逐个回落默认值。default>max 时把 default 回落到 `min(120000, max)`。
     f. path 非空时做 `~` 展开，复用 `normalize_path(&v, &PathInputOptions::default())`，与现 `get_shell_path` 一致；空串保留 `Some("")`。
     g. snapshot.dir 非空时同样做 `normalize_path`。
   - 别名合并在 mod.rs 的 getter 里做（第 4 点）。parse 本身只看 `shell` 对象。
2. 新建 crates/kiana-config/src/settings/background.rs：
   - `pub struct BackgroundSettings { max_concurrency: u32, retention_ms: u64 }`，默认 8 和 604_800_000。
   - `pub(crate) fn parse_background_settings(raw: Option<&Value>) -> (BackgroundSettings, Vec<SettingsDiagnostic>)`：
     - 非对象：1 条 `background must be an object`。
     - maxConcurrency 必须是 ≥1 的整数 JSON 数字（0、-1、"3"、3.5 都非法）。
     - retentionMs 必须是 ≥0 的整数 JSON 数字（-1、"7d" 非法，0 合法）。
     - 每个非法项 1 条 Warning，message 含点号路径，非法项回落默认。
     - 未知键报 `background.<key>`。
   - env（`KIANA_BACKGROUND_CONCURRENCY`）不在本切片接。
3. schema.rs：
   - 在 `SettingsInput` 与 `Settings` 两处的 `env` 之前各加两项：`shell: Value = "shell" => <shell schema>,` 与 `background: Value = "background" => <background schema>,`。Rust 类型用 `serde_json::Value`，与 continuity 同理，不得因类型错误让整份 settings 解析失败。若 macro 对 Value 字段的 Option 包装有要求，照现有写法。
   - 计划说 strict 对 shell 走 any 且无需改动，这一点作废，原因是 deprecated.rs 的测试要求 replacement 能沿 `Settings::field_schema(root).fields` 走到 `shell.path`。schema 必须显式写嵌套字段：
     - shell：`FieldSchema::object_open([("path", string), ("commandPrefix", string), ("login", boolean), ("persistCwd", boolean), ("defaultTimeoutMs", number), ("maxTimeoutMs", number), ("maxOutputChars", number), ("snapshot", object_open([("enabled", boolean), ("dir", string), ("timeoutMs", number)]))])`。
     - background：`object_open([("maxConcurrency", number), ("retentionMs", number)])`。
     - 构造器名以 FieldSchema 现有 API 为准。如果 object_open 不收紧未知键，保持 open 即可，收紧由运行期解析负责。
   - `shellPath`/`shellCommandPrefix` 字段保留，它们仍是可读的旧键。
   - 若非 strict 的加载校验（validate_settings_schema 一类）会因新 schema 对 `"shell": true` 额外产生诊断或拒绝加载，必须保证整份 settings 仍然加载成功，并在报告第 7 节写明实际行为。
4. mod.rs：
   - `impl_settings_merge!(Settings{..})` 在 `fullscreen_wheel_scroll_lines` 前或 codemode 附近加 `shell: "shell": (scalar), background: "background": (scalar),`。shell 走整体替换还是深合并要查 `(scalar)` 对 Value 的语义：project 的 `shell` 应按键深合并 global 的 `shell`（与 retry 等 object 一致）。如果 scalar 只能整体替换，在 getter 里对 global/project 两层 raw 值做对象级深合并，再交给 parse。选其一，报告第 7 节说明。
   - SettingsManager 需要 agent_dir 来算 snapshot.dir 默认值。若 manager/state 里没有，新增私有字段保存 `create_with_policy_and_options` 中的 `resolved_agent_dir`，其它构造路径（InMemory 等）用相同的 agent_dir 来源，取不到时用 `kiana_core::config::get_agent_dir()`。
   - `pub fn get_shell_settings(&self) -> ShellSettings` 与 `pub fn shell_settings_diagnostics(&self) -> Vec<SettingsDiagnostic>`，或返回 `(ShellSettings, Vec<SettingsDiagnostic>)` 的 `get_shell_settings_with_diagnostics`。三者都提供：前两个是后者的薄包装。get 永不返回 Result。
   - background 同样提供 `get_background_settings`、`background_settings_diagnostics`、`get_background_settings_with_diagnostics`。
   - 别名合并（在 with_diagnostics 里）：
     - 规范键 `shell.path` 存在（按键存在判断，空串也算），用规范值，不出别名诊断。
     - 否则若 `shell_path`（旧键）为 Some，用它，并加 1 条 Warning：`shellPath is deprecated; use shell.path`。
     - commandPrefix 同理，用 `shellCommandPrefix is deprecated; use shell.commandPrefix`。
     - 旧键的 `~` 展开与现状一致。
   - `get_shell_path()`：改为 `self.get_shell_settings().path`，签名不变。`get_shell_command_prefix()` 同理。
   - setter：
     - `set_shell_path(path: Option<String>)`：写 global 的 `shell.path`（None 时删掉该键；shell 对象变空时删掉 shell），同时把 typed `shell_path` 置 None 并从 extra 移除 `shellPath`，再 `mark_modified` 让 `shell` 与 `shellPath` 都写盘。
     - `set_shell_command_prefix` 同理。
     - 新增 `set_shell_login(bool)`、`set_shell_persist_cwd(bool)`。
     - 写 `shell` 时若 global 的 shell 不是对象，替换为新对象。
     - 具体用 `mark_modified(state, "shell", Some("path"))` 还是整键写，以 persist 实现能做到“只改该子键、保留其它子键与插入序”为准。
   - 写盘迁移：三处写盘点在写前已有 `migrate_settings`，`migrate_shell` 加进它的末尾后自动生效。在这三处，若写前读到的磁盘 JSON 顶层含 `shellPath` 或 `shellCommandPrefix`，先调用 `storage.backup_before_shell_migration()`，失败只记 warn 不阻断写入（日志走现有 tracing/log 惯例）。加载路径不写盘、不备份。
5. migrations.rs：`migrate_shell(value)` 追加在固定顺序末尾。
   - 顶层 `shellPath`→`shell.path`，`shellCommandPrefix`→`shell.commandPrefix`。
   - shell 不存在时新建对象，插在原 `shellPath` 所在位置；做不到时追加到末尾。在报告里写明位置，golden 以实际为准。
   - shell 存在且是对象：目标子键不存在才写入。
   - shell 不是对象：整体不动，旧键保留。
   - 迁移成功的旧键删除。目标子键已存在时旧键也删除，规范键遮蔽别名，删除不丢信息。这与 queueMode 保留旧键的做法不同，在注释和报告里说明理由：WP05-AC16 要求写后文件不含旧键。
   - 幂等。
6. storage.rs：
   - trait `SettingsStorage` 加 `fn backup_before_shell_migration(&self, scope: SettingsScope) -> io::Result<()> { Ok(()) }`。参数按现有 scope 类型命名；若 trait 的写盘以 scope 区分 global/project，备份对应文件。
   - `FileSettingsStorage` 实现：目标文件存在且 `<path>.pre-shell-migration.bak` 不存在时 `fs::copy`。必须在与写盘相同的锁内完成；若锁在 `with_lock` 回调里，就在回调内、写之前调用，按实际结构选择，报告说明。
   - InMemory 用默认 no-op。
7. deprecated.rs：
   - 头注释改写为：`shellPath`/`shellCommandPrefix` 是 `shell.path`/`shell.commandPrefix` 的弃用别名，只读兼容，写入时迁移（WP05）。
   - `DEPRECATED_KEYS` 追加两条。`deprecated_paths_and_replacements_are_declared` 必须通过。
8. 文档：ARCHITECTURE.md 或 docs 中若有设置键清单提到 shellPath，不在本切片改，报告列出位置即可。

【测试】
- 新增 crates/kiana-config/tests/shell_settings.rs，用例名固定：
  - AC01：`shell_settings_defaults`、`shell_settings_partial_override`、`shell_settings_type_error_diagnostic`、`shell_settings_non_object_diagnostic`、`shell_settings_write_is_canonical`。
  - AC02：`alias_shell_path_read`、`canonical_shadows_alias`、`canonical_empty_shadows_alias`、`write_migrates_legacy_key`、`empty_alias_stays_empty`。
    - `empty_alias_stays_empty` 调 `kiana_core::shell::shell_config_with`（`#[doc(hidden)]` pub），注入 exists/which/env 闭包，断言返回非空路径。kiana-core 若不是 kiana-config 的 dev-dependency，检查它是否已是普通依赖；两者都不是则改在 kiana-core 自身测试里断言这一半，并在报告说明（不得新增依赖）。
  - AC03：`validate_shell_matrix`，表驱动，9 个非法用例加 3 个合法用例。
    - 9 个非法用例：default=0；default 700000 / max 600000；max=0；max=2147483648；maxOutputChars=999；maxOutputChars=150001；snapshot.timeoutMs=50；snapshot.timeoutMs=60001；snapshot.dir=""。
    - 嵌套未知键 `shell.bogus` 与 `shell.snapshot.enabled:"yes"` 两例走 parse 路径（经 manager getter），另写断言放进同一测试或 `shell_nested_unknown_and_type_errors`。
  - AC14 S1 部分：`background_settings_parse_and_validate`，覆盖默认、0/-1/"3"/3.5、非对象、retentionMs -1/"7d"/0、bogus。
  - AC17：`shell_write_byte_golden`（与 tests/fixtures/settings/shell_write_golden.json 逐字节相等，输入为含若干普通键与 `shellPath` 的旧文件，执行 `set_shell_login(true)`）、`shell_write_is_idempotent`。
  - 测试用临时目录作 agent_dir/cwd，经 `SettingsManager::create` 等公开构造；不改进程环境变量。
- settings_migrations.rs 新增 `shell_migration_backup_and_rollback`、`shell_migration_is_idempotent`（按 AC16 判据）。既有 `runs_migrations_in_fixed_order_and_is_idempotent`、`applies_migrations_when_loading_settings`、`applies_migrations_when_persisting_and_keeps_key_order` 不改期望，必须通过。
- 预计必须改期望的既有测试，在报告第 6 节逐条写出旧期望、新期望和理由：
  - config_schemas.rs `settings_input_mirrors_the_63_top_level_properties`：改名为 `_65_`，计数 63/61→65/63，expected 列表在 env 前插入 shell、background。
  - config_validation.rs `deprecated_migration_keys_warn_before_migration`：3 条→4 条，新增 `("shellPath","shell.path")`。
  - settings_manager.rs 中断言 `saved["shellPath"]` / `saved["shellCommandPrefix"]` 的用例：改为 `saved["shell"]["path"]` / `["shell"]["commandPrefix"]`，并断言旧键不存在。`~` 展开用例应原样通过。
  - config_single_source.rs 的 `key_case!("shellPath", ...)`/`("shellCommandPrefix", ...)`：先看是否仍通过，失败再按别名语义改。
  - 其他失败的既有测试同样逐条列出。不得删除用例，不得用 `#[ignore]`。
