# Slice `W21-S5`: `kiana-export` PRD Stage 0 Quick-Win 清零（`EXP-04/05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-export/**` 与结果报告 `docs/plans/slices/W21-S5_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-export.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-export` 行。

## 2. 核心整改清单（`EXP-04/05/06/07` + 清零 `kiana-export` CPO 红线）
1. **`EXP-04` [Quick-Win] 网页标题与默认文件名优先采用用户 `/name` 会话名**：
   - 当会话存在自定义名称时，导出 HTML `<title>` 与默认文件名优先使用经过文件系统安全清洗的会话名（兼顾中文与跨平台非法字符过滤），无名称时再回落短 ID/日期。
2. **`EXP-05` [Quick-Win] 修复查看器高频微交互**：
   - 为导出 HTML 查看器的代码块增加一键 Copy 按钮、思考块支持单独展开/折叠（默认不强占整屏）、修复 `Esc` 关闭弹层错乱与图片预览弹窗真实生效。
3. **`EXP-06` [Quick-Win] 去 Node 报错、自动建父目录并允许内存会话导出 HTML**：
   - 清除 `tool_prerender.rs` 中的 `Cannot read properties of` 等全部 CPO 静态红线命中（目标 `crates/kiana-export/` 为 **0**）；
   - 导出路径父目录不存在时自动递归创建；支持纯内存会话导出 HTML 而不无端拒绝。
4. **`EXP-07` [Quick-Win] 完整绝对可点击路径、防静默覆写与搜索空态反馈**：
   - 返回规范路径信息、避免默认静默覆盖已有同名导出文件（如支持防碰撞后缀或显式 `overwrite`），查看器搜索无结果时给出清晰空态提示。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-export -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-export --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-export --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
