# W15-S6 实施与验收报告

执行日期为 2026 年 12 月 3 日，时区为 Asia/Shanghai。实施依据为任务单和 kiana-core 审计报告。 [任务单](W15-S6_task.md) · [审计报告](../../../reports/crate-gap-audit/kiana-core.md)

## 实施结果

| 审计项 | 结果 |
| --- | --- |
| CORE-001 HTTP/TLS | 超时重配沿用当前 TLS 选项。主客户端与手动重定向客户端由同一份超时、代理、信任根和客户端身份配置构建，手动入口保持禁用自动重定向。TLS 或代理非法时，获取客户端返回结构化配置错误。旧的共享客户端入口保留原返回类型，新请求会在连接前失败并携带该错误。加密私钥按 PEM 块头和传统 PEM 加密头字段识别。 |
| CORE-002 stdout | Unix 原子复制 stdout 协议描述符并设置 close-on-exec，再用 `dup2` 将 fd 1 指向 stderr。协议通过保留的描述符发送。写队列最多容纳 256 条等待记录，待写字节（含正写入的记录）上限为 32 MiB。队列超限、断管及写入超时可查询，异步等待支持截止时间与取消。 |
| CORE-003 ArtifactStore | 新增显式调用的 `ArtifactStore::garbage_collect`。支持 TTL、按最旧目录优先回收以达到字节目标、按独立 TTL 清理孤儿 `.tmp-*`，以及保护仍在使用的会话。路径检查使用规范路径及链接元数据，拒绝会话目录和 artifact 文件上的符号链接或重解析点。读取时使用不跟随链接的选项打开最终文件。保存时在基目录文件锁保护下检查同名目标并原子发布。多个实例通过持久化编号分配避免重复 ID。 |
| CORE-004 文件锁与进程 | `FileLock` 使用标准库 `File::try_lock()`，关闭句柄或进程退出时由内核释放。`acquire_with_timeout` 在竞争持续到时限时返回 `TimedOut`。Linux 读取 `/proc` 启动指纹，macOS 使用 `proc_pidinfo(PROC_PIDTBSDINFO)`，Windows 使用 `OpenProcess`、零时等待和 `GetProcessTimes`。 |
| CORE-006 语法高亮 | `syntax_highlight.rs` 从 6,304 行降至 538 行。以 `SyntaxSet::load_defaults_newlines()` 为基础，为默认语法集中缺少的 TypeScript、TOML、Nix、Kotlin、Swift、Dart 补充语法。超过 512 KiB、10,000 行或单行超过 4 KiB 时回退为纯文本。公开类型、常量与函数签名保留，语法会在首次查询时按需加载。终端着色使用现有主题键，HTML renderer 继续通过旧输出的逐字节测试。 |

替换语法引擎会改变部分 token 边界。旧 highlight.js 代码语料用于验证多语言着色和源码保真，另用定向断言验证主要语法、主题作用域、换行和熔断行为。Unix 的 fd 重定向覆盖写入 fd 1 的 Rust 和 C 输出，非 Unix 平台沿用应用层路由。ArtifactStore GC 由调用方显式触发，调用时可传入活跃会话。规范路径与最终文件不跟随链接的检查覆盖静态链接绕过，目录路径操作仍基于路径名。

在本切片内，HTTP 调度器首次初始化可读取已有的 `NODE_EXTRA_CA_CERTS` 和 `CLAUDE_CODE_CLIENT_*` 环境配置。应用层配置到 `TlsSettingsInput` 的接线属于其他 crate，超出本切片的修改范围。已取得旧客户端的在途请求仍使用原客户端配置。

平台接口参考 [Apple XNU 的进程信息结构](https://github.com/apple/darwin-xnu/blob/main/bsd/sys/proc_info.h) 与 [Microsoft GetProcessTimes 文档](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes)。

## 指定验收

运行环境为 Linux x86_64、Rust 1.99.1、cargo-nextest 0.9.151。任务指定的 Cargo 验收命令均使用以下变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际输出 | 日志 |
| --- | ---: | --- | --- |
| `cargo fmt -p kiana-core -- --check` | 0 | 无标准输出。 | [完整输出](/tmp/kiana-w15-s6-validation/acceptance/fmt.log) |
| `cargo check -p kiana-core --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 45s``。 | [完整输出](/tmp/kiana-w15-s6-validation/acceptance/check.log) |
| `cargo clippy -p kiana-core --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.78s``。 | [完整输出](/tmp/kiana-w15-s6-validation/acceptance/clippy.log) |
| `cargo nextest run -p kiana-core --lib --test-threads 4` | 100 | `Summary [   3.361s] 118 tests run: 117 passed, 1 failed, 0 skipped`。 | [完整输出](/tmp/kiana-w15-s6-validation/acceptance/lib.log) |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 架构与序列化检查见下方原始输出。 | [完整输出](/tmp/kiana-w15-s6-validation/acceptance/architecture.log) |

```text
[PASS] ratchet (scanned_files=1930, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1930)
Architecture checks: PASS (2/2)
```

库测试中，`tools_manager::tests::mismatched_published_checksum_removes_download` 启动 Wiremock 时，当前沙箱拒绝绑定回环端口。失败发生在启动本地测试服务时。其余库测试通过。

```text
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
```

## 补充验证

- 不需要监听 TCP 端口的定向集成测试通过。`Summary [  16.748s] 38 tests run: 38 passed, 25 skipped`。覆盖主要语言及精确 HTML 渲染、Rust/C 写入 fd 1 时的协议隔离、TLS 配置错误和非法代理对数字地址的连接前拒绝及配置恢复。 [完整输出](/tmp/kiana-w15-s6-validation/final/focused.log)
- 扩展集成运行包含 TLS/mTLS、真实代理和工具下载。`Summary [  16.832s] 150 tests run: 91 passed, 59 failed, 0 skipped`。59 个失败均记录了回环监听端口的 `PermissionDenied`，实际 TLS 握手、代理中转和下载结果因此未能验证。 [完整输出](/tmp/kiana-w15-s6-validation/final/integration.log)
- `cargo check -p kiana-theme -p kiana-interactive -p kiana-export --all-targets` 退出码为 0。``Finished `dev` profile [unoptimized + debuginfo] target(s) in 56.56s``。 [完整输出](/tmp/kiana-w15-s6-validation/acceptance/downstream.log)
- `cargo nextest run -p kiana-theme --lib -E 'test(highlight_code)' --test-threads 4` 退出码为 0。`Summary [   1.562s] 2 tests run: 2 passed, 46 skipped`。 [完整输出](/tmp/kiana-w15-s6-validation/final/theme.log)
- 文件锁与进程模块通过 `x86_64-apple-darwin` 和 `x86_64-pc-windows-msvc` 的交叉编译检查，两平台的原生运行时行为仍待验证。 [完整输出](/tmp/kiana-w15-s6-validation/acceptance/platform.log)

## 改动范围

实现文件均位于 `crates/kiana-core`。根 `Cargo.toml` 和 `Cargo.lock` 在开始与结束时的 SHA-256 一致。Git 操作均为只读。`git diff --check` 对本切片路径通过。最终架构检查覆盖了生产代码行数、函数长度和序列化规则。

本切片的代码与报告已交付。完整验收仍受回环端口权限限制。
