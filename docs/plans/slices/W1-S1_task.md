# W1-S1 任务书：架构防复发守卫、体积棘轮与 CI 门禁升级

## 目标
落地三道自动防复发机制，让“禁用 `serde_json::to_string`、代码体积膨胀、重复实现、文档数字漂移、嵌套脏目录、单平台编译破坏”在本地和 CI 阶段自动拦截：
1. 新增仓库根 `clippy.toml`（编译期 `disallowed-methods` 与复杂度阈值配置）；
2. 新增 `scripts/check_architecture.py`、`.config/arch-ratchet.json` 棘轮基线和完整单元测试 `scripts/test_check_architecture.py`；
3. 升级 `.github/workflows/gate-check.yml`（接入 `check_architecture.py`、补全 `windows-latest` 编译与关键 crate 测试 job，并保留工作树中已有的所有本地改动）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- NEW `clippy.toml`
- NEW `scripts/check_architecture.py`
- NEW `scripts/test_check_architecture.py`
- NEW `.config/arch-ratchet.json`
- EDIT `.github/workflows/gate-check.yml`
- NEW `docs/plans/slices/W1-S1_result.md`

## 硬约束
- **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv` 或 `cargo clean`。
- **绝不改 Rust 代码或 `Cargo.toml`**（本波有 6 路 Rust worker 与你并行，你绝对不能碰 `crates/**`、`Cargo.toml`、`Cargo.lock`、`docs/**`）。
- `scripts/check_architecture.py` 必须仅使用 Python 3.10 标准库（本机 Python 为 3.10，**没有 `tomllib`**，请用纯正则/标准库解析 `Cargo.toml`！）。
- 运行单次 `cargo clippy` 验证 `clippy.toml` 语法时，必须使用统一增量环境：
  `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-json --no-deps -- -D warnings`
  （`kiana-json` 本波无任何修改，2 秒内完成且零冲突）。

## 详细技术要求

### 1. `clippy.toml`
在仓库根新建 `clippy.toml`，配置：
- `too-many-lines-threshold = 120`
- `cognitive-complexity-threshold = 25`
- `max-struct-bools = 4`
- `disallowed-methods`：禁止在非测试代码中直接调用 `serde_json::to_string` 和 `serde_json::to_string_pretty`（`reason` 明确指向 `kiana-json` / `CLAUDE.md` 硬约束 #3）。
- 务必用 `kiana-json` 实跑一次 `cargo clippy` 验证本机 Rust/Clippy 完美解析 `clippy.toml` 无语法错误或未知键告警！

### 2. `scripts/check_architecture.py` 与 `.config/arch-ratchet.json`
实现可独立执行（`#!/usr/bin/env python3`）的架构守卫脚本，支持子检查开关与默认全跑：
- **检查 1：文件与函数体积棘轮（`--check-ratchet`）**
  - 扫描 `crates/*/src/**/*.rs`，以首个顶层 `#[cfg(test)]` 将文件拆分为 `prod_lines`（生产行数）和 `inline_test_lines`（内联测试行数），并估算每个生产函数行数 `max_fn_lines`。
  - 平衡档硬红线（针对不在 `.config/arch-ratchet.json` 中的新文件）：
    - `MAX_NEW_PROD_LINES = 600`
    - `MAX_NEW_FN_LINES = 120`
    - `MAX_NEW_INLINE_TEST_LINES = 150`
  - 若文件首 5 行包含 `// @arch-exempt: data-table`，豁免 `prod_lines` 限制（仍须在报告中计数）。
  - 对登记在 `.config/arch-ratchet.json` 中的存量超大文件：允许 `prod_lines <= entry["max_prod_lines"]`、`max_fn_lines <= entry["max_fn_lines"]`、`inline_test_lines <= entry["max_inline_test_lines"]`；**超过即报错（只许缩、不许涨）**。
  - 提供 `--init-ratchet`（扫描当前全部超阈值文件写入 `.config/arch-ratchet.json`，按路径字母排序、稳定缩进 JSON）与 `--update-ratchet`（仅允许下调基线或移除已降到红线以下的文件，绝不自动上调！）。
  - 交付时运行 `--init-ratchet` 生成初始 `.config/arch-ratchet.json`（注意：本波结束后主控会在所有拆解合并后再次运行 `--init-ratchet` 锁定更低基线）。
- **检查 2：Workspace DAG 与依赖边界（`--check-dag`）**
  - 解析根 `Cargo.toml` 的 `workspace.members` 和所有成员 `crates/*/Cargo.toml`：
    1. 校验常规 `[dependencies]` 内部边构成严格 DAG（无环）；
    2. 校验除二进制目标或显式白名单外，库 crate 的非 dev `[dependencies]` 中禁止新引入 `anyhow`（先实测当前哪些 crate 已含 `anyhow` 并在常量中记录精确的存量白名单，确保“存量冻结、禁止新增”！）；
    3. 校验 `kiana-sdk` 和 `kiana-headless-protocol` 的传递依赖闭包不包含 `kiana-coding-agent`、`kiana-session`、`kiana-ai`、`kiana-tools`；
    4. 校验除 `crates/kiana-json/src/js_num.rs` 外禁止再出现 `fn format_js_number` 定义。
- **检查 3：禁用 `serde_json::to_string` 静态守卫（`--check-serde`）**
  - 扫描所有 `crates/*/src/**/*.rs` 生产代码区（首个 `#[cfg(test)]` 之前，忽略注释行和字符串字面量说明），若出现 `serde_json::to_string(` 或 `serde_json::to_string_pretty(` 则报错（除非同行有 `// @arch-exempt: serde-display`）。
- **检查 4：顶层文档元数据单一真源校验（`--check-docs`）**
  - 动态统计根 `Cargo.toml` 实际 `workspace.members` 数量（当前 37），检查 `CLAUDE.md`、`README.md`、`ARCHITECTURE.md`、`docs/START_HERE.md`、`docs/ARCHITECTURE_OVERVIEW.md`、`docs/GLOSSARY.md`、`docs/UNDERSTANDING_GUIDE.md` 中不得出现与实际数量矛盾的陈旧数字（例如 `28 个 crate`、`30 个 crate`、`32 个 crate`、`35 个 crate`、`36 个 crate` 或 `5 个可执行目标` / `5 个二进制目标`——豁免明确标有历史日期/骨架期快照的行，如 `骨架期` / `2026-10-` / `2026-11-` / `统计时点` / `历史`）。
- **检查 5：脏目录与空 TODO 骨架守卫（`--check-hygiene`）**
  - 检测 `docs/` 下是否存在嵌套 `.git`/`.aws`/`.codex`/`.agents` 目录；
  - 检测 `crates/*/src/**/*.rs` 中是否有 `<= 40` 行且包含 `TODO: 按 TS 源`（或纯 `//!` 空骨架无任何 item）的空文件。
- 输出支持 `--json`、`--root <path>`（便于单元测试传入临时目录！）与人类可读汇总，任何失败项退出码 `1`，全通过退出码 `0`。
- 注意：由于本波 `W1-S2`/`W1-S4`/`W1-S5` 以及 Wave 2 正在并行/接续清理存量问题，你在本切片单独跑真实仓库的 `--check-serde` / `--check-dag` 时，可能检出尚未清理的存量项——这是完全正常的！务必确保 `--check-ratchet` 与全部单元测试 100% 通过，并在报告中附上真实仓库的 `--json` 实跑输出。

### 3. `scripts/test_check_architecture.py`
使用 Python `unittest` + `tempfile.TemporaryDirectory` 完整覆盖 7 组正反场景：
1. 新文件超 600 prod LOC / 新函数超 120L / 内联测试超 150L → 报错；
2. 合法新文件 + `@arch-exempt: data-table` → 通过；
3. 棘轮基线：老文件行数减少 → 通过且 `--update-ratchet` 自动收紧；老文件行数增加 1 行 → 报错；
4. DAG 成环检测、库代码新增 `anyhow` 检测、`kiana-sdk` 依赖泄露检测、重复 `fn format_js_number` 检测；
5. 非测试区 `serde_json::to_string` 报错，测试区 `#[cfg(test)]` 放行；
6. 文档陈旧 crate 数检测（报错）与历史日期快照行豁免（通过）；
7. 嵌套 `.git` 目录与空 TODO 骨架检测。

### 4. `.github/workflows/gate-check.yml`
先读取现有文件及 `git diff .github/workflows/gate-check.yml`（完整保留所有已有本地改动！），增量修改：
1. 在 `gate-contract` job 中增加一步运行 `python3 scripts/check_architecture.py --check-ratchet --check-dag --check-docs`（并在注释注明 Wave 2 清理完剩余 `serde_json::to_string` 与 `format_js_number` 后立即加上 `--check-serde --check-hygiene`）；
2. 新增 `check-windows` job（`runs-on: windows-latest`，`cargo check --locked --workspace --bins` + `cargo nextest run -p kiana-tools -p kiana-memory -p kiana-sandbox --profile ci`）；
3. 保留现有 `verify` job 结构不破坏既有门禁流程。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S1_result.md`）
```bash
python3 -m unittest scripts/test_check_architecture.py -v
python3 -m unittest discover -s scripts -p 'test_*.py' -v
python3 scripts/check_architecture.py --check-ratchet
python3 scripts/check_architecture.py --json || true
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-json --no-deps -- -D warnings
git diff --stat -- clippy.toml scripts/ .config/ .github/workflows/gate-check.yml
```

完成后将中文结果报告（含改动清单、校验输出、风险说明）写入 `docs/plans/slices/W1-S1_result.md`。
