# Kiana 完整切片证据台账

> 历史文件实盘日期为 2026-12-03。2026-12-04 补入 Phase IV 源码与报告对账，以及 v1.0 新执行身份；2026-12-06 增量登记 `AF-S4`。产品验收状态以对应门禁回执为准。见[统一总计划](PROJECT-MASTER-PLAN.md)和 [R0-S2 对账结果](slices/R0-S2_result.md)。

## 1. 统计与判读规则

- 扫描 `slices/` 中 `WP数字-身份` 和 `W数字-身份` 的 `_task.md`、`_result.md`、`_base.txt` / `_base.md`；头尾模板和日志不重复计为切片。
- **任务存在 ≠ 未实现；结果存在 ≠ 审核通过；基线存在 ≠ 开工或完成。** 历史收口仅继承原总账陈述，当前版本仍需回归。
- §2 保留全部 227 个历史文件身份（56 个 WP、171 个 W），其中 24 个只有 base，2 个有 result 但无同名 task。§4.1 另行登记 23 个 v1.0 执行身份（原 22 项 + 2026-12-06 新增 `AF-S4`）。完成率以验收证据为准。
- 文件统计不覆盖所有Git实现。没有独立任务/报告的旧WP、D、v2成果，仍须从[总计划历史映射](PROJECT-MASTER-PLAN.md#原24个工作包的归档与续接)和Git追溯，不能被本表判成未做。

| 范围 | task | result | base |
|---|---:|---:|---:|
| 早期 WP 文件 | 31 | 32 | 55 |
| Phase I / W1–W8 | 51 | 52 | 0 |
| Phase II / W9–W13 | 21 | 21 | 0 |
| Phase III / W14–W19 | 38 | 38 | 0 |
| Phase IV / W20–W27（原始实盘） | 60 | 33 | 0 |

2026-12-04 对账期间新增 3 份 Batch 0 在途报告。复核时 Phase IV 为 60 份任务、36 份报告、24 份任务仍缺同名结果，见 §4。

差异说明：W3-S6（动态补位）和WP03-S4a-fix有结果、无同名任务；旧Phase I“46”、Phase II“19”与文件数口径不同，详见[总计划§7](PROJECT-MASTER-PLAN.md#当前执行证据与未收口范围)。

## 2. 全部文件身份

### 早期 WP 文件

| 身份 | 任务 | 结果 | 基线 | 文件层级状态 |
|---|---|---|---|---|
| `WP01-S1` | — | — | [base](slices/WP01-S1_base.txt) | 仅基线；实现待核对 |
| `WP01-S2` | — | — | [base](slices/WP01-S2_base.txt) | 仅基线；实现待核对 |
| `WP01-S3` | — | — | [base](slices/WP01-S3_base.txt) | 仅基线；实现待核对 |
| `WP01-S4` | — | — | [base](slices/WP01-S4_base.txt) | 仅基线；实现待核对 |
| `WP01-S5` | — | — | [base](slices/WP01-S5_base.txt) | 仅基线；实现待核对 |
| `WP01-S6` | — | — | [base](slices/WP01-S6_base.txt) | 仅基线；实现待核对 |
| `WP01-S7` | — | — | [base](slices/WP01-S7_base.txt) | 仅基线；实现待核对 |
| `WP01-S8` | — | — | [base](slices/WP01-S8_base.txt) | 仅基线；实现待核对 |
| `WP02-S1` | — | — | [base](slices/WP02-S1_base.txt) | 仅基线；实现待核对 |
| `WP02-S2` | — | — | [base](slices/WP02-S2_base.txt) | 仅基线；实现待核对 |
| `WP02-S2fix` | — | — | [base](slices/WP02-S2fix_base.txt) | 仅基线；实现待核对 |
| `WP02-S3` | — | — | [base](slices/WP02-S3_base.txt) | 仅基线；实现待核对 |
| `WP02-S4` | — | — | [base](slices/WP02-S4_base.txt) | 仅基线；实现待核对 |
| `WP02-S5` | — | — | [base](slices/WP02-S5_base.txt) | 仅基线；实现待核对 |
| `WP02-S6` | — | — | [base](slices/WP02-S6_base.txt) | 仅基线；实现待核对 |
| `WP03-S1` | — | — | [base](slices/WP03-S1_base.txt) | 仅基线；实现待核对 |
| `WP03-S2` | — | — | [base](slices/WP03-S2_base.txt) | 仅基线；实现待核对 |
| `WP03-S3` | — | — | [base](slices/WP03-S3_base.txt) | 仅基线；实现待核对 |
| `WP03-S4a` | — | — | [base](slices/WP03-S4a_base.txt) | 仅基线；实现待核对 |
| `WP03-S4a-fix` | — | [result](slices/WP03-S4a-fix_result.md) | [base](slices/WP03-S4a-fix_base.txt) | 有报告、缺同名任务；待映射 |
| `WP03-S4b` | [task](slices/WP03-S4b_task.md) | [result](slices/WP03-S4b_result.md) | [base](slices/WP03-S4b_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S5` | [task](slices/WP03-S5_task.md) | [result](slices/WP03-S5_result.md) | [base](slices/WP03-S5_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S6` | [task](slices/WP03-S6_task.md) | [result](slices/WP03-S6_result.md) | — | 有历史报告；不重判当前验收 |
| `WP03-S7a` | [task](slices/WP03-S7a_task.md) | [result](slices/WP03-S7a_result.md) | [base](slices/WP03-S7a_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S7b` | [task](slices/WP03-S7b_task.md) | [result](slices/WP03-S7b_result.md) | [base](slices/WP03-S7b_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S7c` | [task](slices/WP03-S7c_task.md) | [result](slices/WP03-S7c_result.md) | [base](slices/WP03-S7c_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S8a` | [task](slices/WP03-S8a_task.md) | [result](slices/WP03-S8a_result.md) | [base](slices/WP03-S8a_base.txt) | 有历史报告；不重判当前验收 |
| `WP03-S8b` | [task](slices/WP03-S8b_task.md) | [result](slices/WP03-S8b_result.md) | [base](slices/WP03-S8b_base.txt) | 有历史报告；不重判当前验收 |
| `WP04-S1` | — | — | [base](slices/WP04-S1_base.txt) | 仅基线；实现待核对 |
| `WP04-S2` | — | — | [base](slices/WP04-S2_base.txt) | 仅基线；实现待核对 |
| `WP04-S3` | — | — | [base](slices/WP04-S3_base.txt) | 仅基线；实现待核对 |
| `WP04-S4` | [task](slices/WP04-S4_task.md) | [result](slices/WP04-S4_result.md) | [base](slices/WP04-S4_base.txt) | 有历史报告；不重判当前验收 |
| `WP04-S4b` | [task](slices/WP04-S4b_task.md) | [result](slices/WP04-S4b_result.md) | [base](slices/WP04-S4b_base.txt) | 有历史报告；不重判当前验收 |
| `WP04-S5` | [task](slices/WP04-S5_task.md) | [result](slices/WP04-S5_result.md) | [base](slices/WP04-S5_base.txt) | 有历史报告；不重判当前验收 |
| `WP04-S6` | [task](slices/WP04-S6_task.md) | [result](slices/WP04-S6_result.md) | [base](slices/WP04-S6_base.txt) | 有历史报告；不重判当前验收 |
| `WP04-S7` | [task](slices/WP04-S7_task.md) | [result](slices/WP04-S7_result.md) | [base](slices/WP04-S7_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S1` | — | — | [base](slices/WP05-S1_base.txt) | 仅基线；实现待核对 |
| `WP05-S2` | [task](slices/WP05-S2_task.md) | [result](slices/WP05-S2_result.md) | [base](slices/WP05-S2_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S3` | [task](slices/WP05-S3_task.md) | [result](slices/WP05-S3_result.md) | [base](slices/WP05-S3_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S4a` | [task](slices/WP05-S4a_task.md) | [result](slices/WP05-S4a_result.md) | [base](slices/WP05-S4a_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S4b` | [task](slices/WP05-S4b_task.md) | [result](slices/WP05-S4b_result.md) | [base](slices/WP05-S4b_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S5` | [task](slices/WP05-S5_task.md) | [result](slices/WP05-S5_result.md) | [base](slices/WP05-S5_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S6` | [task](slices/WP05-S6_task.md) | [result](slices/WP05-S6_result.md) | [base](slices/WP05-S6_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S7` | [task](slices/WP05-S7_task.md) | [result](slices/WP05-S7_result.md) | [base](slices/WP05-S7_base.txt) | 有历史报告；不重判当前验收 |
| `WP05-S8` | [task](slices/WP05-S8_task.md) | [result](slices/WP05-S8_result.md) | [base](slices/WP05-S8_base.txt) | 有历史报告；不重判当前验收 |
| `WP06-S1` | [task](slices/WP06-S1_task.md) | [result](slices/WP06-S1_result.md) | [base](slices/WP06-S1_base.txt) | 有历史报告；不重判当前验收 |
| `WP06-S2` | [task](slices/WP06-S2_task.md) | [result](slices/WP06-S2_result.md) | [base](slices/WP06-S2_base.txt) | 有历史报告；不重判当前验收 |
| `WP06-S3` | [task](slices/WP06-S3_task.md) | [result](slices/WP06-S3_result.md) | [base](slices/WP06-S3_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S1` | — | — | [base](slices/WP07-S1_base.txt) | 仅基线；实现待核对 |
| `WP07-S2` | [task](slices/WP07-S2_task.md) | [result](slices/WP07-S2_result.md) | [base](slices/WP07-S2_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S3` | [task](slices/WP07-S3_task.md) | [result](slices/WP07-S3_result.md) | [base](slices/WP07-S3_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S4` | [task](slices/WP07-S4_task.md) | [result](slices/WP07-S4_result.md) | [base](slices/WP07-S4_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S5` | [task](slices/WP07-S5_task.md) | [result](slices/WP07-S5_result.md) | [base](slices/WP07-S5_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S6` | [task](slices/WP07-S6_task.md) | [result](slices/WP07-S6_result.md) | [base](slices/WP07-S6_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S7` | [task](slices/WP07-S7_task.md) | [result](slices/WP07-S7_result.md) | [base](slices/WP07-S7_base.txt) | 有历史报告；不重判当前验收 |
| `WP07-S8` | [task](slices/WP07-S8_task.md) | [result](slices/WP07-S8_result.md) | [base](slices/WP07-S8_base.txt) | 有历史报告；不重判当前验收 |

### Phase I / W1–W8

| 身份 | 任务 | 结果 | 基线 | 文件层级状态 |
|---|---|---|---|---|
| `W1-S1` | [task](slices/W1-S1_task.md) | [result](slices/W1-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S2` | [task](slices/W1-S2_task.md) | [result](slices/W1-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S3` | [task](slices/W1-S3_task.md) | [result](slices/W1-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S4` | [task](slices/W1-S4_task.md) | [result](slices/W1-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S5` | [task](slices/W1-S5_task.md) | [result](slices/W1-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S6` | [task](slices/W1-S6_task.md) | [result](slices/W1-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S7` | [task](slices/W1-S7_task.md) | [result](slices/W1-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W1-S8` | [task](slices/W1-S8_task.md) | [result](slices/W1-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S1` | [task](slices/W2-S1_task.md) | [result](slices/W2-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S2` | [task](slices/W2-S2_task.md) | [result](slices/W2-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S3` | [task](slices/W2-S3_task.md) | [result](slices/W2-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S4` | [task](slices/W2-S4_task.md) | [result](slices/W2-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S5` | [task](slices/W2-S5_task.md) | [result](slices/W2-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S6` | [task](slices/W2-S6_task.md) | [result](slices/W2-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S7` | [task](slices/W2-S7_task.md) | [result](slices/W2-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W2-S8` | [task](slices/W2-S8_task.md) | [result](slices/W2-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S1` | [task](slices/W3-S1_task.md) | [result](slices/W3-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S2` | [task](slices/W3-S2_task.md) | [result](slices/W3-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S3` | [task](slices/W3-S3_task.md) | [result](slices/W3-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S4` | [task](slices/W3-S4_task.md) | [result](slices/W3-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S5` | [task](slices/W3-S5_task.md) | [result](slices/W3-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S6` | — | [result](slices/W3-S6_result.md) | — | 有报告、缺同名任务；待映射 |
| `W3-S7` | [task](slices/W3-S7_task.md) | [result](slices/W3-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W3-S8` | [task](slices/W3-S8_task.md) | [result](slices/W3-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W4-S1` | [task](slices/W4-S1_task.md) | [result](slices/W4-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W4-S2` | [task](slices/W4-S2_task.md) | [result](slices/W4-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W4-S3` | [task](slices/W4-S3_task.md) | [result](slices/W4-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W4-S4` | [task](slices/W4-S4_task.md) | [result](slices/W4-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W4-S5` | [task](slices/W4-S5_task.md) | [result](slices/W4-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W5-S1` | [task](slices/W5-S1_task.md) | [result](slices/W5-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W5-S2` | [task](slices/W5-S2_task.md) | [result](slices/W5-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W6-S1` | [task](slices/W6-S1_task.md) | [result](slices/W6-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W6-S2` | [task](slices/W6-S2_task.md) | [result](slices/W6-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W6-S3` | [task](slices/W6-S3_task.md) | [result](slices/W6-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P1` | [task](slices/W7-P1_task.md) | [result](slices/W7-P1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P2` | [task](slices/W7-P2_task.md) | [result](slices/W7-P2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P3` | [task](slices/W7-P3_task.md) | [result](slices/W7-P3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P4` | [task](slices/W7-P4_task.md) | [result](slices/W7-P4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P5` | [task](slices/W7-P5_task.md) | [result](slices/W7-P5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P6` | [task](slices/W7-P6_task.md) | [result](slices/W7-P6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P7` | [task](slices/W7-P7_task.md) | [result](slices/W7-P7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P8` | [task](slices/W7-P8_task.md) | [result](slices/W7-P8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P9` | [task](slices/W7-P9_task.md) | [result](slices/W7-P9_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P10` | [task](slices/W7-P10_task.md) | [result](slices/W7-P10_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-P11` | [task](slices/W7-P11_task.md) | [result](slices/W7-P11_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-S1` | [task](slices/W7-S1_task.md) | [result](slices/W7-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-S2` | [task](slices/W7-S2_task.md) | [result](slices/W7-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-S3` | [task](slices/W7-S3_task.md) | [result](slices/W7-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-S4` | [task](slices/W7-S4_task.md) | [result](slices/W7-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W7-S5` | [task](slices/W7-S5_task.md) | [result](slices/W7-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W8-S1` | [task](slices/W8-S1_task.md) | [result](slices/W8-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W8-S2` | [task](slices/W8-S2_task.md) | [result](slices/W8-S2_result.md) | — | 历史总账报告收口；待当前回归 |

### Phase II / W9–W13

| 身份 | 任务 | 结果 | 基线 | 文件层级状态 |
|---|---|---|---|---|
| `W9-S1` | [task](slices/W9-S1_task.md) | [result](slices/W9-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S2` | [task](slices/W9-S2_task.md) | [result](slices/W9-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S3` | [task](slices/W9-S3_task.md) | [result](slices/W9-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S4` | [task](slices/W9-S4_task.md) | [result](slices/W9-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S5` | [task](slices/W9-S5_task.md) | [result](slices/W9-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S6` | [task](slices/W9-S6_task.md) | [result](slices/W9-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S7` | [task](slices/W9-S7_task.md) | [result](slices/W9-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W9-S8` | [task](slices/W9-S8_task.md) | [result](slices/W9-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W10-S1` | [task](slices/W10-S1_task.md) | [result](slices/W10-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W10-S2` | [task](slices/W10-S2_task.md) | [result](slices/W10-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W10-S3` | [task](slices/W10-S3_task.md) | [result](slices/W10-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W10-S4` | [task](slices/W10-S4_task.md) | [result](slices/W10-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W10-S5` | [task](slices/W10-S5_task.md) | [result](slices/W10-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W11-P1` | [task](slices/W11-P1_task.md) | [result](slices/W11-P1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W11-S1` | [task](slices/W11-S1_task.md) | [result](slices/W11-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W11-S2` | [task](slices/W11-S2_task.md) | [result](slices/W11-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W11-S3` | [task](slices/W11-S3_task.md) | [result](slices/W11-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W12-S1` | [task](slices/W12-S1_task.md) | [result](slices/W12-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W12-S2` | [task](slices/W12-S2_task.md) | [result](slices/W12-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W13-S1` | [task](slices/W13-S1_task.md) | [result](slices/W13-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W13-S2` | [task](slices/W13-S2_task.md) | [result](slices/W13-S2_result.md) | — | 历史总账报告收口；待当前回归 |

### Phase III / W14–W19

| 身份 | 任务 | 结果 | 基线 | 文件层级状态 |
|---|---|---|---|---|
| `W14-S1` | [task](slices/W14-S1_task.md) | [result](slices/W14-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S2` | [task](slices/W14-S2_task.md) | [result](slices/W14-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S3` | [task](slices/W14-S3_task.md) | [result](slices/W14-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S4` | [task](slices/W14-S4_task.md) | [result](slices/W14-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S5` | [task](slices/W14-S5_task.md) | [result](slices/W14-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S6` | [task](slices/W14-S6_task.md) | [result](slices/W14-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S7` | [task](slices/W14-S7_task.md) | [result](slices/W14-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S8` | [task](slices/W14-S8_task.md) | [result](slices/W14-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S9` | [task](slices/W14-S9_task.md) | [result](slices/W14-S9_result.md) | — | 历史总账报告收口；待当前回归 |
| `W14-S10` | [task](slices/W14-S10_task.md) | [result](slices/W14-S10_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S1` | [task](slices/W15-S1_task.md) | [result](slices/W15-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S2` | [task](slices/W15-S2_task.md) | [result](slices/W15-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S3` | [task](slices/W15-S3_task.md) | [result](slices/W15-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S4` | [task](slices/W15-S4_task.md) | [result](slices/W15-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S5` | [task](slices/W15-S5_task.md) | [result](slices/W15-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S6` | [task](slices/W15-S6_task.md) | [result](slices/W15-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W15-S7` | [task](slices/W15-S7_task.md) | [result](slices/W15-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S1` | [task](slices/W16-S1_task.md) | [result](slices/W16-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S2` | [task](slices/W16-S2_task.md) | [result](slices/W16-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S3` | [task](slices/W16-S3_task.md) | [result](slices/W16-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S4` | [task](slices/W16-S4_task.md) | [result](slices/W16-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S5` | [task](slices/W16-S5_task.md) | [result](slices/W16-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S6` | [task](slices/W16-S6_task.md) | [result](slices/W16-S6_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S7` | [task](slices/W16-S7_task.md) | [result](slices/W16-S7_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S8` | [task](slices/W16-S8_task.md) | [result](slices/W16-S8_result.md) | — | 历史总账报告收口；待当前回归 |
| `W16-S9` | [task](slices/W16-S9_task.md) | [result](slices/W16-S9_result.md) | — | 历史总账报告收口；待当前回归 |
| `W17-S1` | [task](slices/W17-S1_task.md) | [result](slices/W17-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W17-S2` | [task](slices/W17-S2_task.md) | [result](slices/W17-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W17-S3` | [task](slices/W17-S3_task.md) | [result](slices/W17-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W17-S4` | [task](slices/W17-S4_task.md) | [result](slices/W17-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W17-S5` | [task](slices/W17-S5_task.md) | [result](slices/W17-S5_result.md) | — | 历史总账报告收口；待当前回归 |
| `W18-S1` | [task](slices/W18-S1_task.md) | [result](slices/W18-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W18-S2` | [task](slices/W18-S2_task.md) | [result](slices/W18-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W18-S3` | [task](slices/W18-S3_task.md) | [result](slices/W18-S3_result.md) | — | 历史总账报告收口；待当前回归 |
| `W18-S4` | [task](slices/W18-S4_task.md) | [result](slices/W18-S4_result.md) | — | 历史总账报告收口；待当前回归 |
| `W19-S1` | [task](slices/W19-S1_task.md) | [result](slices/W19-S1_result.md) | — | 历史总账报告收口；待当前回归 |
| `W19-S2` | [task](slices/W19-S2_task.md) | [result](slices/W19-S2_result.md) | — | 历史总账报告收口；待当前回归 |
| `W19-S3` | [task](slices/W19-S3_task.md) | [result](slices/W19-S3_result.md) | — | 历史总账报告收口；待当前回归 |

### Phase IV / W20–W27

| 身份 | 任务 | 结果 | 基线 | 文件层级状态 |
|---|---|---|---|---|
| `W20-A1` | [task](slices/W20-A1_task.md) | [result](slices/W20-A1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-A2` | [task](slices/W20-A2_task.md) | [result](slices/W20-A2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C1` | [task](slices/W20-C1_task.md) | [result](slices/W20-C1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C2` | [task](slices/W20-C2_task.md) | [result](slices/W20-C2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C3` | [task](slices/W20-C3_task.md) | [result](slices/W20-C3_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C4` | [task](slices/W20-C4_task.md) | [result](slices/W20-C4_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C5` | [task](slices/W20-C5_task.md) | [result](slices/W20-C5_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-C6` | [task](slices/W20-C6_task.md) | [result](slices/W20-C6_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S1` | [task](slices/W20-S1_task.md) | [result](slices/W20-S1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S2` | [task](slices/W20-S2_task.md) | [result](slices/W20-S2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S3` | [task](slices/W20-S3_task.md) | [result](slices/W20-S3_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S4` | [task](slices/W20-S4_task.md) | [result](slices/W20-S4_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S5` | [task](slices/W20-S5_task.md) | [result](slices/W20-S5_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S6` | [task](slices/W20-S6_task.md) | [result](slices/W20-S6_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S7` | [task](slices/W20-S7_task.md) | [result](slices/W20-S7_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S8` | [task](slices/W20-S8_task.md) | [result](slices/W20-S8_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S9` | [task](slices/W20-S9_task.md) | [result](slices/W20-S9_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S10` | [task](slices/W20-S10_task.md) | [result](slices/W20-S10_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S11` | [task](slices/W20-S11_task.md) | [result](slices/W20-S11_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S12` | [task](slices/W20-S12_task.md) | [result](slices/W20-S12_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S13` | [task](slices/W20-S13_task.md) | [result](slices/W20-S13_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S14` | [task](slices/W20-S14_task.md) | [result](slices/W20-S14_result.md) | — | 有交付报告；范围/验收见原文 |
| `W20-S15` | [task](slices/W20-S15_task.md) | [result](slices/W20-S15_result.md) | — | 在途代码收口中（已由 Batch 0 派发收口）；已见报告，完整 nextest 待留证 |
| `W20-S16a` | [task](slices/W20-S16a_task.md) | [result](slices/W20-S16a_result.md) | — | 在途代码收口中（已由 Batch 0 派发收口）；已见报告，Clippy/nextest 与下游待留证 |
| `W20-S16b` | [task](slices/W20-S16b_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W20-S17a` | [task](slices/W20-S17a_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W20-S17b` | [task](slices/W20-S17b_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W20-S18a` | [task](slices/W20-S18a_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W20-S18b` | [task](slices/W20-S18b_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W20-S18c` | [task](slices/W20-S18c_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S1` | [task](slices/W21-S1_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S2` | [task](slices/W21-S2_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S3` | [task](slices/W21-S3_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S4` | [task](slices/W21-S4_task.md) | — | — | 缺结果；已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁 |
| `W21-S5` | [task](slices/W21-S5_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S6` | [task](slices/W21-S6_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S7` | [task](slices/W21-S7_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S8` | [task](slices/W21-S8_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S9` | [task](slices/W21-S9_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S10` | [task](slices/W21-S10_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S11` | [task](slices/W21-S11_task.md) | — | — | 缺结果；已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁 |
| `W21-S12a` | [task](slices/W21-S12a_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S12b` | [task](slices/W21-S12b_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S13a` | [task](slices/W21-S13a_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W21-S13b` | [task](slices/W21-S13b_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W22-S1` | [task](slices/W22-S1_task.md) | [result](slices/W22-S1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W22-S2` | [task](slices/W22-S2_task.md) | [result](slices/W22-S2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W22-S3` | [task](slices/W22-S3_task.md) | [result](slices/W22-S3_result.md) | — | 有交付报告；范围/验收见原文 |
| `W23-S1` | [task](slices/W23-S1_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W23-S2` | [task](slices/W23-S2_task.md) | [result](slices/W23-S2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W23-S3` | [task](slices/W23-S3_task.md) | [result](slices/W23-S3_result.md) | — | 在途代码收口中（已由 Batch 0 派发收口）；已见报告，Clippy/nextest 待留证 |
| `W23-S4a` | [task](slices/W23-S4a_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W24-S1` | [task](slices/W24-S1_task.md) | [result](slices/W24-S1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W24-S7a` | [task](slices/W24-S7a_task.md) | [result](slices/W24-S7a_result.md) | — | 有交付报告；范围/验收见原文 |
| `W25-S1` | [task](slices/W25-S1_task.md) | [result](slices/W25-S1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W25-S2` | [task](slices/W25-S2_task.md) | — | — | 缺结果；部分已存在底层能力，待按新队列续接 |
| `W25-S5` | [task](slices/W25-S5_task.md) | [result](slices/W25-S5_result.md) | — | 有交付报告；范围/验收见原文 |
| `W26-C1` | [task](slices/W26-C1_task.md) | [result](slices/W26-C1_result.md) | — | 有交付报告；范围/验收见原文 |
| `W26-C2` | [task](slices/W26-C2_task.md) | [result](slices/W26-C2_result.md) | — | 有交付报告；范围/验收见原文 |
| `W26-C3` | [task](slices/W26-C3_task.md) | [result](slices/W26-C3_result.md) | — | 有交付报告；范围/验收见原文 |

## 3. Phase IV总计划身份与实际拆片

来源：[Phase IV §三](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)。逐行保留原总计划身份；后补C系列不强行改名为S系列。

“有子片”只表示部分范围实例化。W23-S4a仅是chord，session-core范围还要补；W24-S7a 仅覆盖 UI，宿主/Tauri 接线和实机验收交由 `U1/U2/REL-S3`。W26/W27先用C系列销账，再为剩余部分建任务。

| 原计划身份 | 原目标范围 | 现存身份 | 文件判读 / 继续动作 |
|---|---|---|---|
| `W20-A1` | `docs/adr/ADR-W01..W14.md` | `W20-A1` | 有结果；不得省略宿主/产品验收 |
| `W20-A2` | `scripts/check_cpo_redlines.py` + `.github/workflows/gate-check.yml` | `W20-A2` | 有结果；不得省略宿主/产品验收 |
| `W20-S1` | `kiana-json` (L0) | `W20-S1` | 有结果；不得省略宿主/产品验收 |
| `W20-S2` | `kiana-sandbox` (L0) | `W20-S2` | 有结果；不得省略宿主/产品验收 |
| `W20-S3` | `kiana-env` (L0) | `W20-S3` | 有结果；不得省略宿主/产品验收 |
| `W20-S4` | `kiana-tui` (L1) | `W20-S4` | 有结果；不得省略宿主/产品验收 |
| `W20-S5` | `kiana-memory` (L1) | `W20-S5` | 有结果；不得省略宿主/产品验收 |
| `W20-S6` | `kiana-mcp` (L1) | `W20-S6` | 有结果；不得省略宿主/产品验收 |
| `W20-S7` | `kiana-lsp` (L1) | `W20-S7` | 有结果；不得省略宿主/产品验收 |
| `W20-S8` | `kiana-codemode` (L1) | `W20-S8` | 有结果；不得省略宿主/产品验收 |
| `W20-S9` | `kiana-headless-protocol` (L1) | `W20-S9` | 有结果；不得省略宿主/产品验收 |
| `W20-S10` | `kiana-telemetry` (L1) | `W20-S10` | 有结果；不得省略宿主/产品验收 |
| `W20-S11` | `kiana-ai` (L2) | `W20-S11` | 有结果；不得省略宿主/产品验收 |
| `W20-S12` | `kiana-chord` (L2) | `W20-S12` | 有结果；不得省略宿主/产品验收 |
| `W20-S13` | `kiana-sdk` (L2) | `W20-S13` | 有结果；不得省略宿主/产品验收 |
| `W20-S14` | `kiana-agent-core` (L3) | `W20-S14` | 有结果；不得省略宿主/产品验收 |
| `W20-S15` | `kiana-durable` (L3) | `W20-S15` | 在途代码收口中（已由 Batch 0 派发收口）；v1.0 `R0-S1` |
| `W20-S16` | `kiana-core` (L4) + `kiana-env-client` (L4) | `W20-S16a`、`W20-S16b` | `S16a` 在途代码收口中（已由 Batch 0 派发收口）；`S16b` 续接 v1.0 `R1b`，真实远端归 v1.1 `R4b` |
| `W20-S17` | `kiana-permissions` (L5) + `kiana-session-core` (L5) | `W20-S17a`、`W20-S17b` | 两个子片均有底层能力，续接 v1.0 `R1b`，权限安全出口接 `R1c` |
| `W20-S18` | `kiana-compaction` (L6) + `kiana-config` (L6) + `kiana-hooks` (L6) | `W20-S18a`、`W20-S18b`、`W20-S18c` | 三个子片均有底层能力，续接 v1.0 `R1b/R2`；Hooks 2.0 宿主生态归 v1.1 `R3a` |
| `W21-S1` | `kiana-desktop-core` (L7) | `W21-S1` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`，宿主接 `U1-S1` |
| `W21-S2` | `kiana-theme` (L7) | `W21-S2` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b/U3-S1` |
| `W21-S3` | `kiana-ext-api` (L8) | `W21-S3` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`，审批交互接 `U1/U3` |
| `W21-S4` | `kiana-ui-kit` (L8) | `W21-S4` | 已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁；v1.0 `U1–U3` |
| `W21-S5` | `kiana-export` (L9) | `W21-S5` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`；生态导出为 v1.1 `R3a` |
| `W21-S6` | `kiana-tools` (L9) | `W21-S6` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b/R2` |
| `W21-S7` | `kiana-extensions` (L10) | `W21-S7` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`；生态宿主为 v1.1 `R3a` |
| `W21-S8` | `kiana-builtin-extensions` (L11) | `W21-S8` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`；生态工具为 v1.1 `R3a` |
| `W21-S9` | `kiana-resources` (L11) | `W21-S9` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b/R2`，`AF` 复用资源底座 |
| `W21-S10` | `kiana-session` (L12) | `W21-S10` | 部分已存在底层能力，待按新队列续接；v1.0 `R1b`，完整 Work 接 `R4a` |
| `W21-S11` | `kiana-interactive` (L13) | `W21-S11` | 已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁；v1.0 `U3` |
| `W21-S12` | `kiana-rpc-print` (L13) + `kiana-coding-agent` (L14) | `W21-S12a`、`W21-S12b` | 两个子片均有底层能力，续接 v1.0 `R1b`；协议/编译早于默认态，归 `R1a-S1` |
| `W21-S13` | `kiana-host` (L15) + `kiana-evals` (L15) | `W21-S13a`、`W21-S13b` | 两个子片均有底层能力，续接 v1.0 `R1b`；宿主入口接 `U1-S1`，评测产品化归 v1.1 `R4b` |
| `W22-S1` | `kiana-sandbox` (L0) | `W22-S1` | 有结果；不得省略宿主/产品验收 |
| `W22-S2` | `kiana-tui` (L1) | `W22-S2` | 有结果；不得省略宿主/产品验收 |
| `W22-S3` | `kiana-lsp` (L1) | `W22-S3` | 有结果；不得省略宿主/产品验收 |
| `W22-S4` | `kiana-ai` (L2) + `kiana-core` (L4) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S5` | `kiana-agent-core` (L3) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S6` | `kiana-permissions` (L5) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S7` | `kiana-compaction` (L6) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S8` | `kiana-config` (L6) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S9` | `kiana-theme` (L7) + `kiana-ui-kit` (L8) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S10` | `kiana-tools` (L9) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S11` | `kiana-resources` (L11) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S12` | `kiana-session` (L12) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W22-S13` | `kiana-interactive` (L13) | — | 仅总计划；已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁（v1.0 `U3`） |
| `W22-S14` | `kiana-coding-agent` (L14) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S1` | `kiana-codemode` (L1) | `W23-S1` | 部分已存在底层能力，待按新队列续接；v1.1 `R3a` |
| `W23-S2` | `kiana-memory` (L1) | `W23-S2` | 有结果；不得省略宿主/产品验收 |
| `W23-S3` | `kiana-mcp` (L1) | `W23-S3` | 在途代码收口中（已由 Batch 0 派发收口）；v1.0 `R0-S1`；完整生态为 v1.1 `R3a` |
| `W23-S4` | `kiana-chord` (L2) + `kiana-session-core` (L5) | `W23-S4a` | `W23-S4a` 续接 v1.1 协议/索引；父片 session-core 子范围待核对并拆任务 |
| `W23-S5` | `kiana-hooks` (L6) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S6` | `kiana-ext-api` (L8) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S7` | `kiana-export` (L9) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S8` | `kiana-extensions` (L10) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S9` | `kiana-builtin-extensions` (L11) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W23-S10` | `kiana-resources` (L11) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S1` | `kiana-headless-protocol` (L1) | `W24-S1` | 有结果；不得省略宿主/产品验收 |
| `W24-S2` | `kiana-desktop-core` (L7) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S3` | `kiana-session` (L12) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S4` | `kiana-rpc-print` (L13) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S5` | `kiana-coding-agent` (L14) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S6` | `kiana-host` (L15) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W24-S7` | `desktop/src-tauri/` + `desktop/ui/` | `W24-S7a` | 保留 `W24-S7a` 前端报告；已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁（v1.0 Desktop/Tauri 接 `U1/U2/REL-S3`） |
| `W25-S1` | `kiana-env` (L0) | `W25-S1` | 有结果；不得省略宿主/产品验收 |
| `W25-S2` | `kiana-telemetry` (L1) | `W25-S2` | 部分已存在底层能力，待按新队列续接；v1.1 `R4b` |
| `W25-S3` | `kiana-durable` (L3) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W25-S4` | `kiana-env-client` (L4) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W25-S5` | `kiana-sdk` (L2) + `sdks/typescript/` + `sdks/python/` | `W25-S5` | 有结果；不得省略宿主/产品验收 |
| `W25-S6` | `kiana-session` (L12) — **Work-Centric 契约先行与独立双层验收完整体** | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W25-S7` | `kiana-coding-agent` (L14) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W25-S8` | `kiana-evals` (L15) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W26-S1` | `cloud/kiana-worker/` (边缘 + 单容器双模) | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W26-S2` | `cloud/kiana-worker/` + `kiana-config` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W26-S3` | `cloud/kiana-worker/` + `kiana-memory` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W26-S4` | `kiana-rpc-print` + `kiana-host` + `kiana-coding-agent` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W26-S5` | `kiana-session` + `kiana-rpc-print` + `desktop/` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W27-S1` | `web/` PWA（移动专属交互） | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W27-S2` | `kiana-rpc-print` + `kiana-coding-agent` + `cloud/kiana-worker/` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W27-S3` | `kiana-resources` + `kiana-extensions` + `cloud/kiana-worker/` + `web/` + `desktop/` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |
| `W27-S4` | 全仓 37 Crates + `desktop/` + `web/` + `cloud/` | — | 仅总计划；先核对代码/C系列覆盖再拆任务 |

原表共 **81个父级/原切片身份**，不是实际任务总数；标题/流程图中的切片数另有口径，后续以实际拆片和覆盖关系维护。

### 跨仓后补身份

| 身份 | 任务 / 结果 | 续接与边界 |
|---|---|---|
| `W20-C1` | [task](slices/W20-C1_task.md) / [result](slices/W20-C1_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W20-C2` | [task](slices/W20-C2_task.md) / [result](slices/W20-C2_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W20-C3` | [task](slices/W20-C3_task.md) / [result](slices/W20-C3_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W20-C4` | [task](slices/W20-C4_task.md) / [result](slices/W20-C4_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W20-C5` | [task](slices/W20-C5_task.md) / [result](slices/W20-C5_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W20-C6` | [task](slices/W20-C6_task.md) / [result](slices/W20-C6_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W26-C1` | [task](slices/W26-C1_task.md) / [result](slices/W26-C1_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W26-C2` | [task](slices/W26-C2_task.md) / [result](slices/W26-C2_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |
| `W26-C3` | [task](slices/W26-C3_task.md) / [result](slices/W26-C3_result.md) | 独立kiana-cloud交付；按能力映射W26-S1–S5 / W27-S1–S3，本地端与真实部署另验。 |

## 4. 初始缺结果的 27 个任务与续接队列

2026-12-04 初次实盘为 3 项 Batch 0 在途、2 项有任务书的旧 UI 移交、22 项已见部分底层能力。复核时 3 项 Batch 0 已出现同名报告，验收仍按 `R0-S1` 收口。另有 `W22-S13`、`W24-S7` 两项原计划身份移交，见 §3。逐项源码依据、33 份原有报告及 3 份新回执的边界见 [R0-S2 对账结果](slices/R0-S2_result.md)。

| 身份 | 任务入口 | 实盘状态 | 版本与续接队列 |
|---|---|---|---|
| `W20-S15` | [任务书](slices/W20-S15_task.md) | 已完成并验真（[结果](slices/W20-S15_result.md)，920/920 nextest，0 违规） | v1.0 `R0-S1`（已收口） |
| `W20-S16a` | [任务书](slices/W20-S16a_task.md) | 已完成并宿主机回环复验通过（[结果](slices/W20-S16a_result.md)，727/727 nextest，0 违规） | v1.0 `R0-S1`（已收口） |
| `W20-S16b` | [任务书](slices/W20-S16b_task.md) | 已完成并验真（[结果](slices/W20-S16b_result.md)，158/158 nextest，0 违规） | v1.0 `R1b`（已收口）；真实远端为 v1.1 `R4b` |
| `W20-S17a` | [任务书](slices/W20-S17a_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b/R1c`，交互接 `U1/U3` |
| `W20-S17b` | [任务书](slices/W20-S17b_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b`，诊断接 `REL-S2` |
| `W20-S18a` | [任务书](slices/W20-S18a_task.md) | 已完成并验真（[结果](slices/W20-S18a_result.md)，208/208 nextest，7/7 WASM） | v1.0 `R1b/R2`（已收口） |
| `W20-S18b` | [任务书](slices/W20-S18b_task.md) | 模型配置部分由 `M0-S1/S2` 收口，其余 keybinding/env_registry 待续接 | v1.0 `R1b`，配置/交互接 `R2/U3` |
| `W20-S18c` | [任务书](slices/W20-S18c_task.md) | 已完成并验真（[结果](slices/W20-S18c_result.md)，152/152 nextest，S 级止血完成） | v1.0 `R1b`（已收口）；Hooks 2.0 为 v1.1 `R3a` |
| `W21-S1` | [任务书](slices/W21-S1_task.md) | 已完成并验真（[结果](slices/W21-S1_result.md)，60/60 nextest，后续 `REL-S3-fix-tauri` 升至 67/67） | v1.0 `R1b`（已收口），宿主接 `U1-S1` |
| `W21-S2` | [任务书](slices/W21-S2_task.md) | 核心主题与对比度已由 `U3-S1` 落地（128/128 nextest） | v1.0 `R1b/U3-S1`（已收口） |
| `W21-S3` | [任务书](slices/W21-S3_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b`，审批交互接 `U1/U3` |
| `W21-S4` | [任务书](slices/W21-S4_task.md) | 已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁 | v1.0 `U1–U3`（已由新壳替代） |
| `W21-S5` | [任务书](slices/W21-S5_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b`；生态导出为 v1.1 `R3a` |
| `W21-S6` | [任务书](slices/W21-S6_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b/R2` |
| `W21-S7` | [任务书](slices/W21-S7_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b`；生态宿主为 v1.1 `R3a` |
| `W21-S8` | [任务书](slices/W21-S8_task.md) | 已完成并验真（[结果](slices/W21-S8_result.md)，370/370 nextest，清零 10 处 CPO 红线） | v1.0 `R1b`（已收口）；生态工具为 v1.1 `R3a` |
| `W21-S9` | [任务书](slices/W21-S9_task.md) | 系统提示词与角色加载已由 `AF-S1` 落地，其余资源项待按需续接 | v1.0 `R1b/R2`，`AF` 复用资源底座 |
| `W21-S10` | [任务书](slices/W21-S10_task.md) | 集群/工作流/Work PM v2 统一已由 `AF-S1..S3` 收口，5 项既有 memory 夹具待按需续接 | v1.0 `R1b`，完整 Work 接 `R4a` |
| `W21-S11` | [任务书](slices/W21-S11_task.md) | 已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁 | v1.0 `U3`（已由 `U3-S2/S3` 替代） |
| `W21-S12a` | [任务书](slices/W21-S12a_task.md) | 编译恢复与 HTTP Daemon 已由 `R1a-S1`/`U1-S1`/`U2-S1`/`M0-S2`/`AF-S3` 收口 | v1.0 `R1a-S1/U1`（核心已收口） |
| `W21-S12b` | [任务书](slices/W21-S12b_task.md) | 脱敏诊断包与终端矩阵已由 `REL-S2-doctor`/`U3-S3` 收口，余 2 项无头 MCP 权限发现待查 | v1.0 `R1b/REL-S2` |
| `W21-S13a` | [任务书](slices/W21-S13a_task.md) | 本地回环 HTTP/WS 宿主已由 `U1-S1`/`U2-S1`/`M0-S2`/`AF-S3`/`REL-S3-fix-daemon` 收口 | v1.0 `U1-S1`（已收口） |
| `W21-S13b` | [任务书](slices/W21-S13b_task.md) | 部分已存在底层能力，待按新队列续接 | v1.0 `R1b`；评测产品化为 v1.1 `R4b` |
| `W23-S1` | [任务书](slices/W23-S1_task.md) | 已完成并验真（[结果](slices/W23-S1_result.md)，384/384 nextest，热缓存中位数 25.1ms，0 严格 CPO） | v1.1 `R3a`（提前收口） |
| `W23-S3` | [任务书](slices/W23-S3_task.md) | 已完成并验真（[结果](slices/W23-S3_result.md)，503/503 nextest，清零 6 处 ratchet，0 严格 CPO） | v1.0 `R0-S1`（已收口）；完整生态为 v1.1 `R3a` |
| `W23-S4a` | [任务书](slices/W23-S4a_task.md) | 已完成并验真（[结果](slices/W23-S4a_result.md)，默认 282/282 + sqlite 318/318，0 违规） | v1.1 `R3a`（提前收口） |
| `W25-S2` | [任务书](slices/W25-S2_task.md) | 部分已存在底层能力，待按新队列续接 | v1.1 `R4b` |

<a id="v1-execution-registry"></a>
### 4.1 v1.0 新增执行身份登记（Batch 0–4：`R0`/`R1a`/`M0`/`AF`/`U0–U4`/`REL`）

按 [2026-12-04 v1.0 施工切片总表](plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) §§二–六的表格登记 23 项（含 2026-12-06 新增 `AF-S4`），依赖与该表对齐。`U4` 对应 `REL-S3`、`REL-S4`。任务栏中的「—」表示对账时未见独立同名任务书，施工总表是排期入口。

| Batch | 身份 | 依赖 | 可判定交付 | 任务 / 结果证据 |
|---|---|---|---|---|
| 0 | `R0-S1` | 无 | durable/core/MCP 在途收口、逐 crate 回执与架构守卫复跑 | 已完成：[W20-S15](slices/W20-S15_result.md) · [W20-S16a](slices/W20-S16a_result.md) · [W23-S3](slices/W23-S3_result.md) |
| 0 | `R0-S2` | 无 | 27 项缺结果、33 份报告与 22 个执行身份的对账 | 已完成：[任务](slices/R0-S2_task.md) · [结果](slices/R0-S2_result.md) |
| 0 | `R1a-S1` | `R0-S1`、`R0-S2` | 编译恢复、旧 wire/golden 兼容、双仓里程碑切点清单 | 已完成：[任务](slices/R1a-S1_task.md) · [结果](slices/R1a-S1_result.md)（37-crate 全绿） |
| 1 | `U0-S1` | 无 | Local Daemon HTTP/WS Schema、主题 Token 与归属冻结 | 已完成：[任务](slices/U0-S1_task.md) · [结果](slices/U0-S1_result.md) |
| 1 | `U1-S1` | `U0-S1`、`R1a-S1` | Local Daemon、工作区/事件/PTY 接口与 Tauri 真实握手 | 已完成：[任务](slices/U1-S1_task.md) · [结果](slices/U1-S1_result.md)（427 nextest + 实测冒烟） |
| 1 | `U1-S2` | `U0-S1` | Desktop 新壳、Islands 主题、双语与组件隔离画布 | 已完成：[任务](slices/U1-S2_task.md) · [结果](slices/U1-S2_result.md)（110 单测 + 3 E2E） |
| 1 | `U1-S3` | `U1-S1`、`U1-S2` | 浏览器与 Tauri 双入口连通、透明驾驶舱实跑 | 已完成：[任务](slices/U1-S3_task.md) · [结果](slices/U1-S3_result.md)（118 单测 + 7 E2E） |
| 1B | `M0-S1` | `R1a-S1` | 动态模型三层合并、逐条容错与真 Ultra | 已完成：[任务](slices/M0-S1_task.md) · [结果](slices/M0-S1_result.md)（456 专项 + 7/7 WASM） |
| 1B | `M0-S2` | `M0-S1`、`U1-S1` | 模型发现/Preflight、Desktop 与 TUI 模型管理、无 Work 直聊与 Ghostty CSP | 已完成：[任务](slices/M0-S2_task.md) · [结果](slices/M0-S2_result.md)（MAW-02 真机闭环） |
| 2 | `U2-S1` | `U1-S1` | 共享 LSP 桥、搜索替换、Git 留拒撤回、上下文投影 | 已完成：[任务](slices/U2-S1_task.md) · [结果](slices/U2-S1_result.md)（377 host/rpc + 22 session） |
| 2 | `U2-S2` | `U1-S3`、`U2-S1` | Monaco、语义导航、并发保存保护、Agent Gutter | 已完成：[任务](slices/U2-S2_task.md) · [结果](slices/U2-S2_result.md)（真机共享单 LSP） |
| 2 | `U2-S3` | `U1-S3`、`U2-S1` | Search Everywhere、Diff/Git、四层验收与 Context X-Ray | 已完成：[任务](slices/U2-S3_task.md) · [结果](slices/U2-S3_result.md)（与 [U2-S4-wire](slices/U2-S4-wire_result.md) 正式挂载） |
| 2B | `AF-S1` | `M0-S1` | 七层提示词、五套基座与 RoleCharter 收窄校验 | 已完成：[任务](slices/AF-S1_task.md) · [结果](slices/AF-S1_result.md)（MAW-09/10 通过） |
| 2B | `AF-S2` | `AF-S1` | 动态角色库、Agent Fleet、工作流热改与局部重跑 | 已完成：[任务](slices/AF-S2_task.md) · [结果](slices/AF-S2_result.md)（924 durable + 72 session） |
| 2B | `AF-S3` | `AF-S2`、`U1-S3` | Work 统一派工、PMP 变更控制、Desktop 实时集群视图 | 已完成：[任务](slices/AF-S3_task.md) · [结果](slices/AF-S3_result.md)（381 host/rpc + 164 UI） |
| 2B | `AF-S4` | `AF-S3`、`U2-S3`、`U3-S2` | 主会话 7 层 Prompt 切换、输出语言 `auto`/全角色透传、`billion-context` 摘要工艺快赢、Context X-Ray 展示层 i18n 与 Cache Miss 归因 | 已完成：[任务](slices/AF-S4_task.md) · [汇总结果](slices/AF-S4_result.md)（[AF-S4a](slices/AF-S4a_result.md) 2,478 nextest / 20 轮抓包 · [AF-S4b-rpc-ui](slices/AF-S4b-rpc-ui_result.md) 346+172 · [AF-S4b-tui](slices/AF-S4b-tui_result.md) 1,208 nextest · 终审 Playwright 23/23 & Tauri 23/23 & Strict CPO 0/0） |
| 3 | `U3-S1` | `U0-S1`、`R1a-S1` | 兼容主题 Token、高亮、无障碍与降级 | 已完成：[任务](slices/U3-S1_task.md) · [结果](slices/U3-S1_result.md)（128/128 nextest，≥4.71:1） |
| 3 | `U3-S2` | `U3-S1`、`W22-S2` | TUI 透明驾驶舱与底部交互整合 | 已完成：[任务](slices/U3-S2_task.md) · [结果](slices/U3-S2_result.md)（1,280/1,280 nextest） |
| 3 | `U3-S3` | `U3-S2` | 旧 UI 退役、七类终端/CJK 与启动性能实测 | 已完成：[任务](slices/U3-S3_task.md) · [结果](slices/U3-S3_result.md)（净减 1.57 MB，1,203 nextest） |
| 4 | `REL-S1` | `R1a-S1` | CI 检查、全仓 Clippy、依赖审计与覆盖矩阵 | 已完成：[任务](slices/REL-S1_task.md) · [结果](slices/REL-S1_result.md) |
| 4 | `REL-S2` | `R1a-S1` | 脱敏诊断包、错误码映射与协作治理文件 | 已完成：[仓库治理](slices/REL-S2-repo_result.md) · [脱敏诊断包](slices/REL-S2-doctor_result.md)（0 明文泄漏） |
| 4 | `REL-S3` (`U4`) | `U2-S2`、`U2-S3`、`U3-S3`、`M0-S2`、`AF-S3`、`R4a` | Desktop Resync、真实 E2E、压测与产品门禁实机证据 | 全绿认证：[首轮实测](slices/REL-S3_result.md) · [Tauri 修复](slices/REL-S3-fix-tauri_result.md) · [Daemon 修复](slices/REL-S3-fix-daemon_result.md) · [POLISH-S1](slices/POLISH-S1_result.md) · [POLISH-S2](slices/POLISH-S2_result.md) · [POLISH-S3-lsp-rpc](slices/POLISH-S3-lsp-rpc_result.md) · [POLISH-S3-tui-cpo](slices/POLISH-S3-tui-cpo_result.md) · [POLISH-S4](slices/POLISH-S4_result.md)（终审复跑：Playwright 真机 **23/23 PASS**，无头+真 Sidecar Tauri **23/23 PASS**，全仓 `--strict` CPO **0/0 PASS**，前端 **165/165 PASS**） |
| 4 | `REL-S4` (`U4`) | `REL-S1`、`REL-S2`、`REL-S3` | 三平台产物、签名/公证、SBOM、更新与回滚 | 流水线与校验器已完成本地自测：[任务](slices/REL-S4_task.md) · [结果](slices/REL-S4_result.md)（最终公开发版待干净 Git 基线、托管 Actions 三平台签名预演与内部 Dogfooding） |

另见辅助切片结果：[U0-S2](slices/U0-S2_result.md)（内置角色/工作流样板）、[U2-S4-wire](slices/U2-S4-wire_result.md)（IDE 实时工作台挂载）、[REL-S3-fix-tauri](slices/REL-S3-fix-tauri_result.md) / [REL-S3-fix-daemon](slices/REL-S3-fix-daemon_result.md)（P0 清零）、[POLISH-S1](slices/POLISH-S1_result.md) ~ [POLISH-S4](slices/POLISH-S4_result.md)（实时共享 LSP 诊断推送 + 全仓 84→0 严格 CPO + 全量存量单测修复）。既有 `R1b`、`R1c`、`R2`、`R4a` 的 `W*` 切片沿用原身份。

## 5. 更新规则

1. 文件实盘更新保留原ID；父片拆分时明确子片范围和未覆盖部分。
2. 自述结果、独立审核、宿主复跑、真实产品门禁分开记录，当前验收不从文件名自动生成。
3. 对照731项审计输入，补精确 `crate::ID → 子片 → 测试 → 版本证据`，不以crate级覆盖代替逐项通过。
4. 已封存历史不重写；纠正另记日期。ignored日志若用于认证，另存耐久原始证据。
