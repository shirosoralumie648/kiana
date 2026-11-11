# Kiana Integration Hardening — 独立审查报告

- 审查基线：`2928e75`
- 审查方式：5 个只读核查组 + 5 个独立反证 Agent（Workflow
  `kiana-hardening-verify`），随后对修复后的工作树做定向测试与产品 E2E。
- 性质：代码与证据审查，不是签名认证；产品 Gate 仍以受控 CI 记录为准。

## 1. 结论摘要

| ID | 原结论 | 反证结果 | 修复后状态 |
|---|---|---|---|
| SEC-01 | Extension/MCP 授权可绕过 | dispatch 链路不成立（全部经过引擎）；默认策略成立（扩展/网络工具被 `Other` 直接 Allow） | 已修复为扩展工具与网络工具 Ask；RPC user_bash 已补检查；嵌套子代理与 base_tools_override 残余未修 |
| SEC-02 | Shell 动态访问无边界 | 成立 | 已修复为 fail-closed Ask/Deny；默认沙箱仍未启用 |
| CTX-01 | 零 Run Work 丢 Header | 成立，未推翻 | 已修复并有真实请求证据 |
| CTX-02 | 恢复附件未按 Work 隔离 | 成立，未推翻（含 pending 单槽、plan、read_state） | 已修复主要路径；Memory 仍未隔离 |
| CTX-03 | 低信任内容提升为 system | 成立（recovery/hook） | 已改为 user + source/trust |
| WORK-01 | Fork runs 未重绑 | 部分成立（header 正确，runs 未重绑） | 已修复；fork_reference/import 未实现 |
| VER-01 | 无证据直接 Accepted | 成立 | 已修复为统一 Gate + UserAcceptedUnverified |
| VER-02 | `/work verify` 缺失 | 成立 | 已实现 CLI/SDK/RPC |
| APR-01 | Worker Ask 未接产品入口 | 成立（默认 Headless、无生产者）；「RPC 无通道」被本轮修复推翻 | RPC 通道已接通；默认生产者仍缺 |
| APR-02 | 执行前后/重启对账缺失 | 成立，未推翻 | dispatch/result/outcome_unknown + 人工对账已实现；跨存储崩溃窗口仍在 |
| GATE | PASS 未绑定 tree、CI 不跑测试 | 成立 | checker/CI 已修复；本地认证降级 |
| DEFAULT | 核心能力依赖隐藏开关 | 成立 | 未改默认；已文档化单一开关 |

## 2. 关键反证记录

- **CTX-03-tool-results 被推翻**：工具结果走原生 `ToolResultMessage`，
  不是 user/system 文本；伪 system/XML 不会因此升格。
- **APR-01-rpc-no-channel 被推翻**：当前工作树的 RPC 分发已实现
  `work.approvals/approve/deny` 与 `work.verify/accept/reject`。
- **WORK-01 修正为 partially**：header 层的 `workUid`/`workId` 正确，缺陷集中在
  `runs` 内部字段。
- **GATE-01 修正为 partially**：已有可复用的 `evaluate_acceptance` 与证据复核，
  但缺少统一入口、workspace revision 和用户覆盖状态。

## 3. 未被推翻的高风险项

1. `pending_recovery_attachment` 原为无 Work 标签的单槽（已修，但需要强制压缩
   产品 E2E 才能认证）。
2. Memory 只有 project/user scope，A 的记忆可能进入 B（未修）。
3. 审批跨存储写入顺序存在崩溃窗口（`begin_approval` 先 CAS 后写 request；
   `decide_approval` 先置 Running 后写 decision）（未修）。
4. `task` 工具固定 Headless，默认 Worker Ask 仍降级 Deny（未修）。
5. 默认 continuity 关闭，Work/审批/验收需要显式 settings/env（未改）。

## 4. 证据与复现

- 全量定向测试：1384 passed / 7 skipped（`kiana-permissions`、
  `kiana-compaction`、`kiana-session`，nextest ci profile）。
- 产品 E2E：A/B/D 通过，记录请求与会话 sha256（见
  `INTEGRATION-HARDENING.md` §3）。
- Gate：`python3 scripts/check_gate_records.py` 在 clean tree 上无违规；
  G0 因旧记录 STALE 为 `UNVERIFIED`。
- 复现命令见 `INTEGRATION-HARDENING.md` §7。

## 5. 审查限制

- 没有真实 GitHub Actions 执行；CI 认证为 `UNVERIFIED`。
- 没有真实模型测量；Benchmark 未执行。
- E2E-C（审批执行）与 E2E-E（真实 SIGKILL）未执行。
- 独立审查者与实现者共享同一机器与仓库；`reviewer.independent` 仍是声明，
  不是密码学证明。

## 6. 2026-11-12 SEC-01 复审（独立上下文）

- 审查范围：`bcaaee6..a69991f`（SEC-01-05/06/07、子代理认证/作用域传播、
  `create*Tool` 边界、真实二进制 E2E-C/E2E-NESTED、测试契约对齐）。
- 审查方式：两个独立只读 Reviewer（安全边界、正确性/回归），另加实现侧定向测试。
- 安全审查结论：**声明未被推翻（有条件）**。条件：扩展脚本按受信宿主代码处理；
  同一线程只有一个活跃会话；执行桥存活；扩展不主动把嵌套调用延迟到任意后续任务。
  第 4 条条件已在本轮修复（上下文/注册表保留子代理 dispatcher）；第 2 条记录为
  SDK 嵌入约束。核心授权路径（模型工具、三种扩展嵌套入口、bash 两入口、
  override/MCP 分类）均有源码检查与测试支撑。
- 安全审查 findings 与处置：
  1. 延迟回调丢失 `NESTED_TOOL_SCOPE` —— **已修**：`ExtensionContext` 捕获
     scope/cwd，原生工具注册项同样捕获；新增回归测试。
  2. 权限钩子是线程局部单例，多会话同线程会覆盖 —— **记录**：产品二进制单会话；
     SDK 多会话嵌入需按 runner 绑定检查器（未在本轮改动）。
  3. 审批绑定中的 profileHash/policyVersion/mode 为快照自比较 —— **记录**；
     argsDigest/resourceScope 比较仍有效。
  4. 子代理不跑 PreToolUse/扩展 `tool_call` 钩子 —— **记录**：hook 视为深防御，
     子代理仍受权限引擎约束。
  5. `dispatch_local` 返回 None 时授权链 fail-open —— **已修**：before_tool_call
     映射为 block。
  6. 交互/RPC 预检查未使用 shellCommandPrefix —— **已修**：预检查与
     `execute_bash` 使用同一实际执行文本。
  7. 子代理 attestation 自签自验 —— **记录**：诊断/防篡改，不作为独立控制。
  8. 子代理内 `ctx.executeTool` 的 Ask 一律拒绝 —— 方向安全（fail-closed）。
  9–10. 工具名不可被 JS 伪造、override/MCP builtin 分类三层一致 —— 已核查。
- 已核查但不成立的攻击路径：子代理模型工具绕过 dispatch；三种扩展嵌套入口在同步
  执行期间逃逸；父会话 `ctx.executeTool` 绕过权限；headless Ask 当 Allow；审批后
  参数不绑定；`!cmd`/RPC bash 绕过；子代理凭据串 provider；工具名规范化绕过
  `disallowedTools`。
- 正确性审查：见下节（收敛后补录）。
