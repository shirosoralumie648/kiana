# Kiana v1 — Risk Register

> 来源：`reports/architecture-audit/05-architecture-risks.md` + 8 域审查 + 2 份独立反证。
> 评分：概率/影响 H/M/L。所有缓解措施必须落到工作包与测试。

## P0（阻断产品闭环）

| ID | 风险 | 概率/影响 | 缓解 | 验证 |
|---|---|---|---|---|
| R-P0-01 | 默认无权限/沙箱，模型可读凭据、继承主机环境 | H/H | ADR-005 Stage 1：凭据 denylist、env scrub、apply_patch 分类、MCP hint 只收紧 | `security_floor.rs` |
| R-P0-02 | 截断式 rewrite + append 无锁导致会话丢失/混合 | H/H | ADR-002：原子 rewrite、sidecar lease、身份校验、去掉 `create(true)` | `session_atomic_write.rs`、`session_writer_lease.rs` |
| R-P0-03 | 恢复修复先于 claim；重放标记先写导致写坏或永久不恢复 | H/H | ADR-003：claim 先于修复、intent/dispatched、starttime | `recovery_ordering.rs` |
| R-P0-04 | memory 在请求重建时丢失，CTX-01 实际不成立 | H/H | ADR-004：typed per-run overlay，两分支注入 | `request_context_overlay.rs` |
| R-P0-05 | Work/委派没有产品入口，闭环只在 SDK/测试 | H/H | ADR-007：opt-in `task` 工具；W-01 垂直切片 | `task_tool.rs` + 产品 E2E |

## P1（高概率/高影响）

| ID | 风险 | 概率/影响 | 缓解 | 验证 |
|---|---|---|---|---|
| R-P1-01 | `RequirePassed` 放行 Unverified，验证门禁空心 | H/H | ADR-009：收紧 + AllowUnverified；review severity 门禁 | `verification_gate.rs` |
| R-P1-02 | Work resume 只按名字，profile 漂移静默执行 | H/H | ADR-006：profile hash，drift 拒绝在 ledger 写之前 | `subagent_work_durable.rs` |
| R-P1-03 | 后台无并发上限/Queued，重启后 Work-backed 悬挂 | H/H | ADR-008：进程级 Semaphore、Queued、resumer | `background_concurrency.rs` |
| R-P1-04 | 子代理 resume 把悬挂 tool_call 喂给 provider | H/M | W-05：复用 recovery 分类/请求视图修复 | `subagent_recovery.rs` |
| R-P1-05 | daemon 事件 type 恒为 `"type"`、channel 不匹配、不 dispose | H/M | I-05：typed kind/精确 channel/kiana-json/restore/dispose | `daemon_contract.rs` |
| R-P1-06 | Work 切换改变请求前缀，A→B→A 无法字节一致 | M/H | ADR-004：只过滤请求副本、turn 对齐、稳定 digest | `request_snapshot.rs` |
| R-P1-07 | checkpoint 失败不阻断且污染 turn 去重 | M/H | W-05：失败阻断、成功后插入 checked_turns、触发/ledger 对齐 | `checkpoint.rs` |
| R-P1-08 | 同进程第二 writer 被拒导致 fork/rename 流程回归 | M/M | 先审计 fork/branch/rename 路径；必要时提供显式 lease 转移 API | 集成测试 |

## P2（中/低）

| ID | 风险 | 缓解 |
|---|---|---|
| R-P2-01 | temp 文件残留 | 命名不以 `.jsonl` 结尾；rewrite 前清理同前缀；测试断言忽略/回收 |
| R-P2-02 | fsync 每 append 阻塞 LocalSet | 先测吞吐；必要时批量/异步 fsync，但不牺牲 DUR-01 |
| R-P2-03 | 旧 journal/Work JSON 不兼容 | serde default；旧记录解码测试；协议版本仅在必要时升级 |
| R-P2-04 | review findings 可注入 | receipt 优先；severity 只做补充门禁；reviewer 只读 |
| R-P2-05 | context revision 条目膨胀 | 去重 + 保留策略；不把每条 streaming 更新写成条目 |
| R-P2-06 | daemon 无 HTTP 提交入口，E2E 受限 | 先做 loopback 库级 + cron 驱动；产品提交入口另行 ADR |
| R-P2-07 | 跨会话 Work 恢复误删/漏恢复 | 默认仅当前会话；跨会话显式开关 + keep-set |
| R-P2-08 | `task` 子代理递归进入父会话 | 子代理工具表排除 task；递归测试 |
| R-P2-09 | SDK/CLI 两条 stream path policy 不一致 | `Arc::ptr_eq` 单包装 + 两条路径捕获测试 |
| R-P2-10 | 安全 Stage 2 改变 headless 行为 | 单独 ADR/提交/回归；`--permission-mode` 显式覆盖 |

## 红队纠正（已并入设计）

见 `ARCHITECTURE-ADR.md` 的 R-01…R-12。未并入的旧方案不得在实施中复活。

## 风险复审触发器

- 每次 Gate 状态变化；
- 任何默认行为/持久化格式变化；
- 任何新增依赖或跨 crate 类型移动；
- 任何 E2E 发现 flake 或未覆盖路径。
