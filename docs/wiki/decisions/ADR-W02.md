# ADR-W02：跨进程 Session 写锁、恢复与遗留标记回收

> 当前模块归属。跨进程文件发布与锁原语归 `kiana-core::storage`。Session 写租约由 `kiana-session-core` 管理。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。`SessionWriterLease`、durable 目录租约、非阻塞内核锁与进程启动指纹已有实现。发布门禁覆盖原生 Linux、macOS、Windows 以及旧版混跑的接管边界。原 Master PRD v2.2 对应章节，仅供历史追溯 · [Durable ADR](durable.md) · [仓库架构](../reference/ARCHITECTURE.md)

## 背景与约束

同一用户可能用 CLI、RPC、ACP、Desktop 或维护命令打开一个会话。追加、重写、故障修复、迁移和留存删除都可能发生在另一进程读过旧快照之后。重写通过同目录原子替换改变数据文件身份，锁因此必须以稳定旁路路径定位。会话的展示性读取允许查看已持久内容，发生恢复性写入时必须先抢占写租约。[ADR-W01](ADR-W01.md) · [ADR-W11](ADR-W11.md)

## 架构决策

1. Rust workspace 以 `rust-version = "1.97"` 为共同基线，通过 `std::fs::File::try_lock()` 获取内核独占锁。Linux/macOS 使用 `flock` 语义，Windows 使用 `LockFileEx` 的文件范围锁语义，跨平台都保持持锁 `File` 的 RAII 生命周期。以读写方式、`create(true)`、`truncate(false)` 打开独占旁路文件。`TryLockError::WouldBlock` 映射到立即可感知的 `Busy`，保留其他 I/O 错误的类型及原因。内核在句柄关闭或进程退出时释放；锁文件存在与 mtime 均不能用作持有人或超时依据。[Workspace 基线](../../../Cargo.toml) · [FileLock](../../../crates/kiana-core/src/file_lock.rs)
2. 前台 JSONL 使用 `SessionWriterLease`。对已存在的路径规范化，对新路径以规范化父目录与文件名定位 `/a/.b.jsonl.lock`。同进程以规范键共享一个 `Arc` 和一个写互斥量，事务内刷新文件身份并读入其他句柄已提交的条目，再执行写入。会话切换释放原会话租约。持有者元数据写入同目录私有 `.<文件名>.lock.owner.json`（`pid`、`processStartToken`、`sessionId`、`acquiredAt`，权限 0600），由最后一个持有者在协调锁内删除；只读跟随和接手通过 `is_busy_with_owner` 读取，接手请求写到 `.<文件名>.takeover`，旧写者看到请求后完成当前写入并释放租约，接手者在协调锁下确认旧持有者已释放后再取得租约。打开和清理 sidecar 经同目录 `.session-writer-coordination.lock` 串行，避免旧锁文件被删除后另一个进程锁到新文件。当前协调锁的获取另有 5 秒上界，释放时尝试 100 毫秒；`Busy` 的立即语义针对持有会话写锁的竞争者，协调锁超时属于 I/O 错误。发布路径保持有界并在 UI/TUI 反馈等待。可信状态目录以私有权限管理，功能上线前应在打开句柄处拒绝符号链接、reparse point、不规则文件和无法证明同一身份的可写路径别名。[租约实现](../../../crates/kiana-session-core/src/session_writer_lease.rs) · [留存维护](../../../crates/kiana-session-core/src/session_maintenance.rs)
3. durable Work 与 background 各自目录使用长期稳定的 `owner.lock` 和诊断/兼容标记 `owner.json`。先取得内核锁，再有界读取和比对 `pid`、`processStartToken`（Rust 字段 `process_start_token`）。锁协议未知的旧实例须经过同机进程检查。死 PID 或可验证的不同启动指纹表示旧实例已消亡。存活同指纹、拒绝查询、缺少指纹且 PID 可能存活的旧写者均保留，返回 `Busy` 或要求旧实例干净退出。持锁者可回收已确认的遗留标记，通过同目录临时文件与不覆盖的 `hard_link` 发布，文件系统不支持时在同一租约内用 `create_new`。无效标记在已进入全员参与内核锁的槽位可替换，旧协议混跑时无法判定归属应先停旧写者。最后一个本进程引用在持锁时清除自己的标记，然后关闭句柄。durable `owner.lock` 在正常退出后也保留路径。[目录租约](../../../crates/kiana-session/src/durable_store.rs)
4. 获取租约后才允许创建备份、修复尾部、迁移、截断、追加或重写。重写顺序为同目录独占创建临时文件、完整写入、`sync_all`、原子替换、同步父目录或采用平台等效耐久发布，在持锁期间验证结果。现有 durable JSONL 的 `JsonlStorageOptions::default().fsync` 为 `true`。正常解锁前完成可见提交；遇到进程强杀或 `ENOSPC` 后进入恢复路径，普通只读打开保持文件字节原样。[SessionManager 持久化](../../../crates/kiana-session-core/src/session_manager/manager/persistence.rs) · [Durable JSONL](../../../crates/kiana-core/src/storage/jsonl/mod.rs)

## 备选方案与权衡

| 备选 | 权衡 |
| --- | --- |
| `create_new` + PID/TTL 作为唯一锁 | 实现简单，但会在崩溃后留下标记，并受 PID 复用、时钟跳变和无权限探测影响。 |
| 直接锁数据 JSONL | 可省一个文件，但原子替换后并发进程可能锁定两个不同文件对象。 |
| 各平台分别维护本地 FFI 锁实现 | 能定制行为，但常见独占语义已有稳定 std API，平台 FFI 仅保留在进程探测和耐久发布等确需平台能力的边界。 |

## 代码落位与不变量

| 现有落位 | 行为与边界 |
| --- | --- |
| `kiana-core::file_lock::FileLock::{try_acquire_exclusive, acquire_with_timeout}` | 统一 `WouldBlock`、中断重试和计时边界，阻塞式等待只用于有限协调。持锁文件不能交给会话子进程继承。 [源码](../../../crates/kiana-core/src/file_lock.rs) |
| `kiana-session-core::session_writer_lease::{SessionWriterLease, SessionFileLock}` 与 `SessionManager::{acquire_existing_writer_lease, with_refreshed_writer}` | 共享前台租约与写串行。`session_manager::doctor` 修复使用同一 writer lease，留存维护用排他 `SessionFileLock` 衔接。`kiana-host::sessions::open_wp21` 在启动写会话前显式抢锁。 `refresh_file_identity` 在 Unix 已比较 dev/inode，Windows 当前比较长度与修改时间，等长替换场景需原生门禁和更强句柄身份。 [修复](../../../crates/kiana-session-core/src/session_manager/doctor.rs) · [前台写入](../../../crates/kiana-session-core/src/session_manager/manager/persistence.rs) · [Host](../../../crates/kiana-host/src/sessions.rs) |
| `kiana-session::durable_store::{OwnerRecord, try_lock_directory}`、`process_identity::process_is_alive` | 已有 JSON `processStartToken`、规范目录租约和 Unix `O_NOFOLLOW`、Windows reparse 检查。当前 `classify_owner_marker` 在持锁后针对无 token、可能活跃的非 Unix 旧进程保留 `LiveOther`。旧版本兼容应以实际版本的锁参与协议和进程指纹判断。前台 `SessionWriterLease` 已用内核锁与目录协调，并另写私有 `.<文件名>.lock.owner.json` 持有者元数据；sidecar、元数据与进程存活判定都在协调锁内核对，扫描器不得把残留 sidecar 当成存活持有者，也不得在缺少启动指纹时把可能存活的 PID 当作已死亡。 [目录锁](../../../crates/kiana-session/src/durable_store.rs) · [进程身份](../../../crates/kiana-session/src/process_identity.rs) |
| `kiana-core::process::process_start_time` 与 `kiana-core::storage::file_durability` | Linux 取 `/proc/<pid>/stat` 第 22 字段，macOS 取 `proc_pidinfo(PROC_PIDTBSDINFO)` 启动时间，Windows 取 `GetProcessTimes` 的创建 `FILETIME`。token 只作同机进程身份比对。Durable 已有平台文件替换和目录同步原语；SessionManager 当前 Unix `sync_parent_dir` 为尽力同步，非 Unix 是空实现，跨平台耐久承诺需独立达标。 [启动指纹](../../../crates/kiana-core/src/process.rs) · [Durable 发布原语](../../../crates/kiana-core/src/storage/file_durability.rs) |

## 兼容性与回滚

保留现有会话 JSONL 格式和锁路径。所有仍会写入相同状态目录的组件须并行升级至同一种租约协议，或者在升级窗口退出旧写者、保持旧端只读。升级后先验证带旧 `owner.json` 的目录以及原生平台重开。回滚时先暂停对同一会话的全部写入和维护，完成尾部检查及备份，再让旧程序访问句柄已关闭的独立状态根。停用新版本不构成移除稳定锁文件的理由。网络挂载、容器间共享卷等尚未通过所选文件系统的内核锁兼容性验证时，只允许只读或改用单宿主服务 API。

## 可执行验证门禁

下列现有回归覆盖第二写者、进程退出、旧快照、重写与宿主入口，其中跨进程测试使用真实子进程。

```bash
cargo test -p kiana-session-core --tests -- session_writer_lease::
cargo test -p kiana-session-core --tests -- session_atomic_write::
cargo test -p kiana-host --tests -- host_second_writer::
cargo test -p kiana-session --lib durable_store::tests
cargo test -p kiana-core --lib storage::file_durability::tests::writer_lock_is_exclusive_across_processes
```

G0 `DUR-01/02` 在原生 Linux、macOS 和 Windows 分别执行上述命令，并在现有跨进程夹具中完成故障矩阵。写者持锁时由另一进程启动 CLI/Host 恢复同一会话，断言返回 `Busy` 且 JSONL SHA-256 不变；强杀持锁者后重试应接管。用已终止 PID、已复用 PID、缺 token 的活动旧写者、拒绝进程查询以及损坏标记，分别验证接管或保护。围绕原子替换前后的 `SIGKILL`（Windows `TerminateProcess`）和 `ENOSPC` 故障验证重启只接受完整旧版或完成新版，保留原始字节摘要、平台文件系统信息及标准化诊断。原 Master PRD v2.2 对应章节，仅供历史追溯
