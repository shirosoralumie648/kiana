# Kiana v1 — 交付报告（2026-11-11）

> **V1.1 更正（2026-11-11）**：本报告是 V1 时点记录，其中“可接受”结论不代表 Gate PASS。
> 独立审计确认 F-01..F-08 成立/部分成立；按 `GATE-CONTRACT.md`，G0=FAIL、G1–G4=BLOCKED。
> 后续以 `CORRECTIVE-IMPLEMENTATION-REPORT.md` 与 `GATE-STATUS.md` 为准。

## 1. 本轮完成范围

| 工作项 | 结果 | 关键证据 |
|---|---|---|
| 基线核验（I-01/I-02/I-05） | 会话原子写、writer lease、恢复顺序、daemon 事件持久化与产品 `--serve` E2E 完成 | `TEST-LEDGER.md` #1–#16、#32–#35 |
| I-03 Stage 1 默认安全 | 凭据路径地板（无 engine 也生效）、bash/powershell 敏感 env 剥离、`apply_patch` 按写 + 预解析路径、MCP hint 只收紧、拒绝审计 JSONL | #17–#31 |
| W-01 `task` 工具垂直切片 | opt-in 会话内建、LocalSet 桥、Work 账本（profileHash/parentTurnId）、父会话 spawn 条目、递归排除、SDK 导出 | #36–#42 |
| W-04 验证门禁 | `RequirePassed` 拒绝 Failed+Unverified、`AllowUnverified`；review severity 门禁（error 阻断/warning 需确认/info 记录）；只读内建 `reviewer`；`WorkEvidence` 原始引用 + `verify_work`；`AcceptanceReport.workdir` | #43–#52 |
| W-02 Work 作用域上下文 | 显式 `kiana.work.focus` 标记、按段请求投影（时间线不删改）、`<work-context>` 注入、`ContextRevision` 与实际请求摘要一致 | #53–#56 |
| W-06 产品切换 | `/work list｜use <id>｜clear` 接入 print/TUI；真实二进制 cli_smoke 通过 | #57–#61 |
| W-03 有界后台 Worker | 进程级 Semaphore（默认 8，可配）、Queued/Running/terminal、FIFO 队列、task 工具后台委派、通知携带 workId/runId | #62–#65 |
| W-05 恢复最小切片 | 子代理 resume 修复悬挂 tool 对、`/restore` 显式 confirm、checkpoint 失败不污染去重 | #66–#68 |
| 全量回归 | 13,677 通过 / 0 失败 / 394 跳过（1 个已知时序 flake，第 2 次重试通过） | #70 |

## 2. 最终验收问题的回答

> 用户能否从真正的产品入口创建工作、委派 Worker、切换任务、动态恢复正确上下文、
> 取得经过验证的成果，并在进程重启后安全继续工作？

**核心内核与 SDK 路径：可以，并有可复现测试证据；完整真实模型产品 E2E 仍为 UNVERIFIED。**

已验证（faux provider / 真实二进制）：

- `task` 工具由模型调用后创建 durable Work、运行子代理、父会话记录 spawn 条目；
  `run_in_background=true` 返回 task/work/run 身份并由后台队列执行到终态。
- `/work use` 写入 focus 标记，A→B→A 的 provider 请求只包含 A 的 canary、不含 B 的
  secret，时间线完整保留；`ContextRevision` 摘要与捕获的请求副本一致。
- strict 验收下 `Unverified`/review error 使 Work 失败；warning 以
  `requiresConfirmation` 暴露；`verify_work` 对持久化 evidence 重算哈希，raw 缺失
  明确报 `Unverifiable`。
- `kiana --print "/work list"` 等产品命令真实可运行且不触发模型请求；
  `/restore` 无 `confirm` 只预览。
- 重启等价：focus 标记落盘回读、Work 账本重开可 `verify_work`、恢复修复悬挂 tool 对。

UNVERIFIED（阻断 G4 PASS）：

- 真实模型（真实凭据）下的创建工作→委派→切换→验证→SIGKILL→恢复完整 E2E。
- 后台 Queued 记录的跨进程自动重放（当前按 `Interrupted` 终态化）。
- RPC 协议层的 `/work` 方法（print/TUI 已有命令）。
- I-03 Stage 2：默认 always-on PermissionEngine 与默认沙箱/读边界。

## 3. 已知限制

1. 压缩摘要属于公共基线；摘要若生成于 B 片段之后可能包含 B 的信息，按 Work 分别
   压缩不在本期范围。
2. `verify_work` 只复核账本内有界原始副本（≤8 KiB/条）；超限只留 hash 的条目会
   报告 `Unverifiable`，不会假装通过。
3. `ContextRevision` 在 `prepare_request` 收尾计算；晚于它的 transform（强制 system
   prompt）不在摘要内。
4. `/restore confirm` 是显式文本确认，不是交互式二次弹窗。
5. `task` 后台委派暂不在父会话写 `kiana.subagent.spawned`；身份由 Work 账本与完成
   通知承载。

## 4. 复现命令

```bash
# 单 crate
cargo nextest run -p kiana-session --test-threads 4

# 产品入口（不触发模型）
cargo build -p kiana-coding-agent
target/debug/kiana --print "/work list"        # 未启用账本时的稳定文本
target/debug/kiana --print "/work bogus"       # 退出码 1 + usage

# 最终全量（约 21 分钟；先确认磁盘）
cargo nextest run --workspace --profile ci --test-threads 4
```

## 5. 改动落点

- 会话/Work：`crates/kiana-session/src/{agent_session.rs,work_context.rs,panel_commands.rs,acceptance.rs,checkpoint/mod.rs,background/*,subagent/*}`
- SDK/产品：`crates/kiana-coding-agent/src/sdk_exports.rs`、`tests/{cli_smoke.rs,sdk_surface.rs}`
- TUI：`crates/kiana-interactive/src/interactive_mode/{commands/panels.rs,render.rs}`、`components/tasks_dialog.rs`
- 文档：`docs/implementation/kiana-v1/{ARCHITECTURE-ADR.md,TEST-LEDGER.md,EVIDENCE-MATRIX.md,GATE-STATUS.md,DELIVERY-REPORT.md}`