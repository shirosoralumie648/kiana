# W3-S8 任务书（非 Rust）：补齐 `test_check_architecture.py` 独立测试模块单测 + 新增 7-Crate WASM 可移植性守卫脚本 `scripts/check_wasm_portability.py`

## 目标
本切片是纯 Python 3.10 守卫脚本与单元测试切片（**零 Rust 改动、零 Cargo 锁竞争**），完成两件事：
1. **补齐 `scripts/test_check_architecture.py` 回归测试**：
   - 针对 Gate 2 新增的 `src/**/tests.rs` 独立测试子模块规则（计为 `prod_lines=0`、不误报为超长生产文件），补充 2 条正反单元测试（`tests.rs` 豁免 vs 普通 `foo.rs` 内联 `#[cfg(test)]` 仍受 150 行限制）；
2. **新增 7-Crate WASM 可移植性静态守卫 `scripts/check_wasm_portability.py` 及单测 `scripts/test_check_wasm_portability.py`**：
   - 使用纯 Python 3.10 标准库（无 `tomllib`！可复用 `scripts/check_architecture.py` 的 Cargo/Rust 解析工具）审计 7 个云端/移动端可移植核心 crate（`kiana-json`、`kiana-telemetry`、`kiana-ai`、`kiana-agent-core`、`kiana-compaction`、`kiana-session-core`、`kiana-sdk`）的 WASM 迁移准备度：
     1. 检查每个核心 crate 的非目标 `[dependencies]`（排除 `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` 与 `[target.'cfg(unix/windows)'.dependencies]`）中是否引入了已知不可在 `wasm32-unknown-unknown` 编译的本地 OS 依赖（如 `rusqlite`、`libc`、`nix`、`notify`、`keyring`、`signal-hook`、`wasmtime`、`rquickjs`、`crossterm`、`ratatui` 等）；
     2. 检查纯无状态核心 crate（`kiana-json`、`kiana-telemetry`）必须保持 **0 条非门控原生 OS 依赖**（硬失败），对尚未完成 `wasm32` `cfg` 门控的其余 5 个 crate 输出结构化迁移阻断清单（支持 `--json` 与 `--strict-all` 模式，默认对 `kiana-json`/`kiana-telemetry` 硬门禁 + 其余 5 个输出精准待解耦清单供后续 Cloudflare Workers WASM 编译逐项清零！）；
   - 新建 `scripts/test_check_wasm_portability.py` 用 `tempfile.TemporaryDirectory` 覆盖正反用例（纯可移植通过、未门控 `libc`/`rusqlite` 阻断、`cfg(not(target_arch = "wasm32"))` 正确放行、JSON 报告输出）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `scripts/test_check_architecture.py`（仅追加测试方法，不破坏已有 24 项测试！）
- NEW `scripts/check_wasm_portability.py`
- NEW `scripts/test_check_wasm_portability.py`
- NEW `docs/plans/slices/W3-S8_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **绝不修改 `scripts/check_architecture.py`、`.config/arch-ratchet.json`、`.github/`、`crates/`**。
3. 仅使用 Python 3.10 标准库，给 `scripts/check_wasm_portability.py` 设置可执行权限 `chmod +x`。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S8_result.md`）
```bash
python3 -m unittest scripts/test_check_architecture.py -v
python3 -m unittest scripts/test_check_wasm_portability.py -v
python3 -m unittest discover -s scripts -p 'test_*.py' -v
python3 scripts/check_wasm_portability.py
python3 scripts/check_wasm_portability.py --json
git status --short -- scripts/
```

完成后将中文结果报告（含 7 个核心 crate 的 WASM 可移植性实测审计表与全部验证原始输出）写入 `docs/plans/slices/W3-S8_result.md`。
