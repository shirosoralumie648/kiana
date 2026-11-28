# Kiana V1.1 — Gate Contract

- 状态：生效；取代 `GATE-STATUS.md` 的 `IN PROGRESS` 单一标签
- 原则：Gate 是**阻断契约**，不是报告标签；实现者不能自签 PASS

## 1. 状态定义（唯一权威）

| 状态 | 类别 | 含义 | 允许的下一步 |
|---|---|---|---|
| `PASS` | 本地判定 | 全部必需包在**同一 commit/tree** 上执行并通过；独立 reviewer 签署 | 依赖包可验收 |
| `FAIL` | 本地判定 | 已执行但必需项未满足（测试失败、验收缺失、产品 E2E 失败） | 修复后重跑 |
| `UNVERIFIED` | 本地判定 | 未执行或证据不足；不得推导 PASS | 补证据 |
| `BLOCKED` | **派生状态** | 任一依赖 Gate 非 PASS，或凭据/环境缺失导致无法执行 | 解除依赖后重跑 |

文档必须分列“本地判定”和“派生状态”：例如 G1 本地可能是 `UNVERIFIED`，但因 G0
`FAIL` 而派生为 `BLOCKED`。`BLOCKED` 不是测试结果，不得写成“测试失败”。

`BLOCKED` 是派生状态：若任一依赖 Gate 非 PASS，则本 Gate 为 BLOCKED（即使本地
测试通过）。**不允许**通过修改依赖表、降低场景或引入临时状态绕过。

## 2. Gate 图（固定）

权威来源：`gate-graph.json`；本节必须与它逐项一致。

```
G0 完整性/安全
 ├─ I-01 原子写+lease
 ├─ I-02 恢复顺序
 ├─ I-03 默认安全（Stage 1+2）
 ├─ I-04 请求路径
 ├─ I-05 daemon 契约
 └─ P0-SECURITY-BASELINE（S0-A..F）
G1 委派与 SDK
 ├─ SDK-01 profile 源注册/发现
 ├─ W-01 task 委派
 └─ P1-WORK-DOMAIN（稳定 WorkId/多 Run/用户创建）
G2 上下文
 ├─ CTX-01 请求级 memory
 ├─ CTX-02 Work 作用域/A→B→A
 ├─ W-02/W-06 Context Compiler + /work
 └─ P2-CONTEXT（attestation/无焦点策略）
G3 后台/验证/恢复
 ├─ WORK-01 有界后台
 ├─ VER-01 独立验证
 ├─ REC-01 kill/resume
 ├─ P3-APPROVAL（同一 Run 审批）
 ├─ P4-VERIFY（Submitted→Accepted）
 └─ P5-BACKGROUND（跨进程恢复语义）
G4 产品与兼容
 ├─ COMP-01 兼容/迁移
 └─ E2E-01..03 产品 E2E + 基线评测
```

依赖：`G0 → G1 → G2 → G3 → G4`；同一 Gate 内包可并行，但任一包未完成则该 Gate
不得 PASS。P0-SECURITY-BASELINE 属于 G0；它未完成时 G0 不得 PASS，G1–G4 派生
BLOCKED。

## 3. 记录格式（机器可读）

`docs/implementation/kiana-v1/gate-records/<gate>/<timestamp>-<commit>.json`：

```json
{
  "schema": "kiana.gate-record/v1",
  "gate": "G2",
  "status": "PASS|FAIL|UNVERIFIED",
  "commit": "<40 hex>",
  "tree": "<40 hex>",
  "branch": "v1.1-baseline",
  "toolchain": {"rustc":"1.99.1","cargo":"1.99.1","nextest":"0.9.151"},
  "environment": {"os":"linux","cpu":"16","ramGiB":32,"cwd":"/home/ctyun/code/kiana"},
  "command": "cargo nextest run ...",
  "exit_code": 0,
  "counts": {"passed":0,"failed":0,"skipped":0,"flaky":0},
  "duration_ms": 0,
  "evidence": [{"path":"...","sha256":"..."}],
  "reviewer": {"id":"...","context_id":"...","independent":true,"verdict":"PASS"},
  "unverified": ["..."],
  "notes": "..."
}
```

- `commit`/`tree` 必须与当前分支一致；工作区 dirty 时 PASS 无效。
- `reviewer.context_id` 不能等于实现者 context；实现者不能自签 PASS。
- 记录 append-only；修正写新记录，不改旧记录。

## 4. 校验器

`scripts/check_gate_records.py`（stdlib only）：

1. 校验 schema、hash 格式、evidence 文件存在且 sha256 匹配；
2. PASS 必须带非空 command/toolchain/environment，exit_code == 0 且 failed == 0；
3. PASS 的 `commit`/`tree` 必须等于**当前 HEAD**；旧记录标 `STALE`，该 Gate 降级为
   `UNVERIFIED`；工作树 dirty 时 PASS 同样无效（`target/`、`gate-records/`、
   `evidence/` 下的未跟踪产物除外）；
4. PASS 必须有 `certification.kind == "ci"` 且 workflow/run_id/repository 非空；
   本地 `kind=local` 的 PASS 一律降级为 `UNVERIFIED`。CI 字段仍可伪造，真正的
   不可伪造性来自受控 CI 执行器与分支保护，不来自 JSON；
5. 校验 reviewer independent 与 context id 不同；这些字段是声明，checker 只能做
   一致性校验；
6. 读取 `gate-graph.json`，计算传递依赖：任何依赖非 PASS → 当前 Gate BLOCKED；
7. 读取 `gate-claims.json`：包声称 `complete` 时，其所属 Gate 必须 PASS 且
   commit/tree 相同，否则 exit 1；
8. 不解析 Markdown 作为证据；Markdown 仅供人读。

`scripts/write_gate_record.py` 负责生成绑定当前 commit/tree 的记录；CI 用
`--certification ci`。`.github/workflows/gate-check.yml` 的 `verify` job 运行格式检查、
Clippy、编译、定向测试与产品 smoke E2E，生成记录后用 `--require-certified G0` 强制
校验。该记录证明受控 CI 自动化通过，独立代码审阅由分支保护与 PR review 执行。

无参数运行 checker 时，`STALE` 和 `LOCAL` 按原契约标记及降级。可重复传入
`--require-certified GATE`（`G0` 至 `G4`），任一指定 Gate 的最终状态非 `PASS` 时
退出码为 `1`。`--fail-on-stale` 在任一 Gate 标记 `STALE` 时以退出码 `1` 退出。

**强制执行**：`scripts/run_gate_check.sh` 把 checker 输出写入
`target/gate-check/<UTC>-<commit>.log` 并打印 sha256；`.github/workflows/gate-check.yml`
在每次 push/PR 运行 checker 并上传日志。合并流程必须要求该 job 成功——本地自觉
运行不算门禁。CI 在本地环境未执行时标 `UNVERIFIED`，不得声称已验证 CI。

## 5. 回溯裁定（2026-11-11）

V1 的 G0–G4 **均不满足 PASS**（本地判定 / 派生状态）：

- G0（历史）：I-03 Stage 2 未实施 → 本地 `FAIL`；该缺口已由 `508ed93` 关闭，并在
  `0dac36c` 上以全量回归 + 独立复审重判 `PASS`（记录见 `GATE-STATUS.md`）。
- G1：SDK-01 profile 发现/真实模型 E2E 缺失 → 本地 `UNVERIFIED`；G0 FAIL → 派生
  `BLOCKED`。
- G2：F-02 已修复但 P2 attestation 未完成 → 本地 `UNVERIFIED`；派生 `BLOCKED`。
- G3：F-03/F-04/F-05 部分修复，Submitted/Accepted 未实现 → 本地 `UNVERIFIED`；
  派生 `BLOCKED`。
- G4：产品 E2E/评测未执行 → 本地 `UNVERIFIED`；派生 `BLOCKED`。

W-01..W-06 的既有实现标记为 **Provisional**，不得作为 Gate PASS 证据。此裁定
写入 `GATE-STATUS.md`，历史报告保留但标注“不代表验收通过”。

## 6. 例外与变更

- 计划变更必须先写 Spec Delta + ADR，更新 `gate-graph.json`，再重跑受影响 Gate。
- 不允许“临时 PASS”“conditional PASS”；不允许用过去 commit 的 PASS 覆盖当前
  dirty tree。
- 凭据缺失导致的无法执行只能是 BLOCKED/UNVERIFIED，不得写 PASS。
