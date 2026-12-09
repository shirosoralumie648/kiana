# W18-S3 执行结果

四条指定验收命令最终均退出 `0`。Nextest 运行 30 个测试二进制，326 项全部通过，默认配置另跳过 26 项。当前沙箱拒绝原生套接字监听，Linux UDS 文件权限实测仍缺少通过记录。

## 实现与回归覆盖

| 任务 | 实现和验证 |
| --- | --- |
| RPC-PRINT-001　HTTP 控制面 | 将请求解析、鉴权和入队的取消令牌与已受理回合的取消令牌分开。`session.prompt` 受理时从 Fanout 分配 `accepted_seq`，后台错误发送带 `turn_id`、`accepted_seq` 和稳定错误码的 `run.failed`。`session.interrupt` 发布中断请求并返回同一序列中的 `interrupt_seq`。主动中断与关停通过会话中止路径收尾。控制网关有 16 个派发槽、64 个排队位置，独立读请求可以并发处理，写操作继续遵守 WP21 的 CAS 与幂等规则。公开 `DaemonControlOptions` 和 `bind_daemon_with_control`，普通 `bind_daemon` 关闭配对和控制入口。 |
| RPC-PRINT-002　WP21 v3 与宿主入口 | stdio 和 Daemon 共用会话事件投影，发送增量文本、思考与工具参数，工具状态、审批提示、回合与运行终态使用同一 v3 事件信封。协商为 v3 后，扩展错误与扩展 UI 请求映射为 `attention`，协议输出只发送 v3 帧。`run_rpc_mode_with_io` / `RpcServer::run_with_input_options` 支持注入 I/O、取消令牌和信号注册开关。Headless 通过 `StreamInputMessage::ControlCancelRequest` 转发外部取消。 |
| RPC-PRINT-003　Daemon 入口加固 | TCP 限绑定回环，HTTP 请求验证 `Host` 和端口。CORS 使用精确 Origin 白名单，默认包含两个 Tauri Origin，并处理 `OPTIONS`。Bearer 或 30 秒单次票据可用于已配置认证的事件接口。票据绑定请求来源和 Origin。连接上限为 128，默认请求头和请求体期限为 5 秒及 10 秒，按来源和已认证控制客户端限流，每 30 秒清理过期状态。Unix 监听要求调用方提供当前用户独占目录，检查套接字所有者、文件身份和 `0600`，退出后清理绑定文件。 |
| RPC-PRINT-004　EventFeed | 订阅队列用 `Notify` 唤醒，SSE 和 WebSocket 在无事件时挂起，Daemon 对共享 feed 只安排一次心跳。 |
| ACP v1/v2 | `kiana_rpc_print::acp::run_acp_stdio` 使用预置 SDK 的 JSON-RPC 行传输，宿主注入读写流、取消令牌和会话工厂。覆盖协议协商、创建会话、prompt、取消、文本和工具状态流，以及权限请求。v2 Preview 的会话列表、续接、关闭、排队、幂等与回放在当前连接生命周期内生效。 |

### 接入行为

- WP21 图片附件采用内联 `data:image/…;base64,…`，并验证 `media_type`，随后交给 `AgentSession` 的图片处理流程。一次性审批可携带详情返回的 `decision_scope`，服务端校验它与待审批记录的资源摘要、到期时间一致。`hello.features` 声明已接通的能力。永久授权仍返回 `E_FEATURE_DEFERRED`。
- ACP JSON-RPC 行由预置 SDK 负责编解码，crate 自有 JSON 输出统一使用 `kiana-json`。v2 预览基于 SDK 的通用派发接口，其会话、幂等记录与回放历史的有效期为当前连接。宿主会话工厂负责工作区信任和会话配置，客户端自带的 MCP 服务、系统提示与额外工作区根目录未声明为支持能力。
- 当前执行环境禁止建立原生 TCP 和 Unix 监听。HTTP 协议回归在 Tokio 双工流上运行同一个 Hyper HTTP/1 handler。单独以 `KIANA_REQUIRE_DAEMON_SOCKET_TEST=1` 强制运行 Linux UDS 权限用例，退出 `101`，绑定阶段返回 `EPERM`（`os error 1`）。本次无法验证实际套接字文件的 `0600` 权限、经 UDS 的 HTTP 往返和退出清理。

## 验收记录

| 任务指定命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-rpc-print -- --check` | 0 | 格式通过 |
| `cargo clippy -p kiana-rpc-print --all-targets -- -D warnings` | 0 | 严格 Clippy 通过，零告警。修正既有测试的直接 JSON 序列化与 ACP 测试的 SDK 角色类型后复验。 |
| `cargo nextest run -p kiana-rpc-print --test-threads 4` | 0 | 326 通过，0 失败，26 跳过，测试耗时 15.147 秒。运行 ID 为 `bcc528fb-5edc-42b5-8283-8206b81468bf`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 两项均通过，各扫描 2,059 个源文件。ACP 文件最长 437 行。 |

- HTTP 回合测试 1/1。响应和连接关闭后，模型替身收到图片并继续执行，重复幂等键返回原受理结果，显式中断取消模型令牌，后台错误以 `run.failed` 回传。Daemon HTTP 集成测试 7/7，覆盖 Host、CORS、票据、超时、限流及控制面开关。
- stdio v3 与兼容性测试 5/5，ACP 双工测试 2/2，`rpc_ui_parity` 18/18。`mesh_live_e2e` 报告 4/4，其中两个双工用例执行了协议往返。两个原生 TCP 用例遇到 `EPERM` 后走既有的提前返回分支。
- 核对了 crate 清单、工作区清单和锁文件的前后 SHA-256。代码和测试改动均位于 `crates/kiana-rpc-print`，结果记录位于本报告。

~~~bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-rpc-print -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-rpc-print --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-rpc-print --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
~~~
