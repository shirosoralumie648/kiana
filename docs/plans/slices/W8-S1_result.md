# W8-S1 实施与验收结果

实施日期为 2026-12-02。全仓架构检查四项通过，指定 nextest 命令中 421 项通过、1 项失败、4 项跳过。失败用例需要绑定本机 TCP 端口，当前沙箱拒绝了 `bind(127.0.0.1:0)`。`kiana connect` 可校验并输出连接计划，实时远控仍缺少 Mesh 帧收发接口。

## 实施情况

| 任务 | 结果 |
| --- | --- |
| 1. 清零 hygiene | 删除空的 `source_resolver.rs` 和 `lib.rs` 的模块声明，同步当前架构索引。验收显示 `[PASS] hygiene`，全仓零报告项。历史切片报告中的旧检查记录原样保留。 |
| 2. 收口 `Args::offline` | 更新字段说明。启动期仍先检查原始 argv 和 `KIANA_OFFLINE`，后续模式分发直接消费 `parsed.offline`。`doctor` 依旧在普通启动前短路并处理自己的 `--offline`，RPC 目录刷新和 IDE 自动连接继续使用启动离线结论。 |
| 3. `--ephemeral` 临时模式 | 新增 `EphemeralPolicy` 和 `EphemeralSessionGuard`。认证走进程内凭证存储，CLI 密钥装入可覆写清理的缓冲区。普通会话自动使用 `--no-session`，使用内存配置和模型目录缓存，关闭记忆及连续性、滚动日志、配置监听心跳、安装遥测和会话遥测。磁盘迁移、托管安装清理、启动 IDE 连接和 cron 均跳过。 |
| 4. `kiana connect` | 已实现子命令、帮助、规范 JSON dry-run、WSS 与显式回环 WS 校验、默认只读权限、根目录规范化和越界拦截、E2EE 与临时模式字段，以及查询参数脱敏。实时分支在启动握手前返回错误。 |
| 5. 拆分 `app.rs` | 以任务开始时磁盘上的 4,848 行版本为基准，将启动、命令、认证、会话、权限、资源和模式编排拆到 `app/`。既有测试移入 `app/tests.rs`，保留 `app::main`、`MainOptions`、`create_session_manager`、`default_interactive_continuity` 和 crate 内的 `resolve_session_dir` 访问路径。原有共享会话目录解析和 daemon 随机令牌逻辑保留。 |

临时模式提供简化的逐行终端会话，支持 `/exit` 和 Ctrl-C。采用这条入口是因为常规 TUI 会初始化粘贴缓存，并有可打开磁盘会话的命令。临时 RPC 复用原协议，支持在内存中新建、命名和查询会话，并拒绝 Shell、恢复磁盘会话和 HTML 导出。公开帮助沿用既有逐字快照，临时登录 CLI 支持 `kiana auth login --ephemeral --api-key-stdin`，凭证在该次调用退出时清理。调用不会把临时密钥写入环境变量。真实 CLI 进程在启动时将 `KIANA_TELEMETRY` 设为 `0`，该进程的环境随进程退出释放。覆写清理覆盖本切片持有的缓冲区，提供方及网络库内部的临时副本未做内存取证。

实时 `connect` 的阻塞点是 `kiana_rpc_print::mesh_client::MeshRelayEndpoint::connect` 只返回底层 WebSocket 类型，现有公共面提供字符串帧编解码，帧读写则依赖本 crate 未直接依赖的 `Stream`、`Sink` 与 WebSocket 消息类型。最小的后续接线是在 `kiana-rpc-print` 用既有依赖暴露类型化收发，并接入设备身份确认、保活、任务路由、权限复核与 E2EE。当前 Worker 会在 WebSocket 握手时断开旧的同设备连接，并让其在途任务失败，因此 CLI 在缺少帧处理能力时直接退出。本切片的测试覆盖连接计划和这条失败路径，未验证在线远控或 E2EE 收发。

## 任务指定验收命令

所有命令使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-coding-agent -- --check` | 0 | 无输出，格式一致。 |
| `cargo check -p kiana-coding-agent --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.62s``。 |
| `cargo nextest run -p kiana-coding-agent --test ephemeral_zero_trace --test connect_cli --test args --test cli_smoke --lib --test-threads 4` | 100 | `422 tests run: 421 passed, 1 failed, 4 skipped`。最终运行 ID 为 `8e76708d-df9f-4b24-971c-7062a5b12ca3`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde --check-hygiene --check-docs` | 0 | 四项通过。 |
| `git diff Cargo.lock` | 0 | 工作树相对 Git 索引仍有任务开始前的 16 行增加，前后命令输出逐字一致。 |

```text
[PASS] ratchet (scanned_files=1720, baseline_entries=519, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1720)
[PASS] docs
[PASS] hygiene (scanned_files=1720)
Architecture checks: PASS (4/4)
```

`cli_smoke::serve_mode_serves_health_and_events_then_shuts_down_on_sigint` 是指定套件中唯一失败的用例。独立的 Python socket 探针尝试绑定同一回环地址时也得到 `PermissionError [Errno 1] Operation not permitted`。测试保留原断言。

```text
Error: failed to start daemon on 127.0.0.1:0: Operation not permitted (os error 1)
```

两项临时模式集成测试及九项 connect 集成测试全部通过。临时模式分别在空目录和已有 `auth.json`、会话、记忆、日志与设备密钥的目录运行子进程。测试在登录及 RPC 运行后逐次比对目录项、文件内容、权限和修改时间，均为零新增、零删除、零修改。两份既有帮助黄金快照、子进程帮助精确比较及 fallback model 优先级用例均通过。

以原始 `app.rs` 对照迁移后的 `app/tests.rs`，22 个测试函数名全部保留。物理行数最大的应用生产模块 `app/modes.rs` 为 597 行。架构检查计算的应用生产函数最大长度为 119 行。`ephemeral.rs` 为 248 行，最长函数 20 行。`connect_cli.rs` 为 245 行，最长函数 34 行。临时终端另用伪终端启动，输入 `/exit` 后退出码为 0，隔离的 HOME、agent 目录与 cwd 仅保留预先创建的三个空目录。

## 补充验收

- `RUSTDOCFLAGS='-D rustdoc::broken_intra_doc_links -D rustdoc::private_intra_doc_links -D rustdoc::redundant_explicit_links' cargo doc -p kiana-coding-agent --no-deps` 退出 0，未产生警告，生成 `/data/cargo-target/doc/kiana_coding_agent/index.html`。首次严格检查发现的既有 `ToolDefinition` 断链以及三个指向私有项的链接已修正。
- `cargo nextest run -p kiana-coding-agent --test auth_cli --test doctor --test doctor_json --test ide_degrade --test-threads 4` 退出 0，`45 tests run: 45 passed, 0 skipped`。覆盖普通认证读写、`doctor --offline` 和 IDE 启动跳过探测。
- `git diff --check -- ARCHITECTURE.md crates/kiana-coding-agent docs/plans/slices/W8-S1_result.md` 退出 0。

`Cargo.lock` 前后 SHA-256 均为 `823de8e46dd4f5709c0932c936f72a78a644432e396019def96236b6ca609305`。锁文件差异输出的 SHA-256 前后一致，均为 `e0c72c707b6cf6278e456f52742b30eadb7a25a3d32fd510eb6f20eb7b743ca2`。根 `Cargo.toml` 与本 crate 的 `Cargo.toml` 内容哈希也一致。变更范围为本 crate、架构文档中本 crate 的索引和本报告。未执行 Git 写命令。
