# Kiana V1.1 — Migration and Compatibility

> 历史快照：本页记录 2026-11-11 前后的 V1.1 迁移裁决。版本、数据模型和完成状态需按当前迁移代码重新核对；当前兼容策略见[发布与兼容性](../../13-release-and-compatibility.md)。

- 状态：设计裁决；实现随 P1/P2 落地
- 前提：ADR-015 取消 Pi 长期兼容约束；数据兼容仍强制

## 1. 兼容分层

| 层 | 承诺 | 说明 |
|---|---|---|
| Session JSONL v3 | **保持可读/可写** | 不破坏已有条目；新增只用 custom entry |
| 工具 wire 名（8 内建） | 保持 | 产品兼容；语义由 Kiana 权限定义 |
| RPC/JSON 现有字段 | 保持 | 新事件以协议版本/能力握手门控 |
| Pi 扩展 drop-in | **不承诺** | kiana 命名空间为准；不保证 pi-* 别名 |
| Work 账本 v1 | 迁移到 v2 | 一次性、fail-closed、可回滚 |
| SDK 旧 Work API | 一个 release adapter | deprecated；不与新 API 双写 |

## 2. Work 账本 v1 → v2

- 文档：同一 `kiana.work_records`，DocDefinition 1→2；`works` + `runs`。
- 迁移步骤见 `WORK-DOMAIN-MODEL.md` §8。
- 迁移前导出 `works-v1.backup.json`（含原文档 hash）；迁移记录写版本/时间/hash。
- 回滚：停止写入 → 恢复备份文档 → 使用旧二进制；迁移后的新 Run 会丢失（提前
  告知）。
- 旧二进制读 v2 必须 fail-closed 并提示回滚，不得静默丢字段。
- 测试：真实 v1 fixture（>2^53 WorkId、缺 nextWorkId、损坏记录、resume 链）。

## 3. Session/Fork/Import

- Session JSONL v3 不变；新增：
  - `kiana.work.context_checkpoint`（Work-scoped 摘要）
  - `kiana.approval.request` / `kiana.approval.decision`
  - `kiana.work.focus` 扩展 `workUid`（旧数字 id 可解析则重绑，否则 detached）
- Fork/Import：`fork_copy`（默认）创建**新的 `workUid`** + `forkedFrom`；
  `fork_reference`（显式）由非 owner 只读共享同一 owner 的 Work；任何时刻只有一个
  可写权威。目标已有同 uid 且 owner 匹配 → 引用；不可读/owner 不匹配 → detached。
- 旧 focus 条目迁移：按当前会话账本解析；解析失败不猜测。
- Session 迁移（v1→v3）已有实现与测试，保持不变。

## 4. 事件与 SDK

- 现有 `AgentSessionEvent` 不变；新增 Kiana 事件（Approval/Work lifecycle）使用
  新 `type`，RPC 能力握手声明；旧客户端忽略未知事件。
- SDK：
  - 新：`Work`, `WorkHeader`, `WorkRun`, `ApprovalRequest`, `VerificationVerdict`。
  - 旧：`WorkRecord`/`WorkStore::load` 适配器一个 release；编译告警 + 文档迁移表。
  - 禁止两套 API 各自写账本；适配器调用同一 v2 实现。

## 5. 兼容性测试矩阵

| 测试 | 断言 |
|---|---|
| 旧 session v1/v2 打开 | 迁移到 v3 字节稳定；消息/tool 对不变 |
| 旧 Work 账本打开 | 自动迁移；旧 `load` 可读；新 `load_work` 一致 |
| 迁移中断 | 备份存在；重试幂等；不产生半迁移文档 |
| 旧 focus 条目 | 能解析则重绑；不能则 detached 且可见 |
| Fork/Import | fork_copy 新 uuid + forkedFrom；fork_reference 只读；detached 可见 |
| 新事件旧客户端 | 不崩溃、忽略未知 type |
| SDK 旧 API | 编译通过；行为等价；deprecation 可见 |

## 6. 许可证与归属

- Pi v1.4.0：MIT；oh-my-pi v18.17.0：MIT（三名版权持有人）。
- `reference_project` 被 `.gitignore` 忽略，不随分发；许可证文件保留在本机。
- 当前 V1.1 不新增复制代码；若复用片段，必须在 `NOTICE` 与源文件头保留 MIT 文本。
- 发布前复核归属清单；本文件不构成法律意见。

## 7. 回滚策略

1. 代码回滚：`v1.1-baseline` 检查点 `f902564`；新提交独立可 revert。
2. 数据回滚：Work 账本备份 + session 文件不需要回滚（v3 不变）。
3. 迁移失败：fail-closed，不启动写入；保留旧文档与备份。
4. 若新版本写入了 v2 专属 Run，回滚旧版本前必须导出这些 Run 供人工审计。

## 8. WP17 MCP 治理兼容与回滚

WP17 无需迁移数据。原有用户与项目 `mcp.json` 保持可读，加载旧配置时不会重写文件。
新增的配置存储只有 `<agentDir>/mcp.local.json`，新增的 settings 键只有
`permissions.enableAllProjectMcpServers`。后者与已有的服务器批准和拒绝列表一起读取。
受信任项目的共享服务器现按 User 和 Local 层的批准结果启用，未批准的服务器在非交互会话中保持待批准。

删除 `<agentDir>/mcp.local.json` 即可回滚本机私有作用域，下一次加载恢复为用户和项目两层。
如需保留本机条目以便恢复，可先备份该文件。保留 `.kiana/settings.local.json` 后，项目共享服务器继续按现有批准记录生效。恢复备份文件后，重新加载即可恢复本机条目。
