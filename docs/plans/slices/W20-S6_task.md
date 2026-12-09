# Slice `W20-S6`: `kiana-mcp` PRD Stage 0 残影清零与 OAuth/默认值打磨（`MCP-PM-04/05/06`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-mcp/**` 与结果报告 `docs/plans/slices/W20-S6_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-mcp.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-mcp` 行。

## 2. 核心整改清单（`MCP-PM-04/05/06` 全清）
1. **`MCP-PM-04` [Quick-Win] 清零 Node/V8 报错与 `User-Agent: node`**：
   - 将面向用户或下游的晦涩 Node/V8 味错误替换为三段式人话说明（Reason + Context + Next Action，不破坏既有协议错误码测试）；
   - 将默认 `User-Agent` 替换为真实原生标识 `kiana-mcp/<version>`（清零 `node`/`undici` 残影）。
2. **`MCP-PM-05` [Quick-Win] 加固并美化 OAuth 浏览器回调页与端口容错**：
   - OAuth 回调页响应补齐防缓存头（`Cache-Control: no-store`, `Pragma: no-cache`）与清晰 HTML 成功/失败视觉提示；
   - 错误回调返回正确 HTTP 4xx 状态码而非一律 `200 OK`；
   - 本地回调监听支持候选端口池回退与 IPv6/IPv4 双栈回环容错（避免单端口被占即失败）。
3. **`MCP-PM-06` [Quick-Win] 开箱默认值与定时器怪癖修复**：
   - `clientInfo` 默认填充有意义名称与版本号（不再默认空串）；
   - 连接前前置 URL 合法性校验并给出清晰报错；
   - 移除 JS 遗留 `setTimeout` 溢出归 `1ms` 的怪癖（改为显式有界 saturate 上限）；
   - 保持既有全部 460+ 测试 100% 兼容。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖 `User-Agent`、OAuth 回调头/4xx/端口回退、默认 `clientInfo`、前置 URL 校验与大超时不归 1ms。
- 必须执行并记录退出码（若沙箱拒绝回环 TCP，请标明受限用例并过滤复跑其余全部用例，主控将在宿主机实网全量复跑！）：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-mcp -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-mcp --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-mcp --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S6_result.md`。
