# W16-S4 实施与验收结果

按 [W16-S4 任务书](W16-S4_task.md) 和 [kiana-config 审计](../../../reports/crate-gap-audit/kiana-config.md) 实施 CFG-01 至 CFG-05。CFG-06 用于核对分层配置背景。

五条指定验收命令全部执行，格式、编译、严格 Clippy 和全仓架构检查通过。全量 nextest 为 1045 项通过、23 项失败、1 项跳过。失败来自 22 项网络套接字限制及 1 项跨 crate 环境变量注册检查。

## 实施结果

| 编号 | 实现与回归覆盖 |
| --- | --- |
| CFG-01 配置值命令 | 新增显式 `CommandExecutionPolicy`，仅接受 `User`、`Managed`、`Enterprise` 来源。helper 使用绝对可执行路径、字面参数、过滤后的环境和有界标准输出。异步调用支持取消与超时。Unix 使用独立进程组，Windows 使用可回收子进程的 Job Object。成功结果缓存 30 秒，有容量及单条大小上限，过期、驱逐或清理时调用 `clear_secret` 擦零。测试覆盖来源拒绝、缓存刷新、超时、取消和单线程 `LocalSet` 响应。 |
| CFG-02 管理员策略 | 合并后强制应用 Managed / Enterprise 声明的安全设置，同一强制键由 Enterprise 优先。权限拒绝和其他已有收紧规则继续累积。默认项目信任等运行时查询遵守强制结果。MDM 探测超时、读取错误或载荷校验失败时产生错误级诊断，保留可解析的拒绝规则，应用只读及禁止高风险操作的安全下限。Windows 使用原生注册表读取区分缺失与拒绝访问。新增覆盖所有普通层的冲突测试和 MDM Fail-Closed 回归。 |
| CFG-03 系统钥匙串 | Windows 后端使用 `CredReadW`、`CredWriteW` 和 `CredDeleteW`，接入系统钥匙串选择。macOS 通过 stdin 将十六进制凭据交给 `security -i`，将较大凭据表切分为最多 1600 字节的独立条目，适配 4 KiB 行限制。Windows 共用分块提交协议，适配原生凭据条目大小上限。分块及完整性校验先写入，发布索引后新版本才可见。已有单条凭据可继续读取。测试覆盖多组 OAuth、Unicode、写入中断、损坏及清理重试。 |
| CFG-04 配置和凭据锁 | 配置、凭据、模型存储与项目信任的文件互斥使用 `File::try_lock()`。持久的 `*.lockfile` 由所有新写入方共享，关闭句柄或进程退出会释放内核锁。旧 `*.lock` 目录留在原位，非空遗留目录不影响新协议。设置与信任的只读查询直接打开原子快照。异步锁等待可取消。测试覆盖跨进程竞争、强杀持有者后的重获锁、锁文件被替换、遗留非空目录及并发读写。 |
| CFG-05 缓存预热止损 | 默认模式为 `Off`。流返回错误、`StopReason::Error`、取消、缓存读为零或重新写缓存时立即结束当前排程。每轮以 512 输出 token 保守估价，累计费用优先参考用量与模型费率，发送下一次前将累计费用加上预估费用，与一次缓存未命中的额外费用比较。扩展的继续预热决定也受该上限约束。回归验证报价、错误或未命中后零续排，以及付费响应达到预算时的停机行为。 |

## 行为与平台边界

- 现有同步配置值入口处理字面量和环境变量模板。缺少可信来源交接的现有 MCP 消费入口会拒绝 `!command`。异步 helper 可用于默认用户凭据路径、经 `AuthStorage::create_user` 明确标记的绝对路径、受信任用户模型配置中的 API key 和请求头，以及按层提供来源的 `EffectiveEnv::from_layers_async`。通用凭据路径和内存凭据默认禁用 helper。Unix 的回收范围为 helper 自身的进程组。
- 旧版目录锁和新版文件锁的互斥协议各自独立。旧凭据、设置和信任数据文件仍可使用。
- 预热预算用于判断是否发出下一次请求，provider 的实收用量在响应后才能计入累计金额。
- 主机为 Linux。Windows Credential Manager 与 macOS Keychain 的真实系统服务交互未在各自原生平台执行。

## 验收环境

Linux x86_64，Cargo 1.99.1，rustc 1.99.1，cargo-nextest 0.9.151。任务书五条命令使用以下环境运行。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 指定命令结果

| 命令 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-config -- --check` | 0 | 通过，输出为空。 |
| `cargo check -p kiana-config --all-targets` | 0 | 通过，耗时 1.43 秒，无警告。 |
| `cargo clippy -p kiana-config --lib --bins --no-deps -- -D warnings` | 0 | 通过，耗时 0.62 秒。 |
| `cargo nextest run -p kiana-config --test-threads 4` | 100 | 81 个测试二进制，1045 通过、23 失败、1 跳过，0 超时。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 ratchet 和 serde 均通过，扫描 1950 个文件。 |

```text
Nextest run ID f081b9c3-5c65-401b-b68c-6c22a18acf1a with nextest profile: default
   Starting 1068 tests across 81 binaries (1 test skipped)
    Summary [  36.941s] 1068 tests run: 1045 passed, 23 failed, 1 skipped

[PASS] ratchet (scanned_files=1950, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1950)
Architecture checks: PASS (2/2)
```

- 22 个 HTTP、Radius 和远程模型目录用例在创建或绑定本地测试套接字时收到 `PermissionDenied`，原始信息为 `Operation not permitted`。独立的 Python socket 检查也在创建套接字时收到 `PermissionError: [Errno 1] Operation not permitted`。
- `env_registry::every_kiana_env_literal_is_registered` 报告跨 crate 源码中的 8 个未登记名称，分别为 `KIANA_ACCESSIBLE`、`KIANA_API_TOKEN`、`KIANA_DURABLE_LOCK_TEST_CHILD_PATH`、`KIANA_MESH_DEVICE_ID`、`KIANA_MESH_RELAY`、`KIANA_MESH_TOKEN`、`KIANA_OTLP_REDACT_LOCAL_PATHS` 和 `KIANA_SAFE_SETTING`。这些名称均来自其他 crate。
- 命令求值 17 项、环境设置 17 项、MDM/drop-in 16 项、内核锁 9 项、凭据存储及钥匙串 63 项、缓存预热 12 项和 Schema 发布 7 项全部通过。
- 非空模型路径落盘回归曾因注册触发的后台刷新抢占显式刷新而间歇失败。测试改为等待目录实际发布成功。最终全量通过该项，附加的 10 轮压力复跑也全部通过，运行编号为 `6bbaa7cb-f302-4d9e-975c-b8f64dabdfb8`。

## 跨平台补充检查

钥匙串隔离工程直接编译本仓库后端源码。Linux 隔离测试 8 项通过，Windows MSVC 与 macOS x86_64 目标的隔离严格 Clippy 均通过。两平台的 MDM 源文件也通过独立目标编译。

完整 crate 的补充交叉检查均退出 101。Windows 的 `zstd-sys` 缺少 `lib.exe`，`aws-lc-sys` 同时报告 NASM 不可用。macOS 的 `aws-lc-sys` 被本机 `cc` 拒绝的 `-arch` 和 `-mmacosx-version-min` 参数阻断。两个原生钥匙串服务的运行验证仍未完成。

## 范围核验

生产实现和回归测试位于 `crates/kiana-config`。该 crate 导出的 [设置 Schema](../../../schemas/settings.schema.json) 中，`cacheWarming.default` 也同步为 `off`。根 `Cargo.toml`、`Cargo.lock` 和 `.config/arch-ratchet.json` 的 SHA-256 校验与开工记录一致。Git 命令用于只读核对。

使用原架构脚本及原基线定向检查了本 crate 的 102 个生产 Rust 文件，ratchet 和 serde 均通过。新增的命令执行模块为 437 生产行，最长函数 56 行。新增的策略模块为 371 生产行，最长函数 97 行。新增的钥匙串分块模块为 251 生产行，最长函数 52 行。改动未新增 `serde_json::to_string` 调用。

早期验收发现旧测试将持久的锁文件当作残留，已更新断言以验证稳定锁文件、原始数据和临时文件清理。无结果事件流的回归曾达到 nextest 超时上限。预热器现利用事件队列完成信号识别这种关闭，给最终消息发布保留短暂的竞态窗口，随后停止排程。

指定命令的完整输出存放于 `/tmp/kiana-w16-s4.9oqAvl/delivery-*.log`。同目录保留了交叉检查及较早复跑的输出。
