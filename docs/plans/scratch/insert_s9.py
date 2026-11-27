import io
path = "/tmp/kplan/plan/00-MASTER-PLAN.md"
s = io.open(path, encoding="utf-8").read()

old_bullet = "- 不含 `00-overview` 的 P2 长尾与 3 处 P1 长尾，逐项理由见 §9；它们不在 24 个 WP 的任何 AC 内。"
new_bullet = "- 不含 `00-overview` 的 P2 长尾与 3 处长尾（2 处 P1、1 处配置 P9）；未覆盖部分逐项理由见 §9，且不落在 24 个 WP 的任何 AC 内。"
assert s.count(old_bullet) == 1
s = s.replace(old_bullet, new_bullet)

anchor = "## 附：本计划的维护规则"
assert s.count(anchor) == 1

s9 = """## 9. 明确不做（排除清单与理由）

> 本清单是 `01-COVERAGE.md` 中「缺失」与「部分」条目的计划侧落点。从本清单移出任何一项，必须先由用户决策，再在对应 WP 补 AC 与切片、同步 §2/§3/§8，最后删除本行；只改 `01-COVERAGE.md` 视为计划失效。

### 9.1 P2 整项不做（10 项）

| 原条目（`00-overview` P2） | 不做的理由 | 未来入口 |
|---|---|---|
| 会话内定时任务：`/loop` + CronCreate/List/Delete + ScheduleWakeup | 已有宿主级 cron（`kiana-coding-agent/src/cron`）；会话内调度需要跨重启的持久队列、错过触发的补偿语义，且模型重复调用已可近似定时行为。状态面大、收益低。 | WP14 会话管理扩展 |
| 跨会话消息：SendMessage 寻址、ListAgents、crossSessionInbound | 需要会话注册表与跨进程投递，属于 daemon/多客户端语义。会话内子代理控制已由 WP12-AC20–25（task_send/wait/interrupt/resume）覆盖，本项明确不等同。 | WP21 控制面 v2 |
| Agent Teams：队友邮箱、共享任务列表、teammateMode | `00-overview` 已判定其依赖控制面/任务状态；本计划只到 WP12 的声明式 stage，Work 写操作与 daemon 均在 v1 之后。 | 另立 WP（Work v2） |
| Remote Control：云端/移动端接管本机会话 | 涉及配对、中继、端到端密钥与账号体系；本地 `--serve` 的 SSE/WS/REST 保留（WP21-AC16–20），不做云端/移动端接管。 | 产品化立项 |
| 动态 Workflow 工具：模型写脚本编排子代理 | 需要 rquickjs 沙箱内的长期运行时、脚本级权限/审计与取消语义；WP12 只做声明式 stage 顺序执行。 | WP12 扩展（依赖 rquickjs 治理） |
| shell 补全生成 `kiana completion` | 纯 CLI 糖，无任何工作流依赖；`--help` 已可作为手工补全来源。 | WP02 扩展 |
| 模型侧通知/文件/结束/等待 MCP 工具 | OSC 9 通知在 TUI 已有实现但不暴露给模型；把文件/结束/等待交给模型会扩大权限面与审计成本。 | WP16 工具面扩展 |
| memory 增强：主题检索、跨项目共享、冲突合并 UI | 单机 scope 已可用（topic + audit）；跨项目共享破坏 scope 隔离，需要新权限模型；检索收益在数据量小时不可测。 | WP11 扩展 |
| 独立验收器与虚拟模型路由 UI | `verify_work` 只复核证据，独立复跑需要第二套执行沙箱；虚拟路由内部已可用（WP18-AC14–20 fallback），UI 属 v1 之后。 | WP24 / WP18 扩展 |
| 插件市场与签名分发 | 需要托管服务、密钥托管与信任链；本计划只做扩展启用/禁用（WP23-AC27）与既有包安装。 | 分发产品化立项 |

### 9.2 P2 部分不做（2 项，其余已覆盖）

| 原条目 | 已覆盖 | 不做的部分与理由 |
|---|---|---|
| 企业面：`managed-settings.d`、MDM、companyAnnouncements | WP24-AC27–32：drop-in 枚举/合并顺序、非法 drop-in 不阻断、优先级与策略、macOS/Windows MDM、Linux 无 MDM | `companyAnnouncements`：企业公告是运营文案推送，需要签名源与展示位，与策略锁定/审计无因果关系；等真实客户要求再做，入口 WP24。 |
| 显示类长尾键：spinnerVerbs、verbose/viewMode、reasoning 三态、file_opener、review_model、paste burst | paste burst → WP15-AC15/16；reasoning 三态 → WP18-AC31–33 | `spinnerVerbs`、`verbose/viewMode`、`file_opener`、`review_model`：纯外观/编辑器偏好，不影响任何契约；逐项加键会扩大 schema 与快照面。将来按需在 WP03 schema 增键，不单独立 AC。 |

### 9.3 其它长尾（P1 两处、配置 P9 一处）

| 原条目 | 已覆盖 | 不做的部分与理由 |
|---|---|---|
| P1-10 TUI 输入/渲染 | WP15-AC13–19：队列批量出队、附件归属、粘贴折叠/持久化、图片粘贴、diff、主题 | 「渲染性能」量化基线：`05-tui-render.md` 未给可复现指标；凭空定阈值会制造 flaky 测试。桌面端万条消息滚动由 WP22-AC32 以 DOM 行数/最长任务度量；TUI 侧待真实卡顿报告后用人工基准补 AC。 |
| P1-13 子代理控制面 | WP12-AC20–25：task_send（steer/follow_up）、task_wait、task_interrupt、task_resume、同族激活 | 「暂停」：需要冻结单个子代理运行时并保持工具/审批栈可恢复；LocalSet + rquickjs 下无安全挂起点。以 interrupt+resume（WP12-AC23/24）替代，语义是取消后重建而非原地暂停。 |
| 配置 P9 别名/旧键散落 | `shellPath`/`shellCommandPrefix` → WP05-AC02；弃用键告警 → WP03-AC06 | `httpProxy`/`cacheWarming`/`skills`/`queueMode`/`websockets` 的跨命名空间自动迁移：只读取 + 告警，不静默重写。它们分属 WP18/WP19/WP03/WP21，重写会改变落盘字节与回滚路径；在各自 WP 的下一个迁移版本再做。 |

### 9.4 memory 缺陷 5：不做自由 Markdown 解析

| 原条目（`01-memory.md` 现在的问题 5） | 决策 | 替代与未来 |
|---|---|---|
| MEMORY.md 是严格机器格式，手工加一行说明就判整文件损坏，整个 scope 加载失败，与 Claude Code 的自由 Markdown 体验差距大 | 维持严格格式（format v1，`<!-- kiana-memory-format: 1 -->`）。索引重建、审计与回滚依赖逐行可解析；放宽解析会让损坏文件静默半加载，违背 fail-closed。 | 手工编辑走 WP11-AC09 `/memory edit`（结构化校验 + 往返）；旧数据字节由 WP11-AC14 锁定。若确需自由格式，必须设计 format v2 迁移（备份、回滚、双向转换），另立 WP。 |

---

"""

s = s.replace(anchor, s9 + anchor)
io.open(path, "w", encoding="utf-8").write(s)
print("section 9 inserted")
