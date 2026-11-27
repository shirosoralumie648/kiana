# 覆盖审查（feature-gap → plan）

审查对象：`/tmp/kplan/plan/00-MASTER-PLAN.md`、`WP01`–`WP24`（审查后共 709 条 AC）。
对照来源：

- `/tmp/kplan/feature-gap/00-overview.md`：P0 11 项、P1 21 项、P2 15 项、8 步实施顺序。
- `/tmp/kplan/feature-gap/01-memory.md`：记忆的 8 条「现在的问题」。
- `/tmp/kplan/feature-gap/00-config-design.md`：配置问题 P1–P15。
- `/tmp/kplan/feature-gap/24-desktop-gui.md`：桌面 MVP 的 8 条验收。

状态定义：**覆盖** = 条目要求全部落在具体 AC 且可测；**部分** = 主体已覆盖、仍有明确不做的尾部；**缺失** = 计划内没有对应 AC。所有「部分/缺失」的处置见第 8 节（补强）与第 9 节（排除索引），排除理由正文在 `00-MASTER-PLAN.md` §9。

## 1. P0：可用性门槛（11 项）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 配置单一真源：九层合并 + Builtin 预填 + 所有类型化键从合并结果读取 | WP01-AC01/03/04/05/11 | 覆盖 |
| CLI 配置覆盖：`--settings <path\|json>`、`--config key=value` | WP02-AC01/03/04 | 覆盖 |
| 统一权限规则解析：Claude 括号语法/argv/路径 glob/域名，非法规则 fail-closed 且可见 | WP04-AC01–19/26 | 覆盖 |
| shell 默认与最大超时（120s/600s） | WP05-AC04/05 | 覆盖 |
| hooks 全链路：子代理也经过 PreToolUse/PostToolUse，事件带 `tool_use_id` | WP06-AC02/03/05/09/10 | 覆盖 |
| 项目 agent 信任门：未受信仓库的 `.kiana/agents` 不加载 | WP07-AC01/05/06 | 覆盖 |
| plan 模式闭环：PlanState + update_plan/TodoWrite + `/plan`/`--plan`/Shift+Tab + 只读门禁 + ExitPlanMode 审批 + todo UI | WP09-AC06–18/24–29 | 覆盖 |
| memory 可用：自动提取走批准或可信门、memory 配置块、`/memory`、指令预算/转义/导入 | WP11-AC01/02/03/06/07/08/10/13/17 | 覆盖 |
| Work/多代理默认可用：task 默认激活、审批 TUI、进度投影 | WP12-AC01–05/11–19 | 覆盖 |
| headless 单结果契约：`--output-format json\|stream-json`、固定键序 result 对象、stream-json 输入、稳定退出码 | WP13-AC07–18 | 覆盖 |
| 沙箱跨平台可判定：macOS Seatbelt 实装或明确失败，Windows 明确不支持，配置面与 doctor 一致 | WP08-AC06/12/15–29 | 覆盖 |

P0 小计：11 覆盖 / 0 部分 / 0 缺失。

## 2. P1：对齐参照实现（21 项）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 配置诊断与热加载：发布 schema、未知/弃用键告警、`kiana config get/set/explain/validate`、`/config`、ConfigChange、doctor 层级视图 | WP03-AC02–28（AC28 为本次补强：路径漂移诊断） | 覆盖 |
| 凭据与 profiles：keyring 后端、`profiles.<name>`、`env` 注入、`$!command` 限制 | WP02-AC05/06/07/09/10/11 + WP18-AC02–08/35–38 | 覆盖 |
| 工具面补齐：Read 图片/PDF/notebook、NotebookEdit、LSP、Glob/LS 语义、apply_patch 模型门槛 | WP16-AC01–14/24 | 覆盖 |
| 原生 WebFetch/WebSearch：域规则、缓存、代理、内容提取 | WP16-AC15–23 | 覆盖 |
| MCP 本地作用域与治理：`mcp.local.json`、项目 server 批准 UI、凭据脱敏、instructions、`allowedMcpServers` | WP17-AC01–29 | 覆盖 |
| hooks 扩展：`if`/argv/asyncRewake/once/prompt handler、SubagentStart/Stop/Notification/PermissionRequest、插件 hooks、hookTrust、`/hooks` | WP06-AC06–32 | 覆盖 |
| shell/background 设置命名空间：login、persistCwd、maxOutputChars、快照、并发/保留期 | WP05-AC01–03/07–17 | 覆盖 |
| sandbox 命名空间：mode/backend/filesystem/network/credentials、`/sandbox`、降级事件、`--sandbox` | WP08-AC01–04/23–26 | 覆盖 |
| 会话检查点/rewind/undo + 会话管理/GC/retention | WP14-AC01–19 | 覆盖 |
| TUI 输入/渲染：队列编辑、粘贴折叠、图片、diff、主题、渲染性能 | WP15-AC13–19 | 部分（渲染性能量化基线不做，§9.3） |
| 命令表面：`/help` `/init` `/review` `/usage` `/cost` `/status` `/context` `/doctor` `/autocompact` `/agents` `/skills` `/hooks` `/mcp` `/sandbox` | WP15-AC02–12 + WP08-AC26 | 覆盖 |
| AskUserQuestion 工具：questions[]、待答队列、超时继续 | WP09-AC19–22 | 覆盖 |
| 子代理控制面：send_message/followup/wait/interrupt/resume、进度投影、暂停、并发上限 | WP12-AC20–25/17–19 | 部分（「暂停」不做，以 interrupt+resume 替代，§9.3） |
| agent frontmatter 全字段 + `/agents` + `--agents` | WP12-AC06–09/26–31 | 覆盖 |
| Work 事件投影与 RPC：`/work` 面板、`kiana work list/show`、daemon 查询 | WP12-AC17–19 + WP21-AC13 + WP24-AC07–10 | 覆盖 |
| 模型能力面：fallbackModels、fastMode、CA/mTLS、textVerbosity、alwaysThinking | WP18-AC09–34 | 覆盖 |
| IDE/Git/review 集成：`/ide` `/review` `/commit` `/pr` `/worktree`、`ide_diagnostics`、`git_status/diff` | WP20-AC01–14 | 覆盖 |
| headless 输入/预算：`--input-format stream-json`、budget/loopGuard 一等配置、`kiana-sdk` crate | WP13-AC02/19–22/45–49 | 覆盖 |
| 运维面：OTel 全信号、statusLine、updates、`/usage` `/cost` `/stats` `/status` `/doctor` | WP19-AC01–11/15–34 + WP15-AC04–06/08/20 | 覆盖 |
| 分发与安装：版本检查、安装器、release-notes、企业部署 | WP19-AC16–29 | 覆盖 |
| 权限边界细粒度键：blockReads/blockWritesOutsideWorkingDirectories、denyInsteadOfPrompting | WP04-AC20–24 | 覆盖 |

P1 小计：19 覆盖 / 2 部分 / 0 缺失；2 处部分均已在 §9.3 记录排除理由。

## 3. P2：差异化与长尾（15 项）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 会话内定时任务：`/loop` + CronCreate/List/Delete + ScheduleWakeup | 无 | 缺失（§9.1 整项不做） |
| 跨会话消息：SendMessage 寻址、ListAgents、crossSessionInbound | 无（会话内子代理控制 WP12-AC20–25 不等同） | 缺失（§9.1 整项不做） |
| Agent Teams：队友邮箱、共享任务列表、teammateMode | 无 | 缺失（§9.1 整项不做） |
| Remote Control：云端/移动端接管本机会话 | 无（仅本地控制面 WP21） | 缺失（§9.1 整项不做） |
| 动态 Workflow 工具：模型写脚本编排子代理 | 无（WP12 仅声明式 stage） | 缺失（§9.1 整项不做） |
| `/side` 临时侧聊 | WP14-AC20 | 覆盖 |
| shell 补全生成 `kiana completion` | 无 | 缺失（§9.1 整项不做） |
| `/security-review` | WP20-AC10 | 覆盖 |
| 模型侧通知/文件/结束/等待 MCP 工具 | 无 | 缺失（§9.1 整项不做） |
| 桌面 GUI 设置页 | WP23-AC24–28 | 覆盖 |
| 企业面：`managed-settings.d`、MDM、companyAnnouncements | WP24-AC27–32 | 部分（companyAnnouncements 不做，§9.2） |
| memory 增强：主题检索、跨项目共享、冲突合并 UI | 无（WP11 为单机基础记忆） | 缺失（§9.1 整项不做） |
| 独立验收器与虚拟模型路由 UI | 无（证据门 WP24、fallback WP18 不等同） | 缺失（§9.1 整项不做） |
| 插件市场与签名分发 | 无（扩展开关 WP23-AC27、更新签名 WP23-AC29–31 不等同） | 缺失（§9.1 整项不做） |
| 显示类长尾键：spinnerVerbs、verbose/viewMode、reasoning 三态、file_opener、review_model、paste burst | paste burst → WP15-AC15/16；reasoning 三态 → WP18-AC31–33 | 部分（spinnerVerbs/verbose/viewMode/file_opener/review_model 不做，§9.2） |

P2 小计：3 覆盖 / 2 部分 / 10 缺失；10 个整项与 2 处尾部均有 §9 的书面理由与未来入口。

## 4. 8 步实施顺序

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 第 1 步：配置单一真源 + CLI 覆盖 + schema + 版本化迁移 | WP01（AC01–22）、WP02（AC01–20）、WP03（AC01–28） | 覆盖 |
| 第 2 步：安全与运行时基线（权限解析、shell 超时、hooks 覆盖、agent 信任、沙箱平台判定） | WP04–WP08（WP08-AC06/12/15–29 为平台判定） | 覆盖 |
| 第 3 步：计划模式闭环 + todo + AskUserQuestion | WP09-AC06–18/19–22/24–29 | 覆盖 |
| 第 4 步：记忆与项目指令 | WP10-AC01–38、WP11-AC01–17 | 覆盖 |
| 第 5 步：Work/多代理默认可用 + 审批 TUI | WP12-AC01–19 | 覆盖 |
| 第 6 步：headless/SDK 契约 | WP13-AC01–53 | 覆盖 |
| 第 7 步：会话与命令表面 | WP14–WP20 | 覆盖 |
| 第 8 步：差异化产品化（Work 审计闭环、隔离、企业面、跨平台） | WP21–WP24；WP08 Seatbelt（AC15–22/25/27–29）；WP24 企业面（AC27–32） | 覆盖 |

8 步小计：8 覆盖 / 0 部分 / 0 缺失。

## 5. 记忆缺陷（`01-memory.md`「现在的问题」1–8）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 1. 记忆没有任何正式配置入口：无 settings 键、无 `--memory`、无 `/memory` | WP11-AC01/02/13 | 覆盖 |
| 2. 自动抽取/整理在默认权限层下必然失败，且用户无提示 | WP11-AC03/07 | 覆盖 |
| 3. 记忆写入体验差：每次弹卡、`AllowAlways` 被丢弃、批量整理连续打断 | WP11-AC06 | 覆盖 |
| 4. 项目指令没有大小上限，巨大 CLAUDE.md 吃满上下文 | WP10-AC08/09 | 覆盖 |
| 5. MEMORY.md 是严格机器格式，手工加一行就整文件损坏 | 无（维持严格格式） | 缺失（§9.4 设计选择） |
| 6. `memory_summary.md` 只写不读；`audit()`/`last_extraction()` 死代码；`stage_replace`/`approve` 只被测试调用 | WP11-AC14（D/E 子项）/AC15 | 覆盖 |
| 7. 子 agent 完全不继承项目指令，也不接 `memory`/`omitClaudeMd` | WP10-AC22/23 + WP12-AC29 | 覆盖 |
| 8. 文档漂移：`docs/guide/memory.md` 与 `layers.rs`/`setup.rs` 注释 | WP11-AC17 + WP03-AC28（均为本次补强） | 覆盖 |

记忆小计：7 覆盖 / 0 部分 / 1 缺失（有设计理由，§9.4）。

## 6. 配置问题 P1–P15（`00-config-design.md`）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| P1 两条配置管线：SettingsManager 与 ConfigLayers 互不相通 | WP01-AC05/11 | 覆盖 |
| P2 `settings.local.json` 与管理层类型化键写了不生效 | WP01-AC01/02/03 | 覆盖 |
| P3 管理层优先级在合并序里低于 User/Project/Local | WP01-AC03 | 覆盖 |
| P4 无 CLI 配置覆盖；`-c` 被 `--continue` 占用 | WP02-AC01/03/04/17/20 | 覆盖 |
| P5 没有运行期 schema/未知键诊断 | WP03-AC02–05 + WP01-AC18/19/20 | 覆盖 |
| P6 无文件监听/热重载 | WP03-AC19–24 | 覆盖 |
| P7 命名冲突：`kiana config`、`-c`、`--use-theme` vs `theme`、`--permission-mode`、`statusline` | WP02-AC17/20（AC20 为本次补强） | 覆盖 |
| P8 无 `env` 键、无 profiles、无版本字段 | WP02-AC05/06/09 + WP01-AC12/13 | 覆盖 |
| P9 别名/旧键散落：`shellPath`、`shellCommandPrefix`、`httpProxy`、`cacheWarming`、`skills`、`queueMode`、`websockets` | WP05-AC02 + WP03-AC06 | 部分（跨命名空间自动迁移不做，§9.3） |
| P10 状态与配置混放；`auth.json` 兼具凭据存储与运行时状态 | WP18-AC02/08/35–38 + WP01-AC15 | 覆盖 |
| P11 部分写入非原子、无冲突检测 | WP01-AC16/17 + WP03-AC10/13/14 | 覆盖 |
| P12 `null` 不表示删除；类型错误的值留在 `extra` 并写回 | WP01-AC07 + WP03-AC09/11 | 覆盖 |
| P13 文档漂移：注释写 `~/.kiana/settings.json`，实际是 `<agentDir>/settings.json` | WP03-AC28 + WP11-AC17（均为本次补强） | 覆盖 |
| P14 项目资源目录不查信任（agent/skill 注入） | WP07-AC01/05/06 + WP12-AC09 | 覆盖 |
| P15 无配置变更审计 | WP03-AC17/18 | 覆盖 |

配置小计：14 覆盖 / 1 部分 / 0 缺失；P9 尾部已在 §9.3 记录。

## 7. 桌面 MVP 8 条验收（`24-desktop-gui.md`）

| 原条目 | 覆盖的 WP 与 AC 编号 | 状态 |
|---|---|---|
| 1. 启动 → 选工作区 → 列会话 → 恢复 → 发 prompt → 流式文本/thinking/工具卡；10k 条消息滚动不卡死 | WP22-AC10/13/14/15/20 + AC32（本次补强） | 覆盖 |
| 2. 审批卡显示 tool/target/cwd/reason/alwaysScopes/dangerous；三态生效；决定进 transcript；TTL/断连失败关闭；迟到决定不改状态 | WP22-AC01–05/21 | 覆盖 |
| 3. 停止后 2s 内收到 `agent_settled`（或明确 `cancel_timeout`），无孤儿工具，UI 解锁 | WP22-AC12/16 + AC33（本次补强） | 覆盖 |
| 4. 杀掉 host 后 UI 存活，能重启恢复；不重复消息、不丢最后一条用户消息 | WP22-AC11/14 + AC34（本次补强） | 覆盖 |
| 5. Work 列表/详情与 `work.get` 一致；生命周期徽章正确；只读 | WP22-AC23/24/25 | 覆盖 |
| 6. 改默认模型/密钥/权限模式后，重启 TUI 看到同一配置；密钥不出现在日志/transcript | WP22-AC08/18/28 | 覆盖 |
| 7. 协议测试：新增命令有 golden fixture；`serialize_event_line` 字节稳定；`RpcCommandType::ALL` 通过 | WP22-AC01/03/06/28 | 覆盖 |
| 8. Ubuntu 22.04/24.04 能装 deb 并启动；macOS/Windows 开发构建可运行；已知问题列在 README | WP22-AC27/30/31 | 覆盖 |

桌面 MVP 小计：8 覆盖 / 0 部分 / 0 缺失。补强前第 1/3/4 条为「部分」，AC32–AC34 补齐后转为覆盖。

## 8. 本次补强（新增 AC）与计划数字同步

| WP | 新增 AC | 针对的缺口 | 结果 |
|---|---|---|---|
| WP02 | WP02-AC20 命名冲突与优先级矩阵的 help + 文档契约 | 配置 P7；P4 的 `--help`/命名面 | WP02 19 → 20 条；P7 转为覆盖 |
| WP03 | WP03-AC28 配置文件路径漂移：注释修正与错位文件诊断 | 配置 P13；记忆缺陷 8 的注释侧 | WP03 27 → 28 条；P13 转为覆盖 |
| WP11 | WP11-AC17 文档漂移可测化（`docs/guide/memory.md` 与代码注释一致） | 记忆缺陷 8 的文档侧 | WP11 16 → 17 条；缺陷 8 转为覆盖 |
| WP22 | WP22-AC32 万条消息的虚拟滚动与渲染上限 | MVP 验收 1 的「10k 条消息滚动不卡死」 | MVP 1 转为覆盖 |
| WP22 | WP22-AC33 停止的 2 秒落定上限与 `cancel_timeout` 显式报错 | MVP 验收 3 的「2s / cancel_timeout」 | MVP 3 转为覆盖 |
| WP22 | WP22-AC34 用户消息耐久：应答即落盘，重启恰好一份 | MVP 验收 4 的「不重复、不丢最后一条」 | MVP 4 转为覆盖 |

计划同步：AC 总数 703 → **709**；codex 总量 444.5 → **448.5 人日**；关键路径 215 → **218.5 人日**；总工作量 525–545 → **529–549 人日**。`00-MASTER-PLAN.md` 的 §1/§2/§3/§8 已同步，并新增 §9「明确不做」收录全部排除项与理由。

## 9. 排除项索引（详见 `00-MASTER-PLAN.md` §9）

- §9.1：P2 整项不做 10 项（`/loop`+Cron、跨会话消息、Agent Teams、Remote Control、动态 Workflow、`kiana completion`、模型侧 MCP 工具、memory 增强、独立验收器/虚拟路由 UI、插件市场与签名分发）。
- §9.2：P2 部分不做 2 项（companyAnnouncements；spinnerVerbs/verbose/viewMode/file_opener/review_model）。
- §9.3：其它长尾 3 项（TUI 渲染性能量化基线；子代理暂停；配置 P9 的跨命名空间别名自动迁移）。
- §9.4：记忆缺陷 5（维持 MEMORY.md 严格格式，不做自由 Markdown 解析）。

## 10. 「可抄来源」路径抽查（10 个 WP 文件）

方法：从 10 个 WP 文件的「可抄来源/抄来源」表与切片抽取全部 `reference_project/...` 路径条目（含 `...` 缩写），对每条做存在性核对（`test -e`；缩写按仓库实际目录解析到唯一文件）。`reference_project/` 全程只读，未做任何修改。

| WP 文件 | 引用条目 | 精确存在 | 缩写解析成功 | 缺失 |
|---|---:|---:|---:|---:|
| `WP01-config-single-source.md` | 11 | 11 | 0 | 0 |
| `WP02-config-cli-profiles-env.md` | 23 | 23 | 0 | 0 |
| `WP03-config-diagnostics-hotreload.md` | 18 | 18 | 0 | 0 |
| `WP06-hooks.md` | 29 | 29 | 0 | 0 |
| `WP09-plan-todo-ask.md` | 27 | 27 | 0 | 0 |
| `WP11-memory.md` | 10 | 10 | 0 | 0 |
| `WP12-work-multiagent.md` | 26 | 26 | 0 | 0 |
| `WP16-tools-web-media.md` | 23 | 22 | 1 | 0 |
| `WP17-mcp-governance.md` | 19 | 17 | 2 | 0 |
| `WP22-desktop-mvp.md` | 16 | 16 | 0 | 0 |
| **合计** | **202** | **199** | **3** | **0** |

3 条缩写路径的解析结果：

1. `qwen-code/.../LspConnectionFactory.ts` → `/home/ctyun/code/kiana/reference_project/qwen-code/packages/core/src/lsp/LspConnectionFactory.ts`（存在）。
2. `gemini-cli/.../mcp-client-manager.ts` → `/home/ctyun/code/kiana/reference_project/gemini-cli/packages/core/src/tools/mcp-client-manager.ts`（存在）。
3. `opencode/.../mcp/instructions.ts` → `/home/ctyun/code/kiana/reference_project/opencode/packages/core/src/mcp/instructions.ts`（存在）。

抽查结论：202 条引用 0 缺失，199 条按原路径精确命中，3 条 `...` 缩写均能解析到唯一真实文件；未发现指向不存在或已改名文件的「可抄来源」。

## 11. 总表

| 来源 | 项数 | 覆盖 | 部分 | 缺失 |
|---|---:|---:|---:|---:|
| `00-overview` P0 | 11 | 11 | 0 | 0 |
| `00-overview` P1 | 21 | 19 | 2 | 0 |
| `00-overview` P2 | 15 | 3 | 2 | 10 |
| 8 步实施顺序 | 8 | 8 | 0 | 0 |
| `01-memory` 缺陷 | 8 | 7 | 0 | 1 |
| `00-config-design` P1–P15 | 15 | 14 | 1 | 0 |
| `24-desktop-gui` MVP 验收 | 8 | 8 | 0 | 0 |
| **合计** | **86** | **70** | **5** | **11** |

86 项全部有落点：70 项完全覆盖；5 项「部分」与 11 项「缺失」均在 `00-MASTER-PLAN.md` §9 有书面理由与未来入口。新增 6 条 AC 后计划为 24 个 WP、709 条 AC、263 个切片、448.5 codex 人日。
