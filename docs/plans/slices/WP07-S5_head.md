## 目标

纯测试切片：为 WP07 的失败与并发负例建立可判定行为，证明坏 store、锁占用、UI 选择写盘
失败、崩溃遗留的过期锁与 0 字节 store 都不会静默降级。生产代码**零改动**；只新增 6 个
测试与 1 个测试辅助实现，分布在 3 个既有测试文件，另写结果报告。

## 现状事实（已核对，勿再推断）

- HEAD = `04493c272aa9aad2339e7afd3b326261d3ca32b8`（WP07-S4）。WP07 S1–S4 已提交；
  S4 交付 headless 未受信 warning（`format_untrusted_project_warning` 等），与本切片无耦合。
- **七步判定**（`crates/kiana-config/src/trust/project_trust.rs`，函数
  `resolve_project_trusted`，约 `:248-340`）：1 `trust_override`；2 无 trust-requiring
  资源 → `true`（不读 store）；3 扩展事件；4 `trust_store.get(cwd)?`；5
  `default_project_trust`；6 `has_ui == false` → `false`；7 UI 选择 →
  `save_project_trust_prompt_result(&store, &selected)?` 后返回 `selected.trusted`。
  第 4、5、7 步的 store 错误全部以 `?` 上抛为 `Err(TrustError)`。
- **store 读路径**（`crates/kiana-config/src/trust/manager.rs`）：
  - `read_trust_file`（约 `:304-336`）：文件不存在 → 空表；否则 `fs::read`，UTF-8 有损
    解码 + `strip_bom` 后交 `kiana_json::js_parse::parse`；失败包装为
    `TrustError::new(format!("Failed to read trust store {path}: {}", error.message))`。
    `{not-json` 的 V8 文案含 `Expected property name`；0 字节输入的 V8 文案是
    `Unexpected end of JSON input`（`crates/kiana-json/src/js_parse.rs:235`）。
  - `get`/`get_entry`（约 `:517-547`）、`set`/`set_many`（约 `:551-575`）都经
    `with_trust_file_lock`（约 `:424-441`）：先 `create_dir_all(dirname)`，再
    `lock::acquire_lock_sync_with_retry_at(trust_dir, "<trust_path>.lock")`，错误统一转成
    `TrustError::new(error.to_string())`。
- **锁行为**（`crates/kiana-config/src/auth/lock.rs`）：
  - 方向：锁目录 = `<trust.json>.lock`；`create_dir` 遇到 `AlreadyExists` 即“被持有”。
  - `lock_sync`（`:1024-1044`）最多 10 次尝试（含第一次）、两次之间 `sleep` 20ms，只重试
    ELOCKED；最终错误为 `LockError::Locked`，Display 文案为
    `Lock file is already being held`（`:412`）。故 `TrustError.message` 含该句。
  - 陈旧判定 `is_lock_stale`（`:754`）按锁目录 mtime 与 `now - stale_ms`
    （`LockOptions::sync_default().stale_ms = 10_000`，`:186`）比较；陈旧 → `remove_dir` 后
    重试一次并且不再做陈旧判定（`:905-1012`）。锁释放用非递归 `remove_dir` 并忽略错误：
    正常释放后锁目录消失。
- **集成测试夹具**（`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`，585 行）：
  - `ChildResult { code, stdout: Vec<u8>, stderr: Vec<u8> }` + `stdout_text()`/`stderr_text()`；
  - `create_workspace()`（`:33`）创建 `root/agent`、`root/project`，`tempfile::tempdir().keep()`；
  - `prepare_cli(args, root, stdin, name)`（`:42` 起）与 `run_cli(args, root, stdin, name)`
    （`:96`）：`env!("CARGO_BIN_EXE_kiana")`、current_dir=project、`env_clear` 后设
    PATH/HOME=root/KIANA_CODING_AGENT_DIR=root/agent/KIANA_PACKAGE_DIR/
    KIANA_SKIP_VERSION_CHECK=1/KIANA_OFFLINE=1/FORCE_COLOR=0/TERM=dumb，stdout/stderr 落
    `root/{name}.out|.err`，10s 超时。**`name` 不同才能两次运行**（输出文件不能复用）。
  - 既有参考用例 `trust_store_read_error_aborts_startup_instead_of_warning`（`:159-188`）：
    `agent/trust.json` 写 `{not-json`，项目放 `.kiana/extensions/myext.ts` 触发信任判定，
    `run_cli(&["--help"], ...)` 断言退出 1、stdout 空、stderr 前缀
    `Error: Failed to read trust store ` 且含 `Expected property name`、无 `Warning:`。
- **config 侧夹具**：
  - `crates/kiana-config/tests/trust_manager.rs`（385 行）：已 import `std::fs`、`Path`、
    `Mutex`、`ProjectTrustStore`、`TempDir` 等；`path_string`（`:37`）与 `ENV_LOCK`/
    `HomeGuard` 只为 HOME 相关用例存在。现有 8 个测试均不涉及锁冲突/过期锁。
  - `crates/kiana-config/tests/project_trust.rs`（375 行）：已 import `fs`、`Path`、`Arc`、
    `Mutex`、`async_trait`、`ProjectTrustStore`、`ProjectTrustUi`、
    `ResolveProjectTrustedOptions`、`ProjectTrustContext`、`resolve_project_trusted` 等；
    helper `project_with_resources`（`:31`，建 `.kiana/settings.json`）、`agent_dir`
    （`:38`）、`base_options`（`:73`）、`RecordingUi`（`:45`，实现 `ProjectTrustUi`）。
    `ProjectTrustUi` 只有一个方法：
    `async fn select(&self, title: &str, options: Vec<String>) -> Option<String>`。
    `TrustError` 有公开字段 `message`（既有测试 `error.message.contains(...)` 可证）。
- **`--approve`** 由 `crates/kiana-coding-agent/src/cli/args.rs:736` 解析为
  `project_trust_override = Some(true)`；七步判定第 1 步直接返回，不读 store。
  `--help` 与 `--print` 同用时帮助走 stderr（`docs/guide/headless.md:331`），本切片的
  `--help` 用例**不得**加 `--print`。

## AC19：agents-only 项目 + 损坏 `trust.json` → 启动中止

文件：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`，测试
`agents_only_project_reads_trust_store_and_aborts_on_corrupt_file`。

- 照抄既有 `:159-188` 的用例，把触发资源从 `.kiana/extensions/myext.ts` 换成
  `.kiana/agents/probe.md`（内容随意，如 `# probe\n`），证明 `.kiana/agents` 也在
  trust-requiring 范围内（WP07-S1）。
- `let root = create_workspace(); fs::write(root.join("agent/trust.json"), "{not-json")`;
  `fs::create_dir_all(root.join("project/.kiana/agents"))` + 写 `probe.md`。
- `run_cli(&["--help"], &root, None, "agents-only-trust-store")`。
- 断言：`code == 1`；`stdout.is_empty()`；stderr `starts_with("Error: Failed to read trust store ")`
  且 `contains("Expected property name")`；`!stderr.contains("Warning:")`。失败信息带上
  stderr 原文。

## AC20：未过期的锁目录 → get/set 都以固定文案失败

文件：`crates/kiana-config/tests/trust_manager.rs`，测试
`reports_lock_contention_for_reads_and_writes`。

- 用 `TempDir` 建独立目录（不碰 `ENV_LOCK`/`HomeGuard`，不改环境变量）：
  `let store = ProjectTrustStore::new(&path_string(&temp_dir.path().join("agent")));`
  项目目录 `temp_dir.path().join("project")` 用 `fs::create_dir_all` 建好，`cwd =
  path_string(&project)`。
- `let lock_path = format!("{}.lock", store.trust_path()); fs::create_dir_all(&lock_path);`
  —— 刚创建、mtime 为当前时间，未过期。
- `store.get(&cwd)` 与 `store.set(&cwd, Some(true))` 都必须 `Err`，且
  `error.message.contains("Lock file is already being held")`。
- 结束时显式 `fs::remove_dir_all(&lock_path)`（`TempDir` 清理前的可选保险；做了也无害）。
- **禁止断言耗时**（每次调用内部约 10×20ms 重试，CI 抖动下不可靠）。

## AC21：UI 选择后在写盘阶段失败 → `Err`，不静默受信

文件：`crates/kiana-config/tests/project_trust.rs`，新增测试辅助 `LockOnSelectUi` 与测试
`ui_selection_propagates_trust_store_write_failure`。

```rust
/// 在 `select` 回调内创建锁目录：把失败点精确放在第 7 步的写盘阶段。
struct LockOnSelectUi {
    lock_path: String,
    selected: Option<String>,
}

#[async_trait]
impl ProjectTrustUi for LockOnSelectUi {
    async fn select(&self, _title: &str, _options: Vec<String>) -> Option<String> {
        fs::create_dir_all(&self.lock_path).expect("create lock dir");
        self.selected.clone()
    }
}
```

- 布局沿用既有 helper：`project_with_resources(&temp_dir)`、`agent_dir(&temp_dir)`、
  `base_options(cwd.clone(), store.clone())`；`project_trust_context = ProjectTrustContext {
  has_ui: true, ui: Some(ui) }`。
- 锁必须在 `select` **内部**创建：若在调用 `resolve_project_trusted` 前就创建，第 4 步
  `get` 会先失败，测不到写盘阶段。
- `selected: Some("Trust".to_string())`（带 updates 的持久化选项）。
- 断言：`resolve_project_trusted(options).await` 为 `Err`，`error.message` 含
  `Lock file is already being held`；**不得**是 `Ok(true)`。
- 然后 `fs::remove_dir_all(&lock_path)`，再 `store.get(&cwd).unwrap() == None`，证明选择
  结果没有写盘。
- 测试文件已有 `ProjectTrustUi`/`base_options` 等导入，`LockOnSelectUi` 也写在同一文件
  根模块。

## AC22：损坏 `trust.json` + `--approve` → 不读 store，启动成功

文件：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`，测试
`approve_flag_skips_corrupt_trust_store`。

- `create_workspace()`；`fs::write(root.join("agent/trust.json"), "{not-json")`；
  项目放 `AGENTS.md`（如 `# project instructions\n`）触发信任判定。
- `run_cli(&["--help", "--approve"], &root, None, "approve-corrupt-store")`。
- 断言：`code == 0`；`!result.stderr_text().contains("Failed to read trust store")`；
  `result.stdout_text().contains("Usage:")`（`prepare_cli` 已设 `FORCE_COLOR=0`，无 ANSI）。
- **不要加 `--print`**（帮助会改走 stderr，见 `docs/guide/headless.md:331`）。
- 语义：`--approve` 在七步第 1 步短路，显式用户决定优先于坏文件。这是有意分歧（TS 的
  `--trust` 不会静默翻转显式不受信项目），只需本测试固定 override 优先。

## AC26：kill -9 遗留的过期锁目录可被接管

文件：`crates/kiana-config/tests/trust_manager.rs`，测试
`takes_over_stale_lock_left_by_killed_process`（`#[cfg(unix)]`）。

- `TempDir` 建 `store` 与 `cwd`（同上）。
- `let lock_dir = format!("{}.lock", store.trust_path()); fs::create_dir_all(&lock_dir);`
  注意用 `create_dir_all`：agent 目录可能尚不存在，`create_dir` 会失败。
- 仿 `crates/kiana-config/tests/auth_lock.rs:352-366`：

```rust
let handle = fs::File::open(&lock_dir).expect("open lock dir");
handle
    .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
    .expect("set lock mtime");
drop(handle);
```

- `store.set(&cwd, Some(true)).expect("stale lock must be taken over")`。
- 断言：`!Path::new(&lock_dir).exists()`（正常释放会删除锁目录）；
  `store.get(&cwd).unwrap() == Some(true)`。
- **不得**引入可注入时钟、不得 `sleep`、不得断言耗时。

## AC27：0 字节 `trust.json` → fail-closed，删除后恢复

文件：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`，测试
`zero_byte_trust_store_aborts_and_recovers_after_delete`。

- `create_workspace()`；`fs::write(root.join("agent/trust.json"), "")`；
  项目放 `.kiana/agents/probe.md`（与 AC19 相同，agents-only）。
- 第一次：`run_cli(&["--help"], &root, None, "zero-byte-trust")`。断言 `code == 1`、
  `stdout.is_empty()`、stderr `starts_with("Error: Failed to read trust store ")` 且
  `contains("Unexpected end of JSON input")`、`!stderr.contains("Warning:")`。
- `fs::remove_file(root.join("agent/trust.json"))`。
- 第二次：`run_cli(&["--help"], &root, None, "zero-byte-trust-recovered")`（**name 必须
  不同**）。断言 `code == 0`、`stdout_text().contains("Usage:")`。
- 两次都不得修改 `trust.json` 本身；删除由测试显式执行，不依赖启动路径自愈。

## 语义口径

1. **生产代码零改动**：`crates/kiana-config/src/**` 与 `crates/kiana-coding-agent/src/**`
   不得有任何 diff。本切片只验证既有语义。
2. `trust.json` 的损坏内容（`{not-json`、0 字节）是规格要求的测试夹具，用 `fs::write`
   写字面量即可；这不属于生产 JSON 输出，`kiana-json` 规则不适用于测试夹具。
3. 既有测试一行不改；新测试追加在各自文件末尾（`regressions_gate_fixes.rs` 追加在
   `invalid_settings_shapes...` 之后；`trust_manager.rs` 追加在文件末尾；
   `project_trust.rs` 的 `LockOnSelectUi` 可放在测试函数前、文件末尾区域）。
4. 所有断言文案逐字取自本任务书；失败信息带实际 stderr / error 原文，便于定位。
5. 不新增依赖；`Cargo.toml`/`Cargo.lock` 零变化。

## 不得触碰

- 任何生产源码、`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
  `docs/plans/plan/`、`reference_project/`、`spec/`；
- 既有测试、超时、夹具函数（`create_workspace`/`run_cli`/`prepare_cli`/
  `project_with_resources`/`agent_dir`/`base_options`/`RecordingUi`）；
- `tests/fixtures/` 与任何 `*.snap`。
