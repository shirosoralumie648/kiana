# Slice `W22-S3`: `kiana-lsp` Stage 1 全量闭环（多语言/本地虚拟环境、编辑→诊断自愈、`rename`/`codeAction`/`WorkspaceEdit`、索引进度与热重载 · `GAP-01/02/03/04/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-lsp/**` 与结果报告 `docs/plans/slices/W22-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-lsp.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §6.5 & §15.4 `kiana-lsp` 行。

## 2. 核心整改清单（`GAP-01/02/03/04/08/09/10` 全清，实现 `kiana-lsp` 10/10 项全量闭环）
1. **`GAP-01` [Must-Have] 扩充主流语言预设与项目本地虚拟环境发现**：
   - 在现有 4 门语言（Rust/TS/Python/Go）基础上扩充常见主流语言预设（如 C/C++ `clangd`、Java `jdtls`、Ruby `solargraph`/`ruby-lsp`、C# `omnisharp`/`csharp-ls`、Zig `zls`、Lua `lua-language-server` 等，按存在性自动探测不强求已安装）；
   - 修复项目本地虚拟环境探测被过度拦截的问题：在严格校验目录安全边界（防 symlink 逃逸与世界可写路径）的前提下，支持自动发现项目根下的 `.venv/bin/pyright-langserver`、`venv/bin/...`、`node_modules/.bin/typescript-language-server` 等可信本地安装。
2. **`GAP-02` [Must-Have] 补齐「编辑 → 诊断稳定等待 → 结构化回喂」闭环原语**：
   - 提供结构化文件变更通知（`didChange`/`didSave`/`didCreate`/`didDelete`）与 `wait_for_diagnostics_stable(uri, quiet_window, timeout)`（或等价稳定等待 API），同时兼容推（`publishDiagnostics`）与拉（`textDocument/diagnostic`）双模，输出包含严重度、精确行列、规则码、消息与关联信息的稳定结构化诊断模型。
3. **`GAP-03` [Must-Have] 高频重构与修复能力（`rename` / `codeAction` / `typeDefinition` + 安全 `WorkspaceEdit` 引擎）**：
   - 实现 `prepareRename` + `rename`、`codeAction`、`typeDefinition` 协议调用；
   - 实现安全的 `WorkspaceEdit` 应用引擎（严格 UTF-16 偏移定位、工作区路径越界防逃逸校验、变更预览/原子回滚，支持 `changes` 与 `documentChanges` 中的 `TextDocumentEdit`），并配全面单测（含中文/Emoji UTF-16 多字节边界！）。
4. **`GAP-04` [Must-Have] 冷启动与索引预热期可见化与自动重试**：
   - 响应 `window/workDoneProgress/create` 与 `$/progress` 通知并在 `ServerStatus` 暴露真实启动/索引进度态；
   - 遇到 LSP `-32801`（`ContentModified`）或索引未就绪瞬态错误时自动退避重试；将冷启动初始化超时放宽至合理默认值（如 30s 且可配置，告别 10s 紧绷误杀）。
5. **`GAP-08/09/10` [Should/Nice-to-Have] 冷却恢复与单服务重启、多语言/符号定位与空闲资源礼仪**：
   - 崩溃耗尽后支持冷却窗口自动恢复及显式 `restart_server(id)` / `reload_workspace()`；
   - 支持单文件多服务器扇出查询与按符号名定位辅助接口；
   - 为已打开文档增加有界 LRU 淘汰（触发 `didClose`）及长时间空闲服务器按策略回收接口。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-lsp -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-lsp --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4
KIANA_LSP_E2E=1 CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4 --run-ignored only -E 'test(=rust_analyzer_go_to_definition)'
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
