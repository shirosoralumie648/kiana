# Slice `W17-S4`: `kiana-builtin-extensions` P0 Codemode/MCP 安全封顶 + 确定性 KV-Cache 排序

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-builtin-extensions/**` 与结果报告 `docs/plans/slices/W17-S4_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-extensions`（`W17-S3`）、`kiana-codemode`（`W14-S5`）、`kiana-mcp`（`W14-S6`）、`kiana-durable`（`W15-S5`）均已完成；可阅读 `reports/crate-gap-audit/kiana-builtin-extensions.md`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1）
1. **`EXT-01` [P0 Security] 封顶 Codemode `// @options:` 预算与嵌套工具并发**：
   - 在 `crates/kiana-builtin-extensions/src/codemode/execute.rs` 中建立不可被脚本注释超越的宿主硬上限：
     - `max_timeout_ms`（默认 `300_000` ms，可经宿主配置/环境变量收紧，严禁脚本通过 `// @options: {"timeoutMs": 2147483647}` 放大）；
     - `max_output_tokens_cap`（默认 `25_000`）+ 强兜底 `max_output_bytes`（如 256 KiB）与 `max_output_lines`（如 4,000 行），对齐 `kiana-durable/src/codemode/output.rs::Limits`；
   - 为 `sandbox_tools` 嵌套工具调用增加单脚本并发上限 `Semaphore`（如默认 8 路并发）与单脚本最大嵌套工具调用次数上限（如默认 128 次），防止恶意脚本 `Promise.all` 并发风暴 DoS；
   - 按会话/公平队列保护 worker 准入，防止单一异常会话独占所有全局 worker 槽位。
2. **`EXT-02` [P0 Security] MCP 工具元数据封顶、自动 `deferred` 降级、图片预算与 Unicode 清洗**：
   - 对 MCP `tool.description`、`server.instructions` 与 `prompts` 强制执行字符长度封顶（如 2,048 chars + `… [truncated]`）及单工具 Schema 体积封顶。
   - 在 `mcp/index/tool_registration.rs` 中增加单服最大直接暴露工具数与总 `direct` MCP schema 估算 token 上限（如默认 10% 上下文预算或可配置上限）：超限时自动降级超出部分为 `deferred`（交由 `tool_search` 按需检索），彻底阻断 Tool Explosion。
   - 统一对 `tools/list`、`prompts/list`、`instructions` 及 `CallToolResult` 文本执行 Unicode 隐形字符/双向覆写控制字符（Bidi `U+202A..U+202E`/`U+2066..U+2069`、Zero-width/Tag block `U+E0000..U+E007F`）清洗（复用 `kiana-ai::utils::sanitize_unicode` 或共享纯函数），防御隐形 Prompt Injection。
   - 在 `limit_mcp_content` 中计入图片预算（按每图等价字节/token 成本或最大图片数量/总 Base64 字节上限截断并附截断提示），禁止无限图片绕过输出上限。
3. **`EXT-06` [P1 Performance] 确定性 MCP 工具注册排序与静态 System Prompt 保稳（防 KV-Cache 击穿）**：
   - 修复 `mcp/index/lifecycle.rs` / `tool_registration.rs` 并发连接竞态导致 MCP 工具按完成先后随机注册的问题：所有 MCP 工具注册与列表输出必须按规范化 `(server_name, tool_name)` 全序确定性排序！
   - 保持 `codemode` 工具自身 `description` 恒定不变（对齐 `kiana-durable/src/codemode/describe.rs`），并将动态 `instructions` 变化标记/稳定化，避免每轮 `BeforeAgentStart` 破坏 System Prompt 前缀 KV-Cache。
4. **`EXT-04` 轻量高 ROI 加固（`tool_search` 多语言兼容）**：
   - 若改动范围干净，顺手为 `tool_search` 分词补齐 Unicode / CJK 字符级或 bigram 切分支持，消除中文工具检索零命中。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. Codemode `// @options:` 声明 `timeoutMs: 999999999` 与 `maxOutputTokens: 999999999` 时被硬顶夹紧；嵌套并发工具超过 `Semaphore`/调用次数上限被正确限流/拒绝；
  2. MCP 超长 description/instructions 被截断、含 Bidi/Tag 隐形字符的 prompt injection 被清洗、超量 MCP 工具自动降级为 `deferred`、超额图片被计入预算拦截；
  3. 并发启动多个 MCP server 时，无论完成顺序如何，注册后的工具序列始终保持确定性字典序；`codemode` 工具描述保持恒定。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-builtin-extensions -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-builtin-extensions --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-builtin-extensions --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W17-S4_result.md`。
