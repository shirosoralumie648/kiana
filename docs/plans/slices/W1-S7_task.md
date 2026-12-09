# W1-S7 任务书：纯结构拆解 `crates/kiana-mcp/src/client.rs`（3,489 行 → 目录模块）

## 目标
对 `crates/kiana-mcp/src/client.rs`（3,489 行，工作树无本地修改）进行**纯结构移动重构**，将其拆分为职责清晰的目录模块 `crates/kiana-mcp/src/client/{mod,...}.rs`，目标每个新子模块生产代码 ≤ 600 行（若个别高度耦合的大函数/impl 略超，保持语义完整优先，绝不留 >900 行的新子模块），零逻辑改动、零公开 API 破坏、零新增 warning。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- DELETE（转目录模块后移除原单文件）`crates/kiana-mcp/src/client.rs`
- NEW `crates/kiana-mcp/src/client/mod.rs` 及各职责子模块 `.rs`
- NEW `docs/plans/slices/W1-S7_result.md`

## 硬约束（逐条严格遵守）
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`（使用普通文件系统操作或 `/tmp` 下临时 Python 切分脚本，完成后删除 `/tmp` 脚本）。
2. **严禁触碰 `crates/kiana-mcp/src/client*` 之外的任何文件**：`crates/kiana-mcp/src/lib.rs` 已有 `pub mod client;` 无需改动；`oauth/`、`transports/`、`auth_provider.rs`、`tests/`、`Cargo.toml` 均不得改动（其中多个文件有已有未提交修改，严禁触碰！）。
3. **纯结构移动，零语义改动**：
   - 不改任何业务逻辑、协议行为、名称、错误文案、注释文字、属性或语句顺序；
   - 允许的改动仅限：(a) 新增 `mod`/`use`/`pub use`/`pub(crate) use` 声明；(b) 每个新子模块顶部 2–4 行简体中文 `//!` 模块文档；(c) 因跨子模块访问所需的 `pub(super)`（不把私有项升级为 `pub`/`pub(crate)`，原有可见性保持原样）。
4. **100% 保持外部公开路径兼容**：`kiana_mcp::client::*`、`crate::client::*` 与 `tests/api_surface.rs`、`tests/client.rs` 中的所有公开类型、方法与函数签名完全不变！
5. **禁止运行 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`，手工对齐新增/改动行。
6. **统一增量编译环境**（严禁改用 `CARGO_INCREMENTAL=0`，严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 推荐拆解方向（先扫实际源码锚点后再定最终边界）
基于源码结构预览，可自然拆为约 6–8 个高内聚子模块：
- `mod.rs`：顶层 `//!` 文档、子模块声明、`pub use` 重导出、`McpClient` 结构体定义；
- `options.rs`：`ConnectionState`、`Roots`、`McpClientOptions`、`McpRequestOptions`、`RequestContext` 及其 builder/Debug impl；
- `subscriptions.rs`：`McpSubscription`、`SubscriptionKind`、`ListenerSet`、`NotificationGroup` 等订阅与监听器容器；
- `state.rs`：`TimerSlot`、`PendingEntry`、`IncomingEntry`、`HandlerEntry`、`ClientState`、`ClientInner`、`ListPage`/`StartedPage` 及状态辅助；
- `lifecycle.rs`：连接、初始化握手、断开、重连、超时/取消与清理逻辑；
- `requests.rs`：JSON-RPC 请求发送、分页拉取（tools/resources/prompts/templates）、progress/cancellation 路由；
- `incoming.rs`：入站服务端请求（roots/sampling/elicitation）与通知分发；
- `tests.rs`（若原文件有内联 `#[cfg(test)]` 块，抽出至独立 `tests.rs`）。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S7_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-mcp/src/client/*.rs
cargo check -p kiana-mcp --all-targets
cargo clippy -p kiana-mcp --no-deps -- -D warnings
cargo nextest run -p kiana-mcp --lib --test api_surface --test client --test prompts --test content --test wire --test-threads 4
rustfmt --edition 2024 --check crates/kiana-mcp/src/client/mod.rs 2>&1 | grep -c '^Diff in' || true
git status --short -- crates/kiana-mcp/src/
```
（注：如 `streamable_http` / `oauth` 含 localhost socket 测试在沙箱报 EPERM，主控会在本机复跑；上述核心测试组应在沙箱内全绿。）

完成后将中文结果报告（含子模块行数表、重导出清单、验证输出）写入 `docs/plans/slices/W1-S7_result.md`。
