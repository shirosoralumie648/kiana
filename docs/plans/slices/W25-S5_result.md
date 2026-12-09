# W25-S5 实施与验收报告

本切片完成了 `crates/kiana-sdk` 的 Stage 3A 能力闭环（覆盖 `SDK-PM-01/02/03/08/09/10`，连同既有的 `SDK-PM-04/05/06/07` 形成 10/10 完整闭环），并新增了零第三方依赖的官方 TypeScript SDK（`sdks/typescript/`，`@kiana/sdk`）与纯标准库 Python SDK（`sdks/python/`，`kiana-sdk`）。全部代码改动严格限定在 `crates/kiana-sdk/**`、`sdks/typescript/**`、`sdks/python/**` 与本报告文件内，未修改任何 `Cargo.toml`、`Cargo.lock` 或其他 Rust crate，未执行任何 git 写操作。

## 1. 核心交付与条目对照

| 审计条目 | 实施内容与关键位置 |
| --- | --- |
| **SDK-PM-01**（细分 `SdkError` + `CiExitCode` + 启动期崩溃前置暴露） | 重构 `crates/kiana-sdk/src/error.rs`，将 `SdkError` 细分为 `BinaryNotFound`（保留 `executable` 路径并给出 `PATH`/`KIANA_BIN`/`.executable(...)` 修复指引）、`Spawn`、`InvalidConfig`、`AuthRequired`、`PermissionDenied`、`BudgetExceeded`、`TurnFailed`、`UnsupportedProtocol`、`Protocol`、`Io`、`Exit`、`Closed`、`Cancelled`、`Timeout`，提供 `SdkError::ci_exit_code()`、`from_exit()`、`from_error_info()`、`from_result()`、`is_retryable()`、`retry_after_ms()`，完整映射无头契约 `CiExitCode`（`0/2/3/4/5/130`）并重导出 `ErrorInfo`、`ProtocolErrorCode`、`ResultErrorCategory`、`CiExitCode` 等 W24-S1 类型。在 `ResultObjectExt`（`crates/kiana-sdk/src/query.rs`）提供 `into_ok()` 防止调用方静默吞掉失败轮次。在 `KianaClient::connect()`（`crates/kiana-sdk/src/client.rs`、`src/process.rs`、`src/process/io.rs`）中接入启动就绪等待与可选 `InitializeRequest` 版本/能力握手，启动期崩溃、鉴权失败或版本冲突立即返回对应 `SdkError` 与 `stderr` 诊断，不再延迟到首轮 `prompt()`。 |
| **SDK-PM-03**（自定义工具、多模态输入、按轮泛型结构化输出、`session_id()` 与只读安全基线） | ① 安全只读基线：`KianaOptions::default()` 默认设置为 `permission_mode: Some(PermissionMode::ReadOnly)`，并新增声明式 `CapabilitiesConfig`（`crates/kiana-sdk/src/options/capabilities.rs`）按需授权工作区写/执行/联网，永不隐式启用 `BypassPermissions`（支持 `.inherit_cli_permission_mode()` 显式沿用 CLI 设置）；同步补齐 `.provider()`、`.add_dir()`、`.no_mcp()`、`.no_extensions()`、`.on_stderr_line()` 与 `KIANA_BIN` 环境变量解析。② 宿主自定义工具：新增 `crates/kiana-sdk/src/tools.rs`（`ToolDefinition`、`ToolCallRequest`、`ToolCallOutput`、`ToolCallError` 区分模型可见与宿主错误、`ToolHandler`/`ToolCallback`、`ToolCallbacks`），在 `read_stdout` 中支持双向 `call_host_tool`/`call_tool` 控制帧、取消令牌与 panic 隔离。③ 多模态输入：新增 `crates/kiana-sdk/src/input.rs`（`InputBlock::Text`/`Image`/`Attachment`、内置零依赖 Base64 编码、`QueryInput`、`QueryOptions` 支持 `query_id`/按轮 `json_schema`/`CancellationToken`），兼容 W24-S1 `UserInputBlock`。④ 按轮泛型结构化输出：在 `ResultObjectExt` 新增 `structured_output_as<T>()` / `require_structured_output<T>()`，在 `KianaSession` 与 `KianaClient` 新增 `prompt_structured<T>()`（兼容对象与顶层数组结果）。⑤ 会话元数据：`KianaSession::session_id()`、`system_init()`、`initialize_response()`、`registered_tools()` 可在 `connect()` 返回后直接查询。 |
| **SDK-PM-08**（文档与模块边界清晰化） | 清理 `crates/kiana-sdk/src/lib.rs` 顶层文档、补写 `crates/kiana-sdk/README.md`，并在 `gateway.rs`、`identity.rs`、`mesh.rs`、`sync.rs` 顶部补充模块边界注释，明确区分「本地程序化 SDK（`KianaClient`/`KianaSession`）」「离线测试替身（`testing`）」与「云端/远控纯契约（与 `KianaClient` 零运行时耦合）」，同时修正顶层 Quickstart 示例调用 `result.into_ok()?`。 |
| **SDK-PM-09**（启动前冲突校验 + 强类型审批/执行事件与轮次聚合） | 新增 `crates/kiana-sdk/src/options/validate.rs`，在 `connect()` 前自动校验参数冲突（空可执行路径、非正/NaN/无穷预算、`no_tools` 与 `tools`/`exclude_tools` 冲突、工具白黑名单重叠、`session_id` 与 `Continue`/`Resume`/`NoSession` 冲突、`ReadOnly` 与 `DangerFullAccess`/`auto_approve_ask` 冲突、`BypassPermissions` 与 `permission_handler` 冲突、非对象 `json_schema`、自定义工具空名或重名）。新增 `crates/kiana-sdk/src/turn.rs` 与 `Query::collect_turn()` / `collect_turn_with_handler()` / `KianaSession::run_turn()`，聚合单轮文本增量、思考增量、`bash_execution_update`、工具调用（合并 `start`/`update`/`end`）、强类型审批事件（`PermissionRequested`/`PermissionDecided`/`PermissionDenied`）与 `WorkEvent`。 |
| **SDK-PM-10**（`MockTransport` / `ReplayTransport` 离线测试替身） | 新增 `crates/kiana-sdk/src/testing.rs`、`src/testing/mock.rs`、`src/testing/replay.rs`（以及 `KianaClient::connect_mock` / `KianaClient::replay`、`sample_ok_result`），通过 `tokio::io::duplex` 复用真实 `Transport` / `read_stdout` / `write_stdin` / `PermissionCallbacks` / `ToolCallbacks` 管道，支持脚本化多轮流式事件、权限回调、宿主自定义工具、启动期崩溃注入、`initialize` 握手协商、入站帧录制断言以及 JSONL 轨迹文件离线回放。 |
| **SDK-PM-02**（官方 TypeScript 与 Python 薄封装 SDK） | ① **`sdks/typescript/`**（`@kiana/sdk`，零第三方依赖，Node 22+ 原生可运行）：包含 `package.json`、`src/index.ts`、`src/errors.ts`、`src/protocol.ts`、`src/client.ts`、`tests/fake-kiana.mjs`、`tests/sdk.test.ts`、`README.md`，完整封装 `kiana --print --input-format stream-json --output-format stream-json`、默认只读基线与冲突校验、流式 `textDeltas()` 异步迭代、`prompt()`、`promptStructured<T>()`、`runTurn()`、双向 `onPermission`（含 `AbortSignal` 取消）与 `toolHandlers`、`CiExitCode` 错误层级、`initialize` 握手与 `Symbol.asyncDispose`。② **`sdks/python/`**（`kiana-sdk`，纯 Python 3.10+ 标准库）：包含 `pyproject.toml`、`kiana_sdk/__init__.py`、`kiana_sdk/errors.py`、`kiana_sdk/protocol.py`、`kiana_sdk/client.py`、`tests/fake_kiana.py`、`tests/test_sdk.py`、`README.md`，同等提供默认只读基线、冲突校验、上下文管理器、`iter_text_deltas()`、`prompt()`、`prompt_structured()`、`run_turn()`、双向权限回调（含 `threading.Event` 取消）与自定义工具、`CiExitCode` 异常层级与 `initialize` 握手。 |

## 2. 兼容性与约束核查

- **W24-S1 `ResultObject` 适配**：`kiana-sdk` 已适配 `ResultObject` 新增的 `error_code`、`error_category`、`exit_code`、`duration_ms`、`query_id` 字段，无任何编译告警；`SdkError::from_result` 与 TS/Python 的 `classifyResultError` / `classify_result_error` 均优先利用结构化错误码与退出码。
- **零禁令违规**：
  - 未修改任何 `Cargo.toml`、`Cargo.lock` 或其他 Rust crate。
  - `crates/kiana-sdk/src/**` 生产路径 0 处 `serde_json::to_string`，统一经 `kiana-json` / `kiana-headless-protocol::jsonl` 序列化。
  - `crates/kiana-sdk` 继续保持 7/7 WASM 严格可移植通过（`blockers=0`）与 `x86_64-pc-windows-msvc` 交叉编译通过。
- **边界说明**：`kiana-rpc-print` 尚未接线 `ControlRequestPayload::Initialize` 与 `call_host_tool`（属范围外 crate），因此默认 `connect()` 通过启动首帧（`session`/`system_init`）与早退监测完成前验，同时通过显式 `.initialize(InitializeRequest)` 支持 v1.0 协议握手，兼顾当前真实 `kiana` 二进制与未来协议宿主。

## 3. 验收命令与实测结果

统一 Cargo 环境变量：`CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 验收命令 | 退出码 | 实测结果摘要 |
| --- | :---: | --- |
| `cargo fmt -p kiana-sdk -- --check` | `0` | 格式检查通过，无 diff。 |
| `cargo check -p kiana-sdk --target x86_64-pc-windows-msvc` | `0` | Windows MSVC 目标交叉检查通过，0 告警。 |
| `cargo clippy -p kiana-sdk --all-targets -- -D warnings` | `0` | 全目标 Clippy 通过，0 告警。 |
| `cargo nextest run -p kiana-sdk --test-threads 4`（及 `cargo test -p kiana-sdk` 明细核验） | `0` | 全部 69 项 Rust 测试通过（`lib` 15 + `client` 19 + `cloud_mesh_contracts` 21 + `lifecycle` 8 + `stage3_sdk` 6），0 失败、0 跳过；doc-test 1 项编译通过。 |
| `cd /home/ctyun/code/kiana/sdks/typescript && node --test tests/*.test.ts` | `0` | Node v26.12.1 原生运行 7/7 项测试通过（0 失败、0 跳过、无残留子进程）。 |
| `cd /home/ctyun/code/kiana && python3 -m unittest discover -s sdks/python/tests -v` | `0` | Python 3.10.12 运行 7/7 项测试通过（0 失败、0 `ResourceWarning`）。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | `0` | 7/7 核心 crate 全部 PASS（`kiana-sdk` `blockers=0`）。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `1`（范围外） | `serde` 全仓 PASS（2230 文件 0 违规）；`ratchet` 中 **`crates/kiana-sdk` 0 违规**。全仓退出码 `1` 仅由任务范围外的 10 条既存在 `crates/kiana-mcp/src/**` 违规引起（`auth_provider.rs`、`client/requests.rs`、`oauth/discovery.rs`、`oauth/flow/orchestration.rs`、`oauth/flow/token.rs`、`oauth/types.rs`、`protocol_types/llm.rs`、`transports/streamable_http/http.rs`、`transports/streamable_http/mod.rs`、`transports.rs`）。 |
| `python3 scripts/check_cpo_redlines.py --check` | `0` | PASS（扫描 2230 文件，`new=0`）。 |
