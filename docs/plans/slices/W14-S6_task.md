# Slice W14-S6: `kiana-mcp` — 清零 2 项 P0 (`MCP-001/002`) + 代理/同源重定向/OAuth HTTPS/SSE 状态机加固 (`MCP-003/004/006`)

## 背景与范围
- 负责 crate：`crates/kiana-mcp`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-mcp.md`（重点 `MCP-001`~`006`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`MCP-001` [P0]：彻底修复 `StdioTransport::close_impl` 孙进程永久死锁与进程组泄漏**
   - 将子进程 `pgid` 独立保存为 `process_group_id: Option<i32>`，直到 `handle_child_close()` 与最终进程组清理完成后再清除并移出 `live_process_groups`；
   - 在 `close_impl` 的 `term_deadline`/`kill_deadline` 及退出前补全对 `process_group_id` 的 `kill_process_tree(SIGTERM/SIGKILL)`，为 `stdout_done`/`stderr_done` 与 `child_closed` 等待加上有界超时（杜绝孙进程持有 stdout 管道导致永久死锁！）。
2. **`MCP-002` [P0]：消除 HTTP/OAuth 响应体无界缓冲 OOM DoS 与 Stdio 超长行断帧损坏**
   - 为 `FetchResponse` 引入流式累计字节计数的 `read_bounded_bytes(max_bytes)` 与 `read_truncated_text(max_bytes)`，超上限立即中止读取返回错误（JSON 走 `max_message_bytes`，OAuth 元数据/令牌/注册 1 MiB，错误体/401/403 64 KiB），全面替换无界 `response.json()`/`bytes()`/`text()`；
   - 在 `StdioTransport` 中，单行超过 `max_message_bytes` 时丢弃整行直到下一个 `\n` 并报告明确错误，严禁把剩余半行当成下一帧解析导致断帧损坏！
3. **`MCP-003`/`004`/`006` [P1]：企业代理/同源重定向安全 + OAuth HTTPS 强制 + Streamable HTTP 状态机修复**
   - 将地址策略分级为 `Public`/`Loopback`/`Private`/`Blocked`（`169.254.169.254` 云元数据恒禁），禁止公网重定向/OAuth 发现降权访问私网/回环，取消跨源重定向携带敏感头，支持环境代理；
   - 在 `register_client`、`start_authorization` 与受保护资源发现中统一强制 `secure_endpoint`（防 HTTPS 降级），扩展 `loopback()` 覆盖完整 `127.0.0.0/8` 与 `localhost.`，修复 `build_authorization_server_discovery_urls` 用 `url.set_path(...)` 禁止 `//` 切换主机；
   - 修复 `streams.rs`：405 立即终止重连不再空转 5 轮，404 (`McpSessionExpiredError`) 显式关闭传输并通知重连，消除 1ms 热旋与 EOF 死循环。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-mcp -- --check
cargo check -p kiana-mcp --all-targets
cargo clippy -p kiana-mcp --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-mcp --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S6_result.md`。
