# W14-S6 验收结果

已完整阅读任务书和 `reports/crate-gap-audit/kiana-mcp.md`，并完成本切片指定的 MCP-001、002、003、004、006 改动。格式检查、全目标类型检查、严格 Clippy 和 `kiana-mcp` 范围的架构检查通过。全量验收仍有两项未通过：60 个测试在创建本地 TCP 监听时被沙箱拒绝，仓库级行数约束命中两个切片范围外的 `kiana-ai` 文件。

## 实现与回归

| 条目 | 实现与验证 |
| --- | --- |
| MCP-001 | Stdio 将 Unix 进程组 ID 与直接子进程 PID 分开跟踪。直接子进程退出后，关闭流程仍按截止时间向存活进程组发送 SIGTERM、SIGKILL，并在处理关闭事件后完成最终清理和注销。stdout、stderr 共用 3 秒排空预算，强杀后等待关闭通知也有 3 秒上限。直接子进程先退出的回归通过，Stdio 两个测试目标共 40 项通过。 |
| MCP-002 | `FetchResponse` 逐分片累计字节数。Streamable HTTP 的 JSON 响应使用 `max_message_bytes`，OAuth 元数据、令牌和注册成功响应使用 1 MiB 硬上限。错误体和 401/403 授权上下文最多读取 64 KiB，达到上限即停止读取。HTTP 错误对象继续保留原有的 8192 个 UTF-16 代码单元展示上限。公开的 `bytes()`、`text()`、`json()` 保留原签名并使用默认 16 MiB 上限。Stdio 超长行只报一次错误，丢弃到下一个换行符后恢复分帧。 |
| MCP-003 | 默认请求栈区分 `Public`、`Loopback`、`Private`、`Blocked`，允许显式配置的私网 MCP 基址，并阻止公网来源通过重定向或 OAuth 发现访问私网、回环和云元数据地址。同源限制覆盖自定义认证头、会话头和请求体。读取 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY` 和 `NO_PROXY`，回环保持直连。地址分级、来源传递和代理配置的无网络用例通过，真实代理转发用例受 TCP 监听限制。 |
| MCP-004 | 受保护资源发现、授权服务器元数据、注册、授权和令牌使用统一的安全端点校验。明文 HTTP 仅允许回环端点，HTTPS 来源不可降级至 HTTP。回环判定覆盖 `127.0.0.0/8`、IPv6 回环及大小写无关的 `localhost.`。授权服务器候选使用 `Url::set_path`，路径含双斜杠时仍保留原始 origin。HTTPS 要求、回环例外和发现路径回归通过。 |
| MCP-006 | 响应流续传首次收到 405 即结束等待中的请求。独立 GET 流收到 405 时停止重连，普通 POST 仍可用。已建立会话的 GET 或续传收到 404 时立即取消传输，发出 `McpSessionExpiredError` 和关闭通知，交由现有上层重连机制处理。EOF 丢弃未完整结束的事件块，重连根据有效消息推进，等待限制为 100 毫秒至 60 秒。内存 Fetch 的 404、405 回归和 SSE 解析向量通过。 |

默认客户端在本地 DNS 校验和连接阶段执行地址级别检查。环境代理是显式配置的受信任网络跳点，代理侧的 DNS 由代理控制。注入现成 `reqwest::Client` 时，底层 DNS、代理和重定向策略由调用方配置，`ReqwestFetch::from_client` 仍会校验初始 URL 的协议和地址级别。进程组清理已在 Linux 验证，Windows 未实测。

## 验收命令

五条命令都使用任务书指定的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际输出与结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-mcp -- --check` | 0 | 无输出。 |
| `cargo check -p kiana-mcp --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.91s`` |
| `cargo clippy -p kiana-mcp --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.25s`` |
| `cargo nextest run -p kiana-mcp --test-threads 4` | 100 | `Summary [  29.556s] 460 tests run: 400 passed, 60 failed, 0 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | `Architecture checks: FAIL (1/2)`，ratchet 失败，serde 通过。 |

### Nextest 失败分类

逐项核对了 60 个失败记录。全部在创建本地 TCP 监听时命中沙箱权限限制，原始错误为 `PermissionDenied`、`Operation not permitted` 或 OAuth 回调包装后的 `listen EACCES: permission denied 127.0.0.1:0`。真实 TCP 的 Fetch、代理、OAuth 回调和 Streamable HTTP 路径因此未完成端到端验证。Nextest 记录如下。

```text
Nextest run ID 3b9feec1-d0eb-4906-b105-3ddb0d446451 with nextest profile: default
Starting 460 tests across 13 binaries
Summary [  29.556s] 460 tests run: 400 passed, 60 failed, 0 skipped
error: test run failed
```

### 架构检查输出

```text
[FAIL] ratchet (scanned_files=1900, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-ai/src/api/openai_codex_responses.rs: inline_test_lines 2251 exceeds limit 2246
  crates/kiana-ai/src/utils/transcript.rs: prod_lines 577 exceeds limit 569
[PASS] serde (scanned_files=1900)
Architecture checks: FAIL (1/2)
```

使用同一脚本对 `crates/kiana-mcp/src` 的 58 个 Rust 文件单独检查，ratchet 和 serde 均通过，未调整基线。新生产模块 `address_policy.rs` 与 `stdio/process.rs` 分别为 296 和 285 生产行，单函数最大长度分别为 43 和 47 行。另执行了 `git diff --check -- crates/kiana-mcp`，退出码为 0。

本次修改限定在 `crates/kiana-mcp` 与本报告。根 `Cargo.toml`、`Cargo.lock` 和其他 crate 未由本次任务修改。未执行 Git 写操作。验收原始日志保存在本机 `/tmp/kiana-w14-s6-verified.PzATu3/`。
