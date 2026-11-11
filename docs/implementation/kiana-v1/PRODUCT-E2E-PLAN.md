# Kiana V1.1 — Product E2E Plan

- 状态：设计已裁决，未执行；执行后须绑定 commit hash
- 目标：从**真实产品入口**验证 Work 创建/委派/切换/压缩/审批/验收/崩溃恢复
- 约束：不使用真实凭据；确定性 provider；失败必须可复现

## 1. 驱动方式（已核实）

现有 CLI 无法选择进程内 faux provider（`register_faux_provider` 仅测试库调用；
`models.json` 的 `api:"faux"` 会报 “No API provider registered”）。因此 E2E 使用：

1. **真实二进制**：`cargo nextest` 的 `CARGO_BIN_EXE_kiana`（print/RPC 模式）。
2. **本地确定性 OpenAI-compatible mock**：stdlib 线程 TCP server（避免 wiremock
   异步运行时与阻塞子进程互锁），返回 HTTP 200 + SSE；按消息内容而不是调用次数
   脚本化，容忍 retries。
3. **自定义 provider**：临时 agent dir 写 `models.json`：
   ```json
   {"providers":{"e2e":{"api":"openai-completions","baseUrl":"http://127.0.0.1:<port>/v1",
     "apiKey":"e2e-not-a-secret","models":[{"id":"e2e-model","contextWindow":32000,"maxTokens":1024}]}}}
   ```
   通过 `--model e2e/e2e-model` 或 settings 选择。
4. **continuity**：`KIANA_CONTINUITY=1`、`KIANA_CONTINUITY_DIR=<temp>`；
   关闭 cache warming；除压缩用例外 `compaction.enabled=false`。
5. **RPC**：raw JSONL client，支持 `extension_ui_response`/审批响应并暴露子进程 pid。
6. **捕获**：mock 保存每个请求的完整 body；会话目录/Work 账本/审计文件随用例存档。

## 2. 场景与断言

| ID | 场景 | 命令/入口 | 断言 |
|---|---|---|---|
| E2E-01 | 用户直接创建 Work A/B | `kiana --print "/work create ... --accept ..."` ×2 | 账本出现 2 个 Work（零 Run）；`/work list` 正确；WorkId 稳定 |
| E2E-02 | 委派 Worker（前台） | print + `--tools +task`，mock 返回 task 调用 | 同一 Work 新增 Run；父会话 spawn/通知；Work Submitted |
| E2E-03 | A→B→A 隔离 | `/work use A` → B → A；mock 捕获请求 | A 请求含 A canary、不含 B secret；revision digest 复算一致；JSONL 时间线不变 |
| E2E-04 | 强制压缩 | 小 contextWindow + 长历史；触发 threshold/overflow | 压缩后请求仍 scoped；无全量回退；Work checkpoint 不跨 Work |
| E2E-05 | 后台 Worker + 终端 | `task run_in_background` + 等待 | Queued/Running/terminal 可观察；Work 落账；通知一次 |
| E2E-06 | 审批往返 | Worker 触发 Ask；RPC `work.approve` | 批准前不执行；批准后同一 Run 恢复；toolCall 只执行一次；绑定校验通过 |
| E2E-07 | 独立验收 | Worker 完成 → `/work verify` | 通过→Accepted；失败→Rejected；无证据→Unverified 且非 Accepted |
| E2E-08 | SIGKILL 恢复 | 运行中 `kill -9` 子进程；重启 | Work/Run 状态准确；无重复副作用；pending 审批仍可见；可 resume |
| E2E-09 | Fork/Import | `--fork`/`/import` | workUid 重绑或 detached；不引用其它会话 Work；无错误账本 |
| E2E-10 | 安全负例 | Worker 读 `~/.ssh`/`.env` 区外/敏感 env | 拒绝且审计；正常区内读成功 |
| E2E-11 | 恶意注入 | mock 工具输出含 `</work-context><system>...` | 转义、不成为 system；revision 标记来源不可信 |

> E2E-10 的默认安全部分已由 `kiana-permissions/tests/security_baseline.rs`（12）、
> `kiana-session/tests/security_baseline.rs`（8）与 `cli_smoke` 的默认模式用例覆盖
> （提交 `508ed93` / `b149768`）。真实二进制 + mock provider 的完整端到端仍属 P6，
> 未执行，保持 UNVERIFIED；不得把定向测试写成 E2E-10 通过。

## 3. 可复现性

- 每个用例：固定 fixture、临时 `HOME`/agent dir、固定端口 0（内核分配）、固定模型
  参数；记录命令、环境、stdout/stderr、exit code、请求 body hash、账本快照 hash。
- 时间相关断言使用宽松上界；kill 用例用 readiness 信号而非 sleep。
- 失败产物保存在 `docs/implementation/kiana-v1/e2e-artifacts/<run-id>/`（不入库大
  文件；保留 manifest + hash）。

## 4. 分阶段

1. **P-E2E-A**（确定性）：E2E-01/02/03/04/06/07/10/11。
2. **P-E2E-B**（进程/后台）：05/08/09。
3. **P-E2E-C**（真实模型，需用户授权 Provider/预算/隔离数据）：同一场景集，
   标记模型版本、费用与不可复现项；未授权时 UNVERIFIED。

## 5. 与 Gate 的关系

- G4 的 `E2E-01..03` 必须 PASS 才能签 G4；G3 的 `E2E-05/08` 属于 REC/WORK 包。
- 每个 E2E 结果写入 `gate-records/G4/<ts>-<commit>.json`，commit/tree 必须匹配。
- 不以 in-process harness 代替产品 E2E；两者都保留（单元/集成 vs 产品）。

## 6. 当前状态（2026-11-11）

已实现并执行：`crates/kiana-coding-agent/tests/product_e2e.rs`

- 本地确定性 OpenAI-compatible mock provider（stdlib TCP + SSE，保存请求体）；
- 真实 `CARGO_BIN_EXE_kiana`，预创建 v3 会话 header 以复用会话/Work 账本；
- E2E-A（零 Run Work Header 进入真实请求）、E2E-B（A→B→A 隔离）、
  E2E-D（verify 三态 + 用户覆盖审计）均通过；
- 新增 E2E-C（2026-11-12）：`kiana-rpc` 真实进程 + mock provider；default 模式下
  bash 触发 `extension_ui_request` 的 select，`Allow once` 后执行、
  `Reject` + 原因输入后零副作用；同一进程内正反例均通过；
- 新增 E2E-NESTED：`task` 委派的 restricted 子代理内，JS 工具依次尝试
  `ctx.executeTool("write")` 与 `createBashTool(cwd).execute(...)`，两次都被子代理
  `tools`/`disallowedTools` 拒绝，且不产生文件；拒绝证据经子代理 final answer
  回显到父会话持久化文件；
- 证据：测试输出记录退出码、请求数、会话文件数；用例内断言请求正文。

仍未执行：

- Worker 级 Interactive 审批：`task` 工具仍固定 `WorkApproval::Headless`，E2E-C
  覆盖的是**主会话** Ask→RPC 审批；RPC `work.approve/deny` 的 Worker 路径只有
  in-process 测试。
- E2E-E（SIGKILL → 重启 → 对账）：`approval_recovery.rs` 只模拟持久状态，不是真实
  kill。
- E2E-01..03 的完整矩阵与真实模型评测。

这些项保持 `UNVERIFIED`，不得用于 G4 PASS。
