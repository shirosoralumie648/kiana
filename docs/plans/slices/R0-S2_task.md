# Slice `R0-S2`: 实盘对账 24 项缺结果任务与 33 份 Phase IV 交付报告，更新切片证据台账

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `docs/plans/PROJECT-EXECUTION-LEDGER.md`
  - `docs/plans/slices/R0-S2_result.md`（新建）
- **绝对禁止修改**：任何 Rust 代码、`Cargo.toml`、`Cargo.lock`、`desktop/**`、`docs/plans/PROJECT-MASTER-PLAN.md` 或任何既有 `*_task.md` / `*_result.md`；禁止任何 `git` 写操作；**禁止凭空补造任何历史成功记录**。
- **权威依据**：
  - `docs/plans/PROJECT-MASTER-PLAN.md` §7、§8.1–8.2
  - `docs/plans/PROJECT-EXECUTION-LEDGER.md`
  - `docs/plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md`
  - `docs/plans/slices/W2*_task.md` 与 `docs/plans/slices/W2*_result.md`

## 2. 核心对账任务（只读核查源码与报告，精确回填台账）
1. **核查全部 27 项缺结果任务（按实际源码时间戳与文件内容分类）**：
   - 将 3 项已有大量任务后在途改动的切片（`W20-S15`、`W20-S16a`、`W23-S3`）在台账中明确标注为「在途代码收口中（已由 Batch 0 派发收口）」；
   - 将被 2026-12-04 新 UI/UX 规格（`KIANA_UIUX_IDE_TUI_SPEC.md`）正式取代的旧 UI 补丁切片（`W21-S4`、`W21-S11`，以及原计划表中的 `W22-S13`、`W24-S7`）明确标注「已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁」；
   - 核查其余 22 项（`W20-S16b`, `W20-S17a/b`, `W20-S18a/b/c`, `W21-S1/2/3/5/6/7/8/9/10/12a/12b/13a/13b`, `W23-S1`, `W23-S4a`, `W25-S2`）对应 crate 源码中是否已实际落地部分任务项，逐项给出客观状态（`未动工` / `部分已存在底层能力，待按新队列续接`）与精确归属队列（`v1.0` 还是 `v1.1`）。
2. **核查 33 份既有 Phase IV `W2*_result.md` 报告的遗留边界**：
   - 在 `R0-S2_result.md` 汇总每份报告中记载的未闭环项（如 `E0063`、`EPERM` 跳过测试、仅库级未接宿主、待宿主机实网复跑等），按 `v1.0 必解` vs `v1.1/v2.0 归属` 分组。
3. **在 `docs/plans/PROJECT-EXECUTION-LEDGER.md` 增补「§4.1 v1.0 新增执行身份登记（Batch 0–4：`R0`/`R1a`/`M0`/`AF`/`U0–U4`/`REL`）」**，与 `2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md` 全部 22 个切片身份一一对齐，并保持现有 227 个历史文件身份不删除、不改号。

## 3. 验收命令（全部必须退出 0）
```bash
python3 - <<'PY'
from pathlib import Path
import re
txt = Path("docs/plans/PROJECT-EXECUTION-LEDGER.md").read_text(encoding="utf-8")
for tok in ("U0-S1", "U1-S2", "M0-S1", "AF-S1", "REL-S1", "W20-S15", "W23-S3"):
    assert tok in txt, f"missing {tok} in PROJECT-EXECUTION-LEDGER.md"
# Check all relative markdown links in ledger resolve
base = Path("docs/plans")
for m in re.finditer(r"\[[^\]]+\]\(([^)#]+)(?:#[^)]+)?\)", txt):
    href = m.group(1)
    if href.startswith(("http://", "https://")) or "kiana-cloud" in href:
        continue
    assert (base / href).exists(), f"broken link: {href}"
print("OK: PROJECT-EXECUTION-LEDGER.md updated and link-clean.")
PY
```
将完整对账表与发现写入 `docs/plans/slices/R0-S2_result.md`。
