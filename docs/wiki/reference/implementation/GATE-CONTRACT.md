# Kiana V1.1 — Gate Contract

> 本页说明 `scripts/check_gate_records.py` 当前读取的记录契约。历史验收结果只绑定记录中的提交与证据。当前工作树的读取结果见[验证矩阵](../../12-validation.md)。

- 维护责任：`scripts/check_gate_records.py`、`scripts/write_gate_record.py` 与 gate CI workflow 的维护者
- 原则：Gate 是**阻断契约**，不是报告标签；实现者不能自签 PASS

## 1. 状态定义（唯一权威）

| 状态 | 类别 | 含义 | 允许的下一步 |
|---|---|---|---|
| `PASS` | 记录状态 | 记录所述范围通过，且满足对应 schema 的证据与 reviewer 条件；通过校验后才可能成为有效 Gate | 依赖包可验收 |
| `FAIL` | 本地判定 | 已执行但必需项未满足（测试失败、验收缺失、产品 E2E 失败） | 修复后重跑 |
| `UNVERIFIED` | 本地判定 | 未执行或证据不足；不得推导 PASS | 补证据 |
| `BLOCKED` | **派生状态** | 任一依赖 Gate 非 PASS | 解除依赖后重跑 |
| `STALE` | 检查结果 | 提交、tree、身份摘要或工作树与记录不符 | 在当前干净 tree 上重跑并生成新记录 |
| `EXPIRED` | 检查结果 | 记录的有效期已结束 | 重新验证并生成新记录 |

`BLOCKED` 不是测试结果，不得写成“测试失败”。凭据或环境缺失时，记录本地 `UNVERIFIED`
或 `FAIL`。只要有任一依赖 Gate 非 PASS，下游 Gate 就会显示 `BLOCKED`，即使本地测试通过。
不得通过修改依赖表、降低场景或引入临时状态绕过。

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

`artifacts/gates/kiana-v1/gate-records/<gate>/<timestamp>-<commit>.json`：

```json
{
  "schema": "kiana.gate-record/v1",
  "gate": "G2",
  "status": "PASS|FAIL|UNVERIFIED",
  "commit": "<40 hex>",
  "tree": "<40 hex>",
  "branch": "v1.1-baseline",
  "toolchain": {"rustc":"1.99.1","cargo":"1.99.1","nextest":"0.9.151"},
  "environment": {"os":"linux","cpu":"16","ramGiB":32},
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

`scripts/check_gate_records.py`（stdlib only）支持 `kiana.gate-record/v1` 和
`kiana.gate-record/v2`。上面的 JSON 是 v1 形状示例，值仅用于展示字段，不是可直接验收的记录。

1. 校验 schema、枚举、摘要格式以及 evidence 的 sha256。v2 额外检查证据路径必须位于 gate evidence base 内。
2. v1 的 PASS 必须有非空 command、toolchain、environment，`exit_code == 0`、`counts.failed == 0`，至少一条有效证据和独立 reviewer。
3. v2 还要求 scope、运行栈身份字段、身份摘要、无效化列表和日志更新列表。G0 与 G4 不能用 `targeted` scope 通过。
4. PASS 记录必须绑定当前 commit/tree，工作树必须干净。若调用时提供 `--identity-digest`，记录的身份摘要也必须匹配。v2 PASS 还要求当前身份摘要可用，未过期且未被无效化。
5. 本地 `certification.kind=local` 的 PASS 只能解析为 `UNVERIFIED`。CI 记录需要 `workflow`、`run_id`、`repository` 非空；检查器校验这些声明，实际可信度仍取决于受控 CI 与仓库分支保护。
6. reviewer 必须声明 `independent=true`、`verdict=PASS`，且 `context_id` 与作者不同。检查器只能校验字段关系，不能验证 reviewer 身份。
7. 按 `gate-graph.json` 解析依赖。任一依赖 Gate 最终状态不是 PASS，下游状态为 `BLOCKED`。
8. `gate-claims.json` 中只有 `status=complete` 的声明受强制校验。其 Gate 必须 PASS，声明 commit 必须与记录 commit 相同。
9. Markdown 内容不作为机器证据。

`scripts/write_gate_record.py` 负责生成绑定当前 commit/tree 的记录。`.github/workflows/gate-check.yml`
会随代码变化，运行前应直接检查其中的步骤。只有 workflow 实际写出并校验绑定当前提交的 CI
记录，才可据此声称存在 CI Gate 认证。

可重复传入 `--require-certified GATE`（`G0` 至 `G4`），任一指定 Gate 的最终状态非
`PASS` 时退出码为 `1`。`--fail-on-stale` 在任一 Gate 标记 `STALE` 或 `EXPIRED` 时以
退出码 `1` 退出。`--record PATH` 检查单条记录。v2 记录可用 `--identity-digest` 指定
需要匹配的运行栈身份摘要。

无参数检查器成功退出仅表示记录结构与契约没有违规。它允许报告 `UNVERIFIED`、`BLOCKED`、
`STALE` 或 `EXPIRED`，不表示所有 Gate 已通过。

## 5. 回溯裁定（2026-11-11）

以下是 **2026-11-11 的历史快照**，不代表当前 Gate 状态：

- G0：`0dac36c` 上存在历史 PASS 记录；后续 `e1b90d8` 的本地 PASS 记录不构成 CI 认证。
- G1：SDK-01 profile 发现/真实模型 E2E 缺失 → 本地 `UNVERIFIED`；G0 FAIL → 派生
  `BLOCKED`。
- G2：F-02 已修复但 P2 attestation 未完成 → 本地 `UNVERIFIED`；派生 `BLOCKED`。
- G3：F-03/F-04/F-05 部分修复，Submitted/Accepted 未实现 → 本地 `UNVERIFIED`；
  派生 `BLOCKED`。
- G4：产品 E2E/评测未执行 → 本地 `UNVERIFIED`；派生 `BLOCKED`。

W-01..W-06 的当时实现标记为 **Provisional**。相应测试报告保留作历史证据，不单独构成 Gate PASS。

## 6. 例外与变更

- 计划变更必须先写 Spec Delta + ADR，更新 `gate-graph.json`，再重跑受影响 Gate。
- 不允许“临时 PASS”“conditional PASS”；不允许用过去 commit 的 PASS 覆盖当前
  dirty tree。
- 凭据缺失导致的无法执行只能是 BLOCKED/UNVERIFIED，不得写 PASS。
