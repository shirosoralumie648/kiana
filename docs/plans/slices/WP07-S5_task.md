# WP07-S5 失败与并发负例（AC19/AC20/AC21/AC22/AC26/AC27）

【上一切片已提交（全 hash）：04493c272aa9aad2339e7afd3b326261d3ca32b8 feat(trust): warn once when headless run skips untrusted project (WP07-S4)】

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

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与测试内辅助结构。
5. **生产代码零改动**：`crates/kiana-config/src/**` 与 `crates/kiana-coding-agent/src/**`
   不得有任何 diff；`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `spec/`、`reference_project/`、`docs/plans/plan/` 同样零改动。
6. **只改下列文件**：
   - `crates/kiana-config/tests/trust_manager.rs`（AC20、AC26 两个测试，追加到末尾）
   - `crates/kiana-config/tests/project_trust.rs`（AC21 的 `LockOnSelectUi` 与测试）
   - `crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`（AC19、AC22、AC27 三个测试）
   - `docs/plans/slices/WP07-S5_result.md`（新建，结果报告）
   `git diff --name-only` 应只出现前三个测试文件；不得顺手格式化、不得改无关内容。
7. **JSON 规则**：测试夹具里写 `trust.json` 的 `{not-json` 与空字节是规格要求的坏数据，
   用 `fs::write` 写字面量即可；不得为此新增生产序列化代码。
8. **单线程约束**：不新增线程；测试沿用既有形式（`#[test]` / `#[tokio::test]`），
   async 测试用默认 current_thread 运行时。
9. **取消语义**：本切片无生产代码，不涉及。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、断言文案用英文。不要新增
    「TS 源：...」式历史溯源注释；可引用 AC 编号。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量（`trust_manager.rs` 的
    `ENV_LOCK`/`HomeGuard` 留给既有 HOME 用例，新用例不用）。全部用 `TempDir`；
    不得读写真实 `~/.kiana` 或 `/etc/kiana`。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config -E 'test(/reports_lock_contention_for_reads_and_writes|ui_selection_propagates_trust_store_write_failure|takes_over_stale_lock_left_by_killed_process/)'
cargo nextest run -p kiana-config
cargo nextest run -p kiana-coding-agent -E 'test(/agents_only_project_reads_trust_store_and_aborts_on_corrupt_file|approve_flag_skips_corrupt_trust_store|zero_byte_trust_store_aborts_and_recovers_after_delete/)'
cargo nextest run -p kiana-coding-agent --test regressions_gate_fixes
cargo nextest run -p kiana-coding-agent
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --name-only
git diff --check
git status --porcelain
```

期望：

- 两个 `cargo check` 退出 0。
- 定向 `kiana-config` 恰好 3 个用例全绿；定向 `kiana-coding-agent` 恰好 3 个用例全绿。
- `cargo nextest run -p kiana-config` 全绿。
- `cargo nextest run -p kiana-coding-agent --test regressions_gate_fixes` 全绿
  （该测试二进制不使用 socket，必须在沙箱内真实通过）。
- `cargo nextest run -p kiana-coding-agent`：记录全量结果。本环境沙箱不能创建 socket，
  已知 50 个失败（`product_e2e` 10、`config_cli`/`config_headless`/`package_command_paths`
  34、`config_crash`/`config_env_e2e` 5、`cli_smoke` 1）。逐条核对失败仍全部是
  `Operation not permitted` / EPERM；**本切片新增的 3 个用例不得出现在失败列表**。
- `cargo clippy`：两个 crate 均退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check`：**开工前先对两个 crate 各跑一次记录基线**；改动后再跑，报告给出
  两轮对比；若有新增格式差异，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --name-only` 只出现三个测试文件（结果报告为未跟踪）。
- `git diff --check` 退出 0。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制**：若全量 `kiana-coding-agent` 出现上述 socket 失败，照实记录测试名与
`Operation not permitted` 错误文本并标注“已知环境限制”；不得修改 `MockProvider`、
`Workspace`、测试夹具，或把用例 `#[ignore]`。本切片新增的 6 个测试都不依赖 socket，
必须在沙箱内通过；若其中任何一个在沙箱内失败，属于真实实现/测试问题，必须修复。

## 报告要求（写入 `docs/plans/slices/WP07-S5_result.md`）

六节，简体中文：

1. **目标达成**：AC19、AC20、AC21、AC22、AC26、AC27 逐条对照——测试文件、测试名、
   夹具与断言口径；说明锁失败点为什么必须在 `select` 回调内创建（AC21），以及
   `FileTimes` 把 mtime 设成 `UNIX_EPOCH` 模拟 kill -9 遗留锁的原因（AC26）。
2. **改动清单**：逐文件给出位置（行号区间）、增删行数、改动摘要；新增测试列出测试名与
   断言要点；`LockOnSelectUi` 贴出实现。
3. **验证输出**：上面每条命令的退出码与关键输出（check、两组定向 nextest 的 Summary、
   `kiana-config` 全量、`--test regressions_gate_fixes`、`kiana-coding-agent` 全量、
   clippy 基线对比、fmt 两轮基线对比、`git diff --name-only` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（S6–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：锁重试的耗时特征（约 10×20ms）对慢机器的影响、过期锁测试对文件系统 mtime
   精度的依赖、AC21 依赖 UI 回调与写盘阶段的先后顺序（若生产实现调整七步顺序该测试的
   失败点会变化）。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
