# Slice `W21-S8`: `kiana-builtin-extensions` PRD Stage 0 Quick-Win 清零（`PM-05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-builtin-extensions/**` 与结果报告 `docs/plans/slices/W21-S8_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-builtin-extensions.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-builtin-extensions` 行。

## 2. 核心整改清单（`PM-05/06/07` + 清零 `kiana-builtin-extensions` 全部 10 处 CPO 静态红线）
1. **`PM-05` [Quick-Win] 修复 `kiana mcp -l` 废弃警告矛盾与空态引导**：
   - 统一 `kiana mcp` 的 `-l`/`--local` 与 `remove` 提示不再自相矛盾；当尚未配置任何 MCP 服务器时提供清晰可复制的 `kiana mcp add` 引导文案。
   - **下游对齐注意**：`W20-S6` 已将 `kiana-mcp` 底层报错升级为原生三段式人话诊断，请顺带核对并更新 `crates/kiana-builtin-extensions/tests/mcp_command.rs#L124`（旧断言 `spawn ... ENOENT`）与 `tests/mcp_connections.rs#L580`（旧断言简写 `Invalid URL`）对齐新版清晰诊断！
2. **`PM-06` [Quick-Win] `codemode` 折叠视图保留 `Script error:` 与副作用未回滚警告 + 排队提示**：
   - 修复 `codemode` 报错折叠视图吞掉真正 `Script error:` 行与“已执行的副作用不会自动回滚”警告的缺陷，并在等待并发槽位排队时提供可读提示。
3. **`PM-07` [Quick-Win] `/llama` 识别 `HF_ENDPOINT` 镜像源 + 进度速度/ETA + 窄屏百分比**：
   - 支持 `HF_ENDPOINT` 自定义镜像源（便于国内/企业网络下载），进度条补充下载速度与 ETA，窄屏优先保留百分比不裁掉关键进度，并展示已有模型大小/量化元数据。
4. **清零 `crates/kiana-builtin-extensions/src/**` 全部 10 处 CPO 静态红线命中**：
   - 清除 `codemode/execute.rs`（4 处 `Cannot read properties of`）、`tool_search/tool.rs`（2 处 `Cannot read properties of`）、`mcp/cli.rs`（2 处裸 `println!`/`eprintln!`）、`mcp/index/lifecycle.rs`（1 处 `eprintln!`）、`mcp/index/manager.rs`（1 处 `eprintln!`）；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-builtin-extensions/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-builtin-extensions -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-builtin-extensions --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-builtin-extensions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
