# Slice `W23-S3`: `kiana-mcp` Stage 2 全量闭环（遗留 `2024-11-05` HTTP+SSE 降级、现代原语 Elicitation/Sampling/Tasks/订阅、OAuth 加固与 stdio 排障 · `MCP-PM-01/02/03/07/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-mcp/**` 与结果报告 `docs/plans/slices/W23-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-mcp.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.2 & §15.4 `kiana-mcp` 行。

## 2. 核心整改清单（`MCP-PM-01/02/03/07/08/09/10` 全清，实现 `kiana-mcp` 10/10 闭环）
1. **`MCP-PM-01` [Must-Have] 补齐遗留 `2024-11-05` HTTP+SSE 传输层与自动降级**：
   - 实现 `2024-11-05` HTTP+SSE 客户端传输（GET `/sse` 获取 `endpoint` 事件 → POST JSON-RPC 消息 → 接收 SSE 响应事件），并在自动连接器中支持先尝试 Streamable HTTP、遇到 404/405/不支持时平滑降级至遗留 HTTP+SSE，同时保持全部既有 Streamable HTTP 回归测试 100% 通过。
2. **`MCP-PM-02` [Must-Have] 补齐现代 MCP 交互原语**：
   - 补全类型定义与客户端处理入口：`elicitation/create`（用户结构化询问）、`sampling/createMessage`、长任务 `tasks/*`、`resources/subscribe` & `resources/unsubscribe` & `notifications/resources/updated`、`logging/setLevel` 与 `completion/complete`。
3. **`MCP-PM-03` [Must-Have] 加固真实世界 OAuth 兼容性**：
   - 兼容常见非标 OAuth 400/401 错误响应自愈；补齐 RFC 7009 token 吊销入口；防止单次存储写抖动永久毒化写链（错误恢复后允许后续写入）；对安全的同站/受控跨源重定向提供明确策略校验与诊断。
4. **`MCP-PM-07/08/09/10` [Should/Nice-to-Have] stdio 排障、会话自愈、多模态完整性与无头辅助**：
   - stdio 传输保留退出码与有界 `stderr` 尾部，**按 UTF-8 字符边界截断日志防止中文出现 `U+FFFD` 乱码**，遇到 stdout 非 JSON 杂音输出清晰排障提示；
   - `McpClient` 补齐 404 会话过期自动重建重连与可分级超时（启动握手 / 普通调用 / 慢工具独立配置）；
   - `to_llm_content` 保留 `ResourceLink` 描述与 `annotations`，8 MiB stdio 上限截断输出明确引导；提供 SSH/无头手动粘贴回调 URL 辅助与 `roots/list_changed` 便捷方法及连接诊断快照。

## 3. 验收命令（全部必须退出 0；若沙箱禁回环 TCP，请注明受限用例由主控宿主机实网复跑）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-mcp -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-mcp --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-mcp --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
