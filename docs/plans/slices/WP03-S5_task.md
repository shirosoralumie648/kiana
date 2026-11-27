# WP03-S5：配置审计（`audit/config.jsonl`）

【上一切片已提交（81aca74）：docs/plans 重组为 plan/design/slices/scratch/logs，并把 Agent 增强 → Work → TUI → Desktop 串成一条主线】

## 目标

1. 新增配置审计模块 `crates/kiana-config/src/settings/audit.rs`：把每一次配置变更（写入、取消、冲突、被拒绝、迁移、回滚）以一行一个 JSON 追加到 `<agentDir>/audit/config.jsonl`，字段固定、字节稳定、脱敏、目录 0700、文件 0600、失败可回滚（AC17、D8）。
2. `SettingsManager::set_value` / `unset_value` 接入审计：成功写 `write|unset|noop`，指纹冲突写 `conflict`，枚举类拒绝写 `rejected`；**审计失败不阻塞主操作**——设置照常保存，返回的 `SetOutcome::audit_warning` 带上可展示的告警（含 `audit unavailable`）。
3. 迁移与回滚的审计记录统一到新 schema：`action:"migrate"`、`key:null`、`file`（替代 `path`）、`oldHash/newHash/fingerprint` 带 `sha256:` 前缀，旧字段移入 `detail`；回滚记 `detail.operation:"rollback"`，不扩展 `action` 集合。迁移/回滚保持“审计失败即回滚设置”的严格语义。
4. CLI：`kiana config set|unset` 成功后的 `audit_warning` 写到 stderr（exit 仍 0，`--json` 的 stdout 字段集合不变）；写子命令在 `parse_args` 阶段被拒绝（usage、只读作用域）时记一条 `rejected` 审计，`detail.reason` 用稳定的分类码。
5. `kiana doctor` 增加只读的 `config.audit` 检查（缺失/损坏 → `WARN`，不改变退出码），并提供最小 `kiana doctor --json`（AC18）：顶层 `ok`、`checks[]`、`config.audit.status/detail`。
6. 新增/改写测试：`kiana-config/tests/config_audit.rs`、`kiana-coding-agent/tests/config_audit_cli.rs`，追加 `kiana-coding-agent/tests/doctor.rs` 的进程内用例；旧审计断言按新 schema **等强度**改写（字段一一对应，不放宽）。

## 已定实现决策（与计划或旧实现冲突时以本节为准，并在报告“偏离”里说明）

### D1 审计行 schema（D8 的落地形态，`version: 1`）

每行是一个 JSON 对象，固定字段顺序、固定键集合：

```
version, ts, actor, action, scope, file, key, oldHash, newHash, fingerprint, result[, detail]
```

- `version`：`1`（`pub const AUDIT_VERSION: u32 = 1`）。
- `ts`：`crate::logging::timestamp_now()`（RFC3339 UTC 毫秒，`%Y-%m-%dT%H:%M:%S%.3fZ`）。
- `actor`：本切片固定 `"cli"`（`pub const ACTOR_CLI: &str = "cli"`）；后续切片参数化，本切片先把它做成构造参数 `&'static str`。
- `action`：`"write" | "unset" | "migrate" | "conflict" | "blocked" | "skipped" | "rejected" | "noop"`。
  本切片产生 `write/unset/noop/conflict/rejected/migrate`（回滚也记 `migrate`）；`blocked/skipped` 留给 S7 的 hook 阻塞与 watcher。
- `result`：`"ok" | "conflict" | "blocked" | "skipped" | "rejected" | "noop"`。
- `scope`：set/unset/conflict/rejected 用 `SettingsScope::as_str()`；migrate/rollback 用 `ConfigLayerSource::as_str()`。无法判定时为 `null`。
- `file`：单键操作取 `SettingsPaths::diagnostic_path(scope)`（`None` → `null`）；迁移/回滚取设置文件路径的 display 字符串。
- `key`：单键操作为用户输入的点分路径；迁移/回滚为 `null`。
- `oldHash` / `newHash` / `fingerprint`：带 `sha256:` 前缀的字符串，或 `null`。语义：
  - set 有变化：`oldHash` = 键旧值 hash（无旧值 → `null`），`newHash` = 尝试值 hash，`fingerprint` = 操作后文件指纹。
  - unset 有变化：`oldHash` = 被删值 hash，`newHash` = `null`，`fingerprint` = 操作后文件指纹。
  - 无变化（noop）：`oldHash == newHash`（键不存在时两者都为 `null`），`fingerprint` = 当前文件指纹。
  - 冲突：`oldHash` = `null`，`newHash` = 尝试值 hash（unset 为 `null`），`fingerprint` = 实际文件指纹（无文件时 `null`）。
  - 拒绝：三者都为 `null`。
  - migrate/rollback：`oldHash` = 操作前文件字节 hash，`newHash` = 操作后文件字节 hash，`fingerprint` = `newHash`。
- `detail`：可选对象；只有 `Some` 时才输出该键（不输出 `"detail": null`）。本切片的形状：
  - set 写入：`{"valueType": "string|number|boolean|array|object|null", "valueLength": <整数>}`。`valueLength`：string 为 `chars().count()`，array 为元素数，object 为键数，其余为 `0`。**不记录值本身**。
  - 冲突：`{"expected": <带前缀的期望指纹或 null>, "actual": <带前缀的实际指纹或 null>}`。
  - 拒绝：`{"reason": "<分类码>"}`，分类码限定为 `read-only | unknown-field | invalid-type | invalid-value | deprecated-key | project-not-trusted | usage`（`usage` 只用于 CLI 解析错误）。
  - migrate：`{"fromVersion": <u64>, "toVersion": <u64>, "backup": "<备份路径>"}`。
  - rollback：`{"operation": "rollback", "fromVersion": <u64|null>, "toVersion": <u64>, "backup": "<备份路径>", "forced": <bool>}`。

字节稳定：构造 `serde_json::Value` 后一律用 `kiana_json::stringify` 序列化；测试以 `line == stringify(&parse(line))` 锁定键序与转义。

### D2 `audit.rs` 的公开 API

```rust
pub const AUDIT_VERSION: u32 = 1;
pub const ACTOR_CLI: &str = "cli";

pub enum AuditAction { Write, Unset, Migrate, Conflict, Blocked, Skipped, Rejected, Noop }
pub enum AuditResult { Ok, Conflict, Blocked, Skipped, Rejected, Noop }
// 两者都有 pub fn as_str(&self) -> &'static str，返回 D1 的小写词。

pub struct ConfigAuditEntry { /* 字段见下，全部 pub */ }
impl ConfigAuditEntry {
    pub fn new(actor: &'static str, action: AuditAction, scope: Option<String>, result: AuditResult) -> Self; // version/ts 就绪，其余 None
    pub fn with_file(self, file: Option<String>) -> Self;
    pub fn with_key(self, key: Option<String>) -> Self;
    pub fn with_hashes(self, old: Option<String>, new: Option<String>) -> Self;
    pub fn with_fingerprint(self, fingerprint: Option<String>) -> Self;
    pub fn with_detail(self, detail: Value) -> Self;
    pub fn to_json(&self) -> Value;  // 固定键序，detail 仅 Some 时插入
    pub fn to_line(&self) -> String; // kiana_json::stringify(&self.to_json())
}

pub fn hash_bytes(bytes: &[u8]) -> String;              // "sha256:<小写 hex>"
pub fn hash_value(value: &Value) -> String;             // 对 kiana_json::stringify(value) 的字节取 hash
pub fn format_hash(bare: &str) -> String;               // 加 "sha256:" 前缀；已带前缀时原样返回
pub fn strip_hash_prefix(hash: &str) -> &str;           // 去掉 "sha256:" 前缀；无前缀原样返回
pub fn audit_path(agent_dir: &Path) -> PathBuf;         // "<agentDir>/audit/config.jsonl"

pub enum AuditError { /* Io { path, source } | LockTimeout { path }，Display 必须含 "audit unavailable" */ }
pub struct AuditLock { /* 持 FileLock + 审计文件路径 */ }
impl AuditLock {
    pub fn acquire(path: &Path) -> Result<Self, AuditError>;
    pub fn append(&self, entry: &ConfigAuditEntry) -> Result<(), AuditError>;
}
pub fn append(agent_dir: &Path, entry: &ConfigAuditEntry) -> Result<(), AuditError>; // acquire + append

pub enum AuditStatus { Ok, Warn }
pub struct AuditInspection { pub status: AuditStatus, pub detail: String }
pub fn inspect(agent_dir: &Path) -> AuditInspection;    // 只读、绝不返回 Err
```

`AuditLock::acquire`：

- 先 `fs::create_dir_all` 审计文件的父目录，并在 Unix 上把该目录权限设为 `0700`（只调整 `<agentDir>/audit` 这一层）。
- 锁文件是审计文件路径追加 `.lock`（自行用 `OsString` 追加，`FileLock::try_acquire_exclusive` 的入参就是锁文件本身）。
- 用 `kiana_core::file_lock::FileLock`，有界重试：`LOCK_ATTEMPTS = 50`、`LOCK_RETRY_DELAY = 5ms`（`std::thread::sleep`）。`Ok(None)` 重试，耗时上限约 245ms；耗尽返回 `AuditError::LockTimeout`；`Err` 返回 `AuditError::Io`。
- `FileLock` 的 OFD 语义保证同进程内重新 open 也会冲突，不需要额外的进程内互斥。

`AuditLock::append`（调用方已持锁）：

- 若路径是 symlink（`symlink_metadata().file_type().is_symlink()`）→ `PermissionDenied` 包进 `AuditError::Io`。
- `OpenOptions`：read + append + create，Unix 上加 `mode(0o600)` 与 `O_NOFOLLOW`；打开后把权限设为 `0600`（复用 `storage::set_private_permissions`，把它从私有改为 `pub(super)`）。
- 读文件末字节：文件非空且末字节不是 `\n` 时，在待写行首补一个 `\n`（截断的旧记录保留在原处）。待写行末尾追加 `\n`。一次 `write_all` + `sync_all`。
- 写失败时 `set_len` 回滚到写入前的长度，再返回错误。
- 成功追加后不需要额外 fsync 目录。

`inspect`（doctor 用，绝不失败）：

- `<agentDir>/audit/config.jsonl` 不存在（含目录不存在）→ `Ok`，detail `"no audit records yet"`。
- 路径存在但不是普通文件（symlink、目录等）→ `Warn`，detail `"audit path is not a regular file"`。
- 打开/读取失败 → `Warn`，detail `"audit log cannot be read: {error}"`。
- 逐行（跳过空行）用 `kiana_json::js_parse::parse` 解析；无法解析的行数 `bad` > 0 → `Warn`，detail `"audit log contains malformed records ({bad} of {total} lines)"`。
- 全部可解析且 `count == 0` → `Ok`，detail `"no audit records yet"`；否则 `Ok`，detail `"{count} audit records"`。

`detail` 文案是英文（与 doctor 其他检查一致）；`AuditError` 的 Display 是中文并包含 `audit unavailable`。

### D3 审计启用范围（避免测试污染真实 `~/.kiana`）

`Shared` 增加 `audit_actor: Option<&'static str>`；`from_storage_with_paths` 增加同名参数。只有**文件后端**的两个构造入口传 `Some(ACTOR_CLI)`：

- `create_with_policy_and_options`（`create_with_options` 实际走这里，CLI 用）；
- `create_with_config_paths_and_policy`（集成分片测试用）。

`from_storage_with_options`（覆盖 `from_storage` / `in_memory`）传 `None`：这类 manager 不写任何审计，也不建审计目录。`migrate` 在 actor 为 `None` 时同样跳过审计。

`migrate_file_contents` 增加 `actor: Option<&'static str>` 参数；`rollback_file` 是 CLI 专用自由函数，固定使用 `ACTOR_CLI`。

### D4 set/unset 的接入形状（wrapper + inner，避免在每个早退点重复记账）

- `SetOutcome` 增加 `pub audit_warning: Option<String>`（已确认外部无结构体字面量引用；三个构造点补 `None`）。
- 新增私有结构 `EditOutcome { outcome: SetOutcome, old_hash: Option<String>, new_hash: Option<String> }`。
- `KeyEdit::prepare` 改为返回 `Result<(EditOutcome, Option<PreparedKeyEdit>), SettingsStorageError>`：
  - 无变化：`old_hash`/`new_hash` 都取键当前值的 `hash_value`（键不存在时都为 `None`）；`outcome.modified = false`。
  - 有变化：`old_hash` = 旧值 hash 或 `None`，`new_hash` = 新值 hash 或 `None`（unset → `None`）。
  - 冲突仍在 `prepare` 内返回错误，wrapper 用 `FingerprintConflict.actual` 与 `expected` 参数构造冲突记录。
- 现有 `edit_value` 改名为 `edit_value_inner`，返回 `Result<EditOutcome, SettingsValueError>`；`edit_local_value` 同样返回 `EditOutcome`。新的 `edit_value` 是唯一记账点：`set_value`/`unset_value` 调它，返回 `SetOutcome`。
- `edit_value` 的行为：
  1. `actor = self.shared.audit_actor`；为 `None` 时直接返回 inner 结果（`audit_warning` 保持 `None`）。
  2. 调 inner。`Ok(edit)` → 按 `modified` 与 `value.is_some()` 选 `write`/`unset`/`noop`，`result` 对应 `ok`/`noop`；`scope`、`file`（`self.read_state().settings_paths.diagnostic_path(scope)`）、`key`、`oldHash/newHash`、`fingerprint`（`format_hash`）按 D1；set 写入时带 `valueType/valueLength` detail。`audit::append(agent_dir, &entry)` 失败时把 `edit.outcome.audit_warning = Some(format!("配置审计记录未写入（{error}），设置已保存。"))`，仍返回 `Ok`。
  3. `Err(error)` 且 `error.conflict_actual_fingerprint().is_some()` → 记 `conflict/conflict`，`oldHash=null`、`newHash=尝试值 hash`、`fingerprint=format_hash(actual)`、detail `{expected, actual}`（`expected` 仅 `FingerprintExpectation::Sha256` 时给带前缀值，`Any`/`Absent` 为 `null`）。审计失败**静默忽略**，返回原错误。
  4. `Err(error)` 且消息可归类为枚举拒绝 → 记 `rejected/rejected`，detail `{"reason": 分类码}`，`file` 按 scope，`key` 为输入路径，三个 hash 全 `null`。分类函数（私有）：
     - 消息以 `unknown-field：` / `invalid-type：` / `invalid-value：` / `deprecated-key：` 开头 → 对应码；
     - 消息等于 `READ_ONLY_SETTINGS_MESSAGE` 或以 `read-only：` 开头 → `read-only`；
     - 消息等于 `PROJECT_NOT_TRUSTED_WRITE_MESSAGE` → `project-not-trusted`。
     审计失败静默忽略，返回原错误。其他 I/O 失败不记账（留给 S7 的 `blocked`）。

### D5 migrate/rollback 的接入

- `commit_settings_change` 签名改为：

  ```rust
  pub(super) fn commit_settings_change(
      target: &Path,
      current: Option<&[u8]>,
      next: &[u8],
      created_backup: Option<&Path>,
      audit: &Path,
      entry: Option<&ConfigAuditEntry>,
      cancel: &CancellationToken,
  ) -> Result<(), SettingsStorageError>
  ```

  `entry.is_some()` 时先 `AuditLock::acquire(audit)`（失败 → `discard_backup` 并返回错误）、写设置、`check_migration_cancelled`、`lock.append(entry)`；append 失败按现有逻辑用 `current` 恢复原字节（`None` 时 `remove_file`）并 `discard_backup`。`entry.is_none()` 时完全跳过审计锁与追加，保留写设置与备份清理语义。
- `migrate_file_contents` 在 `actor = Some` 时构造：
  `ConfigAuditEntry::new(actor, Migrate, Some(scope.as_str().to_owned()), Ok)`，`with_file(Some(path.display()))`、`with_key(None)`、`with_hashes(Some(hash_bytes(&current)), Some(hash_bytes(text.as_bytes())))`、`with_fingerprint(new_hash)`、`with_detail(json!({"fromVersion": from, "toVersion": to, "backup": backup.to_string_lossy()}))`；`actor = None` 时传 `None`。
- `rollback_file` 在写设置前构造 `action = Migrate`、`key = null`、`file = <settings path>`、`oldHash = hash_bytes(current)`（无文件 → `null`）、`newHash/fingerprint = hash_bytes(&restored)`、detail 按 D1 的 rollback 形状（`fromVersion` 可为 `null`）。actor 固定 `ACTOR_CLI`。
- `migration_sha256` 双读新旧字段：`path` 缺失时读 `file`；`backup` 缺失时读 `detail.backup`；`sha256Before` 缺失时读 `oldHash`，`sha256After` 缺失时读 `newHash`；读到的 hash 先 `strip_hash_prefix`。跳过 `action == "rollback"` 与 `detail.operation == "rollback"` 的记录。返回与比较仍用裸 hex（回滚冲突的错误文案保持裸 hex，既有测试依赖）。
- 删除 `storage.rs` 中不再使用的 `lock_migration_audit`、`append_locked_migration_audit`（`set_private_permissions` 保留并改 `pub(super)`）。

### D6 CLI（`crates/kiana-coding-agent/src/cli/settings_command.rs`）

- `handle_settings_subcommand` 把 `parse_args` 与 `run_command` 的调用拆开：`parse_args` 返回 `Err` 且 `command.is_write()` 时，先记一条 `rejected` 审计再走原错误路径。
- 解析拒绝的 scope：按 `parse_args` 相同的扫描规则重新找 `--scope` 的取值（遇到 `--` 停止）；能 `parse_scope` 成功时用其 `as_str()`，否则用原始 token，找不到时用 `"global"`。`file`/`key` 为 `null`，`detail = {"reason": error.code}`（`usage` 或 `read-only`）。审计失败静默。
- 成功写路径：`edit()` 增加 `output: &Output` 参数；`result.audit_warning` 为 `Some` 时 `output.write_line_stderr(&warning)`。`--json` 与非 JSON 都打印，exit 仍 0，stdout JSON 的字段集合不变（不新增 `auditWarning`）。

### D7 doctor（`crates/kiana-coding-agent/src/doctor.rs`）

- `collect_checks` 追加第 12 项 `config.audit`（放在 `logging` 之后）：`kiana_config::settings::audit::inspect(agent_dir)`；`Ok` → `Check::ok`，`Warn` → `Check::warn` 并给一条英文 hint（提示查看 `<agentDir>/audit/config.jsonl`）。`WARN` 不影响 `exit_code`。
- 新增纯函数 `pub fn render_json_report(checks: &[Check]) -> String`：
  `{"ok": <无 FAIL>, "checks": [{"name","status","detail","hint"}...], "config": {"audit": {"status","detail"}}}`；`status` 用小写 `ok|warn|fail`，`hint` 无值时输出 `null`；`config.audit` 找不到对应检查时输出 `{"status":"warn","detail":"config audit check was not collected"}`。用 `serde_json::json!` 构造、`kiana_json::stringify` 序列化。
- `run_doctor_command` 接受 `--json`：未知参数白名单加 `--json`；优先级 help > env > json/普通检查；`DOCTOR_USAGE` 与 `DOCTOR_HELP` 同步（含 `kiana doctor --json` 一行与说明）。
- `exit_code` 已是 `pub`；把 `render_json_report` 设为 `pub` 供集成测试调用。

## 触点

- 新增：`crates/kiana-config/src/settings/audit.rs`、`crates/kiana-config/tests/config_audit.rs`、`crates/kiana-coding-agent/tests/config_audit_cli.rs`。
- 修改：`crates/kiana-config/src/settings/mod.rs`（`pub mod audit;`、`SetOutcome`、`Shared`/构造链、`KeyEdit::prepare`、`edit_value*`、`migrate_file_contents`、拒绝分类）、`crates/kiana-config/src/settings/versioning.rs`（`commit_settings_change`、`rollback_file`、`migration_sha256`）、`crates/kiana-config/src/settings/storage.rs`（删两个旧审计函数、`set_private_permissions` 改 `pub(super)`）。
- 修改：`crates/kiana-coding-agent/src/cli/settings_command.rs`、`crates/kiana-coding-agent/src/doctor.rs`。
- 测试修改：`crates/kiana-config/tests/settings_versioning.rs`（`assert_audit` 等）、`crates/kiana-coding-agent/tests/config_rollback_cli.rs`。
- 测试追加：`crates/kiana-coding-agent/tests/doctor.rs`（**已存在，追加用例，不要新建**）。

## 实现要求

### A. `audit.rs`

按 D1/D2 完整实现，模块文档说明：审计只记“谁在何时对哪个文件的哪个键做了什么、结果如何”，**不记值**；失败对单键写入是可降级告警，对迁移/回滚是硬失败。所有注释与文档注释用中文。

Unix 专用调用（`OpenOptionsExt::custom_flags`、`PermissionsExt`、`libc`）用 `#[cfg(unix)]` 包住；非 Unix 分支保持可编译（与 `storage.rs` 现有写法一致）。`FileLock` 在 Windows 的语义按 `kiana-core` 现有实现，不额外处理。

### B. `settings/mod.rs` 接入

- 注册 `pub mod audit;`。
- `SetOutcome` 加字段；`Shared` 加 `audit_actor`；`from_storage_with_paths` 加参数；三个调用点按 D3 传值。
- `KeyEdit::prepare` / `edit_value_inner` / `edit_local_value` / `edit_value` 按 D4 改造；**不改变**现有的锁顺序、取消语义、备份时机与错误文案。
- `migrate_file_contents` 按 D5 构造 entry；`migrate_files` 调用处传 `self.shared.audit_actor`。

### C. `versioning.rs`

按 D5 改造三处。注意：

- `AuditLock` 必须在写设置**之前**取得（保持“先锁审计再替换设置”的既有顺序），且持有到追加完成。
- 审计失败恢复原字节的路径保持现状：`Some(current)` → `write_settings_atomic(target, bytes)`；`None` → `fs::remove_file(target)`；恢复失败时错误信息拼接方式不变。
- `commit_settings_change` 的内部单测（`crash_and_cancel_after_version_backup_removes_only_new_backup`）把 `"{}".into()` 改成 `None`（该用例只验证备份清理，不需要审计行）；如断言了审计内容则改为 `Some(&entry)` 并保持等强度。

### D. 旧断言等强度改写

- `crates/kiana-config/tests/settings_versioning.rs::assert_audit`：改成断言新对象（`version/ts/actor/action/scope/file/key/oldHash/newHash/fingerprint/result/detail` 的精确值），保留 `line == stringify(&parse(line))` 与 `ts` 非空断言；`detail` 断言 `fromVersion/toVersion/backup`。
- `crates/kiana-coding-agent/tests/config_rollback_cli.rs`：
  - 迁移行：`sha256Before/sha256After` → `oldHash/newHash`（带 `sha256:` 前缀）；`action` 仍为 `"migrate"`；`path` → `file`；`backup/fromVersion/toVersion` 移入 `detail`。
  - 回滚行：`action == "migrate"` 且 `detail.operation == "rollback"`；`backup/forced/fromVersion/toVersion` 在 `detail` 里；hash 字段带前缀。
  - `rollback_backups_lists_json_lines_newest_first` 里从审计行拼备份期望值时，先 `strip_hash_prefix`（或 `trim_start_matches("sha256:")`）再与裸 hex 的 `sha256` 比较。
  - 冲突输出仍断言裸 hex（`migration_sha256` 已剥离前缀）。
  - corrupt tail 用例：追加行改断言 `detail.operation == "rollback"`、`detail.backup`、`detail.forced`。
- 不要放宽任何断言；字段改名时断言新字段的精确值。

### E. CLI

按 D6 实现。注意 `Command::usage()` 与 `CommandError::report` 的输出不要改动；解析拒绝的审计写入必须在 `error.report` **之前或之后**都可以，但不得改变 stdout/stderr 内容与退出码。

### F. doctor

按 D7 实现。`render_json_report` 的输出必须是单行（`write_line_stdout` 负责换行）；`--json` 与 `--env` 同时出现时 `--env` 优先（保持现有“env 是单独模式”的语义）。帮助文本里补一句 `--json` 的人读说明（英文，与现有 doctor 文案一致）。

### G. 新测试

`crates/kiana-config/tests/config_audit.rs`：

1. `appends_redacted_record_for_each_config_mutation`
   - 准备临时 agent/cwd，用 `SettingsManager::create_with_config_paths`（含 `ConfigPaths`）构造 manager。
   - `set_value(Global, "httpProxy", "http://user:sk-live-abc123@proxy.example", Any)` → 审计一行 `action=="write"`、`result=="ok"`、`actor=="cli"`、`version==1`、`scope=="global"`、`file` 为 global 设置文件、`key=="httpProxy"`、`oldHash==null`、`newHash`/`fingerprint` 带 `sha256:` 前缀、detail 的 `valueType=="string"` 且 `valueLength` 等于字符数。
   - 断言整份审计文本**不含** `sk-live-abc123`（脱敏）。
   - 第二次相同 set → `noop/noop` 且 `oldHash==newHash`。
   - `unset_value` → `unset/ok`，`newHash==null`。
   - 指纹冲突：先取当前指纹，手工改设置文件，再用旧指纹 `Sha256(...)` 调 set → 返回冲突错误，审计出现 `conflict/conflict`，`fingerprint` 为实际文件指纹，detail 含 `expected/actual`。
   - 枚举拒绝：`unset_value(Global, "settingsVersion", Any)` → `rejected/rejected`，detail.reason `"read-only"`。
   - 迁移：写一个无 `settingsVersion` 的合法设置文件，`migrate_files(&cancel)` → 一行 `action=="migrate"`、`key==null`、`file` 为设置路径、`oldHash/newHash/fingerprint` 带前缀、detail 含 `fromVersion/toVersion/backup`。
   - 文件权限 0600（Unix）、每行以 `\n` 结尾、`line == stringify(&parse(line))`、`ts` 匹配 `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$`。
2. `concurrent_appends_keep_lines_intact`
   - 两个线程各 `audit::append(&agent_dir, &entry)` 50 次（entry 用不同的 `key` 便于区分）；结束后总共 100 行、每行都能解析、无交错或丢失。
3. `audit_failure_does_not_fail_the_write`
   - 场景一：把 `<agent>/audit` 建成普通文件，`set_value` 仍 `Ok`，`modified == true`，设置文件已写入，`audit_warning` 含 `audit unavailable`。
   - 场景二：正常创建审计目录并预先用 `FileLock::try_acquire_exclusive(<audit>.lock)` 持锁；起一个线程 300ms 后释放，同时 `set_value` → 仍 `Ok`、有 warning（重试耗尽约 245ms）。用 `std::thread` 与短 sleep，测试本身不要 sleep 超过 400ms。

`crates/kiana-coding-agent/tests/config_audit_cli.rs`（复用 `tests/config_settings_cli.rs` 的 Workspace/环境变量启动模式，按需复制最小 helper）：

1. `successful_set_writes_redacted_audit_row_without_changing_stdout`：`config set httpProxy "http://u:sk-live-abc123@h" --json` exit 0；stdout 仍是既有的 JSON 字段集合（解析后键集合等于 `key/value/scope/fingerprint/modified`）；审计行 `write/ok` 且不含密钥。
2. `audit_failure_warns_on_stderr_and_keeps_exit_zero`：预先让 `<agent>/audit` 成为普通文件；`config set theme dark` exit 0，stderr 含 `audit unavailable`，设置文件已写入；`--json` 模式同样 exit 0、stdout 可解析、stderr 有告警。
3. `rejected_writes_are_audited`：`config set theme dark --scope managed` → 退出码 2（`read-only`），审计出现 `rejected/rejected`、`scope=="managed"`、`key==null`、`file==null`、detail.reason `"read-only"`；`config set`（缺参数）→ 审计 detail.reason `"usage"`。

`crates/kiana-coding-agent/tests/doctor.rs` 追加（进程内，`#[tokio::test]`）：

- `doctor_reports_config_audit_warn`：临时 agent/cwd，把 `<agent>/audit` 建成普通文件；`collect_checks` 中找到 `config.audit` 且 `status == Warn`，`exit_code(&checks) == 0`；`render_json_report(&checks)` 解析后 `config.audit.status == "warn"`。
- `doctor_reports_missing_config_audit_as_ok`：空 agent 目录；`config.audit` 为 `Ok`，JSON 中 `config.audit.status == "ok"`、`detail` 含 `no audit records`。

`crates/kiana-coding-agent/src/doctor.rs` 的 `#[cfg(test)]` 追加：

- `json_report_marks_missing_audit_check_as_warn`：`render_json_report(&[])` 解析后 `ok == true` 且 `config.audit.status == "warn"`、detail 为 `config audit check was not collected`。
- `json_report_serializes_status_and_null_hint`：构造带 `Warn`（有 hint）与 `Ok`（无 hint）的检查，断言 `hint` 分别为字符串与 `null`，`status` 为小写。

### H. 自检与报告

- 运行 tail 的“构建与自检”全部命令并贴原始结果。
- 报告必须含六节：1 变更摘要（按目标编号）；2 文件清单（逐文件一句话）；3 测试结果（命令 + 通过/失败数）；4 偏离与理由（没有就写“无”）；5 未覆盖/风险；6 自检表（逐条打勾）。末尾附 `git status --short` 一行。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-config` 已依赖 `kiana-core`（`FileLock`）、`kiana-json`、`chrono`、`sha2`、`libc`、`tempfile`；不需要新增。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；既有测试因 schema 变化必须改写时，字段一一对应、强度不降。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；不得直接 `serde_json::to_string`。审计行的键序由构造顺序决定，测试用 `line == stringify(&parse(line))` 锁定。
- 单线程事件循环：不要把 `Rc`/`RefCell`/`spawn_local` 改造成多线程；`AuditLock` 的等待用 `std::thread::sleep`（同步函数内），不要引入 tokio runtime。
- 取消用 `CancellationToken`：迁移/回滚的取消语义与检查点不变。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`kiana-coding-agent` 的进程级测试沿用现有 Workspace 的 `env_clear` 模式。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - 新增 `crates/kiana-config/src/settings/audit.rs`
  - 新增 `crates/kiana-config/tests/config_audit.rs`
  - 新增 `crates/kiana-coding-agent/tests/config_audit_cli.rs`
  - 修改 `crates/kiana-config/src/settings/mod.rs`
  - 修改 `crates/kiana-config/src/settings/versioning.rs`
  - 修改 `crates/kiana-config/src/settings/storage.rs`
  - 修改 `crates/kiana-config/tests/settings_versioning.rs`
  - 修改 `crates/kiana-coding-agent/src/cli/settings_command.rs`
  - 修改 `crates/kiana-coding-agent/src/doctor.rs`
  - 修改（追加用例）`crates/kiana-coding-agent/tests/doctor.rs`
  - 修改 `crates/kiana-coding-agent/tests/config_rollback_cli.rs`
  - 如需更新 `docs/plans/slices/WP03-S5_result.md`，只写报告本身。
- 新增文件必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config --test config_audit --test settings_versioning --test settings_write_path --test config_write
cargo nextest run -p kiana-coding-agent --test config_audit_cli --test config_rollback_cli --test doctor --test config_settings_cli
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- 若某个进程级测试因沙箱限制（本地 TCP、`bwrap`、`unshare`）失败，记录失败的命令与原因并继续，Claude 会在沙箱外复跑；不要因此改测试。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。

## 完成定义

- 审计行 schema、脱敏、锁与降级语义按第 1 节 D1–D5 实现，测试锁定字段与字节格式。
- CLI 的 stderr 告警、拒绝审计、`--json` stdout 不变均有测试。
- doctor 的 `config.audit` 检查与 `--json` 输出按 D7 实现，`WARN` 不改变退出码。
- 既有审计断言全部改写到新 schema 且强度不降；其余既有测试全部通过。
- 报告六节齐全，末尾含 `git status --short` 一行。
