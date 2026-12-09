# Slice `W20-S18c`: `kiana-hooks` PRD Stage 0 S 级止血与 Quick-Win 清零（`PM-01/05/06/08`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-hooks/**`、`docs/hooks*`（仅当 `kiana-hooks` 内部或配套 Hook 文档存在矛盾时，先检查文档实际路径）与结果报告 `docs/plans/slices/W20-S18c_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 源码；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-hooks.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.3 Pack 0.3 & §15.4 `kiana-hooks` 行。

## 2. 核心整改清单（`PM-01` S 级 Must-Have + `PM-05/06/08`）
1. **`PM-01` [Must-Have / S 级止血] `matcher` 归一化大小写与工具别名（终结官方首例与 Claude Code 配置静默失效！）**：
   - 对 Hook `matcher` 与工具名匹配执行大小写不敏感归一化并映射常见跨生态工具别名（例如 `Bash` ↔ `bash`、`Edit` ↔ `edit`、`Write` ↔ `write`、`Read` ↔ `read`、`Grep` ↔ `grep`、`Glob` ↔ `glob`、`WebFetch` ↔ `web_fetch`、`MultiEdit` ↔ `multi_edit`、`NotebookEdit` ↔ `notebook_edit`、`Task` ↔ `task` 等，兼容正则/通配与精确 matcher）；
   - 补齐覆盖官方首例、Claude Code 风格大写 matcher、别名组合及正则 matcher 的完整单元测试！
2. **`PM-05` [Quick-Win] HTTP Hook 显式校验 `if` / `once` / `statusMessage` / `async` 字段，杜绝静默忽略全量外发陷阱**：
   - 修复 HTTP Hook 静默丢弃 `if`、`once`、`statusMessage`、`async` 字段的危险行为：完整支持 `if`/`once`/`statusMessage`/`async`（若某字段在 HTTP Hook 明确不支持则必须在配置校验期显式报错/拒载而非静默忽略，特别严禁忽略 `if` 条件把本应过滤的事件全量外发！）。
3. **`PM-06` [Quick-Win] 配置诊断与报错文案升级（拼写纠错 + 三段式人话 + 可复制建议）**：
   - 替换内部研发术语，对未知事件名/Hook 类型/字段名提供 `Did you mean?` 拼写纠错建议与清晰下一步操作指引。
4. **`PM-08` [Quick-Win] 消除 Hook 文档与 CLI 引导链接矛盾**：
   - 排查并统一 `crates/kiana-hooks/**` 中指向过期 v1 指南的链接与冲突示例，确保与当前 v2/v3 实际行为和归一化规则完全一致。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-hooks -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-hooks --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-hooks --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
