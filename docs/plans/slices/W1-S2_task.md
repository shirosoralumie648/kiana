# W1-S2 任务书：6 份顶层文档真源对齐（37 Crate + 实际二进制清单）与 `docs/plans` 空挂载桩清理

## 目标
本切片是纯文档与目录卫生切片（**不修改任何 Rust 源码、不运行 Cargo**），完成两件事：
1. 将 6 份顶层导航与架构文档中陈旧的 crate 数量（`28`/`30`/`32`/`35`）与二进制目标清单（`5 个` → 含 `kiana-host` 的准确清单）对齐到当前根 `Cargo.toml` 的真实状态（**37 个 workspace crate + 排除在外的 `desktop/` Tauri 2 工作区**）；
2. 清理 `docs/plans/` 下 4 个已确认 100% 为空的 bwrap 挂载桩目录：`docs/plans/.git`、`docs/plans/.aws`、`docs/plans/.agents`、`docs/plans/.codex`（清理前再次逐一确认确为空目录，若发现任何非空文件立即停止删除并如实汇报！）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `CLAUDE.md`
- EDIT `ARCHITECTURE.md`
- EDIT `docs/START_HERE.md`
- EDIT `docs/ARCHITECTURE_OVERVIEW.md`
- EDIT `docs/GLOSSARY.md`
- EDIT `docs/UNDERSTANDING_GUIDE.md`
- RMDIR（仅当确为空目录）`docs/plans/.git`、`docs/plans/.aws`、`docs/plans/.agents`、`docs/plans/.codex`
- NEW `docs/plans/slices/W1-S2_result.md`

## 硬约束
- **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
- **绝对保留已有本地改动**：`CLAUDE.md`、`docs/START_HERE.md` 等文件在当前工作树已有未提交改动，修改前务必先 `git diff -- CLAUDE.md docs/START_HERE.md ARCHITECTURE.md` 查看已有改动，仅做精准增量编辑，绝不回退或重写无关段落！
- **绝不触碰任何 Rust 文件、`Cargo.toml`、`scripts/`、`.github/`、`README.md`、`docs/plans/plan/`**。
- **保留历史快照真实性**：文中明确标有历史日期/阶段快照的表述（如 `2026-10-26 骨架期 30 个 crate`、`2026-11-07 校验记录`）保留历史原样，不要篡改历史记录；只修正作为“当前现状”陈述的过时数字与清单。

## 真实事实（务必先直接读根 `Cargo.toml` 与 `crates/*/Cargo.toml` 核实！）
请先用只读 Python 列出根 `Cargo.toml` 的全部 `workspace.members`（应为 37 个 crate）和所有 `[[bin]]` / `src/main.rs` 目标（核心可执行二进制：`kiana`、`kiana-rpc`、`kiana-host`、`kiana-env`、`kiana-ai`、`kiana-evals`，以及内部工具/测试辅助 `kiana-settings-schema`、`memory_test_helper`；另外 `desktop/` 为独立排除的 Tauri 2 + React 工作区），以源码实测为准逐文档更新：

1. **`CLAUDE.md`**：
   - 将第 8 行附近过时的 `5 个二进制目标` 更新为准确的 6 个核心二进制（补入 `kiana-host`——WP21 v3 控制面 stdio sidecar），并注明内部 schema/测试辅助二进制及隔离的 `desktop/`；核查全文是否还有陈旧 crate 数。
2. **`ARCHITECTURE.md`**：
   - 将多处过时的 `35 个 crate` 更新为 `37 个 crate`（并补注 `kiana-host`、`kiana-desktop-core` 与隔离的 `desktop/` Tauri 2 工作区）；同步检查目录/总览表是否遗漏新 crate。
3. **`docs/START_HERE.md`**：
   - 将第 14 行附近 `5 个可执行目标` 更新并在二进制表中补入 `kiana-host`（`crates/kiana-host/src/main.rs`）；
   - 在分层表补齐缺失的 crate（如 `kiana-lsp`、`kiana-headless-protocol`、`kiana-sdk`、`kiana-host`、`kiana-desktop-core` 等，务必逐一核对 37 个成员一个不少！）。
4. **`docs/ARCHITECTURE_OVERVIEW.md`**：
   - 将第 21 行附近当前现状的 `32 个 crate` 与分层总览更新为 `37 个 crate`（可注明更新至当前工作区状态，同时保留原历史校验注记不篡改）。
5. **`docs/GLOSSARY.md`**：
   - 将第 12 行附近过时的 `28 个 crate` 更新为 `37 个 crate`。
6. **`docs/UNDERSTANDING_GUIDE.md`**：
   - 将第 13 行附近过时的 `28 个 crate` 更新为 `37 个 crate`。
7. **清理 `docs/plans/` 空挂载桩目录**：
   - 先用 `find docs/plans/.git docs/plans/.aws docs/plans/.agents docs/plans/.codex` 确认每个目录下均没有任何子文件/子目录；
   - 使用 `rmdir`（禁止 `rm -rf`！）安全移除这 4 个空目录。
8. **顺手核对这 6 份文档内部的相对路径 Markdown 链接**：
   - 用只读 Python 检查这 6 份文档里的相对路径链接是否指向真实存在的文件，如有明显断链一并修复并在报告中列出。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S2_result.md`）
```bash
python3 -c '
import re, pathlib
cargo = pathlib.Path("Cargo.toml").read_text()
members = re.findall(r"\"crates/([^\"]+)\"", cargo)
print("Actual workspace crates:", len(members))
for f in ["CLAUDE.md", "ARCHITECTURE.md", "docs/START_HERE.md", "docs/ARCHITECTURE_OVERVIEW.md", "docs/GLOSSARY.md", "docs/UNDERSTANDING_GUIDE.md"]:
    txt = pathlib.Path(f).read_text()
    stale = re.findall(r".{0,25}(?:28|30|32|35|36)\s*个\s*crate.{0,25}|.{0,25}5\s*个(?:二进制|可执行)目标.{0,25}", txt)
    print(f, "stale_matches:", stale)
'
ls -la docs/plans/ | grep -E '\.(git|aws|agents|codex)$' || echo "CLEAN: no nested mount stubs"
git diff --stat -- CLAUDE.md ARCHITECTURE.md docs/START_HERE.md docs/ARCHITECTURE_OVERVIEW.md docs/GLOSSARY.md docs/UNDERSTANDING_GUIDE.md
```

完成后将中文结果报告写入 `docs/plans/slices/W1-S2_result.md`。
