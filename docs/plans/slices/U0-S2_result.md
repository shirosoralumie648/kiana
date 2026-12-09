# U0-S2 交付与验收

## 交付清单

- `.kiana/agents/scout.md` 使用共享只读环境。按发现、证据缺口和复现线索组织输出，使用 `file:line` 标注证据。
- `.kiana/agents/builder.md` 在独立 Worktree 中实施。编辑前要求任务提供明确的 `write_scope`，保留冻结接口，并按结论、证据定位、适用版本、未知项与风险提交四段回执。
- `.kiana/agents/reviewer.md` 对指定快照做只读审查，按严重程度报告缺陷、触发条件和影响，覆盖架构、边界条件、性能、安全及风格漂移。
- `.kiana/agents/verifier.md` 依据冻结条款独立验收，从同一候选快照核对证据。宿主提供受控验证工具时使用该工具。保留四种 `VerificationOutcome`，包括证据不足时的 `Unverifiable` 和规格与测试冲突时的 `SpecTestConflict`。
- `.kiana/workflows/feature-delivery.yaml` 调研后经人工批准，并行派发隔离的 Builder 工作包，再合成候选快照。确定性检查使用 `cargo test --locked --workspace`，失败时进入最多三轮修复。Reviewer 和 Verifier 核对同一已测试快照。通过条件要求独立裁决、有效证据、无未决缺口和无阻断审查问题。
- `.kiana/workflows/bugfix-loop.yaml` 先在基线取得指定失败标记，再用最小补丁修复。候选和修复回环复用同一授权回归命令，回环最多三轮。终验要求确认目标断言实际运行并通过。
- `.kiana/skills/fleet-orchestration/SKILL.md` 覆盖单兵与派工决策、Worktree 隔离、`fleet.spawn`、`fleet.steer`、`fleet.patch`、`fleet.handoff`、`tasks.*`、六字段 `RoleCharter`、消息和重试上限，以及 `Submitted ≠ Accepted`。
- `docs/plans/slices/U0-S2_result.md` 记录交付、验收输出和运行时限制。

## 验收结果

原样执行 [切片任务的验收命令](U0-S2_task.md)，退出码 `0`，完整输出如下。

```text
OK: all .kiana agents, workflows, and orchestration skill validated.
```

附加只读检查均退出 `0`。使用本机缓存的 Anthropic 和 DeepSeek 分词器测量角色正文，排除 Frontmatter 和特殊标记。静态检查覆盖节点引用、可达性、失败分流、三轮修复上限和通过条件。

```text
scout: anthropic=104, deepseek=101
builder: anthropic=176, deepseek=167
reviewer: anthropic=97, deepseek=92
verifier: anthropic=155, deepseek=151
OK: role permissions, receipts, token limits, and six-field charter verified.
feature-delivery: DAG references, failure routes, and 3-round repair limit verified.
bugfix-loop: DAG references, failure routes, and 3-round repair limit verified.
OK: all six workflow node types covered.
```

## 运行时限制

当前工作区的角色加载器拒绝 §3.2 要求的 `display_name`、`harness`、`thinking` 和 `permission_mode` 等字段。模板保留规格字段，因此当前加载器无法加载这四份模板。[角色加载器](../../../crates/kiana-session/src/agent_definition/mod.rs#L1040)

当前工作区缺少 §3.4 的工作流解析器。两份 YAML 将该节的节点语义、输入引用、回执和路由约定写入模板，静态验收已通过。引擎解析、工作流执行及角色热加载需在 AF-S2 接入后验证。[执行计划中的 AF-S2](../plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md#L142)

所有写入均在切片授权路径内，Git 操作均为只读查询。
