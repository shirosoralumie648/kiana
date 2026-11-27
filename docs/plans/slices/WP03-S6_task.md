# WP03-S6：配置热加载 watcher（防抖、内部写抑制、删除宽限、heartbeat）

【上一切片已提交（d7f3a8099477）：WP03-S5 配置审计落地，迁移/回滚 schema 统一为 v1，doctor 增加 config.audit】

## 目标

1. 新增 `crates/kiana-config/src/settings/watch.rs`：`Debouncer` 纯状态机、`InternalWrites`（含进程级注册表）、`ConfigChange`/`WatchKind` 事件类型、`SettingsWatcher`（用 `kiana_core::fs_watch::watch_with_error_handler` 监听配置目录）与 heartbeat 写入/检查。
2. 在设置写盘唯一入口 `storage::write_settings_atomic_before_rename` 埋内部写标记，使单键写入、permissions 写入、迁移、回滚、回滚失败恢复都被 watcher 抑制。
3. `kiana doctor` 增加 `config.watch` 检查；`doctor --json` 的 `config` 子对象增加 `watch`。
4. 新增 `crates/kiana-config/tests/config_watch.rs` 覆盖 AC19/AC20/AC21/AC24；`crates/kiana-coding-agent/tests/doctor.rs` 覆盖 heartbeat 检查与 JSON。

本切片**不**把 watcher 接入会话/交互式应用（那是 S7），也不改 `SettingsManager` 的公开行为。

## 已定实现决策

### D1 事件类型与 JSON 形状

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchKind { Modify, Remove }
impl WatchKind { pub fn as_str(self) -> &'static str; } // "modify" / "remove"

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigChange {
    pub kind: WatchKind,
    pub file: PathBuf,               // 标准设置路径（绝对；符号链接时是链接本身）
    pub scope: ConfigLayerSource,
    pub keys: Vec<String>,           // 顶层键差异（含值变化），字节序升序
    pub fingerprint: Option<String>, // 重载后 MergedConfig::fingerprint()；重载失败为 None
}
impl ConfigChange {
    pub fn to_json(&self) -> Value;  // 键序固定：kind, file, scope, keys, fingerprint
    pub fn to_line(&self) -> String; // kiana_json::stringify(&self.to_json())
}
```

- 事件结构**不包含** `applied`/`blockReason`（S7 的 `ConfigChangeOutcome` 才有）。
- `keys` 口径：重载前后合并配置的顶层对象按键比较；键只在一侧存在，或两侧都存在但 `Value` 经 `kiana_json::sort_js_keys` 后序列化字节不同 → 计入。结果为升序去重列表。重载失败的一侧按空对象 `{}` 处理。**值变化必须计入**（不是纯集合对称差）。
- `fingerprint` 直接取 `MergedConfig::fingerprint()`（该方法已返回 `sha256:<64hex>`，不要再加前缀）。

### D2 `Debouncer`（纯状态机，`tokio::time::Instant`）

常量（`pub`，测试与 S7 复用）：

```rust
pub const DEBOUNCE_MS: u64 = 250;
pub const DELETION_GRACE_MS: u64 = 1700;
pub const POLL_INTERVAL_MS: u64 = 25;
pub const INTERNAL_WRITE_WINDOW_MS: u64 = 5000;
pub const HEARTBEAT_INTERVAL_MS: u64 = 5000;
pub const HEARTBEAT_MAX_AGE_MS: i64 = 15000;
pub const WATCH_RETRY_MS: u64 = 5000; // 与 kiana_core::fs_watch::FS_WATCH_RETRY_DELAY_MS 一致
```

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebouncedEvent { pub path: PathBuf, pub kind: WatchKind }

#[derive(Default)]
pub struct Debouncer { /* 私有 */ }
impl Debouncer {
    pub fn new() -> Self;
    pub fn on_change(&mut self, now: Instant, path: PathBuf); // deadline = now + 250ms；覆盖同路径的 Remove（重建）
    pub fn on_remove(&mut self, now: Instant, path: PathBuf); // 见下
    pub fn poll(&mut self, now: Instant) -> Vec<DebouncedEvent>; // 取出 deadline <= now 的全部
    pub fn pending_len(&self) -> usize; // 测试用
}
```

- 用 `tokio::time::Instant`（不是 `std::time::Instant`），以便测试用 `tokio::time::pause/advance` 驱动；`tokio` 已是普通依赖，`test-util` 已是 dev-dependency。
- `on_remove`：没有 pending → 记 `Remove`，deadline = now + 1700ms；已有 `Remove` → **保持原 deadline**（重复删除忽略）；已有 `Modify` → 改为 `Remove`，deadline = now + 1700ms（先改后删以最终状态为准）。
- `on_change` 每次重置 deadline（窗口从最后一个事件算起）。
- `poll` 的结果按 `(deadline, path)` 升序排序，保证测试确定性；每个路径最多一个 pending。
- `pending_len` 用于 S7/测试观察，不作为生产消费接口。

### D3 `InternalWrites` 与进程级注册表

```rust
#[derive(Default)]
pub struct InternalWrites { /* Mutex<HashMap<PathBuf, Instant>> */ }
impl InternalWrites {
    pub fn new() -> Self;
    pub fn mark(&self, path: &Path);      // 记录 canonicalize(path)（成功时）与 std::path::absolute(path) 两种形式
    pub fn consume(&self, path: &Path) -> bool; // 两种形式任一命中 → 删除该路径的所有形式并返回 true
    pub fn armed_len(&self) -> usize;     // 窗口内标记数（测试用）
}
pub fn global_internal_writes() -> &'static InternalWrites; // OnceLock
pub fn mark_internal_write(path: &Path);   // 供 storage.rs 调用
pub fn armed_internal_writes() -> usize;   // 测试用
```

- 窗口 = 5 s：`consume` 只在 `now - mark_ts <= 5s` 时命中；**命中即删除**（不得吞掉后续外部改动）。窗口外的条目在 `mark`/`consume` 时顺手清理。
- 归一化优先 `fs::canonicalize`，失败回退 `std::path::absolute`；mark 与 consume 双向比较（Global 文件是符号链接时，存储层写的是 canonicalize 后的目标，watcher 事件路径是链接本身）。
- 互斥锁中毒用 `unwrap_or_else(|poisoned| poisoned.into_inner())`，不 panic。

### D4 写盘埋点（`storage.rs`）

在 `storage::write_settings_atomic_before_rename` 的**入口**（写临时文件之前）调用 `super::watch::mark_internal_write(path)`。`write_settings_atomic` 复用该函数，不需要重复埋点。这样覆盖：单键 set/unset、permissions、迁移、回滚、审计失败后的字节恢复。

heartbeat 也走 `write_settings_atomic`，会标记 `state/config-watch.json`；该路径不在 watcher 的映射里，无副作用。

### D5 `SettingsWatcher`

```rust
pub struct SettingsWatcher { /* ... */ }
impl SettingsWatcher {
    pub fn start(cwd: &Path, agent_dir: &Path, paths: &ConfigPaths) -> Self;
    pub async fn run(self, sink: UnboundedSender<ConfigChange>, cancel: CancellationToken);
}
```

- 监听集合：`ConfigLayerSource::ALL` 中 `standard_path_with(paths, cwd)` 返回 `Some` 的 6 个文件层（System/Managed/Enterprise/User/Project/Local）。路径先做 `std::path::absolute`。
- **符号链接归一化**：每个路径先尝试 `fs::canonicalize` 得到「解析路径」；监听**解析路径的父目录**，并维护「解析路径 → (标准路径, scope)」映射。事件到达后用「解析目录 + 文件名」查回标准路径与 scope；`ConfigChange.file` 用标准路径。这样 Global 文件是符号链接时，外部改写链接目标也能被观察到。两个标准路径解析到同一文件时取 precedence 更高者。
- 父目录去重后逐个 `watch_with_error_handler(dir, listener, || {})`。实际签名是 `FnMut(kiana_core::fs_watch::WatchEventType, Option<String>) + Send + 'static`：`dir` 由闭包捕获，`kind` 只有 `Rename`/`Change` 两值。`listener` 只做一件事：把 `RawEvent { dir, kind, filename }` 发进 `tokio::sync::mpsc::unbounded_channel`；不做 I/O、解析或记账。
- watcher 句柄必须存进 `SettingsWatcher`（`Vec<(PathBuf, WatchHandle)>`）。`WatchHandle` 是 `kiana_core::fs_watch` 新增的类型别名（见 D8），不要新增依赖。
- 缺失/不可监听的目录记入 `missing`，每个重试周期（5 s）尝试重新 attach。每个重试周期：
  1. 先检查已监听目录是否仍是目录（`is_dir()`）；Unix 上再比较 `(dev, ino)` 是否与 attach 时记录的一致——目录被删除后同名重建时 `is_dir()` 仍为真，但旧 inotify 句柄已随 inode 失效，只有 inode 变化能发现；
  2. 失效的目录 drop 对应 watcher 并转入 `missing`；
  3. **同一周期内**对 `missing` 逐个 attach（保证目录重建后 ≤6 s 恢复）。
  不 panic、不打印。非 Unix 平台只用 `is_dir()` 判断。
- `run` 循环用 `tokio::select!` 同时处理：`cancel.cancelled()`（退出）、raw 事件、25 ms poll tick、5 s heartbeat tick、5 s retry tick。`tokio::time::interval` 的第一次 tick 立即触发，注意不要因此重复消费。
- raw 事件处理：文件名不在映射表 → 丢弃；`consume_internal_write(&path)` 命中 → 丢弃；用 `path.exists()` 判断存在（`Rename` 与 `Change` 同样处理）：存在 → `debouncer.on_change`，不存在 → `debouncer.on_remove`。
- poll tick：对每个到期 `DebouncedEvent` 重载配置、计算 keys 与 fingerprint、更新 `last_keys`、`sink.send(ConfigChange)`；随后把 `last_event_at` 更新为当前时间并立即写 heartbeat。`sink` 已关闭（`send` 返回 Err）→ `run` 返回。
- `start` 时加载一次合并配置作为 `last_keys` 基线，并写一次 heartbeat。
- 重载：`ConfigLayers::with_paths(cwd, paths)` + `resolve()`（原始层，不做 trust 过滤；解析失败 → keys 按空对象处理、fingerprint 为 `None`）。

### D6 heartbeat

- 路径 `<agentDir>/state/config-watch.json`；键序固定为 `version`, `pid`, `startedAt`, `lastEventAt`；`version: 1`；`pid` 为数字；时间戳用 `crate::logging::timestamp_now()`（RFC3339 UTC 毫秒，可直接 `parse_from_rfc3339`）。
- 写入走 `storage::write_settings_atomic`（0600 + 原子替换）；父目录由它创建。

```rust
pub fn heartbeat_path(agent_dir: &Path) -> PathBuf;
pub fn write_heartbeat(agent_dir: &Path, started_at: &str, last_event_at: &str) -> io::Result<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeartbeatStatus { Running, Stale, Unavailable, Malformed }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeartbeatInspection { pub status: HeartbeatStatus, pub detail: String }
pub fn inspect_heartbeat(agent_dir: &Path) -> HeartbeatInspection;
```

- `inspect_heartbeat` **只读**，绝不创建文件：
  - 文件不存在 → `Unavailable`，detail `config watcher is not running (no heartbeat)`；
  - 非普通文件 / 不可读 / 非法 JSON / `version != 1` / 字段缺失或类型不对 → `Malformed`；
  - `lastEventAt` 不能按 RFC3339 解析 → `Malformed`；
  - `now - lastEventAt > 15 s` → `Stale`（detail 含年龄）；
  - pid 不存活 → `Stale`（detail 含 pid）；
  - 否则 `Running`，detail `config watcher is running (pid N)`。
- pid 存活：Unix `libc::kill(pid as i32, 0)` 返回 0 或 errno 为 `EPERM` 视为存活；pid 为 0 或 > `i32::MAX` 视为不存活；非 Unix 一律视为存活。`libc` 已是 `kiana-config` 依赖。

### D7 doctor

- 新增 `const CONFIG_WATCH_CHECK: &str = "config.watch";`。
- `collect_checks` 追加第 13 项 `config.watch`（保持现有 12 项顺序不变）：
  - `Running` → `Check::ok`；
  - `Stale` / `Malformed` → `Check::warn`，hint `start a session to refresh the config watcher`；
  - `Unavailable` → `Check::warn`，detail 原样。WARN 不影响退出码（沿用既有 `exit_code` 规则）。
- `render_json_report` 的 `config` 对象增加 `watch`：`{"status": <该检查的 json_label>, "detail": <该检查的 detail>}`；检查缺失时 `{"status":"warn","detail":"config watch check was not collected"}`。`config.audit` 的行为不变。
- `collect_checks` 用传入的 `agent_dir` 调 `inspect_heartbeat`，不读全局 `get_agent_dir()`。
- 更新 `tests/doctor.rs` 写死的 `checks.len() == 12` → 13，并断言 `checks[12]["name"] == "config.watch"`；原有 `config.audit` 的断言与下标不变。
- 新增 `doctor_reports_config_watch_from_heartbeat`（AC24 指定的名字）：无 heartbeat → 检查非 `Fail`、`exit_code == 0`、JSON `config.watch.status == "warn"`；写入新鲜 heartbeat（`pid` 为当前进程、`lastEventAt` 为当前时间）→ 检查 `Ok`、JSON `config.watch.status == "ok"`；写入过期 heartbeat → 检查 `Warn`。

### D8 `kiana-core` 类型别名（唯一跨 crate 改动）

`crates/kiana-core/src/fs_watch.rs` 增加：

```rust
/// 必须持有的 watcher 句柄；`Drop` 即注销监听。
pub type WatchHandle = notify::RecommendedWatcher;
```

`watch_with_error_handler` 的返回类型保持 `Option<RecommendedWatcher>` 不变（同一个类型）。`kiana-config` 用 `kiana_core::fs_watch::WatchHandle` 存句柄，**不新增 `notify` 依赖**。

## 触点

- 新增 `crates/kiana-config/src/settings/watch.rs`
- 修改 `crates/kiana-config/src/settings/mod.rs`：声明 `pub mod watch;`（只加这一处）
- 修改 `crates/kiana-config/src/settings/storage.rs`：D4 埋点
- 修改 `crates/kiana-core/src/fs_watch.rs`：D8 别名
- 新增 `crates/kiana-config/tests/config_watch.rs`
- 修改 `crates/kiana-coding-agent/src/doctor.rs`
- 修改 `crates/kiana-coding-agent/tests/doctor.rs`

## 实现要求

### A. 防抖（`debounces_burst_into_single_change`）

`#[tokio::test(start_paused = true)]`：

- 0/50/100/150/200 ms 各 `on_change` 同一路径；`poll(449ms)` 为空；`poll(450ms)` 得 1 个 `Modify`，路径正确；`poll(451ms)` 为空。
- 两个文件各自 `on_change`，只推进其中一个窗口 → 只收到一个事件（按文件独立计时）。

### B. 真实 watcher（`emits_change_with_file_scope_keys_fingerprint`）

- 临时 cwd/agent + 注入 `ConfigPaths`；先建 `<cwd>/.kiana` 并写 `settings.json` 为 `{"settingsVersion":1,"theme":"dark"}`。
- `start` + `run`；外部改写为 `light` → 2 s 内收到 1 个事件：`kind == Modify`、`file` 为 `<cwd>/.kiana/settings.json` 的绝对路径、`scope == Project`、`keys` 包含 `"theme"`、`fingerprint` 以 `sha256:` 开头且总长 71。
- 事件不早于最后一次写后 250 ms；用宽松上界（≤1 s）避免 CI 负载导致 flake，并在注释里说明设计窗口是 250 ms + 25 ms 轮询。
- 断言 `to_line() == kiana_json::stringify(&to_json())`。

### C. 内部写抑制

- `suppresses_internal_write_within_window` + `external_change_after_suppressed_event_emits`：用 `SettingsManager::create_with_config_paths` 写 `theme`；轮询 `armed_internal_writes()` 直到 0（≤2 s，间隔 10 ms，不用固定 sleep），期间 sink 不得收到事件；随后外部改写 → 收到事件；5 s 窗口内再次外部改写 → 再收到 1 个事件。
- `symlinked_global_settings_matches_internal_mark`：`<agent>/settings.json` 是符号链接，指向 `<root>/real/settings.json`；manager 写入（存储层 canonicalize 到 real）后等 `armed_internal_writes() == 0` 且 sink 为空；外部改写 `<root>/real/settings.json` → 收到 1 个事件。

### D. 删除宽限

- `deletion_within_grace_is_coalesced_with_recreate`：删除 `<cwd>/.kiana/settings.local.json`，800 ms 内重建并写入 → 只收到 1 个 `Modify`，`keys` 含重建内容的键，无 `Remove`。
- `deletion_after_grace_emits_removal_change`：删除后不重建 → 1.7 s ± 100 ms 后收到 1 个 `Remove`；`keys` 按 D1 口径；`fingerprint` 等于同一时刻重载后的 `MergedConfig::fingerprint()`。

### E. 缺失目录

- `missing_directory_is_retried_without_panic`：`<cwd>/.kiana` 不存在时 `start`/`run` 不 panic；超过一个重试周期（5.5 s）仍存活；随后创建目录并每 250 ms 重写 `settings.json`（内容交替），≤6 s 内收到事件。
- `recreates_watch_after_directory_returns`：启动时目录存在；运行中删除目录，再重建，随后每 250 ms 重写 `settings.json`，≤6 s 内收到事件。用重复写消除 attach 与 write 的竞态；不要断言具体事件数。

### F. heartbeat（`heartbeat_is_fresh_while_idle`）

- `start` 后立即读 `state/config-watch.json`：`version == 1`、`pid == std::process::id()`、两个时间戳可按 RFC3339 解析、`inspect_heartbeat` 为 `Running`。
- `run` 空闲 5.5 s 后 `inspect_heartbeat` 仍为 `Running`，且 `lastEventAt` 比开始前至少新 4 s（说明 5 s 心跳在刷新）。
- 手工写过期 heartbeat（`lastEventAt` = now - 60 s）→ `Stale`；写坏 JSON → `Malformed`；删除文件 → `Unavailable`。pid 不存活用「spawn 一个子进程并 wait 后取其 pid」构造，避免写死易复用的 pid。

### G. doctor

见 D7。

## 本切片不做

- 不把 watcher 接入会话启动、交互式 UI 或 headless 主循环（S7）。
- 不实现 `ConfigChange` hook、`apply_external_change`、blocked/skipped 审计（S7）。
- 不改 `doctor` 的层级视图（`config.fingerprint`/`layers`，S8）。
- 不新增 CLI 子命令，不改 `kiana config` 的输出。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-config` 已依赖 `tokio`、`kiana-core`、`kiana-json`、`chrono`、`libc`；`tokio` 的 `test-util` 已是 dev-dependency。`notify` 不新增——需要句柄类型时用 `kiana_core::fs_watch::WatchHandle`。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；`tests/doctor.rs` 的 `checks.len() == 12` 改为 13 是接口变化所需，原有 12 项的断言与下标必须原样保留。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；不得直接 `serde_json::to_string`。事件行与 heartbeat 用 `to_json()` 构造固定键序，测试用 `line == stringify(&parse(line))` 锁定。
- 单线程事件循环：watcher 不引入 `Rc`/`RefCell` 跨线程共享；`run` 仅用 `tokio` 原语。`start` 是同步函数，不做 I/O 阻塞等待（加载基线与写 heartbeat 除外）。
- 取消用 `CancellationToken`：`run` 必须在 `cancel.cancelled()` 时尽快返回，不轮询取消状态。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`kiana-coding-agent` 的进程级测试沿用现有 Workspace 的 `env_clear` 模式。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - 新增 `crates/kiana-config/src/settings/watch.rs`
  - 新增 `crates/kiana-config/tests/config_watch.rs`
  - 修改 `crates/kiana-config/src/settings/mod.rs`（只加 `pub mod watch;`）
  - 修改 `crates/kiana-config/src/settings/storage.rs`（只加 D4 埋点）
  - 修改 `crates/kiana-core/src/fs_watch.rs`（只加 `WatchHandle` 别名）
  - 修改 `crates/kiana-coding-agent/src/doctor.rs`
  - 修改 `crates/kiana-coding-agent/tests/doctor.rs`（更新计数并追加用例）
  - 如需更新 `docs/plans/slices/WP03-S6_result.md`，只写报告本身。
- 新增文件必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-core
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config --test config_watch --test config_audit --test settings_versioning --test settings_write_path --test config_write
cargo nextest run -p kiana-coding-agent --test doctor --test config_audit_cli --test config_settings_cli --test config_rollback_cli
cargo fmt --check -p kiana-core
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-core
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- 若某个进程级测试因沙箱限制（本地 TCP、`bwrap`、`unshare`、`notify` 的 inotify 限制）失败，记录失败的命令与原因并继续，Claude 会在沙箱外复跑；不要因此改测试或放宽断言。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。
- 时序敏感用例：断言上界一律留 ≥2 倍余量，禁止用「刚好等于窗口」的下界；等待类断言用循环轮询 + 总超时，不用固定 `sleep` 后一次性断言。

## 完成定义

- `watch.rs` 的 `Debouncer`、`InternalWrites`、`ConfigChange`、`SettingsWatcher`、heartbeat 按 D1–D6 实现；常量可被 S7 复用。
- `storage.rs` 的唯一埋点覆盖所有写盘入口，内部写被抑制且不吞后续外部改动（含符号链接场景）。
- AC19/AC20/AC21/AC24 的测试名全部落地，语义按第 1 节 A–G。
- doctor 的 `config.watch` 检查与 `--json` 输出按 D7 实现，`WARN` 不改变退出码。
- 既有测试全部通过；`tests/doctor.rs` 只做接口变化所需的计数更新。
- 报告六节齐全，末尾含 `git status --short` 一行。
