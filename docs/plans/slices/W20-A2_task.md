# Slice `W20-A2`: 落地 CPO 8 条发版红线自动化静态守卫（`scripts/check_cpo_redlines.py` + CI 接入）

## 1. 严格边界与禁令
- **唯一可修改路径**：`scripts/check_cpo_redlines.py`、`scripts/test_check_cpo_redlines.py`、`.config/cpo-redline-baseline.json`（如采用棘轮基线）、`.github/workflows/gate-check.yml` 与结果报告 `docs/plans/slices/W20-A2_result.md`。
- **绝对禁止修改**：任何 Rust 源文件、`Cargo.toml`、`Cargo.lock` 或其他脚本；禁止任何 `git` 写操作。
- **参考资料**：阅读 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2（8 条 CPO 发版红线）与 §15.3 Pack 0.1，以及 `scripts/check_architecture.py`（参考其代码风格、棘轮模式与单测写法）。

## 2. 核心设计要求
1. **新建 `scripts/check_cpo_redlines.py`**（纯 Python 3 标准库，支持 `--check`、`--init-baseline`、`--json`、`--strict`）：
   - 扫描 `crates/*/src/**/*.rs`（自动忽略 `#[cfg(test)]` 测试段与纯注释行，仅审计生产用户可见代码路径）：
     1. **TS/Node/V8 移植残影（Zero Porting Leakage）**：检测用户可见字面量中的 `(node:`、`Cannot read properties of`、`[paste #1undefined]`、`schema is false`、`User-Agent: node`、`undici`、`CARGO_MANIFEST_DIR`、用户侧内部里程碑黑话（如 `WP21` 暴露在 UI 文案中）；
     2. **底层库裸 `eprintln!` 冲花 TUI/JSON 管道**：扫描非 CLI 入口库 crate（排除合法的 `main.rs`/`bin/`/`logging.rs`/`output_guard.rs` 及显式 `// cpo-allow: <reason>` 标注）中的生产 `eprintln!` / `println!`；
     3. **空白或原始 error key 外泄 / 明显反直觉占位**：检测 `"not connected"` 空壳命令占位文案。
   - **棘轮基线机制（`.config/cpo-redline-baseline.json`）**：
     - 鉴于 Wave 20–21 正在并发清零存量 36 项残影，默认模式采用**只减不增棘轮（Ratchet）**：**严禁引入任何新的违规项或使既有文件违规数上升**，且每当文件违规数降为 0 时记录进展；支持 `--strict` 模式要求全仓 0 违规（用于 Gate 21 终验！）。
     - 立即运行 `--init-baseline` 生成当前真实存量基线 `.config/cpo-redline-baseline.json`，确保当前仓 `--check` 立即通过且对任何新增残影 100% 红灯阻断！
2. **补全单元测试 `scripts/test_check_cpo_redlines.py`**（遵循 `unittest`，与 `python3 -m unittest discover -s scripts` 无缝集成）：
   - 覆盖各类残影检出、`#[cfg(test)]` 豁免、注释忽略、`// cpo-allow:` 豁免、棘轮拦截新增违规、以及 `--strict` 零容忍断言。
3. **接入 `.github/workflows/gate-check.yml`**：
   - 在现有架构门禁步骤旁加入 `python3 scripts/check_cpo_redlines.py --check`，确保不破坏现有 `test_wave_d1_scripts.py` 的 YAML 子集与工作流单测！

## 3. 验收命令（全部必须退出 0）
```bash
python3 scripts/check_cpo_redlines.py --check
python3 -m unittest discover -s scripts -v
python3 scripts/check_architecture.py
```
- 完成后将中文结果报告写入 `docs/plans/slices/W20-A2_result.md`。
