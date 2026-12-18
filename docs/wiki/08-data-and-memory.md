# 数据、会话与记忆

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 配置、认证、会话历史、Work 状态、记忆数据、迁移与恢复边界 |
| 负责维护者 | `kiana-session-core`、`kiana-session`、`kiana-core`、`kiana-config`、`kiana-memory` 模块维护者 |
| 最后核对 | 2026-12-15，核对个人 Work 团队入口和相关边界 |
| 权威性 | 存储格式版本、迁移和唯一标识以类型与读写实现为准；本页说明数据所有权 |

## Personal PM 私有档案与兼容性

`personal-workspace` 是管理会话目录。`personal-pm/profile.json` 保存本地身份和偏好，`personal-facts.json` 保存用户显式写入的主题事实，`portfolio.json` 保存项目绑定摘要、派工和最小回执。这些文件含用户数据，不能提交到项目或作为设备同步包直接复制。文件权限和原子写入由 [personal_home](../../crates/kiana-session/src/personal_home.rs) 及子模块控制。

`personal-pm/personal-agenda.json` 保存[个人安排](../../crates/kiana-session/src/personal_home/agenda.rs)。每份本机档案独立，日期采用主机本地日历。用户通过终端或显式授权的网页增改事项。文件最多 128 条，编号随版本增长，移除后不复用。已完成记录不参与模型检索。查看和编辑不产生模型请求。该清单没有日历同步或主动提醒。

`personal-pm/teams.json` 支持 v1 和 v2，保存[团队定义、流程、对话、触发记录、每次任务和产物版本](16-work-teams.md)。内容包含角色资料、人工修改稿和显式沿用的副本。旧任务使用启动时保存的成员配置。删除当前成员资料不会清除历史任务里的配置快照。首次成功排入 `staff` 请求才升到 v2，用 `planning` 标明新团队、选定工作包或任务步骤简报。补充要求通过 `refines` 记录所选上轮的编号。原消息删除后，已生成的后续答复仍保留，无法再通过旧编号补充。取消或清空请求后不会降级。手动建组沿用现有流程结构，分工列表和在手数量按任务现场计算。删除任务时清除与该任务关联的简报。记录采用专用锁和私有原子写入。所有者视图隐藏历史配置副本、绑定摘要和对话选择键。模板另做权限剥离，来访授权仅留在当前监听器内存。

项目组合的版本变化如下。

| 本地格式 | 新增内容 | 兼容行为 |
| --- | --- | --- |
| v1 | 登记、派工、Work 关联和基础回执 | 不补造未知的版本、规划或检查信息 |
| v2 | 可选的 `receipt.progress` 与 `after` | 每项最多八个不同的前置编号，排序后保存，必须指向更早的本地记录。仍被引用的前置记录不会被容量淘汰 |
| v3 | 按别名存放 `charters`，每份章程带独立项目编号与修订，派工保存当时的编号和修订 | 加载时根据目录、章程与上游状态计算 `outdated`，保留原派工内容和验收。变更不会反写旧任务 |
| v4 | 保存 `consumed_offers`，记录本机已经接收的提议编号 | 只保留编号，不保存已移出委托的正文。接收编号与委托一起写入，入队失败不消耗编号。升级时保留仍在清单内的全部编号，无法追溯升级前已移出的记录 |
| v5 | 已验收的委托可以附带 `siteCheck`，记录 `observedAtMs` 和 `same`、`changed` 或 `unknown` | 旧数据缺失表示还没有现场核对。与验收回执分开存储。再次接单、项目解绑或相关章程失效时清除，不向账号时间线共享 |
| v6 | 团队工单增加 `assignment`，保存任务、步骤、尝试、成员和工具范围 | 仅首次成功登记团队工单时从 v5 进入 v6。普通 v5 清单仍按 v5 写回。v6 后续持锁写入保持 v6 |

读取 v1、v2、v3、v4 文件时先在内存转换，下一次持锁修改成功时才整份原子写回。其他版本、档案不符或结构损坏会拒绝加载。老客户端可能无法读取 v5 或 v6，回退前应保留升级前副本并停止并发写入，不能只调低版本号。Work 账本与 SDK 版本未随之变更。上限为 64 个项目、256 个委派和 4 MiB 本地文件。见[读写实现](../../crates/kiana-session/src/personal_home/portfolio.rs)及[章程](../../crates/kiana-session/src/personal_home/portfolio/charter.rs)。

用过个人事实的派工草稿只在当前会话内存中保留五分钟，确认编号不从历史重建。核对和确认时重查会话、最近答复、匹配事实、项目绑定、章程和依赖。原始模型输入和工具调用仍受会话保留规则约束。参见[草稿实现](../../crates/kiana-session/src/agent_session/personal_pm/brief.rs)。

账号时间线使用现有的首页文本事件。`KIANA-DESK-OFFER/1` 和 `KIANA-DESK-PROFILE/1` 分别封装定向提议和可选偏好。新版在注入模型前排除协议消息，旧端可能把它们当普通文字。确认编号绑定消息内容，不能作为设备认证。个人事实和项目章程不会作为偏好共享。

`portfolio.json` 中正在执行的派工可有私有字段 `reservedRunId`。此字段在接单时预留，供项目启动 Worker 和中断后对账使用。只有真实项目账本中的 Run 才能进入回执。预留编号不发给工作台模型、账号时间线或浏览器。落下终态或转人工核对后清除。旧委派没有预留编号时，不会认领另一次运行的结果。

工作台请求选择策略为 v7。含派工回执的摘要区分 JSON 格式和内容验收。成功的手动问答可以在会话分支追加 `kiana.pm.desk_turn.v1`，包含用户条目编号、最终答复编号、续接的原始用户条目编号和按档案、选择范围、项目绑定与章程版本生成的摘要。索引不重复保存问答。原件仍在本机会话里。旧版没有 `origin` 时使用原来的用户条目。普通提问命中私人事实、取消、扩展输入和不能证明范围的回合不参与自动续接。详情见[历史选择](../../crates/kiana-session/src/agent_session/personal_pm/history.rs)。

“私事 话题 问题”使用单独的 `kiana.pm.personal_turn.v1`。只有用户点名的有效话题能取回同一档案、话题和事实版本的完整问答。更正、到期、删除后不再选择旧问答，删后重新添加相同文字也会产生不同版本。普通“继续”、项目提问、设备交接及重启网页时恢复的通用消息列表都不取这类问答。命令和网页里的“删除”都只删除个人事实，不能清除先前生成的会话、备份或模型端记录。

本机网页另外在进程内保留最近 12 组问答供已连接的页面显示。启动链接、勾选目录和网页预览确认均不写入档案。重新启动后读取可索引的历史。`断开` 不会删除本机的持久记录。

已核验的候选版本沿用工具回执的工作区指纹。干净仓库为 `git:<提交>`，有未提交改动时为 `git:<提交>+dirty:<内容摘要>`。旧的纯 `+dirty` 记录仍可读，不能证明当前内容和已检查的版本一致。忽略文件、软链接指向的内容不在这项证明内。

[工作区指纹](../../crates/kiana-session/src/receipt/workspace.rs)按实际核对目录定位 Git 仓库。读取提交、索引、差异和未跟踪文件时移除调用进程的仓库路径、索引和对象库覆盖，避免从另一个仓库的钩子或开发工具发起时检查错现场。目录不属于 Git 返回的工作区，或无法完成核对时，不产生当前版本证明。

## 数据类型不要混为一谈

| 数据 | 所有者 | 内容与变化方式 |
| --- | --- | --- |
| 用户/系统配置 | `kiana-config` | 多层配置合成，设置 schema 有版本与诊断 |
| 凭据 | `kiana-config::auth` | provider 密钥和 OAuth 材料，通过 credential backend 读写 |
| 模型目录 | `kiana-ai` 种子、`kiana-config::models` 运行时 | 内置快照、发现/远程缓存及用户增量配置 |
| Agent 会话 | `kiana-session-core` | JSONL 会话消息和元数据、分支、命名、压缩摘要 |
| Agent/Work 运行时 | `kiana-session` | 当前执行、事件订阅、取消、预算和工具状态 |
| Work 记录 | `kiana-session` Work Engine 及其存储 | Work 目标、执行者、运行、审批、证据、验收和工作流 |
| 持久记忆 | `kiana-memory` | User 与 Project 作用域下的记忆条目、索引与提取记录 |
| 遥测 | `kiana-telemetry` 和上层连接器 | 请求观测、追踪、指标、传播上下文和本地 store |

聊天 transcript、Work 账本和模型 telemetry 有不同保留、隐私和恢复规则，不能彼此替代。

## Agent 会话文件

`kiana-session-core` 拥有会话消息类型、JSONL 读取和写入、会话发现、分支操作、压缩摘要及统计投影。默认会话目录的发现逻辑按 agent data directory 与项目工作目录建立索引。`sessionDir` 等设置可以改变实际存储位置，恢复路径应以当前设置为准。

会话数据是跨版本用户数据。新增记录字段时检查默认值、旧记录读取、未知记录类型、序列化顺序、数值语义和部分损坏处理。改变解释方式时增加带版本的迁移，并保持旧会话可诊断。

### 同名会话与跨项目恢复

以同一用户的两个项目 `a-b` 和 `a/b` 为例，默认目录编码会把路径分隔符转换成连字符。项目可能映射到相同目录。项目内的[列表和精确查找](../../crates/kiana-session-core/src/session_manager/manager/listing.rs)以及[继续最近会话](../../crates/kiana-session-core/src/session_manager/manager/construction.rs)还要核对头部的 `cwd`。显式文件路径和跨项目分叉另走 [CLI 会话选择](../../crates/kiana-coding-agent/src/app/session_selection.rs)。

两个项目都能把新会话命名为 `daily`。[会话头](../../crates/kiana-session-core/src/session_manager/stored_entry.rs)另存 `workStorageId`，[运行时与离线查询](../../crates/kiana-session/src/continuity.rs)通过 `work_root_for_header` 把它映射到工作根下的 `instances/<摘要>`。即使还没有对话，`persist_work_owner` 也可先写入会话头。重开时应核对该身份是否保留。

缺少实例字段的历史会话继续读原布局。[启动检查](../../crates/kiana-coding-agent/src/app/session_runtime/legacy_work.rs)发现归属冲突或无法查明归属时，通过会话层覆盖关闭 Work 和验收，保留其他连续性设置。[离线查询](../../crates/kiana-coding-agent/src/work_cli.rs)针对存在歧义的单项报错，聚合查询将其列入 `skipped` 并标记 `ambiguous_legacy_owner`。排查时先保留原会话头和账本，不要仅凭相同名称合并记录。

## Work 数据

Work 使用稳定的 Work UID 与可读 ID 区分所属对象。每个运行保留自己的状态和尝试、审批及证据关联。Run 序号、request identity、worktree/environment、状态与检查点不能只存在于聊天文本里。

查询/恢复路径只展示已保存事实。无法确定进程崩溃前某个工具是否执行时，保持不确定并查证，不能凭“没有结果事件”补造失败或成功。

[执行者答复](../../crates/kiana-session/src/personal_home/portfolio/execution/reply.rs)保存在项目会话的自定义记录 `kiana.work.handoff_reply.v1`，限于已验收的委托。仅保留最后正常结束的可见文本，去除终端控制序列并限制在 8192 字节内。它可能包含项目内容和敏感数据。原始会话的备份、文件复制或原样导出可能包含这份记录。删除网页显示不会删除项目记录。自动项目回执、个人记忆和账号回报不带这份文本。

详细状态机见[Work 与 PM 生命周期](06-work-pm-lifecycle.md)。

## 配置和 secret

用户设置、项目设置、命令行覆盖与 session 级临时值来自不同信任层。读到最终值时还要保留来源，避免不可信项目参数控制凭据加载或子进程环境。

凭据独立于模型元数据管理。模型 ID、能力和端点配置不应要求把 key 写入 `models.json`。持久凭据应经 Kiana 凭据存储路径读写。使用临时运行目录或 `--ephemeral` 路径时核实其配置、会话和 secret 是否符合零落盘语义。

## 记忆边界

`kiana-memory` 管理跨会话 User 与 Project 记忆。Project memory 应与具体项目和可见信任边界相关联，并在仓库外的专用数据根维护。记忆提取候选和写入决定不是模型对话，也不等同于未经用户审核的自动训练。

设备局部状态、临时记忆和账号同步能力要按实现状态说明。若存在尚未交付的 API 或协议类型，不应描述成已支持跨设备同步。

## 迁移和恢复清单

- [ ] 新数据包含可识别 schema/version，旧版仍可读取或迁移失败可诊断。
- [ ] 写入是原子或有补偿/检查点，磁盘满、权限错误和崩溃不会留下伪成功状态。
- [ ] 重试不会重复已提交的非幂等副作用。
- [ ] 账本记录和执行结果互相绑定，旧证据在文件/版本变化后失效。
- [ ] 对不同用户、项目、设备和会话的可见范围有测试与恢复核对。
- [ ] 凭据和隐私数据不会进入 telemetry、普通日志、外部客户端历史 或 Wiki。
